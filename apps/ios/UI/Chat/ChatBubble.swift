// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit
import Combine
import QuickLook

/// Text, lists and the waiting mark inherit one reading face and text scale.
struct IOSChatProseMetrics: DynamicProperty {
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    var face: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    var scale: CGFloat { (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier }
    var bodyFont: Font { font(for: .body) }
    var lineSpacing: CGFloat { UIFontMetrics(forTextStyle: .body).scaledValue(for: 6.5) * scale }

    func font(for style: UIFont.TextStyle, weight: UIFont.Weight = .regular) -> Font {
        let pointSize = UIFont.preferredFont(forTextStyle: style).pointSize
        return face.swiftUIFont(size: (pointSize + (style == .body ? 0.5 : 0)) * scale, weight: weight)
    }
}

struct IOSReplyWaitingDot: View {
    var label = Text("chat.assistant.processing")
    var prose = IOSChatProseMetrics()

    var body: some View {
        AppleReplyWaitingDots(label: label)
            .font(prose.bodyFont)
            .lineSpacing(prose.lineSpacing)
    }
}

struct IOSMessageEditorSource: Identifiable {
    let conversationID: UUID?
    let message: ChatMessage
    let sourceRevision: Int64?
    var id: String {
        "\(conversationID?.uuidString ?? "none"):\(message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString):\(message.canonicalMessageRevision.map(String.init) ?? "none")"
    }
}

extension EnvironmentValues {
    @Entry var iosSourceAllowsMessageEditing = true
    @Entry var iosHostScreenshotPinnedSHA256: String? = nil
    @Entry var iosChatImageRemoteHostContext: ChatRemoteHostImageContext? = nil
    @Entry var iosOpenAttachmentPreview: Binding<URL?>? = nil
}

struct ChatBubble: View {
    var prose = IOSChatProseMetrics()
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @Environment(\.iosSourceAllowsMessageEditing) private var sourceAllowsEditing
    @Environment(\.iosOpenAttachmentPreview) private var openAttachmentInInspector

    let conversationID: UUID?
    let message: ChatMessage
    let isLatestAssistant: Bool
    let isStreaming: Bool
    var modelRetry: String? = nil
    var hasPendingUserQuestion = false
    // Each surface owns its decision controls. Only project their status here.
    var awaitingApproval = false
    var ownerIsRunning: Bool = false
    var surfaceInteractionsEnabled = true
    var readOnlyHistoryOwner: String?
    var hostPinnedSHA256: String? = nil
    var presentMessageEditor: ((IOSMessageEditorSource) -> Void)?
    var onEditAndResend: ((AppleMessageEditSubmission) async throws -> Void)? = nil
    var onRetry: (() -> Void)? = nil
    var onQuote: ((String) -> Void)? = nil
    var botIdentity: AppleBotReplyIdentity? = nil

    @State private var messageEditorSource: IOSMessageEditorSource?
    private struct MessageOutput: Identifiable {
        enum Destination { case raw, share }
        let id = UUID()
        let destination: Destination
        let text: String
    }
    @State private var messageOutput: MessageOutput?
    @ScaledMetric(relativeTo: .body) private var messageIconSize: CGFloat = 19
    @State private var showCopiedHint = false
    @State private var copyFeedbackTask: Task<Void, Never>?
    @State private var previewAttachment: ChatAttachmentPreviewItem?
    @State private var attachmentRead: Task<Void, Never>?
    @State private var attachmentError: String?
    // Retain the outgoing detail layout while the disclosure animates closed.
    @State private var processChoice: (owner: IOSMessagePartReadingKey, open: Bool, preview: Bool)?
    @State private var revealedReplyID: UUID?
    @State private var toolReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var toolTechnicalReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var selectedToolReader: IOSMessageToolReaderSelection?
    @State private var toolReaderOwner: IOSMessagePartReadingKey?
    @State private var toolReaderActivation = UUID()
    @State private var toolReaderPartIDs: Set<String> = []

    private var canonicalMessageID: String { message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if message.role == .user {
                userMessage
            } else {
                let livePresentation = ChatAssistantPresentation(
                    message: message, streaming: isStreaming, modelRetry: modelRetry,
                    awaitingInteraction: hasPendingUserQuestion || awaitingApproval
                )
                let showsHeaderActivity = livePresentation.active && !hasPendingUserQuestion && !awaitingApproval
                // From the first step or word on, the reply itself says what is happening.
                let hasSteps = livePresentation.hasThoughts || !message.hostToolEvents.isEmpty
                    || message.canonicalParts.contains { if case .tool = $0 { true } else { false } }
                let hasStarted = livePresentation.hasStartedText || hasSteps
                AppleReplyAttributionAccentContainer(attribution: message.replyAttribution) {
                    VStack(alignment: .leading, spacing: 8) {
                        HStack(alignment: .center, spacing: 8) {
                            if let attribution = message.replyAttribution, !attribution.isDefaultNola {
                                AppleReplyAttributionHeader(attribution: attribution, botIdentity: botIdentity)
                            } else {
                                AppleConversationSignature(botIdentity: botIdentity).accessibilityHidden(true)
                            }
                            if showsHeaderActivity {
                                IOSAssistantHeaderActivityBadge(
                                    hasResponseText: livePresentation.hasStartedText, modelRetry: hasSteps ? nil : modelRetry,
                                    compactDotOnly: hasStarted && (hasSteps || modelRetry == nil)
                                )
                            }
                            Spacer(minLength: 0)
                        }
                        .animation(.easeOut(duration: 0.16), value: showsHeaderActivity)
                        assistantMessage(livePresentation)
                    }
                }
            }
        }
        .frame(maxWidth: 760, alignment: .leading)
        .frame(maxWidth: .infinity, alignment: .center)
        .fullScreenCover(item: toolReaderPresentation) { selection in
            HostToolTextReader(snapshot: selection.snapshot, onClose: {
                if selectedToolReader?.id == selection.id { selectedToolReader = nil }
            })
        }
        .onChange(of: readingKey(""), initial: true) { _, owner in
            toolReaderOwner = owner; toolReaderActivation = UUID(); selectedToolReader = nil
            messageOutput = nil
            attachmentRead?.cancel()
            attachmentError = nil
            previewAttachment = nil
        }
        .onChange(of: message.canonicalParts.map(\.partID), initial: true) { _, ids in
            toolReaderPartIDs = Set(ids)
            if let selectedToolReader, !toolReaderPartIDs.contains(selectedToolReader.key.part) { self.selectedToolReader = nil }
        }
        .sheet(item: $messageEditorSource) { source in
            IOSMessageEditSheet(conversationID: source.conversationID, message: source.message, sourceRevision: source.sourceRevision, ownerIsRunning: ownerIsRunning, submit: onEditAndResend)
        }
        .onChange(of: conversationID) { _, _ in messageEditorSource = nil }
        .sheet(item: $messageOutput) { output in
            switch output.destination {
            case .raw: rawOutputSheet(output.text)
            case .share: ChatShareSheet(item: output.text)
            }
        }
        .sheet(item: $previewAttachment) { item in
            NavigationStack {
                ChatAttachmentQuickLook(url: item.url)
                    .navigationTitle(item.url.lastPathComponent)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L10n.close) { previewAttachment = nil } } }
            }
        }
        .onDisappear { copyFeedbackTask?.cancel(); showCopiedHint = false; attachmentRead?.cancel() }
        .alert(Text("chat.attachment.type.document"), isPresented: Binding(get: { attachmentError != nil }, set: { if !$0 { attachmentError = nil } })) {
            Button(L10n.close, role: .cancel) { attachmentError = nil }
        } message: { Text(verbatim: attachmentError ?? "") }
        .onChange(of: message.id) { _, _ in copyFeedbackTask?.cancel(); showCopiedHint = false }
        .environment(\.iosHostScreenshotPinnedSHA256, conversationHostPinnedSHA256)
        .environment(\.iosChatImageRemoteHostContext, conversationRemoteHostImageContext)
    }

    private func rawOutputSheet(_ text: String) -> some View {
        NavigationStack {
            ScrollView {
                Text(verbatim: text).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(20)
                    .accessibilityIdentifier("chat.message.raw.text")
            }
            .background(DesignTokens.backgroundColor)
            .navigationTitle(NSLocalizedString("chat.message.raw_output", value: "Raw Output", comment: "View raw markdown output"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { copyMessageToPasteboard(text) } label: {
                        Label(
                            showCopiedHint
                                ? NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint")
                                : NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"),
                            systemImage: showCopiedHint ? "checkmark" : "doc.on.doc"
                        )
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(L10n.close) { messageOutput = nil }.accessibilityIdentifier("chat.message.raw.close")
                }
            }
        }
    }

    private var effectiveConversationIDString: String? {
        if let cursorConv = message.canonicalJournalCursor?.identity.conversation_id.trimmingCharacters(in: .whitespacesAndNewlines), !cursorConv.isEmpty {
            return cursorConv
        }
        if let conversationID, conversationID == container.chatManager.currentConversationId,
           let remote = container.chatManager.v2SessionID, !remote.isEmpty { return remote }
        return conversationID?.uuidString
    }

    private var conversationHostPinnedSHA256: String? {
        hostPinnedSHA256 ?? container.chatManager.cachedHostPinnedSHA256(for: conversationID)
    }

    private var conversationRemoteHostImageContext: ChatRemoteHostImageContext {
        let manager = container.chatManager
        let activeModel = conversationID.flatMap { manager?.executionForConversation($0)?.selectedModelInfo }
            ?? (conversationID == nil || conversationID == manager?.currentConversationId ? manager?.selectedModelInfo : nil)
        let webModel = activeModel?.isWebBackend == true ? activeModel : nil
        return ChatRemoteHostImageContext(
            baseURL: webModel?.baseURL.flatMap(URL.init(string:)),
            token: nil,
            pinnedCertificateSHA256: webModel?.tlsCertificateSHA256 ?? conversationHostPinnedSHA256,
            conversationID: effectiveConversationIDString
        )
    }

    private func attachmentCardButton(
        name: String,
        subtitle: String?,
        iconName: String,
        iconBoxSize: CGFloat,
        iconCornerRadius: CGFloat,
        maxWidth: CGFloat,
        trailingIcon: String,
        disabled: Bool,
        action: @escaping () -> Void
    ) -> some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
        return Button(action: action) {
            HStack(spacing: 10) {
                Image(systemName: iconName)
                    .font(.system(size: 15, weight: .medium)).foregroundStyle(DesignTokens.primaryColor)
                    .frame(width: iconBoxSize, height: iconBoxSize)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: iconCornerRadius, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(.subheadline.weight(.medium)).foregroundStyle(.primary).lineLimit(1).truncationMode(.middle)
                    if let subtitle, !subtitle.isEmpty {
                        Text(subtitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                Image(systemName: trailingIcon).font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .frame(maxWidth: maxWidth, alignment: .leading)
            .background(DesignTokens.rowFillColor, in: shape)
            .overlay { shape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75) }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .disabled(disabled)
        .accessibilityLabel(String(format: NSLocalizedString("chat.attachment.open_format", value: "Open attachment %@", comment: "Open a chat attachment"), name))
    }

    private var userMessage: some View {
        HStack {
            Spacer(minLength: 56)
            VStack(alignment: .trailing, spacing: 5) {
                if !message.includeInContext {
                    Text(NSLocalizedString("chat.bubble.archived_to_session", value: "Archived to session memory", comment: "Message archived to session memory"))
                        .font(.caption2.weight(.semibold)).foregroundColor(DesignTokens.warningColor)
                }
                if !message.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    let bubbleShape = UnevenRoundedRectangle(topLeadingRadius: 20, bottomLeadingRadius: 20, bottomTrailingRadius: 6, topTrailingRadius: 20, style: .continuous)
                    ExpertMentionText(
                        text: message.content, mentions: message.expertMentions,
                        mentionTint: DesignTokens.userBubbleMentionColor,
                        renderText: { AnyView(SelectableMessageText(value: $0, userBubble: true)) }
                    )
                    .font(prose.bodyFont).fontDesign(nil)
                    .lineSpacing(prose.lineSpacing)
                    .foregroundColor(DesignTokens.userBubbleForegroundColor)
                    .multilineTextAlignment(.leading)
                    .padding(.horizontal, 16).padding(.vertical, 11)
                    .background(bubbleShape.fill(DesignTokens.userBubbleColor))
                    .overlay(bubbleShape.strokeBorder(DesignTokens.userBubbleBorderColor, lineWidth: 0.75))
                    .opacity(message.includeInContext ? 1 : 0.82)
                    .frame(maxWidth: 580, alignment: .trailing)
                }

                if !userAttachments.isEmpty {
                    VStack(alignment: .trailing, spacing: 6) {
                        ForEach(userAttachments) { attachment in
                            attachmentCardButton(
                                name: attachment.name, subtitle: attachment.detailLabel,
                                iconName: attachment.iconName, iconBoxSize: 28, iconCornerRadius: 7,
                                maxWidth: 360, trailingIcon: attachment.canOpen ? "chevron.forward" : "exclamationmark.circle",
                                disabled: !attachment.canOpen
                            ) {
                                openUserAttachment(attachment)
                            }
                        }
                    }
                }
                HStack(spacing: 2) {
                    let text = message.content.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !text.isEmpty { copyButton(text) }
                    quoteButton(text)
                    editMessageButton
                }
                .labelStyle(.iconOnly).buttonStyle(.plain).foregroundStyle(.secondary)
            }
        }
        .overlay(alignment: .topTrailing) { copiedHint }
    }

    @ViewBuilder private var editMessageButton: some View {
        if readOnlyHistoryOwner == nil && sourceAllowsEditing {
            Button(action: openMessageEditor) {
                messageActionImage("nola-edit").nolaTouchTarget()
            }
            .accessibilityLabel(String(localized: "chat.message.edit"))
            .disabled(ownerIsRunning)
            .accessibilityHint(ownerIsRunning ? String(localized: "chat.message.editWait") : "")
            .accessibilityIdentifier("chat.message.edit.\(message.id.uuidString.lowercased())")
        }
    }

    private func openMessageEditor() {
        let revision = conversationID.flatMap { try? container.applicationRuntime.loadConversationHeader(id: $0.uuidString)?.revision }
        let source = IOSMessageEditorSource(conversationID: conversationID, message: message, sourceRevision: revision)
        if let presentMessageEditor { presentMessageEditor(source) } else { messageEditorSource = source }
    }

    private static func localizedAttachmentSubtitle(operation: String?, mimeType: String?, filename: String) -> String {
        var parts: [String] = []
        if let op = operation?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !op.isEmpty {
            switch op {
            case "created", "create", "write", "written", "generated": parts.append(NSLocalizedString("chat.attachment.operation.created", value: "Created", comment: "Attachment created"))
            case "updated", "update", "edited", "modified": parts.append(NSLocalizedString("chat.attachment.operation.updated", value: "Updated", comment: "Attachment updated"))
            case "read", "opened": parts.append(NSLocalizedString("chat.attachment.operation.read", value: "Read", comment: "Attachment read"))
            default: parts.append(op)
            }
        }
        if let mime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !mime.isEmpty {
            let ext = URL(fileURLWithPath: filename).pathExtension.uppercased()
            if mime.hasPrefix("image/") {
                let base = NSLocalizedString("chat.attachment.type.image", value: "Image", comment: "Image type")
                parts.append(ext.isEmpty ? base : "\(base) (\(ext))")
            } else if mime == "application/pdf" {
                parts.append(NSLocalizedString("chat.attachment.type.pdf", value: "PDF Document", comment: "PDF type"))
            } else if mime.hasPrefix("text/") {
                parts.append(NSLocalizedString("chat.attachment.type.text", value: "Text File", comment: "Text type"))
            } else {
                parts.append(ext.isEmpty ? NSLocalizedString("chat.attachment.type.document", value: "Document", comment: "Document type") : ext)
            }
        }
        return parts.joined(separator: " · ")
    }

    private var userAttachments: [ChatMessageAttachment] {
        let originals = message.canonicalAttachments.filter(AppleConversationResource.isOriginal)
        if !originals.isEmpty {
            return originals.map { ChatMessageAttachment(id: $0.partID, name: $0.name, url: nil, sizeBytes: nil, original: $0) }
        }
        return ChatAttachmentMessagePayload.decode(from: message.metadata).enumerated().map { index, item in
            ChatMessageAttachment(id: "\(index):\(item.name)", name: item.name, url: item.url.flatMap(URL.init(string:)), sizeBytes: item.sizeBytes)
        }
    }

    private func openUserAttachment(_ item: ChatMessageAttachment) {
        attachmentRead?.cancel()
        let owner = readOnlyHistoryOwner ?? conversationID?.uuidString
        let runtime = container.applicationRuntime
        attachmentRead = Task { @MainActor in
            do {
                guard let owner else { throw IOSApplicationRuntimeError.invalidResponse }
                let url: URL
                if let part = item.original {
                    url = try await container.chatManager.conversationResource(part, conversationID: owner, runtime: runtime).url
                } else {
                    guard try runtime.conversationSourceOwner(conversationID: owner) == .local,
                          let file = item.url, file.isFileURL, file.host?.isEmpty != false,
                          let owned = ChatAttachmentStorage.existingURL(digest: file.deletingLastPathComponent().lastPathComponent,
                                                                       filename: item.name),
                          file.standardizedFileURL == owned.standardizedFileURL else { throw AppleAttachmentPipelineError.unavailable }
                    url = owned
                }
                try Task.checkCancellation()
                openAttachmentPreview(url)
            } catch { if !Task.isCancelled { attachmentError = error.localizedDescription } }
        }
    }

    private func readingKey(_ partID: String) -> IOSMessagePartReadingKey {
        .init(
            source: message.canonicalJournalCursor?.identity.source_store_epoch ?? container.applicationRuntime.databaseURL.path,
            conversation: readOnlyHistoryOwner ?? conversationID?.uuidString ?? "",
            message: canonicalMessageID, part: partID
        )
    }

    // A provisional stream can acquire a journal cursor when it is sealed.
    // Keep disclosure on the stable local row. Full-text readers separately
    // require the canonical source epoch and exact part above.
    private func disclosureKey(_ callID: String = "") -> IOSMessagePartReadingKey {
        .init(source: container.applicationRuntime.databaseURL.path,
              conversation: readOnlyHistoryOwner ?? conversationID?.uuidString ?? "",
              message: message.id.uuidString, part: callID)
    }

    private func toolExpansion(_ callID: String, technical: Bool) -> Binding<Bool> {
        let key = disclosureKey(callID)
        return Binding(get: { technical ? toolTechnicalReading[key] ?? false : toolReading[key] ?? false }, set: { value in
            if technical { toolTechnicalReading[key] = value } else { toolReading[key] = value }
            if value { processChoice = (disclosureKey(), true, false) }
        })
    }

    private var toolReaderPresentation: Binding<IOSMessageToolReaderSelection?> {
        let presentedID = selectedToolReader?.id
        return Binding(get: {
            guard let selected = selectedToolReader, selected.key == readingKey(selected.key.part),
                  message.canonicalParts.contains(where: { $0.partID == selected.key.part }) else { return nil }
            return selected
        }, set: { value in
            if value == nil, selectedToolReader?.id == presentedID { selectedToolReader = nil }
        })
    }

    private func toolReader(_ partID: String) -> Binding<HostToolTextSnapshot?> {
        let key = readingKey(partID), owner = readingKey(""), activation = toolReaderActivation
        return Binding(get: { selectedToolReader?.key == key ? selectedToolReader?.snapshot : nil }, set: { value in
            guard toolReaderOwner == owner, toolReaderActivation == activation, toolReaderPartIDs.contains(partID) else { return }
            if let value { selectedToolReader = IOSMessageToolReaderSelection(key: key, snapshot: value); processChoice = (disclosureKey(), true, false) }
            else if selectedToolReader?.key == key { selectedToolReader = nil }
        })
    }

    private func answerText(_ text: String, streaming: Bool) -> some View {
        ChatSmoothStreamingMarkdownView(content: text, isStreaming: streaming, showsActivity: false,
            conversationID: effectiveConversationIDString)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.assistant.answer")
    }

    private func canonicalSurface(for part: IOSConversationProjectionV1.Part) -> some View {
        IOSCanonicalMessageSurface(
            conversationID: conversationID, messageID: canonicalMessageID, part: part,
            allowsInteraction: surfaceInteractionsEnabled, readOnlyHistoryOwner: readOnlyHistoryOwner
        ).id(part.partID)
    }

    @ViewBuilder private func canonicalContent(_ part: IOSConversationProjectionV1.Part) -> some View {
        switch part {
        case .text(let text):
            if text.isDisclosed, !text.markdown.isEmpty { answerText(text.markdown, streaming: isStreaming && !text.isFinal) }
        case .uiSurface:
            canonicalSurface(for: part)
        case .compaction(let id, _, let title):
            Text(title).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                .accessibilityIdentifier("compaction-" + id)
        case .reasoning, .tool: EmptyView()
        case .error(_, _, let code, let displayKey, let recoverable):
            if code != "run_failed" || ChatResponseStatusPolicy.terminalState(message.metadata) != .failed {
                Label(ChatExecutionProcessPolicy.errorTitle(displayKey: displayKey), systemImage: "exclamationmark.circle").foregroundStyle(DesignTokens.dangerColor)
            }
            DisclosureGroup("chat.request.diagnostic_details") {
                LabeledContent("chat.part.diagnostic.code", value: code)
                LabeledContent("chat.part.diagnostic.display_key", value: displayKey)
                LabeledContent("chat.part.diagnostic.recoverable", value: recoverable ? L10n.yes : L10n.no)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).font(.caption2).textSelection(.enabled)
        case .attachment(let attachment):
            let previewURL = previewableCanonicalAttachmentURL(for: attachment.uri)
            let subtitle = Self.localizedAttachmentSubtitle(operation: attachment.operation, mimeType: attachment.mimeType, filename: attachment.name)
            let mime = attachment.mimeType?.lowercased() ?? ""
            let iconName = mime.hasPrefix("image/") ? "photo" : (mime.hasPrefix("video/") ? "film" : (mime == "application/pdf" ? "doc.richtext" : "doc.text"))
            VStack(alignment: .leading, spacing: 8) {
                ChatArtifactImagePreview(uri: attachment.uri, mimeType: attachment.mimeType, conversationID: effectiveConversationIDString, artifactID: attachment.attachmentID, altText: attachment.name)
                if let previewURL {
                    attachmentCardButton(name: attachment.name, subtitle: subtitle, iconName: iconName, iconBoxSize: 30, iconCornerRadius: 8, maxWidth: 380, trailingIcon: "chevron.forward", disabled: false) {
                        openAttachmentPreview(previewURL)
                    }
                } else {
                    VStack(alignment: .leading, spacing: 2) {
                        Label(attachment.name, systemImage: iconName)
                        if !subtitle.isEmpty { Text(subtitle).foregroundStyle(.secondary) }
                        Text(attachment.uri).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                    }.font(.caption)
                }
            }
        }
    }

    private func openAttachmentPreview(_ url: URL) {
        if let openAttachmentInInspector { openAttachmentInInspector.wrappedValue = url }
        else { previewAttachment = ChatAttachmentPreviewItem(url: url) }
    }

    private func previewableCanonicalAttachmentURL(for uri: String) -> URL? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let url = URL(string: trimmed), url.isFileURL { return FileManager.default.fileExists(atPath: url.path) ? url : nil }
        if trimmed.hasPrefix("/") { return FileManager.default.fileExists(atPath: trimmed) ? URL(fileURLWithPath: trimmed) : nil }
        return nil
    }

    private func activityRow(
        _ parts: [IOSConversationProjectionV1.Part], presentation: ChatAssistantPresentation
    ) -> some View {
        let owner = disclosureKey()
        let choice = processChoice.flatMap { $0.owner == owner ? $0 : nil }
        let preview = choice?.preview ?? true
        let calls = max(message.hostToolEvents.count, parts.filter { if case .tool = $0 { true } else { false } }.count)
        let expanded = Binding<Bool>(get: {
            CorePresentationPolicy.replyDetailsOpen(
                live: presentation.active, answered: presentation.hasStartedText,
                reasoning: presentation.hasThoughts, calls: calls, choice: choice?.open
            )
        }, set: { open in
            processChoice = (owner, open, !open && preview)
        })
        return ChatCanonicalExecutionProcess(
            parts: parts, events: message.hostToolEvents, activities: message.traceActivities,
            isLive: presentation.active, activity: presentation.activity,
            currentToolCallID: message.metadata[ChatConversationSurfaceMeta.currentToolCallIDKey],
            additionalReasoning: presentation.additionalReasoning, progressText: presentation.progressText,
            previewOnly: preview, activeReasoning: presentation.activeReasoning,
            activityTitle: presentation.activityTitle, hasPendingUserQuestion: hasPendingUserQuestion,
            hasPendingPermission: awaitingApproval,
            expanded: expanded,
            toolExpanded: { toolExpansion($0, technical: false) },
            technicalExpanded: { toolExpansion($0, technical: true) },
            reader: toolReader
        )
    }

    /// Only the first empty-to-visible edge of a live reply animates. A
    /// StreamReset, a journal taking over a provisional answer, or another
    /// paragraph in the same message must not replay the entrance.
    private func assistantContent(_ presentation: ChatAssistantPresentation) -> some View {
        let reveal = presentation.active && presentation.hasStartedText && revealedReplyID != message.id
        let primaryProse = presentation.primarySingleAnswerProse
        return VStack(alignment: .leading, spacing: 5) {
            if let leadingProcess = presentation.leadingProcessSegment {
                activityRow(leadingProcess.parts, presentation: presentation)
                    .transition(ReasoningMotion.answer)
            }
            if let primaryProse {
                answerText(primaryProse.markdown, streaming: primaryProse.streaming)
                    .transition(ReasoningMotion.answer)
            } else {
                ForEach(presentation.nonLeadingSegments) { segment in
                    if segment.kind == .process {
                        activityRow(segment.parts, presentation: presentation)
                            .transition(ReasoningMotion.answer)
                    } else {
                        ForEach(segment.parts, id: \.partID) { part in
                            canonicalContent(part)
                        }
                        .transition(segment.parts.first?.partID == presentation.firstTextID ? ReasoningMotion.answer : .identity)
                    }
                }
                if !presentation.fallbackText.isEmpty {
                    answerText(presentation.fallbackText, streaming: presentation.active)
                        .transition(ReasoningMotion.answer)
                }
            }
        }
        .animation(reveal ? ReasoningMotion.handoff : nil, value: presentation.hasStartedText)
        .onChange(of: presentation.hasStartedText, initial: true) { _, visible in
            if visible && presentation.active && revealedReplyID != message.id { revealedReplyID = message.id }
        }
    }

    private func assistantMessage(_ presentation: ChatAssistantPresentation) -> some View {
        VStack(alignment: .leading, spacing: 5) {
            if !message.includeInContext {
                Text(NSLocalizedString("chat.bubble.archived_to_session", value: "Archived to session memory", comment: "Message archived to session memory"))
                    .font(.caption2.weight(.semibold)).foregroundColor(DesignTokens.warningColor)
            }
            assistantContent(presentation)
            if let terminalState = ChatResponseStatusPolicy.terminalState(message.metadata) {
                Label(
                    terminalState == .failed ? ChatResponseStatusPolicy.failedSummary(for: message) : NSLocalizedString("chat.response.cancelled", value: "Response stopped", comment: "Visible cancellation"),
                    systemImage: terminalState == .failed ? "exclamationmark.circle" : "stop.circle"
                )
                .font(.callout).foregroundStyle(terminalState == .failed ? DesignTokens.dangerColor : Color.secondary)
                .accessibilityIdentifier("chat.assistant.terminal")
            }
            if !isStreaming && !hasPendingUserQuestion && !awaitingApproval {
                let text = presentation.textForActions(in: message)
                if !text.isEmpty || retry != nil {
                    assistantActionRow(text).transition(.opacity)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 4).padding(.vertical, 8)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.bubble")
        .accessibilityValue(message.metadata[ChatConversationSurfaceMeta.stateKey] ?? (isStreaming ? "streaming" : "completed"))
        .overlay(alignment: .topLeading) { copiedHint.padding(.leading, 4) }
    }

    /// A chat whose owner is unknown cannot replace a finished reply: the question would be there
    /// twice, so only a reply that failed can be asked for again.
    private var retry: (() -> Void)? {
        guard !ownerIsRunning, sourceAllowsEditing || ChatResponseStatusPolicy.terminalState(message.metadata) != nil else { return nil }
        return onRetry
    }

    private var retryActionTitle: String {
        (isLatestAssistant && !isStreaming && ChatResponseStatusPolicy.terminalState(message.metadata) == nil)
            ? String(localized: "chat.message.regenerate", defaultValue: "Regenerate")
            : NSLocalizedString("common.retry", value: "Retry", comment: "Retry assistant response")
    }

    private func messageActionImage(_ asset: String) -> some View {
        Image(asset).renderingMode(.template).resizable().scaledToFit()
            .frame(width: messageIconSize, height: messageIconSize)
            .foregroundStyle(DesignTokens.secondaryContentColor)
    }

    private func actionIconButton(asset: String, label: String, identifier: String, action: @escaping () -> Void) -> some View {
        Button { NolaHaptics.selection(); action() } label: {
            messageActionImage(asset).nolaTouchTarget()
        }
        .buttonStyle(.nolaTactileControl).disabled(isStreaming)
        .accessibilityLabel(label).accessibilityIdentifier(identifier)
    }

    @ViewBuilder private func quoteButton(_ text: String) -> some View {
        if readOnlyHistoryOwner == nil, let onQuote, !text.isEmpty {
            actionIconButton(asset: "nola-quote", label: String(localized: "chat.message.quote"), identifier: "chat.message.quote.\(message.id.uuidString.lowercased())") {
                onQuote(text)
            }
        }
    }

    private func assistantActionRow(_ text: String) -> some View {
        let lowerID = message.id.uuidString.lowercased()
        return HStack(spacing: 2) {
            if !text.isEmpty {
                copyButton(text).labelStyle(.iconOnly).disabled(isStreaming)
                actionIconButton(asset: "nola-code", label: NSLocalizedString("chat.message.raw_output", value: "Raw Output", comment: "View raw markdown output"), identifier: "chat.message.raw.\(lowerID)") {
                    messageOutput = MessageOutput(destination: .raw, text: text)
                }
            }
            quoteButton(text)
            if !text.isEmpty {
                actionIconButton(asset: "nola-share", label: NSLocalizedString("chat.message.share", value: "Share", comment: "Share chat message"), identifier: "chat.message.share.\(lowerID)") {
                    messageOutput = MessageOutput(destination: .share, text: text)
                }
            }
            if let retry {
                actionIconButton(asset: "nola-refresh", label: retryActionTitle, identifier: "chat.message.retry.\(lowerID)", action: retry)
            }
        }
        .font(.caption).padding(.top, 2)
    }

    private func copyButton(_ text: String) -> some View {
        Button { copyMessageToPasteboard(text) } label: {
            Label {
                Text(NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"))
            } icon: {
                messageActionImage(showCopiedHint ? "nola-check" : "nola-copy")
            }
            .font(.body).foregroundStyle(DesignTokens.secondaryContentColor).nolaTouchTarget()
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier("chat.message.copy.\(message.id.uuidString.lowercased())")
        .accessibilityLabel(showCopiedHint ? NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint") : NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"))
    }

    @ViewBuilder private var copiedHint: some View {
        if showCopiedHint {
            Label(NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint"), systemImage: "checkmark")
                .font(.caption.weight(.semibold)).foregroundStyle(.primary)
                .padding(.horizontal, 10).padding(.vertical, 6)
                .background(DesignTokens.elevatedColor, in: Capsule())
                .overlay(Capsule().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                .transition(.opacity.combined(with: .scale(scale: 0.96)))
        }
    }

    private func copyMessageToPasteboard(_ text: String) {
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        UIPasteboard.general.string = text
        guard UIPasteboard.general.string == text else {
            if messageOutput == nil { messageOutput = MessageOutput(destination: .raw, text: text) }
            return
        }
        NolaHaptics.success()
        copyFeedbackTask?.cancel()
        withAnimation(.easeOut(duration: 0.12)) { showCopiedHint = true }
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.8)) } catch { return }
            withAnimation(.easeIn(duration: 0.16)) { showCopiedHint = false }
        }
    }
}

private struct ChatMessageAttachment: Identifiable {
    let id: String
    let name: String
    let url: URL?
    let sizeBytes: Int64?
    var original: AppleConversationResource.Part? = nil
    var canOpen: Bool { original != nil || url != nil }

    var iconName: String { ["png", "jpg", "jpeg", "gif", "heic", "webp"].contains(URL(fileURLWithPath: name).pathExtension.lowercased()) ? "photo" : "doc.text" }
    var sizeLabel: String? { sizeBytes.map { ByteCountFormatter.string(fromByteCount: $0, countStyle: .file) } }
    var detailLabel: String? {
        let fileType = URL(fileURLWithPath: name).pathExtension.uppercased()
        let joined = [fileType.isEmpty ? nil : fileType, sizeLabel].compactMap { $0 }.joined(separator: " · ")
        return joined.isEmpty ? nil : joined
    }
}

private struct ChatAttachmentPreviewItem: Identifiable {
    let id = UUID()
    let url: URL
}

struct ChatAttachmentQuickLook: UIViewControllerRepresentable {
    let url: URL

    func makeCoordinator() -> Coordinator { Coordinator(url: url) }
    func makeUIViewController(context: Context) -> QLPreviewController {
        let controller = QLPreviewController()
        controller.dataSource = context.coordinator
        return controller
    }
    func updateUIViewController(_ controller: QLPreviewController, context: Context) {
        context.coordinator.url = url
        controller.reloadData()
    }

    final class Coordinator: NSObject, QLPreviewControllerDataSource {
        var url: URL
        init(url: URL) { self.url = url }
        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }
        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem { url as NSURL }
    }
}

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

extension Notification.Name {
    static let chatTaskResultRequested = Notification.Name("Nola.Chat.TaskResultRequested")
    static let chatCompactionSourceRequested = Notification.Name("Nola.Chat.CompactionSourceRequested")
}

struct IOSCompactionSourceRequest: Equatable, Sendable {
    let conversationID: UUID
    let compactionPartID: String
    let sourceItemIDs: [String]
    let sourceFingerprint: String
}

private struct IOSCompactionSourceLink: Identifiable {
    let id: String
    let summary: String
    let sourceItemIDs: [String]
    let sourceFingerprint: String
}

struct IOSModelAttemptDisclosure: Identifiable {
    let id: String
    let presentation: AppleModelAttemptPresentation
    let failure: String
    init(_ value: IOSConversationProjectionV1.ModelAttemptPart) {
        id = value.partID
        presentation = .init(state: value.state.rawValue, provider: value.provider, model: value.model,
            successorAttemptID: value.fallbackAttemptID, successorProvider: value.fallbackProvider, successorModel: value.fallbackModel)
        failure = value.failure.message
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
    @State private var showAnswerContextDetails = false
    @State private var showPersonalIntelligence = false
    @State private var previewAttachment: ChatAttachmentPreviewItem?
    @State private var attachmentRead: Task<Void, Never>?
    @State private var attachmentError: String?
    @State private var historicalDetail: IOSHistoricalPartRequest?
    @State private var liveSourceReferences: [ChatSourceReference] = []
    // Retain the outgoing detail layout while the disclosure animates closed.
    @State private var processChoice: (owner: IOSMessagePartReadingKey, open: Bool, preview: Bool)?
    @State private var revealedReplyID: UUID?
    @State private var toolReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var toolTechnicalReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var selectedToolReader: IOSMessageToolReaderSelection?
    @State private var toolReaderOwner: IOSMessagePartReadingKey?
    @State private var toolReaderActivation = UUID()
    @State private var toolReaderPartIDs: Set<String> = []
    @State private var showsAllSources = false
    @State private var sourceDetails: ChatSourceReference?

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
                let references = displayedSourceReferences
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
                        if !references.isEmpty {
                            sourceReferenceCards(references).transition(.opacity)
                        }
                    }
                }
                .animation(DesignTokens.streamRevealAnimation, value: references.map(\.id))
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
        .sheet(item: $historicalDetail) { request in IOSHistoricalPartDetail(request: request).id(request.id) }
        .task(id: historicalDetailIsValid) {
            guard !historicalDetailIsValid else { return }
            await Task.yield()
            if !Task.isCancelled { historicalDetail = nil }
        }
        .sheet(isPresented: $showPersonalIntelligence) {
            NavigationStack { PersonalIntelligenceDashboardView(showsCloseButton: true) }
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
        .onReceive(NotificationCenter.default.publisher(for: .chatAgentSourceReferencesDidChange)) { notification in
            guard isLatestAssistant, let references = notification.object as? [ChatSourceReference], references != liveSourceReferences else { return }
            liveSourceReferences = references
        }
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

    private var historicalDetailIsValid: Bool { historicalDetail.map { historicalRequests.contains($0) } ?? true }

    private var historicalRequests: [IOSHistoricalPartRequest] {
        message.canonicalParts.compactMap { part in
            guard case .historical(_, _, let projection) = part, projection.needsHistoricalDetail else { return nil }
            return IOSHistoricalPartRequest(projection)
        }
    }

    private var displayedSourceReferences: [ChatSourceReference] {
        if !message.canonicalParts.isEmpty { return IOSConversationProjectionPresenter.sourceReferences(from: message.canonicalParts) }
        let persisted = ChatSourceReference.decodeFromConversationMeta(message.metadata)
        if message.canonicalEventSequence != nil || !message.sourceReferences.isEmpty { return message.sourceReferences }
        return isLatestAssistant && !liveSourceReferences.isEmpty ? liveSourceReferences : persisted
    }

    private func sourceReferenceCards(_ references: [ChatSourceReference]) -> some View {
        let unique = ChatSourceReference.bibliography(references)
        let cardShape = RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                Image(systemName: "doc.text.magnifyingglass").font(.caption2.weight(.medium))
                Text(NSLocalizedString("chat.sources.title", value: "Sources", comment: "Bibliography"))
                Text(unique.count, format: .number).monospacedDigit()
            }
            .font(.caption.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)

            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(unique.prefix(showsAllSources ? unique.count : 3).enumerated()), id: \.element.id) { index, reference in
                    let hostLabel = reference.webURL?.host()
                    HStack(spacing: 8) {
                        Button {
                            if let webURL = reference.webURL { UIApplication.shared.open(webURL, options: [:]) } else { sourceDetails = reference }
                        } label: {
                            HStack(spacing: 8) {
                                Text(verbatim: "[\(index + 1)]").font(.caption.weight(.semibold)).monospacedDigit().foregroundStyle(DesignTokens.secondaryContentColor)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(verbatim: reference.displayTitle).underline(hostLabel != nil).font(.footnote.weight(.medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                                    if let hostLabel, !hostLabel.isEmpty {
                                        Text(verbatim: hostLabel).font(.caption2).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1)
                                    }
                                }
                                Spacer(minLength: 4)
                            }
                            .padding(.leading, 10).padding(.vertical, 7).frame(maxWidth: .infinity, alignment: .leading).nolaTouchTarget()
                        }
                        .buttonStyle(.plain)
                        Button { sourceDetails = reference } label: {
                            Image(systemName: "info.circle").font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                                .nolaTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Text("chat.request.diagnostic_details"))
                    }
                    .padding(.trailing, 4)
                    .background(cardShape.fill(colorScheme == .dark ? Color.white.opacity(0.06) : DesignTokens.surfaceColor))
                    .overlay(cardShape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                }
                if unique.count > 3 {
                    Button { showsAllSources.toggle() } label: {
                        (showsAllSources ? Text("chat.sources.fewer") : Text("chat.sources.all"))
                            .font(.caption.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
                            .nolaTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("chat.sources.toggle")
                }
            }
        }
        .padding(.top, 2)
        .onChange(of: message.id) { _, _ in showsAllSources = false; sourceDetails = nil }
        .sheet(item: $sourceDetails) { reference in
            NavigationStack {
                Form {
                    Group {
                        Text(reference.displayTitle)
                        Text(reference.uri).font(.caption).textSelection(.enabled)
                        if let location = reference.location?.displayText { Text(location).font(.caption) }
                        if let memory = reference.memoryUsage { Text(memory.displayMetadata.joined(separator: " · ")).font(.caption) }
                        if let start = reference.rangeStart { Text(verbatim: "[\(start), \(reference.rangeEnd ?? start))").font(.caption) }
                    }
                    .listRowBackground(DesignTokens.cardBackgroundColor)
                    .listRowSeparatorTint(DesignTokens.borderColor)
                }
                .nolaGroupedSurface()
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button("common.done") { sourceDetails = nil } } }
            }.presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
        }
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

    @ViewBuilder private func modelAttemptCard(_ attempt: IOSModelAttemptDisclosure) -> some View {
        let isTerminalCancelled = attempt.presentation.kind == .cancelled && ChatResponseStatusPolicy.terminalState(message.metadata) == .cancelled
        let tint: Color = attempt.presentation.isFailure ? DesignTokens.dangerColor : .secondary
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: attempt.presentation.symbolName).font(.caption.weight(.semibold)).foregroundStyle(tint)
            VStack(alignment: .leading, spacing: 3) {
                if isTerminalCancelled {
                    DisclosureGroup("chat.request.diagnostic_details") {
                        Text(attempt.presentation.modelName).textSelection(.enabled)
                        if !attempt.failure.isEmpty { Text(verbatim: attempt.failure).textSelection(.enabled) }
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).font(.caption2)
                } else {
                    Text(attempt.presentation.title()).font(.caption.weight(.semibold))
                    Text(attempt.presentation.modelName).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                }
                if attempt.presentation.kind != .cancelled && !attempt.failure.isEmpty {
                    if attempt.presentation.hasSuccessor {
                        DisclosureGroup("chat.request.diagnostic_details") { Text(verbatim: attempt.failure).textSelection(.enabled) }
                            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text(verbatim: attempt.failure).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                }
                if let nextModel = attempt.presentation.successorModelName {
                    Text(verbatim: nextModel).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                }
            }
        }
        .padding(9).frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.06), in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous).stroke(tint.opacity(0.18), lineWidth: 0.5) }
    }

    @ViewBuilder private func compactionSource(_ link: IOSCompactionSourceLink) -> some View {
        Button {
            guard let conversationID else { return }
            NotificationCenter.default.post(
                name: .chatCompactionSourceRequested,
                object: IOSCompactionSourceRequest(conversationID: conversationID, compactionPartID: link.id, sourceItemIDs: link.sourceItemIDs, sourceFingerprint: link.sourceFingerprint)
            )
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                Label(String(format: NSLocalizedString("chat.compaction.show_sources_format", value: "Show original context (%d items)", comment: "Jump from a compaction summary to its canonical source items"), link.sourceItemIDs.count), systemImage: "arrow.up.backward.and.arrow.down.forward")
                Text(link.summary).lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(NolaSecondaryButtonStyle()).font(.caption).disabled(conversationID == nil)
        .accessibilityIdentifier("compaction-sources-" + link.id)
    }

    private func taskProjection(_ taskID: String?) -> AgentCoreTaskProjection? {
        guard let projection = message.taskProjection else { return nil }
        guard let taskID else { return projection }
        guard let task = projection.tasks[taskID] else { return nil }
        return .init(revision: projection.revision, order: [taskID], tasks: [taskID: task], guidance: (projection.guidance?[taskID]).map { [taskID: $0] })
    }

    private var taskControlParts: [IOSConversationProjectionV1.TaskControlPart] {
        message.canonicalParts.compactMap { if case .taskControl(let value) = $0 { return value }; return nil }
    }

    @ViewBuilder private func taskPresentation(_ taskID: String?) -> some View {
        if let projection = taskProjection(taskID), !projection.tasks.isEmpty {
            let execution = conversationID.flatMap { container.chatManager.executionForConversation($0) }
            ChatCoreTaskProjectionView(
                projection: projection,
                parentConversationID: conversationID?.uuidString,
                showsSummary: taskID.map { ChatExecutionProcessPolicy.taskControlShowsSummary(taskID: $0, parts: message.canonicalParts) } ?? true,
                controls: readOnlyHistoryOwner != nil ? [] : taskControlParts,
                onOpenResult: { NotificationCenter.default.post(name: .chatTaskResultRequested, object: $0) },
                onCancel: { taskID in
                    guard let execution, let task = projection.tasks[taskID], execution.agentTaskProjection.tasks[taskID] == task,
                          let parentRunID = taskControlParts.first(where: { $0.taskID == taskID && $0.supportsCancellation })?.parentRunID else { return }
                    execution.cancelAgentTask(taskID, parentRunID: parentRunID)
                },
                onSendGuidance: { taskID, guidance in
                    guard let execution, let task = projection.tasks[taskID], execution.agentTaskProjection.tasks[taskID] == task,
                          let parentRunID = taskControlParts.first(where: { $0.taskID == taskID && $0.supportsGuidance })?.parentRunID else { return }
                    execution.sendAgentTaskGuidance(taskID, parentRunID: parentRunID, message: guidance)
                }
            )
            .padding(.bottom, 4)
        }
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
        case .historical(_, _, let history):
            if history.uiSurfaceReference != nil {
                canonicalSurface(for: part)
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    if let preview = history.timelineText, !preview.isEmpty { Text(preview).font(.callout).textSelection(.enabled) }
                    if history.needsHistoricalDetail, let request = IOSHistoricalPartRequest(history) {
                        Button { historicalDetail = request } label: {
                            Label(IOSHistoricalDetailPresentation.detailTitle(for: request.kind), systemImage: "doc.text.magnifyingglass")
                        }.font(.caption).accessibilityIdentifier("history-detail-" + request.owner.partID)
                    } else if let reason = history.status.reason, !reason.isEmpty {
                        Text(reason).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
        case .modelAttempt(let value): modelAttemptCard(IOSModelAttemptDisclosure(value))
        case .journalDetail(let id, _, let kind, let title, let content):
            VStack(alignment: .leading, spacing: 4) {
                Text(title.isEmpty ? (kind == "historical" ? String(localized: "Historical details") : String(localized: "Progress")) : title)
                    .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                if !content.isEmpty { Text(content).font(.callout).textSelection(.enabled) }
            }.accessibilityIdentifier("journal-detail-" + id)
        case .source, .citation, .reasoning, .tool: EmptyView()
        case .taskControl(let value):
            if taskProjection(value.taskID) != nil { taskPresentation(value.taskID) }
            else { Label(String(localized: "chat.task.details_unavailable"), systemImage: "exclamationmark.circle").font(.caption).foregroundStyle(.secondary) }
        case .task(_, _, let taskID, let title, let state, let progress, let step, let result, _):
            let task = message.taskProjection?.tasks[taskID]
            let waiting = !ChatExecutionProcessPolicy.isTerminal(state) && task?.waitingForCoordinator == true
            let stallKind = waiting ? nil : ChatTaskStallPresentation.kind(forStep: step)
            VStack(alignment: .leading, spacing: 4) {
                Label(task?.verificationTitle(locale: locale) ?? ChatExecutionProcessPolicy.displayTitle(title, fallbackKey: "chat.part.task"), systemImage: stallKind?.iconName ?? "checklist")
                    .foregroundStyle(stallKind?.tint ?? .primary)
                AppleTaskAssignmentLabel(detail: task?.assignmentDetail(locale: locale))
                if waiting {
                    IOSCoordinatorWaitStatus()
                } else {
                    Text(ChatExecutionProcessPolicy.activityTitle(state)).font(.caption).foregroundStyle(.secondary)
                }
                if !waiting, !ChatExecutionProcessPolicy.isTerminal(state) {
                    if let stallKind {
                        Label(stallKind.displayMessage(statusMessage: nil), systemImage: stallKind.iconName).font(.caption).foregroundStyle(stallKind.tint)
                    } else if let step, !step.isEmpty { Text(step).font(.caption) }
                    if let progress { ProgressView(value: progress) }
                }
                if let result, !result.isEmpty {
                    DisclosureGroup("chat.request.diagnostic_details") { LabeledContent("chat.part.diagnostic.result_reference", value: result) }
                        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).font(.caption2).textSelection(.enabled)
                }
            }
        case .skill(_, _, _, let skillID, let name, _, let state, let turns, let tools, let millis, _, let failure):
            IOSSkillSummary(skillID: skillID, name: name, state: state, live: isStreaming, turns: turns, tools: tools, millis: millis, failure: failure)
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
        case .compaction(let id, _, let summary, let items, let fingerprint, _, _):
            if !items.isEmpty { compactionSource(.init(id: id, summary: summary, sourceItemIDs: items, sourceFingerprint: fingerprint)) }
            else { Text(summary).font(.caption).textSelection(.enabled) }
        case .uiAction(let action):
            Label(action.summary, systemImage: "hand.tap").font(.caption).foregroundStyle(.secondary)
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
            if message.canonicalParts.isEmpty { taskPresentation(nil) }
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
                answerContextFooter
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

    @ViewBuilder private var answerContextFooter: some View {
        let basis = answerBasisIdentifiers
        let learnedCount = Int(message.metadata["nola.learnedCount"] ?? "") ?? 0
        if !basis.isEmpty || learnedCount > 0 {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    if !basis.isEmpty {
                        Button { withAnimation(DesignTokens.disclosureAnimation) { showAnswerContextDetails.toggle() } } label: {
                            HStack(spacing: 5) {
                                Text(basis.map(answerSourceLabel).joined(separator: " · ")).lineLimit(1)
                                Image(systemName: showAnswerContextDetails ? "chevron.up" : "chevron.down").font(.system(size: 8, weight: .bold))
                            }
                            .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                            .padding(.horizontal, 9).padding(.vertical, 6)
                            .background(Color.primary.opacity(0.045), in: Capsule())
                        }
                        .buttonStyle(NolaActionButtonStyle())
                    }
                    if learnedCount > 0 {
                        Button { showPersonalIntelligence = true } label: {
                            Label(String(format: NSLocalizedString("chat.answer.memory_updates", value: "%d memory updates", comment: "Count of memory updates learned from an answer"), learnedCount), systemImage: "brain.head.profile")
                                .font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                                .padding(.horizontal, 9).padding(.vertical, 6)
                                .background(DesignTokens.primaryColor.opacity(0.08), in: Capsule())
                        }
                        .buttonStyle(NolaActionButtonStyle())
                    }
                }
                if showAnswerContextDetails {
                    VStack(alignment: .leading, spacing: 7) {
                        Text(NSLocalizedString("chat.answer.basis_detail", value: "Only sources that were included in this answer are shown.", comment: "Answer basis detail"))
                            .font(.caption).foregroundStyle(.secondary)
                        ForEach(basis, id: \.self) { source in
                            Label(answerSourceLabel(source), systemImage: answerSourceIcon(source)).font(.caption.weight(.medium)).foregroundStyle(.primary)
                        }
                        if let preview = message.metadata["nola.learnedPreview"], !preview.isEmpty {
                            Text("“\(preview)”").font(.caption).foregroundStyle(.secondary).lineLimit(3)
                        }
                    }
                    .padding(11).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .nolaDisclosureTransition()
                }
            }
            .padding(.top, 6)
        }
    }

    private var answerBasisIdentifiers: [String] {
        var seen = Set<String>()
        return (message.metadata["nola.answerBasis"] ?? "").split(separator: ",").map(String.init)
            .filter { !$0.isEmpty && !($0 == "tools" && !message.hostToolEvents.isEmpty) && seen.insert($0).inserted }
    }

    private func answerSourceLabel(_ source: String) -> String {
        switch source {
        case "file": return NSLocalizedString("chat.answer.source.file", value: "File", comment: "Answer source: uploaded file")
        case "memory": return NSLocalizedString("chat.answer.source.memory", value: "Personal memory", comment: "Answer source: personal memory")
        case "knowledge": return NSLocalizedString("chat.answer.source.knowledge", value: "Knowledge", comment: "Answer source: connected knowledge")
        case "skills": return NSLocalizedString("chat.answer.source.skills", value: "Skills", comment: "Answer source: enabled skills")
        case "tools": return NSLocalizedString("chat.answer.source.tools", value: "Tool results", comment: "Answer source: tool results")
        default: return source.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    private func answerSourceIcon(_ source: String) -> String {
        switch source {
        case "file": return "doc.text"
        case "memory": return "brain.head.profile"
        case "knowledge": return "books.vertical"
        case "skills": return "shippingbox"
        case "tools": return "wrench.and.screwdriver"
        default: return "link"
        }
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

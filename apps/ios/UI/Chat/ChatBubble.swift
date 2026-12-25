// SPDX-License-Identifier: Apache-2.0
import SwiftUI
import UIKit
import Combine
import QuickLook

enum IOSChatProseMetrics {
    static var lineSpacing: CGFloat {
        max(0, UIFontMetrics(forTextStyle: .body).scaledValue(for: 30.5) - UIFont.preferredFont(forTextStyle: .body).lineHeight)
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
    @Entry var iosExpertReplyAvailableWidth: CGFloat? = nil
    @Entry var iosCompactExpertReply = false
    @Entry var iosOpenAttachmentPreview: Binding<URL?>? = nil
}

struct ChatBubble: View {
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.iosExpertReplyAvailableWidth) private var expertReplyAvailableWidth
    @Environment(\.iosCompactExpertReply) private var compactExpertReply
    @Environment(\.iosSourceAllowsMessageEditing) private var sourceAllowsEditing
    @Environment(\.iosOpenAttachmentPreview) private var openAttachmentInInspector

    let conversationID: UUID?
    let message: ChatMessage
    let isLatestAssistant: Bool
    let isStreaming: Bool
    let isRetrieving: Bool
    let pendingHostPermissionRequest: HostAgentPermissionRequest?
    let onHostPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    var assistantBubbleFill: Color? = nil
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
    @State private var showManualCopy = false
    @State private var showCopiedHint = false
    @State private var copyFeedbackTask: Task<Void, Never>?
    @State private var showAnswerContextDetails = false
    @State private var showPersonalIntelligence = false
    @State private var previewAttachment: ChatAttachmentPreviewItem?
    @State private var historicalDetail: IOSHistoricalPartRequest?
    @State private var liveSourceReferences: [ChatSourceReference] = []
    @State private var processReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var toolReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var toolTechnicalReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var selectedToolReader: IOSMessageToolReaderSelection?
    @State private var toolReaderOwner: IOSMessagePartReadingKey?
    @State private var toolReaderActivation = UUID()
    @State private var toolReaderPartIDs: Set<String> = []
    @State private var showsAllSources = false
    @State private var sourceDetails: ChatSourceReference?

    private var expertHorizontalPadding: CGFloat { compactExpertReply ? 12 : 14 }
    private var canonicalMessageID: String { message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString }

    private func expertTextWidth(_ text: String) -> CGFloat? {
        guard assistantBubbleFill != nil, let available = expertReplyAvailableWidth else { return nil }
        let maximum = max(24, available - expertHorizontalPadding * 2)
        guard text.utf8.count <= 1024, !text.contains("\n") else { return maximum }
        let blocks = ChatMarkdownBlockParser.parse(text)
        guard blocks.count == 1, let block = blocks.first, case .paragraph = block else { return maximum }
        let measured = (text as NSString).size(withAttributes: [.font: UIFont.preferredFont(forTextStyle: .body)]).width
        return min(maximum, max(32, ceil(measured * 1.12) + 4))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if message.role == .user {
                userMessage
            } else {
                AppleReplyAttributionAccentContainer(attribution: message.replyAttribution) {
                    VStack(alignment: .leading, spacing: 8) {
                        if let attribution = message.replyAttribution, !attribution.isDefaultNola {
                            AppleReplyAttributionHeader(attribution: attribution, botIdentity: botIdentity)
                        } else if assistantBubbleFill == nil {
                            AppleConversationSignature(botIdentity: botIdentity).accessibilityHidden(true)
                        }
                        assistantMessage
                        if !displayedSourceReferences.isEmpty {
                            sourceReferenceCards(displayedSourceReferences).transition(.opacity)
                        }
                    }
                }
                .animation(DesignTokens.streamRevealAnimation, value: displayedSourceReferences.map(\.id))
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
        }
        .onChange(of: message.canonicalParts.map(\.partID), initial: true) { _, ids in
            toolReaderPartIDs = Set(ids)
            if let selectedToolReader, !toolReaderPartIDs.contains(selectedToolReader.key.part) { self.selectedToolReader = nil }
        }
        .sheet(item: $messageEditorSource) { source in
            IOSMessageEditSheet(conversationID: source.conversationID, message: source.message, sourceRevision: source.sourceRevision, ownerIsRunning: ownerIsRunning, submit: onEditAndResend)
        }
        .onChange(of: conversationID) { _, _ in messageEditorSource = nil }
        .sheet(isPresented: $showManualCopy) { rawOutputSheet }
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
        .onDisappear { copyFeedbackTask?.cancel(); showCopiedHint = false }
        .onChange(of: message.id) { _, _ in copyFeedbackTask?.cancel(); showCopiedHint = false }
        .onReceive(NotificationCenter.default.publisher(for: .chatAgentSourceReferencesDidChange)) { notification in
            guard isLatestAssistant, let references = notification.object as? [ChatSourceReference], references != liveSourceReferences else { return }
            liveSourceReferences = references
        }
        .environment(\.iosHostScreenshotPinnedSHA256, conversationHostPinnedSHA256)
        .environment(\.iosChatImageRemoteHostContext, conversationRemoteHostImageContext)
    }

    private var rawOutputSheet: some View {
        NavigationStack {
            ScrollView {
                Text(copyableText).font(.system(.callout, design: .monospaced)).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(20)
            }
            .background(DesignTokens.backgroundColor)
            .navigationTitle(NSLocalizedString("chat.message.raw_output", value: "Raw Output", comment: "View raw markdown output"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button { copyMessageToPasteboard() } label: {
                        Label(
                            showCopiedHint
                                ? NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint")
                                : NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"),
                            systemImage: showCopiedHint ? "checkmark" : "doc.on.doc"
                        )
                    }
                }
                ToolbarItem(placement: .confirmationAction) { Button(L10n.close) { showManualCopy = false } }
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
        let cardShape = RoundedRectangle(cornerRadius: 11, style: .continuous)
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
                            .padding(.leading, 10).padding(.vertical, 7).frame(maxWidth: .infinity, minHeight: 38, alignment: .leading).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        Button { sourceDetails = reference } label: {
                            Image(systemName: "info.circle").font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                                .frame(minWidth: 34, minHeight: 38).contentShape(Rectangle())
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
                            .frame(minHeight: 30).contentShape(Rectangle())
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
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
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
                    let readingFont = AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system
                    let userFontSize = (UIFont.preferredFont(forTextStyle: .body).pointSize + 0.5) * (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
                    ExpertMentionText(
                        text: message.content, mentions: message.expertMentions,
                        mentionTint: Color(red: 0.58, green: 0.77, blue: 1.0),
                        renderText: { AnyView(SelectableMessageText(value: $0, userBubble: true)) }
                    )
                    .font(readingFont.swiftUIFont(size: userFontSize)).fontDesign(nil)
                    .lineSpacing(IOSChatProseMetrics.lineSpacing)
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
                                maxWidth: 360, trailingIcon: attachment.url == nil ? "exclamationmark.circle" : "chevron.right",
                                disabled: attachment.url == nil
                            ) {
                                if let url = attachment.url { openAttachmentPreview(url) }
                            }
                        }
                    }
                }
                HStack(spacing: 2) {
                    if !copyableText.isEmpty { copyButton }
                    quoteButton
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
                Label { Text(String(localized: "chat.message.edit")) } icon: {
                    Image("nola-edit").renderingMode(.template).resizable().scaledToFit().frame(width: 14, height: 14)
                }
                .padding(.horizontal, 8).padding(.vertical, 6).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .disabled(ownerIsRunning)
            .accessibilityHint(ownerIsRunning ? String(localized: "chat.message.editWait") : "")
            .accessibilityIdentifier("chat.message.edit.\(message.id.uuidString.lowercased())")
        }
    }

    private func openMessageEditor() {
        let revision = conversationID.flatMap { try? container.applicationRuntime.loadConversation(id: $0.uuidString)?.revision }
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
        ChatAttachmentMessagePayload.decode(from: message.metadata).enumerated().map { index, item in
            ChatMessageAttachment(id: "\(index):\(item.name)", name: item.name, url: item.url.flatMap(URL.init(string:)), sizeBytes: item.sizeBytes)
        }
    }

    private func readingKey(_ partID: String) -> IOSMessagePartReadingKey {
        .init(
            source: message.canonicalJournalCursor?.identity.source_store_epoch ?? container.applicationRuntime.databaseURL.path,
            conversation: readOnlyHistoryOwner ?? conversationID?.uuidString ?? "",
            message: canonicalMessageID, part: partID
        )
    }

    private func processExpansion(_ parts: [IOSConversationProjectionV1.Part], live: Bool) -> Binding<Bool> {
        let keys = parts.map { readingKey($0.partID) }
        return Binding(get: {
            ChatExecutionProcessPolicy.segmentExpanded(choices: keys.compactMap { processReading[$0] }, liveReasoning: !ChatExecutionProcessPolicy.liveReasoning(parts, live: live).isEmpty)
        }, set: { value in for key in keys { processReading[key] = value } })
    }

    private func toolExpansion(_ partID: String, technical: Bool) -> Binding<Bool> {
        let key = readingKey(partID)
        return Binding(get: { technical ? toolTechnicalReading[key] ?? false : toolReading[key] ?? false }, set: { value in
            if technical { toolTechnicalReading[key] = value } else { toolReading[key] = value }
            if value { processReading[key] = true }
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
            if let value { selectedToolReader = IOSMessageToolReaderSelection(key: key, snapshot: value); processReading[key] = true }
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
                    Text(attempt.presentation.modelName).font(.caption2).foregroundStyle(.secondary).textSelection(.enabled)
                }
                if attempt.presentation.kind != .cancelled && !attempt.failure.isEmpty {
                    if attempt.presentation.hasSuccessor {
                        DisclosureGroup("chat.request.diagnostic_details") { Text(verbatim: attempt.failure).textSelection(.enabled) }
                            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).font(.caption2).foregroundStyle(.secondary)
                    } else {
                        Text(verbatim: attempt.failure).font(.caption2).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                }
                if let nextModel = attempt.presentation.successorModelName {
                    Text(verbatim: nextModel).font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                }
            }
        }
        .padding(9).frame(maxWidth: .infinity, alignment: .leading)
        .background(tint.opacity(0.06), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(tint.opacity(0.18), lineWidth: 0.5) }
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
        let markdown = ChatSmoothStreamingMarkdownView(content: text, isStreaming: streaming, showsActivity: false, conversationID: effectiveConversationIDString)
        return Group {
            if let fill = assistantBubbleFill {
                let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                markdown
                    .frame(width: expertTextWidth(text), alignment: .leading)
                    .padding(.horizontal, expertHorizontalPadding).padding(.vertical, 13)
                    .background(shape.fill(fill))
                    .overlay(shape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
            } else {
                markdown.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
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
        case .task(_, _, _, let title, let state, let progress, let step, let result, _):
            let stallKind = ChatTaskStallPresentation.kind(forStep: step)
            VStack(alignment: .leading, spacing: 4) {
                Label(ChatExecutionProcessPolicy.displayTitle(title, fallbackKey: "chat.part.task"), systemImage: stallKind?.iconName ?? "checklist")
                    .foregroundStyle(stallKind?.tint ?? .primary)
                Text(ChatExecutionProcessPolicy.activityTitle(state)).font(.caption).foregroundStyle(.secondary)
                if !ChatExecutionProcessPolicy.isTerminal(state) {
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
            IOSSkillSummary(skillID: skillID, name: name, state: state, live: isStreaming || isRetrieving, turns: turns, tools: tools, millis: millis, failure: failure)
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
            let iconName = mime.hasPrefix("image/") ? "photo" : (mime == "application/pdf" ? "doc.richtext" : "doc.text")
            VStack(alignment: .leading, spacing: 8) {
                ChatArtifactImagePreview(uri: attachment.uri, mimeType: attachment.mimeType, conversationID: effectiveConversationIDString, artifactID: attachment.attachmentID, altText: attachment.name)
                if let previewURL {
                    attachmentCardButton(name: attachment.name, subtitle: subtitle, iconName: iconName, iconBoxSize: 30, iconCornerRadius: 8, maxWidth: 380, trailingIcon: "chevron.right", disabled: false) {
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

    private var assistantMessage: some View {
        let runtime = ChatAssistantRuntimeState(message: message, isActive: isStreaming, isRetrieving: isRetrieving)
        let hasCanonicalText = message.canonicalParts.contains { if case .text = $0 { true } else { false } }
        let hasStartedText = hasCanonicalText ? message.canonicalParts.contains { part in
            guard case .text(let text) = part else { return false }
            return text.isDisclosed && !text.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        } : runtime.hasContent
        let showsTopWaiting = runtime.showsWaiting || (isLatestAssistant && runtime.showsPhase)
        let thinkingText = message.thinking.trimmingCharacters(in: .whitespacesAndNewlines)

        return HStack(alignment: .top, spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                if !message.includeInContext {
                    Text(NSLocalizedString("chat.bubble.archived_to_session", value: "Archived to session memory", comment: "Message archived to session memory"))
                        .font(.caption2.weight(.semibold)).foregroundColor(DesignTokens.warningColor)
                }
                if showsTopWaiting {
                    let phase = ChatTracePhasePresentation(phase: message.tracePhase)
                    let activeToolTitle: String? = message.canonicalParts.reversed().compactMap { part -> String? in
                        guard case .tool(let tool) = part,
                              [.running, .waitingForPermission, .waitingForInput, .pending].contains(tool.state) else { return nil }
                        let label = tool.title.trimmingCharacters(in: .whitespacesAndNewlines)
                        return label.isEmpty ? tool.capabilityID : label
                    }.first
                    let liveLabel = activeToolTitle ?? phase.label
                    if phase.showsDots {
                        HStack(spacing: 6) {
                            Text(liveLabel)
                                .font(.callout.weight(.medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                                .contentTransition(.opacity)
                            AppleReplyWaitingDots(label: Text(liveLabel)).accessibilityHidden(true)
                        }
                        .padding(.horizontal, DesignTokens.spacing_sm)
                        .frame(maxWidth: .infinity, minHeight: 44, maxHeight: 44, alignment: .leading)
                        .animation(.easeOut(duration: 0.2), value: liveLabel)
                        .accessibilityIdentifier("chat.assistant.processing")
                    } else {
                        HStack(spacing: 9) {
                            ChatThinkingStatusIcon(isFinished: false)
                            Text(liveLabel)
                                .font(.callout.weight(.medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                                .contentTransition(.opacity)
                        }
                        .padding(.horizontal, DesignTokens.spacing_sm)
                        .frame(maxWidth: .infinity, minHeight: 44, maxHeight: 44, alignment: .leading)
                        .animation(.easeOut(duration: 0.2), value: liveLabel)
                        .accessibilityElement(children: .combine).accessibilityIdentifier("chat.assistant.phase")
                    }
                }
                if !message.canonicalParts.isEmpty {
                    let hasCanonicalReasoning = message.canonicalParts.contains { part in
                        guard case .reasoning(let reasoning) = part, let summary = reasoning.summary else { return false }
                        return !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    }
                    if !hasCanonicalReasoning && !thinkingText.isEmpty {
                        ChatThinkingProcessView(text: thinkingText, isFinished: !runtime.isActive || hasStartedText, isRetrieving: runtime.isRetrieving).padding(.bottom, 4)
                    }
                    let segments = ChatExecutionProcessPolicy.segments(message.canonicalParts.filter { part in
                        switch part {
                        case .source, .citation: return false
                        case .text(let text): return text.isDisclosed && !text.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        default: return true
                        }
                    })
                    ForEach(Array(segments.enumerated()), id: \.element.id) { segmentIndex, segment in
                        if segment.kind == .process {
                            let segmentHasStartedText: Bool = if hasCanonicalText {
                                segments.dropFirst(segmentIndex + 1).contains { later in
                                    later.parts.contains { part in
                                        if case .text(let text) = part {
                                            return text.isDisclosed && !text.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                                        }
                                        return false
                                    }
                                }
                            } else {
                                runtime.hasContent
                            }
                            let segmentIsLive = ChatExecutionProcessPolicy.isSegmentLive(segment, in: segments, runActive: runtime.isActive)
                                || (runtime.isActive && !segmentHasStartedText && segment.parts.allSatisfy { if case .reasoning = $0 { return true }; return false })
                            ChatCanonicalExecutionProcess(
                                parts: segment.parts, events: message.hostToolEvents, activities: message.traceActivities,
                                isLive: segmentIsLive, hasStartedText: segmentHasStartedText,
                                expanded: processExpansion(segment.parts, live: segmentIsLive),
                                toolExpanded: { toolExpansion($0, technical: false) },
                                technicalExpanded: { toolExpansion($0, technical: true) },
                                reader: toolReader
                            )
                        } else {
                            ForEach(segment.parts, id: \.partID) { canonicalContent($0) }
                        }
                    }
                }
                if message.canonicalParts.isEmpty && runtime.showsThinking {
                    ChatThinkingProcessView(text: thinkingText, isFinished: !runtime.isActive || hasStartedText, isRetrieving: runtime.isRetrieving).padding(.bottom, 4)
                }
                if message.canonicalParts.isEmpty && runtime.hasTools {
                    HostToolEventsView(events: message.liveHostToolEvents, activities: message.traceActivities, canonicalTools: message.canonicalTools, pendingPermissionRequest: pendingHostPermissionRequest, onPermissionDecision: onHostPermissionDecision, expandedByDefault: false).padding(.bottom, 4)
                }
                if (!message.canonicalParts.isEmpty || !runtime.hasTools), let pendingHostPermissionRequest {
                    HostPermissionDecisionCard(request: pendingHostPermissionRequest, onPermissionDecision: onHostPermissionDecision)
                }
                let historicalTools = isStreaming ? message.failedHistoricalToolEvents : message.hostToolEvents
                if message.canonicalParts.isEmpty && !historicalTools.isEmpty {
                    HostToolEventsView(events: historicalTools, activities: message.traceActivities, canonicalTools: message.canonicalTools, pendingPermissionRequest: nil, onPermissionDecision: onHostPermissionDecision, expandedByDefault: false).padding(.bottom, 4)
                }
                if message.canonicalParts.isEmpty { taskPresentation(nil) }

                if let terminalState = ChatResponseStatusPolicy.terminalState(message.metadata) {
                    Label(
                        terminalState == .failed ? ChatResponseStatusPolicy.failedSummary(for: message) : NSLocalizedString("chat.response.cancelled", value: "Response stopped", comment: "Visible cancellation"),
                        systemImage: terminalState == .failed ? "exclamationmark.circle" : "stop.circle"
                    )
                    .font(.callout).foregroundStyle(terminalState == .failed ? DesignTokens.dangerColor : Color.secondary)
                    .accessibilityIdentifier("chat.assistant.terminal")
                }

                let answer = hasCanonicalText ? "" : message.content
                if !answer.isEmpty { answerText(answer, streaming: isStreaming) }

                VStack(alignment: .leading, spacing: 5) {
                    if isStreaming && !showsTopWaiting {
                        ChatStreamingActivityIndicator().frame(height: 44).padding(.top, 2).transition(.opacity)
                    } else if !isStreaming {
                        if !copyableText.isEmpty || (onRetry != nil && !ownerIsRunning) {
                            assistantActionRow.transition(.opacity.combined(with: .offset(y: 4)))
                        }
                        answerContextFooter
                    }
                }
                .animation(.easeOut(duration: 0.24), value: isStreaming)
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 4).padding(.vertical, 8)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.bubble")
        .accessibilityValue(message.metadata[ChatConversationSurfaceMeta.stateKey] ?? (isStreaming ? "streaming" : "completed"))
        .overlay(alignment: .topLeading) { copiedHint.padding(.leading, 4) }
    }

    private var retryActionTitle: String {
        (isLatestAssistant && !isStreaming && ChatResponseStatusPolicy.terminalState(message.metadata) == nil)
            ? String(localized: "chat.message.regenerate", defaultValue: "Regenerate")
            : NSLocalizedString("common.retry", value: "Retry", comment: "Retry assistant response")
    }

    private func actionIconButton(systemImage: String, label: String, identifier: String, action: @escaping () -> Void) -> some View {
        Button { NolaHaptics.selection(); action() } label: {
            Image(systemName: systemImage).font(.body).foregroundStyle(DesignTokens.secondaryContentColor).frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl).disabled(isStreaming)
        .accessibilityLabel(label).accessibilityIdentifier(identifier)
    }

    @ViewBuilder private var quoteButton: some View {
        if readOnlyHistoryOwner == nil, let onQuote, !copyableText.isEmpty {
            actionIconButton(systemImage: "quote.bubble", label: String(localized: "chat.message.quote"), identifier: "chat.message.quote.\(message.id.uuidString.lowercased())") {
                onQuote(copyableText)
            }
        }
    }

    private var assistantActionRow: some View {
        let lowerID = message.id.uuidString.lowercased()
        return HStack(spacing: 2) {
            if !copyableText.isEmpty {
                copyButton.labelStyle(.iconOnly).disabled(isStreaming)
                actionIconButton(systemImage: "chevron.left.forwardslash.chevron.right", label: NSLocalizedString("chat.message.raw_output", value: "Raw Output", comment: "View raw markdown output"), identifier: "chat.message.raw.\(lowerID)") {
                    showManualCopy = true
                }
            }
            quoteButton
            if !copyableText.isEmpty {
                ShareLink(item: copyableText) {
                    Image(systemName: "square.and.arrow.up").font(.body).foregroundStyle(DesignTokens.secondaryContentColor).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl).disabled(isStreaming)
                .accessibilityLabel(NSLocalizedString("chat.message.share", value: "Share", comment: "Share chat message"))
                .accessibilityIdentifier("chat.message.share.\(lowerID)")
            }
            if let onRetry, !ownerIsRunning {
                actionIconButton(systemImage: "arrow.clockwise", label: retryActionTitle, identifier: "chat.message.retry.\(lowerID)", action: onRetry)
            }
        }
        .font(.caption).padding(.top, 2)
    }

    private var copyButton: some View {
        Button { copyMessageToPasteboard() } label: {
            Label {
                Text(NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"))
            } icon: {
                if showCopiedHint { Image(systemName: "checkmark").frame(width: 14, height: 14) }
                else { Image("nola-copy").renderingMode(.template).resizable().scaledToFit().frame(width: 14, height: 14) }
            }
            .font(.caption).foregroundStyle(.secondary).frame(width: 44, height: 44).contentShape(Rectangle())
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
                    .padding(11).background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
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

    private func copyMessageToPasteboard() {
        let text = copyableText
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        UIPasteboard.general.string = text
        guard UIPasteboard.general.string == text else { showManualCopy = true; return }
        NolaHaptics.success()
        copyFeedbackTask?.cancel()
        withAnimation(.easeOut(duration: 0.12)) { showCopiedHint = true }
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.8)) } catch { return }
            withAnimation(.easeIn(duration: 0.16)) { showCopiedHint = false }
        }
    }

    private var copyableText: String {
        let content = message.content.trimmingCharacters(in: .whitespacesAndNewlines)
        if !content.isEmpty { return content }
        let thinking = message.thinking.trimmingCharacters(in: .whitespacesAndNewlines)
        if !thinking.isEmpty { return thinking }
        return message.hostToolEvents
            .map { [$0.name, $0.display, $0.text].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: "\n") }
            .filter { !$0.isEmpty }.joined(separator: "\n\n")
    }
}

private struct ChatMessageAttachment: Identifiable {
    let id: String
    let name: String
    let url: URL?
    let sizeBytes: Int64?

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

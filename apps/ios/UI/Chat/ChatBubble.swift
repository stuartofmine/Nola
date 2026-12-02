// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatBubble logic in the iOS UI layer.
// - Interfaces:
//   - ChatBubble
//   - ChatMarkdownDisplayNormalizer
//   - ChatMarkdownView
//   - ChatMarkdownInlineText
//   - ChatMarkdownCodeBlock
//   - ChatMarkdownTableData
//   - ChatMarkdownTableBlock
//   - ChatMarkdownBlock
// - APIs:
//   - none
//
import SwiftUI
import UIKit

/// Match the prototype's 17/28 reading rhythm while retaining Dynamic Type.
private enum IOSChatProseMetrics {
    static var lineSpacing: CGFloat {
        max(0, UIFontMetrics(forTextStyle: .body).scaledValue(for: 28)
            - UIFont.preferredFont(forTextStyle: .body).lineHeight)
    }
}
import Combine
import SwiftMath
import BeautifulMermaid
import QuickLook

extension Notification.Name {
    static let chatTaskResultRequested = Notification.Name("Nola.Chat.TaskResultRequested")
    static let chatCompactionSourceRequested = Notification.Name(
        "Nola.Chat.CompactionSourceRequested"
    )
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
            successorAttemptID: value.fallbackAttemptID, successorProvider: value.fallbackProvider,
            successorModel: value.fallbackModel)
        failure = value.failure.message
    }
}

private struct IOSMessageEditorSource: Identifiable {
    let conversationID: UUID?
    let message: ChatMessage
    let sourceRevision: Int64?
    var id: String {
        let owner = conversationID?.uuidString ?? "none"
        let messageID = message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString
        let revision = message.canonicalMessageRevision.map { String($0) } ?? "none"
        return "\(owner):\(messageID):\(revision)"
    }
}

private struct IOSExpertReplyWidthKey: EnvironmentKey {
    static let defaultValue: CGFloat? = nil
}
private struct IOSCompactExpertReplyKey: EnvironmentKey {
    static let defaultValue = false
}
extension EnvironmentValues {
    @Entry var iosSourceAllowsMessageEditing = true
    @Entry var iosHostScreenshotPinnedSHA256: String? = nil
    var iosExpertReplyAvailableWidth: CGFloat? {
        get { self[IOSExpertReplyWidthKey.self] }
        set { self[IOSExpertReplyWidthKey.self] = newValue }
    }
    var iosCompactExpertReply: Bool {
        get { self[IOSCompactExpertReplyKey.self] }
        set { self[IOSCompactExpertReplyKey.self] = newValue }
    }
}

struct ChatBubble: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.iosExpertReplyAvailableWidth) private var expertReplyAvailableWidth
    @Environment(\.iosCompactExpertReply) private var compactExpertReply
    @Environment(\.iosSourceAllowsMessageEditing) private var sourceAllowsEditing
    @ScaledMetric(relativeTo: .caption) private var monogramSize: CGFloat = 18
    @ScaledMetric(relativeTo: .caption) private var monogramFontSize: CGFloat = 12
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
    var onEditAndResend: ((AppleMessageEditSubmission) async throws -> Void)? = nil
    var onRetry: (() -> Void)? = nil
    var onQuote: ((String) -> Void)? = nil
    @State private var messageEditorSource: IOSMessageEditorSource?
    @State private var showManualCopy = false
    @State private var showCopiedHint: Bool = false
    @State private var copyFeedbackTask: Task<Void, Never>?
    @State private var showAnswerContextDetails: Bool = false
    @State private var showPersonalIntelligence: Bool = false
    @State private var previewAttachment: ChatAttachmentPreviewItem?
    @Environment(\.iosOpenAttachmentPreview) private var openAttachmentInInspector
    @State private var historicalDetail: IOSHistoricalPartRequest?
    @State private var liveSourceReferences: [ChatSourceReference] = []
    @State private var processReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var toolReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var toolTechnicalReading: [IOSMessagePartReadingKey: Bool] = [:]
    @State private var selectedToolReader: IOSMessageToolReaderSelection?
    @State private var toolReaderOwner: IOSMessagePartReadingKey?
    @State private var toolReaderActivation = UUID()
    @State private var toolReaderPartIDs: Set<String> = []

    private var expertHorizontalPadding: CGFloat { assistantBubbleFill == nil ? 16 : (compactExpertReply ? 12 : 14) }
    private func expertTextWidth(_ text: String) -> CGFloat? {
        guard assistantBubbleFill != nil, let available = expertReplyAvailableWidth else { return nil }
        let maximum = max(24, available - expertHorizontalPadding * 2)
        // Keep rich/multiline content at the available width. A short paragraph
        // receives a bounded intrinsic proposal, so the tint hugs its text.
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
                VStack(alignment: .leading, spacing: 8) {
                    if assistantBubbleFill == nil {
                        AppleConversationSignature()
                            .accessibilityHidden(true)
                    }
                    assistantMessage
                    if !displayedSourceReferences.isEmpty {
                        assistantSourceReferences.transition(.opacity)
                    }
                }

                .animation(
                    reduceMotion ? nil : DesignTokens.streamRevealAnimation,
                    value: displayedSourceReferences.map(\.id)
                )
            }

        }
        .frame(maxWidth: 760, alignment: .leading)
        .frame(maxWidth: .infinity, alignment: .center)
        // Modal residency belongs to the message, outside every process/Part
        // identity. Regrouping a segment must not dismiss an open reader.
        .fullScreenCover(item: toolReaderPresentation) { selection in
            HostToolTextReader(snapshot: selection.snapshot, onClose: {
                if selectedToolReader?.id == selection.id { selectedToolReader = nil }
            })
        }
        .onChange(of: readingKey(""), initial: true) { _, owner in
            toolReaderOwner = owner
            toolReaderActivation = UUID()
            selectedToolReader = nil
        }
        .onChange(of: message.canonicalParts.map(\.partID), initial: true) { _, ids in
            toolReaderPartIDs = Set(ids)
            if let selectedToolReader, !toolReaderPartIDs.contains(selectedToolReader.key.part) {
                self.selectedToolReader = nil
            }
        }
        .sheet(item: $messageEditorSource) { source in
            IOSMessageEditSheet(conversationID: source.conversationID, message: source.message, sourceRevision: source.sourceRevision,
                ownerIsRunning: ownerIsRunning, submit: onEditAndResend)
        }
        .onChange(of: conversationID) { _, _ in messageEditorSource = nil }
        .sheet(isPresented: $showManualCopy) {
            NavigationStack {
                ScrollView { Text(copyableText).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(20) }
                    .background(DesignTokens.backgroundColor)
                    .navigationTitle(String(localized: "chat.message.copy"))
                    .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L10n.close) { showManualCopy = false } } }
            }
        }
        .sheet(item: $historicalDetail) { request in
            IOSHistoricalPartDetail(request: request).id(request.id)
        }
        .task(id: historicalDetailIsValid) {
            guard !historicalDetailIsValid else { return }
            await Task.yield()
            guard !Task.isCancelled else { return }
            historicalDetail = nil
        }
        .sheet(isPresented: $showPersonalIntelligence) {
            NavigationStack {
                PersonalIntelligenceDashboardView(showsCloseButton: true)
            }
        }
        .sheet(item: $previewAttachment) { item in
            ChatAttachmentQuickLook(url: item.url)
        }
        .onDisappear {
            copyFeedbackTask?.cancel()
            showCopiedHint = false
        }
        .onChange(of: message.id) { _, _ in
            copyFeedbackTask?.cancel()
            showCopiedHint = false
        }
        .onReceive(NotificationCenter.default.publisher(for: .chatAgentSourceReferencesDidChange)) { notification in
            guard isLatestAssistant,
                  let references = notification.object as? [ChatSourceReference],
                  references != liveSourceReferences else { return }
            liveSourceReferences = references
        }
        .environment(\.iosHostScreenshotPinnedSHA256, conversationHostPinnedSHA256)
    }

    private var conversationHostPinnedSHA256: String? {
        hostPinnedSHA256 ?? container.chatManager.cachedHostPinnedSHA256(for: conversationID)
    }

    private var historicalDetailIsValid: Bool {
        historicalDetail.map { historicalRequests.contains($0) } ?? true
    }

    private var historicalRequests: [IOSHistoricalPartRequest] {
        message.canonicalParts.compactMap { part in
            guard case .historical(_, _, let projection) = part,
                  projection.needsHistoricalDetail else { return nil }
            return IOSHistoricalPartRequest(projection)
        }
    }

    private var displayedSourceReferences: [ChatSourceReference] {
        if !message.canonicalParts.isEmpty { return IOSConversationProjectionPresenter.sourceReferences(from: message.canonicalParts) }
        let persisted = ChatSourceReference.decodeFromConversationMeta(message.metadata)
        if message.canonicalEventSequence != nil || !message.sourceReferences.isEmpty { return message.sourceReferences }
        return isLatestAssistant && !liveSourceReferences.isEmpty ? liveSourceReferences : persisted
    }

    @State private var showsAllSources = false
    @State private var sourceDetails: ChatSourceReference?

    private var assistantSourceReferences: some View { sourceReferenceCards(displayedSourceReferences) }

    private func sourceReferenceCards(_ references: [ChatSourceReference]) -> some View {
        let unique = ChatSourceReference.bibliography(references)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 5) {
                Image(systemName: "doc.text.magnifyingglass")
                    .font(.caption2.weight(.medium))
                Text(NSLocalizedString("chat.sources.title", value: "Sources", comment: "Bibliography"))
                Text(unique.count, format: .number)
                    .monospacedDigit()
            }
            .font(.caption.weight(.medium))
            .foregroundStyle(DesignTokens.secondaryContentColor)

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(Array(unique.prefix(showsAllSources ? unique.count : 6).enumerated()), id: \.element.id) { index, reference in
                        HStack(spacing: 4) {
                            Button {
                                if let fileURL = reference.fileURL { openAttachmentPreview(fileURL) }
                                else if let webURL = reference.webURL { UIApplication.shared.open(webURL, options: [:]) }
                                else { sourceDetails = reference }
                            } label: {
                                HStack(spacing: 4) {
                                    Text(verbatim: "\(index + 1)")
                                        .font(.caption2.weight(.semibold))
                                        .monospacedDigit()
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                    Text(reference.displayTitle)
                                        .font(.caption)
                                        .foregroundStyle(DesignTokens.contentColor)
                                        .lineLimit(1)
                                }
                            }
                            .buttonStyle(.plain)
                            Button { sourceDetails = reference } label: {
                                Image(systemName: "info.circle")
                                    .font(.caption2)
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(Text("chat.request.diagnostic_details"))
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(
                            Capsule(style: .continuous)
                                .fill(colorScheme == .dark ? Color.white.opacity(0.07) : Color.black.opacity(0.045))
                        )
                        .overlay(
                            Capsule(style: .continuous)
                                .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.06), lineWidth: 0.5)
                        )
                    }
                    if unique.count > 6 {
                        Button { showsAllSources.toggle() } label: {
                            (showsAllSources ? Text("chat.sources.fewer") : Text("chat.sources.all"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(Capsule(style: .continuous).fill(colorScheme == .dark ? Color.white.opacity(0.05) : Color.black.opacity(0.035)))
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("chat.sources.toggle")
                    }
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

    private var userMessage: some View {
        HStack {
            Spacer(minLength: 56)
            VStack(alignment: .trailing, spacing: 5) {
                if !message.includeInContext {
                    Text(NSLocalizedString("chat.bubble.archived_to_session", value: "Archived to session memory", comment: "Message archived to session memory"))
                        .font(.caption2.weight(.semibold))
                        .foregroundColor(DesignTokens.warningColor)
                }
                if !message.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    let bubbleShape = UnevenRoundedRectangle(
                        topLeadingRadius: 20,
                        bottomLeadingRadius: 20,
                        bottomTrailingRadius: 6,
                        topTrailingRadius: 20,
                        style: .continuous
                    )
                    ExpertMentionText(
                        text: message.content,
                        mentions: message.expertMentions,
                        mentionTint: Color(red: 0.58, green: 0.77, blue: 1.0)
                    )
                        .font(.body)
                        .lineSpacing(IOSChatProseMetrics.lineSpacing)
                        .foregroundColor(DesignTokens.userBubbleForegroundColor)
                        .multilineTextAlignment(.leading)
                        .textSelection(.enabled)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 11)
                        .background(bubbleShape.fill(DesignTokens.userBubbleColor))
                        .opacity(message.includeInContext ? 1 : 0.82)
                        .contentShape(bubbleShape)
                        .contentShape(.contextMenuPreview, bubbleShape)
                        .contextMenu {
                            copyButton
                            if readOnlyHistoryOwner == nil, let onQuote, !copyableText.isEmpty {
                                Button {
                                    onQuote(copyableText)
                                } label: {
                                    Label(String(localized: "chat.message.quote"), systemImage: "quote.bubble")
                                }
                            }
                            if readOnlyHistoryOwner == nil && sourceAllowsEditing && !ownerIsRunning {
                                Button {
                                    let revision = conversationID.flatMap { try? container.applicationRuntime.loadConversation(id: $0.uuidString)?.revision }
                                    messageEditorSource = IOSMessageEditorSource(conversationID: conversationID, message: message, sourceRevision: revision)
                                } label: {
                                    Label(String(localized: "chat.message.edit"), systemImage: "square.and.pencil")
                                }
                            }
                        }
                        .frame(maxWidth: 580, alignment: .trailing)
                }

                if !userAttachments.isEmpty {
                    VStack(alignment: .trailing, spacing: 6) {
                        ForEach(userAttachments) { attachment in
                            Button {
                                guard let url = attachment.url else { return }
                                openAttachmentPreview(url)
                            } label: {
                                HStack(spacing: 10) {
                                    Image(systemName: attachment.iconName)
                                        .font(.system(size: 15, weight: .medium))
                                        .foregroundStyle(DesignTokens.primaryColor)
                                        .frame(width: 28, height: 28)
                                        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(attachment.name)
                                            .font(.subheadline.weight(.medium))
                                            .foregroundStyle(.primary)
                                            .lineLimit(1)
                                            .truncationMode(.middle)
                                        if let detailLabel = attachment.detailLabel {
                                            Text(detailLabel)
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: attachment.url == nil ? "exclamationmark.circle" : "chevron.right")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.tertiary)
                                }
                                .padding(.horizontal, 12)
                                .padding(.vertical, 10)
                                .frame(maxWidth: 360, alignment: .leading)
                                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                .overlay {
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                                }
                            }
                            .buttonStyle(.plain)
                            .disabled(attachment.url == nil)
                            .accessibilityLabel(String(
                                format: NSLocalizedString("chat.attachment.open_format", value: "Open attachment %@", comment: "Open a chat attachment"),
                                attachment.name
                            ))
                        }
                    }
                }
                editMessageButton
                    .labelStyle(.iconOnly)
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                if sourceAllowsEditing && readOnlyHistoryOwner == nil && ownerIsRunning {
                    Text("chat.message.editWait").font(.caption2).foregroundStyle(.secondary)
                }
            }
        }
        .overlay(alignment: .topTrailing) {
            copiedHint
        }
    }

    @ViewBuilder private var editMessageButton: some View {
        if readOnlyHistoryOwner == nil && sourceAllowsEditing { editableMessageButton }
    }

    private var editableMessageButton: some View {
        Button {
            let revision = conversationID.flatMap { try? container.applicationRuntime.loadConversation(id: $0.uuidString)?.revision }
            messageEditorSource = IOSMessageEditorSource(conversationID: conversationID, message: message, sourceRevision: revision)
        } label: {
            Label {
                Text(String(localized: "chat.message.edit"))
            } icon: {
                Image("nola-edit").renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 14, height: 14)
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
            .frame(minWidth: 44, minHeight: 44)
            .contentShape(Rectangle())
        }
        .disabled(ownerIsRunning)
        .accessibilityIdentifier("chat.message.edit.\(message.id.uuidString.lowercased())")
    }

    private static func localizedAttachmentSubtitle(operation: String?, mimeType: String?, filename: String) -> String {
        var parts: [String] = []
        if let op = operation?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !op.isEmpty {
            switch op {
            case "created", "create", "write", "written", "generated":
                parts.append(NSLocalizedString("chat.attachment.operation.created", value: "Created", comment: "Attachment created"))
            case "updated", "update", "edited", "modified":
                parts.append(NSLocalizedString("chat.attachment.operation.updated", value: "Updated", comment: "Attachment updated"))
            case "read", "opened":
                parts.append(NSLocalizedString("chat.attachment.operation.read", value: "Read", comment: "Attachment read"))
            default:
                parts.append(op)
            }
        }
        if let mime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !mime.isEmpty {
            if mime.hasPrefix("image/") {
                let ext = URL(fileURLWithPath: filename).pathExtension.uppercased()
                let base = NSLocalizedString("chat.attachment.type.image", value: "Image", comment: "Image type")
                parts.append(ext.isEmpty ? base : "\(base) (\(ext))")
            } else if mime == "application/pdf" {
                parts.append(NSLocalizedString("chat.attachment.type.pdf", value: "PDF Document", comment: "PDF type"))
            } else if mime.hasPrefix("text/") {
                parts.append(NSLocalizedString("chat.attachment.type.text", value: "Text File", comment: "Text type"))
            } else {
                let ext = URL(fileURLWithPath: filename).pathExtension.uppercased()
                parts.append(ext.isEmpty ? NSLocalizedString("chat.attachment.type.document", value: "Document", comment: "Document type") : ext)
            }
        }
        return parts.joined(separator: " · ")
    }

    private var userAttachments: [ChatMessageAttachment] {
        ChatAttachmentMessagePayload.decode(from: message.metadata).enumerated().map { index, item in
            ChatMessageAttachment(
                id: "\(index):\(item.name)",
                name: item.name,
                url: item.url.flatMap(URL.init(string:)),
                sizeBytes: item.sizeBytes
            )
        }
    }

    private func readingKey(_ partID: String) -> IOSMessagePartReadingKey {
        .init(source: message.canonicalJournalCursor?.identity.source_store_epoch ?? container.applicationRuntime.databaseURL.path,
            conversation: readOnlyHistoryOwner ?? conversationID?.uuidString ?? "", message: message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString,
            part: partID)
    }

    private func processExpansion(_ parts: [IOSConversationProjectionV1.Part], live: Bool) -> Binding<Bool> {
        let keys = parts.map { readingKey($0.partID) }
        return Binding(get: {
            ChatExecutionProcessPolicy.segmentExpanded(choices: keys.compactMap { processReading[$0] },
                liveReasoning: !ChatExecutionProcessPolicy.liveReasoning(parts, live: live).isEmpty)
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
            // A delayed dismissal from an earlier cover cannot clear a newer
            // snapshot, even when the same message was left and reopened.
            if value == nil, selectedToolReader?.id == presentedID { selectedToolReader = nil }
        })
    }

    private func toolReader(_ partID: String) -> Binding<HostToolTextSnapshot?> {
        let key = readingKey(partID), owner = readingKey(""), activation = toolReaderActivation
        return Binding(get: { selectedToolReader?.key == key ? selectedToolReader?.snapshot : nil }, set: { value in
            guard toolReaderOwner == owner, toolReaderActivation == activation,
                  toolReaderPartIDs.contains(partID) else { return }
            if let value {
                selectedToolReader = IOSMessageToolReaderSelection(key: key, snapshot: value)
                processReading[key] = true
            } else if selectedToolReader?.key == key { selectedToolReader = nil }
        })
    }

    @ViewBuilder private func modelAttemptCard(_ attempt: IOSModelAttemptDisclosure) -> some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: attempt.presentation.symbolName)
                .font(.caption.weight(.semibold))
                .foregroundStyle(attempt.presentation.isFailure ? DesignTokens.dangerColor : Color.secondary)
            VStack(alignment: .leading, spacing: 3) {
                if attempt.presentation.kind == .cancelled && ChatResponseStatusPolicy.terminalState(message.metadata) == .cancelled {
                    DisclosureGroup("chat.request.diagnostic_details") {
                        Text(attempt.presentation.modelName).textSelection(.enabled)
                        if !attempt.failure.isEmpty { Text(verbatim: attempt.failure).textSelection(.enabled) }
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                    .font(.caption2)
                } else {
                    Text(attempt.presentation.title()).font(.caption.weight(.semibold))
                }
                if !(attempt.presentation.kind == .cancelled && ChatResponseStatusPolicy.terminalState(message.metadata) == .cancelled) {
                    Text(attempt.presentation.modelName)
                        .font(.caption2).foregroundStyle(.secondary).textSelection(.enabled)
                }
                if attempt.presentation.kind != .cancelled && !attempt.failure.isEmpty {
                    if attempt.presentation.hasSuccessor {
                        DisclosureGroup("chat.request.diagnostic_details") {
                            Text(verbatim: attempt.failure).textSelection(.enabled)
                        }
                        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                        .font(.caption2).foregroundStyle(.secondary)
                    } else {
                        Text(verbatim: attempt.failure).font(.caption2).foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
                if let nextModel = attempt.presentation.successorModelName {
                    Text(verbatim: nextModel).font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                }
            }
        }
        .padding(9)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background((attempt.presentation.isFailure ? DesignTokens.dangerColor : Color.secondary).opacity(0.06), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 10, style: .continuous).stroke((attempt.presentation.isFailure ? DesignTokens.dangerColor : Color.secondary).opacity(0.18), lineWidth: 0.5) }
    }

    @ViewBuilder private func compactionSource(_ link: IOSCompactionSourceLink) -> some View {
        Button {
            guard let conversationID else { return }
            NotificationCenter.default.post(
                name: .chatCompactionSourceRequested,
                object: IOSCompactionSourceRequest(
                    conversationID: conversationID,
                    compactionPartID: link.id,
                    sourceItemIDs: link.sourceItemIDs,
                    sourceFingerprint: link.sourceFingerprint
                )
            )
        } label: {
            VStack(alignment: .leading, spacing: 3) {
                Label(
                    String(
                        format: NSLocalizedString(
                            "chat.compaction.show_sources_format",
                            value: "Show original context (%d items)",
                            comment: "Jump from a compaction summary to its canonical source items"
                        ),
                        link.sourceItemIDs.count
                    ),
                    systemImage: "arrow.up.backward.and.arrow.down.forward"
                )
                Text(link.summary)
                    .lineLimit(2)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(.bordered)
        .font(.caption)
        .disabled(conversationID == nil)
        .accessibilityIdentifier("compaction-sources-" + link.id)
    }

    private func taskProjection(_ taskID: String?) -> AgentCoreTaskProjection? {
        guard let projection = message.taskProjection else { return nil }
        guard let taskID else { return projection }
        guard let task = projection.tasks[taskID] else { return nil }
        return .init(revision: projection.revision, order: [taskID], tasks: [taskID: task],
            guidance: (projection.guidance?[taskID]).map { [taskID: $0] })
    }

    @ViewBuilder private func taskPresentation(_ taskID: String?) -> some View {
        if let projection = taskProjection(taskID), !projection.tasks.isEmpty {
            let execution = conversationID.flatMap { container.chatManager.executionForConversation($0) }
            ChatCoreTaskProjectionView(
                projection: projection,
                parentConversationID: conversationID?.uuidString,
                showsSummary: taskID.map { ChatExecutionProcessPolicy.taskControlShowsSummary(taskID: $0, parts: message.canonicalParts) } ?? true,
                controls: readOnlyHistoryOwner != nil ? [] : message.canonicalParts.compactMap {
                    if case .taskControl(let control) = $0 { return control }
                    return nil
                },
                onOpenResult: { destination in
                    NotificationCenter.default.post(name: .chatTaskResultRequested, object: destination)
                },
                onCancel: { taskID in
                    guard let execution, let task = projection.tasks[taskID],
                          execution.agentTaskProjection.tasks[taskID] == task else { return }
                    guard let control = message.canonicalParts.compactMap({ part -> IOSConversationProjectionV1.TaskControlPart? in
                        if case .taskControl(let value) = part { return value }; return nil
                    }).first(where: { $0.taskID == taskID && $0.supportsCancellation }),
                          let parentRunID = control.parentRunID else { return }
                    execution.cancelAgentTask(taskID, parentRunID: parentRunID)
                },
                onSendGuidance: { taskID, message in
                    guard let execution, let task = projection.tasks[taskID],
                          execution.agentTaskProjection.tasks[taskID] == task else { return }
                    guard let control = self.message.canonicalParts.compactMap({ part -> IOSConversationProjectionV1.TaskControlPart? in
                        if case .taskControl(let value) = part { return value }; return nil
                    }).first(where: { $0.taskID == taskID && $0.supportsGuidance }),
                          let parentRunID = control.parentRunID else { return }
                    execution.sendAgentTaskGuidance(taskID, parentRunID: parentRunID, message: message)
                }
            )
            .padding(.bottom, 4)
        }


    }

    @ViewBuilder private func canonicalContent(_ part: IOSConversationProjectionV1.Part) -> some View {
        switch part {
        case .text(let text):
            if text.isDisclosed, !text.markdown.isEmpty {
                let cardShape = RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                ChatSmoothStreamingMarkdownView(content: text.markdown, isStreaming: isStreaming && !text.isFinal)
                    .textSelection(.enabled)
                    .frame(width: expertTextWidth(text.markdown), alignment: .leading)
                    .padding(.horizontal, expertHorizontalPadding)
                    .padding(.vertical, 13)
                    .background(cardShape.fill(assistantBubbleFill ?? DesignTokens.surfaceColor))
                    .overlay(cardShape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier("chat.assistant.answer")
            }
        case .uiSurface:
            IOSCanonicalMessageSurface(conversationID: conversationID,
                messageID: message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString, part: part,
                allowsInteraction: surfaceInteractionsEnabled, readOnlyHistoryOwner: readOnlyHistoryOwner).id(part.partID)
        case .historical(_, _, let history):
            if history.uiSurfaceReference != nil {
                IOSCanonicalMessageSurface(conversationID: conversationID,
                    messageID: message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString, part: part,
                allowsInteraction: surfaceInteractionsEnabled, readOnlyHistoryOwner: readOnlyHistoryOwner).id(part.partID)
            } else {
                VStack(alignment: .leading, spacing: 4) {
                    if let preview = history.timelineText, !preview.isEmpty {
                        Text(preview).font(.callout).textSelection(.enabled)
                    }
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
        case .source, .citation: EmptyView() // Render once in the bibliography footer.
        case .taskControl(let value):
            if taskProjection(value.taskID) != nil { taskPresentation(value.taskID) }
            else { Label(String(localized: "chat.task.details_unavailable"), systemImage: "exclamationmark.circle").font(.caption).foregroundStyle(.secondary) }
        case .task(_, _, _, let title, let state, let progress, let step, let result, _):
            let stallKind = ChatTaskStallPresentation.kind(forStep: step)
            VStack(alignment: .leading, spacing: 4) {
                Label(
                    ChatExecutionProcessPolicy.displayTitle(title, fallbackKey: "chat.part.task"),
                    systemImage: stallKind?.iconName ?? "checklist"
                )
                .foregroundStyle(stallKind?.tint ?? .primary)
                Text(ChatExecutionProcessPolicy.activityTitle(state)).font(.caption).foregroundStyle(.secondary)
                if !ChatExecutionProcessPolicy.isTerminal(state) {
                    if let stallKind {
                        Label(stallKind.displayMessage(statusMessage: nil), systemImage: stallKind.iconName)
                            .font(.caption)
                            .foregroundStyle(stallKind.tint)
                    } else if let step, !step.isEmpty {
                        Text(step).font(.caption)
                    }
                    if let progress { ProgressView(value: progress) }
                }
                if let result, !result.isEmpty {
                    DisclosureGroup("chat.request.diagnostic_details") {
                        LabeledContent("chat.part.diagnostic.result_reference", value: result)
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                    .font(.caption2).textSelection(.enabled)
                }
            }
        case .skill(_, _, _, let skillID, let name, _, let state, let turns, let tools, let millis, _, let failure):
            IOSSkillSummary(skillID: skillID, name: name, state: state, live: isStreaming || isRetrieving,
                turns: turns, tools: tools, millis: millis, failure: failure)
        case .error(_, _, let code, let displayKey, let recoverable):
            Label(ChatExecutionProcessPolicy.errorTitle(displayKey: displayKey), systemImage: "exclamationmark.circle")
                .foregroundStyle(DesignTokens.dangerColor)
            DisclosureGroup("chat.request.diagnostic_details") {
                LabeledContent("chat.part.diagnostic.code", value: code)
                LabeledContent("chat.part.diagnostic.display_key", value: displayKey)
                LabeledContent("chat.part.diagnostic.recoverable", value: recoverable ? L10n.yes : L10n.no)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
            .font(.caption2).textSelection(.enabled)
        case .compaction(let id, _, let summary, let items, let fingerprint, _, _):
            if !items.isEmpty {
                compactionSource(.init(id: id, summary: summary, sourceItemIDs: items, sourceFingerprint: fingerprint))
            } else { Text(summary).font(.caption).textSelection(.enabled) }
        case .uiAction(let action):
            Label(action.summary, systemImage: "hand.tap").font(.caption).foregroundStyle(.secondary)
        case .attachment(let attachment):
            let previewURL = previewableCanonicalAttachmentURL(for: attachment.uri)
            let subtitle = Self.localizedAttachmentSubtitle(
                operation: attachment.operation,
                mimeType: attachment.mimeType,
                filename: attachment.name
            )
            let iconName: String = {
                if let mime = attachment.mimeType?.lowercased() {
                    if mime.hasPrefix("image/") { return "photo" }
                    if mime == "application/pdf" { return "doc.richtext" }
                }
                return "doc.text"
            }()
            VStack(alignment: .leading, spacing: 8) {
                ChatArtifactImagePreview(uri: attachment.uri, mimeType: attachment.mimeType)
                if let previewURL {
                    Button {
                        openAttachmentPreview(previewURL)
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: iconName)
                                .font(.system(size: 15, weight: .medium))
                                .foregroundStyle(DesignTokens.primaryColor)
                                .frame(width: 30, height: 30)
                                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            VStack(alignment: .leading, spacing: 2) {
                                Text(attachment.name)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(.primary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                if !subtitle.isEmpty {
                                    Text(subtitle)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                            }
                            Spacer(minLength: 8)
                            Image(systemName: "chevron.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.tertiary)
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 10)
                        .frame(maxWidth: 380, alignment: .leading)
                        .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                        }
                        .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(String(
                        format: NSLocalizedString("chat.attachment.open_format", value: "Open attachment %@", comment: "Open a chat attachment"),
                        attachment.name
                    ))
                } else {
                    VStack(alignment: .leading, spacing: 2) {
                        Label(attachment.name, systemImage: iconName)
                        if !subtitle.isEmpty { Text(subtitle).foregroundStyle(.secondary) }
                        Text(attachment.uri).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                    }.font(.caption)
                }
            }
        case .reasoning, .tool: EmptyView() // Shared flow sends these through the process renderer.
        }
    }

    private func openAttachmentPreview(_ url: URL) {
        if let openAttachmentInInspector {
            openAttachmentInInspector(url)
        } else {
            previewAttachment = ChatAttachmentPreviewItem(url: url)
        }
    }

    private func previewableCanonicalAttachmentURL(for uri: String) -> URL? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let url = URL(string: trimmed), url.isFileURL {
            return FileManager.default.fileExists(atPath: url.path) ? url : nil
        }
        if trimmed.hasPrefix("/") {
            return FileManager.default.fileExists(atPath: trimmed) ? URL(fileURLWithPath: trimmed) : nil
        }
        return nil
    }

    private var assistantMessage: some View {
        let runtime = ChatAssistantRuntimeState(
            message: message,
            isActive: isStreaming,
            isRetrieving: isRetrieving
        )
        return HStack(alignment: .top, spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                if !message.includeInContext {
                    Text(NSLocalizedString("chat.bubble.archived_to_session", value: "Archived to session memory", comment: "Message archived to session memory"))
                        .font(.caption2.weight(.semibold))
                        .foregroundColor(DesignTokens.warningColor)
                }
                if isLatestAssistant, runtime.showsPhase {
                    HStack(spacing: 9) {
                        ChatThinkingStatusIcon(isFinished: false)
                        Text(ChatTracePhasePresentation.displayName(for: message.tracePhase))
                            .font(.callout.weight(.medium))
                            .foregroundStyle(.secondary)
                            .contentTransition(.identity)
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("chat.assistant.phase")
                }
                let thinkingText = message.thinking.trimmingCharacters(in: .whitespacesAndNewlines)
                if !message.canonicalParts.isEmpty {
                    let segments = ChatExecutionProcessPolicy.segments(message.canonicalParts.filter { part in
                        switch part {
                        case .source, .citation:
                            return false
                        case .text(let text):
                            return text.isDisclosed && !text.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        default:
                            return true
                        }
                    })
                    ForEach(segments) { segment in
                        if segment.kind == .process {
                            let segmentIsLive = ChatExecutionProcessPolicy.isSegmentLive(
                                segment, in: segments, runActive: runtime.isActive
                            )
                            ChatCanonicalExecutionProcess(parts: segment.parts,
                                events: message.hostToolEvents, activities: message.traceActivities,
                                isLive: segmentIsLive,
                                expanded: processExpansion(segment.parts, live: segmentIsLive),
                                toolExpanded: { toolExpansion($0, technical: false) },
                                technicalExpanded: { toolExpansion($0, technical: true) },
                                reader: toolReader)
                        } else {
                            ForEach(segment.parts, id: \.partID) { part in
                                canonicalContent(part)
                            }
                        }
                    }
                }
                if message.canonicalParts.isEmpty && runtime.showsThinking {
                    ChatThinkingProcessView(
                        text: thinkingText,
                        isFinished: !runtime.isActive || message.thinkingFinished,
                        isRetrieving: runtime.isRetrieving
                    )
                    .padding(.bottom, 4)
                }

                if message.canonicalParts.isEmpty && runtime.hasTools {
                    HostToolEventsView(
                        events: message.liveHostToolEvents,
                        activities: message.traceActivities,
                        canonicalTools: message.canonicalTools,
                        pendingPermissionRequest: pendingHostPermissionRequest,
                        onPermissionDecision: onHostPermissionDecision,
                        expandedByDefault: false
                    )
                    .padding(.bottom, 4)
                }

                if (!message.canonicalParts.isEmpty || !runtime.hasTools), let pendingHostPermissionRequest {
                    HostPermissionDecisionCard(request: pendingHostPermissionRequest, onPermissionDecision: onHostPermissionDecision)
                }

                let historicalTools = isStreaming ? message.failedHistoricalToolEvents : message.hostToolEvents
                if message.canonicalParts.isEmpty && !historicalTools.isEmpty {
                    HostToolEventsView(
                        events: historicalTools,
                        activities: message.traceActivities,
                        canonicalTools: message.canonicalTools,
                        pendingPermissionRequest: nil,
                        onPermissionDecision: onHostPermissionDecision,
                        expandedByDefault: false
                    )
                    .padding(.bottom, 4)
                }

                if message.canonicalParts.isEmpty { taskPresentation(nil) }

                if runtime.showsWaiting {
                    HStack(spacing: 9) {
                        ChatThinkingStatusIcon(isFinished: false)
                        Text(NSLocalizedString(
                            "history.processing_info.title",
                            value: "Processing",
                            comment: "Immediate assistant placeholder shown before response events arrive"
                        ))
                        .font(.callout.weight(.medium))
                        .foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 4)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("chat.assistant.processing")
                }

                if let terminalState = ChatResponseStatusPolicy.terminalState(message.metadata) {
                    Label(
                        terminalState == .failed
                            ? ChatResponseStatusPolicy.failedSummary(for: message)
                            : NSLocalizedString("chat.response.cancelled", value: "Response stopped", comment: "Visible cancellation"),
                        systemImage: terminalState == .failed ? "exclamationmark.circle" : "stop.circle"
                    )
                    .font(.callout)
                    .foregroundStyle(terminalState == .failed ? DesignTokens.dangerColor : Color.secondary)
                    .accessibilityIdentifier("chat.assistant.terminal")
                }

                let answer = message.canonicalParts.contains(where: { if case .text = $0 { true } else { false } }) ? "" : message.content
                if !answer.isEmpty {
                    let cardShape = RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                    ChatSmoothStreamingMarkdownView(
                        content: answer,
                        isStreaming: isStreaming
                    )
                        .textSelection(.enabled)
                        .frame(width: expertTextWidth(answer), alignment: .leading)
                        .padding(.horizontal, expertHorizontalPadding)
                        .padding(.vertical, 13)
                        .background(cardShape.fill(assistantBubbleFill ?? DesignTokens.surfaceColor))
                        .overlay(cardShape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("chat.assistant.answer")
                }

                if !isStreaming {
                    let hasRetry = onRetry != nil && !ownerIsRunning
                    if !copyableText.isEmpty || hasRetry {
                        assistantActionRow
                    }
                    answerContextFooter
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 4)
            .padding(.vertical, 8)
            .contentShape(Rectangle())
            .contextMenu {
                if !isStreaming {
                    if !copyableText.isEmpty {
                        copyButton
                        if readOnlyHistoryOwner == nil, let onQuote {
                            Button {
                                onQuote(copyableText)
                            } label: {
                                Label(String(localized: "chat.message.quote"), systemImage: "quote.bubble")
                            }
                        }
                        ShareLink(item: copyableText) {
                            Label(NSLocalizedString("chat.message.share", value: "Share", comment: "Share chat message"), systemImage: "square.and.arrow.up")
                        }
                    }
                    if let onRetry, !ownerIsRunning {
                        Button {
                            onRetry()
                        } label: {
                            Label(NSLocalizedString("common.retry", value: "Retry", comment: "Retry assistant response"), systemImage: "arrow.clockwise")
                        }
                    }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.bubble")
        .accessibilityValue(message.metadata[ChatConversationSurfaceMeta.stateKey] ?? (isStreaming ? "streaming" : "completed"))
        .overlay(alignment: .topLeading) {
            copiedHint
                .padding(.leading, 4)
        }
    }

    private var assistantActionRow: some View {
        HStack(spacing: 2) {
            if !copyableText.isEmpty {
                copyButton
                    .labelStyle(.iconOnly)
                    .disabled(isStreaming)
            }
            if readOnlyHistoryOwner == nil, let onQuote, !copyableText.isEmpty {
                Button {
                    NolaHaptics.selection()
                    onQuote(copyableText)
                } label: {
                    Image(systemName: "quote.bubble")
                        .font(.system(size: 13.5, weight: .regular))
                        .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.82))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(isStreaming)
                .accessibilityLabel(String(localized: "chat.message.quote"))
                .accessibilityIdentifier("chat.message.quote.\(message.id.uuidString.lowercased())")
            }
            if !copyableText.isEmpty {
                ShareLink(item: copyableText) {
                    Image(systemName: "square.and.arrow.up")
                        .font(.system(size: 13.5, weight: .regular))
                        .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.82))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(isStreaming)
                .accessibilityLabel(NSLocalizedString("chat.message.share", value: "Share", comment: "Share chat message"))
                .accessibilityIdentifier("chat.message.share.\(message.id.uuidString.lowercased())")
            }
            if let onRetry, !ownerIsRunning {
                Button {
                    NolaHaptics.selection()
                    onRetry()
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 13.5, weight: .regular))
                        .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.82))
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(isStreaming)
                .accessibilityLabel(NSLocalizedString("common.retry", value: "Retry", comment: "Retry assistant response"))
                .accessibilityIdentifier("chat.message.retry.\(message.id.uuidString.lowercased())")
            }
        }
        .font(.caption)
        .padding(.top, 2)
    }

    private var copyButton: some View {
        Button {
            copyMessageToPasteboard()
        } label: {
            Label {
                Text(NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"))
            } icon: {
                if showCopiedHint {
                    Image(systemName: "checkmark").frame(width: 14, height: 14)
                } else {
                    Image("nola-copy").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 14, height: 14)
                }
            }
            .font(.caption).foregroundStyle(.secondary)
            .frame(width: 44, height: 44).contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier("chat.message.copy.\(message.id.uuidString.lowercased())")
        .accessibilityLabel(showCopiedHint
            ? NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint")
            : NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"))
    }

    @ViewBuilder
    private var answerContextFooter: some View {
        let basis = answerBasisIdentifiers
        let learnedCount = Int(message.metadata["nola.learnedCount"] ?? "") ?? 0
        if !basis.isEmpty || learnedCount > 0 {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    if !basis.isEmpty {
                        Button {
                            withAnimation(reduceMotion ? nil : DesignTokens.disclosureAnimation) {
                                showAnswerContextDetails.toggle()
                            }
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: "link")
                                Text(basis.map(answerSourceLabel).joined(separator: " · "))
                                    .lineLimit(1)
                                Image(systemName: showAnswerContextDetails ? "chevron.up" : "chevron.down")
                                    .font(.system(size: 8, weight: .bold))
                            }
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 9)
                            .padding(.vertical, 6)
                            .background(Color.primary.opacity(0.045), in: Capsule())
                        }
                        .buttonStyle(NolaActionButtonStyle())
                    }

                    if learnedCount > 0 {
                        Button {
                            showPersonalIntelligence = true
                        } label: {
                            Label(
                                String(
                                    format: NSLocalizedString("chat.answer.memory_updates", value: "%d memory updates", comment: "Count of memory updates learned from an answer"),
                                    learnedCount
                                ),
                                systemImage: "brain.head.profile"
                            )
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(DesignTokens.primaryColor)
                            .padding(.horizontal, 9)
                            .padding(.vertical, 6)
                            .background(DesignTokens.primaryColor.opacity(0.08), in: Capsule())
                        }
                        .buttonStyle(NolaActionButtonStyle())
                    }
                }

                if showAnswerContextDetails {
                    VStack(alignment: .leading, spacing: 7) {
                        Text(NSLocalizedString("chat.answer.basis_detail", value: "Only sources that were included in this answer are shown.", comment: "Answer basis detail"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        ForEach(basis, id: \.self) { source in
                            Label(answerSourceLabel(source), systemImage: answerSourceIcon(source))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.primary)
                        }
                        if let preview = message.metadata["nola.learnedPreview"], !preview.isEmpty {
                            Text("“\(preview)”")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                        }
                    }
                    .padding(11)
                    .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    .nolaDisclosureTransition(reduceMotion: reduceMotion)
                }
            }
            .padding(.top, 6)
        }
    }

    private var answerBasisIdentifiers: [String] {
        let raw = message.metadata["nola.answerBasis"] ?? ""
        var seen = Set<String>()
        return raw
            .split(separator: ",")
            .map(String.init)
            .filter {
                !$0.isEmpty
                    && !($0 == "tools" && !message.hostToolEvents.isEmpty)
                    && seen.insert($0).inserted
            }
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

    @ViewBuilder
    private var copiedHint: some View {
        if showCopiedHint {
            Label(
                NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint"),
                systemImage: "checkmark"
            )
                .font(.caption.weight(.semibold))
                .foregroundStyle(.primary)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(.regularMaterial, in: Capsule())
                .transition(reduceMotion ? .opacity : .opacity.combined(with: .scale(scale: 0.96)))
        }
    }

    private func copyMessageToPasteboard() {
        let text = copyableText
        guard !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        UIPasteboard.general.string = text
        guard UIPasteboard.general.string == text else { showManualCopy = true; return }
        NolaHaptics.success()
        copyFeedbackTask?.cancel()
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.12)) {
            showCopiedHint = true
        }
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.8)) }
            catch { return }
            withAnimation(reduceMotion ? nil : .easeIn(duration: 0.16)) {
                showCopiedHint = false
            }
        }
    }

    private var copyableText: String {
        let content = message.content.trimmingCharacters(in: .whitespacesAndNewlines)
        if !content.isEmpty {
            return content
        }
        let thinking = message.thinking.trimmingCharacters(in: .whitespacesAndNewlines)
        if !thinking.isEmpty {
            return thinking
        }
        return message.hostToolEvents
            .map { event in
                [event.name, event.display, event.text]
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .filter { !$0.isEmpty }
                    .joined(separator: "\n")
            }
            .filter { !$0.isEmpty }
            .joined(separator: "\n\n")
    }

}

private struct ChatMessageAttachment: Identifiable {
    let id: String
    let name: String
    let url: URL?
    let sizeBytes: Int64?

    var iconName: String {
        let ext = URL(fileURLWithPath: name).pathExtension.lowercased()
        return ["png", "jpg", "jpeg", "gif", "heic", "webp"].contains(ext) ? "photo" : "doc.text"
    }

    var sizeLabel: String? {
        guard let sizeBytes else { return nil }
        return ByteCountFormatter.string(fromByteCount: sizeBytes, countStyle: .file)
    }

    var detailLabel: String? {
        let fileType = URL(fileURLWithPath: name).pathExtension.uppercased()
        return [fileType.isEmpty ? nil : fileType, sizeLabel]
            .compactMap { $0 }
            .joined(separator: " · ")
            .nilIfEmpty
    }
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

private struct IOSOpenAttachmentPreviewKey: EnvironmentKey {
    static let defaultValue: ((URL) -> Void)? = nil
}

extension EnvironmentValues {
    var iosOpenAttachmentPreview: ((URL) -> Void)? {
        get { self[IOSOpenAttachmentPreviewKey.self] }
        set { self[IOSOpenAttachmentPreviewKey.self] = newValue }
    }
}

private struct ChatAttachmentPreviewItem: Identifiable {
    let id = UUID()
    let url: URL
}

struct ChatAttachmentQuickLook: UIViewControllerRepresentable {
    let url: URL

    func makeCoordinator() -> Coordinator {
        Coordinator(url: url)
    }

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

        init(url: URL) {
            self.url = url
        }

        func numberOfPreviewItems(in controller: QLPreviewController) -> Int { 1 }

        func previewController(_ controller: QLPreviewController, previewItemAt index: Int) -> QLPreviewItem {
            url as NSURL
        }
    }
}

enum ChatMarkdownDisplayNormalizer {
    static func preservingSoftLineBreaks(in markdown: String) -> String {
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard lines.count > 1 else { return markdown }

        var output = ""
        var inFence = false

        for index in lines.indices {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            let isFence = trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~")

            output += line

            guard index < lines.index(before: lines.endIndex) else { continue }

            if isFence {
                inFence.toggle()
                output += "\n"
                continue
            }

            let nextLine = lines[lines.index(after: index)]
            let nextTrimmed = nextLine.trimmingCharacters(in: .whitespaces)
            let alreadyHardBreak = line.hasSuffix("  ") || line.hasSuffix("\\")
            let shouldPreserveAsHardBreak = !inFence && !trimmed.isEmpty && !nextTrimmed.isEmpty && !alreadyHardBreak

            output += shouldPreserveAsHardBreak ? "  \n" : "\n"
        }

        return output
    }
}

private struct ChatMarkdownInputBridge: UIViewRepresentable {
    let input: AppleMarkdownRenderSnapshot
    let scheduler: AppleMarkdownPresentationScheduler
    func makeUIView(context: Context) -> UIView { UIView(frame: .zero) }
    func updateUIView(_ uiView: UIView, context: Context) { scheduler.submit(input) }
}

struct ChatSmoothStreamingMarkdownView: View {
    let content: String
    let isStreaming: Bool
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(content: String, isStreaming: Bool) {
        self.content = content
        self.isStreaming = isStreaming
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: content, isStreaming: isStreaming)))
    }

    var body: some View {
        let current = presentation.snapshot
        let blocks = presentation.buffer.renderBlocks(settleTail: !current.isStreaming)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(blocks) { block in
                ChatStableStreamingMarkdownBlockView(block: block, isStreaming: current.isStreaming)
                    .equatable()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier(block.isMutableTail
                        ? "chat.assistant.markdown.tail"
                        : "chat.assistant.markdown.committed.\(block.ordinal)")
            }
            if current.isStreaming {
                ChatStreamingActivityIndicator()
                    .frame(height: 8, alignment: .leading)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(ChatMarkdownInputBridge(
            input: .init(content: content, isStreaming: isStreaming), scheduler: presentation)
            .frame(width: 0, height: 0))
        .onDisappear { presentation.cancel() }
    }
}

private struct ChatStableStreamingMarkdownBlockView: View, Equatable {
    let block: AppleStreamingMarkdownRenderBlock
    let isStreaming: Bool

    static func == (
        lhs: ChatStableStreamingMarkdownBlockView,
        rhs: ChatStableStreamingMarkdownBlockView
    ) -> Bool {
        lhs.block.hasSameRenderedContent(as: rhs.block)
            && lhs.isStreaming == rhs.isStreaming
    }

    var body: some View {
        ChatMarkdownView(
            content: block.isMutableTail
                ? AppleStreamingMarkdownTailNormalizer.stabilize(block.markdown)
                : block.markdown
        )
        .environment(\.appleStreamingRevealActive, isStreaming)
    }
}

extension AppleStreamingMarkdownRenderBlock {
    func hasSameRenderedContent(as other: Self) -> Bool {
        ordinal == other.ordinal && markdown == other.markdown
    }
}

private struct ChatStreamingActivityIndicator: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false

    private var isPaused: Bool {
        reduceMotion || scenePhase != .active || !isVisible
    }

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 20, paused: isPaused)) { context in
            let time = context.date.timeIntervalSinceReferenceDate
            HStack(spacing: 4) {
                ForEach(0..<3, id: \.self) { index in
                    let phase = isPaused ? 0.5 : (sin(time * .pi * 2.0 - Double(index) * 0.85) + 1) / 2
                    Circle()
                        .fill(Color.secondary.opacity(isPaused ? 0.42 : (0.20 + phase * 0.52)))
                        .frame(width: 4, height: 4)
                }
            }
            .frame(height: 8)
            .accessibilityLabel(NSLocalizedString("chat.streaming.active", value: "Generating response", comment: "Streaming response activity"))
        }
        .onAppear { isVisible = true }
        .onDisappear { isVisible = false }
    }
}

/// Bounded NSCache for parsed Markdown blocks so scrolling and re-rendering chat bubbles
/// stays O(1) instead of reparsing every SwiftUI body pass.
final class ChatMarkdownBlockCache: @unchecked Sendable {
    static let shared = ChatMarkdownBlockCache()

    private final class Entry {
        let blocks: [ChatMarkdownRenderedBlock]
        init(_ blocks: [ChatMarkdownRenderedBlock]) {
            self.blocks = blocks
        }
    }

    private let cache: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 256
        cache.totalCostLimit = 4 * 1024 * 1024
        return cache
    }()

    fileprivate func blocks(for content: String) -> [ChatMarkdownRenderedBlock] {
        let key = content as NSString
        if let hit = cache.object(forKey: key) {
            return hit.blocks
        }
        var occurrence: [String: Int] = [:]
        let parsed = ChatMarkdownBlockParser.parse(content).map { block in
            let kind = block.runtimeKind
            let index = occurrence[kind, default: 0]
            occurrence[kind] = index + 1
            return ChatMarkdownRenderedBlock(id: "\(kind)-\(index)", block: block)
        }
        cache.setObject(Entry(parsed), forKey: key, cost: max(64, content.utf8.count))
        return parsed
    }

    func cachedBlockIDs(for content: String) -> [String] {
        blocks(for: content).map(\.id)
    }

    func removeAll() {
        cache.removeAllObjects()
    }
}

struct ChatMarkdownView: View {
    let content: String

    private var blocks: [ChatMarkdownRenderedBlock] {
        ChatMarkdownBlockCache.shared.blocks(for: content)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(blocks) { rendered in
                blockView(rendered.block)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func blockView(_ block: ChatMarkdownBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            ChatMarkdownInlineText(text)
                .font(headingFont(level))
                .foregroundColor(.primary)
                .padding(.top, level <= 2 ? 4 : 2)
                .padding(.bottom, 1)
                .accessibilityElement(children: .combine)
                .accessibilityLabel(Text(text))
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("chat.assistant.markdown.heading.\(level)")
        case .paragraph(let text):
            ChatMarkdownInlineText(text)
                .font(.body)
                .foregroundColor(.primary)
                .lineSpacing(IOSChatProseMetrics.lineSpacing)
        case .unorderedList(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    ChatMarkdownListItemView(item: items[index])
                }
            }
            .accessibilityIdentifier("chat.assistant.markdown.unordered-list")
        case .orderedList(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(items[index].number).")
                            .font(.body.weight(.semibold))
                            .foregroundColor(.secondary)
                            .monospacedDigit()
                        ChatMarkdownInlineText(items[index].text)
                            .font(.body)
                            .foregroundColor(.primary)
                            .lineSpacing(IOSChatProseMetrics.lineSpacing)
                    }
                }
            }
            .accessibilityIdentifier("chat.assistant.markdown.ordered-list")
        case .quote(let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(DesignTokens.primaryColor.opacity(0.55))
                    .frame(width: 3)
                ChatMarkdownInlineText(text)
                    .font(.callout)
                    .foregroundColor(.secondary)
                    .lineSpacing(3)
            }
            .padding(.vertical, 2)
        case .code(let language, let text):
            ChatMarkdownCodeBlock(language: language, text: text)
        case .math(let text):
            ChatMarkdownMathBlock(text: text)
        case .mermaid(let text):
            ChatMarkdownMermaidBlock(source: text)
        case .table(let table):
            ChatMarkdownTableBlock(table: table)
        case .rule:
            NolaDivider()
                .padding(.vertical, 4)
        }
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1:
            return .title3.weight(.bold)
        case 2:
            return .headline.weight(.bold)
        case 3:
            return .subheadline.weight(.bold)
        default:
            return .callout.weight(.semibold)
        }
    }
}

fileprivate struct ChatMarkdownRenderedBlock: Identifiable {
    let id: String
    let block: ChatMarkdownBlock
}

private final class ChatMarkdownInlineCacheEntry: NSObject {
    let tokens: [ChatMarkdownInlineToken]
    let attributed: AttributedString?
    init(tokens: [ChatMarkdownInlineToken], attributed: AttributedString?) {
        self.tokens = tokens
        self.attributed = attributed
    }
}

private enum ChatMarkdownInlineCache {
    private static let tokensCache: NSCache<NSString, ChatMarkdownInlineCacheEntry> = {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 512
        return storage
    }()

    private static let attributedCache: NSCache<NSString, ChatMarkdownInlineCacheEntry> = {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 512
        return storage
    }()

    static func tokens(for text: String) -> [ChatMarkdownInlineToken] {
        let key = text as NSString
        if let hit = tokensCache.object(forKey: key) {
            return hit.tokens
        }
        let parsed = ChatMarkdownInlineMathParser.parse(text)
        tokensCache.setObject(ChatMarkdownInlineCacheEntry(tokens: parsed, attributed: nil), forKey: key)
        return parsed
    }

    static func attributed(for value: String) -> AttributedString {
        let key = value as NSString
        if let hit = attributedCache.object(forKey: key), let cached = hit.attributed {
            return cached
        }
        let normalized = ChatMarkdownDisplayNormalizer.preservingSoftLineBreaks(in: value)
        let parsed = (try? AttributedString(
            markdown: normalized,
            options: AttributedString.MarkdownParsingOptions(
                interpretedSyntax: .inlineOnlyPreservingWhitespace,
                failurePolicy: .returnPartiallyParsedIfPossible
            )
        )) ?? AttributedString(value)
        let styled = AppleInlineReferenceStyle.applying(to: parsed, color: DesignTokens.secondaryContentColor)
        attributedCache.setObject(ChatMarkdownInlineCacheEntry(tokens: [], attributed: styled), forKey: key)
        return styled
    }
}

private struct ChatMarkdownInlineText: View {
    let text: String
    private let tokens: [ChatMarkdownInlineToken]

    init(_ text: String) {
        self.text = text
        self.tokens = ChatMarkdownInlineCache.tokens(for: text)
    }

    var body: some View {
        if tokens.allSatisfy(\.isPlainText) {
            AppleStreamingAttributedText(value: ChatMarkdownInlineCache.attributed(for: text))
        } else {
            ChatInlineFlowLayout(horizontalSpacing: 0, verticalSpacing: 3) {
                ForEach(tokens.indices, id: \.self) { index in
                    switch tokens[index] {
                    case .text(let value):
                        if !value.isEmpty {
                            AppleStreamingAttributedText(value: ChatMarkdownInlineCache.attributed(for: value))
                        }
                    case .math(let value):
                        ChatMathLabel(
                            equation: value,
                            mode: .text,
                            fontSize: 17,
                            alignment: .center
                        )
                        .frame(minWidth: 18, minHeight: 22)
                        .padding(.horizontal, 3)
                    }
                }
            }
        }
    }
}

private struct ChatMarkdownListItem {
    let text: String
    let taskState: TaskState?

    enum TaskState {
        case checked
        case unchecked
    }
}

private struct ChatMarkdownListItemView: View {
    let item: ChatMarkdownListItem

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let taskState = item.taskState {
                Image(systemName: taskState == .checked ? "checkmark.square.fill" : "square")
                    .font(.body.weight(.semibold))
                    .foregroundColor(taskState == .checked ? DesignTokens.primaryColor : .secondary)
                    .accessibilityHidden(true)
            } else {
                Text("•")
                    .font(.body.weight(.semibold))
                    .foregroundColor(.secondary)
            }
            ChatMarkdownInlineText(item.text)
                .font(.body)
                .foregroundColor(.primary)
                .lineSpacing(IOSChatProseMetrics.lineSpacing)
        }
        .accessibilityElement(children: .combine)
        .accessibilityValue(item.taskState.map { state in
            NSLocalizedString(state == .checked ? "chat.checklist.checked" : "chat.checklist.unchecked", comment: "Markdown checklist state")
        } ?? "")
    }
}

enum ChatMarkdownInlineToken: Equatable {
    case text(String)
    case math(String)

    var isPlainText: Bool {
        if case .text = self { return true }
        return false
    }
}

enum ChatMarkdownInlineMathParser {
    static func parse(_ text: String) -> [ChatMarkdownInlineToken] {
        guard text.contains("$") || text.contains("\\(") else {
            return [.text(text)]
        }

        var tokens: [ChatMarkdownInlineToken] = []
        var scan = text.startIndex
        var textStart = text.startIndex
        var foundMath = false

        func appendText(upTo index: String.Index) {
            guard textStart < index else { return }
            tokens.append(.text(String(text[textStart..<index])))
        }

        while scan < text.endIndex {
            // Skip inline code spans (`...`) so literal `$` inside code is never parsed as math.
            if text[scan] == "`", !isEscaped(scan, in: text) {
                var ticksEnd = scan
                while ticksEnd < text.endIndex, text[ticksEnd] == "`" {
                    ticksEnd = text.index(after: ticksEnd)
                }
                let delimiter = String(text[scan..<ticksEnd])
                if let closingRange = text[ticksEnd...].range(of: delimiter) {
                    scan = closingRange.upperBound
                    continue
                }
                scan = ticksEnd
                continue
            }

            if text[scan] == "$", isValidOpeningSingleDollar(at: scan, in: text) {
                let start = text.index(after: scan)
                if let close = closingSingleDollar(in: text, from: start) {
                    let body = String(text[start..<close]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !body.isEmpty {
                        appendText(upTo: scan)
                        tokens.append(.math(body))
                        foundMath = true
                        scan = text.index(after: close)
                        textStart = scan
                        continue
                    }
                }
            }

            if text[scan...].starts(with: "\\("), !isEscaped(scan, in: text) {
                let start = text.index(scan, offsetBy: 2)
                if let close = text[start...].range(of: "\\)")?.lowerBound {
                    let body = String(text[start..<close]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !body.isEmpty {
                        appendText(upTo: scan)
                        tokens.append(.math(body))
                        foundMath = true
                        scan = text.index(close, offsetBy: 2)
                        textStart = scan
                        continue
                    }
                }
            }

            scan = text.index(after: scan)
        }

        guard foundMath else {
            return [.text(text)]
        }

        if textStart < text.endIndex {
            tokens.append(.text(String(text[textStart...])))
        }

        return tokens.isEmpty ? [.text(text)] : splitPlainTextTokens(tokens)
    }

    static func splitPlainTextTokens(_ tokens: [ChatMarkdownInlineToken]) -> [ChatMarkdownInlineToken] {
        tokens.flatMap { token -> [ChatMarkdownInlineToken] in
            guard case .text(let value) = token else { return [token] }
            var parts: [ChatMarkdownInlineToken] = []
            var current = ""
            var index = value.startIndex

            func flushCurrent() {
                guard !current.isEmpty else { return }
                parts.append(.text(current))
                current = ""
            }

            while index < value.endIndex {
                let character = value[index]
                let nextIndex = value.index(after: index)

                // Keep short inline code spans (`...`) and bold spans (**...**) intact for markdown rendering.
                if character == "`", let close = value[nextIndex...].firstIndex(of: "`") {
                    flushCurrent()
                    let end = value.index(after: close)
                    parts.append(.text(String(value[index..<end])))
                    index = end
                    continue
                }
                if value[index...].starts(with: "**"),
                   let afterOpen = value.index(index, offsetBy: 2, limitedBy: value.endIndex),
                   let closeRange = value[afterOpen...].range(of: "**") {
                    flushCurrent()
                    parts.append(.text(String(value[index..<closeRange.upperBound])))
                    index = closeRange.upperBound
                    continue
                }

                current.append(character)
                let nextCharacter = nextIndex < value.endIndex ? value[nextIndex] : nil

                if character.isWhitespace {
                    flushCurrent()
                } else if isOpeningPunctuation(character) {
                    // Keep opening brackets/quotes attached to the following character.
                } else if isCJKBreakable(character) || isClosingPunctuation(character) {
                    if let nextCharacter, isClosingPunctuation(nextCharacter) {
                        // Keep consecutive closing punctuation attached to this character.
                    } else {
                        flushCurrent()
                    }
                } else if let nextCharacter, isCJKScalar(nextCharacter) || isOpeningPunctuation(nextCharacter) {
                    flushCurrent()
                }

                index = nextIndex
            }
            flushCurrent()
            return parts
        }
    }

    private static func isValidOpeningSingleDollar(at index: String.Index, in text: String) -> Bool {
        guard !isEscaped(index, in: text) else { return false }
        let after = text.index(after: index)
        guard after < text.endIndex else { return false }
        // Reject `$$` (display math / empty dollar pair).
        if text[after] == "$" { return false }
        if index > text.startIndex {
            let before = text[text.index(before: index)]
            if before == "$" { return false }
            // Reject postfix currency like `250$–180$`.
            if isASCIIDigit(before) { return false }
        }
        // Pandoc/CommonMark rule: opening `$` must not be followed by whitespace.
        return !text[after].isWhitespace
    }

    private static func closingSingleDollar(in text: String, from start: String.Index) -> String.Index? {
        var index = start
        while index < text.endIndex {
            let ch = text[index]
            if ch == "\n" { return nil }
            if ch == "$", !isEscaped(index, in: text) {
                guard index > start else { return nil }
                let after = text.index(after: index)
                if after < text.endIndex, text[after] == "$" {
                    return nil
                }
                // Pandoc/CommonMark rule: closing `$` must not be preceded by whitespace
                // and must not be followed by an ASCII digit (e.g. `$250 ... $180`).
                let before = text[text.index(before: index)]
                if before.isWhitespace {
                    return nil
                }
                if after < text.endIndex, isASCIIDigit(text[after]) {
                    return nil
                }
                return index
            }
            index = text.index(after: index)
        }
        return nil
    }

    private static func isASCIIDigit(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first, character.unicodeScalars.count == 1 else {
            return false
        }
        return scalar.value >= 0x30 && scalar.value <= 0x39
    }

    private static func isCJKScalar(_ character: Character) -> Bool {
        character.unicodeScalars.contains { scalar in
            switch scalar.value {
            case 0x2E80...0x2EFF, // CJK Radicals Supplement
                 0x3040...0x309F, // Hiragana
                 0x30A0...0x30FF, // Katakana
                 0x31F0...0x31FF, // Katakana Phonetic Extensions
                 0x3400...0x4DBF, // CJK Unified Ideographs Extension A
                 0x4E00...0x9FFF, // CJK Unified Ideographs
                 0xAC00...0xD7AF, // Hangul Syllables
                 0xF900...0xFAFF, // CJK Compatibility Ideographs
                 0x20000...0x2FA1F: // CJK Extension B-F & Compatibility Supplement
                return true
            default:
                return false
            }
        }
    }

    private static func isCJKBreakable(_ character: Character) -> Bool {
        isCJKScalar(character)
    }

    private static func isOpeningPunctuation(_ character: Character) -> Bool {
        switch character {
        case "（", "【", "《", "「", "『", "“", "‘", "〈", "〔", "｛":
            return true
        default:
            return false
        }
    }

    private static func isClosingPunctuation(_ character: Character) -> Bool {
        switch character {
        case "，", "。", "、", "；", "：", "？", "！", "）", "】", "》", "」", "』", "”", "’", "〉", "〕", "｝", "…", "—",
             ",", ".", ";", ":", "?", "!", ")", "]", "}":
            return true
        default:
            return false
        }
    }

    private static func isEscaped(_ index: String.Index, in text: String) -> Bool {
        guard index > text.startIndex else { return false }
        var slashCount = 0
        var current = text.index(before: index)
        while true {
            if text[current] == "\\" {
                slashCount += 1
            } else {
                break
            }
            if current == text.startIndex { break }
            current = text.index(before: current)
        }
        return slashCount % 2 == 1
    }
}

struct ChatInlineFlowLayout: Layout {
    let horizontalSpacing: CGFloat
    let verticalSpacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 320
        let rows = rows(for: subviews, maxWidth: width)
        let height = rows.reduce(CGFloat.zero) { partial, row in
            partial + row.height
        } + CGFloat(max(0, rows.count - 1)) * verticalSpacing
        let widest = rows.map(\.width).max() ?? 0
        return CGSize(width: proposal.width ?? min(width, widest), height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let rows = rows(for: subviews, maxWidth: bounds.width)
        var y = bounds.minY
        for row in rows {
            var x = bounds.minX
            for item in row.items {
                let size = item.size
                item.subview.place(
                    at: CGPoint(x: x, y: y + (row.height - size.height) / 2),
                    proposal: ProposedViewSize(width: min(size.width, max(1, bounds.width)), height: size.height)
                )
                x += size.width + horizontalSpacing
            }
            y += row.height + verticalSpacing
        }
    }

    private func rows(for subviews: Subviews, maxWidth: CGFloat) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        let widthLimit = max(1, maxWidth)

        for subview in subviews {
            let natural = subview.sizeThatFits(.unspecified)
            let size: CGSize
            if natural.width > widthLimit {
                let wrapped = subview.sizeThatFits(ProposedViewSize(width: widthLimit, height: nil))
                size = CGSize(width: min(wrapped.width, widthLimit), height: wrapped.height)
            } else {
                size = natural
            }
            let nextWidth = current.items.isEmpty
                ? size.width
                : current.width + horizontalSpacing + size.width
            if !current.items.isEmpty, nextWidth > widthLimit {
                rows.append(current)
                current = Row()
            }
            current.append(subview: subview, size: size, spacing: horizontalSpacing)
        }

        if !current.items.isEmpty {
            rows.append(current)
        }
        return rows
    }

    private struct Row {
        var items: [Item] = []
        var width: CGFloat = 0
        var height: CGFloat = 0

        mutating func append(subview: LayoutSubview, size: CGSize, spacing: CGFloat) {
            if !items.isEmpty {
                width += spacing
            }
            items.append(Item(subview: subview, size: size))
            width += size.width
            height = max(height, size.height)
        }
    }

    private struct Item {
        let subview: LayoutSubview
        let size: CGSize
    }
}

private struct ChatMarkdownCodeBlock: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let language: String?
    let text: String
    @State private var showCopiedHint = false
    @State private var copyFeedbackTask: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(codeLabel.uppercased())
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .tracking(0.5)
                    .foregroundColor(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                Spacer(minLength: 8)
                Button {
                    copyCode()
                } label: {
                    Label(
                        showCopiedHint
                            ? NSLocalizedString("chat.markdown.code.copied", value: "已复制", comment: "Code copied")
                            : NSLocalizedString("chat.markdown.code.copy", value: "复制", comment: "Copy code"),
                        systemImage: showCopiedHint ? "checkmark" : "doc.on.doc"
                    )
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(showCopiedHint ? DesignTokens.successColor : DesignTokens.primaryColor)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(
                        (showCopiedHint ? DesignTokens.successColor.opacity(0.14) : Color.primary.opacity(0.07)),
                        in: Capsule()
                    )
                    .overlay {
                        Capsule()
                            .strokeBorder(
                                showCopiedHint
                                    ? DesignTokens.successColor.opacity(0.32)
                                    : DesignTokens.hairlineBorderColor(for: colorScheme),
                                lineWidth: 0.5
                            )
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(text.isEmpty)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(Color.primary.opacity(0.035))

            Rectangle()
                .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                .frame(height: 0.5)

            ScrollView(.horizontal, showsIndicators: true) {
                AppleStreamingAttributedText(value: AttributedString(text))
                    .font(.system(size: 13.5, design: .monospaced))
                    .lineSpacing(3.5)
                    .foregroundColor(.primary)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: true, vertical: false)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.rowFillColor.opacity(colorScheme == .dark ? 0.72 : 0.85))
        )
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
        .onDisappear {
            copyFeedbackTask?.cancel()
            showCopiedHint = false
        }
        .onChange(of: text) { _, _ in
            copyFeedbackTask?.cancel()
            showCopiedHint = false
        }
    }

    private func copyCode() {
        guard !text.isEmpty else { return }
        UIPasteboard.general.string = text
        NolaHaptics.success()
        copyFeedbackTask?.cancel()
        withAnimation(reduceMotion ? nil : .easeOut(duration: 0.12)) {
            showCopiedHint = true
        }
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.1)) } catch { return }
            withAnimation(reduceMotion ? nil : .easeIn(duration: 0.16)) {
                showCopiedHint = false
            }
        }
    }

    private var codeLabel: String {
        let normalized = language?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let normalized, !normalized.isEmpty else {
            return NSLocalizedString("chat.markdown.code", value: "代码", comment: "Code block label")
        }
        return normalized.lowercased()
    }
}

private struct ChatMarkdownTableData {
    let headers: [String]
    let alignments: [ChatMarkdownTableAlignment]
    let rows: [[String]]
}

private enum ChatMarkdownTableAlignment {
    case leading
    case center
    case trailing

    var frameAlignment: Alignment {
        switch self {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    var textAlignment: SwiftUI.TextAlignment {
        switch self {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }
}

private struct ChatMarkdownTableBlock: View {
    let table: ChatMarkdownTableData

    private var allRows: [[String]] {
        [table.headers] + table.rows
    }

    var body: some View {
        ScrollView(.horizontal, showsIndicators: true) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(allRows.indices, id: \.self) { rowIndex in
                    HStack(spacing: 0) {
                        let row = allRows[rowIndex]
                        ForEach(row.indices, id: \.self) { columnIndex in
                            let alignment = table.alignments.indices.contains(columnIndex)
                                ? table.alignments[columnIndex]
                                : .leading
                            ChatMarkdownInlineText(row[columnIndex])
                                .font(rowIndex == 0 ? .subheadline.weight(.semibold) : .subheadline)
                                .foregroundColor(.primary)
                                .lineSpacing(2)
                                .multilineTextAlignment(alignment.textAlignment)
                                .frame(minWidth: 120, maxWidth: 220, alignment: alignment.frameAlignment)
                                .padding(.horizontal, 10)
                                .padding(.vertical, 8)
                                .background(
                                    rowIndex == 0
                                        ? Color.primary.opacity(0.07)
                                        : Color.clear
                                )
                                .overlay(alignment: .topLeading) {
                                    Rectangle()
                                        .fill(DesignTokens.borderColor)
                                        .frame(width: 1)
                                        .opacity(columnIndex == 0 ? 0 : 1)
                                }
                        }
                    }
                    .overlay(alignment: .top) {
                        Rectangle()
                            .fill(DesignTokens.borderColor)
                            .frame(height: 1)
                            .opacity(rowIndex == 0 ? 0 : 1)
                    }
                }
            }
            .overlay(
                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                    .stroke(DesignTokens.borderColor, lineWidth: 1)
            )
            .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        }
    }
}

private struct ChatMarkdownMathBlock: View {
    @Environment(\.colorScheme) private var colorScheme
    let text: String

    private var mathContent: some View {
        ChatMathLabel(
            equation: text.trimmingCharacters(in: .whitespacesAndNewlines),
            mode: .display,
            fontSize: 21,
            alignment: .center
        )
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            mathContent
                .frame(maxWidth: .infinity, minHeight: 52, alignment: .center)
            ScrollView(.horizontal, showsIndicators: true) {
                mathContent
                    .frame(minHeight: 52, alignment: .center)
            }
        }
        .frame(maxWidth: .infinity)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.rowFillColor.opacity(colorScheme == .dark ? 0.65 : 0.72))
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
    }
}

private struct ChatMarkdownMermaidBlock: View {
    let source: String
    @Environment(\.colorScheme) private var colorScheme
    @State private var parseError: Error?
    @State private var diagramBounds: CGRect = .zero

    var body: some View {
        Group {
            if parseError == nil {
                ScrollView([.horizontal, .vertical], showsIndicators: true) {
                    MermaidDiagramView(
                        source: source,
                        theme: mermaidTheme,
                        parseError: $parseError,
                        diagramBounds: $diagramBounds
                    )
                    .frame(width: diagramSize.width, height: diagramSize.height)
                    .padding(12)
                }
                .frame(height: containerHeight)
            } else {
                ChatMarkdownCodeBlock(language: "mermaid", text: source)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.primaryColor.opacity(0.04))
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .stroke(DesignTokens.borderColor, lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        .onChange(of: source) { _, _ in
            parseError = nil
            diagramBounds = .zero
        }
        .onChange(of: colorScheme) { _, _ in
            diagramBounds = .zero
        }
    }

    private var mermaidTheme: DiagramTheme {
        let theme = colorScheme == .dark ? DiagramTheme.zincDark : DiagramTheme.zincLight
        return theme.withTransparent(true)
    }

    private var diagramSize: CGSize {
        guard diagramBounds.width > 0, diagramBounds.height > 0 else {
            return CGSize(width: 300, height: 180)
        }
        return CGSize(
            width: max(300, ceil(diagramBounds.width)),
            height: max(180, ceil(diagramBounds.height))
        )
    }

    private var containerHeight: CGFloat {
        min(640, max(180, diagramSize.height + 24))
    }
}

/// Renders LaTeX with SwiftMath and seamlessly composites CJK text (`\text{...}`,
/// `_{\text{...}}`, `^{\text{...}}`, and bare CJK runs) with native iOS PingFang/SF
/// glyphs on one shared Retina baseline so Chinese formulas never show tofu boxes.
@MainActor
enum IOSMathRenderer {
    private static let cache: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.countLimit = 256
        return c
    }()

    static func containsNonLatinMathText(_ latex: String) -> Bool {
        latex.unicodeScalars.contains { scalar in
            switch scalar.value {
            case 0x2E80...0x9FFF, 0xAC00...0xD7AF, 0xF900...0xFAFF, 0xFF00...0xFFEF, 0x20000...0x2FA1F:
                return true
            default:
                return false
            }
        }
    }

    private enum Token {
        enum ScriptStyle { case normal, subscriptText, superscriptText }
        case math(String)
        case text(String, ScriptStyle)
    }

    private static func tokenize(_ latex: String) -> [Token]? {
        let textCommands = ["\\text", "\\textrm", "\\mathrm", "\\textbf", "\\operatorname", "\\mbox"]
        var tokens: [Token] = []
        var mathBuf = ""
        var idx = latex.startIndex
        var depth = 0

        func flushMath() {
            if !mathBuf.isEmpty { tokens.append(.math(mathBuf)); mathBuf = "" }
        }

        func readBraced(from open: String.Index) -> (String, String.Index)? {
            guard open < latex.endIndex, latex[open] == "{" else { return nil }
            var d = 0
            var cur = open
            let inner = latex.index(after: open)
            while cur < latex.endIndex {
                let ch = latex[cur]
                if ch == "\\", latex.index(after: cur) < latex.endIndex {
                    cur = latex.index(cur, offsetBy: 2)
                    continue
                }
                if ch == "{" { d += 1 }
                else if ch == "}" {
                    d -= 1
                    if d == 0 { return (String(latex[inner..<cur]), latex.index(after: cur)) }
                }
                cur = latex.index(after: cur)
            }
            return nil
        }

        while idx < latex.endIndex {
            let ch = latex[idx]
            if depth == 0, (ch == "_" || ch == "^") {
                let next = latex.index(after: idx)
                if next < latex.endIndex, latex[next] == "{", let outer = readBraced(from: next) {
                    let trimmed = outer.0.trimmingCharacters(in: .whitespaces)
                    if let cmd = textCommands.first(where: { trimmed.hasPrefix($0 + "{") }),
                       let openIdx = trimmed.firstIndex(of: "{"),
                       let endIdx = trimmed.lastIndex(of: "}"),
                       endIdx == trimmed.index(before: trimmed.endIndex) {
                        let body = String(trimmed[trimmed.index(after: openIdx)..<endIdx])
                        if containsNonLatinMathText(body) {
                            _ = cmd
                            flushMath()
                            tokens.append(.text(body, ch == "_" ? .subscriptText : .superscriptText))
                            idx = outer.1
                            continue
                        }
                    } else if containsNonLatinMathText(trimmed), !trimmed.contains("\\") {
                        flushMath()
                        tokens.append(.text(trimmed, ch == "_" ? .subscriptText : .superscriptText))
                        idx = outer.1
                        continue
                    }
                }
            }
            if depth == 0, ch == "\\" {
                let tail = latex[idx...]
                if let cmd = textCommands.first(where: { tail.hasPrefix($0) }) {
                    var pos = latex.index(idx, offsetBy: cmd.count)
                    while pos < latex.endIndex, latex[pos].isWhitespace { pos = latex.index(after: pos) }
                    if let braced = readBraced(from: pos), containsNonLatinMathText(braced.0) {
                        flushMath()
                        tokens.append(.text(braced.0, .normal))
                        idx = braced.1
                        continue
                    }
                }
            }
            if depth == 0, containsNonLatinMathText(String(ch)) {
                flushMath()
                var end = latex.index(after: idx)
                while end < latex.endIndex, containsNonLatinMathText(String(latex[end])) || latex[end] == " " {
                    end = latex.index(after: end)
                }
                tokens.append(.text(String(latex[idx..<end]), .normal))
                idx = end
                continue
            }
            if ch == "\\" {
                let next = latex.index(after: idx)
                if next < latex.endIndex {
                    mathBuf.append(ch); mathBuf.append(latex[next])
                    idx = latex.index(after: next)
                    continue
                }
            }
            if ch == "{" { depth += 1 } else if ch == "}" { depth = max(0, depth - 1) }
            mathBuf.append(ch)
            idx = latex.index(after: idx)
        }
        flushMath()
        for token in tokens {
            if case .math(let s) = token, containsNonLatinMathText(s) { return nil }
        }
        return tokens
    }

    static func renderCompositeImage(latex: String, display: Bool, fontSize: CGFloat) -> UIImage? {
        let key = "\(display ? "D" : "I"):\(Int(fontSize)):\(latex)" as NSString
        if let cached = cache.object(forKey: key) { return cached }

        guard let tokens = tokenize(latex), !tokens.isEmpty else {
            return renderFallbackImage(latex: latex, fontSize: fontSize)
        }

        struct Piece {
            let draw: (CGPoint, CGFloat) -> Void
            let width: CGFloat
            let ascent: CGFloat
            let descent: CGFloat
        }

        let baseTextSize = max(13, fontSize * 0.88)
        let scriptTextSize = max(10, fontSize * 0.64)
        let pieceInsets = MTEdgeInsets(top: 1, left: 0.5, bottom: 1, right: 0.5)
        var pieces: [Piece] = []

        for token in tokens {
            switch token {
            case .math(let fragment):
                if fragment.trimmingCharacters(in: .whitespaces).isEmpty {
                    pieces.append(Piece(draw: { _, _ in }, width: display ? 5 : 3.5, ascent: baseTextSize * 0.7, descent: baseTextSize * 0.2))
                    continue
                }
                var mathImage = MathImage(
                    latex: fragment,
                    fontSize: fontSize,
                    textColor: UIColor.black,
                    labelMode: display ? .display : .text,
                    textAlignment: .left
                )
                mathImage.contentInsets = pieceInsets
                let (error, image, layout) = mathImage.asImage()
                guard error == nil, let image else {
                    return renderFallbackImage(latex: latex, fontSize: fontSize)
                }
                let ascent = layout.map { $0.ascent + pieceInsets.top } ?? (image.size.height * 0.78)
                let descent = layout.map { $0.descent + pieceInsets.bottom } ?? (image.size.height * 0.22)
                pieces.append(Piece(
                    draw: { origin, baselineY in
                        let rect = CGRect(x: origin.x, y: baselineY - ascent, width: image.size.width, height: image.size.height)
                        image.draw(in: rect)
                    },
                    width: image.size.width,
                    ascent: max(1, ascent),
                    descent: max(0, descent)
                ))
            case .text(let value, let style):
                let font: UIFont
                let yShift: CGFloat
                switch style {
                case .normal:
                    font = .systemFont(ofSize: baseTextSize, weight: .regular)
                    yShift = 0
                case .subscriptText:
                    font = .systemFont(ofSize: scriptTextSize, weight: .regular)
                    yShift = baseTextSize * 0.22
                case .superscriptText:
                    font = .systemFont(ofSize: scriptTextSize, weight: .regular)
                    yShift = -baseTextSize * 0.34
                }
                let attr = NSAttributedString(string: value, attributes: [
                    .font: font,
                    .foregroundColor: UIColor.black
                ])
                let size = attr.size()
                let rawAscent = font.ascender
                let rawDescent = abs(font.descender)
                let padX: CGFloat = style == .normal ? 2.0 : 1.0
                pieces.append(Piece(
                    draw: { origin, baselineY in
                        let drawY = baselineY - rawAscent + yShift
                        attr.draw(at: CGPoint(x: origin.x + padX, y: drawY))
                    },
                    width: ceil(size.width) + padX * 2,
                    ascent: max(1, rawAscent - yShift),
                    descent: max(0, rawDescent + yShift)
                ))
            }
        }

        let padH: CGFloat = display ? 4 : 2
        let padV: CGFloat = display ? 4 : 2
        let maxAscent = pieces.map(\.ascent).max() ?? baseTextSize
        let maxDescent = pieces.map(\.descent).max() ?? 4
        let totalWidth = max(1, ceil(pieces.reduce(0) { $0 + $1.width } + padH * 2))
        let totalHeight = max(1, ceil(maxAscent + maxDescent + padV * 2))
        let baselineY = padV + maxAscent

        let format = UIGraphicsImageRendererFormat()
        format.opaque = false
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: totalWidth, height: totalHeight), format: format)
        let image = renderer.image { _ in
            var x = padH
            for piece in pieces {
                piece.draw(CGPoint(x: x, y: 0), baselineY)
                x += piece.width
            }
        }.withRenderingMode(.alwaysTemplate)
        cache.setObject(image, forKey: key)
        return image
    }

    private static func renderFallbackImage(latex: String, fontSize: CGFloat) -> UIImage? {
        let cleaned = latex
            .replacingOccurrences(of: "\\text{", with: "")
            .replacingOccurrences(of: "\\mathrm{", with: "")
            .replacingOccurrences(of: "\\cdot", with: "·")
            .replacingOccurrences(of: "\\times", with: "×")
            .replacingOccurrences(of: "\\lambda", with: "λ")
            .replacingOccurrences(of: "\\Delta", with: "Δ")
            .replacingOccurrences(of: "\\approx", with: "≈")
            .replacingOccurrences(of: "\\le", with: "≤")
            .replacingOccurrences(of: "\\ge", with: "≥")
            .replacingOccurrences(of: "{", with: "")
            .replacingOccurrences(of: "}", with: "")
        let font = UIFont.systemFont(ofSize: max(13, fontSize * 0.88), weight: .regular)
        let attr = NSAttributedString(string: cleaned, attributes: [.font: font, .foregroundColor: UIColor.black])
        let size = attr.size()
        let pad: CGFloat = 3
        let format = UIGraphicsImageRendererFormat()
        format.opaque = false
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: ceil(size.width + pad * 2), height: ceil(size.height + pad * 2)), format: format)
        return renderer.image { _ in
            attr.draw(at: CGPoint(x: pad, y: pad))
        }.withRenderingMode(.alwaysTemplate)
    }
}

private struct ChatSwiftMathUILabel: UIViewRepresentable {
    let equation: String
    let mode: MTMathUILabelMode
    let fontSize: CGFloat
    let alignment: MTTextAlignment

    func makeUIView(context: Context) -> MTMathUILabel {
        let label = MTMathUILabel()
        label.contentInsets = UIEdgeInsets(top: 2, left: 2, bottom: 2, right: 2)
        label.displayErrorInline = true
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentHuggingPriority(.defaultHigh, for: .vertical)
        return label
    }

    func updateUIView(_ label: MTMathUILabel, context: Context) {
        label.latex = equation
        label.labelMode = mode
        label.textAlignment = alignment
        label.fontSize = fontSize
        label.textColor = UIColor.label
        label.backgroundColor = .clear
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: MTMathUILabel, context: Context) -> CGSize? {
        let measured = uiView.sizeThatFits(CGSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude))
        guard measured.width > 0, measured.height > 0 else { return nil }
        return CGSize(width: ceil(measured.width) + 4, height: max(28, ceil(measured.height) + 4))
    }
}

private struct ChatMathLabel: View {
    let equation: String
    let mode: MTMathUILabelMode
    let fontSize: CGFloat
    let alignment: MTTextAlignment

    var body: some View {
        if IOSMathRenderer.containsNonLatinMathText(equation),
           let image = IOSMathRenderer.renderCompositeImage(latex: equation, display: mode == .display, fontSize: fontSize) {
            Image(uiImage: image)
                .renderingMode(.template)
                .foregroundStyle(.primary)
                .accessibilityLabel(equation)
        } else {
            ChatSwiftMathUILabel(equation: equation, mode: mode, fontSize: fontSize, alignment: alignment)
        }
    }
}

private enum ChatMarkdownBlock {
    case heading(level: Int, text: String)
    case paragraph(String)
    case unorderedList([ChatMarkdownListItem])
    case orderedList([OrderedItem])
    case quote(String)
    case code(language: String?, text: String)
    case math(String)
    case mermaid(String)
    case table(ChatMarkdownTableData)
    case rule
}

private extension ChatMarkdownBlock {
    var runtimeKind: String {
        switch self {
        case .heading: return "heading"
        case .paragraph: return "paragraph"
        case .unorderedList: return "unordered-list"
        case .orderedList: return "ordered-list"
        case .quote: return "quote"
        case .code: return "code"
        case .math: return "math"
        case .mermaid: return "mermaid"
        case .table: return "table"
        case .rule: return "rule"
        }
    }
}

enum ChatMarkdownRuntimeInspector {
    static func blockKinds(in markdown: String) -> [String] {
        ChatMarkdownBlockParser.parse(markdown).map(\.runtimeKind)
    }
}

private struct OrderedItem {
    let number: Int
    let text: String
}

private enum ChatMarkdownBlockParser {
    static func parse(_ markdown: String) -> [ChatMarkdownBlock] {
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard !lines.isEmpty else { return [] }

        var blocks: [ChatMarkdownBlock] = []
        var paragraphLines: [String] = []
        var unorderedItems: [ChatMarkdownListItem] = []
        var orderedItems: [OrderedItem] = []
        var quoteLines: [String] = []
        var codeLines: [String] = []
        var tableHeader: [String]? = nil
        var tableAlignments: [ChatMarkdownTableAlignment] = []
        var tableRows: [[String]] = []
        var skipTableSeparatorIndex: Int? = nil
        var inFence = false
        var fenceMarker: String?
        var currentFenceLanguage: String?
        var mathLines: [String] = []
        var inMathBlock = false
        var mathCloseMarker: String?

        func flushParagraph() {
            let text = paragraphLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { blocks.append(.paragraph(text)) }
            paragraphLines.removeAll()
        }

        func flushUnorderedList() {
            if !unorderedItems.isEmpty { blocks.append(.unorderedList(unorderedItems)) }
            unorderedItems.removeAll()
        }

        func flushOrderedList() {
            if !orderedItems.isEmpty { blocks.append(.orderedList(orderedItems)) }
            orderedItems.removeAll()
        }

        func flushQuote() {
            let text = quoteLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { blocks.append(.quote(text)) }
            quoteLines.removeAll()
        }

        func flushTable() {
            guard let header = tableHeader else { return }
            let columnCount = header.count
            let normalizedRows = tableRows.map { normalizeTableRow($0, columnCount: columnCount) }
            let normalizedAlignments = normalizeTableAlignments(tableAlignments, columnCount: columnCount)
            blocks.append(.table(ChatMarkdownTableData(headers: header, alignments: normalizedAlignments, rows: normalizedRows)))
            tableHeader = nil
            tableAlignments.removeAll()
            tableRows.removeAll()
        }

        func flushTextBlocks() {
            flushTable()
            flushParagraph()
            flushUnorderedList()
            flushOrderedList()
            flushQuote()
        }

        for index in lines.indices {
            if skipTableSeparatorIndex == index {
                skipTableSeparatorIndex = nil
                continue
            }

            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if inMathBlock {
                if isMathClose(trimmed, marker: mathCloseMarker) {
                    blocks.append(.math(mathLines.joined(separator: "\n")))
                    mathLines.removeAll()
                    inMathBlock = false
                    mathCloseMarker = nil
                } else {
                    mathLines.append(line)
                }
                continue
            }

            if inFence {
                if isClosingFence(trimmed, marker: fenceMarker) {
                    let codeText = codeLines.joined(separator: "\n").trimmingCharacters(in: .newlines)
                    if currentFenceLanguage?.lowercased() == "mermaid" {
                        blocks.append(.mermaid(codeText))
                    } else {
                        blocks.append(.code(language: currentFenceLanguage, text: codeText))
                    }
                    codeLines.removeAll()
                    inFence = false
                    fenceMarker = nil
                    currentFenceLanguage = nil
                } else {
                    codeLines.append(line)
                }
                continue
            }

            if tableHeader != nil {
                if let rowCells = tableCells(in: line), !isTableSeparator(trimmed) {
                    tableRows.append(rowCells)
                    continue
                }
                flushTable()
            }

            if let marker = openingFenceMarker(in: trimmed) {
                flushTextBlocks()
                inFence = true
                fenceMarker = marker
                currentFenceLanguage = fenceLanguage(in: trimmed, marker: marker)
                codeLines.removeAll()
                continue
            }

            if let marker = openingMathMarker(in: trimmed) {
                flushTextBlocks()
                let rest = mathOpeningRemainder(in: trimmed, marker: marker)
                if let inlineMath = closedSingleLineMath(rest, marker: marker) {
                    blocks.append(.math(inlineMath))
                } else {
                    inMathBlock = true
                    mathCloseMarker = marker == "$$" ? "$$" : "\\]"
                    mathLines.removeAll()
                    if !rest.isEmpty {
                        mathLines.append(rest)
                    }
                }
                continue
            }

            if trimmed.isEmpty {
                flushTextBlocks()
                continue
            }

            if let headerCells = tableCells(in: line) {
                let nextIndex = index + 1
                if nextIndex < lines.count,
                   let alignments = tableSeparatorAlignments(lines[nextIndex].trimmingCharacters(in: .whitespaces)) {
                    flushTextBlocks()
                    tableHeader = headerCells
                    tableAlignments = alignments
                    tableRows.removeAll()
                    skipTableSeparatorIndex = nextIndex
                    continue
                }
            }

            if isHorizontalRule(trimmed) {
                flushTextBlocks()
                blocks.append(.rule)
                continue
            }

            if let heading = heading(in: trimmed) {
                flushTextBlocks()
                blocks.append(.heading(level: heading.level, text: heading.text))
                continue
            }

            if let item = unorderedItem(in: line) {
                flushParagraph()
                flushOrderedList()
                flushQuote()
                unorderedItems.append(item)
                continue
            }

            if let item = orderedItem(in: line) {
                flushParagraph()
                flushUnorderedList()
                flushQuote()
                orderedItems.append(item)
                continue
            }

            if let quote = quoteText(in: line) {
                flushParagraph()
                flushUnorderedList()
                flushOrderedList()
                quoteLines.append(quote)
                continue
            }

            flushUnorderedList()
            flushOrderedList()
            flushQuote()
            paragraphLines.append(line)
        }

        if inFence {
            let codeText = codeLines.joined(separator: "\n").trimmingCharacters(in: .newlines)
            blocks.append(.code(language: currentFenceLanguage, text: codeText))
        }
        if inMathBlock {
            blocks.append(.math(mathLines.joined(separator: "\n")))
        }
        flushTextBlocks()

        return blocks
    }

    private static func heading(in trimmedLine: String) -> (level: Int, text: String)? {
        var level = 0
        for character in trimmedLine {
            if character == "#" {
                level += 1
            } else {
                break
            }
        }
        guard (1...6).contains(level), trimmedLine.dropFirst(level).first == " " else { return nil }
        let text = String(trimmedLine.dropFirst(level + 1)).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : (level, text)
    }

    private static func unorderedItem(in line: String) -> ChatMarkdownListItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.count >= 3 else { return nil }
        let marker = trimmed.first
        guard marker == "-" || marker == "*" || marker == "+", trimmed.dropFirst().first == " " else { return nil }
        let text = String(trimmed.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return nil }
        if let task = taskListItem(from: text) {
            return task
        }
        return ChatMarkdownListItem(text: text, taskState: nil)
    }

    private static func orderedItem(in line: String) -> OrderedItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard let dotIndex = trimmed.firstIndex(of: ".") else { return nil }
        let numberText = String(trimmed[..<dotIndex])
        guard let number = Int(numberText), number > 0 else { return nil }
        let afterDot = trimmed.index(after: dotIndex)
        guard afterDot < trimmed.endIndex, trimmed[afterDot] == " " else { return nil }
        let textStart = trimmed.index(after: afterDot)
        guard textStart < trimmed.endIndex else { return nil }
        let text = String(trimmed[textStart...]).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : OrderedItem(number: number, text: text)
    }

    private static func quoteText(in line: String) -> String? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.first == ">" else { return nil }
        let text = String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }

    private static func openingFenceMarker(in trimmedLine: String) -> String? {
        if trimmedLine.hasPrefix("```") { return "```" }
        if trimmedLine.hasPrefix("~~~") { return "~~~" }
        return nil
    }

    private static func fenceLanguage(in trimmedLine: String, marker: String) -> String? {
        let info = String(trimmedLine.dropFirst(marker.count))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !info.isEmpty else { return nil }
        let language = info.split(whereSeparator: { $0.isWhitespace }).first.map(String.init) ?? info
        return language.isEmpty ? nil : language
    }

    private static func taskListItem(from text: String) -> ChatMarkdownListItem? {
        let prefixes: [(String, ChatMarkdownListItem.TaskState)] = [
            ("[x] ", .checked),
            ("[X] ", .checked),
            ("[ ] ", .unchecked),
        ]
        for (prefix, state) in prefixes where text.hasPrefix(prefix) {
            let taskText = String(text.dropFirst(prefix.count)).trimmingCharacters(in: .whitespaces)
            return taskText.isEmpty ? nil : ChatMarkdownListItem(text: taskText, taskState: state)
        }
        return nil
    }

    private static func openingMathMarker(in trimmedLine: String) -> String? {
        if trimmedLine.hasPrefix("$$") { return "$$" }
        if trimmedLine.hasPrefix("\\[") { return "\\[" }
        return nil
    }

    private static func mathOpeningRemainder(in trimmedLine: String, marker: String) -> String {
        String(trimmedLine.dropFirst(marker.count)).trimmingCharacters(in: .whitespaces)
    }

    private static func closedSingleLineMath(_ text: String, marker: String) -> String? {
        guard !text.isEmpty else { return nil }
        if marker == "$$", text.hasSuffix("$$") {
            return String(text.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if marker == "\\[", text.hasSuffix("\\]") {
            return String(text.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }

    private static func isMathClose(_ trimmedLine: String, marker: String?) -> Bool {
        guard let marker else { return false }
        return trimmedLine == marker
    }

    private static func isClosingFence(_ trimmedLine: String, marker: String?) -> Bool {
        guard let marker else { return false }
        return trimmedLine.hasPrefix(marker)
    }

    private static func isHorizontalRule(_ trimmedLine: String) -> Bool {
        let compact = trimmedLine.filter { !$0.isWhitespace }
        guard compact.count >= 3 else { return false }
        guard let first = compact.first, first == "-" || first == "*" || first == "_" else { return false }
        return compact.allSatisfy { $0 == first }
    }

    private static func tableCells(in line: String) -> [String]? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.contains("|") else { return nil }

        let withoutLeadingPipe = trimmed.hasPrefix("|") ? String(trimmed.dropFirst()) : trimmed
        let withoutEdgePipes = withoutLeadingPipe.hasSuffix("|")
            ? String(withoutLeadingPipe.dropLast())
            : withoutLeadingPipe
        let cells = splitTableCells(withoutEdgePipes)
        guard cells.count >= 2 else { return nil }
        return cells
    }

    private static func tableSeparatorAlignments(_ trimmedLine: String) -> [ChatMarkdownTableAlignment]? {
        guard let cells = tableCells(in: trimmedLine), cells.count >= 2 else { return nil }
        var alignments: [ChatMarkdownTableAlignment] = []
        for cell in cells {
            let token = cell.trimmingCharacters(in: .whitespaces)
            guard token.count >= 3, token.contains("-") else { return nil }
            guard token.allSatisfy({ $0 == "-" || $0 == ":" }) else { return nil }
            if token.hasPrefix(":"), token.hasSuffix(":") {
                alignments.append(.center)
            } else if token.hasSuffix(":") {
                alignments.append(.trailing)
            } else {
                alignments.append(.leading)
            }
        }
        return alignments
    }

    private static func isTableSeparator(_ trimmedLine: String) -> Bool {
        tableSeparatorAlignments(trimmedLine) != nil
    }

    private static func splitTableCells(_ row: String) -> [String] {
        var cells: [String] = []
        var current = ""
        var escaping = false
        for character in row {
            if escaping {
                current.append(character)
                escaping = false
            } else if character == "\\" {
                escaping = true
            } else if character == "|" {
                cells.append(current.trimmingCharacters(in: .whitespaces))
                current = ""
            } else {
                current.append(character)
            }
        }
        if escaping { current.append("\\") }
        cells.append(current.trimmingCharacters(in: .whitespaces))
        return cells
    }

    private static func normalizeTableRow(_ cells: [String], columnCount: Int) -> [String] {
        if cells.count == columnCount {
            return cells
        }
        if cells.count > columnCount {
            return Array(cells.prefix(columnCount))
        }
        return cells + Array(repeating: "", count: columnCount - cells.count)
    }

    private static func normalizeTableAlignments(_ alignments: [ChatMarkdownTableAlignment], columnCount: Int) -> [ChatMarkdownTableAlignment] {
        if alignments.count == columnCount {
            return alignments
        }
        if alignments.count > columnCount {
            return Array(alignments.prefix(columnCount))
        }
        return alignments + Array(repeating: .leading, count: columnCount - alignments.count)
    }
}

private struct ChatCoreTaskProjectionView: View {

    let projection: AgentCoreTaskProjection
    let parentConversationID: String?
    var showsSummary = true
    let controls: [IOSConversationProjectionV1.TaskControlPart]
    let onOpenResult: (AppleTaskChildDestination) -> Void
    let onCancel: (String) -> Void
    let onSendGuidance: (String, String) -> Void
    @State private var guidanceDrafts: [String: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(projection.orderedTasks) { task in
                VStack(alignment: .leading, spacing: 7) {
                    if showsSummary {
                    HStack(spacing: 8) {
                        Image(systemName: icon(for: task))
                            .foregroundStyle(color(for: task))
                        Text(title(for: task))
                            .font(.subheadline.weight(.semibold))
                        Spacer(minLength: 8)
                        Text(status(for: task.state))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                    }
                    if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
                        Label(
                            stallKind.displayMessage(statusMessage: task.trimmedStatusMessage),
                            systemImage: stallKind.iconName
                        )
                        .font(.caption.weight(.medium))
                        .foregroundStyle(stallKind.tint)
                        .fixedSize(horizontal: false, vertical: true)
                    } else if let step = task.currentStep, !task.state.isTerminal {
                        Text(step)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    } else if let statusMessage = task.trimmedStatusMessage, !task.state.isTerminal {
                        Text(statusMessage)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    if let progress = task.progress, !task.state.isTerminal {
                        ProgressView(value: progress)
                            .tint(color(for: task))
                    }
                    }
                    if let pending = projection.guidanceQueue(for: task.id)?.pending.last {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(NSLocalizedString(
                                "chat.task.guidance.pending",
                                value: "Guidance pending",
                                comment: "Queued task guidance status"
                            ))
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.tint)
                            Text(pending.content)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                        }
                    }
                    if controls.contains(where: { $0.taskID == task.id && $0.supportsGuidance && $0.parentRunID?.isEmpty == false }),
                       task.kind == .agent,
                       !task.state.isTerminal,
                       !task.cancelRequested {
                        HStack(spacing: 8) {
                            TextField(
                                NSLocalizedString(
                                    "chat.task.guidance.placeholder",
                                    value: "Guide this task",
                                    comment: "Task guidance input placeholder"
                                ),
                                text: guidanceBinding(for: task.id)
                            )
                            .font(.caption)
                            .nolaInputFieldSurface()
                            .submitLabel(.send)
                            .onSubmit { sendGuidance(task.id) }

                            Button {
                                sendGuidance(task.id)
                            } label: {
                                Image(systemName: "arrow.up.circle.fill")
                                    .frame(minWidth: 44, minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless)
                            .disabled(guidanceText(for: task.id).isEmpty)
                            .accessibilityLabel(NSLocalizedString(
                                "chat.task.guidance.send",
                                value: "Send guidance",
                                comment: "Send task guidance"
                            ))
                        }
                    }
                    HStack(spacing: 12) {
                        if task.kind == .agent, let child = task.lineage?.childSessionID,
                           !child.isEmpty, let parentConversationID,
                           let parentRunID = controls.first(where: { $0.taskID == task.id })?.parentRunID,
                           !parentRunID.isEmpty {
                            Button {
                                onOpenResult(AppleTaskChildDestination(parentConversationID: parentConversationID,
                                    parentRunID: parentRunID, taskID: task.id, childConversationID: child))
                            } label: {
                                Label(
                                    NSLocalizedString("chat.task.open_result", value: "Open result", comment: "Open Core task result"),
                                    systemImage: "arrow.up.right.square"
                                )
                                .frame(minHeight: 44)
                                .contentShape(Rectangle())
                            }
                            .font(.caption.weight(.medium))
                            .accessibilityIdentifier("chat.task.openResult.\(task.id)")
                        }
                        Spacer(minLength: 0)
                        if controls.contains(where: { $0.taskID == task.id && $0.supportsCancellation && $0.parentRunID?.isEmpty == false }),
                           !task.state.isTerminal && !task.cancelRequested {
                            Button {
                                onCancel(task.id)
                            } label: {
                                Text(NSLocalizedString("chat.task.cancel", value: "Cancel", comment: "Cancel Core task"))
                                    .frame(minWidth: 44, minHeight: 44)
                                    .contentShape(Rectangle())
                            }
                            .font(.caption.weight(.medium))
                            .buttonStyle(.borderless)
                        }
                    }
                }
                .padding(11)
                .background(Color.secondary.opacity(0.08), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("chat.task.\(task.id)")
            }
        }
    }

    private func title(for task: AgentCoreTaskHandle) -> String {
        if let custom = task.lineage?.title?.trimmingCharacters(in: .whitespacesAndNewlines), !custom.isEmpty {
            return custom
        }
        switch task.kind {
        case .agent: return NSLocalizedString("chat.task.agent", value: "Background agent", comment: "Core task kind")
        case .tool: return NSLocalizedString("chat.task.tool", value: "Background tool", comment: "Core task kind")
        case .skill: return NSLocalizedString("chat.task.skill", value: "Skill task", comment: "Core task kind")
        case .dataRefresh: return NSLocalizedString("chat.task.data_refresh", value: "Data refresh", comment: "Core task kind")
        }
    }

    private func status(for state: AgentCoreTaskState) -> String {
        switch state {
        case .queued: String(localized: "chat.task.state.queued")
        case .running: String(localized: "chat.task.state.running")
        case .waiting: String(localized: "chat.task.state.waiting")
        case .suspended: String(localized: "chat.task.state.suspended")
        case .retryWaiting: String(localized: "chat.task.state.retry_waiting")
        case .completed: String(localized: "chat.task.state.completed")
        case .sealed: String(localized: "chat.task.state.sealed")
        case .failed: String(localized: "chat.task.state.failed")
        case .cancelled: String(localized: "chat.task.state.cancelled")
        }
    }

    private func icon(for task: AgentCoreTaskHandle) -> String {
        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
            return stallKind.iconName
        }
        if task.state == .sealed { return "archivebox" }
        if task.state == .completed { return "checkmark.circle.fill" }
        if task.state == .failed || task.state == .cancelled { return "xmark.circle.fill" }
        switch task.kind {
        case .agent: return "person.crop.circle.badge.clock"
        case .tool: return "gearshape.2"
        case .skill: return "wand.and.stars"
        case .dataRefresh: return "arrow.clockwise"
        }
    }

    private func color(for task: AgentCoreTaskHandle) -> Color {
        if let stallKind = ChatTaskStallPresentation.kind(for: task), !task.state.isTerminal {
            return stallKind.tint
        }
        switch task.state {
        case .sealed: return .secondary
        case .completed: return .green
        case .failed: return .red
        case .cancelled: return .secondary
        case .suspended, .retryWaiting: return .orange
        case .queued, .running, .waiting: return .accentColor
        }
    }

    private func guidanceBinding(for taskId: String) -> Binding<String> {
        Binding(
            get: { guidanceDrafts[taskId] ?? "" },
            set: { guidanceDrafts[taskId] = $0 }
        )
    }

    private func guidanceText(for taskId: String) -> String {
        (guidanceDrafts[taskId] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private func sendGuidance(_ taskId: String) {
        let content = guidanceText(for: taskId)
        guard !content.isEmpty, controls.contains(where: { $0.taskID == taskId && $0.supportsGuidance }),
              let task = projection.tasks[taskId], !task.state.isTerminal, !task.cancelRequested else { return }
        guidanceDrafts[taskId] = ""
        onSendGuidance(taskId, content)
    }
}

nonisolated func resolveActiveHostPermissionEventID(
    requestID: String?,
    waitingEventIDs: [String],
    permissionOwners: [(requestID: String, toolCallID: String)]
) -> String? {
    guard let requestID else { return nil }
    let owners = permissionOwners.filter { $0.requestID == requestID }
    guard owners.count == 1, let owner = owners.first,
          waitingEventIDs.contains(owner.toolCallID) else { return nil }
    return owner.toolCallID
}

/// One stable process owner preserves the journal's reasoning/tool order.
/// Approval controls deliberately remain outside this collapsible surface.
nonisolated struct IOSMessagePartReadingKey: Hashable {
    let source: String
    let conversation: String
    let message: String
    let part: String
}

enum ChatExecutionProcessPolicy {
    static func heading(live: Bool, currentTitle: String?, containsTools: Bool) -> String {
        if live { return currentTitle?.trimmingCharacters(in: .whitespacesAndNewlines).nonEmpty
            ?? NSLocalizedString("chat.processing", value: "Processing", comment: "Run remains active between steps") }
        return containsTools ? NSLocalizedString("chat.execution_process", value: "Execution process", comment: "Ordered reasoning and tools") : L10n.chatThinkingProcess
    }

    static func isTerminal(_ state: IOSConversationProjectionV1.ActivityState) -> Bool {
        switch state { case .completed, .sealed, .cancelled, .failed: true; default: false }
    }

    static func activityTitle(_ state: IOSConversationProjectionV1.ActivityState) -> String {
        let key: String
        switch state {
        case .pending: key = "chat.host_tool.status.pending"
        case .running: key = "chat.host_tool.status.running"
        case .waitingForPermission: key = "chat.host_tool.status.permission_required"
        case .waitingForInput: key = "chat.host_tool.status.waiting_input"
        case .completed: key = "chat.host_tool.status.succeeded"
        case .sealed: key = "chat.task.state.sealed"
        case .cancelled: key = "chat.host_tool.status.cancelled"
        case .failed: key = "chat.step.failed"
        }
        return NSLocalizedString(key, comment: "Canonical activity status")
    }

    static func displayTitle(_ displayKey: String, fallbackKey: String) -> String {
        let missing = "__nola_missing_activity_translation__"
        let value = Bundle.main.localizedString(forKey: displayKey, value: missing, table: nil)
        return value == missing ? NSLocalizedString(fallbackKey, comment: "Canonical activity") : value
    }

    static func errorTitle(displayKey: String, localize: (String) -> String? = { key in
        let missing = "__nola_missing_step_error_translation__"
        let value = Bundle.main.localizedString(forKey: key, value: missing, table: nil)
        return value == missing ? nil : value
    }) -> String {
        localize(displayKey) ?? localize("chat.step.failed") ?? "This step failed"
    }

    static func taskControlShowsSummary(taskID: String, parts: [IOSConversationProjectionV1.Part]) -> Bool {
        !parts.contains { part in
            if case .task(_, _, let existingID, _, _, _, _, _, _) = part { return existingID == taskID }
            return false
        }
    }

    static func segments(_ parts: [IOSConversationProjectionV1.Part]) -> [AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>] {
        AppleMessagePartFlow.segments(parts, id: { $0.partID }, kind: {
            switch $0 { case .reasoning: .reasoning; case .tool: .tool; default: .content }
        })
    }

    static func segmentExpanded(choices: [Bool], liveReasoning: Bool) -> Bool {
        AppleMessagePartFlow.isExpanded(choices: choices, defaultExpanded: false)
    }

    static func isSegmentLive(
        _ segment: AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>,
        in segments: [AppleMessagePartFlowSegment<IOSConversationProjectionV1.Part>],
        runActive: Bool
    ) -> Bool {
        // A process segment stops spinning once body text follows it or every
        // activity inside it has settled, even while the overall run is wrapping up.
        guard runActive, segment.kind == .process, segments.last?.id == segment.id else {
            return false
        }
        return segment.parts.contains { part in
            switch part {
            case .reasoning(let reasoning): return !isTerminal(reasoning.state)
            case .tool(let tool): return !isTerminal(tool.state)
            default: return false
            }
        }
    }

    static func liveReasoning(_ parts: [IOSConversationProjectionV1.Part], live: Bool) -> [IOSConversationProjectionV1.Part] {
        guard live else { return [] }
        // Identify live reasoning for activity presentation. Disclosure choices
        // remain owned by the message even when segments regroup.
        return parts.filter {
            guard case .reasoning(let reasoning) = $0 else { return false }
            return reasoning.state == .running && !(reasoning.summary ?? "").isEmpty
        }
    }


}

struct ChatCanonicalExecutionProcess: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let parts: [IOSConversationProjectionV1.Part]
    let events: [HostAgentToolEvent]
    let activities: [AgentTraceActivity]
    let isLive: Bool
    @Binding var expanded: Bool
    let toolExpanded: (String) -> Binding<Bool>
    let technicalExpanded: (String) -> Binding<Bool>
    let reader: (String) -> Binding<HostToolTextSnapshot?>

    private var containsTools: Bool {
        parts.contains { if case .tool = $0 { true } else { false } }
    }

    private var currentTitle: String? {
        guard isLive else { return nil }
        let current = parts.last { part in
            switch part {
            case .tool(let tool): [.running, .pending].contains(tool.state)
            case .reasoning(let reasoning): reasoning.state == .running
            default: false
            }
        }
        switch current {
        case .tool(let tool) where [.running, .pending].contains(tool.state):
            return AppleToolDisplayName.localized(tool.capabilityID, title: tool.title) ?? (tool.title.isEmpty ? nil : tool.title)
        case .reasoning(let reasoning) where reasoning.state == .running:
            return NSLocalizedString("chat.thinking.active", value: "Thinking", comment: "Active live thinking title")
        default: return nil
        }
    }

    private var activeReasoningID: String? {
        let reasoning = parts.filter {
            if case .reasoning(let r) = $0, !(r.summary ?? "").isEmpty { return true }
            return false
        }
        if isLive {
            return reasoning.last(where: {
                if case .reasoning(let r) = $0 { return r.state == .running }
                return false
            })?.partID ?? reasoning.last?.partID
        }
        return reasoning.count == 1 ? reasoning.first?.partID : nil
    }

    static func liveReasoningTail(_ raw: String, maxChars: Int = 1800, maxLines: Int = 14) -> String {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let suffixStr = trimmed.count > maxChars ? String(trimmed.suffix(maxChars)) : trimmed
        let lines = suffixStr.split(separator: "\n", omittingEmptySubsequences: false)
        if lines.count > maxLines {
            return "…\n" + lines.suffix(maxLines).joined(separator: "\n")
        }
        return trimmed.count > maxChars ? ("…" + suffixStr) : suffixStr
    }

    var body: some View {
        let currentReasoningID = activeReasoningID
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 10) {
                ForEach(parts, id: \.partID) { part in
                    switch part {
                    case .reasoning(let reasoning):
                        if let summary = reasoning.summary, !summary.isEmpty {
                            let isActiveRound = part.partID == currentReasoningID
                            if isLive && reasoning.state == .running && isActiveRound {
                                ScrollViewReader { proxy in
                                    ScrollView(.vertical, showsIndicators: true) {
                                        VStack(alignment: .leading, spacing: 0) {
                                            Text(verbatim: Self.liveReasoningTail(summary))
                                                .font(.callout)
                                                .lineSpacing(3)
                                                .foregroundStyle(.secondary)
                                                .frame(maxWidth: .infinity, alignment: .leading)
                                                .padding(.top, 10)
                                                .padding(.bottom, 6)
                                                .accessibilityIdentifier("chat.assistant.thinking")
                                            Color.clear.frame(height: 1).id("ios-live-thinking-bottom")
                                        }
                                    }
                                    .frame(maxHeight: 168)
                                    .mask {
                                        LinearGradient(
                                            stops: [
                                                .init(color: .clear, location: 0.0),
                                                .init(color: .black, location: 0.16),
                                                .init(color: .black, location: 1.0),
                                            ],
                                            startPoint: .top,
                                            endPoint: .bottom
                                        )
                                    }
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 4)
                                    .background(
                                        RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                                            .fill(DesignTokens.rowFillColor.opacity(colorScheme == .dark ? 0.55 : 0.72))
                                    )
                                    .overlay {
                                        RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                                            .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                                    }
                                    .onAppear { proxy.scrollTo("ios-live-thinking-bottom", anchor: .bottom) }
                                    .onChange(of: summary.count) { _, _ in
                                        proxy.scrollTo("ios-live-thinking-bottom", anchor: .bottom)
                                    }
                                }
                            } else if isActiveRound {
                                ScrollView {
                                    Text(verbatim: summary)
                                        .font(.callout)
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .accessibilityIdentifier("chat.assistant.thinking")
                                }
                                .frame(maxHeight: 220)
                            } else {
                                DisclosureGroup {
                                    ScrollView {
                                        Text(verbatim: summary)
                                            .font(.callout)
                                            .foregroundStyle(.secondary)
                                            .textSelection(.enabled)
                                            .frame(maxWidth: .infinity, alignment: .leading)
                                    }
                                    .frame(maxHeight: 200)
                                } label: {
                                    Label(L10n.chatThinkingShort, systemImage: "sparkles")
                                        .font(.footnote)
                                        .foregroundStyle(.secondary)
                                }
                            }
                        }
                    case .tool(let tool):
                        if let event = events.first(where: { $0.id == tool.toolCallID })
                            ?? IOSConversationProjectionPresenter.toolEvent(part) {
                            HostToolEventCard(event: event,
                                activity: activities.first { $0.spanId == tool.toolCallID }, canonicalTool: tool,
                                readingExpansion: toolExpanded(part.partID),
                                technicalReadingExpansion: technicalExpanded(part.partID),
                                readingSelection: reader(part.partID))
                        }
                    default: EmptyView()
                    }
                }
            }.padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                if isLive {
                    if reduceMotion {
                        Circle()
                            .fill(DesignTokens.infoColor)
                            .frame(width: 7, height: 7)
                            .accessibilityHidden(true)
                    } else {
                        ProgressView()
                            .scaleEffect(0.72)
                            .tint(DesignTokens.infoColor)
                            .frame(width: 16, height: 16)
                            .accessibilityHidden(true)
                    }
                } else {
                    Image(systemName: containsTools ? "list.bullet" : "sparkles")
                        .font(.callout.weight(.medium))
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                }
                Text(ChatExecutionProcessPolicy.heading(live: isLive, currentTitle: currentTitle, containsTools: containsTools))
                    .lineLimit(1)
                    .font(.callout.weight(.medium))
                    .foregroundStyle(isLive ? DesignTokens.contentColor : .secondary)
            }
            .frame(minHeight: 44, alignment: .leading)
            .accessibilityIdentifier("chat.execution.process.toggle")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.execution.process")
    }
}

private struct HostToolEventsView: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let events: [HostAgentToolEvent]
    let activities: [AgentTraceActivity]
    let canonicalTools: [IOSConversationProjectionV1.ToolPart]
    let pendingPermissionRequest: HostAgentPermissionRequest?
    let onPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    @State private var expanded: Bool

    init(
        events: [HostAgentToolEvent],
        activities: [AgentTraceActivity],
        canonicalTools: [IOSConversationProjectionV1.ToolPart] = [],
        pendingPermissionRequest: HostAgentPermissionRequest?,
        onPermissionDecision: @escaping (String, HostAgentPermissionDecision) -> Void,
        expandedByDefault: Bool
    ) {
        self.events = events
        self.activities = activities
        self.canonicalTools = canonicalTools
        self.pendingPermissionRequest = pendingPermissionRequest
        self.onPermissionDecision = onPermissionDecision
        _expanded = State(initialValue: expandedByDefault)
    }

    private var visibleCanonicalTools: [IOSConversationProjectionV1.ToolPart] {
        canonicalTools.filter { tool in events.contains { $0.id == tool.toolCallID } }
    }

    private var activityStatus: String {
        let permissionRequired = events.filter { $0.status == .permissionRequired }.count
        let running = events.filter { event in
            event.status == .running && canonicalTools.first(where: { $0.toolCallID == event.id }).map { $0.state == .running } != false
        }.count
        let failed = events.filter { $0.status == .failed }.count
        let cancelled = events.filter { $0.status == .cancelled }.count
        if permissionRequired > 0 {
            return NSLocalizedString(
                "chat.host_tool.status.permission_required",
                value: "Confirmation required",
                comment: "Tool permission confirmation status"
            )
        }
        if visibleCanonicalTools.contains(where: { $0.state == .waitingForInput }) {
            return NSLocalizedString("chat.host_tool.status.waiting_input", value: "Input required", comment: "Tool waits for user input")
        }
        if running > 0 {
            return String(format: NSLocalizedString("chat.tool_activity.running_format", value: "%d running", comment: "Running tool count"), running)
        }
        if visibleCanonicalTools.contains(where: { $0.state == .pending }) {
            return NSLocalizedString("chat.host_tool.status.pending", value: "Pending", comment: "Tool is queued")
        }
        if failed > 0 {
            return String(format: NSLocalizedString("chat.tool_activity.failed_format", value: "%d failed", comment: "Failed tool count"), failed)
        }
        if cancelled > 0 {
            return String(format: NSLocalizedString("chat.tool_activity.cancelled_format", value: "%d cancelled", comment: "Cancelled tool count"), cancelled)
        }
        let sealed = visibleCanonicalTools.filter { $0.state == .sealed }.count
        if sealed == events.count && sealed > 0 {
            return NSLocalizedString("chat.host_tool.status.sealed", value: "Sealed", comment: "Activity is sealed, not necessarily successful")
        }
        return String(format: NSLocalizedString("chat.tool_activity.completed_format", value: "%d completed", comment: "Completed tool count"), events.count - sealed)
    }

    private var activityTint: Color {
        if events.contains(where: { $0.status == .permissionRequired }) { return .orange }
        if events.contains(where: { $0.status == .running }) { return DesignTokens.primaryColor }
        if events.contains(where: { $0.status == .failed }) { return DesignTokens.dangerColor }
        if events.contains(where: { $0.status == .cancelled }) { return .secondary }
        return DesignTokens.successColor
    }

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(events) { event in
                    HostToolEventCard(
                        event: event,
                        activity: activities.first(where: { $0.spanId == event.id }),
                        canonicalTool: canonicalTools.first { $0.toolCallID == event.id }
                    )
                    .nolaDisclosureTransition(reduceMotion: reduceMotion)
                }
            }
            .padding(.top, 8)
        } label: {
            HStack(spacing: 8) {
                    Image(systemName: "wrench.and.screwdriver")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(DesignTokens.primaryColor)
                    Text(NSLocalizedString("chat.tool_activity", value: "Tool activity", comment: "Tool activity group title"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.primary)
                    Spacer(minLength: 0)
                    Text(activityStatus)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(activityTint)
            }
            .padding(.horizontal, 4)
            .padding(.vertical, 6)
            .accessibilityValue(activityStatus)
            .accessibilityIdentifier("chat.assistant.tools.toggle")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle())
        .animation(reduceMotion ? nil : DesignTokens.disclosureAnimation, value: expanded)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.tools")

        // A current challenge stays actionable even when the tool group is
        // collapsed. Historical tool metadata is never approval authority.
        if let pendingPermissionRequest {
            HostPermissionDecisionCard(request: pendingPermissionRequest, onPermissionDecision: onPermissionDecision)
        }
    }
}

private struct HostToolScreenshotView: View {
    @Environment(\.iosHostScreenshotPinnedSHA256) private var boundPinnedSHA256
    let screenshotURL: URL
    @State private var imageData: Data?
    @State private var loadFailed = false

    var body: some View {
        Link(destination: screenshotURL) {
            content
                .frame(maxHeight: 220)
                .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        }
        .task(id: screenshotURL) {
            await loadImageIfNeeded()
        }
    }

    @ViewBuilder
    private var content: some View {
        if let imageData, let image = UIImage(data: imageData) {
            Image(uiImage: image)
                .resizable()
                .scaledToFit()
        } else if loadFailed {
            Label(NSLocalizedString("chat.host_tool.open_screenshot", value: "打开截图", comment: "Open screenshot label"), systemImage: "photo")
                .font(.caption)
        } else {
            HStack(spacing: 8) {
                ProgressView().scaleEffect(0.65)
                Text(NSLocalizedString("chat.host_tool.loading_screenshot", value: "加载截图…", comment: "Loading screenshot text"))
            }
            .font(.caption)
        }
    }

    @MainActor
    private func loadImageIfNeeded() async {
        guard imageData == nil else { return }
        let url = screenshotURL
        let boundPin = boundPinnedSHA256
        do {
            let resolved: (pin: String?, token: String?) = await Task.detached(priority: .userInitiated) {
                guard let scheme = url.scheme?.lowercased(),
                      let host = url.host?.lowercased() else {
                    return (boundPin, nil)
                }
                let matched = ModelSelectionManager.getAvailableModels().first(where: { model in
                    guard model.isWebBackend,
                          let base = model.baseURL.flatMap(URL.init(string:)) else { return false }
                    return base.scheme?.lowercased() == scheme
                        && base.host?.lowercased() == host
                        && base.port == url.port
                })
                let pin = boundPin ?? matched?.tlsCertificateSHA256
                var token = matched?.resolvedAPIKey?.trimmingCharacters(in: .whitespacesAndNewlines)
                if token?.isEmpty != false {
                    var originComponents = URLComponents()
                    originComponents.scheme = scheme
                    originComponents.host = host
                    originComponents.port = url.port
                    if let originURL = originComponents.url,
                       ModelSelectionManager.pairedWebHostIdentity(for: originURL) != nil {
                        token = ModelSelectionManager.webHostToken(for: originURL.absoluteString)?
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                }
                return (pin, token?.isEmpty == false ? token : nil)
            }.value
            imageData = try await WebAgentProvider.fetchHostResource(
                from: url,
                token: resolved.token,
                pinnedCertificateSHA256: resolved.pin
            )
            loadFailed = false
        } catch {
            loadFailed = true
        }
    }
}

private struct HostToolEventCard: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let event: HostAgentToolEvent
    let activity: AgentTraceActivity?
    var canonicalTool: IOSConversationProjectionV1.ToolPart? = nil
    var readingExpansion: Binding<Bool>? = nil
    var technicalReadingExpansion: Binding<Bool>? = nil
    var readingSelection: Binding<HostToolTextSnapshot?>? = nil
    // Keep the action and summary readable without opening raw diagnostics.
    @State private var expanded: Bool = false
    @State private var technicalExpanded: Bool = false
    @State private var readerSelection: HostToolTextSnapshot?

    private var displayName: String {
        if let tool = canonicalTool {
            if let title = AppleToolDisplayName.localized(tool.capabilityID, title: tool.title) { return title }
            if !tool.title.isEmpty { return tool.title }
        }
        return localizedHostToolDisplayName(event.name)
    }

    private var details: ChatToolDetailProjection {
        ChatToolDetailProjection(event: event, activity: activity, canonicalTool: canonicalTool)
    }

    private var iconName: String {
        let normalized = event.name
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
        if normalized == "pty_screenshot" { return "camera.viewfinder" }
        if normalized == "pty_exec" || normalized == "pty_write" || normalized == "pty_close" { return "terminal" }
        if event.isBrowserTool { return "globe.badge.chevron.backward" }
        if event.isComputerTool { return "display.and.arrow.down" }
        return "wrench.and.screwdriver"
    }

    private var semanticStatusIconName: String {
        if canonicalTool?.state == .waitingForInput || event.status == .permissionRequired {
            return "hand.raised.fill"
        }
        switch event.status {
        case .succeeded: return "checkmark.circle.fill"
        case .failed: return "xmark.circle.fill"
        case .cancelled: return "minus.circle.fill"
        case .running: return iconName
        case .permissionRequired: return "hand.raised.fill"
        }
    }

    private var shortStatusBadgeText: String {
        if event.status == .failed {
            return NSLocalizedString("chat.step.failed", value: "Failed", comment: "Failed tool badge")
        }
        return statusText
    }

    private var tint: Color {
        if canonicalTool?.state == .sealed || canonicalTool?.state == .pending { return .secondary }
        if canonicalTool?.state == .waitingForInput { return DesignTokens.warningColor }
        switch event.status {
        case .running: return DesignTokens.infoColor
        case .succeeded: return DesignTokens.successColor
        case .failed: return DesignTokens.dangerColor
        case .cancelled: return .secondary
        case .permissionRequired: return DesignTokens.warningColor
        }
    }

    private var statusText: String {
        switch canonicalTool?.state {
        case .pending:
            return NSLocalizedString("chat.host_tool.status.pending", value: "Pending", comment: "Tool is queued")
        case .waitingForInput:
            return NSLocalizedString("chat.host_tool.status.waiting_input", value: "Input required", comment: "Tool waits for user input")
        case .sealed:
            return NSLocalizedString("chat.host_tool.status.sealed", value: "Sealed", comment: "Activity is sealed, not necessarily successful")
        default: break
        }
        switch event.status {
        case .running: return NSLocalizedString("chat.host_tool.status.running", value: "Running", comment: "Host tool running status")
        case .succeeded: return NSLocalizedString("chat.host_tool.status.succeeded", value: "Completed", comment: "Host tool succeeded status")
        case .failed:
            let reason = failureReason
            let prefix = NSLocalizedString("chat.host_tool.status.failed_prefix", value: "Failed:", comment: "Host tool failed prefix")
            return reason.isEmpty
                ? NSLocalizedString("chat.host_tool.status.failed_no_reason", value: "Failed: no reason returned", comment: "Host tool failed without reason")
                : "\(prefix)\(reason)"
        case .cancelled:
            return NSLocalizedString("chat.host_tool.status.cancelled", value: "Cancelled", comment: "Host tool cancelled status")
        case .permissionRequired: return NSLocalizedString("chat.host_tool.status.permission_required", value: "Confirmation required", comment: "Host tool permission required status")
        }
    }

    private var failureReason: String {
        guard event.status == .failed else { return "" }
        let candidates = [event.redactedDisplay, event.redactedText]
        for candidate in candidates {
            let normalized = candidate
                .replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !normalized.isEmpty else { continue }
            let withoutPrefix = normalized
                .replacingOccurrences(of: "^(\\u5931\\u8d25|Failed)[：:]", with: "", options: .regularExpression)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return String(withoutPrefix.prefix(90))
        }
        return ""
    }

    private var summary: String {
        if let summary = canonicalTool?.summary { return summary }
        if isFilePayloadEvent {
            return resourceSummary.isEmpty ? displayName : resourceSummary
        }
        if !event.redactedDisplay.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return preview(event.redactedDisplay, limit: 180)
        }
        if let title = event.pageTitle, !title.isEmpty {
            return title
        }
        if let filename = event.downloadFilename, !filename.isEmpty {
            return filename
        }
        if !event.redactedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return String(event.redactedText.trimmingCharacters(in: .whitespacesAndNewlines).prefix(180))
        }
        if !event.redactedArgsPreview.isEmpty {
            return event.redactedArgsPreview
        }
        return displayName
    }

    private var isFilePayloadEvent: Bool {
        if !details.resources.isEmpty || !fileOperationSummary.isEmpty {
            return true
        }
        let normalized = event.name
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
        return [
            "read_file", "write_file", "edit_file", "apply_patch",
            "create_file", "delete_file", "move_file", "copy_file",
            "notebook", "document", "spreadsheet", "presentation",
        ].contains { normalized.contains($0) }
    }

    private var resourceSummary: String {
        let projected = details.resources
            .prefix(6)
            .map { "\($0.operationLabel) · \($0.displayName)" }
            .joined(separator: "\n")
        return projected.isEmpty ? fileOperationSummary : projected
    }

    private static let fileOperationPathRegex = try? NSRegularExpression(
        pattern: #"(?i)(?:\"|\b)path(?:\"|\b)\s*[:=]\s*[\"']?([^,}\n\"']+)"#
    )

    private var fileOperationSummary: String {
        let source = event.redactedArgsPreview
        guard !source.isEmpty, let regex = Self.fileOperationPathRegex else { return "" }
        let range = NSRange(source.startIndex..<source.endIndex, in: source)
        let paths = regex.matches(in: source, range: range).compactMap { match -> String? in
            guard match.numberOfRanges > 1,
                  let pathRange = Range(match.range(at: 1), in: source) else { return nil }
            return String(source[pathRange]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let uniquePaths = Array(NSOrderedSet(array: paths).compactMap { $0 as? String }).prefix(6)
        guard !uniquePaths.isEmpty else { return "" }
        return uniquePaths.joined(separator: "\n")
    }

    private var downloadLabel: String {
        if let filename = event.downloadFilename?.trimmingCharacters(in: .whitespacesAndNewlines),
           !filename.isEmpty {
            return filename
        }
        return NSLocalizedString("chat.host_tool.open_download", value: "打开下载文件", comment: "Open download label")
    }

    @ViewBuilder private var canonicalDetails: some View {
        if let tool = canonicalTool, !event.containsSensitiveData {
            let origin = tool.origin
            Text([origin.kind, origin.providerTitle, origin.providerId, origin.namespace].compactMap { $0 }.joined(separator: " · "))
                .font(.caption2).foregroundStyle(.secondary)
            if let preview = tool.outputPreview, tool.output != nil {
                toolTextBlock(title: NSLocalizedString("chat.host_tool.preview", value: "Preview", comment: "Independent tool preview"),
                              text: preview, identifier: "chat.assistant.tool.preview.\(event.id)")
            }
            if let permission = tool.permission {
                Text([permission.permissionDomain, permission.decision, permission.rationale].compactMap { $0 }.joined(separator: " · "))
                    .font(.caption2).foregroundStyle(.secondary)
            }
            if let started = tool.startedAtMs {
                Text(ChatToolTimestampFormatter.format(startedAtMs: started, finishedAtMs: tool.finishedAtMs))
                    .font(.caption2).foregroundStyle(.secondary).monospacedDigit()
            }
            // fullOutput is an owner descriptor only. No path, read or permission action.
        }
    }

    var body: some View {
        DisclosureGroup(isExpanded: readingExpansion ?? $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                if let summary = canonicalTool?.summary, !event.containsSensitiveData {
                    Text(summary).font(.caption).textSelection(.enabled)
                }
                if let tool = canonicalTool, !event.containsSensitiveData {
                    ForEach(Array(tool.artifacts.enumerated()), id: \.offset) { _, artifact in
                        VStack(alignment: .leading, spacing: 4) {
                            ChatArtifactImagePreview(uri: artifact.uri, mimeType: artifact.mimeType)
                            Text(artifact.name).font(.caption2.weight(.semibold))
                            Text([artifact.operation, artifact.mimeType].compactMap { $0 }.joined(separator: " · "))
                                .font(.caption2).foregroundStyle(.secondary)
                            // Descriptors are not authority to open a host path.
                            Text(artifact.uri).font(.caption2.monospaced()).textSelection(.enabled)
                        }
                    }
                }
                if event.containsSensitiveData {
                    Label(NSLocalizedString("chat.host_tool.sensitive_result_hidden", value: "结果可能包含账号、OAuth、Token 或 Secret，敏感内容和截图已在 iOS 端隐藏。", comment: "Sensitive result hidden warning"), systemImage: "lock.shield")
                        .font(.caption2)
                        .foregroundColor(DesignTokens.warningColor)
                } else if let screenshotURL = event.screenshotURL {
                    if event.isComputerTool {
                        Label(NSLocalizedString("chat.host_tool.computer_screenshot_hint", value: "这是宿主机桌面的截图，不是当前 iPhone 屏幕。", comment: "Computer-use screenshot hint"), systemImage: "display")
                            .font(.caption2)
                            .foregroundColor(.secondary)
                    }
                    HostToolScreenshotView(screenshotURL: screenshotURL)
                }

                let screenshotWarning = event.redactedScreenshotWarning.trimmingCharacters(in: .whitespacesAndNewlines)
                if !screenshotWarning.isEmpty {
                    Label(
                        String(format: NSLocalizedString("chat.host_tool.screenshot_warning", value: "截图保存提示：%@", comment: "Screenshot warning"), screenshotWarning),
                        systemImage: "exclamationmark.triangle"
                    )
                    .font(.caption2)
                    .foregroundColor(DesignTokens.warningColor)
                }

                if !event.containsSensitiveData, let finalURL = event.finalURL {
                    Link(destination: finalURL) {
                        Label(finalURL.absoluteString, systemImage: "link")
                            .font(.caption)
                            .lineLimit(2)
                    }
                }

                if !event.containsSensitiveData, let downloadURL = event.downloadURL {
                    Link(destination: downloadURL) {
                        Label(downloadLabel, systemImage: "arrow.down.circle")
                            .font(.caption)
                            .lineLimit(2)
                    }
                }

                if !event.containsSensitiveData, !details.resources.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(NSLocalizedString("chat.host_tool.files", value: "Files", comment: "Files affected by a tool call"))
                            .font(.caption2.weight(.semibold))
                            .foregroundColor(.secondary)
                        ForEach(details.resources) { resource in
                            HStack(alignment: .top, spacing: 7) {
                                Image(systemName: resource.iconName)
                                    .font(.caption2)
                                    .foregroundStyle(tint)
                                    .frame(width: 14)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(resource.displayName)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    Text(resource.operationLabel)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                    Text(resource.uri)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                }
                            }
                        }
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
                            .fill(DesignTokens.rowFillColor)
                    )
                    .accessibilityIdentifier("chat.assistant.tool.resources.\(event.id)")
                } else if !event.containsSensitiveData, !fileOperationSummary.isEmpty {
                    toolTextBlock(
                        title: NSLocalizedString("chat.host_tool.files", value: "Files", comment: "Files affected by a tool call"),
                        text: fileOperationSummary,
                        identifier: "chat.assistant.tool.resources.\(event.id)"
                    )
                }

                DisclosureGroup(isExpanded: technicalReadingExpansion ?? $technicalExpanded) {
                    if technicalReadingExpansion?.wrappedValue ?? technicalExpanded {
                        canonicalDetails
                        if !event.containsSensitiveData, !details.arguments.isEmpty {
                            toolTextBlock(
                                title: NSLocalizedString("chat.host_tool.args", value: "参数", comment: "Host tool args title"),
                                text: details.arguments,
                                identifier: "chat.assistant.tool.arguments.\(event.id)"
                            )
                        }
                        if !event.containsSensitiveData, !details.result.isEmpty {
                            toolTextBlock(
                                title: NSLocalizedString("chat.host_tool.result", value: "结果", comment: "Host tool result title"),
                                text: details.result,
                                identifier: "chat.assistant.tool.result.\(event.id)"
                            )
                        }
                    }
                } label: {
                    Text(NSLocalizedString("scheduled.run_detail.technical.title", value: "Technical details", comment: "Technical details"))
                        .font(.caption).foregroundStyle(.secondary)
                        .accessibilityIdentifier("chat.assistant.tool.technical.\(event.id)")
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle())
            }
            .padding(.top, 8)
        } label: {
            HStack(alignment: .top, spacing: 9) {
                if event.status == .running && (canonicalTool == nil || canonicalTool?.state == .running) && !reduceMotion {
                    ProgressView()
                        .scaleEffect(0.62)
                        .tint(DesignTokens.infoColor)
                        .frame(width: 18, height: 18)
                } else {
                    Image(systemName: semanticStatusIconName)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundColor(tint)
                        .frame(width: 18, height: 18)
                }
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(displayName)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                        Spacer(minLength: 6)
                        Text(shortStatusBadgeText)
                            .font(.caption2.weight(.semibold))
                            .foregroundColor(tint)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2.5)
                            .background(tint.opacity(0.13), in: Capsule())
                    }
                    if event.status == .failed && !failureReason.isEmpty {
                        Text(failureReason)
                            .font(.caption)
                            .foregroundColor(DesignTokens.dangerColor)
                            .lineLimit((readingExpansion?.wrappedValue ?? expanded) ? 4 : 2)
                    } else if !summary.isEmpty && summary != displayName {
                        Text(summary)
                            .font(.caption)
                            .foregroundColor(.secondary)
                            .lineLimit((readingExpansion?.wrappedValue ?? expanded) ? 4 : 2)
                    }
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("chat.assistant.tool.\(event.id)")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle())
        .padding(.leading, 14)
        .padding(.trailing, 4)
        .padding(.vertical, 8)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.rowFillColor.opacity(0.46))
        )
        .overlay(alignment: .leading) {
            RoundedRectangle(cornerRadius: 1, style: .continuous)
                .fill(tint.opacity(0.78))
                .frame(width: 2)
                .padding(.vertical, 8)
        }
        .animation(reduceMotion ? nil : DesignTokens.disclosureAnimation, value: readingExpansion?.wrappedValue ?? expanded)
        .onChange(of: event.id) { _, _ in readerSelection = nil }
        .fullScreenCover(item: readingSelection == nil ? $readerSelection : .constant(nil)) { selection in
            HostToolTextReader(snapshot: selection, onClose: { readerSelection = nil })
        }
    }

    private func toolTextBlock(
        title: String,
        text: String,
        identifier: String
    ) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.caption2.weight(.semibold))
                .foregroundColor(.secondary)
            if ChatToolTextPresentation.needsReader(text) {
                Button(NSLocalizedString("chat.tool_reader.open", comment: "Open text reader")) {
                    if let readingSelection { readingSelection.wrappedValue = HostToolTextSnapshot(title: title, text: text) }
                    else { readerSelection = HostToolTextSnapshot(title: title, text: text) }
                }
                .font(.caption)
                .frame(minHeight: 44)
                .accessibilityIdentifier(identifier + ".reader")
            }
            Text(preview(text))
                .font(.caption2.monospaced())
                .foregroundColor(.secondary)
                .textSelection(.enabled)
        }
        .padding(8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
                .fill(DesignTokens.rowFillColor)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }

    private func preview(_ text: String) -> String {
        preview(text, limit: ChatToolTextPresentation.previewLimit)
    }

    private func preview(_ text: String, limit: Int) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > limit else { return trimmed }
        return String(trimmed.prefix(limit)) + "\n…"
    }
}

private struct IOSMessageToolReaderSelection: Identifiable {
    let key: IOSMessagePartReadingKey
    let snapshot: HostToolTextSnapshot
    var id: UUID { snapshot.id }
}

struct HostToolTextSnapshot: Identifiable {
    let id = UUID()
    let title: String
    let text: String
}

private struct HostToolTextReader: View {
    let snapshot: HostToolTextSnapshot
    let onClose: () -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(NSLocalizedString("chat.tool_reader.snapshot", comment: "Text reader snapshot notice"))
                        .font(.caption).foregroundStyle(.secondary)
                    Text(verbatim: snapshot.text)
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding()
            }
            .navigationTitle(snapshot.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(NSLocalizedString("common.close", comment: "Close"), action: onClose)
                }
                ToolbarItem(placement: .primaryAction) {
                    Button(NSLocalizedString("common.copy", comment: "Copy")) { UIPasteboard.general.string = snapshot.text }
                }
            }
        }
        .accessibilityIdentifier("chat.assistant.tool.reader")
    }
}

enum ChatToolTextPresentation {
    static let previewLimit = 1200
    static func needsReader(_ text: String) -> Bool { text.count > previewLimit }
}

private struct SubmittingHostPermissionRequestKey: EnvironmentKey {
    static let defaultValue: String? = nil
}
extension EnvironmentValues {
    var submittingHostPermissionRequestID: String? {
        get { self[SubmittingHostPermissionRequestKey.self] }
        set { self[SubmittingHostPermissionRequestKey.self] = newValue }
    }
}

struct HostPermissionDecisionCard: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.submittingHostPermissionRequestID) private var submittingRequestID
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let request: HostAgentPermissionRequest
    let onPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    @State private var permissionInstruction = ""
    @State private var showDetails = false
    @State private var showGuidance = false

    var body: some View {
        permissionDecisionCard(request)
            .disabled(submittingRequestID == request.id)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.permission.tool.\(request.toolName)")
            .onChange(of: request) { _, _ in
                permissionInstruction = ""
                showDetails = false
                showGuidance = false
            }
    }

    private func permissionDecisionCard(_ request: HostAgentPermissionRequest) -> some View {
        let isMcp = request.originKind == "mcp"
        let isHost = request.hostId?.isEmpty == false || request.nonce?.isEmpty == false
        let toolLower = request.toolName.lowercased()
        let msgLower = permissionMessage(for: request).lowercased()
        let isHighRisk = toolLower == "delete_file"
            || toolLower == "messaging_manage"
            || msgLower.contains("sensitive")
            || msgLower.contains("credential")
            || msgLower.contains("secret")
            || msgLower.contains(".env")
            || msgLower.contains("outbound")
        let tint = isHighRisk ? DesignTokens.dangerColor : DesignTokens.warningColor
        let locationLabel: String = isMcp
            ? String(localized: "mcp.permission.http_server")
            : request.deviceBridge == true
                ? NSLocalizedString("chat.permission.this_device", value: "This device", comment: "This device permission value")
                : (isHost
                    ? NSLocalizedString("chat.permission.connected_host", value: "Nola Server", comment: "Connected host permission value")
                    : NSLocalizedString("chat.permission.this_device", value: "This device", comment: "This device permission value"))
        let targetPreview: String? = {
            let raw = !request.match.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ? request.match
                : request.argsPreview
            let cleaned = HostAgentToolEvent.redactSensitiveContent(raw).trimmingCharacters(in: .whitespacesAndNewlines)
            return cleaned.isEmpty ? nil : cleaned
        }()

        return VStack(alignment: .leading, spacing: 11) {
            HStack(spacing: 10) {
                Image(systemName: isHighRisk ? "exclamationmark.triangle.fill" : "checkmark.shield.fill")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(tint)
                    .frame(width: 28, height: 28)
                    .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityHidden(true)

                Text(localizedHostToolDisplayName(request.toolName))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .lineLimit(1)

                Spacer(minLength: 6)

                Text(locationLabel)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(DesignTokens.rowFillColor, in: Capsule())
            }

            if let targetPreview {
                HStack(alignment: .top, spacing: 6) {
                    Text(toolLower == "bash" || toolLower == "pty_exec" ? "$" : (isHighRisk ? "!" : "→"))
                        .font(.caption.monospaced().weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Text(targetPreview)
                        .font(.caption.monospaced())
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(3)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .stroke(DesignTokens.borderColor, lineWidth: 0.75)
                )
            }

            if let taskID = request.taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty {
                Label(
                    String(
                        format: NSLocalizedString(
                            "chat.permission.subagent_task_format",
                            value: "Subagent task · %@",
                            comment: "Delegated subagent task attribution on permission card"
                        ),
                        taskID
                    ),
                    systemImage: "person.crop.circle.badge.clock"
                )
                .font(.caption.weight(.medium))
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .lineLimit(1)
                .accessibilityIdentifier("chat.permission.task_attribution")
            }

            let summary = permissionMessage(for: request)
            if !summary.isEmpty {
                Text(summary)
                    .font(.footnote)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: 8) {
                Button {
                    NolaHaptics.primaryAction()
                    onPermissionDecision(request.id, .allowOnce)
                } label: {
                    HStack(spacing: 8) {
                        if submittingRequestID == request.id {
                            ProgressView().tint(DesignTokens.contentColor)
                        }
                        Text(permissionAllowTitle(for: request))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(DesignTokens.contentColor)
                        Spacer(minLength: 6)
                        if isHighRisk {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.caption)
                                .foregroundStyle(DesignTokens.dangerColor)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 11)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: 13, style: .continuous)
                            .fill(DesignTokens.elevatedColor)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 13, style: .continuous)
                            .strokeBorder(DesignTokens.glassRimColor(for: colorScheme), lineWidth: 1)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
                }
                .buttonStyle(.nolaTactileCard)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("chat.permission.allow_once")

                let showAllowConv = request.deviceBridge != true && request.allowConversation
                if showAllowConv {
                    Button {
                        NolaHaptics.success()
                        onPermissionDecision(request.id, .allowConversation)
                    } label: {
                        HStack {
                            Text(NSLocalizedString("chat.host_tool.permission.allow_conversation", value: "Allow in this conversation", comment: "Allow matching operations in this conversation"))
                                .font(.subheadline)
                                .foregroundStyle(DesignTokens.contentColor)
                            Spacer(minLength: 6)
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 11)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .overlay(
                            RoundedRectangle(cornerRadius: 13, style: .continuous)
                                .strokeBorder(
                                    DesignTokens.dashedBorderColor(for: colorScheme),
                                    style: StrokeStyle(lineWidth: 1, dash: [5, 4])
                                )
                        )
                        .contentShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
                    }
                    .buttonStyle(.nolaTactileCard)
                    .accessibilityIdentifier("chat.permission.allow_conversation")
                }

                Button(role: .cancel) {
                    NolaHaptics.warning()
                    onPermissionDecision(request.id, .deny)
                } label: {
                    HStack {
                        Text(NSLocalizedString("chat.host_tool.permission.reject", value: "Deny", comment: "Reject host tool permission"))
                            .font(.subheadline)
                            .foregroundStyle(DesignTokens.contentColor)
                        Spacer(minLength: 6)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 11)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .overlay(
                        RoundedRectangle(cornerRadius: 13, style: .continuous)
                            .strokeBorder(
                                DesignTokens.dashedBorderColor(for: colorScheme),
                                style: StrokeStyle(lineWidth: 1, dash: [5, 4])
                            )
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
                }
                .buttonStyle(.nolaTactileCard)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("chat.permission.deny")
            }

            if isHost && request.allowsIntervention {
                Button {
                    NolaHaptics.warning()
                    onPermissionDecision(request.id, .returnToComposer)
                } label: {
                    HStack {
                        Label(
                            NSLocalizedString("chat.permission.return_to_composer", value: "Return to composer", comment: "Pause permission prompt and return to composer"),
                            systemImage: "arrow.uturn.backward"
                        )
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        Spacer(minLength: 6)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, minHeight: 42, alignment: .leading)
                    .overlay(
                        RoundedRectangle(cornerRadius: 13, style: .continuous)
                            .strokeBorder(
                                DesignTokens.dashedBorderColor(for: colorScheme),
                                style: StrokeStyle(lineWidth: 1, dash: [5, 4])
                            )
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
                }
                .buttonStyle(.nolaTactileCard)
                .accessibilityIdentifier("chat.permission.return_to_composer")
            }

            DisclosureGroup(isExpanded: $showDetails) {
                VStack(alignment: .leading, spacing: 8) {
                    if let taskID = request.taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty {
                        permissionDetail(
                            icon: "person.crop.circle.badge.clock",
                            title: NSLocalizedString("chat.permission.subagent", value: "Subagent", comment: "Delegated subagent label"),
                            value: taskID
                        )
                    }
                    permissionDetail(
                        icon: "location",
                        title: NSLocalizedString("chat.permission.location", value: "Location", comment: "Permission execution location"),
                        value: locationLabel
                    )
                    permissionDetail(
                        icon: "arrow.left.arrow.right",
                        title: NSLocalizedString("chat.permission.data_boundary", value: "Data boundary", comment: "Permission data boundary"),
                        value: isMcp ? String(localized: "mcp.permission.server_and_model") : request.deviceBridge == true
                            ? NSLocalizedString("chat.permission.current_session", value: "This host session only", comment: "Hybrid session boundary")
                            : isHost
                            ? NSLocalizedString("chat.permission.current_session", value: "This conversation only", comment: "Current session permission boundary")
                            : NSLocalizedString("chat.permission.device_only", value: "This device only", comment: "Device only permission boundary")
                    )
                    permissionDetail(
                        icon: "1.circle",
                        title: NSLocalizedString("chat.permission.validity", value: "Validity", comment: "Permission validity"),
                        value: request.deviceBridge == true
                            ? NSLocalizedString("chat.permission.once", value: "This action only", comment: "Allow once permission validity")
                            : NSLocalizedString("chat.permission.validity.choice", value: "Once or this conversation", comment: "Permission validity choice")
                    )
                    if !request.match.isEmpty {
                        Text(HostAgentToolEvent.redactSensitiveContent(request.match))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                    if !request.argsPreview.isEmpty {
                        Text(HostAgentToolEvent.redactSensitiveContent(request.argsPreview))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
                .padding(.top, 6)
            } label: {
                Text(NSLocalizedString("chat.permission.details", value: "Details", comment: "Permission details disclosure"))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .frame(minHeight: 36)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
            .id("details-\(request.id)")

            if request.allowsIntervention {
                DisclosureGroup(isExpanded: $showGuidance) {
                    permissionGuidanceEditor(request)
                        .padding(.top, 6)
                } label: {
                    Text(NSLocalizedString("chat.permission.add_guidance", value: "Add guidance", comment: "Permission add guidance disclosure"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(minHeight: 36)
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                .id("guidance-\(request.id)")
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                .fill(DesignTokens.surfaceColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                .strokeBorder(tint.opacity(0.28), lineWidth: 1)
        )
    }

    @ViewBuilder
    private func primaryPermissionActions(_ request: HostAgentPermissionRequest) -> some View {
        Button {
            NolaHaptics.primaryAction()
            onPermissionDecision(request.id, .allowOnce)
        } label: {
            HStack(spacing: 6) {
                if submittingRequestID == request.id {
                    ProgressView().tint(DesignTokens.onAccentColor)
                }
                Text(permissionAllowTitle(for: request))
            }
            .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_sm))
        .frame(maxWidth: .infinity)
        .accessibilityIdentifier("chat.permission.allow_once")

        Button(role: .cancel) {
            NolaHaptics.warning()
            onPermissionDecision(request.id, .deny)
        } label: {
            Text(NSLocalizedString("chat.host_tool.permission.reject", value: "Deny", comment: "Reject host tool permission"))
                .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(.bordered)
        .frame(maxWidth: .infinity)
        .accessibilityIdentifier("chat.permission.deny")
    }

    private func permissionDetail(icon: String, title: String, value: String) -> some View {
        Group {
            if dynamicTypeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 3) {
                    Label(title, systemImage: icon)
                        .foregroundColor(.secondary)
                    Text(value)
                        .fontWeight(.medium)
                }
            } else {
                HStack(spacing: 8) {
                    Image(systemName: icon)
                        .frame(width: 14)
                        .foregroundColor(.secondary)
                    Text(title)
                        .foregroundColor(.secondary)
                    Spacer(minLength: 8)
                    Text(value)
                        .fontWeight(.medium)
                        .multilineTextAlignment(.trailing)
                }
            }
        }
        .font(.caption2)
    }

    @ViewBuilder
    private func permissionGuidanceEditor(_ request: HostAgentPermissionRequest) -> some View {
        if request.allowsIntervention {
            VStack(alignment: .leading, spacing: 6) {
                TextField(NSLocalizedString("chat.permission.instruction.placeholder", value: "Additional guidance", comment: "Permission guidance input"), text: $permissionInstruction, axis: .vertical)
                    .nolaInputFieldSurface()
                    .accessibilityIdentifier("chat.permission.instruction.input")
                Text(NSLocalizedString("chat.permission.instruction.notice", value: "Guidance does not authorize or change tool arguments; the original call still needs explicit approval. Limit: 4 KiB per note, 16 notes and 16 KiB total. You can still approve or deny after reaching the limit.", comment: "Instruction does not authorize"))
                    .font(.caption2).foregroundColor(.secondary)
                Button(NSLocalizedString("chat.permission.instruction.submit", value: "Submit guidance and keep waiting", comment: "Submit permission guidance")) {
                    guard let response = HostAgentPermissionDecision.validatedInstruction(permissionInstruction, requestID: request.id, existing: request.permissionInstructions ?? []) else { return }
                    onPermissionDecision(request.id, response)
                }
                .disabled(HostAgentPermissionDecision.validatedInstruction(permissionInstruction, requestID: request.id, existing: request.permissionInstructions ?? []) == nil)
                .accessibilityIdentifier("chat.permission.instruction.submit")
            }

        }
    }

    private func permissionAllowTitle(for request: HostAgentPermissionRequest) -> String {
        switch request.toolName {
        case "device_github_skill_install", "github_skill_install":
            return String(localized: "chat.host_tool.name.install_skill")
        case "device_read_file":
            return NSLocalizedString("chat.permission.action.read_file", value: "选择并读取文件", comment: "Read selected file permission action")
        case "device_write_file":
            return NSLocalizedString("chat.permission.action.write_file", value: "选择并写入文件", comment: "Write selected file permission action")
        case "device_clipboard_read":
            return NSLocalizedString("chat.permission.action.read_clipboard", value: "读取剪贴板", comment: "Read clipboard permission action")
        case "device_clipboard_write":
            return NSLocalizedString("chat.permission.action.write_clipboard", value: "更新剪贴板", comment: "Write clipboard permission action")
        case "device_get_location":
            return NSLocalizedString("chat.permission.action.location", value: "共享位置", comment: "Share location permission action")
        case "device_search_calendar_events":
            return NSLocalizedString("chat.permission.action.read_calendar", value: "共享日历事件", comment: "Read calendar permission action")
        case "device_create_calendar_event":
            return NSLocalizedString("chat.permission.action.create_calendar", value: "创建日程", comment: "Create calendar event permission action")
        default:
            return NSLocalizedString("chat.host_tool.permission.allow_once", value: "仅允许本次", comment: "Allow host tool permission once")
        }
    }

    private func permissionMessage(for request: HostAgentPermissionRequest) -> String {
        [
            HostAgentToolEvent.redactSensitiveContent(request.message.isEmpty ? request.reason : request.message),
            (request.permissionInstructions ?? []).isEmpty ? nil :
                NSLocalizedString("chat.permission.guidance", value: "Guidance recorded. Tool arguments are unchanged; explicit approval is still required.", comment: "Permission guidance is not authorization") + "\n" + (request.permissionInstructions ?? []).map(\.instruction).joined(separator: "\n"),
        ]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: "\n\n")
    }

}

private func localizedHostToolDisplayName(_ rawName: String) -> String {
    if let label = AppleToolDisplayName.localized(rawName) { return label }
    let normalized = rawName
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
        .replacingOccurrences(of: "-", with: "_")
    let key: String
    let fallback: String
    switch normalized {
    case "pty_exec":
        (key, fallback) = ("chat.host_tool.name.pty_exec", "Run terminal command")
    case "pty_write":
        (key, fallback) = ("chat.host_tool.name.pty_write", "Write to terminal")
    case "pty_screenshot":
        (key, fallback) = ("chat.host_tool.name.pty_screenshot", "Capture terminal")
    case "pty_close":
        (key, fallback) = ("chat.host_tool.name.pty_close", "Close terminal")
    case "bash", "shell", "run_command", "execute_command", "bash_command_review",
         "bash_background_status", "bash_background_wait", "bash_background_stop", "terminal_input":
        (key, fallback) = ("chat.host_tool.name.command", "Run command")
    case "read_file", "read_text_file", "read_many_files", "notebook_read", "file_outline", "read_symbol", "device_read_file":
        (key, fallback) = ("chat.host_tool.name.read_file", "Read file")
    case "write_file", "create_file", "device_write_file":
        (key, fallback) = ("chat.host_tool.name.write_file", "Write file")
    case "edit_file", "edit_file_lines", "multi_edit_file", "notebook_edit", "apply_patch", "replace_text",
         "replace_symbol_body", "replace_in_files", "rename_symbol", "format_files", "move_file":
        (key, fallback) = ("chat.host_tool.name.edit_file", "Edit file")
    case "delete_file", "remove_file":
        (key, fallback) = ("chat.host_tool.name.delete_file", "Delete file")
    case "list_dir", "list_directory", "file_tree", "find_files", "find_up":
        (key, fallback) = ("chat.host_tool.name.list_folder", "List folder")
    case "project_overview", "repo_map":
        (key, fallback) = ("chat.host_tool.name.project_overview", "Inspect project overview")
    case "codebase_search", "codebase_text_search", "codebase_trace", "codebase_read_symbol":
        (key, fallback) = ("chat.host_tool.name.search_files", "Search files")
    case "codebase_index", "codebase_index_status", "codebase_projects", "codebase_architecture",
         "codebase_query", "codebase_schema", "codebase_check_coverage", "codebase_changed_impact",
         "codebase_delete_index", "codebase_adr", "codebase_ingest_traces":
        (key, fallback) = ("chat.host_tool.name.workspace", "Inspect workspace")
    case "grep", "glob", "search_files", "ripgrep", "code_search", "workspace_symbols", "symbol_search",
         "implementation_search", "code_navigation", "language_service_query", "language_service_list", "call_graph", "failure_context", "failure_triage",
         "file_dependencies", "related_files", "document_search":
        (key, fallback) = ("chat.host_tool.name.search_files", "Search files")
    case "workspace_status", "code_diagnostics", "coding_conventions", "instruction_context",
         "agent_context", "command_context", "agent_config_context", "ci_context", "context_pack", "focused_context",
         "impact_analysis", "validation_plan", "test_context", "format_plan",
         "verification_review", "handoff_context", "workspace_checkpoint":
        (key, fallback) = ("chat.host_tool.name.workspace", "Inspect workspace")
    case "github_skill_find", "device_github_skill_find":
        (key, fallback) = ("chat.host_tool.name.find_skill", "Find a GitHub skill")
    case "github_skill_install", "device_github_skill_install":
        (key, fallback) = ("chat.host_tool.name.install_skill", "Install and enable skill")
    case "device_skill_read_resource":
        (key, fallback) = ("chat.host_tool.name.read_skill_resource", "Read skill resource")
    case "skill", "skill_context":
        (key, fallback) = ("chat.host_tool.name.skill", "Use skill")
    case "git_diff", "change_review", "diff_review", "changed_symbols", "git_history", "git_blame", "git_show":
        (key, fallback) = ("chat.host_tool.name.changes", "Inspect changes")
    case "web_search":
        (key, fallback) = ("chat.host_tool.name.web_search", "Search web")
    case "web_fetch", "fetch_url":
        (key, fallback) = ("chat.host_tool.name.web_read", "Read webpage")
    case "tool_search":
        (key, fallback) = ("chat.host_tool.name.search_tools", "Search tools")
    case "tool_output_list", "tool_output_read", "tool_output_search", "tool_output_find":
        (key, fallback) = ("chat.host_tool.name.read_output", "Read tool output")
    case "memory_save", "memory_search":
        (key, fallback) = ("chat.host_tool.name.memory", "Manage memory")
    case "spawn_agent", "nola_orchestrate", "task_create", "task_update", "task_list", "task_get", "task_watch":
        (key, fallback) = ("chat.host_tool.name.subtask", "Run subtask")
    case "goal_complete":
        (key, fallback) = ("chat.host_tool.name.goal_complete", "Complete goal")
    case "ask_user_question":
        (key, fallback) = ("chat.host_tool.name.ask_user", "Request user input")
    case "list_mcp_resources":
        (key, fallback) = ("chat.host_tool.name.mcp_list", "List MCP resources")
    case "read_mcp_resource":
        (key, fallback) = ("chat.host_tool.name.mcp_read", "Read MCP resource")
    case "list_tasks", "read_task", "wait_task", "stop_task":
        (key, fallback) = ("chat.host_tool.name.background", "Background task")
    case "propose_agent_plan", "update_agent_todos", "agent_plan_file":
        (key, fallback) = ("chat.host_tool.name.plan", "Update plan")
    case "system_time":
        (key, fallback) = ("chat.host_tool.name.time", "Read system time")
    case "device_clipboard_read", "device_clipboard_write":
        (key, fallback) = ("chat.host_tool.name.clipboard", "Use clipboard")
    case "device_search_calendar_events", "search_calendar_events":
        (key, fallback) = ("chat.host_tool.name.search_calendar", "Search calendar")
    case "device_create_calendar_event", "create_calendar_event":
        (key, fallback) = ("chat.host_tool.name.create_calendar_event", "Create calendar event")
    case "search_reminders":
        (key, fallback) = ("chat.host_tool.name.search_reminders", "Search reminders")
    case "create_reminder":
        (key, fallback) = ("chat.host_tool.name.create_reminder", "Create reminder")
    case "update_reminder":
        (key, fallback) = ("chat.host_tool.name.update_reminder", "Update reminder")
    case "device_get_location":
        (key, fallback) = ("chat.host_tool.name.location", "Read location")
    default:
        if normalized.hasPrefix("chrome_") || normalized.hasPrefix("browser_") {
            (key, fallback) = ("chat.host_tool.name.browser", "Control browser")
        } else if normalized.hasPrefix("computer_") {
            (key, fallback) = ("chat.host_tool.name.computer", "Control computer")
        } else if normalized.hasPrefix("skill_") {
            (key, fallback) = ("chat.host_tool.name.skill", "Use skill")
        } else if normalized.hasPrefix("mcp_") {
            (key, fallback) = ("chat.host_tool.name.mcp", "Call MCP")
        } else if normalized.hasPrefix("background_") {
            (key, fallback) = ("chat.host_tool.name.background", "Background task")
        } else if normalized.isEmpty {
            return NSLocalizedString("chat.host_tool.name.generic", value: "Tool", comment: "Generic tool display name")
        } else {
            return String(
                format: NSLocalizedString("chat.host_tool.name.unknown_format", value: "Tool · %@", comment: "Unknown tool display name"),
                rawName.trimmingCharacters(in: .whitespacesAndNewlines)
            )
        }
    }
    return NSLocalizedString(key, value: fallback, comment: "Localized tool display name")
}

struct ChatToolDetailProjection: Equatable {
    struct Resource: Identifiable, Equatable {
        let uri: String
        let operation: AgentTraceResourceOperation
        let displayName: String

        var id: String { "\(operation.rawValue):\(uri)" }

        var iconName: String {
            switch operation {
            case .unknown: return "questionmark.circle"
            case .read: return "doc.text.magnifyingglass"
            case .create: return "doc.badge.plus"
            case .update: return "pencil"
            case .delete: return "trash"
            case .execute: return "terminal"
            case .open: return "arrow.up.right.square"
            case .search: return "magnifyingglass"
            }
        }

        var operationLabel: String {
            let key = "chat.host_tool.resource.operation.\(operation.rawValue)"
            return NSLocalizedString(
                key,
                value: operation.rawValue.capitalized,
                comment: "Operation performed on a tool resource"
            )
        }
    }

    let arguments: String
    let resources: [Resource]
    let result: String

    init(event: HostAgentToolEvent, activity: AgentTraceActivity?,
         canonicalTool: IOSConversationProjectionV1.ToolPart? = nil) {
        if let canonicalTool {
            arguments = HostAgentToolEvent.redactSensitiveContent(canonicalTool.input.displayText)
            result = HostAgentToolEvent.redactSensitiveContent(
                canonicalTool.output?.displayText ?? canonicalTool.outputPreview ?? ""
            )
            resources = canonicalTool.affectedResources.map { resource in
                Resource(uri: resource.uri,
                    operation: AgentTraceResourceOperation(rawValue: resource.operation) ?? .unknown,
                    displayName: URL(string: resource.uri)?.lastPathComponent.nonEmpty ?? resource.uri)
            }
            return
        }
        arguments = Self.displayText(activity?.arguments)
            .nonEmpty ?? event.redactedArgsPreview
        resources = (activity?.resources ?? []).map { resource in
            Resource(
                uri: resource.uri,
                operation: resource.operation,
                displayName: resource.displayName?.nonEmpty
                    ?? URL(string: resource.uri)?.lastPathComponent.nonEmpty
                    ?? resource.uri
            )
        }
        result = Self.displayText(activity?.result)
            .nonEmpty ?? event.redactedText
    }

    private static func displayText(_ value: AgentCoreJSONValue?) -> String {
        guard let value else { return "" }
        switch value {
        case .string(let text):
            return text
        case .number(let number):
            return String(number)
        case .signedInteger(let number):
            return String(number)
        case .unsignedInteger(let number):
            return String(number)
        case .bool(let bool):
            return bool ? "true" : "false"
        case .array(let values):
            return values.map { displayText($0) }.joined(separator: "\n")
        case .object(let values):
            if case .string(let preview)? = values["args_preview"] {
                return preview
            }
            if case .string(let text)? = values["text"] {
                return text
            }
            return values.keys.sorted().map { key in
                "\(key): \(displayText(values[key]))"
            }.joined(separator: "\n")
        case .null:
            return ""
        }
    }
}

private extension String {
    var nonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

enum ChatTaskStallPresentation {
    enum Kind: Equatable {
        case warning
        case timeout

        var iconName: String {
            switch self {
            case .warning: "exclamationmark.triangle.fill"
            case .timeout: "clock.badge.exclamationmark"
            }
        }

        var tint: Color {
            switch self {
            case .warning: DesignTokens.warningColor
            case .timeout: DesignTokens.dangerColor
            }
        }

        func displayMessage(statusMessage: String?) -> String {
            if let message = statusMessage?.trimmingCharacters(in: .whitespacesAndNewlines), !message.isEmpty {
                return message
            }
            switch self {
            case .warning:
                return NSLocalizedString(
                    "chat.task.stall_warning",
                    value: "Subagent appears stalled — no recent progress.",
                    comment: "Fallback subagent stall warning"
                )
            case .timeout:
                return NSLocalizedString(
                    "chat.task.stall_timeout",
                    value: "Subagent timed out due to inactivity.",
                    comment: "Fallback subagent stall timeout"
                )
            }
        }
    }

    static func kind(for task: AgentCoreTaskHandle) -> Kind? {
        if task.isStallTimeout { return .timeout }
        if task.isStallWarning { return .warning }
        return nil
    }

    static func kind(forStep step: String?) -> Kind? {
        guard let normalized = step?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() else { return nil }
        switch normalized {
        case "stall_warning": return .warning
        case "stall_timeout": return .timeout
        default: return nil
        }
    }
}

enum ChatToolTimestampFormatter {
    private static let clockFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "HH:mm:ss"
        return formatter
    }()

    static func format(startedAtMs: UInt64, finishedAtMs: UInt64?, timeZone: TimeZone = .current) -> String {
        let formatter = clockFormatter.copy() as? DateFormatter ?? clockFormatter
        formatter.timeZone = timeZone
        let startDate = Date(timeIntervalSince1970: TimeInterval(startedAtMs) / 1_000.0)
        let startText = formatter.string(from: startDate)
        guard let finishedAtMs else { return startText }
        let endDate = Date(timeIntervalSince1970: TimeInterval(finishedAtMs) / 1_000.0)
        let endText = formatter.string(from: endDate)
        let elapsedMs = finishedAtMs >= startedAtMs ? (finishedAtMs - startedAtMs) : 0
        let durationText: String
        if elapsedMs < 1_000 {
            durationText = "\(elapsedMs) ms"
        } else if elapsedMs < 60_000 {
            durationText = String(format: "%.1fs", Double(elapsedMs) / 1_000.0)
        } else {
            durationText = Duration.seconds(Double(elapsedMs) / 1_000.0)
                .formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated))
        }
        return "\(startText) → \(endText) (\(durationText))"
    }
}

private struct ChatArtifactImagePreview: View {
    @Environment(\.colorScheme) private var colorScheme
    let uri: String
    let mimeType: String?

    private var isImageMime: Bool {
        mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("image/") == true
    }

    private var localFilePath: String? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let url = URL(string: trimmed), url.isFileURL {
            return FileManager.default.fileExists(atPath: url.path) ? url.path : nil
        }
        if trimmed.hasPrefix("/") {
            return FileManager.default.fileExists(atPath: trimmed) ? trimmed : nil
        }
        return nil
    }

    private var remoteImageURL: URL? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URL(string: trimmed),
              let scheme = url.scheme?.lowercased(),
              scheme == "http" || scheme == "https" else { return nil }
        return url
    }

    var body: some View {
        if isImageMime {
            if let localPath = localFilePath, let uiImage = UIImage(contentsOfFile: localPath) {
                Image(uiImage: uiImage)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: 280, maxHeight: 190)
                    .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                            .strokeBorder(
                                Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10),
                                lineWidth: 0.75
                            )
                    }
            } else if let remoteURL = remoteImageURL {
                AsyncImage(url: remoteURL) { phase in
                    if case .success(let image) = phase {
                        image
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: 280, maxHeight: 190)
                            .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                            .overlay {
                                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                                    .strokeBorder(
                                        Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10),
                                        lineWidth: 0.75
                                    )
                            }
                    }
                }
            }
        }
    }
}

enum ChatResponseStatusPolicy {
    static func terminalState(_ metadata: [String: String]) -> IOSConversationProjectionV1.MessageState? {
        guard let raw = metadata[ChatConversationSurfaceMeta.stateKey],
              let state = IOSConversationProjectionV1.MessageState(rawValue: raw),
              state == .failed || state == .cancelled else { return nil }
        return state
    }

    static func hasProcessSteps(_ message: ChatMessage) -> Bool {
        if message.canonicalParts.contains(where: { part in
            switch part {
            case .reasoning, .tool: return true
            default: return false
            }
        }) {
            return true
        }
        if !message.hostToolEvents.isEmpty || !message.liveHostToolEvents.isEmpty {
            return true
        }
        return !message.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    static func failedSummary(for message: ChatMessage) -> String {
        if let detail = message.metadata["nola.failureMessage"]?.trimmingCharacters(in: .whitespacesAndNewlines), !detail.isEmpty {
            return detail
        }
        if hasProcessSteps(message) {
            return NSLocalizedString(
                "chat.response.failed",
                value: "Response failed. Open the process for details.",
                comment: "Visible terminal failure"
            )
        }
        if let detail = directFailureDetail(for: message) {
            return detail
        }
        return NSLocalizedString(
            "chat.response.failed_no_process",
            value: "Response failed.",
            comment: "Visible terminal failure without process details"
        )
    }

    private static func directFailureDetail(for message: ChatMessage) -> String? {
        for part in message.canonicalParts.reversed() {
            if case .modelAttempt(let attempt) = part {
                let text = attempt.failure.message.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty { return text }
            }
        }
        for key in ["nola.failureMessage", "nola.error", "error"] {
            if let text = message.metadata[key]?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
                return text
            }
        }
        for part in message.canonicalParts.reversed() {
            if case .error(_, _, let code, let displayKey, _) = part {
                let localized = ChatExecutionProcessPolicy.errorTitle(displayKey: displayKey)
                if !localized.isEmpty { return localized }
                let trimmedCode = code.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmedCode.isEmpty { return trimmedCode }
            }
        }
        for part in message.canonicalParts.reversed() {
            if case .journalDetail(_, _, _, _, let content) = part {
                let text = content.trimmingCharacters(in: .whitespacesAndNewlines)
                if !text.isEmpty { return text }
            }
        }
        return nil
    }
}

enum ChatThinkingDisclosurePolicy {
    static func initialExpanded(isFinished: Bool) -> Bool { !isFinished }

    static func expandedAfterStatusChange(current: Bool, isFinished: Bool, userChangedExpansion: Bool = false) -> Bool {
        // A new active round is visible by default, but never overrides an
        // explicit collapse. Completion preserves the reader's current choice.
        !isFinished && !userChangedExpansion ? true : current
    }
}

private struct ChatThinkingProcessView: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let text: String
    let isFinished: Bool
    let isRetrieving: Bool
    @State private var isExpanded: Bool
    @State private var userChangedExpansion = false

    init(text: String, isFinished: Bool, isRetrieving: Bool) {
        self.text = text
        self.isFinished = isFinished
        self.isRetrieving = isRetrieving
        _isExpanded = State(initialValue: ChatThinkingDisclosurePolicy.initialExpanded(isFinished: isFinished))
    }

    private var title: String {
        if isFinished {
            return L10n.chatThinkingProcess
        }
        return L10n.chatThinkingShort
    }

    var body: some View {
        DisclosureGroup(isExpanded: Binding(
            get: { isExpanded },
            set: { isExpanded = $0; userChangedExpansion = true }
        )) {
            if text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                HStack(spacing: 8) {
                    ProgressView()
                        .scaleEffect(0.65)
                    Text(L10n.chatAIThinking)
                        .font(.footnote)
                        .foregroundColor(.secondary)
                }
                .padding(.top, 6)
            } else {
                ScrollView {
                    Text(text)
                        .font(.footnote)
                        .foregroundColor(.secondary)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.top, 6)
                        .transaction { transaction in
                            // Streaming reasoning should grow in place. It must not
                            // inherit the timeline's insertion/scroll animations.
                            transaction.animation = nil
                        }
                }
                .frame(maxHeight: 240)
            }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 7) {
                    ChatThinkingStatusIcon(isFinished: isFinished)
                    Text(title)
                        .font(.footnote.weight(.semibold))
                        .foregroundColor(.secondary)
                    Spacer(minLength: 0)
                }


            }
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle())
        .padding(.horizontal, 12)
        .padding(.vertical, isExpanded ? 8 : 2)
        .background(
            RoundedRectangle(cornerRadius: isExpanded ? 14 : 999, style: .continuous)
                .fill(isExpanded ? DesignTokens.rowFillColor : DesignTokens.rowFillColor.opacity(0.55))
        )
        .overlay(
            RoundedRectangle(cornerRadius: isExpanded ? 14 : 999, style: .continuous)
                .strokeBorder(DesignTokens.borderColor.opacity(isExpanded ? 0.8 : 0.45), lineWidth: 0.5)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.thinking")
        .animation(reduceMotion ? nil : DesignTokens.disclosureAnimation, value: isExpanded)
        .onChange(of: isFinished) { _, finished in
            // Completion updates the status, not the user's reading position.
            // Previously finished messages still initialize collapsed.
            isExpanded = ChatThinkingDisclosurePolicy.expandedAfterStatusChange(
                current: isExpanded, isFinished: finished, userChangedExpansion: userChangedExpansion)
        }
    }
}

private struct ChatThinkingStatusIcon: View {
    let isFinished: Bool
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false

    private var isPaused: Bool {
        reduceMotion || scenePhase != .active || !isVisible
    }

    var body: some View {
        if isFinished {
            // Finished reasoning is not evidence that the task succeeded.
            Image(systemName: "text.bubble")
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)
                .frame(width: 16, height: 16)
        } else {
            TimelineView(.animation(minimumInterval: 1.0 / 20, paused: isPaused)) { context in
                let phase = isPaused ? 1.0 : (sin(context.date.timeIntervalSinceReferenceDate * .pi / 1.2) + 1) / 2
                Circle()
                    .fill(DesignTokens.primaryColor.opacity(0.65 + phase * 0.35))
                    .frame(width: 8, height: 8)
                    .frame(width: 16, height: 16)
            }
            .onAppear { isVisible = true }
            .onDisappear { isVisible = false }
        }
    }
}

private struct IOSSkillSummary: View {
    let skillID: String
    let name: String
    let state: IOSConversationProjectionV1.ActivityState
    let live: Bool
    let turns: UInt32
    let tools: UInt32
    let millis: UInt64
    let failure: String?
    @State private var showsDetails = false
    private var title: String {
        if skillID == "conduct-deep-research", name.isEmpty || name == skillID {
            return NSLocalizedString("chat.skill.deep_research", value: "Deep research", comment: "Built-in skill")
        }
        return name.isEmpty ? skillID : name
    }
    var body: some View {
        HStack(spacing: 6) {
            Label(title, systemImage: "wand.and.stars").font(.callout.weight(.medium))
            Spacer(minLength: 4)
            Text(state == .running && !live ? NSLocalizedString("activity.status.incomplete", value: "Incomplete", comment: "Skill has no terminal result") : ChatExecutionProcessPolicy.activityTitle(state))
                .font(.caption).foregroundStyle(DesignTokens.secondaryContentColor)
            Button { showsDetails = true } label: {
                Image(systemName: "info.circle").frame(width: 44, height: 44)
            }.buttonStyle(.plain).foregroundStyle(DesignTokens.secondaryContentColor).accessibilityLabel(Text("chat.request.diagnostic_details"))
        }.sheet(isPresented: $showsDetails) {
            NavigationStack {
                Form {
                    Group {
                        LabeledContent("chat.part.diagnostic.model_turns", value: String(turns))
                        LabeledContent("chat.part.diagnostic.tool_calls", value: String(tools))
                        Text(Duration.seconds(Double(millis) / 1000).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated)))
                        if let failure, !failure.isEmpty { Text(failure).foregroundStyle(DesignTokens.secondaryContentColor) }
                    }
                    .listRowBackground(DesignTokens.cardBackgroundColor)
                    .listRowSeparatorTint(DesignTokens.borderColor)
                }
                .nolaGroupedSurface()
                .navigationTitle(title).toolbar { ToolbarItem(placement: .confirmationAction) { Button("common.done") { showsDetails = false } } }
            }.presentationDetents([.medium, .large]).presentationDragIndicator(.visible)
        }
    }
}

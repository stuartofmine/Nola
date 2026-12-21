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

/// Comfortable ~1.8x reading rhythm (17/30.5) on mobile while retaining Dynamic Type.
enum IOSChatProseMetrics {
    static var lineSpacing: CGFloat {
        max(0, UIFontMetrics(forTextStyle: .body).scaledValue(for: 30.5)
            - UIFont.preferredFont(forTextStyle: .body).lineHeight)
    }
}
import Combine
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

struct IOSMessageEditorSource: Identifiable {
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
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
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
    var presentMessageEditor: ((IOSMessageEditorSource) -> Void)?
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

    private var expertHorizontalPadding: CGFloat { compactExpertReply ? 12 : 14 }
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
                AppleReplyAttributionAccentContainer(attribution: message.replyAttribution) {
                    VStack(alignment: .leading, spacing: 8) {
                        if let attribution = message.replyAttribution, !attribution.isDefaultNola {
                            AppleReplyAttributionHeader(attribution: attribution)
                        } else if assistantBubbleFill == nil {
                            AppleConversationSignature()
                                .accessibilityHidden(true)
                        }
                        assistantMessage
                        if !displayedSourceReferences.isEmpty {
                            assistantSourceReferences.transition(.opacity)
                        }
                    }
                }

                .animation(
                    DesignTokens.streamRevealAnimation,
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
                ScrollView {
                    Text(copyableText)
                        .font(.system(.callout, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(20)
                }
                .background(DesignTokens.backgroundColor)
                .navigationTitle(NSLocalizedString("chat.message.raw_output", value: "Raw Output", comment: "View raw markdown output"))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button {
                            copyMessageToPasteboard()
                        } label: {
                            Label(
                                showCopiedHint
                                    ? NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied chat message hint")
                                    : NSLocalizedString("chat.message.copy", value: "Copy message", comment: "Copy chat message"),
                                systemImage: showCopiedHint ? "checkmark" : "doc.on.doc"
                            )
                        }
                    }
                    ToolbarItem(placement: .confirmationAction) {
                        Button(L10n.close) { showManualCopy = false }
                    }
                }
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
            NavigationStack {
                ChatAttachmentQuickLook(url: item.url)
                    .navigationTitle(item.url.lastPathComponent)
                    .navigationBarTitleDisplayMode(.inline)
                    .toolbar {
                        ToolbarItem(placement: .confirmationAction) {
                            Button(L10n.close) {
                                previewAttachment = nil
                            }
                        }
                    }
            }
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

            VStack(alignment: .leading, spacing: 6) {
                ForEach(Array(unique.prefix(showsAllSources ? unique.count : 3).enumerated()), id: \.element.id) { index, reference in
                    let hostLabel = reference.webURL?.host()
                    HStack(spacing: 8) {
                        Button {
                            if let webURL = reference.webURL { UIApplication.shared.open(webURL, options: [:]) }
                            else { sourceDetails = reference }
                        } label: {
                            HStack(spacing: 8) {
                                Text(verbatim: "[\(index + 1)]")
                                    .font(.caption.weight(.semibold))
                                    .monospacedDigit()
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                VStack(alignment: .leading, spacing: 1) {
                                    Text(verbatim: reference.displayTitle)
                                        .underline(hostLabel != nil)
                                        .font(.footnote.weight(.medium))
                                        .foregroundStyle(DesignTokens.contentColor)
                                        .lineLimit(1)
                                    if let hostLabel, !hostLabel.isEmpty {
                                        Text(verbatim: hostLabel)
                                            .font(.caption2)
                                            .foregroundStyle(DesignTokens.secondaryContentColor)
                                            .lineLimit(1)
                                    }
                                }
                                Spacer(minLength: 4)
                            }
                            .padding(.leading, 10)
                            .padding(.vertical, 7)
                            .frame(maxWidth: .infinity, minHeight: 38, alignment: .leading)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        Button { sourceDetails = reference } label: {
                            Image(systemName: "info.circle")
                                .font(.footnote)
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .frame(minWidth: 34, minHeight: 38)
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Text("chat.request.diagnostic_details"))
                    }
                    .padding(.trailing, 4)
                    .background(
                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                            .fill(colorScheme == .dark ? Color.white.opacity(0.06) : DesignTokens.surfaceColor)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                            .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                    )
                }
                if unique.count > 3 {
                    Button { showsAllSources.toggle() } label: {
                        (showsAllSources ? Text("chat.sources.fewer") : Text("chat.sources.all"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .frame(minHeight: 30)
                            .contentShape(Rectangle())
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
                    let userFontSize = UIFont.preferredFont(forTextStyle: .body).pointSize * (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
                    ExpertMentionText(
                        text: message.content,
                        mentions: message.expertMentions,
                        mentionTint: Color(red: 0.58, green: 0.77, blue: 1.0),
                        renderText: { AnyView(SelectableMessageText(value: $0, userBubble: true)) }
                    )
                        .font(.system(size: userFontSize, design: (AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system).swiftUIDesign))
                        .lineSpacing(IOSChatProseMetrics.lineSpacing)
                        .foregroundColor(DesignTokens.userBubbleForegroundColor)
                        .multilineTextAlignment(.leading)
                        .padding(.horizontal, 16)
                        .padding(.vertical, 11)
                        .background(bubbleShape.fill(DesignTokens.userBubbleColor))
                        .overlay(bubbleShape.strokeBorder(DesignTokens.userBubbleBorderColor, lineWidth: 0.75))
                        .opacity(message.includeInContext ? 1 : 0.82)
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
                HStack(spacing: 2) {
                    if !copyableText.isEmpty { copyButton }
                    quoteButton
                    editMessageButton
                }
                .labelStyle(.iconOnly)
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)

            }
        }
        .overlay(alignment: .topTrailing) {
            copiedHint
        }
    }

    @ViewBuilder private var editMessageButton: some View {
        if readOnlyHistoryOwner == nil && sourceAllowsEditing { editableMessageButton }
    }

    private func openMessageEditor() {
        let revision = conversationID.flatMap { try? container.applicationRuntime.loadConversation(id: $0.uuidString)?.revision }
        let source = IOSMessageEditorSource(conversationID: conversationID, message: message, sourceRevision: revision)
        if let presentMessageEditor { presentMessageEditor(source) }
        else { messageEditorSource = source }
    }

    private var editableMessageButton: some View {
        Button(action: openMessageEditor) {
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
        .accessibilityHint(ownerIsRunning ? String(localized: "chat.message.editWait") : "")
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
        .buttonStyle(NolaSecondaryButtonStyle())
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

    private func answerText(_ text: String, streaming: Bool) -> some View {
        let markdown = ChatSmoothStreamingMarkdownView(content: text, isStreaming: streaming, showsActivity: false)
        return Group {
            if let fill = assistantBubbleFill {
                let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                markdown
                    .frame(width: expertTextWidth(text), alignment: .leading)
                    .padding(.horizontal, expertHorizontalPadding)
                    .padding(.vertical, 13)
                    .background(shape.fill(fill))
                    .overlay(shape.strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
            } else {
                markdown.frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.answer")
    }

    @ViewBuilder private func canonicalContent(_ part: IOSConversationProjectionV1.Part) -> some View {
        switch part {
        case .text(let text):
            if text.isDisclosed, !text.markdown.isEmpty {
                answerText(text.markdown, streaming: isStreaming && !text.isFinal)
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
            // The terminal row owns the run-level failure and its provider detail.
            if code != "run_failed" || ChatResponseStatusPolicy.terminalState(message.metadata) != .failed {
                Label(ChatExecutionProcessPolicy.errorTitle(displayKey: displayKey), systemImage: "exclamationmark.circle")
                    .foregroundStyle(DesignTokens.dangerColor)
            }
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
        // A sealed reasoning event can precede the first disclosed answer chunk.
        let hasCanonicalText = message.canonicalParts.contains { if case .text = $0 { true } else { false } }
        let hasStartedText = hasCanonicalText ? message.canonicalParts.contains { part in
            guard case .text(let text) = part else { return false }
            return text.isDisclosed && !text.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        } : runtime.hasContent
        return HStack(alignment: .top, spacing: 0) {
            VStack(alignment: .leading, spacing: 5) {
                if !message.includeInContext {
                    Text(NSLocalizedString("chat.bubble.archived_to_session", value: "Archived to session memory", comment: "Message archived to session memory"))
                        .font(.caption2.weight(.semibold))
                        .foregroundColor(DesignTokens.warningColor)
                }
                if runtime.showsWaiting || (isLatestAssistant && runtime.showsPhase) {
                    let phase = ChatTracePhasePresentation(phase: message.tracePhase)
                    let activeToolTitle: String? = message.canonicalParts.reversed().compactMap { part -> String? in
                        if case .tool(let tool) = part,
                           tool.state == .running || tool.state == .waitingForPermission || tool.state == .waitingForInput || tool.state == .pending {
                            let label = tool.title.trimmingCharacters(in: .whitespacesAndNewlines)
                            return label.isEmpty ? tool.capabilityID : label
                        }
                        return nil
                    }.first
                    let liveLabel = activeToolTitle ?? phase.label
                    if phase.showsDots {
                        HStack(spacing: 6) {
                            Text(liveLabel)
                                .font(.callout.weight(.medium))
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                                .truncationMode(.tail)
                            AppleReplyWaitingDots(label: Text(liveLabel))
                                .accessibilityHidden(true)
                        }
                        .accessibilityIdentifier("chat.assistant.processing")
                    } else {
                        HStack(spacing: 9) {
                            ChatThinkingStatusIcon(isFinished: false)
                            Text(liveLabel)
                                .font(.callout.weight(.medium))
                                .foregroundStyle(.secondary)
                                .contentTransition(.identity)
                        }
                        .padding(.vertical, 4)
                        .accessibilityElement(children: .combine)
                        .accessibilityIdentifier("chat.assistant.phase")
                    }
                }
                let thinkingText = message.thinking.trimmingCharacters(in: .whitespacesAndNewlines)
                if !message.canonicalParts.isEmpty {
                    let hasCanonicalReasoning = message.canonicalParts.contains { part in
                        if case .reasoning(let reasoning) = part,
                           let summary = reasoning.summary,
                           !summary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            return true
                        }
                        return false
                    }
                    if !hasCanonicalReasoning && !thinkingText.isEmpty {
                        ChatThinkingProcessView(
                            text: thinkingText,
                            isFinished: !runtime.isActive || hasStartedText,
                            isRetrieving: runtime.isRetrieving
                        )
                        .padding(.bottom, 4)
                    }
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
                            ) || (runtime.isActive && !hasStartedText && segment.parts.allSatisfy {
                                if case .reasoning = $0 { return true }
                                return false
                            })
                            ChatCanonicalExecutionProcess(parts: segment.parts,
                                events: message.hostToolEvents, activities: message.traceActivities,
                                isLive: segmentIsLive,
                                hasStartedText: hasStartedText,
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
                        isFinished: !runtime.isActive || hasStartedText,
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

                let answer = hasCanonicalText ? "" : message.content
                if !answer.isEmpty {
                    answerText(answer, streaming: isStreaming)
                }

                // Keep the 3-dot activity indicator persistent throughout the
                // streaming response (even when thinking is hidden), then smoothly
                // reveal the action row once the reply is completely finished.
                let showsTopWaiting = runtime.showsWaiting || (isLatestAssistant && runtime.showsPhase)
                VStack(alignment: .leading, spacing: 5) {
                    if isStreaming && !showsTopWaiting {
                        ChatStreamingActivityIndicator()
                            .frame(height: 44)
                            .padding(.top, 2)
                            .transition(.opacity)
                    } else if !isStreaming {
                        let hasRetry = onRetry != nil && !ownerIsRunning
                        if !copyableText.isEmpty || hasRetry {
                            assistantActionRow
                                .transition(.opacity.combined(with: .offset(y: 4)))
                        }
                        answerContextFooter
                    }
                }
                .animation(.easeOut(duration: 0.24), value: isStreaming)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 4)
            .padding(.vertical, 8)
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

    private var isCompletedLatestAssistant: Bool {
        isLatestAssistant && !isStreaming && ChatResponseStatusPolicy.terminalState(message.metadata) == nil
    }

    private var retryActionTitle: String {
        isCompletedLatestAssistant
            ? String(localized: "chat.message.regenerate", defaultValue: "Regenerate")
            : NSLocalizedString("common.retry", value: "Retry", comment: "Retry assistant response")
    }

    @ViewBuilder
    private var quoteButton: some View {
        if readOnlyHistoryOwner == nil, let onQuote, !copyableText.isEmpty {
            Button {
                NolaHaptics.selection()
                onQuote(copyableText)
            } label: {
                Image(systemName: "quote.bubble")
                    .font(.body)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .frame(width: 44, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.nolaTactileControl)
            .disabled(isStreaming)
            .accessibilityLabel(String(localized: "chat.message.quote"))
            .accessibilityIdentifier("chat.message.quote.\(message.id.uuidString.lowercased())")
        }
    }

    private var assistantActionRow: some View {
        HStack(spacing: 2) {
            if !copyableText.isEmpty {
                copyButton
                    .labelStyle(.iconOnly)
                    .disabled(isStreaming)
                Button {
                    NolaHaptics.selection()
                    showManualCopy = true
                } label: {
                    Image(systemName: "chevron.left.forwardslash.chevron.right")
                        .font(.body)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(isStreaming)
                .accessibilityLabel(NSLocalizedString("chat.message.raw_output", value: "Raw Output", comment: "View raw markdown output"))
                .accessibilityIdentifier("chat.message.raw.\(message.id.uuidString.lowercased())")
            }
            quoteButton
            if !copyableText.isEmpty {
                ShareLink(item: copyableText) {
                    Image(systemName: "square.and.arrow.up")
                        .font(.body)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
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
                        .font(.body)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(isStreaming)
                .accessibilityLabel(retryActionTitle)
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
                            withAnimation(DesignTokens.disclosureAnimation) {
                                showAnswerContextDetails.toggle()
                            }
                        } label: {
                            HStack(spacing: 5) {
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
                    .nolaDisclosureTransition()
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
        withAnimation(.easeOut(duration: 0.12)) {
            showCopiedHint = true
        }
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.8)) }
            catch { return }
            withAnimation(.easeIn(duration: 0.16)) {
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


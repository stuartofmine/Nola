// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Renders one macOS chat message and its deferred/history content presentation.

import AppKit
import ImageIO
import SwiftUI

enum MacAssistantFailurePresentationPolicy {
    static func hasPartialToolResults(deliveryState: MacChatMessage.DeliveryState?, traces: [MacAssistantTrace]) -> Bool {
        (deliveryState == .failed || deliveryState == .cancelled) && traces.contains { $0.kind == .tool && $0.state == .completed && !($0.result ?? "").isEmpty }
    }
    static func showsFallbackCard(deliveryState: MacChatMessage.DeliveryState?, traces: [MacAssistantTrace]) -> Bool {
        deliveryState == .failed || deliveryState == .cancelled
    }
}

@MainActor
private struct MacMessageFooter<Actions: View>: View {
    let createdAt: Date
    let isUser: Bool
    @ViewBuilder let actions: () -> Actions

    var body: some View {
        HStack(spacing: 8) {
            if isUser { actions() }
            Text(createdAt, style: .time)
                .font(.system(size: 11.5).monospacedDigit())
                .foregroundStyle(MacDesignColor.inkMuted)
                .lineLimit(1)
            if !isUser { actions() }
        }
        .frame(maxWidth: .infinity, minHeight: 32, alignment: isUser ? .trailing : .leading)
    }
}

@MainActor
protocol MacConversationResourceReading: AnyObject {
    func conversationResource(_ part: AppleConversationResource.Part, conversationID: String,
                              expected: MacCanonicalPresentationSource?) async throws -> AppleConversationResource
}

extension EnvironmentValues {
    @Entry var macConversationResourceReader: (any MacConversationResourceReading)? = nil
}

struct MacMessageView: View {
    var conversationID = ""
    let message: MacChatMessage
    let transcriptWidth: CGFloat
    let isStreaming: Bool
    let liveActivities: [MacAgentActivity]
    let isSearchMatch: Bool
    var botIdentity: AppleBotReplyIdentity? = nil
    var showsAnimatedStatusLight = true
    var journalPresentationOwner: MacJournalPresentationOwner?
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    @State private var copied = false
    @State private var copyTask: Task<Void, Never>?
    @State private var copyFeedbackTask: Task<Void, Never>?
    @State private var copyError: String?
    @State private var selectableResponse: MacMessageTextSelection?
    @State private var localJournalActivityCoverage = MacJournalActivityCoverage()
    @State private var localJournalAttachmentCoverage = MacJournalAttachmentCoverage()
    private var journalActivityCoverage: MacJournalActivityCoverage {
        get { journalPresentationOwner?.activityCoverage ?? localJournalActivityCoverage }
        nonmutating set {
            if let journalPresentationOwner { journalPresentationOwner.activityCoverage = newValue }
            else { localJournalActivityCoverage = newValue }
        }
    }
    private var journalAttachmentCoverage: MacJournalAttachmentCoverage {
        journalPresentationOwner?.attachmentCoverage ?? localJournalAttachmentCoverage
    }
    @State private var attachmentOpenError: String?
    @State private var attachmentRead: Task<Void, Never>?
    @Environment(\.macConversationResourceReader) private var resourceReader
    @Environment(\.macMessageEditAction) private var editMessage
    private var userMessageFont: Font {
        MacMarkdownTypography.bodyFont(
            message.text,
            preference: AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system,
            scale: (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
        )
    }
    @Environment(\.macMessageRegenerateAction) private var regenerateMessage
    @Environment(\.macMessageQuoteAction) private var quoteMessage
    @Environment(\.macOpenFileReference) private var openFileReference
    @Environment(\.macTranscriptReadOnly) private var transcriptReadOnly
    @Environment(\.openURL) private var openURL
    @Environment(\.uiSurfaceContext) private var messageSourceContext
    @Environment(\.colorScheme) private var colorScheme

    private var canRegenerateAssistantMessage: Bool {
        message.role == .assistant && !transcriptReadOnly && regenerateMessage.sourceAllowsRegenerating && regenerateMessage.latestAssistantMessageID == message.id
    }
    private var delivery: MacChatMessage.DeliveryState? { message.deliveryState ?? (isStreaming ? .running : nil) }
    private var isActivelyResponding: Bool { message.role == .assistant && delivery == .running }
    @Environment(\.macActivityWait) private var activityWait

    private var showsInitialProgress: Bool {
        guard isActivelyResponding, activityWait == nil, message.uiSurfaceParts.isEmpty,
              message.journalReference == nil, message.canonicalPresentation == nil,
              !hasAssistantResponse, !showsAssistantFailureFallback else { return false }
        return MacAssistantArtifactPresentationPolicy.visibleProcessTraces(message.presentation?.traceItems ?? []).isEmpty
    }
    private var showsMessageMetadata: Bool {
        guard message.role == .assistant else { return true }
        guard !isActivelyResponding else { return false }
        return hasCopyableText || (assistantOutputIsComplete && hasAssistantResponse)
            || (canRegenerateAssistantMessage && (message.deliveryState == .failed || message.deliveryState == .cancelled))
    }
    private var hasCopyableText: Bool {
        if message.role != .assistant { return true }
        if let reference = message.journalReference, let parts = journalPresentationOwner?.projection(matching: reference)?.parts {
            return parts.contains { part in
                if case .text(let text) = part.metadata {
                    return text.visibility == "public" && part.bodies.contains { $0.field == "markdown" && $0.utf8_bytes != "0" }
                }
                return false
            }
        }
        return !message.text.isEmpty || (message.journalReference != nil && assistantOutputIsComplete)
    }
    private var assistantOutputIsComplete: Bool {
        !isStreaming && message.deliveryState != .running && message.deliveryState != .failed && message.deliveryState != .cancelled && (message.presentation?.isComplete ?? true)
    }
    private var assistantFailureTitle: String? {
        switch message.deliveryState {
        case .failed: String(localized: "Response failed", table: "Chat")
        case .cancelled: String(localized: "Response cancelled", table: "Chat")
        default: nil
        }
    }
    private var assistantFailureColor: Color { message.deliveryState == .failed ? MacDesignColor.danger : .secondary }
    private var assistantFailureDetail: String? { message.presentation?.traceItems.last(where: { $0.state == .failed })?.detail }
    private var hasAssistantResponse: Bool {
        if message.journalReference != nil { return true }
        if let canonical = message.canonicalPresentation, canonical.message.parts.isEmpty && isActivelyResponding {
            // The canonical renderer owns the wait, even before the first part.
            return true
        }
        if let canonical = message.canonicalPresentation, !canonical.message.parts.isEmpty {
            if showsAssistantFailureFallback, canonical.message.parts.allSatisfy({ if case .error = $0 { return true }; return false }) { return false }
            return true
        }
        if !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return true }
        if let p = message.presentation { return !p.renderedTextNodes.isEmpty }
        return false
    }
    private var hasJournalFailureCard: Bool {
        guard let reference = message.journalReference else { return false }
        if journalActivityCoverage.hasFailure(identity: reference.cursor.identity) { return true }
        return journalPresentationOwner?.projection(matching: reference)?.parts.contains { if case .error = $0.metadata { return true }; return false } ?? false
    }
    private var showsAssistantFailureFallback: Bool {
        !hasJournalFailureCard && MacAssistantFailurePresentationPolicy.showsFallbackCard(deliveryState: message.deliveryState, traces: message.presentation?.traceItems ?? [])
    }

    @ViewBuilder private var assistantResponseBody: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let reference = message.journalReference {
                MacJournalMessageTextView(reference: reference,
                    deliveryState: delivery,
                    onActivitiesLoaded: { identity, ids in
                        // A shared owner already published this handover.
                        guard journalPresentationOwner == nil else { return }
                        journalActivityCoverage.adopt(identity: identity, partIDs: ids)
                    }, onAttachmentsLoaded: { identity, attachmentIDs in
                        guard journalPresentationOwner == nil else { return }
                        localJournalAttachmentCoverage.adopt(identity: identity, attachmentIDs: attachmentIDs)
                    }, presentationOwner: journalPresentationOwner)
                    .frame(maxWidth: .infinity, alignment: .leading)
            } else if let canonical = message.canonicalPresentation {
                if let text = message.scopedJournalText {
                    MacMarkdownView(markdown: text, isStreaming: false, animatesAppends: false)
                }
                MacCanonicalPartFlowView(conversationID: conversationID, canonical: canonical.message,
                    delivery: delivery,
                    onOpenAttachment: { openAttachmentURI($0) })
                    .id(MacCanonicalReadingOwner(conversationID: conversationID, messageID: canonical.message.messageID, source: canonical.source))
            } else if !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                // Keep one unified MacMarkdownView identity across streaming -> completed
                // so headings, lists, code blocks and prose settle in place with 0pt jump.
                MacMarkdownView(
                    markdown: message.text,
                    isStreaming: !assistantOutputIsComplete && isStreaming,
                    animatesAppends: !assistantOutputIsComplete && isStreaming,
                    animatesInitialContent: !MacTranscriptScrollActivity.isScrolling(in: conversationID)
                )
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.horizontal, 2)
        .padding(.vertical, 3)
        .accessibilityIdentifier("mac-assistant-response-bubble")
        .frame(maxWidth: .infinity, alignment: .leading)
        .transaction { $0.animation = nil }
    }

    private var uncoveredTraceItems: [MacAssistantTrace] {
        (message.presentation?.traceItems ?? []).filter { trace in
            guard let identity = message.journalReference?.cursor.identity,
                  let partID = trace.externalID else { return true }
            return !journalActivityCoverage.contains(identity: identity, partID: partID)
        }
    }
    private var accessibleAuthor: String {
        switch message.role {
        case .user: String(localized: "You")
        case .assistant: "Nola"
        case .system: String(localized: "System")
        }
    }

    private func footerActionButton(symbol: String, help: String, label: String, id: String? = nil, disabled: Bool = false, tint: Color = .secondary, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol).frame(width: 28, height: 28).contentShape(Rectangle())
        }
        .buttonStyle(MacMessageActionButtonStyle()).foregroundStyle(tint).disabled(disabled)
        .help(help).accessibilityLabel(label).accessibilityIdentifier(id ?? "")
    }

    @ViewBuilder private var messageFooterActions: some View {
        HStack(spacing: 4) {
            Button { copyMessage(asMarkdown: true) } label: {
                Image(systemName: copied ? "checkmark" : "doc.on.doc").contentTransition(.symbolEffect(.replace)).frame(width: 28, height: 28).contentShape(Rectangle())
            }
            .buttonStyle(MacMessageActionButtonStyle()).foregroundStyle(copied ? MacDesignColor.success : .secondary).disabled(!hasCopyableText)
            .help(copied ? String(localized: "Copied") : String(localized: "Copy")).accessibilityLabel(copied ? String(localized: "Copied") : String(localized: "Copy"))

            if message.role == .assistant && hasCopyableText {
                footerActionButton(symbol: "chevron.left.forwardslash.chevron.right", help: String(localized: "View Raw Output"),
                                   label: String(localized: "View Raw Output"), id: "mac-message-raw-" + message.id.uuidString) {
                    selectableResponse = .init(message: message)
                }
            }
            if (message.role == .user || (message.role == .assistant && hasCopyableText)) && !transcriptReadOnly && quoteMessage.enabled {
                footerActionButton(symbol: "quote.opening", help: String(localized: "Quote"), label: String(localized: "Quote"),
                                   id: "mac-message-quote-" + message.id.uuidString) { quoteMessage.quote(conversationID, message) }
            }
            if message.role == .assistant && !transcriptReadOnly && regenerateMessage.sourceAllowsRegenerating && regenerateMessage.latestAssistantMessageID == message.id {
                footerActionButton(symbol: "arrow.clockwise",
                                   help: regenerateMessage.enabled ? String(localized: "Regenerate response") : String(localized: "Wait for the current response or stop it before regenerating."),
                                   label: String(localized: "Regenerate response"), id: "mac-message-regenerate-" + message.id.uuidString,
                                   disabled: !regenerateMessage.enabled) { regenerateMessage.regenerate(conversationID, message) }
            }
            if message.role == .user && !transcriptReadOnly && editMessage.sourceAllowsEditing {
                footerActionButton(symbol: "square.and.pencil",
                                   help: editMessage.enabled ? String(localized: "Edit and resend") : String(localized: "Wait for the current response or stop it before editing."),
                                   label: String(localized: "Edit and resend"), id: "mac-message-edit-" + message.id.uuidString,
                                   disabled: !editMessage.enabled) { editMessage.open(conversationID, message) }
            }
        }.font(.system(size: 12)).foregroundStyle(.secondary)
    }

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            if message.role == .user {
                Spacer(minLength: min(96, max(48, transcriptWidth * 0.14)))
            } else if message.role != .assistant {
                Image(systemName: "info.circle")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand.opacity(0.82))
                    .frame(width: 24, height: 28)
            }

            // Keep the assistant signature and prose on the same leading edge
            // throughout the turn. A transient avatar column reflows every line.
            VStack(alignment: message.role == .user ? .trailing : .leading, spacing: 7) {
                if message.role == .assistant {
                    AppleReplyAttributionAccentContainer(attribution: message.replyAttribution) {
                    VStack(alignment: .leading, spacing: 10) {
                        let showsHeaderActivity = isActivelyResponding && activityWait == nil
                        HStack(alignment: .center, spacing: 8) {
                            if let attribution = message.replyAttribution, !attribution.isDefaultNola {
                                AppleReplyAttributionHeader(attribution: attribution, botIdentity: botIdentity)
                            } else {
                                AppleConversationSignature(botIdentity: botIdentity)
                            }
                            if showsHeaderActivity {
                                let hasVisibleProse = hasAssistantResponse && !showsInitialProgress
                                // From the first step or word on, the reply itself says what is happening.
                                let hasStarted = hasVisibleProse
                                    || !MacAssistantArtifactPresentationPolicy.visibleProcessTraces(uncoveredTraceItems).isEmpty
                                MacAssistantHeaderActivityBadge(
                                    activities: liveActivities,
                                    hasResponseText: hasVisibleProse,
                                    compactDotOnly: hasStarted,
                                    showsAnimatedStatusLight: showsAnimatedStatusLight
                                )
                            }
                            Spacer(minLength: 0)
                        }
                        .animation(.easeOut(duration: 0.16), value: showsHeaderActivity)
                        // Retire only exact Parts successfully adopted by the
                        // committed reader, not all traces of a broad kind.
                        let traces = uncoveredTraceItems
                        if message.journalReference == nil && message.canonicalPresentation == nil && !traces.isEmpty {
                            MacAssistantTraceView(
                                traces: traces,
                                delivery: delivery,
                                answerFollows: hasAssistantResponse
                            )
                            .frame(maxWidth: .infinity, alignment: .leading)
                        } else if message.journalReference == nil, message.canonicalPresentation == nil,
                                  !isStreaming, !liveActivities.isEmpty {
                            MacAssistantPendingProcessView(
                                activities: liveActivities,
                                showsAnimatedStatusLight: showsAnimatedStatusLight
                            )
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        if hasAssistantResponse || showsInitialProgress {
                            assistantResponseBody
                                .modifier(MacReplyLeadIn(waiting: showsInitialProgress))
                        }
                        if MacAssistantFailurePresentationPolicy.hasPartialToolResults(
                            deliveryState: message.deliveryState,
                            traces: message.presentation?.traceItems ?? []
                        ) {
                            Text("The reply did not finish. Completed tool results remain available in the activity details.", tableName: "Chat")
                                .font(.callout)
                                .foregroundStyle(.secondary)
                                .accessibilityIdentifier("chat.partialToolResults")
                        }
                        if showsAssistantFailureFallback, let assistantFailureTitle {
                            HStack(alignment: .top, spacing: 8) {
                                Image(systemName: "exclamationmark.circle.fill")
                                    .foregroundStyle(assistantFailureColor)
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(assistantFailureTitle)
                                        .font(.system(size: 12.5, weight: .semibold))
                                    if let assistantFailureDetail, !assistantFailureDetail.isEmpty {
                                        Text(assistantFailureDetail)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .textSelection(.enabled)
                                    }
                                }
                            }
                                .padding(.horizontal, 12)
                                .padding(.vertical, 9)
                                .background(
                                    assistantFailureColor.opacity(0.08),
                                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                                )
                                .overlay {
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .stroke(
                                            assistantFailureColor.opacity(0.2),
                                            lineWidth: 0.5
                                        )
                                }
                                .accessibilityIdentifier("mac-assistant-failure")
                        }
                    }
                    // Never animate this VStack on isActivelyResponding: animating the
                    // prose container causes a visible cross-fade/jump when streaming settles.
                    .padding(.horizontal, 2)
                    .padding(.vertical, 4)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .contain)
                    .accessibilityLabel(String(localized: "Response"))
                    .accessibilityValue(message.canonicalPresentation == nil && message.journalReference == nil ? message.text : "")
                    }
                } else {
                    if !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        ExpertMentionText(
                            text: message.text,
                            mentions: message.expertMentions,
                            mentionTint: message.role == .user ? MacDesignColor.userBubbleMention : MacDesignColor.info
                        )
                            .font(userMessageFont)
                            .fontDesign(nil)
                            .foregroundStyle(message.role == .user ? MacDesignColor.userBubbleInk : Color("NolaTextPrimary"))
                            .textSelection(.enabled)
                            .lineSpacing(MacMarkdownTypography.lineSpacing)
                            .padding(.horizontal, message.role == .user ? 16 : 0)
                            .padding(.vertical, message.role == .user ? 12 : 0)
                            .background {
                                if message.role == .user {
                                    let shape = UnevenRoundedRectangle(
                                        topLeadingRadius: 20,
                                        bottomLeadingRadius: 20,
                                        bottomTrailingRadius: 6,
                                        topTrailingRadius: 20,
                                        style: .continuous
                                    )
                                    shape
                                        .fill(MacDesignColor.userBubble)
                                        .overlay {
                                            shape.strokeBorder(
                                                MacDesignColor.userBubbleBorder,
                                                lineWidth: 0.75
                                            )
                                        }
                                }
                            }
                            .frame(
                                maxWidth: message.role == .user
                                    ? MacChatBubbleLayout.userBubbleWidth(transcriptWidth: transcriptWidth)
                                    : .infinity,
                                alignment: message.role == .user ? .trailing : .leading
                            )
                    }
                }

                if (message.canonicalPresentation == nil || message.role != .assistant) && !uncoveredAttachments.isEmpty {
                    VStack(
                        alignment: message.role == .user ? .trailing : .leading,
                        spacing: 6
                    ) {
                        ForEach(uncoveredAttachments, id: \.offset) { index, name in
                            let attachmentURL = index < message.attachmentURLs.count ? message.attachmentURLs[index] : nil
                            Group {
                                if let attachmentURL, isLocalImageAttachment(at: index, url: attachmentURL) {
                                    MacMessageImageThumbnail(
                                        url: attachmentURL,
                                        name: name,
                                        allowsLocalPreview: allowsLocalThumbnailPreview,
                                        onOpen: { openAttachments([attachmentURL]) },
                                        fallback: {
                                            attachmentFileButton(index: index, name: name, url: attachmentURL)
                                        }
                                    )
                                } else {
                                    attachmentFileButton(index: index, name: name, url: attachmentURL)
                                }
                            }
                            .contextMenu {
                                if let attachmentURL {
                                    Button(String(localized: "Preview")) {
                                        openAttachments([attachmentURL])
                                    }
                                    if attachmentURL.isFileURL {
                                        Button(String(localized: "Reveal in Finder")) {
                                            openAttachments([attachmentURL], reveal: true)
                                        }
                                        Button(String(localized: "Open with Default App")) {
                                            openAttachments([attachmentURL], openWithDefaultApp: true)
                                        }
                                    }
                                    Divider()
                                    Button(attachmentURL.isFileURL ? String(localized: "Copy Path") : String(localized: "Copy URI")) {
                                        NSPasteboard.general.clearContents()
                                        NSPasteboard.general.setString(
                                            attachmentURL.isFileURL ? attachmentURL.path : attachmentURL.absoluteString,
                                            forType: .string
                                        )
                                    }
                                }
                            }
                        }
                    }
                    .frame(
                        maxWidth: .infinity,
                        alignment: message.role == .user ? .trailing : .leading
                    )
                }

                if message.role == .assistant || showsMessageMetadata {
                    // Reserve the same space while streaming. The footer only
                    // fades in, so sealing the message cannot push the answer.
                    MacMessageFooter(createdAt: message.createdAt, isUser: message.role == .user) {
                        messageFooterActions
                    }
                    .accessibilityElement(children: .contain)
                    .opacity(showsMessageMetadata ? 1 : 0)
                    .animation(.easeOut(duration: 0.16), value: showsMessageMetadata)
                    .allowsHitTesting(showsMessageMetadata)
                    .accessibilityHidden(!showsMessageMetadata)
                }
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
        .background(searchMatchBackground)
        .overlay(searchMatchBorder)
        .accessibilityElement(children: .contain)
        .onDisappear {
            attachmentRead?.cancel()
            copyTask?.cancel()
            copyFeedbackTask?.cancel()
            copied = false
        }
        .onChange(of: message.id) { _, _ in
            attachmentRead?.cancel()
            copyTask?.cancel()
            copyFeedbackTask?.cancel()
            copied = false
            copyError = nil
        }
        .alert("Unable to copy message", isPresented: Binding(
            get: { copyError != nil }, set: { if !$0 { copyError = nil } }
        )) {
            Button("OK", role: .cancel) { copyError = nil }
        } message: { Text(verbatim: copyError ?? "") }
        .accessibilityLabel(accessibleAuthor)
        .accessibilityValue(message.text)
        .accessibilityAction(named: "Copy") {
            if hasCopyableText { copyMessage(asMarkdown: true) }
        }
        .accessibilityAction(named: "Preview") {
            openAttachments(uncoveredLocalAttachmentURLs)
        }
        .contextMenu {
            Button(String(localized: "View Raw Output")) {
                selectableResponse = .init(message: message)
            }
            .disabled(!hasCopyableText)
            Button("Copy") {
                copyMessage(asMarkdown: true)
            }
            .disabled(!hasCopyableText)
            if message.role == .assistant {
                Button(String(localized: "Copy Plain Text")) {
                    copyMessage(asMarkdown: false)
                }
                .disabled(!hasCopyableText)
            }
            if !uncoveredLocalAttachmentURLs.isEmpty {
                Divider()
                Button(String(localized: "Preview")) {
                    openAttachments(uncoveredLocalAttachmentURLs)
                }
                Button("Reveal in Finder") {
                    openAttachments(uncoveredLocalAttachmentURLs, reveal: true)
                }
            }
        }
        .alert("Unable to open attachment", isPresented: Binding(
            get: { attachmentOpenError != nil },
            set: { if !$0 { attachmentOpenError = nil } }
        )) {
            Button("OK", role: .cancel) { attachmentOpenError = nil }
        } message: {
            Text(verbatim: attachmentOpenError ?? "")
        }
        .sheet(item: $selectableResponse) { selection in
            MacMessageTextSelectionView(selection: selection, onCopy: copyText,
                onDone: { selectableResponse = nil })
        }
    }

    private func copyMessage(asMarkdown: Bool = false) {
        copyTask?.cancel()
        copyError = nil
        let selection = MacMessageTextSelection(message: message)
        copyTask = Task { @MainActor in
            do {
                let text = try await selection.markdown()
                try Task.checkCancellation()
                copyText(asMarkdown || message.role != .assistant ? text : MacMarkdownTextParser.plainText(text))
            } catch {
                if !Task.isCancelled { copyError = error.localizedDescription }
            }
        }
    }

    private var searchMatchBackground: some View {
        RoundedRectangle(cornerRadius: 12, style: .continuous)
            .fill(isSearchMatch ? MacDesignColor.warning.opacity(0.18) : Color.clear)
    }

    private var searchMatchBorder: some View {
        RoundedRectangle(cornerRadius: 12, style: .continuous)
            .stroke(isSearchMatch ? MacDesignColor.warning.opacity(0.45) : Color.clear, lineWidth: 1)
            .allowsHitTesting(false)
    }

    private func copyText(_ text: String) {
        NSPasteboard.general.clearContents()
        guard NSPasteboard.general.setString(text, forType: .string) else {
            Logger.shared.log(
                "Pasteboard rejected message copy",
                level: .warn,
                category: "MacChatClipboard",
                metadata: ["message": message.id.uuidString]
            )
            selectableResponse = .init(text: text)
            return
        }
        copyFeedbackTask?.cancel()
        withAnimation(.easeOut(duration: MacDesignTokens.Motion.selection)) {
            copied = true
        }
        Logger.shared.log(
            "Message copied",
            level: .debug,
            category: "MacChatClipboard",
            metadata: ["message": message.id.uuidString, "chars": String(text.count)]
        )
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.8)) }
            catch { return }
            withAnimation(.easeOut(duration: MacDesignTokens.Motion.selection)) {
                copied = false
            }
        }
    }

    private func openAttachmentURI(_ uri: String) {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { attachmentOpenError = MacRemoteHostError.invalidResponse.localizedDescription; return }
        if trimmed.hasPrefix("/api/chat/conversations/"), let url = URL(string: trimmed) { openAttachments([url]) }
        else if let url = URL(string: trimmed), url.scheme != nil { openAttachments([url]) }
        else if trimmed.hasPrefix("file://") {
            var path = String(trimmed.dropFirst("file://".count))
            if path.hasPrefix("localhost/") { path = String(path.dropFirst("localhost".count)) }
            let decoded = path.removingPercentEncoding ?? path
            guard !decoded.isEmpty else { attachmentOpenError = MacRemoteHostError.invalidResponse.localizedDescription; return }
            openAttachments([URL(fileURLWithPath: decoded)])
        } else if trimmed.hasPrefix("/") || trimmed.hasPrefix("~") {
            openAttachments([URL(fileURLWithPath: (trimmed as NSString).expandingTildeInPath)])
        } else { attachmentOpenError = MacRemoteHostError.invalidResponse.localizedDescription }
    }

    private func openAttachments(_ urls: [URL], reveal: Bool = false, openWithDefaultApp: Bool = false) {
        guard !urls.isEmpty else { return }
        attachmentRead?.cancel()
        let reference = message.journalReference
        attachmentRead = Task { @MainActor in
            do {
                if message.role == .user, urls.count == 1, let uri = urls.first?.absoluteString,
                   let projection = message.canonicalPresentation,
                   let part = projection.message.parts.compactMap({ value -> AppleConversationResource.Part? in
                       guard case .attachment(let part) = value, part.uri == uri, AppleConversationResource.isOriginal(part) else { return nil }
                       return part
                   }).first {
                    guard let resourceReader else { throw MacEditedResendError.sourceUnavailable }
                    let file = try await resourceReader.conversationResource(part, conversationID: conversationID, expected: projection.source)
                    try Task.checkCancellation()
                    // Only the verified app-owned copy is previewable here. The
                    // workspace file inspector must still reject remote paths.
                    try await MacQuickLookController.shared.preview(file, mimeType: part.mimeType)
                    return
                }
                let local: Bool
                if urls.contains(where: \.isFileURL), let reference { local = try await MacJournalTextRead.isLocal(reference) }
                else if urls.contains(where: \.isFileURL), message.canonicalMessageID != nil {
                    guard let messageSourceContext else { throw MacApplicationPortError.rejected(String(localized: "The attachment source is not available.")) }
                    local = try messageSourceContext.readLocalSource()
                    guard local else { throw MacApplicationPortError.rejected(String(localized: "The attachment belongs to another Host. Open it from its source.")) }
                } else { local = reference == nil }
                try Task.checkCancellation()
                var files: [URL] = []
                for url in urls {
                    switch MacJournalArtifactDestination.resolve(url.absoluteString, localJournal: local) {
                    case .localFile(let file): files.append(file)
                    case .web(let address): if !reveal { openURL(address) }
                    case nil: throw MacRemoteHostError.invalidResponse
                    }
                }
                if !files.isEmpty {
                    if reveal { NSWorkspace.shared.activateFileViewerSelecting(files) }
                    else if openWithDefaultApp { for file in files { NSWorkspace.shared.open(file) } }
                    else if let first = files.first { openFileReference(.init(url: first, line: nil, column: nil)) }
                }
            } catch { if !Task.isCancelled { attachmentOpenError = error.localizedDescription } }
        }
    }

    private var allowsLocalThumbnailPreview: Bool {
        (message.journalReference != nil || message.canonicalMessageID != nil) ? ((try? messageSourceContext?.readLocalSource()) ?? false) : true
    }

    private func isLocalImageAttachment(at index: Int, url: URL) -> Bool {
        guard url.isFileURL else { return false }
        if ["png", "jpg", "jpeg", "gif", "heic", "webp", "tiff", "bmp"].contains(url.pathExtension.lowercased()) { return true }
        return message.attachmentMetadata?.first(where: { $0.uri == url.absoluteString || $0.uri == url.path })?.mimeType?.lowercased().hasPrefix("image/") == true
    }

    private func attachmentFileButton(index: Int, name: String, url: URL?) -> some View {
        Button { guard let url else { return }; openAttachments([url]) } label: {
            HStack(spacing: 9) {
                Image(systemName: attachmentIconName(at: index)).font(.system(size: 14, weight: .medium)).foregroundStyle(MacDesignColor.brand).frame(width: 22, height: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(.system(size: 12, weight: .semibold)).foregroundStyle(.primary).lineLimit(1)
                    Text(attachmentTypeLabel(at: index, fallbackName: name)).font(.system(size: 12, weight: .medium)).foregroundStyle(.secondary)
                }
                Spacer(minLength: 12)
            }.padding(.horizontal, 11).padding(.vertical, 8).frame(width: 280, alignment: .leading)
        }.buttonStyle(MacActionButtonStyle(contentInsets: .init())).disabled(url == nil)
            .help(String(format: NSLocalizedString("Open attachment %@", comment: "Open a chat attachment"), name))
    }

    private var uncoveredLocalAttachmentURLs: [URL] {
        uncoveredAttachments.compactMap { $0.offset < message.attachmentURLs.count && message.attachmentURLs[$0.offset].isFileURL ? message.attachmentURLs[$0.offset] : nil }
    }
    private var uncoveredAttachments: [(offset: Int, element: String)] {
        Array(message.attachmentNames.enumerated()).filter { entry in
            guard let identity = message.journalReference?.cursor.identity, let ids = message.attachmentPartIDs, entry.offset < ids.count else { return true }
            return !journalAttachmentCoverage.contains(identity: identity, attachmentID: ids[entry.offset])
        }
    }
    private func attachmentIconName(at index: Int) -> String {
        guard index < message.attachmentURLs.count else { return "doc.text" }
        return switch message.attachmentURLs[index].pathExtension.lowercased() {
        case "png", "jpg", "jpeg", "gif", "heic", "webp": "photo"; case "pdf": "doc.richtext"; case "doc", "docx": "doc.text"
        case "xls", "xlsx", "csv": "tablecells"; case "ppt", "pptx": "rectangle.on.rectangle"; default: "doc"
        }
    }
    private func attachmentTypeLabel(at index: Int, fallbackName: String) -> String {
        let name = index < message.attachmentURLs.count ? message.attachmentURLs[index].lastPathComponent : fallbackName
        let ext = URL(fileURLWithPath: name).pathExtension.uppercased()
        let meta = index < message.attachmentURLs.count ? message.attachmentMetadata?.first { $0.uri == message.attachmentURLs[index].absoluteString } : nil
        return [ext.isEmpty ? String(localized: "File") : ext, meta?.mimeType, meta?.operation].compactMap { $0 }.joined(separator: " · ")
    }
}

private struct MacMessageImageThumbnail<Fallback: View>: View {
    let url: URL; let name: String; let allowsLocalPreview: Bool; let onOpen: () -> Void; @ViewBuilder let fallback: () -> Fallback
    @State private var image: NSImage?; @State private var loadFailed = false; @State private var isHovered = false
    @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        Group {
            if let image {
                Button(action: onOpen) {
                    ZStack(alignment: .topTrailing) {
                        Image(nsImage: image).resizable().scaledToFit().frame(maxWidth: 220, maxHeight: 160)
                            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                            .overlay { RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Color.primary.opacity(isHovered ? 0.24 : (colorScheme == .dark ? 0.14 : 0.10)), lineWidth: isHovered ? 1.0 : 0.75) }
                        if isHovered {
                            Image(systemName: "eye").font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.primary).padding(6)
                                .background(.ultraThinMaterial, in: Circle()).overlay { Circle().strokeBorder(Color.primary.opacity(0.14), lineWidth: 0.5) }.padding(6).transition(.opacity)
                        }
                    }
                }.buttonStyle(.plain)
                    .onHover { if !($0 && MacTranscriptScrollActivity.isScrolling), isHovered != $0 { isHovered = $0 } }
                    .help(String(format: NSLocalizedString("Open attachment %@", comment: "Open a chat attachment"), name))
            } else { fallback() }
        }.task(id: url) {
            guard allowsLocalPreview, !loadFailed else { return }
            let targetURL = url
            let loaded: NSImage? = await Task.detached(priority: .utility) {
                let accessed = targetURL.startAccessingSecurityScopedResource()
                defer { if accessed { targetURL.stopAccessingSecurityScopedResource() } }
                if let source = CGImageSourceCreateWithURL(targetURL as CFURL, nil) {
                    let options: [CFString: Any] = [
                        kCGImageSourceCreateThumbnailFromImageAlways: true,
                        kCGImageSourceCreateThumbnailWithTransform: true,
                        kCGImageSourceShouldCacheImmediately: true,
                        kCGImageSourceThumbnailMaxPixelSize: 840,
                    ]
                    if let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) {
                        return NSImage(cgImage: cg, size: NSSize(width: cg.width, height: cg.height))
                    }
                }
                return NSImage(contentsOf: targetURL)
            }.value
            guard !Task.isCancelled else { return }
            if let loaded { image = loaded } else { loadFailed = true }
        }
    }
}

/// Copy, quote and select use the same visible answer. Export still reads the full turn.
struct MacMessageTextSelection: Identifiable {
    let id = UUID()
    private let reference: MacJournalMessageReference?
    private let delivery: MacChatMessage.DeliveryState?
    let fallback: String

    init(text: String) {
        reference = nil
        delivery = nil
        fallback = text
    }

    init(message: MacChatMessage) {
        reference = message.journalReference
        delivery = message.deliveryState
        guard message.role == .assistant, let parts = message.canonicalPresentation?.message.parts else {
            fallback = message.text
            return
        }
        let progress = MacCanonicalPartFlow.progressIDs(parts, delivery: message.deliveryState)
        if progress.isEmpty {
            fallback = message.text
        } else {
            fallback = parts.compactMap { part -> String? in
                guard case .text(let text) = part, text.isDisclosed, !progress.contains(text.partID) else { return nil }
                return text.markdown
            }.joined()
        }
    }

    func markdown() async throws -> String {
        guard let reference else { return fallback }
        return try await MacJournalTextRead.markdown(reference, answerOnly: delivery != .failed && delivery != .cancelled)
    }
}

@MainActor
private struct MacMessageTextSelectionView: View {
    let selection: MacMessageTextSelection; let onCopy: (String) -> Void; let onDone: () -> Void
    @State private var text: String?; @State private var error: String?; @State private var retry = 0
    var body: some View {
        VStack(alignment: .trailing, spacing: 12) {
            Group {
                if let text { MacSelectableResponseText(text: text) }
                else if let error { VStack(spacing: 12) { Text(verbatim: error).textSelection(.enabled); Button("Retry") { retry += 1 } } }
                else { ProgressView() }
            }.frame(minWidth: 560, minHeight: 380)
            HStack {
                Button("Copy") { if let text { onCopy(text) } }.disabled(text == nil)
                Spacer()
                Button("Done", action: onDone).keyboardShortcut(.cancelAction)
            }
        }.padding(20).background(MacDesignColor.canvas).task(id: retry) {
            text = nil; error = nil
            do {
                let value = try await selection.markdown()
                try Task.checkCancellation(); text = value
            } catch { if !Task.isCancelled { self.error = error.localizedDescription } }
        }
    }
}

private struct MacAssistantTraceView: View {
    let traces: [MacAssistantTrace]
    let delivery: MacChatMessage.DeliveryState?
    let answerFollows: Bool

    private var hasVisibleContent: Bool {
        !visibleTraces.isEmpty
    }

    private var visibleTraces: [MacAssistantTrace] {
        MacAssistantArtifactPresentationPolicy.visibleProcessTraces(traces)
    }

    var body: some View {
        Group {
            if hasVisibleContent {
                MacThinkingProcessRow(traces: visibleTraces, delivery: delivery, answerFollows: answerFollows)
                .transaction { transaction in
                    // Trace replacements must never inherit transcript
                    // animation. Disclosure and the breathing light own
                    // their animations independently.
                    if !transaction.disablesAnimations {
                        transaction.animation = nil
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }

}

/// The non-journal canonical path preserves the same typed Part order as the
/// journal path. It never reconstructs order from aggregated text or traces.
private struct MacCanonicalPartFlowView: View {
    let conversationID: String
    let canonical: MacCanonicalConversationProjectionV1.Message
    let delivery: MacChatMessage.DeliveryState?
    private var isStreaming: Bool { delivery == .running }
    let onOpenAttachment: (String) -> Void
    @Environment(\.uiSurfaceContext) private var uiContext
    @State private var presentationOwner = MacJournalPresentationOwner()

    var body: some View {
        let renderableParts = canonical.parts.filter { part in
            if case .tool(let value) = part {
                return !MacToolTraceDisplayPolicy.isProtocolPlumbingTool(value.capabilityID)
            }
            if case .text(let value) = part {
                return MacCanonicalPartFlow.rendersTextPart(value, isStreaming: isStreaming)
            }
            return true
        }
        let answerFollows = AppleMessagePartFlow.answerFollowsActivity(renderableParts, kind: MacCanonicalPartFlow.activityKind)
        let flow = MacCanonicalPartFlow.segments(renderableParts, delivery: delivery)
        VStack(alignment: .leading, spacing: 12) {
            ForEach(flow) { segment in
                if segment.kind == .process {
                    MacJournalProcessView(partIDs: segment.parts.map(\.partID),
                                          summary: .init(canonical: segment.parts, answerFollows: answerFollows), delivery: delivery,
                                          answered: AppleMessagePartFlow.hasWords(renderableParts, kind: MacCanonicalPartFlow.activityKind)) { previewOnly in
                        if previewOnly {
                            let recentTools = segment.parts.filter { MacCanonicalPartFlow.activityKind($0) == .tool }.suffix(5)
                            ForEach(Array(recentTools), id: \.partID) { part in
                                if case .tool(let tool) = part {
                                    MacCompactLiveToolRow(
                                        title: MacExecutionStage.concreteToolHeading(title: tool.title, capabilityID: tool.capabilityID)
                                            .map { AppleToolDisplayName.localizedActionTitle($0, capabilityID: tool.capabilityID) }
                                            ?? MacExecutionStage.from(capabilityID: tool.capabilityID, executionStage: tool.executionStage).runningNarrative,
                                        target: MacExecutionStage.conciseTarget(from: tool.affectedResources.first?.uri),
                                        state: tool.state.rawValue
                                    )
                                }
                            }
                            if let part = segment.parts.last(where: { MacCanonicalPartFlow.activityKind($0) == .reasoning }),
                               case .reasoning(let value) = part,
                               let summary = value.summary, !summary.isEmpty {
                                MacLiveStreamingReasoningText(text: summary, isStreaming: value.state == .running)
                                    .accessibilityIdentifier("chat.canonical.reasoning." + part.partID)
                            }
                        } else {
                            ForEach(segment.parts, id: \.partID) { part in partView(part) }
                        }
                    }
                } else {
                    ForEach(segment.parts, id: \.partID) { part in partView(part) }
                }
            }
        }
        .modifier(MacReplyLeadIn(waiting: isStreaming && !renderableParts.contains { part in
            if case .text(let value) = part { return !value.markdown.isEmpty }
            return true
        }))
        .environment(\.journalPresentationOwner, presentationOwner)
        .modifier(MacMessageReaderPresenter(owner: presentationOwner))
        .onDisappear { presentationOwner.cancel() }
    }

    private func presentation(_ part: MacCanonicalConversationProjectionV1.Part) -> MacChatMessage? {
        try? MacCanonicalConversationRepository.projectMessage(.init(messageID: canonical.messageID,
            role: canonical.role, state: canonical.state, revision: canonical.revision,
            createdAtMs: canonical.createdAtMs, parts: [part]))
    }

    @ViewBuilder private func partView(_ part: MacCanonicalConversationProjectionV1.Part) -> some View {
        switch part {
        case .text(let value):
            if MacCanonicalPartFlow.rendersTextPart(value, isStreaming: isStreaming) {
                MacMarkdownView(
                    markdown: value.markdown,
                    isStreaming: isStreaming && !value.isFinal,
                    animatesAppends: isStreaming && !value.isFinal
                )
                    .accessibilityIdentifier("chat.canonical.text." + value.partID)
            }
        case .reasoning(let value):
            if let summary = value.summary, !summary.isEmpty {
                Text(verbatim: summary).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
                    .accessibilityIdentifier("chat.canonical.reasoning." + value.partID)
            }
        case .uiSurface(let value):
            if value.surface.identity.owner.conversation_id == conversationID,
               value.surface.identity.owner.message_id == canonical.messageID, uiContext != nil {
                MacMessageReferencedSurface(reference: value.surface, summary: value.summary)
                    .environment(\.appleStreamingRevealMode, isStreaming ? .appendOnly : .inactive)
                    .id(value.surface.identity)
            }
        case .attachment(let value):
            Button {
                onOpenAttachment(value.uri)
            } label: {
                Label(value.name, systemImage: "doc")
                    .font(.body).frame(maxWidth: .infinity, alignment: .leading)
            }.buttonStyle(MacActionButtonStyle())
                .help(value.uri)
        default:
            if let projected = presentation(part) {
                traceViews(projected)
            } else {
                Text("history.details.failure", tableName: "Chat").foregroundStyle(.secondary)
            }
        }
    }
    @ViewBuilder private func traceViews(_ projected: MacChatMessage) -> some View {
        ForEach(projected.presentation?.traceItems ?? []) { trace in
            if trace.kind == .thinking {
                Text(verbatim: trace.detail).font(.callout).foregroundStyle(.secondary).textSelection(.enabled)
            } else if trace.kind == .tool {
                MacTraceRow(trace: trace)
            } else {
                MacThinkingPhaseRow(trace: trace, summary: trace.title)
            }
        }
    }
}

nonisolated enum MacCanonicalPartFlow {
    typealias Part = MacCanonicalConversationProjectionV1.Part

    static func activityKind(_ part: Part) -> AppleMessagePartFlowKind? {
        switch part {
        case .text(let value):
            return value.isDisclosed && value.markdown.contains(where: { !$0.isWhitespace }) ? .content : nil
        case .reasoning: return .reasoning
        case .tool(let tool): return MacToolTraceDisplayPolicy.isProtocolPlumbingTool(tool.capabilityID) ? nil : .tool
        default: return nil
        }
    }

    static func progressIDs(_ parts: [Part], delivery: MacChatMessage.DeliveryState?) -> Set<String> {
        guard delivery != .failed, delivery != .cancelled else { return [] }
        return AppleMessagePartFlow.progressIDs(in: parts, id: \.partID, kind: activityKind)
    }

    static func segments(_ parts: [Part], delivery: MacChatMessage.DeliveryState? = nil) -> [AppleMessagePartFlowSegment<Part>] {
        let progress = progressIDs(parts, delivery: delivery)
        return AppleMessagePartFlow.segments(parts, id: \.partID, singleActivityRow: true) { part in
            if progress.contains(part.partID) { return .progress }
            return activityKind(part) ?? .content
        }
    }

    static func rendersTextPart(
        _ value: MacCanonicalConversationProjectionV1.TextPart,
        isStreaming: Bool
    ) -> Bool {
        value.isDisclosed && (!value.markdown.isEmpty || (isStreaming && !value.isFinal))
    }
}

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatView logic in the iOS UI layer.
// - Interfaces:
//   - ChatView
// - APIs:
//   - none
//
import SwiftUI

import UniformTypeIdentifiers
import Combine

/// Unsaved drafts have distinct identities even when both conversation IDs are nil.
nonisolated enum IOSExpertMentionCompletionPolicy {
    static func accepts(owner: UUID?, draftOwner: ConversationComposerDraftStore.Owner,
                        currentOwner: UUID?, currentDraftOwner: ConversationComposerDraftStore.Owner) -> Bool {
        owner == currentOwner && draftOwner == currentDraftOwner
    }
}

nonisolated private struct IOSExpertMentionRejoinRequest: Sendable {
    let agent: IOSPersistentAgent
    let owner: UUID
    let draftOwner: ConversationComposerDraftStore.Owner
    let text: String
    let query: ExpertMentionQuery
}

/// One visible error occurrence; dismissal never changes execution state.
struct ChatErrorPresentation {
    private(set) var occurrenceID: UUID?
    private(set) var conversationID: UUID?
    private(set) var message: String?

    mutating func observe(_ state: ChatProcessingState, conversationID: UUID?) {
        // A duplicate publication must not invalidate the visible close button.
        if case .error(let text) = state, self.conversationID == conversationID, message == text { return }
        self.conversationID = conversationID
        if case .error(let message) = state {
            occurrenceID = UUID()
            self.message = message
        } else {
            occurrenceID = nil
            message = nil
        }
    }

    @discardableResult
    mutating func dismiss(occurrenceID: UUID, conversationID: UUID?) -> Bool {
        guard self.occurrenceID == occurrenceID, self.conversationID == conversationID else { return false }
        self.occurrenceID = nil
        message = nil
        return true
    }

    mutating func clear() {
        occurrenceID = nil
        message = nil
    }
}

/// Submission owns its optimistic turn until the store publishes those IDs.
/// A selection notification is not acknowledgement of persistence.
enum ChatSubmissionPresentationPolicy {
    static func merging(persisted: [ChatMessage], submitted: [ChatMessage]) -> [ChatMessage] {
        let persistedIDs = Set(persisted.map(\.id))
        return persisted + submitted.filter { !persistedIDs.contains($0.id) }
    }

    static func activeAssistant(submitted: UUID?, persisted: [ChatMessage]) -> UUID? {
        submitted ?? persisted.last(where: \.isCanonicalLive)?.id
    }

    static func pendingSubmission(
        _ submitted: [ChatMessage]?, persisted: [ChatMessage], conversationExists: Bool = true
    ) -> [ChatMessage]? {
        guard conversationExists, let submitted else { return nil }
        let persistedIDs = Set(persisted.map(\.id))
        return submitted.allSatisfy { persistedIDs.contains($0.id) } ? nil : submitted
    }
}

extension Publisher {
    /// Only presentation snapshots are batched; canonical events stay lossless.
    /// Fixed windows avoid starving the UI during a continuous stream.
    func coalescingChatFrames() -> AnyPublisher<Output, Failure> {
        collect(.byTime(DispatchQueue.main, .milliseconds(16)))
            .compactMap { $0.last }
            .eraseToAnyPublisher()
    }
}

/// A failed refresh cannot revoke an already confirmed transcript or borrow another owner's history.
struct ChatConversationLoadRecovery {
    struct Failure {
        let conversationID: UUID
        let message: String
    }
    private(set) var confirmedConversationID: UUID?
    private(set) var failure: Failure?

    mutating func didLoad(_ conversationID: UUID) {
        confirmedConversationID = conversationID
        failure = nil
    }

    mutating func retire() {
        confirmedConversationID = nil
        failure = nil
    }

    mutating func didFail(_ conversationID: UUID, message: String,
                         existing: [ChatMessage], submitted: [ChatMessage]) -> [ChatMessage] {
        failure = Failure(conversationID: conversationID, message: message)
        guard confirmedConversationID == conversationID else {
            confirmedConversationID = nil
            return submitted
        }
        return existing
    }
}

// MARK: - Extracted Subviews (Keep ChatView.body & chatMainContent stack frames small in Debug builds)

private struct ChatInspectorPreviewContent: View {
    let url: URL
    let onClose: () -> Void

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Divider()
                ChatAttachmentQuickLook(url: url)
                    .id(url)
                    .background(DesignTokens.backgroundColor)
                    .ignoresSafeArea(.container, edges: .bottom)
            }
            .background(DesignTokens.backgroundColor)
            .navigationTitle(url.lastPathComponent)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: onClose) {
                        Image(systemName: "xmark")
                            .font(.body.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 44, height: 44)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel(L10n.close)
                    .accessibilityIdentifier("chat.inspector.preview.close")
                }
            }
        }
        .inspectorColumnWidth(min: 320, ideal: 380, max: 520)
    }
}

private struct ChatIMSearchSheetView: View {
    @Binding var searchText: String
    let messages: [ChatMessage]
    let onSelectMessage: (UUID) -> Void
    let onClose: () -> Void

    private var trimmedQuery: String {
        searchText.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var matchingMessages: [ChatMessage] {
        guard !trimmedQuery.isEmpty else { return [] }
        return messages.filter { $0.content.localizedStandardContains(trimmedQuery) }
    }

    var body: some View {
        NavigationStack {
            List {
                Group {
                    Text("chat.search.loaded.scope").font(.caption).foregroundStyle(.secondary)
                    if !trimmedQuery.isEmpty && matchingMessages.isEmpty {
                        ContentUnavailableView.search(text: searchText)
                            .listRowBackground(Color.clear)
                            .listRowSeparator(.hidden)
                    } else {
                        ForEach(matchingMessages) { message in
                            Button {
                                onSelectMessage(message.id)
                            } label: {
                                Text(verbatim: message.content)
                                    .font(.body)
                                    .foregroundStyle(DesignTokens.contentColor)
                                    .lineLimit(4)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .listRowBackground(DesignTokens.cardBackgroundColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface()
            .searchable(text: $searchText, prompt: Text("chat.search.loaded.title"))
            .navigationTitle(Text("chat.search.loaded.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.close, action: onClose)
                }
            }
        }
        .toggleStyle(NolaSwitchToggleStyle())
    }
}

private struct ChatRemoteRunRecoveryBannerView: View {
    let remoteSubmissionPending: Bool
    let remoteRunNeedsResume: Bool
    let remoteRunObservationError: String?
    let canCancelRejectedUIQueue: Bool
    let onCancelPendingSubmission: () -> Void
    let onResumeObservedRun: () -> Void
    let onCancelRejectedUIQueue: () -> Void
    let onRetryObservation: () -> Void

    private var summaryText: String {
        if remoteRunNeedsResume {
            return NSLocalizedString("chat.host.resume_existing_run", value: "Resume existing task", comment: "Resume the exact interrupted Host Run")
        }
        if let message = remoteRunObservationError, !message.isEmpty {
            return message
        }
        return NSLocalizedString(
            "chat.host.waiting_submission_confirmation",
            value: "Waiting for the Host to confirm the original submission. You may cancel it without resending.",
            comment: "Pending remote submission status explanation"
        )
    }

    private func recoveryActionButton(_ key: String, value: String, comment: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(NSLocalizedString(key, value: value, comment: comment))
                .font(.caption.weight(.medium))
                .foregroundStyle(DesignTokens.primaryColor)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
    }

    var body: some View {
        HStack(spacing: 8) {
            let isErr = remoteRunObservationError != nil && !remoteRunNeedsResume
            Image(systemName: isErr ? "exclamationmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(isErr ? DesignTokens.dangerColor : DesignTokens.warningColor)
                .accessibilityHidden(true)
            Text(summaryText)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            if remoteSubmissionPending {
                recoveryActionButton("chat.host.cancel_submission", value: "Cancel",
                                     comment: "Cancel without sending a new request", id: "chat.host.cancel_submission", action: onCancelPendingSubmission)
            }
            if remoteRunNeedsResume {
                recoveryActionButton("chat.host.resume_existing_run", value: "Resume",
                                     comment: "Resume the exact interrupted Host Run", id: "chat.host.resume_existing_run", action: onResumeObservedRun)
            } else if remoteRunObservationError != nil {
                if canCancelRejectedUIQueue {
                    recoveryActionButton("a2ui.queue.cancel_rejected", value: "Remove",
                                         comment: "Cancel rejected UI queue action", id: "chat.ui.cancelRejectedQueue", action: onCancelRejectedUIQueue)
                }
                recoveryActionButton("chat.host.retry_observation", value: "Retry",
                                     comment: "Read the existing Host Run without new input", id: "chat.host.retry_observation", action: onRetryObservation)
            }
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, 4)
    }
}

struct ChatSubmissionErrorBanner: View {
    let message: String
    let onDismissPermissionError: (() -> Void)?

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill")
                .font(.system(size: 13))
                .foregroundStyle(DesignTokens.dangerColor)
                .accessibilityHidden(true)
            Text(message)
                .font(.caption)
                .foregroundStyle(.primary.opacity(0.78))
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            if let onDismissPermissionError {
                Button(action: onDismissPermissionError) {
                    Image(systemName: "xmark")
                        .font(.caption)
                        .foregroundStyle(.primary.opacity(0.78))
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close"))
            }
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, 6)
        .accessibilityIdentifier("chat.permission.submission_error")
    }
}

private struct ChatStatusBannersView: View {
    let chatManager: ChatManager
    let currentConversationID: UUID?
    let loadFailure: ChatConversationLoadRecovery.Failure?
    let v2CompactionSummary: String?
    let pendingV2UserQuestion: ChatManager.V2UserQuestionPrompt?
    var pendingHostPermissionRequest: HostAgentPermissionRequest? = nil
    var onReviewPendingPermission: (() -> Void)? = nil
    var onDismissPermissionError: (() -> Void)? = nil
    let hostPermissionSubmissionError: String?
    let remoteSubmissionPending: Bool
    let remoteRunNeedsResume: Bool
    let remoteRunObservationError: String?
    let errorBannerMessage: String?
    let errorBannerOccurrenceID: UUID?
    let modelRecoveryNotice: String?
    let onRetryLoad: (UUID) -> Void
    let onOpenModelTab: () -> Void
    let onRenderErrorRecovery: (String, UUID) -> AnyView

    private var hasInteractiveCard: Bool {
        pendingV2UserQuestion != nil
    }

    private var hasVisibleBanner: Bool {
        if let failure = loadFailure, failure.conversationID == currentConversationID { return true }
        if let summary = v2CompactionSummary, !summary.isEmpty { return true }
        if hasInteractiveCard { return true }
        if pendingHostPermissionRequest != nil { return true }
        if let message = hostPermissionSubmissionError,
           !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return true }
        if remoteSubmissionPending || remoteRunNeedsResume || remoteRunObservationError != nil { return true }
        if let message = errorBannerMessage,
           errorBannerOccurrenceID != nil,
           message != remoteRunObservationError { return true }
        if chatManager.unknownEffectRecovery != nil
            || chatManager.unknownEffectRecoveryError != nil
            || chatManager.unknownEffectRecoveryChecking
            || chatManager.unknownEffectPendingConversationID != nil { return true }
        if let notice = modelRecoveryNotice,
           !notice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return true }
        return false
    }

    @State private var contentHeight: CGFloat? = nil

    var body: some View {
        if hasVisibleBanner {
            let maxAllowed: CGFloat = hasInteractiveCard ? 420 : 240
            ScrollView(.vertical) {
                bannersContent
                    .fixedSize(horizontal: false, vertical: true)
                    .onGeometryChange(for: CGFloat.self) { geometry in
                        min(ceil(geometry.size.height), maxAllowed)
                    } action: { clampedHeight in
                        if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                            DispatchQueue.main.async {
                                if abs((contentHeight ?? -1) - clampedHeight) > 0.5 {
                                    contentHeight = clampedHeight
                                }
                            }
                        }
                    }
            }
            .scrollBounceBehavior(.basedOnSize)
            .frame(maxHeight: min(contentHeight ?? maxAllowed, maxAllowed))
        } else {
            UnknownEffectRecoverySurface(manager: chatManager)
        }
    }

    @ViewBuilder
    private var bannersContent: some View {
        VStack(spacing: 0) {
            if let failure = loadFailure, failure.conversationID == currentConversationID {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.circle.fill").font(.system(size: 13)).foregroundStyle(DesignTokens.dangerColor).accessibilityHidden(true)
                    Text(failure.message.isEmpty ? NSLocalizedString("chat.history.load_failed", comment: "Conversation refresh failed") : failure.message)
                        .font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail)
                    Spacer(minLength: 4)
                    Button(NSLocalizedString("chat.history.retry", comment: "Retry reading conversation")) { onRetryLoad(failure.conversationID) }
                        .font(.caption.weight(.medium)).foregroundStyle(DesignTokens.primaryColor).buttonStyle(.plain)
                }
                .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 6)
                .accessibilityIdentifier("chat.history.load_error")
            }

            if let summary = v2CompactionSummary, !summary.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "info.circle").foregroundStyle(.secondary)
                    Text(summary).font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
                    Button { chatManager.dismissV2CompactionSummary() } label: {
                        Image(systemName: "xmark").font(.caption).foregroundStyle(.secondary).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain).accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close"))
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
                .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4)
                .accessibilityIdentifier("chat.v2.compactionBanner")
            }

            if let questionPrompt = pendingV2UserQuestion {
                IOSV2UserQuestionCard(prompt: questionPrompt) { try await chatManager.respondToV2UserQuestion(requestID: $0, answer: $1) }
                    .id(questionPrompt.requestID).padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4)
            }

            if let pendingPermission = pendingHostPermissionRequest {
                HStack(spacing: 10) {
                    Image(systemName: "hand.raised.fill").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.warningColor).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(NSLocalizedString("chat.permission.sticky_banner.title", value: "Action required — Review permission", comment: "Sticky banner shown above composer when a permission prompt is pending"))
                            .font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                        Text(pendingPermission.toolName).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                    }
                    Spacer(minLength: 6)
                    if let onReviewPendingPermission {
                        Button(action: onReviewPendingPermission) {
                            Text(NSLocalizedString("chat.permission.sticky_banner.review", value: "Review", comment: "Scroll to pending permission prompt"))
                                .font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor).padding(.horizontal, 10).frame(minHeight: 36)
                        }
                        .buttonStyle(.plain).accessibilityIdentifier("chat.permission.sticky_banner.review")
                    }
                }
                .padding(.horizontal, 14).padding(.vertical, 8)
                .background(DesignTokens.warningColor.opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(DesignTokens.warningColor.opacity(0.32), lineWidth: 1))
                .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4)
                .accessibilityIdentifier("chat.permission.sticky_banner")
            }

            if let message = hostPermissionSubmissionError, !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ChatSubmissionErrorBanner(message: message, onDismissPermissionError: onDismissPermissionError)
            }

            if remoteSubmissionPending || remoteRunNeedsResume || remoteRunObservationError != nil {
                ChatRemoteRunRecoveryBannerView(
                    remoteSubmissionPending: remoteSubmissionPending, remoteRunNeedsResume: remoteRunNeedsResume,
                    remoteRunObservationError: remoteRunObservationError, canCancelRejectedUIQueue: chatManager.canCancelRejectedUIQueue,
                    onCancelPendingSubmission: { chatManager.cancelPendingRemoteSubmission() },
                    onResumeObservedRun: { chatManager.resumeObservedRemoteRun() },
                    onCancelRejectedUIQueue: { chatManager.cancelRejectedUIQueue() },
                    onRetryObservation: { chatManager.retryRemoteRunObservation() }
                )
            }

            if let message = errorBannerMessage,
               let occurrenceID = errorBannerOccurrenceID,
               message != remoteRunObservationError {
                onRenderErrorRecovery(message, occurrenceID)
            }

            UnknownEffectRecoverySurface(manager: chatManager)

            if let notice = modelRecoveryNotice, !notice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ChatModelConfigurationBannerView(message: notice, onConfigure: onOpenModelTab)
                    .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
        }
    }
}

private struct ChatModelConfigurationBannerView: View {
    let message: String
    let onConfigure: () -> Void

    var body: some View {
        HStack(alignment: .center, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.caption)
                .foregroundStyle(DesignTokens.warningColor)
            Text(message)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(action: onConfigure) {
                Text(NSLocalizedString("chat.model.configuration.action", value: "Configure", comment: "Open model configuration action"))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(DesignTokens.primaryColor)
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("chat.model.configuration.action")
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, 5)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.model.configuration.notice")
    }
}

// MARK: - Chat View

nonisolated enum ChatHostConnectionPhase: Equatable {
    case notApplicable
    case unconfigured
    case checking
    case connected
    case unavailable
}

// A computed property or Group builds its children on the caller's stack.
// Store only the builder here so SwiftUI evaluates each large subtree in its
// own body update, after the parent's Debug layout temporaries have unwound.
private struct ChatRenderSection<Content: View>: View {
    let content: () -> Content

    var body: some View { content() }
}

// Keep the asynchronous modifier outside the optional panel/progress tuple.
// The device runtime resolves this metadata even when the panel is hidden.
private struct ChatComposerMentions: View {
    let panel: ExpertMentionPanel
    let joining: Bool
    let load: @MainActor () async -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            panel.padding(.bottom, 6)
            if joining {
                ProgressView("experts.mention.joining")
                    .font(.footnote)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .padding(.horizontal, DesignTokens.spacing_md)
        .task { await load() }
    }
}

struct ChatView: View {
    @State private var composerReasoningEfforts: [String] = []
    @State private var composerReasoningPreference = "automatic"
    @State private var composerReasoningError: String?
    @State private var cachedPairedHostIdentity: String? = nil

    @State private var initialHistoryOwner: UUID?
    @State private var initialJournalHeads: [IOSAssistantJournalCursor] = []

    init(readingPositions: ChatReadingPositions? = nil,
         expertHistoryContinuation: IOSExpertHistoryContinuation? = nil,
         history: IOSOpeningHistory? = nil,
         onBack: @escaping () -> Void) {
        self.onBack = onBack
        self.readingPositions = readingPositions
        self.expertHistoryContinuation = expertHistoryContinuation
        _initialJournalHeads = State(initialValue: history?.window.assistantJournalHeads ?? [])
        guard let history else { return }
        let window = history.window
        _initialHistoryOwner = State(initialValue: history.owner)
        _messages = State(initialValue: history.messages)
        _historyBeforeOrdinal = State(initialValue: window.beforeOrdinal)
        _historySequence = State(initialValue: window.eventSequence)
        _hasMoreHistory = State(initialValue: window.hasMore)
        _currentConversationTitle = State(initialValue: IOSConversationTitlePresentationPolicy.displayTitle(
            window.projection.title, conversationID: window.projection.conversationID,
            fallback: L10n.chatConversationDefaultTitle))
        var recovery = ChatConversationLoadRecovery()
        recovery.didLoad(history.owner)
        _conversationLoadRecovery = State(initialValue: recovery)
    }

    var readingPositions: ChatReadingPositions? = nil
    var expertHistoryContinuation: IOSExpertHistoryContinuation? = nil
    // Reading dismiss here repeatedly invalidates the entire destination during
    // a compact navigation transition on iOS 26. Let the path owner pop it.
    private let onBack: () -> Void
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var messages: [ChatMessage] = []
    @State private var taskResultDestination: AppleTaskChildDestination?
    @State private var openingHistory: Task<Void, Never>?
    @State private var conversationLoadRecovery = ChatConversationLoadRecovery()
    @State private var composerDrafts = ConversationComposerDraftStore(repository: FileConversationDraftRepository.application())
    private var inputText: String {
        get { composerDrafts.current.text }
        nonmutating set {
            var draft = composerDrafts.current
            if newValue != draft.text {
                draft.mentions = IOSDraftMentionReconciler.reconcile(
                    mentions: draft.mentions,
                    oldText: draft.text,
                    newText: newValue
                )
                draft.text = newValue
                composerDrafts.current = draft
            }
        }
    }

    private func appendSkillInvocation(_ invocation: String) {
        var draft = composerDrafts.current
        if draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            draft.text = invocation
            draft.mentions = []
        } else {
            let minLength = draft.mentions.map { $0.range.location + $0.range.length }.max() ?? 0
            var base = draft.text
            while base.utf16.count > minLength, let last = base.last, last.isWhitespace || last.isNewline {
                let nextLen = base.utf16.count - last.utf16.count
                if nextLen < minLength { break }
                base.removeLast()
            }
            draft.text = "\(base)\n\(invocation)"
        }
        composerDrafts.current = draft
    }
    @State private var selectedModel: ModelInfo?
    @State private var highlightedCommandID: String?
    @State private var dismissedCommand: String?
    @State private var commandError: String?
    @State private var slashCommandOutput: (title: String, output: String)?
    @State private var expertSourceOwner: AppleConversationSourceOwner = .unavailable
    @State private var isRetryingAssistantMessage = false
    private var expertSelection: Set<String> { Set(composerDrafts.current.mentions.map { $0.expert.agentID }) }
    @State private var mentionCaret: AppleMentionEditor.Caret?
    @State private var editorSelection: NSRange?
    @State private var editorComposing = false
    private var currentMentionQuery: ExpertMentionQuery? {
        guard !editorComposing else { return nil }
        return .atCaret(in: inputText, selection: editorSelection ?? NSRange(location: inputText.utf16.count, length: 0), mentions: composerDrafts.current.mentions)
    }
    @State private var expertRemoteSource: ChatManager.ExpertRoomSource?
    @State private var expertRemoteRoom: IOSConversationRoomAssociation?
    @State private var expertJoinOperations: [String: UUID] = [:]
    private var joiningExpertIDs: Set<String> { Set(expertJoinOperations.keys) }
    @State private var highlightedExpertID: String?
    @State private var dismissedExpertMention: String?
    private struct MentionHistory: Identifiable {
        let parent: String
        let room: String
        let child: AppleExpertChildConversation
        let source: ChatManager.ExpertRoomSource?
        var id: String { child.id }
    }

    private enum ChatActiveSheet: Identifiable {
        case localExpertManagement
        case expertPicker
        case mentionHistory(MentionHistory)
        case inspector(IOSConversationInspectorPane)
        case workTools(WorkToolsPresentation)
        case imSearch
        case context
        case skills
        case moreSettings
        case access(UUID)
        case hostWorkspacePicker(IOSHostWorkspacePickerSheet.Tab)

        var id: String {
            switch self {
            case .localExpertManagement: return "localExpertManagement"
            case .expertPicker: return "expertPicker"
            case .mentionHistory(let selection): return "mentionHistory:\(selection.id)"
            case .inspector(let pane): return "inspector:\(pane.rawValue)"
            case .workTools(let presentation): return "workTools:\(presentation.id.uuidString)"
            case .imSearch: return "imSearch"
            case .context: return "context"
            case .skills: return "skills"
            case .access(let owner): return "access:\(owner)"
            case .moreSettings: return "moreSettings"
            case .hostWorkspacePicker(let tab): return "hostWorkspacePicker:\(tab.rawValue)"
            }
        }
    }

    private enum ChatActiveAlert: Identifiable {
        case expertSourceNotice
        case expertRejoin(IOSExpertMentionRejoinRequest)
        case rename(id: UUID, baseline: String)
        case noModelWarning
        case blockedRun(UUID, String)

        var id: String {
            switch self {
            case .expertSourceNotice: return "expertSourceNotice"
            case .expertRejoin(let request): return "expertRejoin:\(request.agent.id):\(request.owner.uuidString)"
            case .rename(let id, _): return "rename:\(id.uuidString)"
            case .blockedRun(let owner, let run): return "blocked-\(owner)-\(run)"
            case .noModelWarning: return "noModelWarning"
            }
        }

        var title: String {
            switch self {
            case .expertSourceNotice:
                return String(localized: "chat.experts.sourceUnavailable.title")
            case .expertRejoin:
                return String(localized: "experts.mention.rejoin_title")
            case .rename:
                return String(localized: "chat.conversations.rename", defaultValue: "Rename Conversation")
            case .blockedRun: return String(localized: "chat.run.unresolved.title")
            case .noModelWarning:
                return L10n.modelNoAvailableTitle
            }
        }
    }

    @State private var activeSheet: ChatActiveSheet?
    @State private var lastPresentedSheet: ChatActiveSheet?
    @State private var activeAlert: ChatActiveAlert?

    @State private var contextEditorVisible = false
    private var isShowingContextSheet: Bool {
        if case .context = activeSheet { return true }
        return contextEditorVisible
    }

    private var isShowingMoreSettingsSheet: Bool {
        if case .moreSettings = activeSheet { return true }
        return false
    }

    private var mentionProfile: AppleMentionProfileActions {
        var actions = AppleMentionProfileActions()
        actions.description = mentionDescription
        if expertSourceOwner != .unavailable { actions.history = { expert in openMentionHistory(expert) } }
        return actions
    }

    private func mentionDescription(_ expert: AppleMainExpertSelectionEntry) -> String? {
        let association = expertRemoteSource == nil ? expertSubmission?.conversationAssociation : expertRemoteRoom
        guard let association, association.conversationID == container.chatManager.currentConversationId?.uuidString else { return nil }
        return association.room.room.participants.first(where: { member in
            member.id == expert.participantID && member.contextConversationID == expert.contextConversationID && member.agentRevision == expert.agentRevision
        })?.description
    }

    private func openMentionHistory(_ expert: AppleMainExpertSelectionEntry) {
        guard let owner = container.chatManager.currentConversationId else { return }
        let parent = owner.uuidString
        Task { @MainActor in
            do {
                let source = try container.chatManager.expertRoomSource(owner: owner)
                let service = IOSAgentRoomService(runtime: container.applicationRuntime)
                let (room, child) = try await AppleExpertChildConversations.child(for: expert, parentID: parent) { offset in
                    if let source {
                        return try await container.chatManager.scopedExpertHistoryCommand(owner: owner, source: source, command: [
                            "type": .string("child_conversations"), "conversation_id": .string(parent),
                            "limit": .signedInteger(32), "offset": .signedInteger(Int64(offset))])
                    }
                    guard try container.applicationRuntime.conversationSourceOwner(conversationID: parent) == .local else { throw IOSApplicationRuntimeError.invalidResponse }
                    return try await Task.detached { try service.childConversations(conversationID: parent, offset: offset) }.value
                }
                guard container.chatManager.currentConversationId == owner else { return }
                activeSheet = .mentionHistory(.init(parent: parent, room: room, child: child, source: source))
            } catch { if container.chatManager.currentConversationId == owner { expertSendError = error.localizedDescription } }
        }
    }
    @State private var expertDirectory: [IOSPersistentAgent] = []
    @State private var expertDirectoryError: String?
    @State private var expertSubmission: IOSRoomSubmissionWorkspace?
    @State private var expertSendError: String?
    @State private var expertMessageTimes: [UUID: Int64] = [:]
    @StateObject private var agentRoomWorkspace = IOSAgentRoomWorkspace()
    @State private var imSearch = ""
    @State private var searchScrollTargetMessageID: UUID?
    @State private var inspectorPreviewURL: URL?
    @State private var initialGoalObjective = ""
    private struct WorkToolsPresentation: Identifiable {
        let id = UUID()
        let owner: UUID?
    }
    @State private var renameDraft = ""
    private struct ParameterEditorOwner {
        let conversationID: UUID
        let model: ModelInfo
        var baseline: IOSConversationGenerationOverride
    }
    @State private var parameterEditorOwner: ParameterEditorOwner?
    private var pendingAttachments: [ChatAttachmentDraft] {
        get { composerDrafts.current.attachments }
        nonmutating set { composerDrafts.current.attachments = newValue }
    }
    @State private var modelConfigurationMessage: String?

    private var attachmentImportMessage: String? {
        get { composerDrafts.current.notice }
        nonmutating set { composerDrafts.current.notice = newValue }
    }
    private var isImportingAttachments: Bool { composerDrafts.current.importID != nil }
    @State private var attachmentImportTasks: [UUID: Task<Void, Never>] = [:]
    @State private var hybridDeviceToolsEnabled: Bool = false
    @State private var hybridFilesEnabled: Bool = false
    @State private var hybridClipboardEnabled: Bool = false
    @State private var hybridLocationEnabled: Bool = false
    @State private var hybridCalendarEnabled: Bool = false
    @State private var hybridCapabilitySettingsLoaded: Bool = false
    @State private var autoCompactTriggerPercent: Int = ChatManager.autoCompactTriggerPercentDefault
    @State private var conversationResponseStyle: PromptResponseStyle?
    private var selectedResponseStyle: PromptResponseStyle {
        if let conversationResponseStyle { return conversationResponseStyle }
        if container.chatManager.currentConversationId == nil,
           let parameters = composerDrafts.current.configuration?.parameters { return parameters.responseStyle }
        guard let model = selectedModel else { return .casual }
        return (try? container.chatManager.generationParameters(for: model,
            conversationID: container.chatManager.currentConversationId))?.responseStyle ?? .casual
    }

    @State private var processingState: ChatProcessingState = .idle
    @State private var errorPresentation = ChatErrorPresentation()
    @State private var stateObservers = Set<AnyCancellable>()
    @State private var convObserver: AnyCancellable?
    @State private var responseStateObservers: [UUID: AnyCancellable] = [:]
    @State private var responseAssistantIDs: [UUID: UUID] = [:]
    @State private var submittedTurns: [UUID: [ChatMessage]] = [:]
    @State private var activeResponseConversationID: UUID? = nil
    @State private var activeAssistantMessageID: UUID? = nil
    @State private var hostPermissionSubmissionError: String? = nil
    @State private var submittingHostPermissionRequestID: String? = nil
    @State private var remoteRunNeedsResume = false
    @State private var remoteSubmissionPending = false
    @State private var remoteRunObservationError: String?
    @State private var pendingHostPermissionRequest: HostAgentPermissionRequest? = nil
    @State private var pendingHostPermissionConversationID: UUID? = nil
    @State private var pendingV2UserQuestion: ChatManager.V2UserQuestionPrompt? = nil
    @State private var v2CompactionSummary: String? = nil
    @State private var pendingLocalAgentPermissionRequest: IOSAgentPermissionRequest? = nil
    @State private var pendingLocalScopedResourceRequest: IOSAgentPermissionRequest? = nil
    @State private var pendingLocalScopedResourceOwner: UUID?
    @State private var presentedLocalScopedResourceRequest: IOSAgentPermissionRequest? = nil
    @State private var presentedLocalScopedResourceOwner: UUID?
    @State private var showLocalAgentFileImporter: Bool = false
    @State private var deferredScopedResourceImporterTask: Task<Void, Never>?
    @State private var modelConfigurationNotice: String? = nil
    @State private var hostPresentation: (baseURL: URL, name: String?)?
    @State private var hostConnectionPhase: ChatHostConnectionPhase = .notApplicable
    @State private var historyBeforeOrdinal: Int64?
    @State private var hasMoreHistory = false
    @State private var historySequence: UInt64?

    @State private var enableRetrieval: Bool = false
    @State private var permissionMode: IOSPermissionMode = .workspaceAuto
    @State private var failedPermissionMode: IOSPermissionMode? = nil
    @State private var permissionApplicationStatus = "saved"
    @State private var permissionChangeID: UUID?
    @State private var currentConversationTitle: String = L10n.chatConversationDefaultTitle
    @State private var currentSessionMemory: String = ""
    @State private var currentKnowledgePoints: String = ""
    @State private var currentConversationWiki: String = ""
    @State private var currentLongTermMemory: String = ""
    @State private var memoryEditorBaseline: ChatMemoryProfile?
    @State private var currentUserPreferences: String = ""
    @State private var currentMCPServers: [UserMCPServer] = []
    @State private var currentUploadedSkills: [UserUploadedContextItem] = []
    @State private var currentHostUploadedSkills: [UserUploadedContextItem] = []
    @State private var currentHostUploadedDocuments: [UserUploadedContextItem] = []
    @State private var currentHostMCPServers: [UserMCPServer] = []
    @State private var currentHostComputerUseStatus: WebAgentProvider.HostComputerUseStatus?
    @State private var currentHostNativeBrowserStatus: WebAgentProvider.HostNativeBrowserStatus?
    @State private var currentHostExecutionBackends: [WebAgentProvider.HostAgentSettings.ExecutionBackend] = []
    @State private var showsRuntimePickerSheet = false
    @State private var selectedExternalModelID = ""
    @State private var selectedReasoningEffort = ""
    @State private var currentHostSettings: WebAgentProvider.HostAgentSettings?
    @State private var currentHostWorkspaceRoot: String?
    @State private var currentHostWorkspaceIsScratch = false
    @State private var currentHostModelOverride: String?
    @State private var currentExecutionBackend: String = "nola"
    @State private var hostSkillIDsByName: [String: UUID] = [:]
    @State private var hostDocumentIDsByName: [String: UUID] = [:]
    @State private var hostMCPServerIDsByIdentity: [String: UUID] = [:]
    @State private var currentUploadedDocuments: [UserUploadedContextItem] = []
    @State private var currentPromptTemplateID: UUID? = nil
    @State private var currentContextUsage: ConversationContextUsage?
    @State private var hostSkillsFetchTask: Task<Void, Never>?
    @State private var hostSkillsInFlightKey: String?
    @State private var hostSkillsRequestID: UUID?
    @State private var hostSkillsLastSuccessKey: String?
    @State private var hostSkillsLastSuccessAt: Date?
    @State private var hostSkillsLastFailureKey: String?
    @State private var hostSkillsLastFailureAt: Date?
    // UIKit owns the text responder. A delayed SwiftUI focus dismissal from the
    // composer can otherwise dismiss the keyboard of a newly opened edit sheet.
    @State private var composerFocused = false
    private let hostSkillsSuccessCooldownSeconds: TimeInterval = 60
    private let hostSkillsFailureBackoffSeconds: TimeInterval = 30

    private func tr(_ key: String, _ value: String, comment: String) -> String {
        NSLocalizedString(key, value: value, comment: comment)
    }

    @State private var availableModels: [ModelInfo] = []
    @State private var queuedMessages: [AppleQueuedMessageItem] = []
    @State private var isDrainingQueue = false

    private var isEditable: Bool {
        true
    }

    private func loadHybridCapabilitySettings() {
        hybridCapabilitySettingsLoaded = false
        do {
            let settings = try IOSHybridCapabilitySettings.load()
            applyHybridCapabilitySettings(settings)
            DispatchQueue.main.async {
                hybridCapabilitySettingsLoaded = true
            }
        } catch {
            attachmentImportMessage = error.localizedDescription
        }
    }

    private func applyHybridCapabilitySettings(_ settings: IOSHybridCapabilitySettings) {
        hybridDeviceToolsEnabled = settings.deviceToolsEnabled
        hybridFilesEnabled = settings.filesEnabled
        hybridClipboardEnabled = settings.clipboardEnabled
        hybridLocationEnabled = settings.locationEnabled
        hybridCalendarEnabled = settings.calendarEnabled
    }

    private func saveHybridCapabilitySettings() {
        guard hybridCapabilitySettingsLoaded else { return }
        let boundHostURL = selectedModel?.baseURL
            .map(ModelSelectionManager.normalizedWebHostURL) ?? ""
        do {
            try IOSHybridCapabilitySettings(
                boundHostURL: boundHostURL,
                deviceToolsEnabled: hybridDeviceToolsEnabled,
                filesEnabled: hybridFilesEnabled,
                clipboardEnabled: hybridClipboardEnabled,
                locationEnabled: hybridLocationEnabled,
                calendarEnabled: hybridCalendarEnabled
            ).save()
        } catch {
            hybridCapabilitySettingsLoaded = false
            attachmentImportMessage = error.localizedDescription
            if let persisted = try? IOSHybridCapabilitySettings.load() {
                applyHybridCapabilitySettings(persisted)
                DispatchQueue.main.async {
                    hybridCapabilitySettingsLoaded = true
                }
            }
        }
    }

    private var hybridSurfaceActive: Bool {
        hybridDeviceToolsEnabled && (
            hybridFilesEnabled || hybridClipboardEnabled || hybridLocationEnabled || hybridCalendarEnabled
        )
    }

    private var currentModelTint: Color {
        if selectedModel?.isLocal == true {
            return DesignTokens.successColor
        }
        if selectedModel?.isWebBackend == true {
            switch hostConnectionPhase {
            case .connected: return DesignTokens.primaryColor
            case .checking, .unconfigured: return DesignTokens.warningColor
            case .unavailable: return Color(uiColor: .label)
            case .notApplicable: return .secondary
            }
        }
        return DesignTokens.primaryColor
    }

    private var effectiveModelRecoveryNotice: String? {
        if let modelConfigurationNotice,
           !modelConfigurationNotice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return modelConfigurationNotice
        }
        guard selectedModel?.isWebBackend == true, hostConnectionPhase == .unavailable else { return nil }
        return tr(
            "chat.host.connection.unavailable",
            "Cannot connect to the host. Check that Nola is running on your Mac and both devices are on the same network.",
            comment: "Host unavailable recovery notice"
        )
    }

    private var displayedPermissionRequest: HostAgentPermissionRequest? {
        if let pendingHostPermissionRequest,
           HostPermissionPresentationPolicy.shouldPresent(
               pendingConversationID: pendingHostPermissionConversationID,
               currentConversationID: container.chatManager.currentConversationId
           ) {
            return pendingHostPermissionRequest
        }
        guard let request = pendingLocalAgentPermissionRequest else { return nil }
        return request.permissionCard
    }

    private var availablePromptTemplates: [PromptTemplate] {
        guard let service = container.promptTemplates else { return [] }
        let langCode = Locale.current.language.languageCode?.identifier.lowercased() ?? "en"
        let scriptCode = Locale.current.language.script?.identifier
        let regionCode = Locale.current.region?.identifier.uppercased()
        let preferredTag: String
        if langCode == "zh" {
            if scriptCode == "Hant" || (scriptCode == nil && ["TW", "HK", "MO"].contains(regionCode ?? "")) {
                preferredTag = "zh-hant"
            } else {
                preferredTag = "zh-hans"
            }
        } else {
            preferredTag = langCode
        }
        return service.templates.filter { tmpl in
            let lang = (tmpl.language ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if lang.isEmpty { return true }
            if preferredTag.hasPrefix("zh-") {
                return lang == preferredTag
            }
            return lang == preferredTag || lang.hasPrefix(preferredTag + "-")
        }
    }

    private var availableContextDataSources: [URLDataSource] {
        (container.urlFetcher?.sources ?? [])
            .sorted { lhs, rhs in
                if lhs.enabled != rhs.enabled {
                    return lhs.enabled && !rhs.enabled
                }
                return lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
            }
    }

    private var currentModelSourceLabel: String {
        if selectedModel?.isLocal == true {
            return NSLocalizedString("chat.model.local", value: "Local model", comment: "Chat header local model badge")
        }
        if selectedModel?.isWebBackend == true {
            return NSLocalizedString("chat.model.host", value: "Host", comment: "Chat header host model badge")
        }
        return NSLocalizedString("chat.model.cloud", value: "Cloud model", comment: "Chat header cloud model badge")
    }

    private var currentConversationSubtitle: String {
        IOSConversationTitlePresentationPolicy.displayTitle(
            currentConversationTitle,
            conversationID: container.chatManager.currentConversationId?.uuidString,
            fallback: L10n.chatConversationDefaultTitle
        )
    }

    private var currentModelConnectionLabel: String {
        guard let model = selectedModel else {
            return NSLocalizedString("chat.model.unconfigured", value: "Model not configured", comment: "Chat model unconfigured badge")
        }
        if model.isLocal {
            return model.name
        }
        if model.isWebBackend {
            switch hostConnectionPhase {
            case .checking:
                return NSLocalizedString("chat.model.host_checking", value: "Connecting to host", comment: "Checking host badge")
            case .unavailable:
                return NSLocalizedString("chat.model.host_unavailable", value: "Host unavailable", comment: "Unavailable host badge")
            case .unconfigured:
                return NSLocalizedString("chat.model.host_unconfigured", value: "Host not connected", comment: "Unconfigured host badge")
            case .connected, .notApplicable:
                break
            }
            return model.name
        }
        return model.name
    }


    private var conversationSettingsSheet: some View {
        NavigationStack {
            conversationSettingsContent(embeddedInNavigationStack: false)
        }
    }

    private func conversationSettingsContent(embeddedInNavigationStack: Bool) -> some View {
        ChatMoreSettingsSheet(
                selectedModel: parameterEditorOwner?.model ?? selectedModel ?? container.chatManager.getCurrentModel(),
                contextUsage: currentContextUsage,
                hostComputerUseStatus: currentHostComputerUseStatus,
                hostNativeBrowserStatus: currentHostNativeBrowserStatus,
                pairedHostIdentity: cachedPairedHostIdentity,
                conversationGenerationOverride: parameterEditorOwner?.baseline ?? .init(),
                onSaveGenerationOverride: { value in
                    guard let owner = parameterEditorOwner,
                          let store = container.conversationStore as? any ConversationGenerationOverrideStore else {
                        throw IOSApplicationRuntimeError.rejected(
                            NSLocalizedString(
                                "chat.more_settings.select_conversation_first",
                                value: "Select a conversation before editing parameters",
                                comment: "Error when editing parameters without an active conversation"
                            )
                        )
                    }
                    try store.setGenerationOverride(conversationId: owner.conversationID,
                        modelKey: IOSConversationGenerationOverride.modelKey(for: owner.model),
                        override: value, expectedBaseline: owner.baseline)
                    parameterEditorOwner?.baseline = try store.generationOverride(conversationId: owner.conversationID,
                        modelKey: IOSConversationGenerationOverride.modelKey(for: owner.model))
                },
                hybridDeviceToolsEnabled: $hybridDeviceToolsEnabled,
                hybridFilesEnabled: $hybridFilesEnabled,
                hybridClipboardEnabled: $hybridClipboardEnabled,
                hybridLocationEnabled: $hybridLocationEnabled,
                hybridCalendarEnabled: $hybridCalendarEnabled,
                enableRetrieval: $enableRetrieval,
                permissionMode: Binding(
                    get: { permissionMode },
                    set: { mode in
                        applyPermissionMode(mode)
                    }
                ),
                autoCompactTriggerPercent: Binding(
                    get: { autoCompactTriggerPercent },
                    set: { value in
                        var preferences = IOSChatPreferences()
                        preferences.autoCompactTriggerPercent = value
                        do {
                            try preferences.save()
                            autoCompactTriggerPercent = value
                        } catch {
                            attachmentImportMessage = error.localizedDescription
                        }
                    }
                ),
                responseStyle: Binding(
                    get: { conversationResponseStyle },
                    set: { setConversationResponseStyle($0) }
                ),
                onOpenContextSettings: {
                    activeSheet = .context
                },
                onOpenSkillLibrary: {
                    activeSheet = .skills
                },
                onForgetHostPairing: {
                    guard let model = selectedModel,
                          let rawURL = model.baseURL,
                          let url = URL(string: rawURL) else { return }
                    guard ModelSelectionManager.forgetWebHostIdentity(for: url) else {
                        throw IOSApplicationRuntimeError.rejected(String(localized: "model.web_host.error.forget"))
                    }
                    hybridDeviceToolsEnabled = false
                    hybridFilesEnabled = false
                    hybridClipboardEnabled = false
                    hybridLocationEnabled = false
                    hybridCalendarEnabled = false
                    hostSkillsLastSuccessKey = nil
                    hostSkillsLastSuccessAt = nil
                    hostSkillsLastFailureKey = nil
                    hostSkillsLastFailureAt = nil
                    selectChatModel(model)
                    refreshHostSkillsIfNeeded(for: model)
                },
                promptTemplates: availablePromptTemplates,
                selectedPromptTemplateID: currentPromptTemplateID,
                onSelectPromptTemplate: { id in
                    _ = try container.chatManager.updateConversationContext(
                        promptTemplateID: id, dataSourceOverrides: nil,
                        for: container.chatManager.currentConversationId)
                    currentPromptTemplateID = id
                },
                embeddedInNavigationStack: embeddedInNavigationStack,
                contextDestination: {
                    AnyView(contextSheetContent(embeddedInNavigationStack: true))
                },
                skillLibraryDestination: {
                    AnyView(
                        PersonalCapabilitiesLibraryView(hostSkills: currentHostUploadedSkills) { invocation in
                            appendSkillInvocation(invocation)
                            activeSheet = nil
                            composerFocused = true
                        }
                        .environmentObject(container)
                    )
                },
                onDismissSheet: embeddedInNavigationStack ? {
                    activeSheet = nil
                } : nil,
                executionBackendPicker: currentHostExecutionBackends.isEmpty ? nil : AnyView(
                    chatTopBar(showsHistoryToggle: false).executionBackendMenu(fillsRow: true)
                )
            )
            .environmentObject(container)
            .task(id: container.chatManager.currentConversationId) { await refreshContextUsage() }
    }

    private func prepareChatPresentation() {
        do {
            availableModels = try container.applicationRuntime.listModelProfiles()
                .compactMap(ModelSelectionManager.modelInfo(from:))
        } catch {
            availableModels = []
            container.logger.log(.error, "ChatView", "Failed to refresh configured model catalog")
        }
        refreshExpertSourceOwner()
        composerDrafts.select(container.chatManager.currentConversationId)
        loadHybridCapabilitySettings()
        do {
            autoCompactTriggerPercent = try IOSChatPreferences.load().autoCompactTriggerPercent
        } catch {
            attachmentImportMessage = error.localizedDescription
        }
        if container.chatManager.currentConversationId == nil { _ = restoreUnsentConfiguration() }
        else { selectedModel = container.chatManager.getCurrentModel() }

        if container.chatManager.currentConversationId == nil, let model = selectedModel {
            container.chatManager.selectModel(model, persistAsDefault: false)
        }

        container.chatManager.$processingState
            .map { state in (conversationID: container.chatManager.currentConversationId, state: state) }
            .receive(on: DispatchQueue.main)
            .sink { update in
                guard update.conversationID == container.chatManager.currentConversationId,
                      update.state == container.chatManager.processingState else { return }
                processingState = update.state
                errorPresentation.observe(update.state, conversationID: update.conversationID)
            }
            .store(in: &stateObservers)

        container.chatManager.$agentCoreSnapshot
            .receive(on: DispatchQueue.main)
            .sink { _ in
                guard permissionChangeID == nil else { return }
                permissionApplicationStatus = container.chatManager.permissionConfigurationStatus(
                    conversationID: container.chatManager.currentConversationId)
            }
            .store(in: &stateObservers)
        container.chatManager.$remotePermissionConfigurations
            .receive(on: DispatchQueue.main)
            .sink { _ in
                guard permissionChangeID == nil else { return }
                permissionApplicationStatus = container.chatManager.permissionConfigurationStatus(
                    conversationID: container.chatManager.currentConversationId)
            }
            .store(in: &stateObservers)

        container.chatManager.$permissionConfigurationOwner
            .receive(on: DispatchQueue.main)
            .sink { _ in
                guard permissionChangeID == nil else { return }
                permissionApplicationStatus = container.chatManager.permissionConfigurationStatus(
                    conversationID: container.chatManager.currentConversationId)
            }
            .store(in: &stateObservers)

        container.chatManager.$committedAssistantProjection
            .receive(on: DispatchQueue.main)
            .sink { snapshot in
                applyCommittedAssistantProjection(snapshot)
            }
            .store(in: &stateObservers)

        container.chatManager.$committedJournalPresentation
            .receive(on: DispatchQueue.main)
            .sink { update in
                guard let update, container.chatManager.ownsCommittedJournalPresentation(update),
                      let conversationID = container.chatManager.currentConversationId else { return }
                ChatMessageDraftReducer.applyJournalPresentation(update, in: &messages,
                    conversationID: conversationID.uuidString)
            }
            .store(in: &stateObservers)

        container.chatManager.$agentTaskProjection
            .receive(on: DispatchQueue.main)
            .sink { projection in
                guard let conversationID = container.chatManager.currentConversationId,
                      projection == container.chatManager.agentTaskProjection else { return }
                ChatMessageDraftReducer.applyTaskProjection(projection, in: &messages,
                    conversationID: conversationID.uuidString)
            }
            .store(in: &stateObservers)

        container.chatManager.$committedAssistantJournalContent
            .receive(on: DispatchQueue.main)
            .sink { content in
                guard let content, let conversationID = container.chatManager.currentConversationId else { return }
                ChatMessageDraftReducer.applyJournalContent(content, in: &messages,
                    conversationID: conversationID.uuidString)
                ChatMessageDraftReducer.applyTaskProjection(container.chatManager.agentTaskProjection,
                    in: &messages, conversationID: conversationID.uuidString)
            }
            .store(in: &stateObservers)

        container.chatManager.$selectedModelInfo
            .receive(on: DispatchQueue.main)
            .sink { modelInfo in
                if container.chatManager.currentConversationId != nil, let m = modelInfo {
                    selectedModel = m
                }
                refreshHostSkillsIfNeeded(for: modelInfo)
            }
            .store(in: &stateObservers)

        container.chatManager.$modelFallbackNotice
            .receive(on: DispatchQueue.main)
            .removeDuplicates()
            .sink { notice in
                withAnimation(.easeOut(duration: 0.20)) {
                    modelConfigurationNotice = notice
                }
            }
            .store(in: &stateObservers)

        container.chatManager.$pendingHostPermissionRequest
            .receive(on: DispatchQueue.main)
            .sink { request in
                pendingHostPermissionRequest = request
            }
            .store(in: &stateObservers)

        container.chatManager.$pendingV2UserQuestions
            .receive(on: DispatchQueue.main)
            .sink { prompts in
                pendingV2UserQuestion = prompts.first
            }
            .store(in: &stateObservers)

        container.chatManager.$v2CompactionSummary
            .receive(on: DispatchQueue.main)
            .sink { summary in
                v2CompactionSummary = summary
            }
            .store(in: &stateObservers)

        container.chatManager.$submittingHostPermissionRequestID
            .receive(on: DispatchQueue.main)
            .sink { submittingHostPermissionRequestID = $0 }
            .store(in: &stateObservers)

        container.chatManager.$hostPermissionSubmissionError
            .map { (container.chatManager.currentConversationId, $0) }
            .receive(on: DispatchQueue.main)
            .sink { update in
                guard update.0 == container.chatManager.currentConversationId,
                      update.1 == container.chatManager.hostPermissionSubmissionError else { return }
                hostPermissionSubmissionError = update.1
            }
            .store(in: &stateObservers)

        container.chatManager.$remoteRunNeedsResume
            .receive(on: DispatchQueue.main)
            .sink { remoteRunNeedsResume = $0 }
            .store(in: &stateObservers)
        container.chatManager.$remoteSubmissionPending
            .receive(on: RunLoop.main)
            .sink { remoteSubmissionPending = $0 }
            .store(in: &stateObservers)
        container.chatManager.$remoteRunObservationError
            .receive(on: DispatchQueue.main)
            .sink { remoteRunObservationError = $0 }
            .store(in: &stateObservers)

        container.chatManager.$pendingHostPermissionConversationId
            .receive(on: DispatchQueue.main)
            .sink { conversationID in
                pendingHostPermissionConversationID = conversationID
            }
            .store(in: &stateObservers)

        container.chatManager.$localAgentPermissionRequest
            .receive(on: DispatchQueue.main)
            .sink { request in
                guard container.chatManager.localAgentPermissionRequest == request else { return }
                pendingLocalAgentPermissionRequest = request
                // A question can arrive for a newly opened canonical
                // assistant Message before its first journal delta.
                // Read Core's current window so the inline card has
                // the actual live owner, including queued UI actions.
                if request != nil {
                    loadMessages(for: container.chatManager.currentConversationId)
                }
            }
            .store(in: &stateObservers)

        container.chatManager.$localAgentScopedResourceRequest
            .receive(on: DispatchQueue.main)
            .sink { request in
                guard container.chatManager.localAgentScopedResourceRequest == request else { return }
                pendingLocalScopedResourceRequest = request
                pendingLocalScopedResourceOwner = request == nil ? nil : container.chatManager.currentConversationId
                if request != nil {
                    schedulePendingScopedResourceImporterPresentation(delayMilliseconds: 0)
                } else {
                    deferredScopedResourceImporterTask?.cancel()
                    deferredScopedResourceImporterTask = nil
                }
            }
            .store(in: &stateObservers)

        enableRetrieval = container.chatManager.enableRetrieval
        container.chatManager.$enableRetrieval
            .receive(on: DispatchQueue.main)
            .sink { value in
                if enableRetrieval != value {
                    enableRetrieval = value
                }
            }
            .store(in: &stateObservers)

        convObserver = container.chatManager.$currentConversationId
            .removeDuplicates()
            .receive(on: DispatchQueue.main)
            .sink { convId in
                guard convId == container.chatManager.currentConversationId else { return }
                hostPermissionSubmissionError = container.chatManager.hostPermissionSubmissionError
                composerDrafts.select(convId)
                activeResponseConversationID = convId.flatMap { responseAssistantIDs[$0] == nil ? nil : $0 }
                activeAssistantMessageID = convId.flatMap { responseAssistantIDs[$0] }
                let prepared = initialHistoryOwner
                initialHistoryOwner = nil
                if let prepared, prepared == convId, !container.chatManager.processingState.blocksInput {
                    container.chatManager.refreshJournalPresentations(initialJournalHeads)
                } else {
                    openHistory(for: convId)
                }
                initialJournalHeads = []
                currentContextUsage = nil
                loadConversationState(for: convId, opening: true)
            }

    }

    private var hasActiveModalPresentation: Bool {
        activeSheet != nil || activeAlert != nil || inspectorPreviewURL != nil
    }

    private func presentPendingScopedResourceImporterIfReady() {
        guard let request = pendingLocalScopedResourceRequest,
              presentedLocalScopedResourceRequest == nil,
              !showLocalAgentFileImporter,
              !hasActiveModalPresentation else {
            return
        }
        presentedLocalScopedResourceRequest = request
        presentedLocalScopedResourceOwner = pendingLocalScopedResourceOwner ?? container.chatManager.currentConversationId
        showLocalAgentFileImporter = true
    }

    private func schedulePendingScopedResourceImporterPresentation(delayMilliseconds: Int = 350) {
        deferredScopedResourceImporterTask?.cancel()
        guard pendingLocalScopedResourceRequest != nil,
              presentedLocalScopedResourceRequest == nil,
              !showLocalAgentFileImporter,
              !hasActiveModalPresentation else {
            return
        }
        if delayMilliseconds <= 0 {
            presentPendingScopedResourceImporterIfReady()
            return
        }
        deferredScopedResourceImporterTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(delayMilliseconds))
            guard !Task.isCancelled else { return }
            presentPendingScopedResourceImporterIfReady()
        }
    }

    private func resolveScopedResourceImport(_ result: Result<URL, Error>) {
        let url = try? result.get()
        if let request = presentedLocalScopedResourceRequest {
            presentedLocalScopedResourceRequest = nil
            if let owner = presentedLocalScopedResourceOwner {
                container.chatManager.executionForConversation(owner)?
                    .resolveLocalAgentScopedResource(url: url, request: request)
            }
            presentedLocalScopedResourceOwner = nil
            if let pending = pendingLocalScopedResourceRequest, pending != request {
                schedulePendingScopedResourceImporterPresentation(delayMilliseconds: 350)
            }
        }
    }

    private func receiveTaskResultDestination(_ notification: Notification) {
        guard let destination = notification.object as? AppleTaskChildDestination,
              UUID(uuidString: destination.parentConversationID) == container.chatManager.currentConversationId else { return }
        taskResultDestination = destination
    }

    private func receiveConversationRewound(_ notification: Notification) {
        guard let owner = notification.object as? UUID else { return }
        responseStateObservers.removeValue(forKey: owner)?.cancel()
        submittedTurns[owner] = nil
        responseAssistantIDs[owner] = nil
        guard container.chatManager.currentConversationId == owner else { return }
        activeAssistantMessageID = nil
        activeResponseConversationID = nil
        loadMessages(for: owner)
        if let execution = container.chatManager.executionForConversation(owner),
           execution.processingState.blocksInput {
            let userMessageID = (notification.userInfo?["userMessageID"] as? UUID)
                ?? messages.last(where: { $0.role == .user })?.id
                ?? UUID()
            let assistantMessageID = (notification.userInfo?["assistantMessageID"] as? UUID)
                ?? UUID()
            attachResponseStateObserver(
                for: owner,
                execution: execution,
                userMessageID: userMessageID,
                assistantMessageID: assistantMessageID
            )
        }
    }

    private func attachResponseStateObserver(
        for owner: UUID,
        execution: ChatManager,
        userMessageID: UUID,
        assistantMessageID: UUID
    ) {
        responseStateObservers.removeValue(forKey: owner)?.cancel()
        activeResponseConversationID = owner
        activeAssistantMessageID = assistantMessageID
        responseAssistantIDs[owner] = assistantMessageID
        if !messages.contains(where: { $0.id == assistantMessageID }) {
            messages.append(ChatMessage(id: assistantMessageID, role: .assistant, content: "", includeInContext: true))
        }
        submittedTurns[owner] = messages.filter { $0.id == userMessageID || $0.id == assistantMessageID }

        let streamCancellable = observeAssistantDraftStream(execution: execution, assistantId: assistantMessageID, afterUserId: userMessageID)
        let completionCancellable = execution.$processingState
            .dropFirst()
            .filter { !$0.blocksInput }
            .first()
            .receive(on: DispatchQueue.main)
            .sink { _ in
                responseStateObservers.removeValue(forKey: owner)?.cancel()
                if responseAssistantIDs[owner] == assistantMessageID {
                    responseAssistantIDs[owner] = nil
                }
                if activeAssistantMessageID == assistantMessageID {
                    activeAssistantMessageID = nil
                    activeResponseConversationID = nil
                }
                if container.chatManager.currentConversationId == owner {
                    loadMessages(for: owner)
                }
            }
        responseStateObservers[owner] = AnyCancellable {
            streamCancellable.cancel()
            completionCancellable.cancel()
        }
    }

    private func observeAssistantDraftStream(execution: ChatManager, assistantId: UUID, afterUserId: UUID) -> AnyCancellable {
        let reasoningState = Publishers.CombineLatest(execution.$thinking.removeDuplicates(), execution.$thinkingFinished.removeDuplicates())
        let responseState = Publishers.CombineLatest4(
            execution.$currentResponse.removeDuplicates(), reasoningState, execution.$hostToolEvents.removeDuplicates(),
            execution.$agentTraceProjection.removeDuplicates(by: { $0.isVisuallyEquivalent(to: $1) })
        )
        return Publishers.CombineLatest(responseState, execution.$agentTaskProjection.removeDuplicates())
            .coalescingChatFrames()
            .sink { response, tasks in
                let (content, reasoning, events, projection) = response
                updateAssistantDraft(
                    assistantId: assistantId, afterUserId: afterUserId, content: content,
                    thinking: reasoning.0, thinkingFinished: reasoning.1, hostToolEvents: events,
                    traceActivities: projection.activities, tracePhase: projection.phase,
                    taskProjection: tasks.tasks.isEmpty ? nil : tasks
                )
            }
    }

    private func receiveConversationRenamed(_ notification: Notification) {
        guard let renamedID = notification.object as? UUID,
              renamedID == container.chatManager.currentConversationId,
              let nextTitle = notification.userInfo?["title"] as? String else { return }
        currentConversationTitle = IOSConversationTitlePresentationPolicy.displayTitle(
            nextTitle, conversationID: renamedID.uuidString, fallback: L10n.chatConversationDefaultTitle)
    }

    private func renameConversation(_ target: (id: UUID, baseline: String), draft: String) throws {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != target.baseline else { return }
        guard let store = container.conversationStore else {
            throw ChatManagerError.failedToCreateConversation("conversation store unavailable")
        }
        try store.updateConversationTitle(conversationId: target.id, title: trimmed)
        NotificationCenter.default.post(name: .nolaConversationRenamed, object: target.id, userInfo: ["title": trimmed])
    }

    private func confirmRenameConversation(_ target: (id: UUID, baseline: String), draft: String) {
        do {
            try renameConversation(target, draft: draft)
        } catch {
            attachmentImportMessage = error.localizedDescription
        }
    }

    private func recordDraftWriteStatus(_ notification: Notification) {
        guard let repository = notification.userInfo?["repository"] as? UUID,
              repository == composerDrafts.repositoryIdentity,
              let owner = notification.userInfo?["owner"] as? ConversationComposerDraftStore.Owner else { return }
        composerDrafts.recordWriteStatus(owner: owner, detail: notification.userInfo?["detail"] as? String)
    }

    private func headerCircleIcon(_ symbol: String) -> some View {
        ZStack {
            Image(systemName: symbol)
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(DesignTokens.contentColor)
        }
        .frame(width: 40, height: 40)
        .glassSurface(in: Circle(), showShadow: false, borderWidth: 0.5)
        .frame(width: 44, height: 44)
        .contentShape(Circle())
    }

    private var compactConversationHeader: some View {
        HStack(spacing: 10) {
            Button(action: onBack) { headerCircleIcon("chevron.backward") }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(Text("common.back"))
                .accessibilityIdentifier("chat.navigation.back")

            ChatRenderSection { chatTopBar(showsHistoryToggle: false, presentation: .model) }
                .frame(maxWidth: .infinity)

            Menu {
                Button(action: openWorkTools) { Label("work.tools.title", systemImage: "square.grid.2x2") }.accessibilityIdentifier("chat.conversation.details")
                Button { activeSheet = .imSearch } label: { Label(String(localized: "chat.search.loaded.title"), systemImage: "magnifyingglass") }.accessibilityIdentifier("chat.topbar.search")
                Button(action: openConversationAccess) { Label(String(localized: "chat.access.title"), systemImage: "hand.raised") }.accessibilityIdentifier("chat.access.open")
                Divider()
                Button { activeSheet = .inspector(.progress) } label: { Label(String(localized: "inspector.progress", table: "ConversationInspector"), systemImage: "checklist") }.accessibilityIdentifier("chat.inspector.progress")
                Button { activeSheet = .inspector(.resources) } label: { Label(String(localized: "inspector.resources", table: "ConversationInspector"), systemImage: "folder") }.accessibilityIdentifier("chat.inspector.resources")
                Button(action: openExpertPicker) { Label(String(localized: "chat.experts.title"), systemImage: "person.2") }.accessibilityIdentifier("chat.experts.open")
                Divider()
                Button(action: openConversationSettings) {
                    Label(NSLocalizedString("chat.more_settings.title", value: "Conversation Settings", comment: "Conversation settings"), systemImage: "slider.horizontal.3")
                }
                .accessibilityIdentifier("chat.conversation.settings")
            } label: { headerCircleIcon("ellipsis") }
            .buttonStyle(.nolaTactileControl)
            .accessibilityLabel(Text(NSLocalizedString("chat.more_settings.title", value: "Conversation Settings", comment: "Conversation actions")))
            .accessibilityIdentifier("chat.topbar.more")
        }
        .padding(.horizontal, 16).padding(.vertical, 6)
        .background(
            LinearGradient(stops: [
                .init(color: DesignTokens.chatBackgroundColor.opacity(0.94), location: 0),
                .init(color: DesignTokens.chatBackgroundColor.opacity(0.70), location: 0.62),
                .init(color: DesignTokens.chatBackgroundColor.opacity(0), location: 1)
            ], startPoint: .top, endPoint: .bottom)
            .ignoresSafeArea(edges: .top).allowsHitTesting(false)
        )
    }

    private var chatPrimaryContent: some View {
        ChatRenderSection { chatMainContent(showsHistoryToggle: false) }
            .onReceive(NotificationCenter.default.publisher(for: .nolaModelConfigured)) { notification in
                guard let model = notification.object as? ModelInfo,
                      notification.userInfo?["owner"] as? String == (container.chatManager.currentConversationId?.uuidString ?? "unsent") else { return }
                do { availableModels = try ModelSelectionManager.availableModels(using: container.applicationRuntime) }
                catch { attachmentImportMessage = error.localizedDescription; return }
                selectChatModel(model)
            }
            .background { ChatNavigationGestureBridge().frame(width: 0, height: 0) }
            .navigationTitle("")
            .navigationBarTitleDisplayMode(.inline)
            .navigationBarBackButtonHidden(true)
            .toolbar(horizontalSizeClass == .compact ? .hidden : .visible, for: .navigationBar)
            .toolbarBackground(.hidden, for: .navigationBar)
            .task(id: "\(selectedModel?.id ?? ""):\(container.chatManager.currentConversationId?.uuidString ?? String(describing: composerDrafts.selected))") {
                refreshComposerReasoning()
            }
            .onReceive(ModelParametersStore.shared.$lastUpdated) { _ in
                refreshComposerReasoning()
            }
            .task(id: "\(container.chatManager.currentConversationId?.uuidString ?? "")/\(!expertSelection.isEmpty)/\(selectedModel?.id ?? "")") {
                guard !expertSelection.isEmpty, container.chatManager.getCurrentModel()?.isWebBackend == true,
                      expertRemoteSource?.owner != container.chatManager.currentConversationId || expertRemoteSource == nil else { return }
                await reloadExpertDirectory()
            }
            .task(id: selectedModel?.baseURL) {
                guard let rawBaseURL = selectedModel?.baseURL, let url = URL(string: rawBaseURL) else {
                    cachedPairedHostIdentity = nil
                    return
                }
                let identity = await Task.detached(priority: .userInitiated) {
                    ModelSelectionManager.pairedWebHostIdentity(for: url)
                }.value
                guard !Task.isCancelled else { return }
                cachedPairedHostIdentity = identity
            }
            .task(id: container.chatManager.currentConversationId) {
                guard let id = container.chatManager.currentConversationId else { return }
                prepareExpertWorkspace()
                await expertSubmission?.restoreConversation(id.uuidString)
                guard !Task.isCancelled else { return }
                applyExpertHistoryContinuation()
                if let association = expertSubmission?.conversationAssociation {
                    do {
                        try agentRoomWorkspace.open(association.room, container: container)
                        if let store = container.conversationStore {
                            let stored = try await Task.detached(priority: .userInitiated) {
                                try store.getMessages(conversationId: id, limit: 1000)
                            }.value
                            guard !Task.isCancelled, container.chatManager.currentConversationId == id else { return }
                            expertMessageTimes = Dictionary(uniqueKeysWithValues: stored.map {
                                ($0.id, Int64($0.createdAt.timeIntervalSince1970 * 1000))
                            })
                        }
                    } catch { expertSendError = error.localizedDescription }
                }
            }
            .onChange(of: messages.map(\.id)) { _, _ in
                guard expertSubmission?.conversationAssociation != nil || !expertSelection.isEmpty,
                      let id = container.chatManager.currentConversationId,
                      let store = container.conversationStore else { return }
                Task { @MainActor in
                    let times: [UUID: Int64]? = await Task.detached(priority: .utility) {
                        guard let stored = try? store.getMessages(conversationId: id, limit: 1000) else { return nil }
                        return Dictionary(uniqueKeysWithValues: stored.map {
                            ($0.id, Int64($0.createdAt.timeIntervalSince1970 * 1000))
                        })
                    }.value
                    guard container.chatManager.currentConversationId == id, let times else { return }
                    expertMessageTimes = times
                }
            }
            .onChange(of: container.chatManager.currentConversationId) { oldOwner, newOwner in
                let transfersSubmittedDraft = oldOwner == nil && newOwner == activeResponseConversationID
                    && newOwner.flatMap { submittedTurns[$0] } != nil
                if transfersSubmittedDraft, let owner = newOwner {
                    if let source = expertRemoteSource { expertRemoteSource = .init(owner: owner, provider: source.provider, epoch: source.epoch) }
                } else {
                    editorSelection = nil; mentionCaret = nil
                    expertRemoteSource = nil; expertRemoteRoom = nil
                }
                expertJoinOperations = [:]
                if case .expertRejoin = activeAlert {
                    activeAlert = nil
                }
                if case .workTools(let presentation) = activeSheet, presentation.owner != newOwner {
                    activeSheet = nil
                }
                if case .access(let owner) = activeSheet, owner != newOwner { activeSheet = nil }
                if case .expertPicker = activeSheet {
                    activeSheet = nil
                }
                imSearch = ""
                searchScrollTargetMessageID = nil
                inspectorPreviewURL = nil
                refreshExpertSourceOwner()
            }
            .onChange(of: processingState.blocksInput) { _, _ in refreshExpertSourceOwner() }
            .onAppear(perform: prepareChatPresentation)
            .navigationDestination(item: $taskResultDestination) { destination in
                IOSTaskChildResultView(destination: destination)
            }
            .onReceive(NotificationCenter.default.publisher(for: .chatTaskResultRequested), perform: receiveTaskResultDestination)
            .onReceive(NotificationCenter.default.publisher(for: FileConversationDraftRepository.writeStatusChanged),
                       perform: recordDraftWriteStatus)
            .onDisappear {
                composerFocused = false
                composerDrafts.cancelImports()
                for task in attachmentImportTasks.values { task.cancel() }
                attachmentImportTasks.removeAll()
                stateObservers.removeAll()
                convObserver?.cancel()
                openingHistory?.cancel()
                openingHistory = nil
                for observer in responseStateObservers.values { observer.cancel() }
                responseStateObservers.removeAll()
                hostSkillsFetchTask?.cancel()
                hostSkillsFetchTask = nil
                hostSkillsInFlightKey = nil
                hostSkillsRequestID = nil
                deferredScopedResourceImporterTask?.cancel()
                deferredScopedResourceImporterTask = nil
            }
    }

    var body: some View {
        Group {
            ChatRenderSection { chatPrimaryContent }
            .environment(\.expertMentionProfile, mentionProfile)
            .environment(\.iosSourceAllowsMessageEditing, expertSourceOwner == .local)
            .environment(\.iosOpenAttachmentPreview) { url in
                inspectorPreviewURL = url
            }
            .inspector(isPresented: Binding(
                get: { inspectorPreviewURL != nil },
                set: { if !$0 { inspectorPreviewURL = nil } }
            )) {
                if let url = inspectorPreviewURL {
                    ChatInspectorPreviewContent(url: url) {
                        inspectorPreviewURL = nil
                    }
                }
            }
            .onChange(of: enableRetrieval) { _, enabled in
                if container.chatManager.enableRetrieval != enabled {
                    container.chatManager.enableRetrieval = enabled
                }
            }
            .onChange(of: hybridDeviceToolsEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridFilesEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridClipboardEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridLocationEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridCalendarEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: activeSheet?.id) { _, _ in
                if let activeSheet {
                    lastPresentedSheet = activeSheet
                }
            }
            .sheet(item: $activeSheet, onDismiss: handleActiveSheetDismissed) { sheet in
                activeSheetContent(sheet)
            }
            .alert(
                activeAlert?.title ?? "",
                isPresented: Binding(
                    get: { activeAlert != nil },
                    set: { if !$0 { activeAlert = nil } }
                ),
                presenting: activeAlert
            ) { alert in
                switch alert {
                case .expertSourceNotice:
                    Button("experts.manage") { activeSheet = .localExpertManagement }
                    Button("Cancel", role: .cancel) {}
                case .expertRejoin(let request):
                    Button("experts.mention.rejoin_action") { confirmExpertRejoin(request) }
                        .accessibilityIdentifier("experts.mention.rejoin.confirm")
                    Button(L10n.cancel, role: .cancel) {}
                case .rename(let id, let baseline):
                    TextField(String(localized: "chat.conversations.title_field", defaultValue: "Title"), text: $renameDraft)
                    Button(L10n.cancel, role: .cancel) {}
                    Button(L10n.done) {
                        confirmRenameConversation((id: id, baseline: baseline), draft: renameDraft)
                    }
                case .blockedRun(let owner, let run):
                    Button("chat.composer.stop_generation", role: .destructive) { handleBlockedRun(owner, run) }
                    Button(L10n.cancel, role: .cancel) {}
                case .noModelWarning:
                    Button(NSLocalizedString("model.setup.title", value: "Configure model", comment: "Configure model")) {
                        openModelTab()
                    }
                    Button(L10n.cancel, role: .cancel) {}
                }
            } message: { alert in
                switch alert {
                case .expertSourceNotice:
                    Text("chat.experts.sourceUnavailable.detail")
                case .expertRejoin:
                    Text("experts.mention.rejoin_message")
                case .rename:
                    EmptyView()
                case .blockedRun:
                    Text("chat.run.unresolved")
                case .noModelWarning:
                    Text(NSLocalizedString("model.setup.missing", value: "Configure a service, a local model, or a host to start chatting.", comment: "No configured model"))
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: .nolaOpenChatTab)) { _ in }
            .onReceive(NotificationCenter.default.publisher(for: .nolaConversationRenamed), perform: receiveConversationRenamed)
            .onReceive(NotificationCenter.default.publisher(for: .nolaConversationRewound), perform: receiveConversationRewound)
            .onChange(of: hasActiveModalPresentation) { _, isPresenting in
                if isPresenting {
                    deferredScopedResourceImporterTask?.cancel()
                } else {
                    schedulePendingScopedResourceImporterPresentation(delayMilliseconds: 350)
                }
            }
            .fileImporter(
                isPresented: $showLocalAgentFileImporter,
                allowedContentTypes: [.item],
                onCompletion: resolveScopedResourceImport
            )
        }
    }

    private func handleActiveSheetDismissed() {
        guard let dismissed = lastPresentedSheet else { return }
        lastPresentedSheet = nil
        switch dismissed {
        case .inspector:
            initialGoalObjective = ""
        case .imSearch:
            imSearch = ""
        case .workTools, .context, .skills, .access, .moreSettings:
            loadConversationState(for: container.chatManager.currentConversationId)
        case .localExpertManagement, .expertPicker, .mentionHistory, .hostWorkspacePicker:
            break
        }
    }

    @ViewBuilder
    private func activeSheetContent(_ sheet: ChatActiveSheet) -> some View {
        switch sheet {
        case .localExpertManagement:
            IOSAgentRoomsView().toggleStyle(NolaSwitchToggleStyle())
        case .expertPicker:
            expertPickerSheet.toggleStyle(NolaSwitchToggleStyle())
        case .mentionHistory(let selection):
            IOSExpertChildHistory(parentID: selection.parent, roomID: selection.room, child: selection.child, runtime: container.applicationRuntime, remoteSource: selection.source) { request in
                activeSheet = nil
                applyExpertHistoryContinuation(request)
            }
        case .inspector(let pane):
            IOSConversationInspector(pane: pane,
                conversationID: container.chatManager.currentConversationId?.uuidString,
                loadProgress: { try await container.chatManager.loadConversationProgress(conversationID: $0) },
                submitGoalControl: { try await container.chatManager.controlConversationGoal(conversationID: $0, control: $1) },
                discardGoalControl: { try await container.chatManager.discardConversationGoalControl(conversationID: $0) },
                documents: currentUploadedDocuments + currentHostUploadedDocuments,
                processingState: container.chatManager.processingState,
                initialObjective: initialGoalObjective)
            .toggleStyle(NolaSwitchToggleStyle())
        case .workTools(let presentation):
            IOSConversationWorkTools(
                conversationTitle: currentConversationTitle,
                modelLabel: currentModelConnectionLabel,
                hasOwner: presentation.owner != nil,
                onConfirmRename: presentation.owner.map { owner in { draft in
                    try renameConversation((id: owner, baseline: currentConversationSubtitle), draft: draft)
                } },
                destination: { destination in
                    workToolsDestinationView(destination, owner: presentation.owner)
                }
            )
            .toggleStyle(NolaSwitchToggleStyle())
        case .imSearch:
            ChatIMSearchSheetView(
                searchText: $imSearch,
                messages: messages + agentRoomWorkspace.rows.map(\.message),
                onSelectMessage: { messageID in
                    activeSheet = nil
                    imSearch = ""
                    searchScrollTargetMessageID = messageID
                },
                onClose: {
                    activeSheet = nil
                    imSearch = ""
                }
            )
        case .context:
            NavigationStack {
                contextSheetContent(embeddedInNavigationStack: false)
            }
            .toggleStyle(NolaSwitchToggleStyle())
        case .skills:
            NavigationStack {
                PersonalCapabilitiesLibraryView(hostSkills: currentHostUploadedSkills) { invocation in
                    appendSkillInvocation(invocation)
                    activeSheet = nil
                    composerFocused = true
                }
                .environmentObject(container)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button(L10n.close) { activeSheet = nil }
                    }
                }
            }
            .toggleStyle(NolaSwitchToggleStyle())
        case .access(let owner):
            conversationAccessSheet(for: owner)
        case .moreSettings:
            conversationSettingsSheet.toggleStyle(NolaSwitchToggleStyle())
        case .hostWorkspacePicker(let initialTab):
            if let model = selectedModel,
               let connection = model.pairedHostConnection {
                let convID = (container.chatManager.currentConversationId ?? container.chatManager.ensureCurrentConversation())?.uuidString ?? ""
                let hostName = IOSPairedHostRoster.profile(forBaseURL: connection.baseURL.absoluteString)?.displayName
                    ?? currentHostSettings?.host_identity?.effectiveDisplayName
                    ?? connection.baseURL.host
                    ?? connection.baseURL.absoluteString
                IOSHostWorkspacePickerSheet(
                    hostDisplayName: hostName,
                    isHostOnline: hostConnectionPhase == .connected,
                    baseURL: connection.baseURL,
                    token: connection.token,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    conversationId: convID,
                    currentWorkspaceRoot: currentHostWorkspaceRoot ?? currentHostSettings?.effectiveWorkspaceRoot,
                    isScratchWorkspace: currentHostWorkspaceIsScratch,
                    hostModels: currentHostSettings?.model_profiles.filter(\.enabled) ?? [],
                    defaultModelProfileID: currentHostSettings?.defaultModelProfileID,
                    defaultModelID: currentHostSettings?.defaultModelID,
                    currentModelOverride: currentHostModelOverride,
                    initialTab: initialTab,
                    onWorkspaceUpdated: { newPath, isScratch in
                        currentHostWorkspaceRoot = newPath
                        currentHostWorkspaceIsScratch = isScratch
                        IOSPairedHostRoster.updateMetadata(
                            hostID: connection.hostID,
                            baseURLString: connection.baseURL.absoluteString,
                            workspaceRoot: newPath
                        )
                    },
                    onModelUpdated: { _, resolvedOverride in
                        currentHostModelOverride = resolvedOverride
                    }
                )
            }
        }
    }

    private func chatMainContent(showsHistoryToggle: Bool) -> some View {
        let execution = container.chatManager.currentConversationId.flatMap {
            container.chatManager.executionForConversation($0)
        }
        let localPermission = execution?.localAgentPermissionRequest
        let hostPermission = execution?.pendingHostPermissionRequest
        let permissionDecision = execution?.permissionDecisionHandler(
            localRequest: localPermission, hostRequest: hostPermission)
        // Give the transcript its own viewport. Scroll offsets must not also
        // include the header and the changing height of the keyboard dock.
        return VStack(spacing: 0) {
            if horizontalSizeClass == .compact {
                compactConversationHeader
            } else {
                chatTopBar(showsHistoryToggle: showsHistoryToggle)
            }
            if hostConnectionPhase != .connected, let hostName = composerHostName {
                hostWorkspacePillBar(hostName: hostName)
            }
            if let expertSendError {
                VStack(alignment: .leading, spacing: 4) {
                    Text(expertSendError).font(.callout).foregroundStyle(.red)
                    if !composerDrafts.current.mentions.isEmpty {
                        Button(String(localized: "Keep names as plain text")) {
                            composerDrafts.current.mentions = []; self.expertSendError = nil
                        }
                    }
                }.padding(8)
            }
            if let submission = expertSubmission,
               submission.conversationAssociation?.conversationID == container.chatManager.currentConversationId?.uuidString {
                IOSUnifiedExpertConversation(workspace: agentRoomWorkspace, submission: submission,
                    ordinaryMessages: messages, ordinaryMessageTimes: expertMessageTimes, conversationID: container.chatManager.currentConversationId)
                    .environmentObject(container)
            } else if let failure = conversationLoadRecovery.failure,
                      failure.conversationID == container.chatManager.currentConversationId,
                      messages.isEmpty {
                Spacer(minLength: 0)
            } else {
            ChatMessageTimeline(
                conversationID: container.chatManager.currentConversationId,
                messages: messages,
                isHydrating: container.chatManager.currentConversationId != nil
                    && conversationLoadRecovery.confirmedConversationID != container.chatManager.currentConversationId
                    && messages.isEmpty,
                activeAssistantMessageID: activeAssistantMessageID,
                retrievalInProgress: container.chatManager.retrievalInProgress,
                hasModels: !availableModels.isEmpty,
                selectedModel: selectedModel,
                hybridDeviceToolsEnabled: hybridDeviceToolsEnabled,
                hostConnectionPhase: hostConnectionPhase,
                pendingHostPermissionRequest: displayedPermissionRequest,
                onLoadCompactionSource: { request in
                    await loadCompactionSource(request)
                },
                onSuggestion: { suggestion in
                    let previous = inputText
                    let next = ComposerSuggestion.inserting(suggestion, into: previous)
                    let snapshot = AppleMentionEditor.Snapshot(text: previous, mentions: composerDrafts.current.mentions,
                        caret: editorSelection.map(NSMaxRange) ?? previous.utf16.count)
                    inputText = next
                    mentionCaret = .init(location: next.utf16.count, before: next == previous ? nil : snapshot)
                    editorSelection = NSRange(location: next.utf16.count, length: 0)
                    composerFocused = true
                },
                onPrimaryAction: {
                    if selectedModel?.isWebBackend == true, hostConnectionPhase == .unavailable {
                        refreshHostSkillsIfNeeded(for: selectedModel, force: true)
                    } else {
                        openModelTab()
                    }
                },
                onHostPermissionDecision: { requestID, decision in
                    permissionDecision?(requestID, decision)
                },
                readingPositions: readingPositions,
                ownerIsRunning: processingState.blocksInput || isRetryingAssistantMessage,
                hasEarlierHistory: hasMoreHistory && historyBeforeOrdinal != nil,
                onLoadEarlier: loadEarlierHistory,
                onEditAndResend: { input in
                    let sourceOwner = UUID(uuidString: input.sourceConversationID)
                    let target = try await container.chatManager.sendEditedMessage(input)
                    guard container.chatManager.currentConversationId == sourceOwner else { return }
                    if target != sourceOwner { NotificationCenter.default.post(name: .nolaOpenChatTab, object: target) }
                },
                onRetryAssistantMessage: { assistantMessage in
                    retryAssistantMessage(assistantMessage)
                },
                onQuoteMessage: { quotedText in
                    let trimmed = quotedText.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmed.isEmpty else { return }
                    let snippet = trimmed.count > 240 ? String(trimmed.prefix(240)) + "…" : trimmed
                    let blockquote = snippet.split(separator: "\n", omittingEmptySubsequences: false).map { "> \($0)" }.joined(separator: "\n") + "\n\n"
                    let existing = composerDrafts.current.text
                    composerDrafts.current.text = existing.isEmpty ? blockquote : blockquote + existing
                    composerFocused = true
                },
                scrollToMessageID: $searchScrollTargetMessageID
            )
            .environment(\.submittingHostPermissionRequestID, submittingHostPermissionRequestID)
            .environmentObject(container)
            }

            ChatStatusBannersView(
                chatManager: container.chatManager,
                currentConversationID: container.chatManager.currentConversationId,
                loadFailure: conversationLoadRecovery.failure,
                v2CompactionSummary: v2CompactionSummary,
                pendingV2UserQuestion: pendingV2UserQuestion,
                pendingHostPermissionRequest: displayedPermissionRequest,
                onReviewPendingPermission: {
                    if let targetID = activeAssistantMessageID ?? messages.last?.id {
                        searchScrollTargetMessageID = targetID
                    }
                },
                onDismissPermissionError: { [owner = container.chatManager.currentConversationId, message = hostPermissionSubmissionError] in
                    guard owner == container.chatManager.currentConversationId,
                          message == container.chatManager.hostPermissionSubmissionError else { return }
                    hostPermissionSubmissionError = nil
                    container.chatManager.clearHostPermissionSubmissionError()
                },
                hostPermissionSubmissionError: hostPermissionSubmissionError,
                remoteSubmissionPending: remoteSubmissionPending,
                remoteRunNeedsResume: remoteRunNeedsResume,
                remoteRunObservationError: remoteRunObservationError,
                errorBannerMessage: errorPresentation.conversationID == container.chatManager.currentConversationId ? errorPresentation.message : nil,
                errorBannerOccurrenceID: errorPresentation.conversationID == container.chatManager.currentConversationId ? errorPresentation.occurrenceID : nil,
                modelRecoveryNotice: messages.isEmpty ? nil : effectiveModelRecoveryNotice,
                onRetryLoad: { loadMessages(for: $0) },
                onOpenModelTab: openModelTab,
                onRenderErrorRecovery: { message, occurrenceID in
                    AnyView(errorRecoveryBanner(message, occurrenceID: occurrenceID))
                }
            )
            ChatRenderSection { chatInputDock }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(chatBackground.ignoresSafeArea(edges: .bottom))
    }

    private var chatBackground: some View {
        DesignTokens.chatBackgroundColor
    }

    @ViewBuilder
    private func hostWorkspacePillBar(hostName: String) -> some View {
        let isOnline = hostConnectionPhase == .connected
        let isChecking = hostConnectionPhase == .checking || hostConnectionPhase == .unconfigured
        let statusTint: Color = isOnline ? DesignTokens.successColor : (isChecking ? DesignTokens.warningColor : DesignTokens.dangerColor)
        let statusLabel: String = isOnline
            ? NSLocalizedString("model.host.status.online", value: "Online", comment: "Host online status")
            : (isChecking
                ? NSLocalizedString("model.host.status.connecting", value: "Connecting", comment: "Host connecting status")
                : NSLocalizedString("model.host.status.offline", value: "Offline", comment: "Host offline status"))
        HStack(spacing: 6) {
            Circle()
                .fill(statusTint)
                .frame(width: 6, height: 6)
            Text("\(hostName) · \(statusLabel)")
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
                .truncationMode(.tail)
            Spacer(minLength: 4)
            if !isOnline && !isChecking {
                Button(NSLocalizedString("chat.history.retry", comment: "Retry reading conversation")) {
                    refreshHostSkillsIfNeeded(for: selectedModel, force: true)
                }
                .font(.caption.weight(.medium))
                .foregroundStyle(DesignTokens.primaryColor)
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, 5)
        .accessibilityIdentifier("chat.host_status.pill")
    }

    private var composerHostName: String? {
        guard let hostPresentation, selectedModel?.isWebBackend == true,
              selectedModel?.baseURL == hostPresentation.baseURL.absoluteString else { return nil }
        return hostPresentation.name
            ?? currentHostSettings?.host_identity?.effectiveDisplayName
            ?? hostPresentation.baseURL.host
            ?? hostPresentation.baseURL.absoluteString
    }

    private var activeHostModelDisplayName: String? {
        guard let settings = currentHostSettings else { return nil }
        let enabled = settings.model_profiles.filter(\.enabled)
        if let overrideID = currentHostModelOverride?.trimmingCharacters(in: .whitespacesAndNewlines),
           !overrideID.isEmpty {
            if let match = enabled.first(where: { $0.id == overrideID || $0.modelName == overrideID }) {
                return match.displayName
            }
            return overrideID
        }
        return enabled.first(where: { settings.isDefaultModel($0) })?.displayName ?? enabled.first?.displayName
    }

    private var hostComposerToolbar: some View {
        let path = currentHostWorkspaceRoot ?? currentHostSettings?.effectiveWorkspaceRoot ?? ""
        let workspace = path.isEmpty ? String(localized: "chat.host_workspace.default_label")
            : (path.replacingOccurrences(of: "\\", with: "/") as NSString).lastPathComponent
        let model = activeHostModelDisplayName ?? String(localized: "chat.host_workspace.models_section")
        return Group {
            if dynamicTypeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 6) {
                    hostComposerToolbarItems(workspace: workspace, path: path, model: model)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16)
            } else {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        hostComposerToolbarItems(workspace: workspace, path: path, model: model)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 2)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .sheet(isPresented: $showsRuntimePickerSheet) {
            iosRuntimePickerSheet
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
        }
    }

    @ViewBuilder
    private func hostComposerToolbarItems(workspace: String, path: String, model: String) -> some View {
        hostComposerButton(workspace, symbol: "folder", tab: .workspace,
                           identifier: "chat.host_workspace.pill")
            .accessibilityValue(path)
        if horizontalSizeClass != .compact {
            hostComposerButton(model, symbol: "desktopcomputer", tab: .models,
                               identifier: "chat.host_model.pill")
        }
        if !currentHostExecutionBackends.isEmpty {
            runtimeCapsuleButton
        }
    }

    private func externalBackendAccent(_ id: String) -> Color {
        let isDark = colorScheme == .dark
        switch id {
        case "codex":
            return isDark ? Color(red: 45 / 255, green: 212 / 255, blue: 191 / 255) : Color(red: 0.05, green: 0.58, blue: 0.53)
        case "claude_code":
            return isDark ? Color(red: 232 / 255, green: 139 / 255, blue: 104 / 255) : Color(red: 0.79, green: 0.39, blue: 0.26)
        case "antigravity":
            return isDark ? Color(red: 129 / 255, green: 140 / 255, blue: 248 / 255) : Color(red: 0.31, green: 0.27, blue: 0.90)
        case "opencode":
            return isDark ? Color(red: 165 / 255, green: 180 / 255, blue: 252 / 255) : Color(red: 0.39, green: 0.40, blue: 0.95)
        case "dsh":
            return isDark ? Color(red: 96 / 255, green: 165 / 255, blue: 250 / 255) : Color(red: 0.15, green: 0.39, blue: 0.92)
        default:
            return DesignTokens.actionColor
        }
    }

    private var activeExecutionBackendDescriptor: WebAgentProvider.HostAgentSettings.ExecutionBackend? {
        currentHostExecutionBackends.first(where: { $0.id == currentExecutionBackend })
    }

    private var runtimeCapsuleButton: some View {
        let isExternal = currentExecutionBackend != "nola"
        let tone = externalBackendAccent(currentExecutionBackend)
        let activeBackend = activeExecutionBackendDescriptor
        let modelName: String? = {
            guard isExternal else { return nil }
            if !selectedExternalModelID.isEmpty {
                return activeBackend?.models?.first(where: { $0.id == selectedExternalModelID })?.display_name
                    ?? selectedExternalModelID
            }
            if let defId = activeBackend?.default_model_id {
                return activeBackend?.models?.first(where: { $0.id == defId })?.display_name ?? defId
            }
            return nil
        }()
        let titleParts: [String] = [
            activeBackend?.display_name ?? (isExternal ? currentExecutionBackend : "Nola"),
            modelName
        ].compactMap { $0 }.filter { !$0.isEmpty }
        return Button {
            composerFocused = false
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            showsRuntimePickerSheet = true
        } label: {
            HStack(spacing: 5) {
                Circle()
                    .fill(isExternal ? tone : Color.secondary.opacity(0.6))
                    .frame(width: 6, height: 6)
                Text(titleParts.joined(separator: " · "))
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: 136)
                Image(systemName: "chevron.down")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(isExternal ? tone : .primary)
            .padding(.horizontal, 11)
            .padding(.vertical, 6)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier("chat.composer.runtimePill")
    }

    private var iosRuntimePickerSheet: some View {
        IOSRuntimePickerSheetView(
            backends: currentHostExecutionBackends,
            currentExecutionBackend: currentExecutionBackend,
            selectedExternalModelID: $selectedExternalModelID,
            selectedReasoningEffort: $selectedReasoningEffort,
            accentForBackend: externalBackendAccent,
            onSelectBackend: { backendID in
                selectExecutionBackend(backendID, resetOverrides: true)
            },
            onSelectModel: { modelID in
                let trimmed = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
                selectedExternalModelID = trimmed
                currentHostModelOverride = trimmed.isEmpty ? nil : trimmed
                persistRuntimeControlState(
                    modelOverride: trimmed.isEmpty ? nil : trimmed,
                    clearModelOverride: trimmed.isEmpty
                )
            },
            onSelectReasoningEffort: { effort in
                let trimmed = effort.trimmingCharacters(in: .whitespacesAndNewlines)
                selectedReasoningEffort = trimmed
                persistRuntimeControlState(
                    reasoningEffort: trimmed.isEmpty ? nil : trimmed,
                    clearReasoningEffort: trimmed.isEmpty
                )
            },
            onDismiss: { showsRuntimePickerSheet = false }
        )
    }

    private func selectExecutionBackend(_ backendID: String, resetOverrides: Bool) {
        do {
            try container.chatManager.selectExecutionBackendForCurrentConversation(
                backendID,
                availableBackendIDs: Set(currentHostExecutionBackends.filter { $0.availabilityState == .available }.map(\.id))
            )
            currentExecutionBackend = backendID
            if resetOverrides {
                selectedExternalModelID = ""
                selectedReasoningEffort = ""
                currentHostModelOverride = nil
                persistRuntimeControlState(clearModelOverride: true, clearReasoningEffort: true)
            }
        } catch {
            container.logger.log(.error, "ChatView", "Failed to save execution unit", metadata: ["error": error.localizedDescription])
            if resetOverrides { attachmentImportMessage = error.localizedDescription }
        }
    }

    private func persistRuntimeControlState(
        modelOverride: String? = nil,
        clearModelOverride: Bool = false,
        reasoningEffort: String? = nil,
        clearReasoningEffort: Bool = false
    ) {
        let patch = AppleConversationControlPatch(
            modelOverride: modelOverride,
            clearModelOverride: clearModelOverride,
            reasoningEffort: reasoningEffort,
            clearReasoningEffort: clearReasoningEffort
        )
        guard let convID = container.chatManager.currentConversationId?.uuidString, !convID.isEmpty else {
            return
        }
        if let model = selectedModel, let connection = model.pairedHostConnection {
            let (baseURL, token, _) = connection
            let pinnedCert = model.tlsCertificateSHA256
            Task { @MainActor in
                do {
                    let snapshot = try await WebAgentProvider.patchConversationControlState(
                        baseURL: baseURL,
                        token: token,
                        conversationID: convID,
                        patch: patch,
                        pinnedCertificateSHA256: pinnedCert
                    )
                    guard container.chatManager.currentConversationId?.uuidString == convID else { return }
                    let resolvedModel = snapshot.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    let resolvedEffort = snapshot.control.reasoningEffort?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    currentHostModelOverride = resolvedModel.isEmpty ? nil : resolvedModel
                    selectedExternalModelID = resolvedModel
                    selectedReasoningEffort = resolvedEffort
                } catch {
                    container.logger.log(.error, "ChatView", "Failed to persist runtime control state", metadata: ["error": error.localizedDescription])
                    attachmentImportMessage = error.localizedDescription
                }
            }
        } else {
            do {
                _ = try container.applicationRuntime.patchConversationControlState(
                    conversationID: convID,
                    patch: patch
                )
            } catch {
                container.logger.log(.error, "ChatView", "Failed to persist local runtime control state", metadata: ["error": error.localizedDescription])
                attachmentImportMessage = error.localizedDescription
            }
        }
    }

    private func hostComposerButton(_ title: String, symbol: String, tab: IOSHostWorkspacePickerSheet.Tab,
                                    identifier: String) -> some View {
        Button {
            composerFocused = false
            activeSheet = .hostWorkspacePicker(tab)
        } label: {
            HStack(spacing: 5) {
                Image(systemName: symbol).foregroundStyle(.secondary)
                Text(title).lineLimit(dynamicTypeSize.isAccessibilitySize ? 2 : 1)
                    .truncationMode(.middle)
                if tab == .workspace && currentHostWorkspaceIsScratch {
                    Text("model.host.workspace.sandbox").foregroundStyle(DesignTokens.warningColor)
                }
            }
            .font(.caption.weight(.medium))
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier(identifier)
    }

    private func chatTopBar(showsHistoryToggle: Bool, presentation: ChatTopBar.Presentation = .full) -> ChatTopBar {
        ChatTopBar(
            presentation: presentation,
            showsHistoryToggle: showsHistoryToggle,
            showsConversationTitle: false,
            roomTitle: nil,
            onShowRooms: openExpertPicker,
            conversationSubtitle: currentConversationSubtitle,
            modelConnectionLabel: presentation == .model && selectedModel?.isWebBackend == true && hostConnectionPhase == .connected
                ? (activeHostModelDisplayName ?? currentModelConnectionLabel) : currentModelConnectionLabel,
            modelSourceLabel: currentModelSourceLabel,
            modelTint: currentModelTint,
            hostConnectionPhase: hostConnectionPhase,
            selectedModel: selectedModel,
            hybridDeviceToolsEnabled: hybridSurfaceActive,
            availableModels: availableModels,
            executionBackends: selectedModel?.isWebBackend == true ? currentHostExecutionBackends : [],
            selectedExecutionBackendID: currentExecutionBackend,
            executionBackendSelectionEnabled: hostConnectionPhase == .connected,
            onToggleHistory: {},
            onShowAccess: openConversationAccess,
            onShowConversationSettings: {
                openConversationSettings()
            },
            onShowModelPicker: {
                openModelTab()
            },
            onSelectModel: { model in
                selectChatModel(model)
            },
            onSelectExecutionBackend: { backendID in
                selectExecutionBackend(backendID, resetOverrides: false)
            },
            onShowProgress: { activeSheet = .inspector(.progress) },
            onShowResources: { activeSheet = .inspector(.resources) },
            onShowWorkTools: openWorkTools,
            onBack: onBack,
            onSearch: { activeSheet = .imSearch },
            reasoningEfforts: composerReasoningEfforts,
            reasoningPreference: composerReasoningPreference,
            reasoningSelectionEnabled: !processingState.blocksInput,
            onSelectReasoning: selectComposerReasoning,
            onShowHostModels: {
                composerFocused = false
                activeSheet = .hostWorkspacePicker(.models)
            }
        )
    }

    private func openWorkTools() {
        composerFocused = false
        let owner = container.chatManager.currentConversationId ?? container.chatManager.ensureCurrentConversation()
        prepareParameterEditorOwnerIfPossible()
        activeSheet = .workTools(.init(owner: owner))
    }

    private func prepareParameterEditorOwnerIfPossible() {
        if let owner = container.chatManager.currentConversationId,
           let model = selectedModel ?? container.chatManager.getCurrentModel(),
           let store = container.conversationStore as? any ConversationGenerationOverrideStore,
           let baseline = try? store.generationOverride(conversationId: owner, modelKey: IOSConversationGenerationOverride.modelKey(for: model)) {
            parameterEditorOwner = .init(conversationID: owner, model: model, baseline: baseline)
        }
    }

    private func workToolsDestinationView(_ destination: IOSConversationWorkDestination, owner: UUID?) -> AnyView {
        let resolvedOwner = owner ?? container.chatManager.currentConversationId
        switch destination {
        case .progress, .goals, .resources:
            let pane: IOSConversationInspectorPane = destination == .progress ? .progress : (destination == .goals ? .goals : .resources)
            return AnyView(IOSConversationInspector(
                pane: pane,
                conversationID: resolvedOwner?.uuidString,
                loadProgress: { try await container.chatManager.loadConversationProgress(conversationID: $0) },
                submitGoalControl: { try await container.chatManager.controlConversationGoal(conversationID: $0, control: $1) },
                discardGoalControl: { try await container.chatManager.discardConversationGoalControl(conversationID: $0) },
                documents: currentUploadedDocuments + currentHostUploadedDocuments,
                processingState: container.chatManager.processingState,
                initialObjective: initialGoalObjective,
                embeddedInNavigationStack: true
            ))
        case .context:
            return AnyView(contextSheetContent(embeddedInNavigationStack: true))
        case .experts:
            return AnyView(expertPickerContent(embeddedInNavigationStack: true))
        case .execution:
            return AnyView(conversationSettingsContent(embeddedInNavigationStack: true))
        }
    }

    private func contextSheetContent(embeddedInNavigationStack: Bool) -> some View {
        ChatContextSheet(
            displayMode: .context,
            conversationID: container.chatManager.currentConversationId,
            conversationTitle: currentConversationTitle,
            contextUsage: currentContextUsage,
            sessionMemory: $currentSessionMemory,
            knowledgePoints: $currentKnowledgePoints,
            conversationWiki: $currentConversationWiki,
            longTermMemory: $currentLongTermMemory,
            userPreferences: $currentUserPreferences,
            mcpServers: $currentMCPServers,
            uploadedSkills: $currentUploadedSkills,
            hostUploadedSkills: mergedSkillDisplayList(local: [], host: currentHostUploadedSkills),
            hostUploadedDocuments: currentHostUploadedDocuments,
            hostMCPServers: currentHostMCPServers,
            uploadedDocuments: $currentUploadedDocuments,
            documentsReadable: memoryEditorBaseline?.uploadedDocumentsReadable == true,
            accessSheet: {
                if let owner = container.chatManager.currentConversationId { return AnyView(conversationAccessSheet(for: owner)) }
                return AnyView(Text("chat.access.unavailable"))
            },
            onSaveMemoryProfile: {
                guard let expected = memoryEditorBaseline else {
                    throw IOSApplicationRuntimeError.rejected(
                        NSLocalizedString(
                            "chat.context.reload_memory_before_saving",
                            value: "Reload the memory profile before saving",
                            comment: "Error when saving memory profile before baseline loads"
                        )
                    )
                }
                let saved = try await container.chatManager.updateContextMemoryText(
                    sessionMemory: currentSessionMemory,
                    longTermMemory: currentLongTermMemory,
                    userPreferences: currentUserPreferences,
                    expected: expected
                )
                memoryEditorBaseline = saved
                currentLongTermMemory = saved.longTermMemory
                currentUserPreferences = saved.userPreferences
            },
            onSaveUploadedDocuments: { items in
                guard let baseline = memoryEditorBaseline else {
                    throw IOSApplicationRuntimeError.rejected(String(localized: "chat.context.documents.read_error"))
                }
                let saved = try container.chatManager.updateUploadedDocuments(items, expected: baseline)
                memoryEditorBaseline = saved
                return saved.uploadedDocuments
            },
            onSaveConversationKnowledge: { snapshot in
                let conversationId = try container.chatManager.updateConversationKnowledge(
                    knowledgePoints: snapshot.knowledgePoints,
                    wiki: snapshot.wiki,
                    for: snapshot.conversationID
                )
                if conversationId == container.chatManager.currentConversationId {
                    loadConversationState(for: conversationId)
                }
            },
            onCompact: {
                let result = try await container.chatManager.compactConversationContext()
                guard container.chatManager.currentConversationId == result.conversationID else { return result.notice }
                loadMessages(for: result.conversationID)
                loadConversationState(for: result.conversationID)
                return result.notice
            },
            onReload: {
                guard let conversationID = container.chatManager.currentConversationId else {
                    loadConversationState(for: nil, reloadEditor: true)
                    return nil
                }
                guard let service = container.llmClient as? ModelService else {
                    loadConversationState(for: conversationID, reloadEditor: true)
                    return tr("chat.context.auxiliary.refresh_unavailable", "Local state loaded; the current model adapter cannot refresh original auxiliary sources.", comment: "Local state loaded; the current model adapter cannot refresh original auxiliary sources.")
                }
                do {
                    let report = try await service.refreshConversationAuxiliarySources(conversationID: conversationID)
                    guard container.chatManager.currentConversationId == conversationID else { return nil }
                    loadConversationState(for: conversationID, reloadEditor: true)
                    let format = tr("chat.context.auxiliary.refresh_report", "Auxiliary sources: refreshed %d, still unconfirmed %d, other hosts skipped %d, failed %d.", comment: "Auxiliary sources: refreshed %d, still unconfirmed %d, other hosts skipped %d, failed %d.")
                    let result = String(format: format, report.refreshed, report.pending, report.skipped, report.failed)
                    return report.hasMore
                        ? result + " " + tr("chat.context.auxiliary.refresh_more", "More sources remain; reload again for the next batch.", comment: "More sources remain; reload again for the next batch.")
                        : result
                } catch {
                    guard container.chatManager.currentConversationId == conversationID else { return nil }
                    loadConversationState(for: conversationID, reloadEditor: true)
                    throw error
                }
            },
            onDiscard: {
                loadConversationState(for: container.chatManager.currentConversationId, reloadEditor: true)
            },
            onUseSkill: { invocation in
                appendSkillInvocation(invocation)
                activeSheet = nil
                composerFocused = true
            },
            onSearchMemory: { query in
                try await container.chatManager.searchConversationRawMemory(query, limit: 12)
            },
            embeddedInNavigationStack: embeddedInNavigationStack
        )
        .environmentObject(container)
        .task(id: container.chatManager.currentConversationId) { await refreshContextUsage() }
        .onAppear { contextEditorVisible = true }
        .onDisappear { contextEditorVisible = false }
    }

    private func conversationAccessSheet(for owner: UUID) -> some View {
        IOSConversationAccessSheet(owner: owner, runtime: container.applicationRuntime,
                store: container.conversationStore, sources: availableContextDataSources,
                disclosesToCloud: (selectedModel ?? container.chatManager.getCurrentModel())?.isLocal != true,
                remote: (selectedModel ?? container.chatManager.getCurrentModel())?.isWebBackend == true)
    }

    private func openConversationAccess() {
        composerFocused = false
        if let owner = container.chatManager.currentConversationId {
            activeSheet = .access(owner)
        } else if composerDrafts.current.importID == nil {
            guard let owner = container.chatManager.ensureCurrentConversation(selectOnCreate: false) else {
                attachmentImportMessage = String(localized: "chat.access.unavailable")
                return
            }
            do {
                try composerDrafts.bindPending(to: owner)
                container.chatManager.currentConversationId = owner
                activeSheet = .access(owner)
            } catch { attachmentImportMessage = error.localizedDescription }
        } else {
            attachmentImportMessage = String(localized: "chat.access.unavailable")
        }
    }

    private func openConversationSettings() {
        if let id = container.chatManager.currentConversationId, let model = container.chatManager.getCurrentModel() {
            parameterEditorOwner = .init(conversationID: id, model: model,
                baseline: container.chatManager.generationOverride(for: model, conversationID: id))
        } else { parameterEditorOwner = nil }
        activeSheet = .moreSettings
    }

    private func applyPermissionMode(_ mode: IOSPermissionMode) {
        guard permissionChangeID == nil else { return }
        let owner = container.chatManager.currentConversationId
        let previousMode = permissionMode
        let changeID = UUID()
        permissionChangeID = changeID
        permissionMode = mode
        failedPermissionMode = nil
        permissionApplicationStatus = "saving"
        Task { @MainActor in
            defer { if permissionChangeID == changeID { permissionChangeID = nil } }
            do {
                guard IOSPermissionChangeFence.matches(owner: owner, changeID: changeID,
                    selectedOwner: container.chatManager.currentConversationId, currentChangeID: permissionChangeID) else { return }
                try await container.chatManager.setPermissionModeForCurrentConversation(mode)
                guard IOSPermissionChangeFence.matches(owner: owner, changeID: changeID,
                    selectedOwner: container.chatManager.currentConversationId, currentChangeID: permissionChangeID) else { return }
                failedPermissionMode = nil
                permissionApplicationStatus = container.chatManager.permissionConfigurationStatus(conversationID: owner)
            } catch {
                guard IOSPermissionChangeFence.matches(owner: owner, changeID: changeID,
                    selectedOwner: container.chatManager.currentConversationId, currentChangeID: permissionChangeID) else { return }
                permissionMode = previousMode
                failedPermissionMode = mode
                permissionApplicationStatus = "failed"
                attachmentImportMessage = error.localizedDescription
            }
        }
    }

    private var permissionSymbol: String {
        if permissionApplicationStatus == "failed" { return "exclamationmark.shield.fill" }
        switch permissionMode {
        case .workspaceAuto: return "checkmark.shield"
        case .cautious: return "lock.shield"
        case .allowAll: return "exclamationmark.shield.fill"
        }
    }

    private var composerPermissionMenu: some View {
        AppleConversationAccessMenu(
            owner: container.chatManager.currentConversationId?.uuidString ?? "",
            showsToolsets: container.chatManager.getCurrentModel()?.isWebBackend != true,
            toolsetsEnabled: !processingState.blocksInput,
            ensureOwner: { container.chatManager.ensureCurrentConversation()?.uuidString }
        ) {
            if permissionApplicationStatus != "saved" {
                Text(permissionApplicationStatusText)
                    .accessibilityIdentifier("chat.controls.permission.status")
                Divider()
            }
            ForEach(IOSPermissionMode.allCases, id: \.self) { mode in
                Button {
                    applyPermissionMode(mode)
                } label: {
                    if mode == permissionMode {
                        Label(mode.title, systemImage: "checkmark")
                    } else {
                        Text(mode.title)
                    }
                }
            }
            Divider()
            Button {
                openConversationSettings()
            } label: {
                Label(tr("chat.more_settings.title", "More Settings", comment: "More settings sheet title"), systemImage: "slider.horizontal.3")
            }
        } trigger: { name, extra in
            HStack(spacing: 4) {
                Image(systemName: permissionSymbol)
                    .font(.system(size: 17, weight: .medium))
                    .overlay(alignment: .bottomTrailing) {
                        if ["checking", "saving", "pending"].contains(permissionApplicationStatus) {
                            Image(systemName: "clock.fill")
                                .font(.system(size: 10))
                                .background(.background, in: Circle())
                                .offset(x: 4, y: 2)
                        }
                    }
                Text(permissionMode.title)
                    .font(.caption.weight(.medium))
                    .lineLimit(1)
                if let name {
                    Text(verbatim: "·")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.tertiary)
                    Text(name)
                        .font(.caption.weight(.medium))
                        .lineLimit(1)
                        .frame(maxWidth: horizontalSizeClass == .regular ? 140 : 72, alignment: .leading)
                    if extra > 0 {
                        Text("+\(extra)").font(.caption.weight(.semibold)).fixedSize()
                    }
                }
            }
            .foregroundStyle(permissionApplicationStatus == "failed" ? DesignTokens.dangerColor :
                (permissionMode == .allowAll ? Color.orange : DesignTokens.secondaryContentColor))
            .padding(.horizontal, 8)
            .frame(minWidth: 44, minHeight: 36)
            .background(
                Capsule(style: .continuous)
                    .fill(Color.primary.opacity(0.05))
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(tr("chat.more_settings.permission_mode", "Permission mode", comment: "Permission mode picker title") + " · " + permissionMode.title)
        .accessibilityHint(permissionApplicationStatusText)
        .accessibilityIdentifier("chat.controls.permission")
    }

    private var chatInputDock: some View {
        VStack(spacing: 0) {
            if permissionApplicationStatus == "failed" {
                HStack {
                    Text(permissionApplicationStatusText)
                        .font(.caption)
                        .foregroundStyle(DesignTokens.dangerColor)
                    Button {
                        applyPermissionMode(failedPermissionMode ?? permissionMode)
                    } label: {
                        Text(NSLocalizedString("common.retry", value: "Retry", comment: "Retry saving permission mode"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(DesignTokens.primaryColor)
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("chat.controls.permission.retry")
                }
                .padding(.horizontal, 20)
            }
            chatComposer.frame(maxWidth: 780)
        }
        .frame(maxWidth: .infinity)
        .fixedSize(horizontal: false, vertical: true)
    }

    private var permissionApplicationStatusText: String {
        switch permissionApplicationStatus {
        case "saving": tr("chat.permission_state.saving", "Switching permissions…", comment: "Permission configuration save in progress")
        case "checking": tr("chat.permission_state.checking", "Checking task permissions…", comment: "Run owner or policy has not been confirmed")
        case "active": tr("chat.permission_state.active", "Active for the running task", comment: "Confirmed by the exact Run policy receipt")
        case "pending": processingState.blocksInput
            ? tr("chat.permission_state.pending", "Saved; waiting for the running task", comment: "Saved configuration is not yet acknowledged by the Run")
            : tr("chat.permission_state.next_message", "Saved; applies to the next message", comment: "Saved permissions when no task is running")
        case "failed": tr("chat.permission_state.failed", "Save not confirmed. Your selection is retained for retry.", comment: "Permission configuration failed")
        default: tr("chat.permission_state.saved", "Permissions saved", comment: "Committed conversation permissions")
        }
    }

    private func errorRecoveryBanner(_ message: String, occurrenceID: UUID) -> some View {
        let canRetry = messages.contains(where: { $0.role == .user && !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty })
        let alreadyShown = messages.last.map { last in
            last.role == .assistant && ChatResponseStatusPolicy.terminalState(last.metadata) == .failed &&
                message.hasSuffix(ChatResponseStatusPolicy.failedSummary(for: last))
        } ?? false
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 8) {
                if alreadyShown && canRetry {
                    editFailedPromptButton(occurrenceID)
                    Spacer(minLength: 0)
                } else {
                    Image(systemName: "exclamationmark.circle.fill")
                        .font(.system(size: 13))
                        .foregroundStyle(DesignTokens.dangerColor)
                        .padding(.top, 1)
                        .accessibilityHidden(true)
                    Text(message)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                        .truncationMode(.tail)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                Button {
                    dismissChatError(occurrenceID)
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(tr("chat.error.dismiss", "Dismiss", comment: "Dismiss chat error"))
            }
            if canRetry && !alreadyShown {
                editFailedPromptButton(occurrenceID)
            }
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, 6)
        .accessibilityElement(children: .contain)
    }

    private func editFailedPromptButton(_ occurrenceID: UUID) -> some View {
        Button {
            restoreLastPromptForEditing(occurrenceID)
        } label: {
            Text(tr("chat.error.edit_retry", "Edit and try again", comment: "Edit failed prompt action"))
                .font(.caption.weight(.medium))
                .foregroundStyle(DesignTokens.primaryColor)
                .frame(minWidth: 44, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func restoreLastPromptForEditing(_ occurrenceID: UUID) {
        guard dismissChatError(occurrenceID) else { return }
        if let lastPrompt = messages.last(where: { $0.role == .user })?.content,
           !lastPrompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            inputText = lastPrompt
            composerFocused = true
        }
    }

    @discardableResult
    private func dismissChatError(_ occurrenceID: UUID) -> Bool {
        let dismissed = errorPresentation.dismiss(occurrenceID: occurrenceID, conversationID: container.chatManager.currentConversationId)
        if dismissed {
            container.chatManager.dismissErrorRecovery()
        }
        return dismissed
    }


    private var chatComposer: some View {
        VStack(alignment: .leading, spacing: 0) {
            IOSPendingEditAction(owner: container.chatManager.currentConversationId, ownerIsRunning: processingState.blocksInput)
            if container.chatManager.currentConversationId == nil, !messages.isEmpty, let modelConfigurationMessage {
                Button(action: openModelTab) {
                    Text(modelConfigurationMessage)
                        .font(.callout)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .foregroundStyle(DesignTokens.primaryColor)
                .padding(.horizontal, DesignTokens.spacing_lg)
                .accessibilityIdentifier("chat.configureModel")
            }
            if let composerReasoningError { Text(composerReasoningError).font(.footnote).foregroundStyle(.red).padding(.horizontal) }
            if let commandError { Text(commandError).font(.callout).foregroundStyle(.red).padding(.horizontal) }
            if let slashResult = slashCommandOutput {
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(slashResult.title)
                            .font(.callout.monospaced().weight(.semibold))
                        Spacer()
                        Button {
                            slashCommandOutput = nil
                        } label: {
                            Image(systemName: "xmark")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                    }
                    ScrollView {
                        Text(slashResult.output)
                            .font(.callout)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxHeight: 180)
                }
                .padding(12)
                .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .padding(.horizontal)
            }
            if commandsVisible {
                ExpertMentionPanel(candidates: ComposerCommand.candidates(inputText).map {
                    ExpertMentionCandidate(id: $0.rawValue, name: "/" + $0.rawValue, detail: $0.title)
                }, highlightedID: highlightedCommandID ?? ComposerCommand.candidates(inputText).first?.rawValue,
                error: nil, select: completeCommand, accessibilityTitle: "composer.command.help", identifierPrefix: "chat.command.", showsAvatar: false)
                .padding(.horizontal, DesignTokens.spacing_md)
                .padding(.bottom, 6)
            }
            if expertMentionsVisible {
                let candidates = expertMentionCandidates
                ChatComposerMentions(
                    panel: ExpertMentionPanel(
                        candidates: candidates,
                        highlightedID: highlightedExpertID ?? candidates.first?.id,
                        error: canBrowseExpertDirectory ? expertDirectoryError : String(localized: "chat.experts.sourceUnavailable.detail"),
                        select: selectExpertMention
                    ),
                    joining: !joiningExpertIDs.isEmpty
                ) {
                    guard requireLocalExpertOwner() else { return }
                    await reloadExpertDirectory()
                }
            }
            if composerHostName != nil {
                hostComposerToolbar
            }
            if !queuedMessages.isEmpty {
                iosQueuedMessagesTray
                    .transition(.asymmetric(
                        insertion: .move(edge: .bottom).combined(with: .opacity),
                        removal: .opacity
                    ))
            }
            composerEditor
        }
        .animation(.spring(response: 0.28, dampingFraction: 0.86), value: queuedMessages)
        .task(id: container.chatManager.currentConversationId) {
            guard let conversationID = container.chatManager.currentConversationId else {
                queuedMessages = []
                return
            }
            let conversationKey = conversationID.uuidString.lowercased()
            let loaded = await Task.detached(priority: .utility) {
                (try? IOSApplicationRuntime.shared?.conversationRuntimeSnapshot(conversationID: conversationKey))?.queuedMessages ?? []
            }.value
            guard !Task.isCancelled, container.chatManager.currentConversationId == conversationID else { return }
            queuedMessages = loaded
        }
        .onChange(of: processingState.blocksInput) { wasBlocking, nowBlocking in
            guard wasBlocking && !nowBlocking && !queuedMessages.isEmpty else { return }
            Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(80))
                guard !processingState.blocksInput else { return }
                drainNextQueuedMessage()
            }
        }
    }

    private var iosQueuedMessagesTray: some View {
        let shape = RoundedRectangle(cornerRadius: 12, style: .continuous)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Image(systemName: "clock")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text(verbatim: AppleQueueCopy.queuedHeader(count: queuedMessages.count))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)
            }
            ForEach(Array(queuedMessages.enumerated()), id: \.element.id) { index, item in
                HStack(spacing: 8) {
                    Text(verbatim: "\(index + 1)")
                        .font(.caption2.weight(.semibold).monospacedDigit())
                        .foregroundStyle(.secondary)
                        .frame(width: 18, height: 18)
                        .background(Color.primary.opacity(0.06), in: Circle())

                    Text(item.content)
                        .font(.footnote)
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .frame(maxWidth: .infinity, alignment: .leading)

                    Button {
                        steerQueuedMessage(item)
                    } label: {
                        HStack(spacing: 3) {
                            Image(systemName: "bolt.fill")
                                .font(.caption2.weight(.semibold))
                            Text(verbatim: AppleQueueCopy.steerNow)
                                .font(.caption.weight(.medium))
                        }
                        .foregroundStyle(DesignTokens.primaryColor)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(
                            DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.18 : 0.11),
                            in: Capsule()
                        )
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("chat.queue.steer.\(item.id)")

                    Button {
                        removeQueuedMessage(item)
                    } label: {
                        Image(systemName: "xmark")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 24, height: 24)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(AppleQueueCopy.queueRemove)
                    .accessibilityIdentifier("chat.queue.remove.\(item.id)")
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(
                    Color.primary.opacity(colorScheme == .dark ? 0.06 : 0.035),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 9)
        .glassSurface(in: shape, strong: false, borderColor: DesignTokens.hairlineBorderColor(for: colorScheme), borderWidth: 0.75, interactive: false)
        .padding(.horizontal, 12)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.composer.queued-tray")
    }

    private func enqueueCurrentDraft() {
        let trimmed = inputText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty,
              let conversationID = container.chatManager.currentConversationId else { return }
        let conversationKey = conversationID.uuidString.lowercased()
        inputText = ""
        Task.detached(priority: .userInitiated) {
            let response = try? IOSApplicationRuntime.shared?.enqueueConversationMessage(
                conversationID: conversationKey,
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
        guard let conversationID = container.chatManager.currentConversationId else { return }
        let conversationKey = conversationID.uuidString.lowercased()
        let wasRunning = processingState.blocksInput
        NolaHaptics.selection()
        Task.detached(priority: .userInitiated) {
            let response = try? IOSApplicationRuntime.shared?.steerQueuedMessageNow(
                conversationID: conversationKey,
                itemID: item.id
            )
            await MainActor.run {
                if let response {
                    withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                        queuedMessages = response.queuedMessages
                    }
                }
                if wasRunning {
                    stopGeneration()
                    Task { @MainActor in
                        for _ in 0..<40 {
                            if !processingState.blocksInput { break }
                            try? await Task.sleep(for: .milliseconds(50))
                        }
                        if !processingState.blocksInput && !queuedMessages.isEmpty {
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
        guard let conversationID = container.chatManager.currentConversationId else { return }
        let conversationKey = conversationID.uuidString.lowercased()
        let shouldRestore = inputText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        Task.detached(priority: .userInitiated) {
            let response = try? IOSApplicationRuntime.shared?.removeQueuedMessage(
                conversationID: conversationKey,
                itemID: item.id
            )
            await MainActor.run {
                if let response {
                    withAnimation(.spring(response: 0.28, dampingFraction: 0.86)) {
                        queuedMessages = response.queuedMessages
                    }
                }
                if shouldRestore {
                    inputText = item.content
                }
            }
        }
    }

    private func drainNextQueuedMessage() {
        guard !isDrainingQueue,
              !queuedMessages.isEmpty,
              let conversationID = container.chatManager.currentConversationId else { return }
        let conversationKey = conversationID.uuidString.lowercased()
        isDrainingQueue = true
        Task.detached(priority: .userInitiated) {
            let response = try? IOSApplicationRuntime.shared?.popNextQueuedMessage(conversationID: conversationKey)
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
                inputText = nextItem.content
                Task { @MainActor in
                    await Task.yield()
                    sendMessage()
                }
            }
        }
    }

    private var composerEditor: some View {
        let hostName = composerHostName
        return ChatComposer(
            inputText: Binding(get: { inputText }, set: { inputText = $0 }),
            attachments: pendingAttachments,
            attachmentMessage: composerDrafts.persistenceError ?? attachmentImportMessage,
            isImportingAttachments: isImportingAttachments,
            isEditable: isEditable,
            isGenerating: processingState.blocksInput && ComposerCommand.parse(inputText)?.command == nil,
            focus: $composerFocused,
            onBeginAttachFiles: beginAttachmentImport,
            onRemoveAttachment: { id in
                pendingAttachments.removeAll { $0.id == id }
                if pendingAttachments.isEmpty {
                    attachmentImportMessage = nil
                }
            },
            onSend: { sendMessage() },
            onStop: stopGeneration,
            onQueueMessage: { enqueueCurrentDraft() },
            mentionsVisible: commandsVisible || expertMentionsVisible,
            mentionCommand: handleComposerKey,
            mentionEditor: .init(mentions: composerDrafts.current.mentions, caretRequest: mentionCaret,
                selectionChanged: { range, marked in editorSelection = range; editorComposing = marked },
                applyEdit: { old, range, replacement in
                    guard old.utf16.elementsEqual(inputText.utf16) else { return false }
                    var draft = composerDrafts.current
                    draft.mentions = AppleDraftMention.replacing(draft.mentions, range: range, with: replacement)
                    draft.text = (old as NSString).replacingCharacters(in: range, with: replacement)
                    composerDrafts.current = draft
                    return true
                }, restore: { value, mentions in
                    var draft = composerDrafts.current
                    draft.text = value; draft.mentions = mentions
                    composerDrafts.current = draft
                }, pasted: { dismissedExpertMention = $0 }),
            draftOwner: composerDrafts.selected,
            placeholderText: hostName.map {
                String(format: NSLocalizedString("chat.composer.placeholder_host", value: "Message %@…",
                    comment: "Composer placeholder when connected to a remote host"), $0)
            },
            accessControl: ChatRenderSection { composerPermissionMenu }
        )
        .id(composerDrafts.selected)
        .onChange(of: inputText) { _, _ in highlightedCommandID = nil; dismissedCommand = nil; commandError = nil; highlightedExpertID = nil; if dismissedExpertMention != inputText { dismissedExpertMention = nil } }
    }

    private func refreshComposerReasoning() {
        composerReasoningEfforts = []
        composerReasoningError = nil
        composerReasoningPreference = "automatic"
        guard let model = selectedModel, !model.isLocal, !model.isWebBackend else { return }
        do {
            let snapshot = try ModelParametersStore.shared.parameterSnapshot(for: model.id)
            composerReasoningEfforts = try ModelParametersStore.shared.reasoningEfforts(for: snapshot)
            let parameters = container.chatManager.currentConversationId == nil
                ? composerDrafts.current.configuration?.parameters ?? snapshot.parameters
                : try container.chatManager.generationParameters(for: model, conversationID: container.chatManager.currentConversationId)
            composerReasoningPreference = parameters.effectiveReasoningDisplayPreference
        } catch { composerReasoningError = error.localizedDescription }
    }

    private func selectComposerReasoning(_ preference: String) {
        guard let model = selectedModel, !processingState.blocksInput else { return }
        do {
            let snapshot = try ModelParametersStore.shared.parameterSnapshot(for: model.id)
            let efforts = try ModelParametersStore.shared.reasoningEfforts(for: snapshot)
            guard preference == "automatic" || efforts.contains(preference) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            var parameters = container.chatManager.currentConversationId == nil
                ? composerDrafts.current.configuration?.parameters ?? snapshot.parameters
                : try container.chatManager.generationParameters(for: model, conversationID: container.chatManager.currentConversationId)
            parameters.reasoningPreference = preference
            parameters.reasoningTier = nil
            if let id = container.chatManager.currentConversationId {
                guard let stored = try container.applicationRuntime.loadConversationHeader(id: id.uuidString),
                      let revision = stored.configurationRevision else { throw IOSApplicationRuntimeError.invalidResponse }
                let patch: [String: Any] = ["modelOverrides": [IOSConversationGenerationOverride.modelKey(for: model):
                    ["reasoningPreference": preference, "reasoningTier": NSNull()] as [String: Any]]]
                try container.applicationRuntime.patchConversationConfiguration(id: id.uuidString, expectedRevision: revision,
                    patchJSON: String(decoding: JSONSerialization.data(withJSONObject: patch), as: UTF8.self),
                    updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)).requireCommitted()
            } else {
                composerDrafts.current.configuration = .init(model: model, parameters: parameters)
            }
            composerReasoningPreference = preference
            composerReasoningError = nil
        } catch { composerReasoningError = error.localizedDescription }
    }

    private var commandsVisible: Bool {
        composerFocused && dismissedCommand != inputText && ComposerCommand.query(inputText) != nil
    }
    private func completeCommand(_ id: String) {
        inputText = "/" + id + " "
        composerFocused = true
    }
    private func handleComposerKey(_ key: String) -> Bool {
        guard commandsVisible else { return handleExpertMentionKey(key) }
        if key == "dismiss" { dismissedCommand = inputText; return true }
        let candidates = ComposerCommand.candidates(inputText)
        guard !candidates.isEmpty else { return true }
        let index = candidates.firstIndex { $0.rawValue == highlightedCommandID } ?? 0
        if key == "accept" { completeCommand(candidates[index].rawValue) }
        else { highlightedCommandID = candidates[(index + (key == "up" ? -1 : 1) + candidates.count) % candidates.count].rawValue }
        return true
    }
    private func executeComposerCommand() -> Bool {
        guard let parsed = ComposerCommand.parse(inputText) else { return false }
        let rawInput = inputText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let command = parsed.command else {
            commandError = ComposerCommand.invalidMessage; return true
        }
        if command.runsInCore(argument: parsed.argument) {
            let convID = container.chatManager.currentConversationId?.uuidString
            inputText = ""
            commandError = nil
            do {
                let result = try container.applicationRuntime.executeSlashCommand(
                    conversationID: convID,
                    input: rawInput
                )
                if !result.ok || result.kind == "error" {
                    commandError = result.output ?? ComposerCommand.invalidMessage
                } else if result.kind == "prompt", let prompt = result.prompt, !prompt.isEmpty {
                    inputText = prompt
                    sendMessage()
                } else if result.kind == "action" {
                    if let out = result.output, !out.isEmpty {
                        slashCommandOutput = (result.title ?? "/\(command.rawValue)", out)
                    }
                    if result.action == "new_conversation" {
                        slashCommandOutput = nil
                        _ = container.chatManager.startConversation()
                    } else if result.action == "stop" {
                        stopGeneration()
                    } else if result.action == "steer_now" {
                        stopGeneration()
                        if let prompt = result.prompt, !prompt.isEmpty {
                            inputText = prompt
                            sendMessage()
                        }
                    }
                } else if let out = result.output, !out.isEmpty {
                    slashCommandOutput = (result.title ?? "/\(command.rawValue)", out)
                }
            } catch {
                commandError = error.localizedDescription
            }
            return true
        }
        if command == .stop && !processingState.blocksInput {
            commandError = NSLocalizedString("composer.command.noRun", value: "No task is running.", comment: "Command feedback")
            return true
        }
        inputText = ""
        switch command {
        case .model: openModelTab()
        case .experts: openExpertPicker()
        case .resources: activeSheet = .inspector(.resources)
        case .permissions: openConversationAccess()
        case .plan: NotificationCenter.default.post(name: .nolaOpenWorkspace, object: 2)
        case .goal:
            _ = container.chatManager.ensureCurrentConversation()
            initialGoalObjective = parsed.argument.trimmingCharacters(in: .whitespacesAndNewlines)
            activeSheet = .inspector(.goals)
        case .search: NotificationCenter.default.post(name: .nolaSearchConversations, object: parsed.argument)
        case .stop: stopGeneration()
        case .help: inputText = "/"; composerFocused = true
        default: break
        }
        return true
    }

    private func applyExpertHistoryContinuation(_ continuation: IOSExpertHistoryContinuation? = nil) {
        guard let request = continuation ?? expertHistoryContinuation,
              container.chatManager.currentConversationId == request.parentID else { return }
        do {
            guard try container.applicationRuntime.conversationSourceOwner(conversationID: request.parentID.uuidString) == .local,
                  let association = expertSubmission?.conversationAssociation else {
                throw IOSApplicationRuntimeError.rejected(String(localized: "expert.history.unavailable"))
            }
            let member = try request.participant(in: association)
            insertMention(.init(agentID: member.agentID, agentRevision: try member.executionRevision(), participantID: member.id,
                contextConversationID: member.contextConversationID), name: member.displayName, at: insertionRange)
        } catch { expertSendError = error.localizedDescription }
    }

    private var expertPickerSheet: some View {
        expertPickerContent(embeddedInNavigationStack: false)
    }

    private func expertPickerContent(embeddedInNavigationStack: Bool) -> some View {
        VStack {
            IOSChatExpertPicker(agents: expertDirectory, allowsManagement: container.chatManager.getCurrentModel()?.isWebBackend != true || expertRemoteSource != nil, remoteSource: expertRemoteSource, onManagementClosed: {
                Task { await reloadExpertDirectory() }
            }, selection: .constant(expertSelection), onMention: { agent in
                guard requireLocalExpertOwner() else { return }
                selectCandidate(agent, range: insertionRange, choosingDirectoryVersion: true)
                activeSheet = nil
            }, embeddedInNavigationStack: embeddedInNavigationStack)
            if let expertDirectoryError { Text(expertDirectoryError).foregroundStyle(.red).padding() }
        }.task { await reloadExpertDirectory() }
    }

    private func reloadExpertDirectory() async {
        let owner = container.chatManager.currentConversationId
        let draftOwner = composerDrafts.selected
        do {
            let source = try container.chatManager.expertRoomSource(owner: owner)
            let directory: IOSAgentDirectory
            var remoteRoom: IOSConversationRoomAssociation?
            var confirmedSource: ChatManager.ExpertRoomSource?
            if let source {
                let capability = try await source.provider.expertRooms(command: .object(["type": .string("role_templates")]), expectedEpoch: source.epoch)
                let catalog = try JSONDecoder().decode(AppleExpertRoleTemplateCatalog.self, from: JSONEncoder().encode(capability.result))
                guard catalog.features.mainAgentDelegation, catalog.features.inlineExpertMentions else { throw IOSApplicationRuntimeError.rejected(String(localized: "experts.mainHostUpgrade")) }
                let read = try await source.provider.expertRooms(command: .object(["type": .string("directory")]), expectedEpoch: capability.sourceStoreEpoch)
                directory = try JSONDecoder().decode(IOSAgentDirectory.self, from: JSONEncoder().encode(read.result))
                confirmedSource = .init(owner: owner, provider: source.provider, epoch: read.sourceStoreEpoch)
                if let owner {
                    let room = try await source.provider.expertRooms(command: .object(["type": .string("for_conversation"), "conversation_id": .string(owner.uuidString)]), expectedEpoch: read.sourceStoreEpoch)
                    if room.result != .null { remoteRoom = try JSONDecoder().decode(IOSConversationRoomAssociation.self, from: JSONEncoder().encode(room.result)) }
                }
                guard try container.chatManager.matchesExpertRoomSource(source) else { throw CancellationError() }
            } else {
                let service = IOSAgentRoomService(runtime: container.applicationRuntime)
                directory = try await Task.detached { try service.directory() }.value
                if let _ = try container.chatManager.expertRoomSource(owner: owner) { throw CancellationError() }
            }
            guard IOSExpertMentionCompletionPolicy.accepts(owner: owner, draftOwner: draftOwner,
                currentOwner: container.chatManager.currentConversationId, currentDraftOwner: composerDrafts.selected) else { return }
            expertDirectory = directory.agents; expertRemoteSource = confirmedSource; expertRemoteRoom = remoteRoom
            expertDirectoryError = nil
        } catch is CancellationError { }
        catch {
            guard IOSExpertMentionCompletionPolicy.accepts(owner: owner, draftOwner: draftOwner,
                currentOwner: container.chatManager.currentConversationId, currentDraftOwner: composerDrafts.selected) else { return }
            expertRemoteSource = nil; expertRemoteRoom = nil; expertDirectory = []
            expertDirectoryError = error.localizedDescription
        }
    }

    private func refreshExpertSourceOwner() {
        guard let id = container.chatManager.currentConversationId else {
            expertSourceOwner = .unavailable
            return
        }
        do { expertSourceOwner = try container.applicationRuntime.conversationSourceOwner(conversationID: id.uuidString) }
        catch { expertSourceOwner = .unavailable }
    }

    private var canBrowseExpertDirectory: Bool {
        container.chatManager.currentConversationId == nil || container.chatManager.getCurrentModel()?.isWebBackend == true || expertSourceOwner == .local
    }

    private func requireLocalExpertOwner() -> Bool {
        // Unsaved drafts may browse/reference the global directory without
        // creating a conversation or claiming local execution authority.
        // Mutation/admission checks provenance after canonical owner creation.
        guard container.chatManager.currentConversationId != nil else { return true }
        refreshExpertSourceOwner()
        guard canBrowseExpertDirectory else {
            if case .expertPicker = activeSheet {
                activeSheet = nil
            }
            activeAlert = .expertSourceNotice
            return false
        }
        return true
    }

    private func openExpertPicker() {
        guard requireLocalExpertOwner() else { return }
        composerFocused = false
        activeSheet = .expertPicker
    }

    private var expertMentionsVisible: Bool {
        composerFocused && dismissedExpertMention != inputText && currentMentionQuery != nil
    }
    private var expertMentionCandidates: [ExpertMentionCandidate] {
        guard canBrowseExpertDirectory, let query = currentMentionQuery?.query else { return [] }
        if container.chatManager.getCurrentModel()?.isWebBackend == true { guard let _ = expertRemoteSource else { return [] } }
        let candidates = expertDirectory.filter { $0.availability == "active" &&
            (query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) || $0.description.localizedCaseInsensitiveContains(query)) }
            .map { ExpertMentionCandidate(id: $0.id, name: $0.name, detail: $0.description) }
        let association = expertRemoteSource == nil ? expertSubmission?.conversationAssociation : expertRemoteRoom
        let members = association.flatMap { $0.conversationID == container.chatManager.currentConversationId?.uuidString ? $0.room.room.participants : nil } ?? []
        return ExpertMentionCandidate.ordered(candidates, members: Set(members.filter(\.active).map(\.agentID)))
    }
    private func selectExpertMention(_ id: String) {
        guard requireLocalExpertOwner(), !joiningExpertIDs.contains(id),
              expertMentionCandidates.contains(where: { $0.id == id }),
              let candidate = expertDirectory.first(where: { $0.id == id }),
              let query = currentMentionQuery else { return }
        selectCandidate(candidate, range: query.range)
    }

    private var insertionRange: NSRange {
        if let selection = editorSelection, NSMaxRange(selection) <= inputText.utf16.count { return selection }
        return NSRange(location: inputText.utf16.count, length: 0)
    }

    private func selectCandidate(_ agent: IOSPersistentAgent, range: NSRange, choosingDirectoryVersion: Bool = false) {
        let owner = container.chatManager.currentConversationId
        let association = expertRemoteSource != nil ? expertRemoteRoom : expertSubmission?.conversationAssociation
        let member = association.flatMap { $0.conversationID == owner?.uuidString ? $0.room.room.participants.first { $0.active && $0.agentID == agent.id } : nil }
        if let owner, let member, member.agentRevision == nil || (choosingDirectoryVersion && member.agentRevision != agent.revision) {
            activeAlert = .expertRejoin(.init(agent: agent, owner: owner, draftOwner: composerDrafts.selected, text: inputText, query: .init(range: range, query: "")))
            return
        }
        if container.chatManager.getCurrentModel()?.isWebBackend == true {
            guard let source = expertRemoteSource, source.epoch != nil,
                  (try? container.chatManager.matchesExpertRoomSource(source)) == true else {
                expertDirectoryError = String(localized: "experts.mainHostUpgrade")
                return
            }
        }
        insertMention(.init(agentID: agent.id, agentRevision: member?.agentRevision ?? agent.revision,
            participantID: member?.id, contextConversationID: member?.contextConversationID), name: member?.displayName ?? agent.name, at: range)
    }

    private func insertMention(_ expert: AppleMainExpertSelectionEntry, name: String, at range: NSRange) {
        var draft = composerDrafts.current
        let insertion = AppleDraftMention.insertion(text: draft.text, range: range, name: name, expert: expert,
            mentions: draft.mentions, sourceID: expertRemoteSource?.provider.remoteAuxiliarySourceHostID, epoch: expertRemoteSource?.epoch)
        let previous = AppleMentionEditor.Snapshot(text: draft.text, mentions: draft.mentions, caret: NSMaxRange(range))
        draft.text = insertion.text; draft.mentions = insertion.mentions
        composerDrafts.current = draft
        mentionCaret = .init(location: insertion.caret, before: previous)
        editorSelection = NSRange(location: insertion.caret, length: 0)
        expertDirectoryError = nil
        highlightedExpertID = nil
        composerFocused = true
    }
    private func confirmExpertRejoin(_ request: IOSExpertMentionRejoinRequest) {
        if case .expertRejoin = activeAlert {
            activeAlert = nil
        }
        guard requireLocalExpertOwner(), IOSExpertMentionCompletionPolicy.accepts(owner: request.owner, draftOwner: request.draftOwner,
            currentOwner: container.chatManager.currentConversationId, currentDraftOwner: composerDrafts.selected),
              !joiningExpertIDs.contains(request.agent.id) else { return }
        if let source = expertRemoteSource {
            let remoteOperation = UUID()
            expertJoinOperations[request.agent.id] = remoteOperation
            Task { @MainActor in
                defer { if expertJoinOperations[request.agent.id] == remoteOperation { expertJoinOperations.removeValue(forKey: request.agent.id) } }
                do {
                    guard source.owner == request.owner, let epoch = source.epoch,
                          try container.chatManager.matchesExpertRoomSource(source), let association = expertRemoteRoom,
                          association.conversationID == request.owner.uuidString else { throw CancellationError() }
                    _ = try await source.provider.expertRooms(command: .object(["type": .string("rejoin"), "input": .object([
                        "room_id": .string(association.roomID), "expected_room_revision": .signedInteger(association.room.revision),
                        "agent_id": .string(request.agent.id), "expected_agent_revision": .signedInteger(request.agent.revision),
                        "at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))])]), expectedEpoch: epoch)
                    let read = try await source.provider.expertRooms(command: .object(["type": .string("for_conversation"),
                        "conversation_id": .string(request.owner.uuidString)]), expectedEpoch: epoch)
                    let room = try JSONDecoder().decode(IOSConversationRoomAssociation.self, from: JSONEncoder().encode(read.result))
                    guard try container.chatManager.matchesExpertRoomSource(source),
                          IOSExpertMentionCompletionPolicy.accepts(owner: request.owner, draftOwner: request.draftOwner,
                            currentOwner: container.chatManager.currentConversationId, currentDraftOwner: composerDrafts.selected),
                          let member = room.room.room.participants.first(where: { $0.agentID == request.agent.id && $0.active && $0.agentRevision == request.agent.revision }) else { throw CancellationError() }
                    expertRemoteRoom = room
                    guard request.text == inputText else { return }
                    insertMention(.init(agentID: member.agentID, agentRevision: try member.executionRevision(), participantID: member.id,
                        contextConversationID: member.contextConversationID), name: member.displayName, at: request.query.range)
                } catch is CancellationError { }
                catch { expertDirectoryError = error.localizedDescription }
            }
            return
        }
        let service = IOSAgentRoomService(runtime: container.applicationRuntime)
        let operation = UUID()
        expertJoinOperations[request.agent.id] = operation
        Task { @MainActor in
            defer { if expertJoinOperations[request.agent.id] == operation { expertJoinOperations.removeValue(forKey: request.agent.id) } }
            do {
                let updated = try await Task.detached {
                    try service.rejoinMention(agentID: request.agent.id, expectedAgentRevision: request.agent.revision, conversationID: request.owner.uuidString)
                }.value
                guard request.text == inputText, request.draftOwner == composerDrafts.selected,
                      request.owner == container.chatManager.currentConversationId,
                      let member = updated.room.room.participants.first(where: { $0.active && $0.agentID == request.agent.id }) else { return }
                insertMention(.init(agentID: member.agentID, agentRevision: try member.executionRevision(), participantID: member.id,
                    contextConversationID: member.contextConversationID), name: member.displayName, at: request.query.range)
            } catch {
                let refreshed = try? await Task.detached { try service.directory().agents }.value
                guard IOSExpertMentionCompletionPolicy.accepts(owner: request.owner, draftOwner: request.draftOwner,
                    currentOwner: container.chatManager.currentConversationId, currentDraftOwner: composerDrafts.selected) else { return }
                if let refreshed { expertDirectory = refreshed }
                expertDirectoryError = error.localizedDescription
            }
        }
    }
    private func handleExpertMentionKey(_ command: String) -> Bool {
        guard expertMentionsVisible else { return false }
        if command == "dismiss" { dismissedExpertMention = inputText; return true }
        let candidates = expertMentionCandidates
        guard !candidates.isEmpty else { return command == "accept" }
        let index = candidates.firstIndex { $0.id == highlightedExpertID } ?? 0
        if command == "accept" { selectExpertMention(candidates[index].id) }
        else { highlightedExpertID = candidates[(index + (command == "up" ? -1 : 1) + candidates.count) % candidates.count].id }
        return true
    }

    private func openModelTab() {
        NotificationCenter.default.post(name: .nolaOpenModelTab, object: nil)
    }

    @discardableResult
    private func restoreUnsentConfiguration() -> Bool {
        guard case .unsent = composerDrafts.selected else { return false }
        do {
            if composerDrafts.current.configuration == nil, !composerDrafts.current.restored,
               composerDrafts.persistenceError == nil,
               let initial = ModelSelectionManager.getLastSelectedModel() {
                composerDrafts.current.configuration = .init(model: initial,
                    parameters: ModelParametersStore.shared.loadParameters(for: initial.id, isLocal: initial.isLocal))
            }
            guard let configuration = composerDrafts.current.configuration else {
                selectedModel = nil
                container.chatManager.selectedModelInfo = nil
                modelConfigurationMessage = NSLocalizedString("model.picker.title", comment: "Select model action")
                return false
            }
            var catalog = try container.applicationRuntime.listModelProfiles().compactMap(ModelSelectionManager.modelInfo(from:))
            // The Host entry represents a paired connection, not an LLM profile.
            catalog.append(contentsOf: try ModelSelectionManager.availableModels(using: container.applicationRuntime).filter(\.isWebBackend))
            let model = try IOSDraftModelResolver.resolve(configuration, catalog: catalog)
            selectedModel = model
            modelConfigurationMessage = nil
            container.chatManager.selectModel(model, persistAsDefault: false)
            return true
        } catch {
            selectedModel = nil
            container.chatManager.selectedModelInfo = nil
            attachmentImportMessage = error.localizedDescription
            return false
        }
    }

    private func selectChatModel(_ model: ModelInfo) {
        if container.chatManager.currentConversationId == nil {
            composerDrafts.current.configuration = .init(model: model,
                parameters: ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal))
        }
        do { try container.chatManager.persistSelectedModelForCurrentConversation(model) }
        catch { attachmentImportMessage = error.localizedDescription; return }
        selectedModel = model
        modelConfigurationMessage = nil
        container.chatManager.selectModel(model, persistAsDefault: false)
        refreshHostSkillsIfNeeded(for: model)
    }

    private func setConversationResponseStyle(_ style: PromptResponseStyle?) {
        if container.chatManager.currentConversationId == nil, let configuration = composerDrafts.current.configuration {
            var parameters = configuration.parameters
            parameters.responseStyle = style ?? .casual
            composerDrafts.current.configuration = .init(modelID: configuration.modelID, source: configuration.source, parameters: parameters)
            conversationResponseStyle = style
            return
        }
        do {
            try container.chatManager.setConversationPromptResponseStyle(style)
            conversationResponseStyle = style
        } catch {
            attachmentImportMessage = error.localizedDescription
        }
    }

    private func prepareExpertWorkspace() {
        if expertSubmission == nil {
            let execution = IOSRoomExecutionService(runtime: container.applicationRuntime, manager: container.chatManager)
            let submission = IOSRoomSubmissionWorkspace(service: IOSAgentRoomService(runtime: container.applicationRuntime),
                executeOwner: { try await execution.execute($0, intent: $1) })
            submission.prepareOwner = { try await execution.prepare($0) }
            submission.resumePreparedExpertOwner = { try await container.chatManager.resumePreparedExpertConversation($0) }
            submission.recoverOwner = { try await execution.recover($0, intent: $1) }
            submission.cancelPreparedOwner = { try await execution.cancelPrepared($0) }
            expertSubmission = submission
        }
    }

    /// Selection is captured as typed guidance for the ordinary main Run.
    /// Core validates revision pins and admits any missing room membership.
    private func capturedMainExperts() throws -> [AppleMainExpertSelectionEntry] {
        guard !composerDrafts.current.mentions.isEmpty else { return [] }
        let source = try container.chatManager.expertRoomSource(owner: container.chatManager.currentConversationId)
        guard (source == nil) == (expertRemoteSource == nil), expertRemoteSource.map({ (try? container.chatManager.matchesExpertRoomSource($0)) == true }) ?? true else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "The expert selection changed. Remove the mention and select the expert again."))
        }
        return try AppleDraftMention.selected(composerDrafts.current.mentions, sourceID: source?.provider.remoteAuxiliarySourceHostID, epoch: expertRemoteSource?.epoch)
    }

    private func retryAssistantMessage(_ assistantMessage: ChatMessage) {
        guard !processingState.blocksInput, !isImportingAttachments, !isRetryingAssistantMessage else { return }
        guard let assistantIndex = messages.firstIndex(where: { $0.id == assistantMessage.id }),
              let precedingUser = messages[..<assistantIndex].last(where: { $0.role == .user }),
              !precedingUser.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return
        }

        if expertSourceOwner == .local,
           let owner = container.chatManager.currentConversationId,
           let messageRevision = precedingUser.canonicalMessageRevision,
           let sourceRevision = try? container.applicationRuntime.loadConversationHeader(id: owner.uuidString)?.revision {
            let draft = AppleMessageEditDraft(
                sourceConversationID: owner.uuidString,
                sourceMessageID: precedingUser.metadata["nola.canonicalMessageID"] ?? precedingUser.id.uuidString,
                expectedSourceRevision: sourceRevision,
                expectedMessageRevision: messageRevision,
                text: precedingUser.content,
                mentions: precedingUser.expertMentions?.runs(in: precedingUser.content) ?? []
            )
            let submission = AppleMessageEditSubmission(
                operationID: draft.operationID,
                targetConversationID: draft.targetConversationID,
                createdAtMs: draft.createdAtMs,
                sourceConversationID: owner.uuidString,
                sourceMessageID: draft.sourceMessageID,
                expectedSourceRevision: sourceRevision,
                expectedMessageRevision: messageRevision,
                text: draft.text,
                mentions: draft.mentions
            )
            isRetryingAssistantMessage = true
            Task { @MainActor in
                defer { isRetryingAssistantMessage = false }
                do {
                    let target = try await container.chatManager.sendEditedMessage(submission)
                    guard container.chatManager.currentConversationId == owner else { return }
                    if target != owner {
                        NotificationCenter.default.post(name: .nolaOpenChatTab, object: target)
                    }
                } catch {
                    if container.chatManager.currentConversationId == owner {
                        errorPresentation.observe(.error(error.localizedDescription), conversationID: owner)
                    }
                }
            }
            return
        }

        let previousDraftText = inputText
        let previousAttachments = pendingAttachments
        let previousMentions = composerDrafts.current.mentions
        pendingAttachments = []
        inputText = precedingUser.content
        composerDrafts.current.mentions = []
        sendMessage(skipSlashCommands: true)
        if !previousDraftText.isEmpty || !previousAttachments.isEmpty || !previousMentions.isEmpty {
            inputText = previousDraftText
            pendingAttachments = previousAttachments
            composerDrafts.current.mentions = previousMentions
        }
    }

    private func handleBlockedRun(_ owner: UUID, _ run: String) {
        Task {
            do { try await container.chatManager.handleBlockedLocalRun(conversationID: owner, runID: run) }
            catch {
                guard container.chatManager.currentConversationId == owner else { return }
                errorPresentation.observe(.error(error.localizedDescription), conversationID: owner)
            }
        }
    }

    private func sendMessage(skipSlashCommands: Bool = false) {
        if !skipSlashCommands, executeComposerCommand() { return }
        guard !processingState.blocksInput else { return }
        errorPresentation.clear()
        remoteRunObservationError = nil
        container.chatManager.dismissErrorRecovery()
        container.chatManager.clearHostPermissionSubmissionError()
        do { try container.chatManager.validateNewMessageAdmission() }
        catch IOSLocalRunAdmissionError.blocked(let owner, let run) {
            composerFocused = false
            activeAlert = .blockedRun(owner, run)
            return
        } catch {
            errorPresentation.observe(.error(error.localizedDescription), conversationID: container.chatManager.currentConversationId)
            Task { await container.chatManager.discoverUnknownEffectRecovery() }
            return
        }
        expertSendError = nil
        let selectedExpertSourceEpoch = expertRemoteSource?.epoch
        let selectedExperts: [AppleMainExpertSelectionEntry]
        do { selectedExperts = try capturedMainExperts() }
        catch { expertSendError = error.localizedDescription; return }
        let mentionSegments = AppleDraftMention.segments(composerDrafts.current.mentions, in: inputText)
        if !selectedExperts.isEmpty, pendingAttachments.isEmpty,
           mentionSegments?.segments.contains(where: { $0.agentID == nil && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) != true {
            expertSendError = String(localized: "Write what you want the expert to do.")
            return
        }
        let typedMessage = mentionSegments == nil ? inputText.trimmingCharacters(in: .whitespacesAndNewlines) : inputText
        let attachmentsToSend = pendingAttachments
        guard !isImportingAttachments else { return }
        guard !typedMessage.isEmpty || !attachmentsToSend.isEmpty else { return }
        if container.chatManager.currentConversationId == nil, !restoreUnsentConfiguration() { return }
        guard container.chatManager.getCurrentModel() != nil else {
            if availableModels.isEmpty {
                activeAlert = .noModelWarning
            } else {
                openModelTab()
            }
            return
        }

        let userMessage = mentionSegments == nil ? composedDisplayMessage(text: typedMessage, attachmentCount: attachmentsToSend.count) : typedMessage
        let promptMessage = composedPromptMessage(text: typedMessage)
        let userAttachmentMeta = attachmentMeta(for: attachmentsToSend)

        let prepared: SendConversationTurnUseCase.Prepared
        do {
            prepared = try container.chatManager.submissionUseCase.prepare(
                initialParameters: container.chatManager.currentConversationId == nil ? composerDrafts.current.configuration?.parameters : nil,
                drafts: &composerDrafts)
        } catch { attachmentImportMessage = error.localizedDescription; return }
        // Keep the keyboard dismissed when the editor becomes editable again.
        composerFocused = false
        NolaHaptics.send()
        let conversationId = prepared.conversationID
        let execution = prepared.execution
        activeResponseConversationID = conversationId

        let userMessageId = prepared.identity.visibleUserMessageID
        let assistantMessageId = prepared.identity.visibleAssistantMessageID
        activeAssistantMessageID = assistantMessageId
        responseAssistantIDs[conversationId] = assistantMessageId

        let submittedInputText = inputText
        let submittedAttachments = attachmentsToSend
        let submittedMentions = composerDrafts.current.mentions

        inputText = ""
        pendingAttachments = []
        attachmentImportMessage = nil
        messages.append(ChatMessage(
            id: userMessageId,
            role: .user,
            content: userMessage,
            includeInContext: true,
            metadata: userAttachmentMeta ?? [:]
        ))

        messages.append(ChatMessage(id: assistantMessageId, role: .assistant, content: "", includeInContext: true))
        submittedTurns[conversationId] = messages.filter { $0.id == userMessageId || $0.id == assistantMessageId }
        container.logger.log(.debug, "ChatView", "Submission presentation staged", metadata: [
            "conversationId": conversationId.uuidString,
            "visibleCount": String(messages.count),
            "submittedCount": String(submittedTurns[conversationId]?.count ?? 0)
        ])

        let responseStateCancellable: AnyCancellable? = observeAssistantDraftStream(
            execution: execution, assistantId: assistantMessageId, afterUserId: userMessageId
        )

        let capabilities = Set([
            hybridFilesEnabled ? "files_read" : nil,
            hybridFilesEnabled ? "files_write" : nil,
            hybridClipboardEnabled ? "clipboard" : nil,
            hybridLocationEnabled ? "location" : nil,
            hybridCalendarEnabled ? "calendar" : nil,
        ].compactMap { $0 })

        container.chatManager.submissionUseCase.start(prepared, input: .init(
            prompt: promptMessage, displayText: userMessage, metadata: userAttachmentMeta,
            attachments: ChatAttachmentDraft.modelAttachments(for: attachmentsToSend),
            responseStyle: selectedResponseStyle, retrievalEnabled: enableRetrieval,
            preferredHostID: container.chatManager.preferredNativeAppHostId,
            hybridToolsEnabled: hybridSurfaceActive, hybridCapabilities: capabilities, selectedExperts: selectedExperts, expertMentions: mentionSegments, expertSelectionSourceEpoch: selectedExpertSourceEpoch),
            observers: [responseStateCancellable].compactMap { $0 }) { result in
            // Completion below applies final state synchronously. Cancel any queued
            // intermediate frame first so it cannot overwrite the result/error.
            responseStateCancellable?.cancel()
            defer {
                if responseAssistantIDs[conversationId] == assistantMessageId {
                    responseAssistantIDs[conversationId] = nil
                }
                if activeAssistantMessageID == assistantMessageId {
                    activeAssistantMessageID = nil
                    activeResponseConversationID = nil
                }
            }

            do {
                let response = try result.get()

                updateAssistantDraft(
                    assistantId: assistantMessageId,
                    afterUserId: userMessageId,
                    content: response,
                    thinking: execution.thinking,
                    thinkingFinished: true,
                    hostToolEvents: execution.hostToolEvents,
                    traceActivities: execution.agentTraceProjection.activities,
                    tracePhase: execution.agentTraceProjection.phase,
                    taskProjection: execution.agentTaskProjection.tasks.isEmpty ? nil : execution.agentTaskProjection,
                    metadata: execution.latestResponseMeta
                )
                applyCommittedAssistantProjection(execution.committedAssistantProjection)
                // Clear active streaming state immediately so post-stream actions
                // (Copy / Quote / Regenerate) appear without waiting for contextUsage.
                if responseAssistantIDs[conversationId] == assistantMessageId {
                    responseAssistantIDs[conversationId] = nil
                }
                if activeAssistantMessageID == assistantMessageId {
                    activeAssistantMessageID = nil
                    activeResponseConversationID = nil
                }
                if container.chatManager.currentConversationId == conversationId {
                    let usage = await execution.contextUsage(for: conversationId)
                    if container.chatManager.currentConversationId == conversationId {
                        currentContextUsage = usage
                    }
                }

                loadConversationState(for: container.chatManager.currentConversationId)
            } catch {
                if error is CancellationError {
                    return
                }
                if case IOSLocalRunAdmissionError.blocked(let owner, let run) = error {
                    do {
                        _ = try composerDrafts.restoreRejectedSubmission(prepared.draft, conversationID: conversationId)
                    } catch { attachmentImportMessage = error.localizedDescription }
                    submittedTurns.removeValue(forKey: conversationId)
                    if container.chatManager.currentConversationId == owner {
                        messages.removeAll { $0.id == userMessageId || $0.id == assistantMessageId }
                        composerFocused = false
                        activeAlert = .blockedRun(owner, run)
                    }
                    return
                }
                if let rejection = ChatManager.mainExpertRejection(error), rejection.permitsDraftRestore {
                    do {
                        if try execution.confirmsUnadmittedMainSelection(error, prepared: prepared),
                           try composerDrafts.restoreRejectedSubmission(prepared.draft, conversationID: conversationId) {
                            submittedTurns.removeValue(forKey: conversationId)
                            if container.chatManager.currentConversationId == conversationId {
                                messages.removeAll { $0.id == userMessageId || $0.id == assistantMessageId }
                                expertSendError = rejection.localizedDescription
                            }
                            return
                        }
                    } catch { attachmentImportMessage = error.localizedDescription }
                }
                let displayedError = ChatManager.mainExpertRejection(error)?.localizedDescription ?? error.localizedDescription
                let partialContent = execution.currentResponse
                let hasPartialContent = !partialContent.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                let hasPartialProgress = hasPartialContent
                    || !execution.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    || !execution.hostToolEvents.isEmpty
                    || !execution.agentTraceProjection.activities.isEmpty
                    || !execution.agentTaskProjection.tasks.isEmpty
                let rejectedBeforeDispatch = !hasPartialProgress
                    && execution.committedAssistantProjection == nil
                    && (error is DeviceAgentCoordinatorError || error is IOSApplicationRuntimeError)
                if rejectedBeforeDispatch {
                    messages.removeAll { $0.id == userMessageId || $0.id == assistantMessageId }
                    submittedTurns.removeValue(forKey: conversationId)
                    if container.chatManager.currentConversationId == conversationId {
                        if inputText.isEmpty && pendingAttachments.isEmpty {
                            inputText = submittedInputText
                            pendingAttachments = submittedAttachments
                            composerDrafts.current.mentions = submittedMentions
                        }
                        errorPresentation.observe(.error(displayedError), conversationID: conversationId)
                    }
                } else if hasPartialProgress {
                    updateAssistantDraft(
                        assistantId: assistantMessageId,
                        afterUserId: userMessageId,
                        content: partialContent,
                        thinking: execution.thinking,
                        thinkingFinished: true,
                        hostToolEvents: execution.hostToolEvents,
                        traceActivities: execution.agentTraceProjection.activities,
                        tracePhase: execution.agentTraceProjection.phase,
                        taskProjection: execution.agentTaskProjection.tasks.isEmpty ? nil : execution.agentTaskProjection
                    )
                    if container.chatManager.currentConversationId == conversationId {
                        errorPresentation.observe(.error(displayedError), conversationID: conversationId)
                    }
                } else {
                    messages.removeAll { $0.id == assistantMessageId }
                    if var pending = submittedTurns[conversationId] {
                        pending.removeAll { $0.id == assistantMessageId }
                        submittedTurns[conversationId] = pending.isEmpty ? nil : pending
                    }
                    if container.chatManager.currentConversationId == conversationId {
                        errorPresentation.observe(.error(displayedError), conversationID: conversationId)
                    }
                }
                applyCommittedAssistantProjection(execution.committedAssistantProjection)
            }
        }
    }

    private func stopGeneration() {
        guard let conversationID = container.chatManager.currentConversationId,
              let execution = container.chatManager.executionForConversation(conversationID),
              execution.processingState.blocksInput else { return }
        NolaHaptics.warning()
        container.chatManager.submissionUseCase.cancel(conversationID: conversationID)
    }

    private static func cleanupComposerStagingFiles(from result: Result<[URL], Error>) {
        guard case .success(let urls) = result else { return }
        let tempRoot = FileManager.default.temporaryDirectory.standardizedFileURL
        for url in urls {
            let standardized = url.standardizedFileURL
            let name = standardized.lastPathComponent
            guard standardized.deletingLastPathComponent() == tempRoot,
                  name.hasPrefix("nola-pasted-image-") || name.hasPrefix("photo-") else { continue }
            try? FileManager.default.removeItem(at: standardized)
        }
    }

    private func beginAttachmentImport() -> (Result<[URL], Error>) -> Void {
        guard let operation = composerDrafts.beginImport() else {
            return { result in Self.cleanupComposerStagingFiles(from: result) }
        }
        let parserHost = currentAttachmentParserHost()
        return { result in
            guard composerDrafts.accepts(operation), attachmentImportTasks[operation.id] == nil else {
                Self.cleanupComposerStagingFiles(from: result)
                return
            }
            attachmentImportTasks[operation.id] = Task { @MainActor in
                defer {
                    attachmentImportTasks[operation.id] = nil
                    Self.cleanupComposerStagingFiles(from: result)
                }
                do {
                    let importResult = try await ChatAttachmentDraft.importFiles(from: result, parserHost: parserHost, runtime: container.applicationRuntime)
                    guard !Task.isCancelled, composerDrafts.accepts(operation),
                          attachmentOwnerStillExists(operation.owner) else { return }
                    let imported = importResult.attachments
                    var notice: String?
                    if (composerDrafts.draft(for: operation.owner)?.attachments.count ?? 0) + imported.count > 10 {
                        notice = tr(
                            "chat.attachments.limit",
                            "Only the latest 10 attachments are kept.",
                            comment: "Hint shown when attachment list exceeds maximum size"
                        )
                    } else if imported.isEmpty {
                        notice = tr(
                            "chat.attachments.import_empty",
                            "No usable content was imported from the selected files.",
                            comment: "Hint shown when selected files produce no importable attachment content"
                        )
                    } else if importResult.failedCount > 0 {
                        let format = tr(
                            "chat.attachments.partial_failure",
                            "%d selected files couldn't be imported. Other files are ready.",
                            comment: "Attachment import partial failure message"
                        )
                        notice = String(format: format, importResult.failedCount)
                    } else {
                        let warningCount = imported.filter { $0.importWarning != nil }.count
                        if warningCount > 0 {
                            let format = tr(
                                "chat.attachments.limited_extraction",
                                "%d files were attached with limited text extraction.",
                                comment: "Attachment import limited extraction message"
                            )
                            notice = String(format: format, warningCount)
                        }
                    }
                    composerDrafts.finishImport(operation, attachments: imported, notice: notice)
                } catch {
                    guard !Task.isCancelled, attachmentOwnerStillExists(operation.owner) else { return }
                    let cancelled = (error as NSError).domain == NSCocoaErrorDomain
                        && (error as NSError).code == CocoaError.userCancelled.rawValue
                    composerDrafts.finishImport(operation, attachments: [], notice: cancelled ? nil : error.localizedDescription)
                }
            }
        }
    }

    private func attachmentOwnerStillExists(_ owner: ConversationComposerDraftStore.Owner) -> Bool {
        guard case let .conversation(id) = owner else { return true }
        // Read failures are not deletion evidence. Explicit absence retires the
        // owner; stale completion must never recreate a deleted draft.
        do {
            guard let store = container.conversationStore else { return true }
            if try store.getConversation(conversationId: id) != nil { return true }
            composerDrafts.remove(id)
            return false
        } catch { return true }
    }

    private func currentAttachmentParserHost() -> ChatAttachmentParserHost? {
        guard let model = selectedModel ?? container.chatManager.getCurrentModel(),
              let connection = model.pairedHostConnection else { return nil }
        return ChatAttachmentParserHost(
            baseURL: connection.baseURL,
            token: connection.token,
            pinnedCertificateSHA256: model.tlsCertificateSHA256
        )
    }

    private func composedDisplayMessage(text: String, attachmentCount: Int) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard attachmentCount > 0, trimmed.isEmpty else { return trimmed }
        let analysisDefault = tr(
            "chat.attachments.analysis_default",
            "Please analyze based on the attachments.",
            comment: "Default instruction when user sends attachments without additional text"
        )
        return analysisDefault
    }

    private func composedPromptMessage(text: String) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let base = trimmed.isEmpty
            ? tr(
                "chat.attachments.analysis_default",
                "Please analyze based on the attachments.",
                comment: "Default instruction when user sends attachments without additional text"
            )
            : trimmed
        return base
    }

    private func attachmentMeta(for attachments: [ChatAttachmentDraft]) -> [String: String]? {
        guard let encoded = ChatAttachmentMessagePayload.encode(attachments) else { return nil }
        return [
            "attachmentCount": String(attachments.count),
            ChatAttachmentMessagePayload.metadataKey: encoded,
            "attachmentWarningCount": String(attachments.filter { $0.importWarning != nil }.count)
        ]
    }

    private func updateAssistantDraft(
        assistantId: UUID,
        afterUserId userId: UUID,
        content: String? = nil,
        thinking: String? = nil,
        thinkingFinished: Bool? = nil,
        hostToolEvents: [HostAgentToolEvent]? = nil,
        traceActivities: [AgentTraceActivity]? = nil,
        tracePhase: String? = nil,
        taskProjection: AgentCoreTaskProjection? = nil,
        metadata: [String: String]? = nil
    ) {
        // Keep the submission-owned draft even while another conversation is
        // selected. A later selection may arrive before its persistence event.
        if let owner = responseAssistantIDs.first(where: { $0.value == assistantId })?.key,
           var submitted = submittedTurns[owner] {
            ChatMessageDraftReducer.upsertAssistant(
                in: &submitted, assistantID: assistantId, afterUserID: userId,
                content: content, thinking: thinking, thinkingFinished: thinkingFinished,
                hostToolEvents: hostToolEvents, traceActivities: traceActivities,
                tracePhase: tracePhase, taskProjection: taskProjection, metadata: metadata
            )
            submittedTurns[owner] = submitted
        }
        guard ChatDraftPresentationOwnership.accepts(
            assistantID: assistantId,
            activeAssistantID: activeAssistantMessageID,
            ownerConversationID: activeResponseConversationID,
            selectedConversationID: container.chatManager.currentConversationId
        ) else { return }
        ChatMessageDraftReducer.upsertAssistant(
            in: &messages,
            assistantID: assistantId,
            afterUserID: userId,
            content: content,
            thinking: thinking,
            thinkingFinished: thinkingFinished,
            hostToolEvents: hostToolEvents,
            traceActivities: traceActivities,
            tracePhase: tracePhase,
            taskProjection: taskProjection,
            metadata: metadata
        )
    }

    private func applyCommittedAssistantProjection(_ snapshot: IOSCommittedAssistantProjection?) {
        guard let snapshot, container.chatManager.ownsCommittedAssistantProjection(snapshot),
              let conversationID = container.chatManager.currentConversationId else { return }
        // A queued A2UI action starts a canonical Run without the composer's
        // optimistic bubble. Hydrate its committed window before merging the
        // first assistant projection; never fabricate a local Message owner.
        let messageID = UUID(uuidString: snapshot.message.messageID)
            ?? IOSCanonicalMessageIdentity.stableUUID(for: snapshot.message.messageID)
        if !messages.contains(where: { $0.role == .assistant && $0.id == messageID }) {
            loadMessages(for: conversationID)
        }
        // A late query for a sidebar-hidden conversation cannot create or
        // mutate a bubble in the currently selected conversation.
        ChatMessageDraftReducer.applyCommitted(
            snapshot, in: &messages, conversationID: conversationID.uuidString
        )
    }

    // Only navigation can defer the read. Rewind and live-run callbacks
    // depend on the updated message identities before returning.
    private func openHistory(for owner: UUID?) {
        openingHistory?.cancel()
        guard let owner, container.conversationStore is LocalConversationStore else {
            loadMessages(for: owner)
            return
        }
        if conversationLoadRecovery.confirmedConversationID != owner {
            messages = submittedTurns[owner] ?? []
            historyBeforeOrdinal = nil
            hasMoreHistory = false
            currentConversationTitle = L10n.chatConversationDefaultTitle
        }
        let runtime = container.applicationRuntime
        openingHistory = Task { @MainActor in
            guard !Task.isCancelled else { return }
            let result: Result<IOSOpeningHistory, Error>
            do { result = .success(try await IOSOpeningHistory.read(owner: owner, runtime: runtime)) }
            catch { result = .failure(error) }
            guard !Task.isCancelled, container.chatManager.currentConversationId == owner else { return }
            openingHistory = nil
            loadMessages(for: owner, openedWindow: result)
        }
    }

    private func loadEarlierHistory() async throws -> Bool {
        guard let owner = container.chatManager.currentConversationId,
              let cursor = historyBeforeOrdinal, let sequence = historySequence,
              let first = messages.first?.id, !processingState.blocksInput else { return false }
        let runtime = container.applicationRuntime
        let read = Task.detached(priority: .userInitiated) {
            try Task.checkCancellation()
            return try runtime.loadConversationProjectionWindowV1(
                id: owner.uuidString, beforeOrdinal: cursor, limit: 80, contentByteLimit: 512_000)
        }
        let page = try await withTaskCancellationHandler(operation: { try await read.value }, onCancel: { read.cancel() })
        guard !Task.isCancelled, owner == container.chatManager.currentConversationId,
              historyBeforeOrdinal == cursor, historySequence == sequence,
              messages.first?.id == first, !processingState.blocksInput else { return false }
        guard page.eventSequence == sequence else {
            openHistory(for: owner)
            return false
        }
        guard !page.hasMore || ChatCompactionSourceNavigator.canContinue(
            previousCursor: cursor, nextCursor: page.beforeOrdinal, hasMore: page.hasMore
        ) else { throw CocoaError(.fileReadCorruptFile) }
        let older = IOSConversationProjectionPresenter.messages(from: page.projection)
        messages = ChatCompactionSourceNavigator.mergingFetchedOlderPages([older], into: messages)
        historyBeforeOrdinal = page.beforeOrdinal
        hasMoreHistory = page.hasMore
        container.chatManager.refreshJournalPresentations(page.assistantJournalHeads)
        return true
    }

    private func loadMessages(for convId: UUID?, openedWindow: Result<IOSOpeningHistory, Error>? = nil) {
        guard convId == container.chatManager.currentConversationId else { return }
        openingHistory?.cancel()
        openingHistory = nil
        container.logger.log(.debug, "ChatView", "Loading conversation presentation", metadata: [
            "conversationId": convId?.uuidString ?? "none",
            "visibleCount": String(messages.count),
            "submittedCount": String(convId.flatMap { submittedTurns[$0]?.count } ?? 0)
        ])
        guard let id = convId, let store = container.conversationStore else {
            conversationLoadRecovery.retire()
            messages = convId.flatMap { submittedTurns[$0] } ?? []
            historyBeforeOrdinal = nil
            hasMoreHistory = false
            currentConversationTitle = L10n.chatConversationDefaultTitle
            return
        }

        do {
            // A successful Core window already confirms the owner and title.
            // Keep the explicit deletion check on failures and legacy store reads.
            let ready = try? openedWindow?.get()
            let conversation = ready == nil ? try store.getConversation(conversationId: id) : nil
            if ready == nil && conversation == nil {
                conversationLoadRecovery.retire()
                composerDrafts.remove(id)
                submittedTurns[id] = ChatSubmissionPresentationPolicy.pendingSubmission(
                    submittedTurns[id], persisted: [], conversationExists: false
                )
                messages = []
                activeAssistantMessageID = nil
                activeResponseConversationID = nil
                historyBeforeOrdinal = nil
                hasMoreHistory = false
                currentConversationTitle = L10n.chatConversationDefaultTitle
                return
            }
            if let projectionStore = store as? ConversationProjectionStore {
                let window = try openedWindow?.get().window ?? projectionStore.loadConversationProjectionWindow(
                    conversationId: id,
                    beforeOrdinal: nil,
                    limit: 80,
                    contentByteLimit: 512_000
                )
                let projection = window.projection
                currentConversationTitle = IOSConversationTitlePresentationPolicy.displayTitle(
                    projection.title,
                    conversationID: projection.conversationID,
                    fallback: L10n.chatConversationDefaultTitle
                )
                let presented = ready?.messages ?? IOSConversationProjectionPresenter.messages(from: projection)
                messages = ChatSubmissionPresentationPolicy.merging(
                    persisted: presented, submitted: submittedTurns[id] ?? []
                )
                conversationLoadRecovery.didLoad(id)
                container.logger.log(.debug, "ChatView", "Canonical presentation applied", metadata: [
                    "conversationId": id.uuidString,
                    "persistedCount": String(presented.count),
                    "visibleCount": String(messages.count)
                ])
                submittedTurns[id] = ChatSubmissionPresentationPolicy.pendingSubmission(
                    submittedTurns[id], persisted: presented
                )
                container.chatManager.refreshJournalPresentations(window.assistantJournalHeads)
                historySequence = window.eventSequence
                historyBeforeOrdinal = window.beforeOrdinal
                hasMoreHistory = window.hasMore
                activeAssistantMessageID = ChatSubmissionPresentationPolicy.activeAssistant(
                    submitted: responseAssistantIDs[id], persisted: presented
                )
                return
            }
            guard let conversation else { return }
            currentConversationTitle = IOSConversationTitlePresentationPolicy.displayTitle(
                conversation.title,
                conversationID: conversation.id.uuidString,
                fallback: L10n.chatConversationDefaultTitle
            )
            let cms = try store.getMessages(conversationId: id, limit: 0)
                let mapped: [ChatMessage] = cms.map { m in
                    let role: ChatMessage.Role = (m.role == .user) ? .user : .assistant
                    let hostToolEvents = HostAgentToolEvent.decodeFromConversationMeta(m.meta)
                    return ChatMessage(
                        id: m.id,
                        role: role,
                        content: m.meta?["displayText"] ?? m.text,
                        includeInContext: true,
                        thinking: ChatAgentTraceMeta.thinking(from: m.meta),
                        thinkingFinished: !ChatAgentTraceMeta.thinking(from: m.meta).isEmpty,
                        hostToolEvents: hostToolEvents,
                        tracePhase: ChatAgentTraceMeta.phase(from: m.meta),
                        metadata: m.meta ?? [:]
                    )
                }
                messages = ChatSubmissionPresentationPolicy.merging(
                    persisted: mapped, submitted: submittedTurns[id] ?? []
                )
                submittedTurns[id] = ChatSubmissionPresentationPolicy.pendingSubmission(
                    submittedTurns[id], persisted: mapped
                )
                conversationLoadRecovery.didLoad(id)
        } catch {
            let retainedConfirmedHistory = conversationLoadRecovery.confirmedConversationID == id
            messages = conversationLoadRecovery.didFail(id, message: error.localizedDescription,
                existing: messages, submitted: submittedTurns[id] ?? [])
            if !retainedConfirmedHistory {
                historyBeforeOrdinal = nil
                hasMoreHistory = false
                currentConversationTitle = L10n.chatConversationDefaultTitle
            }
            container.logger.log(.error, "ChatView", "Failed to load messages", metadata: ["error": error.localizedDescription])
        }
    }

    @MainActor
    private func loadCompactionSource(
        _ request: IOSCompactionSourceRequest
    ) async -> ChatCompactionSourceLookupResult {
        guard let conversationID = container.chatManager.currentConversationId,
              request.conversationID == conversationID,
              let projectionStore = container.conversationStore as? ConversationProjectionStore,
              ChatCompactionSourceNavigator.accepts(
                request,
                conversationID: conversationID,
                messages: messages
              )
        else { return .failed }
        if let target = ChatCompactionSourceNavigator.targetMessageID(
            sourceItemIDs: request.sourceItemIDs,
            messages: messages
        ) {
            return .found(target)
        }

        let initialWindow: IOSConversationProjectionWindowV1
        do {
            initialWindow = try projectionStore.loadConversationProjectionWindow(
                conversationId: conversationID,
                beforeOrdinal: nil,
                limit: 80,
                contentByteLimit: 512_000
            )
        } catch {
            container.logger.log(
                .error,
                "ChatView",
                "Failed to establish compacted source history snapshot",
                metadata: ["error": error.localizedDescription]
            )
            return .failed
        }
        let initialMessages = IOSConversationProjectionPresenter.messages(from: initialWindow.projection)
        guard !Task.isCancelled,
              container.chatManager.currentConversationId == conversationID,
              ChatCompactionSourceNavigator.accepts(
                request,
                conversationID: conversationID,
                messages: messages
              ) else { return .failed }

        let expectedRevision = initialWindow.projection.revision
        let expectedEventSequence = initialWindow.eventSequence
        var requestFoundInSnapshot = ChatCompactionSourceNavigator.accepts(
            request,
            conversationID: conversationID,
            messages: initialMessages
        )
        var nextCursor = initialWindow.beforeOrdinal
        var canLoadMore = initialWindow.hasMore
        var stagedOlderPages: [[ChatMessage]] = []
        var stagedJournalHeads: [IOSAssistantJournalCursor] = []
        var stagedBeforeOrdinal = initialWindow.beforeOrdinal
        var stagedHasMore = initialWindow.hasMore
        while canLoadMore, let cursor = nextCursor {
            guard container.chatManager.currentConversationId == conversationID,
                  ChatCompactionSourceNavigator.accepts(
                    request,
                    conversationID: conversationID,
                    messages: messages
                  ) else {
                return .failed
            }
            do {
                let window = try projectionStore.loadConversationProjectionWindow(
                    conversationId: conversationID,
                    beforeOrdinal: cursor,
                    limit: 80,
                    contentByteLimit: 512_000
                )
                let older = IOSConversationProjectionPresenter.messages(from: window.projection)
                guard !Task.isCancelled,
                      container.chatManager.currentConversationId == conversationID,
                      ChatCompactionSourceNavigator.belongsToSnapshot(
                        window,
                        revision: expectedRevision,
                        eventSequence: expectedEventSequence
                      ),
                      ChatCompactionSourceNavigator.accepts(
                        request,
                        conversationID: conversationID,
                        messages: messages
                      ) else {
                    return .failed
                }
                stagedOlderPages.append(older)
                stagedJournalHeads.append(contentsOf: window.assistantJournalHeads)
                requestFoundInSnapshot = requestFoundInSnapshot
                    || ChatCompactionSourceNavigator.accepts(
                        request,
                        conversationID: conversationID,
                        messages: older
                    )
                stagedBeforeOrdinal = window.beforeOrdinal
                stagedHasMore = window.hasMore
                if let target = ChatCompactionSourceNavigator.targetMessageID(
                    sourceItemIDs: request.sourceItemIDs,
                    messages: older
                ) {
                    guard requestFoundInSnapshot else { return .failed }
                    messages = ChatCompactionSourceNavigator.mergingFetchedOlderPages(
                        stagedOlderPages,
                        into: messages
                    )
                    historySequence = expectedEventSequence
                    historyBeforeOrdinal = stagedBeforeOrdinal
                    hasMoreHistory = stagedHasMore
                    container.chatManager.refreshJournalPresentations(stagedJournalHeads)
                    return .found(target)
                }
                guard ChatCompactionSourceNavigator.canContinue(
                    previousCursor: cursor,
                    nextCursor: window.beforeOrdinal,
                    hasMore: window.hasMore
                ) else {
                    guard requestFoundInSnapshot else { return .failed }
                    messages = ChatCompactionSourceNavigator.mergingFetchedOlderPages(
                        stagedOlderPages,
                        into: messages
                    )
                    historySequence = expectedEventSequence
                    historyBeforeOrdinal = stagedBeforeOrdinal
                    hasMoreHistory = stagedHasMore
                    container.chatManager.refreshJournalPresentations(stagedJournalHeads)
                    return .exhausted
                }
                canLoadMore = window.hasMore
                nextCursor = window.beforeOrdinal
                await Task.yield()
            } catch {
                guard !Task.isCancelled,
                      container.chatManager.currentConversationId == conversationID else {
                    return .failed
                }
                container.logger.log(
                    .error,
                    "ChatView",
                    "Failed to load compacted source history",
                    metadata: ["error": error.localizedDescription]
                )
                return .failed
            }
        }
        return .exhausted
    }

    // Computing the detailed token breakdown reads every message. Only the
    // context and execution sheets display it, so keep it off the push path.
    private func refreshContextUsage() async {
        guard let owner = container.chatManager.currentConversationId else { return }
        let usage = await container.chatManager.contextUsage(for: owner)
        guard !Task.isCancelled, owner == container.chatManager.currentConversationId else { return }
        currentContextUsage = usage
    }

    private func loadConversationState(for convId: UUID?, reloadEditor: Bool = false, opening: Bool = false) {
        let selected = convId.flatMap { container.chatManager.conversation(for: $0) }
        conversationResponseStyle = selected?.promptResponseStyle
        currentExecutionBackend = selected?.executionBackend ?? "nola"
        if let convId,
           let localSnap = try? container.applicationRuntime.conversationRuntimeSnapshot(conversationID: convId.uuidString) {
            container.chatManager.recordRuntimeSnapshot(localSnap, for: convId)
            let localModel = localSnap.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            let localEffort = localSnap.control.reasoningEffort?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            selectedExternalModelID = localModel
            selectedReasoningEffort = localEffort
            currentHostModelOverride = localModel.isEmpty ? nil : localModel
        } else {
            selectedExternalModelID = ""
            selectedReasoningEffort = ""
            currentHostModelOverride = nil
        }
        permissionMode = selected?.permissionMode ?? container.chatManager.draftPermissionMode
        failedPermissionMode = nil
        permissionChangeID = nil
        permissionApplicationStatus = container.chatManager.permissionConfigurationStatus(conversationID: convId)
        let profile = container.chatManager.chatMemoryProfile()
        if reloadEditor || !isShowingContextSheet {
            memoryEditorBaseline = profile
            currentLongTermMemory = profile.longTermMemory
            currentUserPreferences = profile.userPreferences
            currentMCPServers = profile.mcpServers
            currentUploadedSkills = profile.uploadedSkills
            currentUploadedDocuments = profile.uploadedDocuments
        }
        guard let conversation = selected else {
            if convId != nil { selectedModel = nil }
            else { _ = restoreUnsentConfiguration() }
            if reloadEditor || !isShowingContextSheet {
                currentSessionMemory = ""
                currentKnowledgePoints = ""
                currentConversationWiki = ""
            }
            currentPromptTemplateID = nil
            currentContextUsage = nil
            return
        }
        if reloadEditor || !isShowingContextSheet {
            currentSessionMemory = conversation.sessionMemory
            currentKnowledgePoints = conversation.knowledgePoints
            currentConversationWiki = conversation.wiki
        }
        currentPromptTemplateID = conversation.selectedPromptTemplateID
        selectedModel = conversation.selectedModelInfo
        let needsSelection = !opening || container.chatManager.selectedModelInfo != conversation.selectedModelInfo
        if needsSelection { container.chatManager.selectedModelInfo = conversation.selectedModelInfo }
        container.chatManager.updateCachedHostPinnedSHA256(for: convId, model: conversation.selectedModelInfo)
        container.chatManager.modelFallbackNotice = conversation.modelUnavailableReason
        if let conversationModel = conversation.selectedModelInfo {
            if needsSelection { container.chatManager.selectModel(conversationModel, persistAsDefault: false) }
            refreshHostSkillsIfNeeded(for: conversationModel)
        }
        guard !opening else { return }
        Task { @MainActor in
            let usage = await container.chatManager.contextUsage(for: convId)
            guard !Task.isCancelled,
                  container.chatManager.currentConversationId == convId else { return }
            currentContextUsage = usage
            if !isShowingContextSheet, let refreshedConversation = container.chatManager.conversation(for: convId) {
                currentSessionMemory = refreshedConversation.sessionMemory
                currentKnowledgePoints = refreshedConversation.knowledgePoints
                currentConversationWiki = refreshedConversation.wiki
                container.chatManager.updateCachedHostPinnedSHA256(for: convId, model: refreshedConversation.selectedModelInfo)
            }
            let refreshedProfile = container.chatManager.chatMemoryProfile()
            if !isShowingMoreSettingsSheet && !isShowingContextSheet {
                memoryEditorBaseline = refreshedProfile
                currentLongTermMemory = refreshedProfile.longTermMemory
                currentUserPreferences = refreshedProfile.userPreferences
                currentMCPServers = refreshedProfile.mcpServers
                currentUploadedSkills = refreshedProfile.uploadedSkills
                currentUploadedDocuments = refreshedProfile.uploadedDocuments
            }
        }
    }

    private func mergedSkillDisplayList(local: [UserUploadedContextItem], host: [UserUploadedContextItem]) -> [UserUploadedContextItem] {
        var seen = Set(local.map { $0.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() })
        var merged = local
        for skill in host {
            let key = skill.name.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            guard !key.isEmpty, !seen.contains(key) else { continue }
            merged.append(skill)
            seen.insert(key)
        }
        return merged
    }

    private func clearHostResources() {
        hostSkillsLastSuccessKey = nil
        hostSkillsLastSuccessAt = nil
        currentHostUploadedSkills = []
        currentHostUploadedDocuments = []
        currentHostMCPServers = []
        currentHostComputerUseStatus = nil
        currentHostNativeBrowserStatus = nil
        currentHostExecutionBackends = []
        currentHostSettings = nil
        currentHostWorkspaceRoot = nil
        currentHostWorkspaceIsScratch = false
        currentHostModelOverride = nil
        selectedExternalModelID = ""
        selectedReasoningEffort = ""
        hostSkillIDsByName = [:]
        hostDocumentIDsByName = [:]
        hostMCPServerIDsByIdentity = [:]
        container.chatManager.preferredNativeAppHostId = ""
    }

    private func refreshHostSkillsIfNeeded(for model: ModelInfo?, force: Bool = false) {
        let resolvedModel = model ?? selectedModel
        guard let model = resolvedModel,
              let connection = model.pairedHostConnection else {
            hostPresentation = nil
            hostConnectionPhase = resolvedModel?.isWebBackend == true ? .unconfigured : .notApplicable
            hostSkillsFetchTask?.cancel()
            hostSkillsFetchTask = nil
            hostSkillsInFlightKey = nil
            hostSkillsRequestID = nil
            clearHostResources()
            hostSkillsLastFailureKey = nil
            hostSkillsLastFailureAt = nil
            return
        }
        let (baseURL, resolvedToken, expectedHostID) = connection
        // Resolve pairing once per refresh, never while constructing the input dock.
        hostPresentation = (baseURL, IOSPairedHostRoster.profile(forBaseURL: baseURL.absoluteString)?.displayName)
        let requestKey = "\(baseURL.absoluteString)|\(expectedHostID)|\(model.tlsCertificateSHA256 ?? "")|\(resolvedToken)"
        if let previous = hostSkillsLastSuccessKey, previous != requestKey { clearHostResources() }
        let now = Date()
        if hostSkillsInFlightKey == requestKey {
            return
        }
        if !force,
           hostSkillsLastSuccessKey == requestKey,
           let lastSuccess = hostSkillsLastSuccessAt,
           now.timeIntervalSince(lastSuccess) < hostSkillsSuccessCooldownSeconds {
            hostConnectionPhase = .connected
            return
        }
        if !force,
           hostSkillsLastFailureKey == requestKey,
           let lastFailure = hostSkillsLastFailureAt,
           now.timeIntervalSince(lastFailure) < hostSkillsFailureBackoffSeconds {
            hostConnectionPhase = .unavailable
            return
        }

        hostSkillsFetchTask?.cancel()
        let requestID = UUID()
        let requestedConversationID = container.chatManager.currentConversationId
        hostSkillsRequestID = requestID
        hostSkillsInFlightKey = requestKey
        hostConnectionPhase = .checking
        hostSkillsFetchTask = Task { @MainActor in
            defer {
                if hostSkillsRequestID == requestID {
                    hostSkillsInFlightKey = nil
                    hostSkillsRequestID = nil
                }
            }
            do {
                guard let modelService = container.llmClient as? ModelService else {
                    throw IOSApplicationRuntimeError.rejected("Host provider is unavailable")
                }
                let probeStart = CFAbsoluteTimeGetCurrent()
                let settings = try await modelService.hostAgentSettings(config: .init(
                    baseURL: baseURL, token: resolvedToken,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    expectedHostId: expectedHostID))
                let elapsedMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - probeStart) * 1000.0).rounded()))
                let transport = IOSPairedHostRoster.transportLabel(for: baseURL)
                guard !Task.isCancelled, hostSkillsRequestID == requestID else { return }
                guard settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion else {
                    throw NolaError.llm(.invalidResponse(reason: NSLocalizedString(
                        "host.error.unsupported_permission_protocol",
                        value: "The connected host uses an unsupported permission protocol version.",
                        comment: "Host permission protocol mismatch error"
                    )))
                }
                guard settings.host_identity?.id == expectedHostID else {
                    throw NolaError.llm(.invalidResponse(reason: NSLocalizedString(
                        "host.error.identity_changed",
                        value: "The connected host identity changed. Forget the existing host pairing before reconnecting.",
                        comment: "Host identity changed error"
                    )))
                }
                currentHostComputerUseStatus = settings.computer_use
                currentHostNativeBrowserStatus = settings.native_browser
                currentHostExecutionBackends = settings.execution_backends
                currentHostSettings = settings
                if currentHostWorkspaceRoot == nil {
                    currentHostWorkspaceRoot = settings.effectiveWorkspaceRoot
                    currentHostWorkspaceIsScratch = settings.is_scratch_workspace ?? false
                }
                IOSPairedHostRoster.updateMetadata(
                    hostID: expectedHostID,
                    baseURLString: baseURL.absoluteString,
                    hostDisplayName: settings.host_identity?.effectiveDisplayName,
                    workspaceRoot: settings.effectiveWorkspaceRoot,
                    modelNames: settings.model_profiles.filter(\.enabled).map(\.displayName),
                    latencyMs: elapsedMs,
                    isReachable: true,
                    transport: transport
                )
                if let convID = requestedConversationID?.uuidString, !convID.isEmpty {
                    let runtimeSnapshot = try? await WebAgentProvider.fetchConversationRuntimeSnapshot(
                        baseURL: baseURL,
                        token: resolvedToken,
                        conversationID: convID,
                        pinnedCertificateSHA256: model.tlsCertificateSHA256
                    )
                    if !Task.isCancelled, container.chatManager.currentConversationId == requestedConversationID {
                        if let runtimeSnapshot {
                            container.chatManager.recordRuntimeSnapshot(runtimeSnapshot, for: requestedConversationID)
                        }
                        let resolvedModel = runtimeSnapshot?.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                        let resolvedEffort = runtimeSnapshot?.control.reasoningEffort?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                        currentHostModelOverride = resolvedModel.isEmpty ? nil : resolvedModel
                        selectedExternalModelID = resolvedModel
                        selectedReasoningEffort = resolvedEffort
                    }
                }
                let availableBackendIDs = settings.execution_backends
                    .filter { $0.availabilityState == .available }
                    .map(\.id)
                if container.chatManager.currentConversationId == requestedConversationID,
                   let resolvedBackend = ExecutionBackendSelectionPolicy.resolvedSelection(
                    current: currentExecutionBackend,
                    hostPreferredBackendID: settings.execution_backend,
                    availableBackendIDs: availableBackendIDs
                ), resolvedBackend != currentExecutionBackend {
                    try container.chatManager.selectExecutionBackendForCurrentConversation(
                        resolvedBackend,
                        availableBackendIDs: Set(availableBackendIDs)
                    )
                    currentExecutionBackend = resolvedBackend
                }
                container.chatManager.preferredNativeAppHostId = settings.computer_use?
                    .hosts?
                    .first?
                    .host_id
                    .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                currentHostUploadedSkills = settings.uploaded_skills
                    .filter { !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                    .map { hostSkill in
                        let name = hostSkill.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? tr("chat.host_skill.default_name", "Host Skill", comment: "Fallback host skill name")
                            : hostSkill.name.trimmingCharacters(in: .whitespacesAndNewlines)
                        let key = name.lowercased()
                        let id = hostSkillIDsByName[key] ?? UUID()
                        hostSkillIDsByName[key] = id
                        return UserUploadedContextItem(
                            id: id,
                            name: name,
                            content: hostSkill.content,
                            description: "\(tr("chat.host_skill.description_prefix", "From Web host.", comment: "Prefix for host skill description")) \(hostSkill.description ?? "")".trimmingCharacters(in: .whitespacesAndNewlines),
                            enabled: hostSkill.enabled ?? true,
                            packageReference: hostSkill.packageReference
                        )
                    }
                currentHostUploadedDocuments = settings.uploaded_documents
                    .filter { !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                    .map { hostDocument in
                        let name = hostDocument.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? tr("chat.host_document.default_name", "Host Document", comment: "Fallback host document name")
                            : hostDocument.name.trimmingCharacters(in: .whitespacesAndNewlines)
                        let key = name.lowercased()
                        let id = hostDocumentIDsByName[key] ?? UUID()
                        hostDocumentIDsByName[key] = id
                        return UserUploadedContextItem(
                            id: id,
                            name: name,
                            content: hostDocument.content,
                            description: "\(tr("chat.host_document.description_prefix", "From Web host.", comment: "Prefix for host document description")) \(hostDocument.description ?? hostDocument.kind ?? "")".trimmingCharacters(in: .whitespacesAndNewlines),
                            enabled: hostDocument.enabled ?? true
                        )
                    }
                currentHostMCPServers = settings.mcp_servers
                    .map { hostServer in
                        let endpoint = hostServer.endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
                        let name = hostServer.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                            ? tr("chat.host_mcp.default_name", "Host MCP Server", comment: "Fallback host MCP server name")
                            : hostServer.name.trimmingCharacters(in: .whitespacesAndNewlines)
                        let key = hostServer.serverID.lowercased()
                        let id = hostMCPServerIDsByIdentity[key] ?? UUID()
                        hostMCPServerIDsByIdentity[key] = id
                        return UserMCPServer(
                            id: id,
                            name: name,
                            endpoint: endpoint,
                            description: "\(tr("chat.host_mcp.description_prefix", "From Web host.", comment: "Prefix for host MCP server description")) \(hostServer.description ?? "")".trimmingCharacters(in: .whitespacesAndNewlines),
                            enabled: hostServer.enabled ?? true,
                            serverID: hostServer.serverID,
                            availability: hostServer.availability,
                            protocolVersion: hostServer.protocolVersion,
                            tools: hostServer.tools,
                            resources: hostServer.resources,
                            resourceTemplates: hostServer.resourceTemplates,
                            prompts: hostServer.prompts
                        )
                    }
                hostSkillsLastSuccessKey = requestKey
                hostSkillsLastSuccessAt = Date()
                hostSkillsLastFailureKey = nil
                hostSkillsLastFailureAt = nil
                hostConnectionPhase = .connected
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled, hostSkillsRequestID == requestID else { return }
                hostSkillsLastFailureKey = requestKey
                hostSkillsLastFailureAt = Date()
                clearHostResources()
                hostConnectionPhase = .unavailable
                container.logger.log(.warn, "ChatView", "Failed to load host skills", metadata: ["error": error.localizedDescription])
            }
        }
    }
}

private struct IOSV2UserQuestionCard: View {
    @Environment(\.colorScheme) private var colorScheme
    let prompt: ChatManager.V2UserQuestionPrompt
    let onRespond: (String, String?) async throws -> Void
    @State private var answerText: String = ""
    @State private var isSubmitting = false
    @State private var submissionError: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "questionmark.bubble.fill")
                    .font(.system(size: 13, weight: .semibold)).foregroundStyle(DesignTokens.contentColor)
                    .frame(width: 28, height: 28)
                    .background(DesignTokens.choiceFillColor, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 9, style: .continuous).strokeBorder(DesignTokens.borderColor, lineWidth: 1))
                Text(prompt.question)
                    .font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true).padding(.top, 3)
            }
            if !prompt.options.isEmpty {
                VStack(spacing: 8) {
                    ForEach(Array(prompt.options.enumerated()), id: \.offset) { _, option in
                        Button { NolaHaptics.selection(); submitAnswer(option) } label: {
                            HStack(spacing: 10) {
                                Text(option).font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor).multilineTextAlignment(.leading)
                                Spacer(minLength: 8)
                                Image(systemName: "arrow.up.right").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                            }
                            .padding(.horizontal, 14).padding(.vertical, 12)
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(DesignTokens.choiceFillColor))
                            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(DesignTokens.borderColor, lineWidth: 1))
                            .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                        }
                        .buttonStyle(.nolaTactileControl).disabled(isSubmitting)
                    }
                }
            }
            VStack(alignment: .leading, spacing: 10) {
                TextField(NSLocalizedString("chat.v2.question.placeholder", value: "Type your answer...", comment: "V2 user question answer placeholder"), text: $answerText)
                    .nolaInputFieldSurface().disabled(isSubmitting)
                HStack(spacing: 10) {
                    Spacer(minLength: 0)
                    Button { submitAnswer(nil) } label: {
                        Text(NSLocalizedString("chat.v2.question.skip", value: "Skip", comment: "Skip V2 user question"))
                            .font(.subheadline.weight(.medium)).padding(.horizontal, 16)
                    }
                    .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 12)).disabled(isSubmitting)
                    Button {
                        let trimmed = answerText.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !trimmed.isEmpty else { return }
                        submitAnswer(trimmed, clearInput: true)
                    } label: {
                        Text(NSLocalizedString("chat.v2.question.submit", value: "Submit", comment: "Submit V2 user question answer"))
                            .font(.subheadline.weight(.semibold)).padding(.horizontal, 18)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
                    .disabled(isSubmitting || answerText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            if isSubmitting { ProgressView().controlSize(.small) }
            if let submissionError { Text(submissionError).font(.caption).foregroundStyle(DesignTokens.dangerColor) }
        }
        .padding(16)
        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(DesignTokens.glassRimColor(for: colorScheme), lineWidth: 1))
        .accessibilityIdentifier("chat.v2.userQuestionCard")
    }

    private func submitAnswer(_ answer: String?, clearInput: Bool = false) {
        guard !isSubmitting else { return }
        isSubmitting = true
        submissionError = nil
        Task {
            defer { isSubmitting = false }
            do {
                try await onRespond(prompt.requestID, answer)
                if clearInput {
                    answerText = ""
                }
            } catch {
                submissionError = error.localizedDescription
            }
        }
    }
}

private struct IOSConversationAccessSheet: View {
    let owner: UUID
    let runtime: IOSApplicationRuntime
    let store: (any ConversationStore)?
    let sources: [URLDataSource]
    let disclosesToCloud: Bool
    let remote: Bool
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.scenePhase) private var scenePhase
    @State private var requestingSource: DataSourceType?
    @State private var systemPermission: [DataSourceType: AuthorizationStatus] = [:]
    @State private var permissionFailureSource: DataSourceType?
    @State private var blocked: Set<String>?
    @State private var systemSources: IOSConversationAccess.SystemSources?
    @State private var selections: [String: IOSCanonicalDataSourceContextSelection] = [:]
    @State private var failure: String?

    var body: some View {
        NavigationStack {
            Form {
                if remote {
                    Label(String(localized: "chat.access.host"), systemImage: "desktopcomputer")
                } else {
                    Section(String(localized: "chat.access.tools")) {
                        ForEach(IOSConversationAccess.allCases) { group in
                            Toggle(NSLocalizedString("chat.access." + group.rawValue, comment: ""), isOn: Binding(
                                get: { blocked.map { !$0.contains(group.rawValue) } ?? false },
                                set: { allowed in
                                    do {
                                        blocked = try IOSConversationAccess.policy(owner.uuidString, runtime: runtime,
                                            change: (group, allowed)).blocked
                                        try reloadSources()
                                        failure = nil
                                    } catch { failure = error.localizedDescription }
                                }))
                                .disabled(blocked == nil)
                                .listRowInsets(EdgeInsets(top: 2, leading: 16, bottom: 2, trailing: 16))
                                .accessibilityIdentifier("chat.access." + group.rawValue)
                        }
                    }
                    Section(String(localized: "chat.access.sources")) {
                        ForEach(DataSourceType.systemSources, id: \.self) { type in
                            let key = type.conversationSourceKey
                            sourceToggle(type.displayName, key: key, allowed: systemSources?.allowed.contains(key) == true, systemType: type)
                                .disabled(systemSources?.selectable.contains(key) != true && systemSources?.allowed.contains(key) != true)
                            if permissionFailureSource == type, let failure {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(failure).foregroundStyle(.secondary)
                                    Button(L10n.string("permission.go_to_settings")) { container.openAppSettings() }
                                        .accessibilityIdentifier("chat.access.open_system_settings")
                                }
                            }
                            if systemSources?.allowed.contains(key) == true,
                               let status = systemPermission[type], status != .authorized || (type == .health && !container.healthDataSourceEnabled) {
                                if status == .denied || status == .insufficient || status == .restricted || (type == .health && container.healthDataSourceEnabled && HealthDataSource.hasCompletedAuthorizationRequest) {
                                    Button(L10n.string("permission.go_to_settings")) { container.openAppSettings() }
                                } else {
                                    Button(NSLocalizedString("data_sources.runtime.action.allow", value: "Allow access", comment: "Allow data source access action")) {
                                        requestSource(type, key: key)
                                    }.disabled(requestingSource != nil)
                                }
                            }
                        }
                        ForEach(sources) { source in
                            let key = source.id.uuidString
                            sourceToggle(source.name, key: key, allowed: selections[key]?.enabled == true)
                                .disabled(selections[key]?.canSelect != true)
                        }
                    }.disabled(blocked == nil)
                }
                if permissionFailureSource == nil, let failure { Text(failure).foregroundStyle(.red) }
            }
            .toggleStyle(IOSAccessRowToggleStyle())
            .navigationTitle(Text("chat.access.title"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L10n.close) { dismiss() } } }
            .task(id: scenePhase) {
                if scenePhase == .active, !remote { await refreshSystemPermissions() }
            }
            .task(id: owner) {
                guard !remote else { return }
                do {
                    try reloadSources()
                    blocked = try IOSConversationAccess.policy(owner.uuidString, runtime: runtime).blocked
                } catch { failure = error.localizedDescription }
            }
        }
    }

    private func reloadSources() throws {
        systemSources = try IOSConversationAccess.systemSources(owner.uuidString, runtime: runtime)
        let resolved = try runtime.resolveDataSources(conversationID: owner.uuidString,
            nowMs: Int64(Date().timeIntervalSince1970 * 1_000), disclosesToCloud: disclosesToCloud)
        selections = Dictionary(uniqueKeysWithValues: resolved.map { ($0.sourceID, $0) })
    }

    private func refreshSystemPermissions() async {
        var statuses = DataSourcePermissionManager.shared.checkAllPermissions()
        statuses[.health] = await container.sourceReadPermission(.health)
        systemPermission = statuses
    }

    private func requestSource(_ type: DataSourceType, key: String) {
        guard requestingSource == nil else { return }
        requestingSource = type
        Task { @MainActor in
            defer { requestingSource = nil }
            do {
                let ready = try await container.requestSourceReadAccess(type)
                await refreshSystemPermissions()
                guard ready else {
                    failure = String(format: NSLocalizedString("data_source_detail.permission_alert.message_format", comment: ""), type.displayName)
                    permissionFailureSource = type
                    return
                }
                saveSelection(key, allowed: true)
            } catch {
                failure = error.localizedDescription
                permissionFailureSource = type
            }
        }
    }

    private func saveSelection(_ key: String, allowed: Bool) {
        do {
            guard let store = store as? LocalConversationStore else { throw IOSApplicationRuntimeError.invalidResponse }
            try store.setSourceSelection(owner: owner, source: key, allowed: allowed)
            try reloadSources()
            failure = nil
            permissionFailureSource = nil
        } catch { failure = error.localizedDescription }
    }

    private func sourceToggle(_ name: String, key: String, allowed: Bool, systemType: DataSourceType? = nil) -> some View {
        Toggle(name, isOn: Binding(get: { allowed }, set: { value in
            if value, let type = systemType,
               systemPermission[type] != .authorized || (type == .health && !container.healthDataSourceEnabled) {
                requestSource(type, key: key)
            } else {
                saveSelection(key, allowed: value)
            }
        }))
        .disabled(systemType != nil && requestingSource != nil)
        .listRowInsets(EdgeInsets(top: 2, leading: 16, bottom: 2, trailing: 16))
        .accessibilityIdentifier("chat.access.source." + key)
    }
}

private struct IOSAccessRowToggleStyle: ToggleStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button {
            configuration.isOn.toggle()
        } label: {
            HStack {
                configuration.label.foregroundStyle(.primary)
                Spacer()
                Toggle("", isOn: .constant(configuration.isOn))
                    .labelsHidden().toggleStyle(.switch).tint(DesignTokens.switchTintColor)
                    .allowsHitTesting(false).accessibilityHidden(true)
            }
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityRepresentation {
            Toggle(isOn: configuration.$isOn) { configuration.label }.toggleStyle(.switch)
        }
    }
}

struct IOSHostWorkspacePickerSheet: View {
    enum Tab: Int, CaseIterable, Identifiable {
        case workspace = 0
        case models = 1
        var id: Int { rawValue }
    }

    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    let hostDisplayName: String
    let isHostOnline: Bool
    let baseURL: URL
    let token: String
    let pinnedCertificateSHA256: String?
    let conversationId: String
    let currentWorkspaceRoot: String?
    let isScratchWorkspace: Bool
    let hostModels: [WebAgentProvider.HostAgentSettings.HostModelProfile]
    let defaultModelProfileID: String?
    let defaultModelID: String?
    let currentModelOverride: String?
    let initialTab: Tab
    let onWorkspaceUpdated: (String, Bool) -> Void
    let onModelUpdated: ((WebAgentProvider.HostAgentSettings.HostModelProfile, String?) -> Void)?

    @State private var selectedTab: Tab
    @State private var listing: IOSHostWorkspaceDirectoryListing?
    @State private var activeWorkspacePath: String?
    @State private var activeIsScratch: Bool
    @State private var activeModelOverride: String?
    @State private var showCustomPathInput = false
    @State private var customPathDraft = ""
    @State private var isLoading = false
    @State private var isUpdating = false
    @State private var switchingModelID: String?
    @State private var errorMessage: String?

    init(
        hostDisplayName: String,
        isHostOnline: Bool = true,
        baseURL: URL,
        token: String,
        pinnedCertificateSHA256: String?,
        conversationId: String,
        currentWorkspaceRoot: String?,
        isScratchWorkspace: Bool,
        hostModels: [WebAgentProvider.HostAgentSettings.HostModelProfile],
        defaultModelProfileID: String?,
        defaultModelID: String?,
        currentModelOverride: String? = nil,
        initialTab: Tab = .workspace,
        onWorkspaceUpdated: @escaping (String, Bool) -> Void,
        onModelUpdated: ((WebAgentProvider.HostAgentSettings.HostModelProfile, String?) -> Void)? = nil
    ) {
        self.hostDisplayName = hostDisplayName
        self.isHostOnline = isHostOnline
        self.baseURL = baseURL
        self.token = token
        self.pinnedCertificateSHA256 = pinnedCertificateSHA256
        self.conversationId = conversationId
        self.currentWorkspaceRoot = currentWorkspaceRoot
        self.isScratchWorkspace = isScratchWorkspace
        self.hostModels = hostModels
        self.defaultModelProfileID = defaultModelProfileID
        self.defaultModelID = defaultModelID
        self.currentModelOverride = currentModelOverride
        self.initialTab = initialTab
        self.onWorkspaceUpdated = onWorkspaceUpdated
        self.onModelUpdated = onModelUpdated
        _selectedTab = State(initialValue: initialTab)
        _activeWorkspacePath = State(initialValue: currentWorkspaceRoot)
        _activeIsScratch = State(initialValue: isScratchWorkspace)
        _activeModelOverride = State(initialValue: currentModelOverride)
    }

    private func isDefaultModel(_ profile: WebAgentProvider.HostAgentSettings.HostModelProfile) -> Bool {
        if let defaultModelProfileID, !defaultModelProfileID.isEmpty, profile.id == defaultModelProfileID {
            return true
        }
        if let defaultModelID, !defaultModelID.isEmpty, profile.modelName == defaultModelID {
            return true
        }
        return false
    }

    private func isSelectedModel(_ profile: WebAgentProvider.HostAgentSettings.HostModelProfile) -> Bool {
        if let activeModelOverride = activeModelOverride?.trimmingCharacters(in: .whitespacesAndNewlines),
           !activeModelOverride.isEmpty {
            return profile.id == activeModelOverride || profile.modelName == activeModelOverride
        }
        return isDefaultModel(profile)
    }

    private func tabButton(_ tab: Tab, title: String) -> some View {
        let isSelected = selectedTab == tab
        let primaryForeground = colorScheme == .dark ? Color.white : Color(red: 17 / 255, green: 17 / 255, blue: 19 / 255)
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.62) : Color(red: 69 / 255, green: 69 / 255, blue: 78 / 255)
        return Button {
            selectedTab = tab
            errorMessage = nil
        } label: {
            VStack(spacing: 8) {
                Text(title)
                    .font(.subheadline.weight(isSelected ? .semibold : .medium))
                    .foregroundStyle(isSelected ? primaryForeground : secondaryForeground)
                    .lineLimit(1)
                Rectangle()
                    .fill(isSelected ? primaryForeground : Color.clear)
                    .frame(height: 2)
            }
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier(tab == .workspace ? "chat.host_sheet.tab.workspace" : "chat.host_sheet.tab.models")
    }

    private var hairlineBottom: some View {
        Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5)
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    tabButton(.workspace, title: NSLocalizedString("chat.host_sheet.tab.directory", value: "Directory", comment: "Host sheet directory tab"))
                    tabButton(.models, title: NSLocalizedString("chat.host_sheet.tab.models", value: "Host Models", comment: "Host sheet models tab"))
                }
                .padding(.top, 8)
                .overlay(alignment: .bottom) { hairlineBottom }

                HStack(spacing: 6) {
                    Text(NSLocalizedString("chat.host_sheet.current_host_prefix", value: "Current Host:", comment: "Current host strip prefix")).foregroundStyle(.secondary)
                    Text(hostDisplayName).fontWeight(.semibold).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail)
                    Circle().fill(isHostOnline ? DesignTokens.successColor : Color.secondary).frame(width: 7, height: 7)
                    Spacer(minLength: 0)
                }
                .font(.caption).padding(.horizontal, 16).padding(.vertical, 10)
                .overlay(alignment: .bottom) { hairlineBottom }

                if let errorMessage, !errorMessage.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                        Text(errorMessage).font(.footnote).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 16).padding(.vertical, 10).background(Color.red.opacity(0.10))
                }

                if selectedTab == .workspace { workspaceTabContent } else { modelsTabContent }
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { dismiss() } } }
            .task(id: selectedTab) {
                guard selectedTab == .workspace, listing == nil else { return }
                await loadDirectories(path: nil)
            }
        }
        .presentationDetents([.medium, .large])
    }

    private var workspaceTabContent: some View {
        List {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .center, spacing: 10) {
                        Image(systemName: "folder").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                        Text(activeWorkspacePath ?? listing?.default_workspace_dir ?? baseURL.absoluteString)
                            .font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                            .textSelection(.enabled).lineLimit(2).truncationMode(.middle)
                        Spacer(minLength: 4)
                        Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                    }
                    if activeIsScratch {
                        HStack(spacing: 6) {
                            Text(NSLocalizedString("model.host.workspace.sandbox", value: "Sandbox", comment: "Sandbox workspace badge"))
                                .font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.warningColor)
                                .padding(.horizontal, 7).padding(.vertical, 2)
                                .background(DesignTokens.warningColor.opacity(0.14), in: Capsule())
                            Text(NSLocalizedString("chat.host_workspace.sandbox_note", value: "Isolated scratch directory", comment: "Scratch workspace note"))
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                }
                .padding(14)
                .background(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).fill(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.14 : 0.08)))
                .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
                .listRowInsets(EdgeInsets(top: 6, leading: 16, bottom: 6, trailing: 16))
                .listRowBackground(Color.clear)

                Button { Task { await applyWorkspace("default") } } label: {
                    Label(NSLocalizedString("chat.host_workspace.reset_default", value: "Reset to default", comment: "Reset host workspace to default"),
                          systemImage: "arrow.counterclockwise").font(.subheadline)
                }
                .disabled(isUpdating).accessibilityIdentifier("chat.host_workspace.reset_default")
            }

            if let recent = listing?.recent_workspaces, !recent.isEmpty {
                Section {
                    ForEach(recent, id: \.self) { path in
                        let lastComp = URL(fileURLWithPath: path).lastPathComponent
                        Button { Task { await applyWorkspace(path) } } label: {
                            HStack(spacing: 10) {
                                Image(systemName: "clock").font(.caption).foregroundStyle(.secondary)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(lastComp.isEmpty ? path : lastComp).font(.subheadline).foregroundStyle(.primary).lineLimit(1)
                                    Text(IOSPairedHostRoster.abbreviateWorkspacePath(path)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                                }
                                Spacer(minLength: 4)
                                if activeWorkspacePath == path {
                                    Image(systemName: "checkmark").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                                }
                            }
                        }
                        .disabled(isUpdating)
                    }
                } header: {
                    Text(NSLocalizedString("chat.host_workspace.recent_section", value: "Recent Directories", comment: "Recent host directories section"))
                }
            }

            Section {
                if let currentPath = listing?.path, !currentPath.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 6) {
                            Image(systemName: "folder.fill")
                                .font(.caption)
                                .foregroundStyle(DesignTokens.primaryColor)
                            Text(IOSPairedHostRoster.abbreviateWorkspacePath(currentPath))
                                .font(.caption.monospaced())
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                                .truncationMode(.middle)
                        }
                        HStack(spacing: 10) {
                            Button {
                                Task { await loadDirectories(path: listing?.parent) }
                            } label: {
                                Label(
                                    NSLocalizedString("chat.host_workspace.up", value: "Up", comment: "Go up one directory"),
                                    systemImage: "arrow.up.left"
                                )
                                .font(.caption.weight(.medium))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(Color.primary.opacity(0.07), in: Capsule(style: .continuous))
                            }
                            .buttonStyle(.borderless)
                            .disabled(isLoading || isUpdating)
                            .accessibilityIdentifier("chat.host_workspace.up")

                            Spacer(minLength: 4)

                            Button {
                                Task { await applyWorkspace(currentPath) }
                            } label: {
                                Text(NSLocalizedString("chat.host_workspace.use_this", value: "Use this directory", comment: "Use current browsed directory"))
                                    .font(.caption.weight(.semibold))
                                    .foregroundStyle(DesignTokens.onActionColor)
                                    .padding(.horizontal, 12)
                                    .padding(.vertical, 6)
                                    .background(DesignTokens.primaryColor, in: Capsule(style: .continuous))
                            }
                            .buttonStyle(.borderless)
                            .disabled(isUpdating)
                            .accessibilityIdentifier("chat.host_workspace.use_this")
                        }
                    }
                    .padding(.vertical, 4)
                }

                if isLoading {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(NSLocalizedString("chat.host_workspace.loading", value: "Loading directories…", comment: "Loading host directories"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                } else if let entries = listing?.entries, !entries.isEmpty {
                    ForEach(entries) { entry in
                        HStack(spacing: 8) {
                            Button { Task { await loadDirectories(path: entry.path) } } label: {
                                HStack(spacing: 8) {
                                    Image(systemName: entry.is_root ? "externaldrive.fill" : "folder.fill").foregroundStyle(DesignTokens.primaryColor)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(entry.name).font(.subheadline).foregroundStyle(.primary).lineLimit(1)
                                        if entry.is_root {
                                            Text(IOSPairedHostRoster.abbreviateWorkspacePath(entry.path)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                                        }
                                    }
                                    Spacer(minLength: 4)
                                    Image(systemName: "chevron.right").font(.caption2).foregroundStyle(.tertiary)
                                }
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.borderless).disabled(isLoading || isUpdating)

                            Button { Task { await applyWorkspace(entry.path) } } label: {
                                Text(NSLocalizedString("chat.host_workspace.select", value: "Use", comment: "Select workspace directory"))
                                    .font(.caption.weight(.medium))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 5)
                                    .background(Color.primary.opacity(0.07), in: Capsule(style: .continuous))
                            }
                            .buttonStyle(.borderless).disabled(isUpdating)
                        }
                    }
                } else {
                    Text(NSLocalizedString("chat.host_workspace.empty_dirs", value: "No shareable directories available. Configure shared root directories on your Host.", comment: "No shareable directories available"))
                        .font(.caption).foregroundStyle(.secondary)
                }

                Button {
                    showCustomPathInput.toggle()
                    if showCustomPathInput && customPathDraft.isEmpty { customPathDraft = activeWorkspacePath ?? "" }
                } label: {
                    HStack(spacing: 8) {
                        Image(systemName: "folder.badge.plus").foregroundStyle(DesignTokens.primaryColor)
                        Text(NSLocalizedString("chat.host_workspace.custom_path", value: "Custom path…", comment: "Custom workspace path row")).font(.subheadline).foregroundStyle(.primary)
                        Spacer()
                        Image(systemName: showCustomPathInput ? "chevron.up" : "chevron.down").font(.caption2).foregroundStyle(.secondary)
                    }
                }
                .accessibilityIdentifier("chat.host_workspace.custom_path")

                if showCustomPathInput {
                    HStack(spacing: 8) {
                        TextField(NSLocalizedString("chat.host_workspace.custom_path_placeholder", value: "/path/to/workspace", comment: "Custom workspace path placeholder"), text: $customPathDraft)
                            .textInputAutocapitalization(.never).autocorrectionDisabled().font(.subheadline)
                            .accessibilityIdentifier("chat.host_workspace.custom_path_field")
                        Button {
                            let trimmed = customPathDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                            guard !trimmed.isEmpty else { return }
                            Task { await applyWorkspace(trimmed) }
                        } label: {
                            Text(NSLocalizedString("chat.host_workspace.apply", value: "Apply", comment: "Apply custom workspace path"))
                                .font(.subheadline.weight(.semibold))
                                .padding(.horizontal, 14)
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
                        .disabled(isUpdating || customPathDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("chat.host_workspace.custom_path_apply")
                    }
                }
            } header: {
                Text(NSLocalizedString("chat.host_workspace.browse_section", value: "Shareable Directories", comment: "Shareable host directories section"))
            } footer: {
                Text(NSLocalizedString("chat.host_workspace.scope_footer", value: "Switching directory only affects the current conversation and does not change other sessions' workspaces.", comment: "Workspace switch conversation scope footer"))
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    private var modelsTabContent: some View {
        List {
            Section {
                if hostModels.isEmpty {
                    Text(NSLocalizedString("model.host.models.empty", value: "No models configured on this Host yet.", comment: "No host models configured"))
                        .font(.subheadline).foregroundStyle(.secondary)
                } else {
                    ForEach(hostModels) { profile in
                        let selected = isSelectedModel(profile)
                        let isSwitching = switchingModelID == profile.id
                        Button { Task { await applyModelOverride(profile) } } label: {
                            HStack(spacing: 10) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(profile.displayName).font(.subheadline.weight(selected ? .semibold : .regular)).foregroundStyle(.primary).lineLimit(1)
                                    if let provider = profile.provider, !provider.isEmpty {
                                        Text(provider).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                                    }
                                }
                                Spacer(minLength: 4)
                                if isDefaultModel(profile) {
                                    Text(NSLocalizedString("model.host.models.default_badge", value: "Default", comment: "Default host model badge"))
                                        .font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                                        .padding(.horizontal, 7).padding(.vertical, 2)
                                        .background(DesignTokens.primaryColor.opacity(0.12), in: Capsule())
                                }
                                if isSwitching { ProgressView().controlSize(.small) }
                                else if selected { Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor) }
                            }
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain).disabled(switchingModelID != nil)
                        .accessibilityIdentifier("chat.host_sheet.model.\(profile.id)")
                    }
                }
            } footer: {
                Text(NSLocalizedString("chat.host_sheet.models_footer", value: "Selecting a Host model applies to the current conversation.", comment: "Host model selection footer"))
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
    }

    @MainActor
    private func loadDirectories(path: String?) async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let result = try await WebAgentProvider.fetchWorkspaceDirectories(
                baseURL: baseURL,
                token: token,
                path: path,
                pinnedCertificateSHA256: pinnedCertificateSHA256
            )
            guard !Task.isCancelled else { return }
            listing = result
            if activeWorkspacePath == nil, let def = result.default_workspace_dir {
                activeWorkspacePath = def
                activeIsScratch = result.is_scratch_workspace
            }
        } catch {
            guard !Task.isCancelled else { return }
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func applyWorkspace(_ targetPath: String) async {
        isUpdating = true
        errorMessage = nil
        defer { isUpdating = false }
        do {
            let updated = try await WebAgentProvider.updateConversationWorkspace(
                baseURL: baseURL,
                token: token,
                conversationId: conversationId,
                workspaceRoot: targetPath,
                pinnedCertificateSHA256: pinnedCertificateSHA256
            )
            activeWorkspacePath = updated.workspaceRoot
            activeIsScratch = updated.isScratch
            onWorkspaceUpdated(updated.workspaceRoot, updated.isScratch)
            dismiss()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func applyModelOverride(_ profile: WebAgentProvider.HostAgentSettings.HostModelProfile) async {
        switchingModelID = profile.id
        errorMessage = nil
        defer { switchingModelID = nil }
        let targetID = profile.id.isEmpty ? profile.modelName : profile.id
        do {
            let resolved = try await WebAgentProvider.updateConversationModelOverride(
                baseURL: baseURL,
                token: token,
                conversationId: conversationId,
                modelOverride: targetID,
                pinnedCertificateSHA256: pinnedCertificateSHA256
            )
            activeModelOverride = resolved ?? targetID
            onModelUpdated?(profile, activeModelOverride)
            dismiss()
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

private struct IOSRuntimePickerSheetView: View {
    @Environment(\.colorScheme) private var colorScheme
    let backends: [WebAgentProvider.HostAgentSettings.ExecutionBackend]
    let currentExecutionBackend: String
    @Binding var selectedExternalModelID: String
    @Binding var selectedReasoningEffort: String
    let accentForBackend: (String) -> Color
    let onSelectBackend: (String) -> Void
    let onSelectModel: (String) -> Void
    let onSelectReasoningEffort: (String) -> Void
    let onDismiss: () -> Void

    private var activeBackend: WebAgentProvider.HostAgentSettings.ExecutionBackend? {
        backends.first(where: { $0.id == currentExecutionBackend })
    }

    private var isExternal: Bool {
        currentExecutionBackend != "nola"
    }

    private var activeModels: [WebAgentProvider.HostAgentSettings.ExecutionBackend.Model] {
        activeBackend?.models ?? []
    }

    private var activeModel: WebAgentProvider.HostAgentSettings.ExecutionBackend.Model? {
        activeModels.first(where: { $0.id == selectedExternalModelID })
            ?? activeModels.first(where: { $0.id == activeBackend?.default_model_id })
            ?? activeModels.first
    }

    var body: some View {
        let tone = accentForBackend(currentExecutionBackend)
        let efforts = activeModel?.reasoning_efforts ?? []
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    engineSection
                    if isExternal && !activeModels.isEmpty {
                        modelSection(tone: tone)
                    }
                    if isExternal && !efforts.isEmpty {
                        effortSection(efforts: efforts, tone: tone)
                    }
                }
                .padding(16)
            }
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            .presentationBackground(DesignTokens.backgroundColor)
            .navigationTitle(String(localized: "chat.execution_unit.choose"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(String(localized: "common.done"), action: onDismiss)
                }
            }
        }
    }

    private var engineSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(String(localized: "chat.execution_unit.choose"))
                .font(.footnote.weight(.semibold))
                .foregroundStyle(DesignTokens.secondaryContentColor)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(backends) { backend in
                        engineChip(backend)
                    }
                }
            }
        }
    }

    private func engineChip(_ backend: WebAgentProvider.HostAgentSettings.ExecutionBackend) -> some View {
        let isSelected = backend.id == currentExecutionBackend
        let isAvailable = backend.availabilityState == .available
        let tone = accentForBackend(backend.id)
        let primaryForeground = colorScheme == .dark ? Color.white : Color(red: 17 / 255, green: 17 / 255, blue: 19 / 255)
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.62) : Color(red: 69 / 255, green: 69 / 255, blue: 78 / 255)
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            withAnimation(.spring(response: 0.3, dampingFraction: 0.84)) { onSelectBackend(backend.id) }
        } label: {
            HStack(spacing: 6) {
                Circle().fill(isAvailable ? tone : secondaryForeground.opacity(0.4)).frame(width: 6, height: 6)
                Text(backend.display_name).font(.subheadline.weight(isSelected ? .semibold : .regular)).foregroundStyle(primaryForeground)
                if let ver = backend.version, !ver.isEmpty, backend.id != "nola" {
                    Text("v\(ver)").font(.caption2.monospaced()).foregroundStyle(secondaryForeground)
                }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(isSelected ? tone.opacity(0.14) : (colorScheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.05)), in: Capsule())
            .overlay(Capsule().stroke(isSelected ? tone.opacity(0.4) : Color.clear, lineWidth: 1))
        }
        .buttonStyle(.plain).disabled(!isAvailable).opacity(isAvailable ? 1 : 0.45)
    }

    private func modelSection(tone: Color) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(String(localized: "chat.host_workspace.models_section"))
                .font(.footnote.weight(.semibold))
                .foregroundStyle(DesignTokens.secondaryContentColor)
            VStack(spacing: 6) { ForEach(activeModels) { modelRow($0, tone: tone) } }
        }
    }

    private func modelRow(_ m: WebAgentProvider.HostAgentSettings.ExecutionBackend.Model, tone: Color) -> some View {
        let selected = selectedExternalModelID == m.id || (selectedExternalModelID.isEmpty && m.id == activeBackend?.default_model_id)
        let primaryForeground = colorScheme == .dark ? Color.white : Color(red: 17 / 255, green: 17 / 255, blue: 19 / 255)
        let secondaryForeground = colorScheme == .dark ? Color.white.opacity(0.62) : Color(red: 69 / 255, green: 69 / 255, blue: 78 / 255)
        let unselectedFill = colorScheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.04)
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) { selectedExternalModelID = m.id }
            onSelectModel(m.id)
        } label: {
            HStack {
                Text(m.display_name)
                    .font(.subheadline.weight(selected ? .semibold : .regular))
                    .foregroundStyle(primaryForeground)
                Spacer()
                if let ctx = m.context_window, ctx > 0 {
                    Text("\(ctx / 1000)k")
                        .font(.caption.monospaced())
                        .foregroundStyle(secondaryForeground)
                }
                if selected { Image(systemName: "checkmark.circle.fill").foregroundStyle(tone) }
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .background(selected ? tone.opacity(0.14) : unselectedFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        }
        .buttonStyle(.plain)
    }

    private func effortSection(efforts: [String], tone: Color) -> some View {
        let defaultEff = activeBackend?.default_reasoning_effort ?? activeModel?.default_reasoning_effort
        let effectiveSelected = selectedReasoningEffort.trimmingCharacters(in: .whitespacesAndNewlines)
        let primaryForeground = colorScheme == .dark ? Color.white : Color(red: 17 / 255, green: 17 / 255, blue: 19 / 255)
        let unselectedFill = colorScheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.05)
        return VStack(alignment: .leading, spacing: 8) {
            Text(String(localized: "reasoning.effort.title", table: "Reasoning"))
                .font(.footnote.weight(.semibold))
                .foregroundStyle(DesignTokens.secondaryContentColor)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(efforts, id: \.self) { level in
                        let isSelected = !effectiveSelected.isEmpty
                            ? effectiveSelected.caseInsensitiveCompare(level) == .orderedSame
                            : (defaultEff?.caseInsensitiveCompare(level) == .orderedSame)
                        Button {
                            UIImpactFeedbackGenerator(style: .light).impactOccurred()
                            withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) { selectedReasoningEffort = level }
                            onSelectReasoningEffort(level)
                        } label: {
                            Text(ReasoningEffortPresentation.label(level))
                                .font(.caption.weight(isSelected ? .semibold : .regular))
                                .foregroundStyle(isSelected ? tone : primaryForeground)
                                .padding(.horizontal, 12).padding(.vertical, 7)
                                .background(isSelected ? tone.opacity(0.14) : unselectedFill, in: Capsule())
                                .overlay(Capsule().stroke(isSelected ? tone.opacity(0.4) : Color.clear, lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }
}

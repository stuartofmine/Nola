// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ChatView logic in the iOS UI layer.
// - Interfaces:
//   - ChatView
// - APIs:
//   - none
//
import SwiftUI
import os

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
        if case .error(let text) = state, self.conversationID == conversationID, message == text { return }
        self.conversationID = conversationID
        if case .error(let message) = state { occurrenceID = UUID(); self.message = message }
        else { occurrenceID = nil; message = nil }
    }

    @discardableResult
    mutating func dismiss(occurrenceID: UUID, conversationID: UUID?) -> Bool {
        guard self.occurrenceID == occurrenceID, self.conversationID == conversationID else { return false }
        self.occurrenceID = nil; message = nil; return true
    }

    mutating func clear() { occurrenceID = nil; message = nil }
}

/// Submission owns its optimistic turn until the store publishes those IDs.
enum ChatSubmissionPresentationPolicy {
    static func merging(persisted: [ChatMessage], submitted: [ChatMessage]) -> [ChatMessage] {
        let persistedIDs = Set(persisted.map(\.id))
        return persisted + submitted.filter { !persistedIDs.contains($0.id) }
    }
    static func activeAssistant(submitted: UUID?, persisted: [ChatMessage]) -> UUID? {
        submitted ?? persisted.last(where: \.isCanonicalLive)?.id
    }
    static func pendingSubmission(_ submitted: [ChatMessage]?, persisted: [ChatMessage], conversationExists: Bool = true) -> [ChatMessage]? {
        guard conversationExists, let submitted else { return nil }
        let persistedIDs = Set(persisted.map(\.id))
        return submitted.allSatisfy { persistedIDs.contains($0.id) } ? nil : submitted
    }
}

extension Publisher {
    func coalescingChatFrames() -> AnyPublisher<Output, Failure> {
        throttle(for: .milliseconds(16), scheduler: DispatchQueue.main, latest: true).eraseToAnyPublisher()
    }
}

/// Lightweight O(1) identity for the message list so streaming token deltas never allocate `[UUID]`.
private struct MessageListIdentity: Equatable {
    let count: Int; let firstID: UUID?; let lastID: UUID?
    @MainActor init(_ slots: [ChatMessageSlot]) {
        count = slots.count
        firstID = slots.first?.message.id
        lastID = slots.last?.message.id
    }
}

/// A failed refresh cannot revoke an already confirmed transcript or borrow another owner's history.
struct ChatConversationLoadRecovery {
    struct Failure { let conversationID: UUID; let message: String }
    private(set) var confirmedConversationID: UUID?
    private(set) var failure: Failure?

    mutating func didLoad(_ conversationID: UUID) { confirmedConversationID = conversationID; failure = nil }
    mutating func retire() { confirmedConversationID = nil; failure = nil }
    mutating func didFail(_ conversationID: UUID, message: String, existing: [ChatMessage], submitted: [ChatMessage]) -> [ChatMessage] {
        failure = Failure(conversationID: conversationID, message: message)
        guard confirmedConversationID == conversationID else { confirmedConversationID = nil; return submitted }
        return existing
    }
}

// MARK: - Extracted Subviews

private struct ChatInspectorPreviewContent: View {
    let url: URL; let onClose: () -> Void
    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Divider()
                ChatAttachmentQuickLook(url: url).id(url).background(DesignTokens.backgroundColor).ignoresSafeArea(.container, edges: .bottom)
            }
            .background(DesignTokens.backgroundColor).navigationTitle(url.lastPathComponent).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(action: onClose) {
                        Image(systemName: "xmark").font(.body.weight(.semibold)).foregroundStyle(.secondary).frame(width: 44, height: 44).contentShape(Rectangle())
                    }.accessibilityLabel(L10n.close).accessibilityIdentifier("chat.inspector.preview.close")
                }
            }
        }.inspectorColumnWidth(min: 320, ideal: 380, max: 520)
    }
}

private struct ChatIMSearchSheetView: View {
    @Binding var searchText: String
    let messages: [ChatMessage]
    let onSelectMessage: (UUID) -> Void
    let onClose: () -> Void

    private var trimmedQuery: String { searchText.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var matchingMessages: [ChatMessage] {
        trimmedQuery.isEmpty ? [] : messages.filter { $0.content.localizedStandardContains(trimmedQuery) }
    }

    var body: some View {
        NavigationStack {
            List {
                Group {
                    Text("chat.search.loaded.scope").font(.caption).foregroundStyle(.secondary)
                    if !trimmedQuery.isEmpty && matchingMessages.isEmpty {
                        ContentUnavailableView.search(text: searchText).listRowBackground(Color.clear).listRowSeparator(.hidden)
                    } else {
                        ForEach(matchingMessages) { message in
                            Button { onSelectMessage(message.id) } label: {
                                Text(verbatim: message.content).font(.body).foregroundStyle(DesignTokens.contentColor)
                                    .lineLimit(4).frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                            }.buttonStyle(.plain)
                        }
                    }
                }.listRowBackground(DesignTokens.cardBackgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface().searchable(text: $searchText, prompt: Text("chat.search.loaded.title"))
            .navigationTitle(Text("chat.search.loaded.title")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close, action: onClose) } }
        }.toggleStyle(NolaSwitchToggleStyle())
    }
}

private struct ChatRemoteRunRecoveryBannerView: View {
    let remoteSubmissionPending: Bool
    let remoteRunObservationError: String?
    let canCancelRejectedUIQueue: Bool
    let onCancelPendingSubmission, onCancelRejectedUIQueue, onRetryObservation: () -> Void

    private var summaryText: String {
        if let message = remoteRunObservationError, !message.isEmpty { return message }
        return NSLocalizedString("chat.host.waiting_submission_confirmation", value: "Waiting for the Host to confirm the original submission. You may cancel it without resending.", comment: "Pending remote submission status explanation")
    }

    private func recoveryActionButton(_ key: String, value: String, comment: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(NSLocalizedString(key, value: value, comment: comment)).font(.caption.weight(.medium)).foregroundStyle(DesignTokens.primaryColor).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier(id)
    }

    var body: some View {
        HStack(spacing: 8) {
            let isErr = remoteRunObservationError != nil
            Image(systemName: isErr ? "exclamationmark.circle.fill" : "exclamationmark.triangle.fill")
                .font(.caption).foregroundStyle(isErr ? DesignTokens.dangerColor : DesignTokens.warningColor).accessibilityHidden(true)
            Text(summaryText).font(.caption).foregroundStyle(.secondary).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
            if remoteSubmissionPending {
                recoveryActionButton("chat.host.cancel_submission", value: "Cancel", comment: "Cancel without sending a new request", id: "chat.host.cancel_submission", action: onCancelPendingSubmission)
            }
            if remoteRunObservationError != nil {
                if canCancelRejectedUIQueue {
                    recoveryActionButton("a2ui.queue.cancel_rejected", value: "Remove", comment: "Cancel rejected UI queue action", id: "chat.ui.cancelRejectedQueue", action: onCancelRejectedUIQueue)
                }
                recoveryActionButton("chat.host.retry_observation", value: "Retry", comment: "Read the existing Host Run without new input", id: "chat.host.retry_observation", action: onRetryObservation)
            }
        }.padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4)
    }
}

struct ChatSubmissionErrorBanner: View {
    let message: String
    let onDismissPermissionError: (() -> Void)?
    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill").font(.system(size: 13)).foregroundStyle(DesignTokens.dangerColor).accessibilityHidden(true)
            Text(message).font(.caption).foregroundStyle(.primary.opacity(0.78)).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 4)
            if let onDismissPermissionError {
                Button(action: onDismissPermissionError) {
                    Image(systemName: "xmark").font(.caption).foregroundStyle(.primary.opacity(0.78)).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close"))
            }
        }.padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 6).accessibilityIdentifier("chat.permission.submission_error")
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
    let remoteRunObservationError, errorBannerMessage: String?
    let errorBannerOccurrenceID: UUID?
    let modelRecoveryNotice: String?
    let onRetryLoad: (UUID) -> Void
    let modelChoices: ChatModelChoices
    let onRenderErrorRecovery: (String, UUID) -> AnyView

    private var questionEditor: ChatManager.QuestionReplyEditor? {
        guard let currentConversationID, let execution = chatManager.selectedExecution,
              execution.currentConversationId == currentConversationID,
              let editor = execution.questionReplyEditor, editor.prompt == pendingV2UserQuestion else { return nil }
        return editor
    }
    private var hasInteractiveCard: Bool { questionEditor != nil }
    private var hasVisibleBanner: Bool {
        (loadFailure != nil && loadFailure?.conversationID == currentConversationID)
            || !(v2CompactionSummary ?? "").isEmpty || hasInteractiveCard || pendingHostPermissionRequest != nil
            || !(hostPermissionSubmissionError?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "").isEmpty
            || remoteSubmissionPending || remoteRunObservationError != nil
            || (errorBannerMessage != nil && errorBannerOccurrenceID != nil && errorBannerMessage != remoteRunObservationError)
            || !(modelRecoveryNotice?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "").isEmpty
    }

    var body: some View {
        if hasVisibleBanner {
            AppleInteractionScroll { bannersContent }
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
                }.padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 6).accessibilityIdentifier("chat.history.load_error")
            }
            if let summary = v2CompactionSummary, !summary.isEmpty {
                HStack(spacing: 8) {
                    Image(systemName: "info.circle").foregroundStyle(.secondary)
                    Text(summary).font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
                    Button { chatManager.dismissV2CompactionSummary() } label: {
                        Image(systemName: "xmark").font(.caption).foregroundStyle(.secondary).frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain).accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close"))
                }
                .padding(.horizontal, 14).padding(.vertical, 10)
                .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
                .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4).accessibilityIdentifier("chat.v2.compactionBanner")
            }
            if let editor = questionEditor {
                IOSV2UserQuestionCard(editor: editor) { answer in
                    guard let owner = chatManager.selectedExecution, owner.currentConversationId == currentConversationID,
                          owner.questionReplyEditor === editor else {
                        throw IOSApplicationRuntimeError.rejected(String(localized: "chat.v2.question.unavailable"))
                    }
                    try await owner.respondToV2UserQuestion(editor, answer: answer)
                }
                .id(ObjectIdentifier(editor))
                .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4)
            }
            if let pendingPermission = pendingHostPermissionRequest, let onReviewPendingPermission {
                Button(action: onReviewPendingPermission) {
                    HStack(spacing: 10) {
                        Image(systemName: "hand.raised.fill").foregroundStyle(DesignTokens.warningColor).accessibilityHidden(true)
                        Text(localizedHostToolDisplayName(pendingPermission.toolName))
                            .frame(maxWidth: .infinity, alignment: .leading)
                        Text(NSLocalizedString("chat.permission.sticky_banner.review", value: "Review", comment: "Scroll to pending permission prompt"))
                        Image(systemName: "chevron.forward").font(.footnote).accessibilityHidden(true)
                    }
                    .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                    .padding(.horizontal, 14).padding(.vertical, 4)
                    .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
                    .background(DesignTokens.warningColor.opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(NSLocalizedString("chat.permission.sticky_banner.title", value: "Action required — Review permission", comment: "Pending permission") + " " + localizedHostToolDisplayName(pendingPermission.toolName))
                .accessibilityIdentifier("chat.permission.sticky_banner.review")
                .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 4)
            }
            if let message = hostPermissionSubmissionError, !message.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ChatSubmissionErrorBanner(message: message, onDismissPermissionError: onDismissPermissionError)
            }
            if remoteSubmissionPending || remoteRunObservationError != nil {
                ChatRemoteRunRecoveryBannerView(
                    remoteSubmissionPending: remoteSubmissionPending,
                    remoteRunObservationError: remoteRunObservationError, canCancelRejectedUIQueue: chatManager.canCancelRejectedUIQueue,
                    onCancelPendingSubmission: { chatManager.cancelPendingRemoteSubmission() },
                    onCancelRejectedUIQueue: { chatManager.cancelRejectedUIQueue() },
                    onRetryObservation: { chatManager.retryRemoteRunObservation() })
            }
            if let message = errorBannerMessage, let occurrenceID = errorBannerOccurrenceID, message != remoteRunObservationError {
                onRenderErrorRecovery(message, occurrenceID)
            }
            if let notice = modelRecoveryNotice, !notice.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                ChatModelConfigurationBannerView(message: notice, modelChoices: modelChoices).transition(.opacity.combined(with: .move(edge: .bottom)))
            }
        }
    }
}

private struct ChatModelConfigurationBannerView: View {
    @Environment(\.dynamicTypeSize) private var typeSize
    let message: String
    let modelChoices: ChatModelChoices
    var body: some View {
        let layout = typeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(alignment: .trailing, spacing: 0))
            : AnyLayout(HStackLayout(spacing: 8))
        layout {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(DesignTokens.warningColor).accessibilityHidden(true)
                Text(message).foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .font(.subheadline)
            modelChoices.picker {
                Text(modelChoices.hasModels ? String(localized: "model.picker.title") : String(localized: "chat.model.configuration.action"))
                    .font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                    .fixedSize(horizontal: !typeSize.isAccessibilitySize, vertical: true)
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }.buttonStyle(.plain).accessibilityIdentifier("chat.model.configuration.action")
        }
        .padding(.horizontal, DesignTokens.spacing_lg).padding(.vertical, 5)
        .accessibilityElement(children: .contain).accessibilityIdentifier("chat.model.configuration.notice")
    }
}

// MARK: - Chat View

nonisolated enum ChatHostConnectionPhase: Equatable { case notApplicable, unconfigured, checking, connected, unavailable }

private struct ChatRenderSection<Content: View>: View {
    let content: () -> Content
    var body: some View { content() }
}

/// A turn can also start in the open chat from outside of it. Core marks such a chat as running.
private struct FollowsLocalRun: ViewModifier {
    let chatManager: ChatManager
    let conversationID: UUID?

    func body(content: Content) -> some View {
        content.onChange(of: conversationID.map { AppleLiveChats.shared[$0.uuidString] != nil } ?? false) { _, live in
            if live { chatManager.followLocalRun() }
        }
    }
}

private struct ChatComposerMentions: View {
    let panel: ExpertMentionPanel; let joining: Bool; let load: @MainActor () async -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            panel.padding(.bottom, 6)
            if joining { ProgressView("experts.mention.joining").font(.footnote).frame(maxWidth: .infinity, alignment: .leading) }
        }.padding(.horizontal, DesignTokens.spacing_md).task { await load() }
    }
}

extension IOSApplicationRuntime: AppleLocalQueue {}

struct ChatView: View {
    @State private var composerReasoningEfforts: [String] = []
    @State private var composerReasoningPreference = "automatic"
    @State private var composerReasoningError: String?
    @State private var activeBotIdentity: AppleBotReplyIdentity? = nil
    @State private var showsBotSettingsSheet = false

    init(openingRequest: IOSOpeningHistory.Request? = nil,
         expertHistoryContinuation: IOSExpertHistoryContinuation? = nil,
         onBack: (() -> Void)? = nil) {
        self.onBack = onBack
        self.openingRequest = openingRequest
        self.expertHistoryContinuation = expertHistoryContinuation
        self.handoffTarget = nil
        self.handoffAutoAcquire = true
    }

    init(handoffTarget: IOSHostHandoffTarget,
         autoAcquire: Bool = false,
         onBack: (() -> Void)? = nil) {
        self.onBack = onBack
        self.openingRequest = nil
        self.expertHistoryContinuation = nil
        self.handoffTarget = handoffTarget
        self.handoffAutoAcquire = autoAcquire
    }

    @Environment(\.chatReadingPositions) private var readingPositions
    private let openingRequest: IOSOpeningHistory.Request?
    var expertHistoryContinuation: IOSExpertHistoryContinuation? = nil
    private let handoffTarget: IOSHostHandoffTarget?
    private let handoffAutoAcquire: Bool
    // Reading dismiss here repeatedly invalidates the entire destination during
    // a compact navigation transition on iOS 26. Let the path owner pop it.
    private let onBack: (() -> Void)?
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.locale) private var conversationLocale
    @State private var conversationActions = IOSConversationActions()
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var messageSlots: [ChatMessageSlot] = []
    private var messages: [ChatMessage] {
        get { messageSlots.map(\.message) }
        nonmutating set {
            // Preserve the observed rows when a committed page replaces the
            // optimistic turn. A page refresh often changes only its tail.
            var previous = Dictionary(messageSlots.map { ($0.message.id, $0) }, uniquingKeysWith: { first, _ in first })
            let next = newValue.map { message -> ChatMessageSlot in
                guard let slot = previous.removeValue(forKey: message.id), slot.message == message else {
                    return ChatMessageSlot(message)
                }
                return slot
            }
            if !messageSlots.elementsEqual(next, by: { $0 === $1 }) { messageSlots = next }
        }
    }
    @State private var taskResultDestination: AppleTaskChildDestination?
    @State private var openingHistory: Task<Void, Never>?
    @State private var afterTurnRefresh: Task<Void, Never>?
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
    @State private var pendingCommand: UUID?
    @State private var slashCommandOutput: HostToolTextSnapshot?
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
        case localExpertManagement, expertPicker, imSearch, context, skills, moreSettings
        case mentionHistory(MentionHistory), inspector(IOSConversationInspectorPane), workTools(WorkToolsPresentation)
        case access(UUID), hostWorkspacePicker(IOSHostWorkspacePickerSheet.Tab)

        var id: String {
            switch self {
            case .localExpertManagement: "localExpertManagement"
            case .expertPicker: "expertPicker"
            case .mentionHistory(let s): "mentionHistory:\(s.id)"
            case .inspector(let p): "inspector:\(p.rawValue)"
            case .workTools(let p): "workTools:\(p.id.uuidString)"
            case .imSearch: "imSearch"; case .context: "context"; case .skills: "skills"
            case .access(let owner): "access:\(owner)"; case .moreSettings: "moreSettings"
            case .hostWorkspacePicker(let tab): "hostWorkspacePicker:\(tab.rawValue)"
            }
        }
    }

    private enum ChatActiveAlert: Identifiable {
        case expertSourceNotice, noModelWarning
        case expertRejoin(IOSExpertMentionRejoinRequest), rename(id: UUID, baseline: String)

        var id: String {
            switch self {
            case .expertSourceNotice: "expertSourceNotice"
            case .expertRejoin(let r): "expertRejoin:\(r.agent.id):\(r.owner.uuidString)"
            case .rename(let id, _): "rename:\(id.uuidString)"
            case .noModelWarning: "noModelWarning"
            }
        }

        var title: String {
            switch self {
            case .expertSourceNotice: String(localized: "chat.experts.sourceUnavailable.title")
            case .expertRejoin: String(localized: "experts.mention.rejoin_title")
            case .rename: String(localized: "chat.conversations.rename", defaultValue: "Rename Conversation")
            case .noModelWarning: L10n.modelNoAvailableTitle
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
        let association = expertRemoteSource == nil ? expertLocalRoom : expertRemoteRoom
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
    @State private var expertLocalRoom: IOSConversationRoomAssociation?
    @State private var expertSendError: String?
    @State private var imSearch = ""
    @State private var searchScrollTargetMessageID: UUID?
    @State private var reviewPermissionID: String?
    @State private var visiblePermissionID: String?
    @State private var inspectorPreviewURL: URL?
    @State private var initialGoalObjective = ""
    private struct WorkToolsPresentation: Identifiable {
        let id = UUID()
        let owner: UUID?
    }
    @State private var renameDraft = ""
    private struct ParameterEditorOwner {
        let conversationID: UUID?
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
    @State private var hybridDataSourcesHostID: String?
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
    @State private var remoteSubmissionPending = false
    @State private var remoteRunObservationError: String?
    @State private var awaitingHostConfirmation = false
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
    @State private var hostConnectionReason: String?
    @State private var historyBeforeOrdinal: Int64?
    @State private var hasMoreHistory = false
    @State private var historySequence: UInt64?

    @State private var permissionMode: ApplePermissionMode = .workspaceAuto
    @State private var failedPermissionMode: ApplePermissionMode? = nil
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
    @State private var selectedExternalModelID = ""
    @State private var selectedReasoningEffort = ""
    @State private var currentHostSettings: WebAgentProvider.HostAgentSettings?
    @State private var currentVerifyHostEndpoint: IOSVerifyHostEndpoint?
    @State private var hostFolder: (owner: HostChatScope, path: String, scratch: Bool)?
    @State private var folderEdits = 0
    @State private var controlEdits = 0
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

    @State private var modelCatalog = ChatModelMenuCatalog(profiles: [])
    /// The model this chat asks for while it has none that it can use.
    @State private var missingModelID: String?
    @State private var bots = IOSBotDirectory()
    private var availableModels: [ModelInfo] { modelCatalog.models }
    @State private var catalogTask: Task<Void, Never>?
    @State private var catalogFailed = false
    @State private var queuedMessages: [AppleQueuedMessageItem] = []
    @State private var queueOwner: UUID?
    @State private var queueRevision = UUID()
    @State private var queueBusy = false
    private enum QueueIssue {
        case stale, failure
        var message: String { self == .stale ? AppleQueueCopy.stale : AppleQueueCopy.failure }
    }
    @State private var queueError: QueueIssue?
    @State private var deferredQueueSelection: String?
    @State private var submittingQueueID: String?
    // A one-shot UI intent, never a second copy of the Core queue. Only a
    // sealed successful turn or a confirmed "send now" may arm it.
    private enum QueueAdvance {
        case awaitingEnqueue(UUID)
        case item(AppleQueuedMessageItem)
    }
    @State private var queueAdvance: QueueAdvance?
    @State private var queueTurn = UUID()
    // The queue is shared. A refresh may reveal entries added on another
    // device, but only locally requested entries should advance from here.
    @State private var autoSendIDs = Set<String>()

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
        hybridDataSourcesHostID = settings.dataSourcesHostID
    }

    private func saveHybridCapabilitySettings() {
        guard hybridCapabilitySettingsLoaded else { return }
        let target = parameterEditorOwner?.model ?? selectedModel ?? container.chatManager.getCurrentModel()
        let boundHostURL = target?.baseURL
            .map(ModelSelectionManager.normalizedWebHostURL) ?? ""
        do {
            try IOSHybridCapabilitySettings(
                boundHostURL: boundHostURL,
                deviceToolsEnabled: hybridDeviceToolsEnabled,
                filesEnabled: hybridFilesEnabled,
                clipboardEnabled: hybridClipboardEnabled,
                locationEnabled: hybridLocationEnabled,
                calendarEnabled: hybridCalendarEnabled,
                dataSourcesHostID: target?.pairedHostConnection?.hostID == hybridDataSourcesHostID ? hybridDataSourcesHostID : nil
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

    private var hybridDataSourcesEnabled: Bool {
        guard hybridDeviceToolsEnabled, let hybridDataSourcesHostID,
              let target = selectedModel ?? container.chatManager.getCurrentModel() else { return false }
        return target.pairedHostConnection?.hostID == hybridDataSourcesHostID
    }

    private var hybridSurfaceActive: Bool {
        hybridDeviceToolsEnabled && (
            hybridFilesEnabled || hybridClipboardEnabled || hybridLocationEnabled || hybridCalendarEnabled || hybridDataSourcesEnabled
        )
    }

    private var currentModelTint: Color {
        if selectedModel?.isLocal == true { return DesignTokens.successColor }
        guard selectedModel?.isWebBackend == true else { return DesignTokens.primaryColor }
        switch hostConnectionPhase {
        case .connected: return DesignTokens.primaryColor
        case .checking, .unconfigured: return DesignTokens.warningColor
        case .unavailable: return Color(uiColor: .label)
        case .notApplicable: return .secondary
        }
    }

    private var hostUnavailable: Bool {
        selectedModel?.isWebBackend == true && hostConnectionPhase == .unavailable
    }

    // A saved run can report a connection error before the initial host
    // check finishes. Keep one recovery row while that check is in flight.
    // Pending submissions and rejected actions keep their own controls.
    private var showsHostConnectionNotice: Bool {
        hostUnavailable || (hostConnectionPhase == .checking && selectedModel?.isWebBackend == true
            && remoteRunObservationError != nil && !remoteSubmissionPending
            && !container.chatManager.canCancelRejectedUIQueue)
    }

    private var hostQueueReady: Bool {
        selectedModel?.isWebBackend != true || hostConnectionPhase == .connected
    }

    private var hasPendingUserQuestion: Bool {
        guard let selected = container.chatManager.selectedExecution,
              selected.currentConversationId == container.chatManager.currentConversationId,
              let editor = selected.questionReplyEditor else { return false }
        return editor.prompt == pendingV2UserQuestion
    }

    // Leave the question, its custom answer and the user's current chat draft
    // reachable together. The compact header retains the host controls.
    private var hostControlsInHeader: Bool {
        horizontalSizeClass == .compact && hasPendingUserQuestion && composerHostName != nil && hostQueueReady
    }

    private var displayedPermissionRequest: HostAgentPermissionRequest? {
        if let pendingHostPermissionRequest,
           HostPermissionPresentationPolicy.shouldPresent(pendingConversationID: pendingHostPermissionConversationID,
                                                          currentConversationID: container.chatManager.currentConversationId) {
            return pendingHostPermissionRequest
        }
        return pendingLocalAgentPermissionRequest?.permissionCard
    }

    private var availablePromptTemplates: [PromptTemplate] {
        guard let service = container.promptTemplates else { return [] }
        let langCode = Locale.current.language.languageCode?.identifier.lowercased() ?? "en"
        let scriptCode = Locale.current.language.script?.identifier
        let regionCode = Locale.current.region?.identifier.uppercased()
        let preferredTag = langCode == "zh"
            ? ((scriptCode == "Hant" || (scriptCode == nil && ["TW", "HK", "MO"].contains(regionCode ?? ""))) ? "zh-hant" : "zh-hans")
            : langCode
        return service.templates.filter { tmpl in
            let lang = (tmpl.language ?? "").trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            if lang.isEmpty { return true }
            return preferredTag.hasPrefix("zh-") ? (lang == preferredTag) : (lang == preferredTag || lang.hasPrefix(preferredTag + "-"))
        }
    }

    private var currentModelSourceLabel: String {
        if selectedModel?.isLocal == true { return NSLocalizedString("chat.model.local", value: "Local model", comment: "Chat header local model badge") }
        if selectedModel?.isWebBackend == true { return NSLocalizedString("chat.model.host", value: "Host", comment: "Chat header host model badge") }
        return NSLocalizedString("chat.model.cloud", value: "Cloud model", comment: "Chat header cloud model badge")
    }

    private var currentConversationSubtitle: String {
        IOSConversationTitlePresentationPolicy.displayTitle(currentConversationTitle,
            conversationID: container.chatManager.currentConversationId?.uuidString, fallback: L10n.chatConversationDefaultTitle)
    }

    private var currentModelConnectionLabel: String {
        guard let model = selectedModel else {
            return NSLocalizedString("chat.model.unconfigured", value: "Model not configured", comment: "Chat model unconfigured badge")
        }
        if model.isWebBackend {
            switch hostConnectionPhase {
            case .checking: return NSLocalizedString("chat.model.host_checking", value: "Connecting to host", comment: "Checking host badge")
            case .unavailable: return NSLocalizedString("chat.model.host_unavailable", value: "Host unavailable", comment: "Unavailable host badge")
            case .unconfigured: return NSLocalizedString("chat.model.host_unconfigured", value: "Host not connected", comment: "Unconfigured host badge")
            case .connected, .notApplicable: break
            }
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
                conversationGenerationOverride: parameterEditorOwner?.baseline ?? .init(),
                onSaveGenerationOverride: { value, baseline in
                    guard let owner = parameterEditorOwner, let id = owner.conversationID,
                          let store = container.conversationStore as? any ConversationGenerationOverrideStore else {
                        throw IOSApplicationRuntimeError.rejected(
                            NSLocalizedString(
                                "chat.more_settings.select_conversation_first",
                                value: "Select a conversation before editing parameters",
                                comment: "Error when editing parameters without an active conversation"
                            )
                        )
                    }
                    guard container.chatManager.currentConversationId == id else { throw IOSChatModelChanged() }
                    try owner.model.requireSameChatTarget(container.chatManager.getCurrentModel())
                    try store.setGenerationOverride(conversationId: id,
                        modelKey: IOSConversationGenerationOverride.modelKey(for: owner.model),
                        override: value, expectedBaseline: baseline)
                    parameterEditorOwner?.baseline = value
                    currentContextUsage = container.chatManager.committedContextUsage(for: id)
                },
                hybridDeviceToolsEnabled: $hybridDeviceToolsEnabled,
                hybridFilesEnabled: $hybridFilesEnabled,
                hybridClipboardEnabled: $hybridClipboardEnabled,
                hybridLocationEnabled: $hybridLocationEnabled,
                hybridCalendarEnabled: $hybridCalendarEnabled,
                hybridDataSourcesHostID: $hybridDataSourcesHostID,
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
                onForgetHostPairing: { target in
                    let model = parameterEditorOwner?.model ?? selectedModel ?? container.chatManager.getCurrentModel()
                    guard let model, model.isWebBackend, let address = model.baseURL, URL(string: address) == target.url,
                          ModelSelectionManager.forgetPairedComputer(target) else {
                        throw IOSApplicationRuntimeError.rejected(String(localized: "model.web_host.error.forget"))
                    }
                    hybridDeviceToolsEnabled = false
                    hybridFilesEnabled = false
                    hybridClipboardEnabled = false
                    hybridLocationEnabled = false
                    hybridCalendarEnabled = false
                    hybridDataSourcesHostID = nil
                    hostSkillsLastSuccessKey = nil
                    hostSkillsLastSuccessAt = nil
                    hostSkillsLastFailureKey = nil
                    hostSkillsLastFailureAt = nil
                    // Keep the conversation bound to its original computer. Re-selecting
                    // a model here would persist a selection whose credentials were just removed.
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
            .onCoreChange([.conversationState, .models, .agents]) {
                // Keep the sheet bound to the conversation and account it opened with.
                if let owner = parameterEditorOwner, let id = owner.conversationID,
                   let store = container.conversationStore as? any ConversationGenerationOverrideStore,
                   let baseline = try? store.generationOverride(conversationId: id,
                       modelKey: IOSConversationGenerationOverride.modelKey(for: owner.model)),
                   baseline != owner.baseline {
                    parameterEditorOwner?.baseline = baseline
                }
                if !isShowingContextSheet, let id = container.chatManager.currentConversationId {
                    currentContextUsage = container.chatManager.committedContextUsage(for: id)
                }
            }
            .task(id: container.chatManager.currentConversationId) {
                await refreshContextUsage(includeBreakdown: false)
            }
    }

    private func observeOnMain<P: Publisher>(_ publisher: P, _ handler: @escaping (P.Output) -> Void) where P.Failure == Never {
        publisher.receive(on: DispatchQueue.main).sink(receiveValue: handler).store(in: &stateObservers)
    }

    private func prepareChatPresentation() {
        // Ensure onAppear is strictly idempotent so returning from child routes never duplicates
        // Combine subscriptions or triggers re-entrant @State churn.
        stateObservers.removeAll()
        convObserver?.cancel()
        convObserver = nil
        refreshModelCatalog()
        refreshExpertSourceOwner()
        composerDrafts.select(container.chatManager.currentConversationId)
        loadHybridCapabilitySettings()
        do { autoCompactTriggerPercent = try IOSChatPreferences.load().autoCompactTriggerPercent }
        catch { attachmentImportMessage = error.localizedDescription }
        if container.chatManager.currentConversationId == nil { _ = restoreUnsentConfiguration() }
        else { selectedModel = container.chatManager.getCurrentModel() }
        if container.chatManager.currentConversationId == nil, let model = selectedModel {
            container.chatManager.selectModel(model, persistAsDefault: false)
        }

        guard let mgr = container.chatManager else { return }
        observeOnMain(mgr.$processingState.map { (conversationID: mgr.currentConversationId, state: $0) }) { update in
            guard update.conversationID == mgr.currentConversationId, update.state == mgr.processingState else { return }
            if update.state.blocksInput { afterTurnRefresh?.cancel() }
            processingState = update.state
            errorPresentation.observe(update.state, conversationID: update.conversationID)
        }
        observeOnMain(Publishers.Merge3(mgr.$agentCoreSnapshot.map { _ in () },
                                        mgr.$remotePermissionConfigurations.map { _ in () },
                                        mgr.$permissionConfigurationOwner.map { _ in () })) { _ in
            guard permissionReadyForSubmission else { return }
            permissionApplicationStatus = mgr.permissionConfigurationStatus(conversationID: mgr.currentConversationId)
        }
        observeOnMain(mgr.$committedAssistantProjection) { applyCommittedAssistantProjection($0) }
        observeOnMain(mgr.$committedJournalPresentation) { update in
            guard let update, mgr.ownsCommittedJournalPresentation(update), let id = mgr.currentConversationId else { return }
            ChatMessageDraftReducer.applyJournalPresentation(update, in: &messages, conversationID: id.uuidString)
        }
        observeOnMain(mgr.$agentTaskProjection) { projection in
            guard let id = mgr.currentConversationId, projection == mgr.agentTaskProjection else { return }
            ChatMessageDraftReducer.applyTaskProjection(projection, in: &messages, conversationID: id.uuidString)
        }
        let journalChanges = Publishers.Merge(
            mgr.$committedAssistantJournalContent.compactMap { $0.map { [$0] } },
            mgr.$committedAssistantJournalBatch.filter { !$0.isEmpty }
        )
        observeOnMain(journalChanges) { batch in
            guard let id = mgr.currentConversationId else { return }
            for content in batch {
                let assistantID = content.cursor.identity.assistant_message_id
                let slot = messageSlots.last {
                    $0.message.role == .assistant && $0.message.metadata["nola.canonicalMessageID"] == assistantID
                }
                slot?.update { row in
                    guard ChatMessageDraftReducer.applyJournalContent(content, in: &row, conversationID: id.uuidString)
                    else { return false }
                    ChatMessageDraftReducer.applyTaskProjection(mgr.agentTaskProjection, in: &row, conversationID: id.uuidString)
                    return true
                }
            }
        }
        observeOnMain(mgr.$selectedModelInfo) { modelInfo in
            guard mgr.selectedModelInfo == modelInfo else { return }
            if mgr.currentConversationId != nil { selectedModel = modelInfo }
            refreshHostSkillsIfNeeded(for: modelInfo)
        }
        observeOnMain(mgr.$modelFallbackNotice.removeDuplicates()) { notice in
            withAnimation(.easeOut(duration: 0.20)) { modelConfigurationNotice = notice }
        }
        observeOnMain(mgr.$pendingHostPermissionRequest) { pendingHostPermissionRequest = $0 }
        observeOnMain(mgr.$pendingV2UserQuestions) { pendingV2UserQuestion = $0.first }
        observeOnMain(mgr.$v2CompactionSummary) { v2CompactionSummary = $0 }
        observeOnMain(mgr.$submittingHostPermissionRequestID) { submittingHostPermissionRequestID = $0 }
        observeOnMain(mgr.$hostPermissionSubmissionError.map { (mgr.currentConversationId, $0) }) { update in
            guard update.0 == mgr.currentConversationId, update.1 == mgr.hostPermissionSubmissionError else { return }
            hostPermissionSubmissionError = update.1
        }
        mgr.$remoteSubmissionPending.receive(on: RunLoop.main).sink { remoteSubmissionPending = $0 }.store(in: &stateObservers)
        observeOnMain(mgr.$remoteRunObservationError) {
            remoteRunObservationError = $0
            if $0 != nil {
                queueAdvance = nil
                autoSendIDs.removeAll()
            }
        }
        observeOnMain(mgr.$remoteObservationUnresolved.removeDuplicates()) { recovering in
            guard recovering == mgr.remoteObservationUnresolved else { return }
            awaitingHostConfirmation = recovering
            if !recovering { resumeQueueIfReady() }
        }
        observeOnMain(mgr.$pendingHostPermissionConversationId) { pendingHostPermissionConversationID = $0 }
        observeOnMain(mgr.$localAgentPermissionRequest) { request in
            guard mgr.localAgentPermissionRequest == request else { return }
            pendingLocalAgentPermissionRequest = request
            if request != nil { loadMessages(for: mgr.currentConversationId) }
        }
        observeOnMain(mgr.$localAgentScopedResourceRequest) { request in
            guard mgr.localAgentScopedResourceRequest == request else { return }
            pendingLocalScopedResourceRequest = request
            pendingLocalScopedResourceOwner = request == nil ? nil : mgr.currentConversationId
            if request != nil { schedulePendingScopedResourceImporterPresentation(delayMilliseconds: 0) }
            else { deferredScopedResourceImporterTask?.cancel(); deferredScopedResourceImporterTask = nil }
        }

        func presentConversation(_ convId: UUID?) {
            hostPermissionSubmissionError = mgr.hostPermissionSubmissionError
            activeResponseConversationID = convId.flatMap { responseAssistantIDs[$0] == nil ? nil : $0 }
            activeAssistantMessageID = convId.flatMap { responseAssistantIDs[$0] }
            openHistory(for: convId)
            currentContextUsage = nil
            loadConversationState(for: convId, opening: true)
        }

        // The initial draft is already selected. Consume the prefetched page in
        // this appearance pass instead of re-reading the draft after first paint.
        // Subsequent @Published changes still need to wait for willSet to finish.
        convObserver = mgr.$currentConversationId
            .removeDuplicates()
            .dropFirst()
            .receive(on: DispatchQueue.main)
            .sink { convId in
                guard convId == mgr.currentConversationId else { return }
                composerDrafts.select(convId)
                presentConversation(convId)
            }
        presentConversation(mgr.currentConversationId)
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
                    reloadMessagesAfterTurn(for: owner)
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
            // The list is out of sight, so the button says that another chat needs the person.
            let waiting = AppleLiveChats.shared.waiting(except: container.chatManager.currentConversationId?.uuidString)
            Button(action: leaveConversation) {
                headerCircleIcon("chevron.backward")
                    .overlay(alignment: .topTrailing) { if let waiting { AppleLiveDot(chat: waiting).padding(6) } }
            }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(Text("common.back"))
                .accessibilityValue(Text(verbatim: waiting?.text ?? ""))
                .accessibilityIdentifier("chat.navigation.back")

            ChatRenderSection { chatTopBar(showsHistoryToggle: false, presentation: .model) }
                .frame(maxWidth: .infinity)

            Menu {
                if hostControlsInHeader {
                    Button { openHostWorkspacePicker(.workspace) } label: {
                        Label(String(localized: "chat.host_workspace.default_label"), systemImage: "folder")
                    }
                    .accessibilityIdentifier("chat.host_workspace.pill")
                    if activeBotIdentity != nil {
                        Button { openHostWorkspacePicker(.models) } label: {
                            Label(String(localized: "chat.host_workspace.models_section"), systemImage: "desktopcomputer")
                        }
                        .accessibilityIdentifier("chat.host_model.pill")
                    }
                    Divider()
                }
                Button(action: openWorkTools) { Label("work.tools.title", systemImage: "square.grid.2x2") }.accessibilityIdentifier("chat.conversation.details")
                Button { activeSheet = .imSearch } label: { Label(String(localized: "chat.search.loaded.title"), systemImage: "magnifyingglass") }.accessibilityIdentifier("chat.topbar.search")
                IOSConversationActionButtons(actions: conversationActions)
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

    private var chatWithContinuity: some View {
        ChatRenderSection { chatMainContent(showsHistoryToggle: false) }
            .disabled(conversationActions.locked)
            .allowsHitTesting(!conversationActions.locked)
            .accessibilityHidden(conversationActions.locked)
            .blur(radius: conversationActions.locked ? 16 : 0)
            .overlay {
                if conversationActions.locked { IOSLockedConversation(leave: leaveConversation) }
            }
            .modifier(IOSConversationActionPresentation(actions: conversationActions))
            .task(id: queueSelection + "|" + (currentHostOwner ?? "")) {
                await conversationActions.observe(continuitySource())
            }
            .onChange(of: conversationActions.locked) { _, locked in
                if locked {
                    composerFocused = false
                    activeSheet = nil
                    inspectorPreviewURL = nil
                    showsBotSettingsSheet = false
                    queueAdvance = nil
                    autoSendIDs.removeAll()
                }
            }
    }

    private var configuredChatContent: some View {
        chatWithContinuity
            .onReceive(NotificationCenter.default.publisher(for: .nolaModelConfigured)) { notification in
                guard let model = notification.object as? ModelInfo,
                      notification.userInfo?["owner"] as? String == (container.chatManager.currentConversationId?.uuidString ?? "unsent") else { return }
                catalogTask?.cancel()
                catalogTask = nil
                catalogFailed = false
                do { modelCatalog = try ChatModelMenuCatalog(profiles: container.applicationRuntime.listModelProfilesWithOff()) }
                catch { attachmentImportMessage = error.localizedDescription; return }
                selectChatModel(model)
            }
            .background { ChatNavigationGestureBridge(hidesTabBarOnPush: true).frame(width: 0, height: 0) }
            .navigationTitle("")
            .navigationBarTitleDisplayMode(.inline)
            .navigationBarBackButtonHidden(true)
            .toolbar(.hidden, for: .navigationBar)
            .toolbarBackground(.hidden, for: .navigationBar)
            .task(id: "\(selectedModel?.id ?? ""):\(container.chatManager.currentConversationId?.uuidString ?? String(describing: composerDrafts.selected))") {
                refreshComposerReasoning()
            }
            .task(id: hostChatScope) { await loadHostChat(hostChatScope) }
            .onReceive(ModelParametersStore.shared.$lastUpdated) { _ in
                refreshComposerReasoning()
            }
            .task(id: "\(container.chatManager.currentConversationId?.uuidString ?? "")/\(!expertSelection.isEmpty)/\(selectedModel?.id ?? "")") {
                guard !expertSelection.isEmpty, container.chatManager.getCurrentModel()?.isWebBackend == true,
                      expertRemoteSource?.owner != container.chatManager.currentConversationId || expertRemoteSource == nil else { return }
                await reloadExpertDirectory()
            }
    }

    /// The experts of a chat on this phone. Any message can add one.
    private func loadExpertRoom() async {
        let owner = container.chatManager.currentConversationId?.uuidString
        if expertLocalRoom?.conversationID != owner { expertLocalRoom = nil }
        guard let owner else { return }
        let service = IOSAgentRoomService(runtime: container.applicationRuntime)
        do {
            let room = try await Task.detached { try service.forConversation(owner) }.value
            guard !Task.isCancelled, container.chatManager.currentConversationId?.uuidString == owner else { return }
            expertLocalRoom = room
        } catch {
            guard !Task.isCancelled, container.chatManager.currentConversationId?.uuidString == owner else { return }
            expertSendError = error.localizedDescription
        }
    }

    private var chatPrimaryContent: some View {
        configuredChatContent
            .task(id: container.chatManager.currentConversationId) { await loadExpertRoom(); applyExpertHistoryContinuation() }
            .onChange(of: MessageListIdentity(messageSlots)) { _, _ in Task { await loadExpertRoom() } }
            .onChange(of: container.chatManager.currentConversationId) { oldOwner, newOwner in
                pendingCommand = nil
                commandError = nil
                slashCommandOutput = nil
                dismissedCommand = nil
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
                if case .hostWorkspacePicker = activeSheet, oldOwner != nil { activeSheet = nil }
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
                catalogTask?.cancel()
                catalogTask = nil
                convObserver?.cancel()
                openingHistory?.cancel()
                openingHistory = nil
                afterTurnRefresh?.cancel()
                afterTurnRefresh = nil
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

    private var chatWithInspector: some View {
        ChatRenderSection { chatPrimaryContent }
            .environment(\.expertMentionProfile, mentionProfile)
            .environment(\.iosSourceAllowsMessageEditing, expertSourceOwner != .unavailable)
            .environment(\.iosOpenAttachmentPreview, $inspectorPreviewURL)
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
    }

    private var chatWithSheets: some View {
        chatWithInspector
            .onChange(of: hybridDeviceToolsEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridFilesEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridClipboardEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridLocationEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridCalendarEnabled) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: hybridDataSourcesHostID) { _, _ in saveHybridCapabilitySettings() }
            .onChange(of: activeSheet?.id) { _, _ in
                if let activeSheet {
                    lastPresentedSheet = activeSheet
                }
            }
            .sheet(item: $activeSheet, onDismiss: handleActiveSheetDismissed) { sheet in
                activeSheetContent(sheet)
            }
            .onCoreChange([.models, .agents, .conversations, .conversationState], refresh: refreshCoreModelSelection)
            .onCoreChange([.models], refresh: refreshAvailableChatModels)
            .task(id: selectedModel?.isWebBackend == true ? selectedModel?.baseURL : nil) { await bots.load(container, inComposer: true) }
            .onCoreChange([.agents]) { Task { await bots.load(container, inComposer: true) } }
            .modifier(FollowsLocalRun(chatManager: container.chatManager, conversationID: container.chatManager.currentConversationId))
            .onCoreChange([.agents], refresh: refreshLocalExpertDirectory)
            .onCoreChange([.permissions, .settings]) {
                autoCompactTriggerPercent = (try? IOSChatPreferences.load().autoCompactTriggerPercent) ?? autoCompactTriggerPercent
                if container.chatManager.currentConversationId == nil, permissionChangeID == nil {
                    permissionMode = container.chatManager.draftPermissionMode
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: Notification.Name("NolaIOSBotDidChange")).receive(on: RunLoop.main)) { _ in
                reloadActiveBotIdentity()
            }
            .sheet(isPresented: $showsBotSettingsSheet, onDismiss: { reloadActiveBotIdentity() }) {
                if let bot = activeBotIdentity {
                    IOSBotSettingsEditorSheet(botID: bot.id) {
                        reloadActiveBotIdentity()
                    }
                    .environmentObject(container)
                }
            }
    }

    @ViewBuilder
    private func chatAlertActions(_ alert: ChatActiveAlert) -> some View {
        switch alert {
        case .expertSourceNotice:
            Button("experts.manage") { activeSheet = .localExpertManagement }
            Button(L10n.cancel, role: .cancel) {}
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
        case .noModelWarning:
            Button("chat.setup.add", action: openModelTab)
            Button("chat.setup.host", action: openHostSetup)
            Button(L10n.cancel, role: .cancel) {}
        }
    }

    @ViewBuilder
    private func chatAlertMessage(_ alert: ChatActiveAlert) -> some View {
        switch alert {
        case .expertSourceNotice:
            Text("chat.experts.sourceUnavailable.detail")
        case .expertRejoin:
            Text("experts.mention.rejoin_message")
        case .rename:
            EmptyView()
        case .noModelWarning:
            Text("model.setup.missing")
        }
    }

    @ViewBuilder
    var body: some View {
        if let handoffTarget {
            IOSHostHandoffSurface(
                target: handoffTarget,
                autoAcquire: handoffAutoAcquire,
                onBack: onBack ?? {}
            )
        } else {
            chatWithSheets
                .alert(
                    activeAlert?.title ?? "",
                    isPresented: Binding(
                        get: { activeAlert != nil },
                        set: { if !$0 { activeAlert = nil } }
                    ),
                    presenting: activeAlert,
                    actions: chatAlertActions,
                    message: chatAlertMessage
                )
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
                displayCache: container.chatManager.inspectorDisplayCache,
                loadProgress: { try await container.chatManager.loadConversationProgress(conversationID: $0) },
                submitGoalControl: { try await container.chatManager.controlConversationGoal(conversationID: $0, control: $1) },
                discardGoalControl: { try await container.chatManager.discardConversationGoalControl(conversationID: $0) },
                controlDispatch: { try await container.chatManager.controlDispatch(conversationID: $0, action: $1, id: $2, prompt: $3) },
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
                messages: messages,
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
               let connection = model.pairedHostConnection,
               let convID = currentHostOwner {
                let scope = hostChatScope
                let hostName = IOSPairedHostRoster.profile(forBaseURL: connection.baseURL.absoluteString)?.computerName
                    ?? currentHostSettings?.host_identity?.effectiveDisplayName
                    ?? connection.baseURL.host
                    ?? connection.baseURL.absoluteString
                IOSHostWorkspacePickerSheet(
                    hostDisplayName: hostName,
                    isHostOnline: hostConnectionPhase == .connected,
                    baseURL: connection.baseURL,
                    token: connection.token,
                    expectedHostID: connection.hostID,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    conversationId: convID,
                    currentWorkspaceRoot: currentHostWorkspaceRoot,
                    isScratchWorkspace: currentHostWorkspaceIsScratch,
                    hostModels: currentHostSettings?.model_profiles.filter(\.enabled) ?? [],
                    defaultModelProfileID: currentHostSettings?.defaultModelProfileID,
                    defaultModelID: currentHostSettings?.defaultModelID,
                    currentModelOverride: currentHostModelOverride,
                    executionBackends: currentHostExecutionBackends,
                    currentExecutionBackend: currentExecutionBackend,
                    selectedReasoningEffort: selectedReasoningEffort,
                    initialTab: initialTab,
                    onWorkspaceUpdated: { newPath, isScratch in
                        guard let scope, scope == hostChatScope else { return }
                        folderEdits &+= 1
                        hostFolder = (scope, newPath, isScratch)
                    },
                    onModelUpdated: { _, resolvedOverride in
                        guard scope == hostChatScope else { return }
                        controlEdits &+= 1
                        selectedExternalModelID = resolvedOverride ?? ""
                        currentHostModelOverride = resolvedOverride
                    },
                    onSelectBackend: { backendID in
                        selectExecutionBackend(backendID, resetOverrides: true)
                    },
                    onSelectExternalModel: { modelID in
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
                    }
                )
            }
        }
    }

    private var statusCompactionSummary: String? {
        guard let summary = v2CompactionSummary, messageSlots.last?.message.compactionNotes.last?.title != summary else { return nil }
        return summary
    }

    private var modelChoices: ChatModelChoices {
        ChatModelChoices(selectedModel: selectedModel, modelCatalog: modelCatalog, hybridDeviceToolsEnabled: hybridSurfaceActive,
                         onConfigure: openModelTab, onSelectModel: { selectChatModel($0) })
    }

    private var visibleModelNotice: String? {
        if hostUnavailable || (messageSlots.isEmpty && selectedModel?.isWebBackend == true) { return nil }
        if container.chatManager.currentConversationId == nil && selectedModel == nil {
            return modelConfigurationMessage
        }
        return modelConfigurationNotice
    }

    private func chatMainContent(showsHistoryToggle: Bool) -> some View {
        let owner = container.chatManager.currentConversationId
        let loadFailed = conversationLoadRecovery.failure.map { $0.conversationID == owner } ?? false
        let emptyTimeline = messageSlots.isEmpty && selectedModel == nil && !loadFailed && slashCommandOutput == nil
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
            if let expertSendError {
                VStack(alignment: .leading, spacing: 4) {
                    Text(expertSendError).font(.callout).foregroundStyle(DesignTokens.dangerColor)
                    if !composerDrafts.current.mentions.isEmpty {
                        Button(String(localized: "Keep names as plain text")) {
                            composerDrafts.current.mentions = []; self.expertSendError = nil
                        }
                    }
                }.padding(8)
            }
            if messageSlots.isEmpty && loadFailed {
                Spacer(minLength: 0)
            } else if messageSlots.isEmpty, let result = slashCommandOutput {
                commandResult(result, compact: false)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            } else {
            ChatMessageTimeline(
                conversationID: container.chatManager.currentConversationId,
                slots: messageSlots,
                isHydrating: container.chatManager.currentConversationId != nil
                    && conversationLoadRecovery.confirmedConversationID != container.chatManager.currentConversationId
                    && messageSlots.isEmpty,
                activeAssistantMessageID: activeAssistantMessageID,
                modelRetry: container.chatManager.modelRetry,
                modelChoices: modelChoices,
                modelNotice: emptyTimeline ? visibleModelNotice : nil,
                hybridDeviceToolsEnabled: hybridDeviceToolsEnabled,
                hostConnectionPhase: hostConnectionPhase,
                pendingHostPermissionRequest: displayedPermissionRequest,
                hasPendingUserQuestion: hasPendingUserQuestion,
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
                    } else if selectedModel?.isWebBackend == true && hostConnectionPhase == .unconfigured {
                        openHostSetup()
                    } else if catalogFailed && availableModels.isEmpty && selectedModel == nil {
                        refreshModelCatalog()
                    } else {
                        openModelTab()
                    }
                },
                onOpenHost: openHostSetup,
                loadingModels: catalogTask != nil && availableModels.isEmpty && selectedModel == nil,
                modelCatalogFailed: catalogFailed && availableModels.isEmpty && selectedModel == nil,
                onHostPermissionDecision: { requestID, decision in
                    permissionDecision?(requestID, decision)
                },
                readingPositions: readingPositions,
                ownerIsRunning: processingState.blocksInput || isRetryingAssistantMessage,
                hasEarlierHistory: hasMoreHistory && historyBeforeOrdinal != nil,
                onLoadEarlier: loadEarlierHistory,
                onEditAndResend: { input in
                    let sourceOwner = UUID(uuidString: input.sourceConversationID)
                    let target: UUID
                    do {
                        guard let selectedModel, sourceOwner == container.chatManager.currentConversationId else {
                            throw ChatManagerError.noModelSelected
                        }
                        target = try await container.chatManager.sendEditedMessage(input, expectedModel: selectedModel)
                    }
                    catch ChatManagerError.noModelSelected {
                        throw IOSApplicationRuntimeError.rejected(String(localized: "chat.model.unavailable_notice"))
                    }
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
                scrollToMessageID: $searchScrollTargetMessageID,
                scrollToPermissionID: $reviewPermissionID,
                botIdentity: activeBotIdentity
            )
            .onPreferenceChange(VisiblePermissionActions.self) { visiblePermissionID = $0 }
            .environment(\.submittingHostPermissionRequestID, submittingHostPermissionRequestID)
            .environmentObject(container)
            // Two flexible scroll views otherwise divide the remaining space
            // equally, clipping the question actions even on a tall display.
            .layoutPriority(pendingV2UserQuestion == nil ? 0 : -1)
            }

            ChatStatusBannersView(
                chatManager: container.chatManager,
                currentConversationID: container.chatManager.currentConversationId,
                loadFailure: hostUnavailable ? nil : conversationLoadRecovery.failure,
                v2CompactionSummary: statusCompactionSummary,
                pendingV2UserQuestion: pendingV2UserQuestion,
                pendingHostPermissionRequest: displayedPermissionRequest?.id == visiblePermissionID ? nil : displayedPermissionRequest,
                onReviewPendingPermission: {
                    composerFocused = false
                    reviewPermissionID = displayedPermissionRequest?.id
                },
                onDismissPermissionError: { [owner = container.chatManager.currentConversationId, message = hostPermissionSubmissionError] in
                    guard owner == container.chatManager.currentConversationId,
                          message == container.chatManager.hostPermissionSubmissionError else { return }
                    hostPermissionSubmissionError = nil
                    container.chatManager.clearHostPermissionSubmissionError()
                },
                hostPermissionSubmissionError: hostPermissionSubmissionError,
                remoteSubmissionPending: remoteSubmissionPending,
                remoteRunObservationError: showsHostConnectionNotice ? nil : remoteRunObservationError,
                errorBannerMessage: !hostUnavailable && errorPresentation.conversationID == owner
                    && errorPresentation.message != remoteRunObservationError ? errorPresentation.message : nil,
                errorBannerOccurrenceID: errorPresentation.conversationID == container.chatManager.currentConversationId ? errorPresentation.occurrenceID : nil,
                modelRecoveryNotice: emptyTimeline ? nil : visibleModelNotice,
                onRetryLoad: { loadMessages(for: $0) },
                modelChoices: modelChoices,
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

    private var composerHostName: String? {
        guard let hostPresentation, selectedModel?.isWebBackend == true,
              selectedModel?.baseURL == hostPresentation.baseURL.absoluteString else { return nil }
        return hostPresentation.name
            ?? currentHostSettings?.host_identity?.effectiveDisplayName
            ?? hostPresentation.baseURL.host
            ?? hostPresentation.baseURL.absoluteString
    }

    private var activeHostModelDisplayName: String? {
        if currentExecutionBackend != "nola" {
            let activeBackend = activeExecutionBackendDescriptor
            let agentName = activeBackend?.display_name ?? currentExecutionBackend
            let rawModel = !selectedExternalModelID.isEmpty ? selectedExternalModelID : (currentHostModelOverride ?? "")
            let modelName: String? = {
                if !rawModel.isEmpty {
                    return activeBackend?.models?.first(where: { $0.id == rawModel })?.display_name ?? rawModel
                }
                if let defId = activeBackend?.default_model_id {
                    return activeBackend?.models?.first(where: { $0.id == defId })?.display_name ?? defId
                }
                return nil
            }()
            return [agentName, modelName].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        }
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
        let path = currentHostWorkspaceRoot ?? ""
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
    }

    private struct HostChatScope: Equatable {
        let host: UUID
        let local: UUID
        let remote: String
    }

    private var hostChatScope: HostChatScope? {
        guard selectedModel?.isWebBackend == true, let host = currentVerifyHostEndpoint?.id,
              let local = container.chatManager.currentConversationId, let remote = currentHostOwner else { return nil }
        return HostChatScope(host: host, local: local, remote: remote)
    }

    private var currentHostWorkspaceRoot: String? {
        if currentHostOwner == nil { return currentHostSettings?.effectiveWorkspaceRoot }
        guard let scoped = hostFolder, scoped.owner == hostChatScope else { return nil }
        return scoped.path
    }

    private var currentHostWorkspaceIsScratch: Bool {
        if currentHostOwner == nil { return currentHostSettings?.is_scratch_workspace == true }
        guard let scoped = hostFolder, scoped.owner == hostChatScope else { return false }
        return scoped.scratch
    }

    /// Host settings are cached across chats. The project and controls are
    /// conversation reads and must change even inside that cache's cooldown.
    private func loadHostChat(_ scope: HostChatScope?) async {
        guard let scope, let client = currentVerifyHostEndpoint?.client, hostChatScope == scope else { return }
        let folderVersion = folderEdits
        let controlVersion = controlEdits
        async let runtime = try? AppleRemoteHostAPI.fetchConversationRuntimeSnapshot(
            endpoint: client, conversationID: scope.remote)
        let folder = try? await AppleRemoteHostAPI.conversationWorkspace(client, owner: scope.remote)
        guard !Task.isCancelled, hostChatScope == scope else { return }
        if folderEdits == folderVersion, let folder {
            if folder.isEmpty {
                hostFolder = nil
            } else {
                let scratch = currentHostSettings?.effectiveWorkspaceRoot == folder
                    && currentHostSettings?.is_scratch_workspace == true
                hostFolder = (scope, folder, scratch)
            }
        }
        guard let snapshot = await runtime, !Task.isCancelled, hostChatScope == scope,
              AppleRemoteHostAPI.sameOwner(snapshot.conversationID, scope.remote),
              controlVersion == controlEdits else { return }
        container.chatManager.recordRuntimeSnapshot(snapshot, for: scope.local)
        applyHostControl(snapshot)
    }

    private func applyHostControl(_ snapshot: AppleConversationRuntimeSnapshot) {
        let model = snapshot.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        currentHostModelOverride = model.isEmpty ? nil : model
        selectedExternalModelID = model
        selectedReasoningEffort = snapshot.control.reasoningEffort?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }

    private var currentHostOwner: String? {
        container.chatManager.currentConversationId.map {
            container.chatManager.v2SessionID.flatMap { $0.isEmpty ? nil : $0 } ?? $0.uuidString
        }
    }

    @ViewBuilder
    private func hostComposerToolbarItems(workspace: String, path: String, model: String) -> some View {
        hostComposerButton(workspace, symbol: "folder", tab: .workspace,
                           identifier: "chat.host_workspace.pill")
            .accessibilityValue(path)
        let isExternal = currentExecutionBackend != "nola"
        let tone = externalBackendAccent(currentExecutionBackend)
        Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            openHostWorkspacePicker(.models)
        } label: {
            HStack(spacing: 5) {
                Circle()
                    .fill(isExternal ? tone : Color.secondary.opacity(0.65))
                    .frame(width: 6, height: 6)
                Text(model)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: 180)
                Image(systemName: "chevron.down")
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(.secondary)
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(isExternal ? tone : Color.primary)
            .padding(.horizontal, 11)
            .padding(.vertical, 6)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityIdentifier("chat.host_model.pill")
        dispatchHint
    }

    @ViewBuilder private var dispatchHint: some View {
        if selectedModel?.isWebBackend == true, let owner = container.chatManager.currentConversationId,
           let execution = container.chatManager.conversationExecutions[owner] {
            IOSDispatchHint(observation: execution.remoteTaskObservation, conversationID: owner.uuidString) { activeSheet = .inspector(.progress) }
                .id(owner)
        }
    }

    private func externalBackendAccent(_ id: String) -> Color {
        NolaExternalAgent.find(id)?.accent(colorScheme) ?? DesignTokens.actionColor
    }

    private var activeExecutionBackendDescriptor: WebAgentProvider.HostAgentSettings.ExecutionBackend? {
        currentHostExecutionBackends.first(where: { $0.id == currentExecutionBackend })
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
                persistRuntimeControlState(
                    clearModelOverride: true,
                    clearReasoningEffort: true,
                    executionBackend: backendID
                )
            } else {
                persistRuntimeControlState(executionBackend: backendID)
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
        clearReasoningEffort: Bool = false,
        executionBackend: String? = nil
    ) {
        let patch = AppleConversationControlPatch(
            modelOverride: modelOverride,
            clearModelOverride: clearModelOverride,
            reasoningEffort: reasoningEffort,
            clearReasoningEffort: clearReasoningEffort,
            executionBackend: executionBackend
        )
        guard let convID = container.chatManager.currentConversationId?.uuidString, !convID.isEmpty else {
            return
        }
        if let model = selectedModel, let connection = model.pairedHostConnection {
            let (baseURL, token, _) = connection
            let pinnedCert = model.tlsCertificateSHA256
            let scope = hostChatScope
            let remote = currentHostOwner ?? convID
            controlEdits &+= 1
            let revision = controlEdits
            Task { @MainActor in
                do {
                    let snapshot = try await WebAgentProvider.patchConversationControlState(
                        baseURL: baseURL,
                        token: token,
                        conversationID: remote,
                        patch: patch,
                        pinnedCertificateSHA256: pinnedCert
                    )
                    guard container.chatManager.currentConversationId?.uuidString == convID,
                          hostChatScope == scope, revision == controlEdits,
                          AppleRemoteHostAPI.sameOwner(snapshot.conversationID, remote) else { return }
                    container.chatManager.recordRuntimeSnapshot(snapshot, for: container.chatManager.currentConversationId)
                    applyHostControl(snapshot)
                } catch {
                    guard container.chatManager.currentConversationId?.uuidString == convID,
                          hostChatScope == scope, revision == controlEdits else { return }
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
            openHostWorkspacePicker(tab)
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
        let backAction: (() -> Void)? = onBack == nil ? nil : { leaveConversation() }
        return ChatTopBar(
            presentation: presentation,
            showsHistoryToggle: showsHistoryToggle,
            showsConversationTitle: false,
            roomTitle: nil,
            onShowRooms: openExpertPicker,
            conversationSubtitle: currentConversationSubtitle,
            modelConnectionLabel: selectedModel?.isWebBackend == true && hostConnectionPhase == .connected
                ? (activeHostModelDisplayName ?? currentModelConnectionLabel) : currentModelConnectionLabel,
            stoppedModelName: missingModelID.flatMap { modelCatalog.offNames[$0] },
            modelSourceLabel: currentModelSourceLabel,
            modelTint: currentModelTint,
            hostConnectionPhase: hostConnectionPhase,
            modelChoices: modelChoices,
            executionBackends: selectedModel?.isWebBackend == true ? currentHostExecutionBackends : [],
            selectedExecutionBackendID: currentExecutionBackend,
            executionBackendSelectionEnabled: hostConnectionPhase == .connected,
            onToggleHistory: {},
            onShowAccess: openConversationAccess,
            onShowConversationSettings: {
                openConversationSettings()
            },
            onSelectExecutionBackend: { backendID in
                selectExecutionBackend(backendID, resetOverrides: true)
            },
            onShowProgress: { activeSheet = .inspector(.progress) },
            onShowResources: { activeSheet = .inspector(.resources) },
            onShowWorkTools: openWorkTools,
            onBack: backAction,
            onSearch: { activeSheet = .imSearch },
            conversationActions: conversationActions,
            reasoningEfforts: composerReasoningEfforts,
            reasoningPreference: composerReasoningPreference,
            reasoningSelectionEnabled: !processingState.blocksInput,
            onSelectReasoning: selectComposerReasoning,
            onShowHostModels: { openHostWorkspacePicker(.models) },
            verifyHostEndpoint: selectedModel?.isWebBackend == true ? currentVerifyHostEndpoint : nil,
            verifyReplyRunning: processingState.blocksInput,
            verifyConversationID: currentHostOwner,
            onChooseHostProject: { openHostWorkspacePicker(.workspace) },
            botIdentity: activeBotIdentity,
            botChoices: ChatBotChoices(directory: bots, current: activeBotIdentity, onHost: selectedModel?.isWebBackend == true,
                                       hasMessages: !messageSlots.isEmpty, onSelect: chooseBot),
            onOpenBotSettings: activeBotIdentity != nil ? {
                if selectedModel?.isWebBackend == true {
                    composerFocused = false
                    activeSheet = .context
                } else {
                    showsBotSettingsSheet = true
                }
            } : nil
        )
    }

    private func reloadActiveBotIdentity() {
        loadConversationState(for: container.chatManager.currentConversationId)
    }

    private func openWorkTools() {
        composerFocused = false
        guard let owner = bindDraftIfNeeded() else { return }
        prepareParameterEditorOwnerIfPossible()
        activeSheet = .workTools(.init(owner: owner))
    }

    private func prepareParameterEditorOwnerIfPossible() {
        let owner = container.chatManager.currentConversationId
        let model = owner == nil ? selectedModel : container.chatManager.getCurrentModel()
        parameterEditorOwner = model.map {
            .init(conversationID: owner, model: $0, baseline: container.chatManager.generationOverride(for: $0, conversationID: owner))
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
                displayCache: container.chatManager.inspectorDisplayCache,
                loadProgress: { try await container.chatManager.loadConversationProgress(conversationID: $0) },
                submitGoalControl: { try await container.chatManager.controlConversationGoal(conversationID: $0, control: $1) },
                discardGoalControl: { try await container.chatManager.discardConversationGoalControl(conversationID: $0) },
                controlDispatch: { try await container.chatManager.controlDispatch(conversationID: $0, action: $1, id: $2, prompt: $3) },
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

    private var botContextReader: (@MainActor @Sendable () async throws -> AppleBotContextResponse)? {
        guard activeBotIdentity != nil, let owner = container.chatManager.currentConversationId else { return nil }
        let id = owner.uuidString.lowercased()
        let route = conversationQueue
        return {
            switch route {
            case .remote(let endpoint): return try await .remote(endpoint, conversationID: id)
            case .local:
                return try await container.applicationRuntime.executeQueryAsync(AppleBotContextRead(conversation_id: id))
            case .unavailable: throw AppleRemoteHostClientError.invalidURL
            }
        }
    }

    private func contextSheetContent(embeddedInNavigationStack: Bool) -> some View {
        ChatContextSheet(
            displayMode: .context,
            conversationID: container.chatManager.currentConversationId,
            conversationTitle: currentConversationTitle,
            botTurnActive: processingState.blocksInput,
            botContextLoad: botContextReader,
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
            onReadNotes: {
                guard let id = container.chatManager.currentConversationId,
                      let now = try container.conversationStore?.getConversation(conversationId: id) else { return nil }
                return ConversationNotes(points: now.knowledgePoints, wiki: now.wiki)
            },
            onSaveNotes: { notes, base, owner in
                let (id, saved) = try container.chatManager.saveConversationNotes(notes, from: base, for: owner)
                if id == container.chatManager.currentConversationId { loadConversationState(for: id) }
                return saved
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
        .task(id: container.chatManager.currentConversationId) { await refreshContextUsage(includeBreakdown: true) }
        // A limit can change without changing ModelInfo. Refresh the meter
        // here, independently of the model picker and unsaved memory fields.
        .onCoreChange([.models, .agents, .conversationState]) {
            Task { await refreshContextUsage(includeBreakdown: true) }
        }
        .onAppear { contextEditorVisible = true }
        .onDisappear { contextEditorVisible = false }
    }

    private func conversationAccessSheet(for owner: UUID) -> some View {
        IOSConversationAccessSheet(owner: owner, runtime: container.applicationRuntime,
                store: container.conversationStore,
                model: (selectedModel ?? container.chatManager.getCurrentModel())?.coreName,
                remote: (selectedModel ?? container.chatManager.getCurrentModel())?.isWebBackend == true,
                deviceSourcesEnabled: hybridDataSourcesEnabled)
    }

    private func leaveConversation() {
        // Keep an actual draft discoverable in the conversation list even if
        // setup is postponed. Merely inspecting the guide creates no session.
        if container.chatManager.currentConversationId == nil, case .unsent = composerDrafts.selected {
            let draft = composerDrafts.current
            if !draft.text.isEmpty || !draft.attachments.isEmpty || !draft.mentions.isEmpty {
                guard bindDraftIfNeeded() != nil else { return }
            }
        }
        onBack?()
    }

    private func bindDraftIfNeeded() -> UUID? {
        if let owner = container.chatManager.currentConversationId { return owner }
        guard case .unsent = composerDrafts.selected, composerDrafts.current.importID == nil,
              let owner = container.chatManager.ensureCurrentConversation(selectOnCreate: false) else {
            attachmentImportMessage = String(localized: "chat.history.create_failed")
            return nil
        }
        do {
            try composerDrafts.bindPending(to: owner)
            container.chatManager.currentConversationId = owner
            return owner
        } catch {
            attachmentImportMessage = error.localizedDescription
            return nil
        }
    }

    private func openHostWorkspacePicker(_ tab: IOSHostWorkspacePickerSheet.Tab) {
        composerFocused = false
        guard bindDraftIfNeeded() != nil else { return }
        activeSheet = .hostWorkspacePicker(tab)
    }

    private func openConversationAccess() {
        composerFocused = false
        if let owner = bindDraftIfNeeded() { activeSheet = .access(owner) }
    }

    private func openConversationSettings() {
        prepareParameterEditorOwnerIfPossible()
        activeSheet = .moreSettings
    }

    private func applyPermissionMode(_ mode: ApplePermissionMode) {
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

    private var permissionReadyForSubmission: Bool {
        !conversationActions.locked && permissionChangeID == nil && failedPermissionMode == nil
    }

    private func composerAccessSummary(toolset: String?, extra: Int) -> some View {
        let mode = Text(permissionMode.title).font(.caption.weight(.semibold))
        return ViewThatFits(in: .horizontal) {
            if let toolset {
                HStack(spacing: 4) {
                    mode
                    Text(verbatim: "·")
                    Text(verbatim: toolset).foregroundStyle(.secondary)
                    if extra > 0 { Text("+\(extra)").monospacedDigit() }
                }
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
                HStack(spacing: 5) {
                    mode
                    Image(systemName: "wrench.and.screwdriver").accessibilityHidden(true)
                    if extra > 0 { Text(verbatim: "\(extra + 1)").monospacedDigit() }
                }
                .lineLimit(1)
                .fixedSize(horizontal: true, vertical: false)
            }
            mode.lineLimit(2).fixedSize(horizontal: false, vertical: true)
        }
        .font(.caption.weight(.medium))
    }

    private var composerPermissionMenu: some View {
        AppleConversationAccessMenu(
            owner: container.chatManager.currentConversationId?.uuidString ?? "",
            showsToolsets: container.chatManager.getCurrentModel()?.isWebBackend != true,
            toolsetsEnabled: !processingState.blocksInput,
            ensureOwner: { bindDraftIfNeeded()?.uuidString }
        ) {
            if permissionApplicationStatus != "saved" {
                Text(permissionApplicationStatusText)
                    .accessibilityIdentifier("chat.controls.permission.status")
                Divider()
            }
            ForEach(ApplePermissionMode.allCases, id: \.self) { mode in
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
                    .foregroundStyle(permissionApplicationStatus == "failed" ? DesignTokens.dangerColor :
                        (permissionMode == .allowAll ? DesignTokens.warningColor : Color.primary))
                    .overlay(alignment: .bottomTrailing) {
                        if ["checking", "saving", "pending"].contains(permissionApplicationStatus) {
                            Image(systemName: "clock.fill")
                                .font(.system(size: 10))
                                .background(.background, in: Circle())
                                .offset(x: 4, y: 2)
                        }
                    }
                composerAccessSummary(toolset: name, extra: extra)
            }
            .foregroundStyle(colorScheme == .dark ? Color.white : Color.black)
            .padding(.horizontal, 8)
            .frame(minWidth: 44, minHeight: 36)
            .background(
                Capsule(style: .continuous)
                    .fill(Color.primary.opacity(0.05))
            )
            .frame(minHeight: 44)
            .contentShape(Rectangle())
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
                        .font(.subheadline)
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


    private func commandResult(_ result: HostToolTextSnapshot, compact: Bool) -> some View {
        ChatCommandResult(snapshot: result, compact: compact) {
            withAnimation(DesignTokens.disclosureAnimation) { slashCommandOutput = nil }
        }
        .id(result.id)
        .transition(.opacity)
    }

    private var chatComposer: some View {
        VStack(alignment: .leading, spacing: 0) {
            IOSPendingEditAction(owner: container.chatManager.currentConversationId, ownerIsRunning: processingState.blocksInput)
            if let composerReasoningError { Text(composerReasoningError).font(.footnote).foregroundStyle(DesignTokens.dangerColor).padding(.horizontal) }
            if let commandError {
                Text(commandError).font(.callout).foregroundStyle(DesignTokens.dangerColor).padding(.horizontal)
                    .accessibilityIdentifier("chat.command.error")
            }
            if !messageSlots.isEmpty, let result = slashCommandOutput {
                commandResult(result, compact: true)
            }
            if commandsVisible {
                let rawCommands = availableCommands
                let trimmed = inputText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                let commands = trimmed == "/" ? rawCommands.filter { $0 != .help } : rawCommands
                AppleSlashCommandPanel(
                    commands: commands,
                    highlightedID: highlightedCommandID ?? commands.first?.rawValue,
                    select: { completeCommand($0) },
                    accessibilityTitle: "composer.command.help",
                    identifierPrefix: "chat.command."
                )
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
            if composerHostName != nil && hostQueueReady && !hostControlsInHeader {
                hostComposerToolbar
            } else {
                dispatchHint.padding(.horizontal, 16)
            }
            if let queueError, hostQueueReady, queueOwner == container.chatManager.currentConversationId {
                HStack(spacing: 12) {
                    Text(queueError.message).font(.subheadline).foregroundStyle(.primary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button(String(localized: "common.retry")) { Task { await reloadQueue() } }
                        .disabled(queueBusy || submittingQueueID != nil)
                        .accessibilityIdentifier("chat.queue.retry")
                }
                .padding(.horizontal, 16)
            }
            if queueOwner == container.chatManager.currentConversationId, let head = queuedMessages.first {
                if horizontalSizeClass == .compact && (commandsVisible || expertMentionsVisible) {
                    // A command can operate on the head. Keep it readable while
                    // suggestions are open instead of stacking two scroll lists.
                    Button {
                        dismissedCommand = inputText
                        dismissedExpertMention = inputText
                    } label: {
                        HStack(spacing: 8) {
                            Label(AppleQueueCopy.queuedHeader(count: queuedMessages.count), systemImage: "clock")
                                .font(.footnote.weight(.medium))
                            Text(verbatim: head.content)
                                .font(.footnote)
                                .lineLimit(1)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            Image(systemName: "chevron.up").font(.footnote).accessibilityHidden(true)
                        }
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(minHeight: 44)
                        .padding(.horizontal, DesignTokens.spacing_lg)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.nolaTactileControl)
                    .accessibilityIdentifier("chat.queue.preview")
                } else {
                    iosQueuedMessagesTray.disabled(!hostQueueReady || queueBusy || submittingQueueID != nil)
                        .transition(.asymmetric(
                            insertion: .move(edge: .bottom).combined(with: .opacity),
                            removal: .opacity
                        ))
                }
            }
            if showsHostConnectionNotice {
                AppleHostConnectionNotice(
                    reason: hostConnectionPhase == .checking ? currentModelConnectionLabel : hostConnectionReason,
                    checking: hostSkillsInFlightKey != nil,
                    retry: { refreshHostSkillsIfNeeded(for: selectedModel, force: true) },
                    settings: openHostSetup
                )
                .padding(.horizontal, DesignTokens.spacing_md)
            }
            composerEditor
        }
        .task(id: queueSelection) {
            if queueOwner != nil { queueTurn = UUID() }
            queueAdvance = nil
            autoSendIDs.removeAll()
            queueOwner = container.chatManager.currentConversationId
            queuedMessages = []
            queueBusy = false
            queueError = nil
            submittingQueueID = nil
            deferredQueueSelection = hostQueueReady ? nil : queueSelection
            if hostQueueReady { await reloadQueue() }
        }
        .onReceive(NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)) { _ in
            if hostUnavailable { refreshHostSkillsIfNeeded(for: selectedModel) }
        }
        .onChange(of: remoteRunObservationError) { _, error in
            if error != nil { verifyHostAfterFailure() }
        }
        .onChange(of: errorPresentation.occurrenceID) { _, id in
            if id != nil && errorPresentation.conversationID == container.chatManager.currentConversationId {
                verifyHostAfterFailure()
            }
        }
        .onChange(of: hostConnectionPhase) { previous, next in
            guard selectedModel?.isWebBackend == true else { return }
            if next == .unavailable {
                deferredQueueSelection = queueSelection
            } else if next == .connected, previous == .unavailable || deferredQueueSelection == queueSelection {
                let key = queueSelection
                deferredQueueSelection = nil
                Task { @MainActor in
                    guard key == queueSelection, hostQueueReady else { return }
                    await reloadQueue(keepingWarning: queueError == .stale)
                }
                if previous == .unavailable {
                    if let failure = conversationLoadRecovery.failure,
                       failure.conversationID == container.chatManager.currentConversationId {
                        loadMessages(for: failure.conversationID)
                    }
                    if remoteRunObservationError != nil { container.chatManager.retryRemoteRunObservation() }
                }
            }
        }
        .onChange(of: permissionReadyForSubmission) { _, ready in
            if ready { resumeQueueIfReady() }
        }
        .onChange(of: processingState.blocksInput) { _, nowBlocking in
            if !nowBlocking {
                refreshCoreModelSelection()
                resumeQueueIfReady()
            }
        }
    }

    private var iosQueuedMessagesTray: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
        let reviewPending = displayedPermissionRequest != nil || hasPendingUserQuestion
        let compact = horizontalSizeClass == .compact && (composerFocused || dynamicTypeSize.isAccessibilitySize)
        let visibleRows = reviewPending ? (compact && queuedMessages.count > 2 ? 1 : 2) : 3
        return AppleMessageQueueTray(items: queuedMessages, visibleRows: visibleRows, spacing: 6) { index, item in
            HStack(spacing: 8) {
                Text(verbatim: "\(index + 1)").font(.caption2.weight(.semibold).monospacedDigit()).foregroundStyle(.secondary)
                    .frame(width: 18, height: 18).background(Color.primary.opacity(0.06), in: Circle())
                Text(item.content).font(.footnote).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail).frame(maxWidth: .infinity, alignment: .leading)
                Button { steerQueuedMessage(item) } label: {
                    HStack(spacing: 3) {
                        Image(systemName: "bolt.fill").font(.caption2.weight(.semibold))
                        Text(verbatim: processingState.blocksInput ? AppleQueueCopy.interruptAndSend : AppleQueueCopy.steerNow)
                            .font(.footnote.weight(.medium))
                    }
                    .foregroundStyle(DesignTokens.primaryColor).padding(.horizontal, 8).padding(.vertical, 4)
                    .background(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.18 : 0.11), in: Capsule())
                    .frame(minHeight: 44).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityIdentifier("chat.queue.steer.\(item.id)")
                Button { removeQueuedMessage(item) } label: {
                    Image(systemName: "xmark").font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        .frame(width: 44, height: 44).contentShape(Rectangle())
                }.buttonStyle(.plain).accessibilityLabel(AppleQueueCopy.queueRemove).accessibilityIdentifier("chat.queue.remove.\(item.id)")
            }
            .padding(.leading, 8)
            .background(Color.primary.opacity(colorScheme == .dark ? 0.06 : 0.035), in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
        }
        .padding(.horizontal, 12).padding(.vertical, 9)
        .glassSurface(in: shape, strong: false, borderColor: DesignTokens.hairlineBorderColor(for: colorScheme), borderWidth: 0.75, interactive: false)
        .padding(.horizontal, 12).accessibilityElement(children: .contain).accessibilityIdentifier("chat.composer.queued-tray")
    }

    private var queueSelection: String {
        let model = selectedModel ?? container.chatManager.getCurrentModel()
        return [container.chatManager.currentConversationId?.uuidString ?? "", model?.id ?? "", model?.baseURL ?? ""]
            .joined(separator: "|")
    }

    private func continuitySource() -> IOSConversationSource? {
        guard let owner = container.chatManager.currentConversationId else { return nil }
        let model = selectedModel ?? container.chatManager.getCurrentModel()
        if let model, model.isWebBackend {
            guard let (url, token, id) = model.pairedHostConnection,
                  let host = try? AppleContinuityHost(url: url, token: token, id: id,
                    pin: model.tlsCertificateSHA256, name: model.name),
                  let client = try? AppleHostConversationClient(host: host, owner: currentHostOwner ?? owner.uuidString)
            else { return nil }
            return .host(client)
        }
        return .local(container.applicationRuntime, owner.uuidString)
    }

    private var conversationQueue: AppleConversationQueue {
        guard let model = selectedModel ?? container.chatManager.getCurrentModel(), model.isWebBackend else {
            return .local(container.applicationRuntime)
        }
        guard let (url, token, _) = model.pairedHostConnection,
              let endpoint = try? WebAgentProvider.makeEndpoint(baseURL: url, token: token, pinnedCertificateSHA256: model.tlsCertificateSHA256)
        else { return .unavailable }
        return .remote(endpoint)
    }

    private func reloadQueue(keepingWarning: Bool = false) async {
        guard let owner = queueOwner, owner == container.chatManager.currentConversationId,
              !queueBusy, submittingQueueID == nil else { return }
        let revision = UUID(), selection = queueSelection
        queueBusy = true
        queueRevision = revision
        let items: [AppleQueuedMessageItem]
        do {
            items = try await conversationQueue.load(owner.uuidString)
        } catch {
            guard queueRevision == revision, queueSelection == selection else { return }
            queueBusy = false
            guard !Task.isCancelled else { return }
            if !keepingWarning { queueError = .failure }
            checkHostAfterQueueFailure(error)
            return
        }
        guard queueRevision == revision, queueSelection == selection else { return }
        queueBusy = false
        queuedMessages = items
        if !keepingWarning { queueError = nil }
        // A lost link does not change what this view was asked to send. Core
        // takes each queued message only once, so it goes on where it stopped.
        autoSendIDs.formIntersection(items.map(\.id))
        guard case .item(let expected) = queueAdvance, items.first?.id == expected.id else { queueAdvance = nil; return }
        resumeQueueIfReady()
    }

    // Reopening a conversation applies the snapshot in place. Only animate
    // acknowledged edits to this queue, never restoration or reconnection.
    private func applyQueueMutation(_ items: [AppleQueuedMessageItem]) {
        withAnimation(.easeOut(duration: NolaReplyMotion.handoff)) { queuedMessages = items }
        autoSendIDs.formIntersection(items.map(\.id))
    }

    private func checkHostAfterQueueFailure(_ error: Error) {
        guard (error as NSError).domain == NSURLErrorDomain, (error as? URLError)?.code != .cancelled else { return }
        verifyHostAfterFailure()
    }

    private func verifyHostAfterFailure() {
        guard selectedModel?.isWebBackend == true, hostConnectionPhase == .connected else { return }
        hostSkillsLastSuccessAt = nil
        refreshHostSkillsIfNeeded(for: selectedModel)
    }

    private func pauseStaleQueue() {
        queueAdvance = nil
        autoSendIDs.removeAll()
        queueError = .stale
        let selection = queueSelection, revision = queueRevision
        Task { @MainActor in
            guard selection == queueSelection, revision == queueRevision else { return }
            await reloadQueue(keepingWarning: true)
        }
    }

    private func mutateQueue(
        _ op: AppleConversationQueue.Action,
        ticket: ConversationComposerDraftStore.TextSubmissionTicket? = nil
    ) {
        guard !queueBusy, submittingQueueID == nil, let owner = queueOwner,
              container.chatManager.currentConversationId == owner else { return }
        let runtime = conversationQueue, revision = UUID(), selection = queueSelection, turn = queueTurn
        let execution = container.chatManager.executionForConversation(owner)
        let generation = execution?.activeGenerationId
        let expectedRunID: String?
        switch op {
        case .steer, .enqueueNow:
            expectedRunID = processingState.blocksInput
                ? container.chatManager.submissionUseCase.submittedRunID(for: owner) ?? execution?.observedRemoteRun?.run_id
                : ""
        default: expectedRunID = nil
        }
        let previous = queuedMessages
        queueRevision = revision
        queueBusy = true
        queueError = nil
        Task { @MainActor in
            let result: AppleConversationQueueResponse
            do {
                result = try await runtime.apply(op, to: owner.uuidString, expectedRunID: expectedRunID)
            } catch {
                guard queueRevision == revision, selection == queueSelection else { return }
                queueBusy = false
                if error is IOSStaleQueuedMessage || (error as? AppleRemoteHostServiceError)?.code == IOSStaleQueuedMessage.code {
                    pauseStaleQueue()
                    return
                }
                queueAdvance = nil
                autoSendIDs.removeAll()
                queueError = .failure
                checkHostAfterQueueFailure(error)
                return
            }
            // A successful queue action belongs to the submitted draft revision,
            // even if the user is now typing in another conversation. Only
            // the original view can update its tray or initiate a handoff.
            if let ticket {
                let matches: Bool
                switch op {
                case .enqueue(let value): matches = result.item?.content == value
                case .enqueueNow(let value):
                    matches = result.item?.content == value && result.queuedMessages.first == result.item
                case .steer(let id):
                    // Promoting a queued item changes its mode, but never its identity or text.
                    matches = result.item?.id == id && previous.first?.id == id
                        && previous.first?.content == result.item?.content && result.queuedMessages.first == result.item
                case .remove: matches = false
                }
                guard matches, let added = result.item, !added.id.isEmpty,
                      result.queuedMessages.contains(added) else {
                    if queueRevision == revision, selection == queueSelection {
                        queueBusy = false
                        pauseStaleQueue()
                    }
                    return
                }
                let acknowledged = composerDrafts.acknowledgeSubmittedText(ticket)
                // Make room for the outstanding question once the Host has
                // accepted this draft. Never dismiss a newer edit or its IME.
                if acknowledged, case .enqueue = op, hasPendingUserQuestion,
                   selection == queueSelection, queueRevision == revision, inputText.isEmpty {
                    composerFocused = false
                }
            }
            guard queueRevision == revision, selection == queueSelection else { return }
            queueBusy = false
            applyQueueMutation(result.queuedMessages)
            switch op {
            case .remove(let id):
                if result.removed, inputText.isEmpty, let item = previous.first(where: { $0.id == id }) {
                    inputText = item.content
                }
            case .enqueue:
                guard let added = result.item, turn == queueTurn else { return }
                autoSendIDs.insert(added.id)
                if case .awaitingEnqueue(let pending) = queueAdvance, pending == revision {
                    queueAdvance = .item(added)
                }
            case .steer, .enqueueNow:
                guard let item = result.item, queuedMessages.first == item,
                      !item.id.isEmpty, !item.content.isEmpty else { pauseStaleQueue(); return }
                if case .steer(let id) = op,
                   item.id != id || previous.first(where: { $0.id == id })?.content != item.content {
                    pauseStaleQueue()
                    return
                }
                if case .enqueueNow(let text) = op, item.content != text { pauseStaleQueue(); return }
                // Stop or a new submission may have superseded this request.
                guard turn == queueTurn else { return }
                queueAdvance = .item(item)
                if let execution = container.chatManager.executionForConversation(owner),
                   execution.processingState.blocksInput, execution.activeGenerationId == generation {
                    if result.cancelledActiveRun {
                        // Rust has signalled cancellation. A device-side prompt
                        // can still be holding the Swift event reader open.
                        execution.cancelCoreAgentInteractions()
                        if execution.pendingHostPermissionRequest?.deviceBridge == true {
                            execution.cancelHostPermissionInteraction()
                        }
                    } else {
                        container.chatManager.submissionUseCase.cancel(conversationID: owner)
                    }
                }
            }
            resumeQueueIfReady()
        }
    }

    private var canQueueDraft: Bool {
        pendingAttachments.isEmpty && !isImportingAttachments && composerDrafts.current.mentions.isEmpty
    }

    private func enqueueCurrentDraft() {
        if handleTemporaryQuestion() { return }
        guard canQueueDraft else { return }
        let trimmed = inputText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        mutateQueue(.enqueue(trimmed),
                    ticket: composerDrafts.textSubmissionTicket())
    }

    private func steerQueuedMessage(_ item: AppleQueuedMessageItem) {
        NolaHaptics.selection()
        mutateQueue(.steer(item.id))
    }

    private func removeQueuedMessage(_ item: AppleQueuedMessageItem) {
        mutateQueue(.remove(item.id))
    }

    private func resumeQueueIfReady() {
        guard case .item(let expected) = queueAdvance,
              hostQueueReady, !queueBusy, queueError == nil, submittingQueueID == nil, !processingState.blocksInput,
              permissionReadyForSubmission, let owner = queueOwner, owner == container.chatManager.currentConversationId,
              container.chatManager.submissionUseCase.submittedRunID(for: owner) == nil,
              let execution = container.chatManager.executionForConversation(owner),
              execution.canBeginNewMessage, execution.remoteRunObservationError == nil else { return }
        queueAdvance = nil
        guard let head = queuedMessages.first, head.id == expected.id, head.content == expected.content,
              !head.id.isEmpty, !head.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            pauseStaleQueue()
            return
        }
        sendMessage(skipSlashCommands: true, queued: head)
    }

    private func acknowledgeQueueItem(_ item: AppleQueuedMessageItem, owner: UUID, runtime: AppleConversationQueue,
                                      selection: String, revision: UUID) {
        if selection == queueSelection, queueRevision == revision, submittingQueueID == item.id {
            submittingQueueID = nil
            queueBusy = true
            autoSendIDs.remove(item.id)
        }
        Task { @MainActor in
            // Current Core already consumes the admitted head. This exact-ID
            // removal is idempotent and also supports earlier v2 hosts.
            let result = try? await runtime.apply(.remove(item.id), to: owner.uuidString)
            guard selection == queueSelection, queueRevision == revision else { return }
            queueBusy = false
            guard let result, !result.queuedMessages.contains(where: { $0.id == item.id }) else {
                queueAdvance = nil
                autoSendIDs.removeAll()
                queueError = .failure
                return
            }
            applyQueueMutation(result.queuedMessages)
            resumeQueueIfReady()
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
            isGenerating: processingState.blocksInput,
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
            permissionReady: permissionReadyForSubmission && !awaitingHostConfirmation,
            queueReady: !queueBusy && submittingQueueID == nil && queueOwner == container.chatManager.currentConversationId,
            onQueueMessage: canQueueDraft ? { enqueueCurrentDraft() } : nil,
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

    private var availableCommands: [ComposerCommand] { [] }

    private var commandsVisible: Bool { false }
    private func openPromotedSideConversation(_ promotedID: String) {
        if let uuid = UUID(uuidString: promotedID) {
            container.chatManager.currentConversationId = uuid
            loadConversationState(for: uuid, reloadEditor: true, opening: true)
        }
    }

    private func completeCommand(_ id: String, executeIfNoArg: Bool = true) {
        let cmd = ComposerCommand(rawValue: id)
        if cmd == .btw, conversationActions.source != nil {
            inputText = ""
            composerFocused = false
            commandError = nil
            conversationActions.ask("", onPromote: openPromotedSideConversation)
            return
        }
        if executeIfNoArg, cmd?.needsArgument == false {
            inputText = "/" + id
            _ = executeComposerCommand()
            return
        }
        inputText = "/" + id + " "
        composerFocused = true
    }
    private func handleComposerKey(_ key: String) -> Bool {
        guard commandsVisible else { return handleExpertMentionKey(key) }
        if key == "dismiss" { dismissedCommand = inputText; return true }
        let candidates = availableCommands
        guard !candidates.isEmpty else { return true }
        let index = candidates.firstIndex { $0.rawValue == highlightedCommandID } ?? 0
        if key == "complete" {
            completeCommand(candidates[index].rawValue, executeIfNoArg: false)
        } else if key == "accept" {
            if highlightedCommandID != nil {
                completeCommand(candidates[index].rawValue, executeIfNoArg: true)
            } else if let parsed = ComposerCommand.parse(inputText), parsed.command != nil {
                _ = executeComposerCommand()
            } else {
                completeCommand(candidates[index].rawValue, executeIfNoArg: true)
            }
        } else {
            highlightedCommandID = candidates[(index + (key == "up" ? -1 : 1) + candidates.count) % candidates.count].rawValue
        }
        return true
    }
    /// Temporary questions never enter the ordinary turn or its persistent queue.
    /// The disabled command palette must not activate other slash commands here.
    private func handleTemporaryQuestion() -> Bool {
        guard ComposerCommand.parseIOSInput(inputText)?.command == .btw else { return false }
        _ = executeComposerCommand()
        return true
    }

    private func executeComposerCommand() -> Bool {
        guard let parsed = ComposerCommand.parseIOSInput(inputText) else { return false }
        let rawInput = inputText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let command = parsed.command else {
            commandError = ComposerCommand.invalidMessage; return true
        }
        guard pendingCommand == nil else { return true }
        let owner = container.chatManager.currentConversationId
        let running = processingState.blocksInput
        if let error = command.validationError(running: running, hasConversation: owner != nil, argument: parsed.argument) {
            commandError = error
            return true
        }
        let draftTicket = composerDrafts.textSubmissionTicket()
        if command == .btw {
            let copy = AppleContinuityText(conversationLocale)
            guard conversationActions.source != nil else { commandError = copy("connectHost"); return true }
            composerFocused = false
            commandError = nil
            if parsed.argument.isEmpty {
                composerDrafts.acknowledgeSubmittedText(draftTicket)
                conversationActions.ask("", onPromote: openPromotedSideConversation)
            } else {
                conversationActions.ask(parsed.argument, onPromote: openPromotedSideConversation) {
                    composerDrafts.acknowledgeSubmittedText(draftTicket)
                }
            }
            return true
        }
        if command == .now {
            if !running, !parsed.argument.isEmpty {
                // A new turn may have started on the Host since this view
                // became idle. Use normal admission without cancelling it.
                // Remove only the command prefix so mentions stay attached.
                var draft = composerDrafts.current
                let body = draft.text.drop(while: { !$0.isWhitespace }).drop(while: { $0.isWhitespace })
                let prefix = NSRange(location: 0, length: draft.text.utf16.count - body.utf16.count)
                draft.mentions = AppleDraftMention.replacing(draft.mentions, range: prefix, with: "")
                draft.text = String(body)
                composerDrafts.current = draft
                sendMessage(skipSlashCommands: true)
                return true
            }
            if parsed.argument.isEmpty && queuedMessages.isEmpty {
                commandError = AppleQueueCopy.empty
                return true
            }
            guard parsed.argument.isEmpty || canQueueDraft else {
                commandError = AppleQueueCopy.textOnly
                return true
            }
            guard !queueBusy, submittingQueueID == nil, let owner, queueOwner == owner else {
                commandError = AppleQueueCopy.failure
                return true
            }
            commandError = nil
            if parsed.argument.isEmpty, let head = queuedMessages.first {
                mutateQueue(.steer(head.id), ticket: draftTicket)
            } else {
                mutateQueue(.enqueueNow(parsed.argument), ticket: draftTicket)
            }
            return true
        }
        if command.runsInCore(argument: parsed.argument) {
            let selection = queueSelection
            let runtime = conversationQueue
            let requestID = UUID()
            pendingCommand = requestID
            commandError = nil
            dismissedCommand = inputText
            Task { @MainActor in
                defer { if pendingCommand == requestID { pendingCommand = nil } }
                do {
                    let result = try await runtime.executeCommand(rawInput, conversationID: owner?.uuidString.lowercased())
                    guard pendingCommand == requestID, queueSelection == selection else { return }
                    guard result.ok, result.kind != "error" else {
                        commandError = result.output ?? ComposerCommand.invalidMessage
                        return
                    }
                    if command == .guide && running && result.kind != "message" { throw ComposerCommand.GuidanceUnavailable() }
                    if result.stateChanged == true {
                        loadConversationState(for: owner, reloadEditor: false)
                        refreshComposerReasoning()
                    }
                    if result.kind == "message" {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        if let out = result.output, !out.isEmpty {
                            withAnimation(DesignTokens.disclosureAnimation) {
                                slashCommandOutput = .init(title: result.title ?? "/\(command.rawValue)", text: out)
                            }
                        }
                        return
                    }
                    guard composerDrafts.textSubmissionTicket() == draftTicket else { return }
                    if result.kind == "action" && result.action == "new_conversation" {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        slashCommandOutput = nil
                        _ = container.chatManager.startConversation()
                    } else if result.action == "open_conversation", let copy = result.argument, !copy.isEmpty {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        // A copy on another host stays there until its list syncs.
                        if case .local = runtime {
                            NotificationCenter.default.post(name: .nolaOpenChatTab, object: copy)
                        } else if let out = result.output {
                            slashCommandOutput = .init(title: result.title ?? "/\(command.rawValue)", text: out)
                        }
                    } else if result.kind == "prompt" {
                        inputText = result.prompt ?? ""
                        if !inputText.isEmpty { sendMessage(skipSlashCommands: true) }
                    } else if result.action == "open_model_picker" {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        openModelTab()
                    } else if result.action == "open_experts" {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        openExpertPicker()
                    } else if result.action == "toggle_plan" {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        activeSheet = .inspector(.goals)
                    } else if result.action == "steer_now" {
                        composerDrafts.acknowledgeSubmittedText(draftTicket)
                        let steerText = (result.prompt ?? parsed.argument).trimmingCharacters(in: .whitespacesAndNewlines)
                        if !steerText.isEmpty {
                            inputText = steerText
                            sendMessage(skipSlashCommands: true)
                        }
                    } else {
                        commandError = ComposerCommand.invalidMessage
                    }
                } catch {
                    if pendingCommand == requestID, queueSelection == selection { commandError = error.localizedDescription }
                }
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
        case .plan: activeSheet = .inspector(.goals)
        case .goal:
            guard bindDraftIfNeeded() != nil else { inputText = rawInput; return true }
            initialGoalObjective = parsed.argument.trimmingCharacters(in: .whitespacesAndNewlines)
            activeSheet = .inspector(.goals)
        case .search: NotificationCenter.default.post(name: .nolaSearchConversations, object: parsed.argument)
        case .stop: stopGeneration()
        default: break
        }
        return true
    }

    private func applyExpertHistoryContinuation(_ continuation: IOSExpertHistoryContinuation? = nil) {
        guard let request = continuation ?? expertHistoryContinuation,
              container.chatManager.currentConversationId == request.parentID else { return }
        do {
            guard try container.applicationRuntime.conversationSourceOwner(conversationID: request.parentID.uuidString) == .local,
                  let association = expertLocalRoom else {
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
            if let expertDirectoryError { Text(expertDirectoryError).foregroundStyle(DesignTokens.dangerColor).padding() }
        }.task { await reloadExpertDirectory() }
    }

    private func refreshAvailableChatModels() {
        refreshModelCatalog()
        if container.chatManager.currentConversationId == nil { _ = restoreUnsentConfiguration() }
        refreshComposerReasoning()
    }

    private func refreshCoreModelSelection() {
        guard let manager = container.chatManager, let owner = manager.currentConversationId, !manager.processingState.blocksInput,
              let conversation = manager.conversation(for: owner) else { return }
        if activeBotIdentity != conversation.botIdentity { activeBotIdentity = conversation.botIdentity }
        guard selectedModel != conversation.selectedModelInfo || manager.selectedModelInfo != conversation.selectedModelInfo
                || (selectedModel == nil && manager.modelFallbackNotice != conversation.modelUnavailableReason) else { return }
        applyConversationModel(conversation)
    }

    private func refreshLocalExpertDirectory() {
        guard expertRemoteSource == nil, canBrowseExpertDirectory,
              container.chatManager.getCurrentModel()?.isWebBackend != true else { return }
        Task { await reloadExpertDirectory() }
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
            (query.isEmpty || $0.matches(query)) }
            .map { ExpertMentionCandidate(id: $0.id, name: $0.displayName, detail: $0.displayDescription) }
        let association = expertRemoteSource == nil ? expertLocalRoom : expertRemoteRoom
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
        let association = expertRemoteSource != nil ? expertRemoteRoom : expertLocalRoom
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

    private func refreshModelCatalog() {
        catalogTask?.cancel()
        catalogFailed = false
        let runtime = container.applicationRuntime
        catalogTask = Task { @MainActor in
            do {
                let profiles = try await runtime.listModelProfilesWithOffAsync()
                guard !Task.isCancelled else { return }
                modelCatalog = ChatModelMenuCatalog(profiles: profiles)
            } catch {
                guard !Task.isCancelled else { return }
                catalogFailed = true
                container.logger.log(.error, "ChatView", "Failed to refresh configured model catalog")
            }
            catalogTask = nil
        }
    }

    private func openModelTab() {
        NotificationCenter.default.post(name: .nolaOpenModelTab, object: nil)
    }

    private func openHostSetup() {
        composerFocused = false
        NotificationCenter.default.post(name: .nolaOpenModelTab, object: IOSModelSetupSection.host)
    }

    @discardableResult
    private func restoreUnsentConfiguration() -> Bool {
        guard case .unsent = composerDrafts.selected else { return false }
        func unavailable(_ message: String?) -> Bool {
            selectedModel = nil
            container.chatManager.selectedModelInfo = nil
            modelConfigurationMessage = message
            return false
        }
        do {
            if composerDrafts.current.configuration == nil, !composerDrafts.current.restored,
               composerDrafts.persistenceError == nil,
               let initial = ModelSelectionManager.preferredNewChatModel() {
                composerDrafts.current.configuration = .init(model: initial,
                    parameters: ModelParametersStore.shared.loadParameters(for: initial.id, isLocal: initial.isLocal))
            }
            guard let configuration = composerDrafts.current.configuration else {
                return unavailable(messageSlots.isEmpty ? nil : String(localized: "chat.setup.pickBody"))
            }
            let catalog = try ModelSelectionManager.availableModels(using: container.applicationRuntime)
            guard let model = try? IOSDraftModelResolver.resolve(configuration, catalog: catalog) else {
                return unavailable(String(localized: "chat.model.unavailable_notice"))
            }
            selectedModel = model
            modelConfigurationMessage = nil
            container.chatManager.selectModel(model, persistAsDefault: false)
            return true
        } catch {
            return unavailable(String(localized: "chat.setup.readFailed"))
        }
    }

    @discardableResult
    private func selectChatModel(_ model: ModelInfo) -> Bool {
        if container.chatManager.currentConversationId == nil {
            composerDrafts.current.configuration = .init(model: model,
                parameters: ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal))
        }
        do { try container.chatManager.persistSelectedModelForCurrentConversation(model) }
        catch { attachmentImportMessage = error.localizedDescription; return false }
        selectedModel = model
        modelConfigurationMessage = nil
        container.chatManager.selectModel(model, persistAsDefault: false)
        refreshHostSkillsIfNeeded(for: model)
        return true
    }

    /// A Bot answers here while nothing has been said, and otherwise in a conversation of its own.
    /// The message being written goes along.
    private func chooseBot(_ bot: IOSBotRecord?, fromHost: Bool) {
        let owner = container.chatManager.currentConversationId
        let same = bot?.id == activeBotIdentity?.id && fromHost == (selectedModel?.isWebBackend == true)
        guard !isImportingAttachments, !same else { return }
        composerFocused = false
        Task { @MainActor in
            let chosen = await bots.choose(bot, fromHost: fromHost, in: owner, container)
            guard container.chatManager.currentConversationId == owner else { return }
            guard let chosen, let next = UUID(uuidString: chosen) else {
                attachmentImportMessage = bots.errorMessage
                return
            }
            guard next != owner else { refreshCoreModelSelection(); return }
            composerDrafts.handOver(to: next)
            NotificationCenter.default.post(name: .nolaOpenChatTab, object: next)
        }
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

        // Core replaces the turn here and, for a chat of a paired computer, on that computer too.
        if expertSourceOwner != .unavailable,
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
                createdAtMs: draft.createdAtMs,
                sourceConversationID: owner.uuidString,
                sourceMessageID: draft.sourceMessageID,
                expectedSourceRevision: sourceRevision,
                expectedMessageRevision: messageRevision,
                text: draft.text,
                mentions: draft.mentions
            )
            isRetryingAssistantMessage = true
            Task { @MainActor [selectedModel] in
                defer { isRetryingAssistantMessage = false }
                do {
                    guard container.chatManager.currentConversationId == owner, let selectedModel else { throw IOSChatModelChanged() }
                    let target = try await container.chatManager.sendEditedMessage(submission, expectedModel: selectedModel)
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

    private func sendMessage(skipSlashCommands: Bool = false, queued: AppleQueuedMessageItem? = nil) {
        if !skipSlashCommands, queued == nil, handleTemporaryQuestion() { return }
        guard permissionReadyForSubmission, !processingState.blocksInput,
              container.chatManager.canBeginNewMessage else { return }
        errorPresentation.clear()
        remoteRunObservationError = nil
        container.chatManager.dismissErrorRecovery()
        container.chatManager.clearHostPermissionSubmissionError()
        do { try container.chatManager.validateNewMessageAdmission() }
        catch is IOSLocalRunAdmissionError {
            container.chatManager.followLocalRun()
            return
        } catch {
            errorPresentation.observe(.error(error.localizedDescription), conversationID: container.chatManager.currentConversationId)
            return
        }
        expertSendError = nil
        let selectedExpertSourceEpoch = expertRemoteSource?.epoch
        let selectedExperts: [AppleMainExpertSelectionEntry]
        do { selectedExperts = queued == nil ? try capturedMainExperts() : [] }
        catch { expertSendError = error.localizedDescription; return }
        let mentionSegments = queued == nil ? AppleDraftMention.segments(composerDrafts.current.mentions, in: inputText) : nil
        if !selectedExperts.isEmpty, pendingAttachments.isEmpty,
           mentionSegments?.segments.contains(where: { $0.agentID == nil && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) != true {
            expertSendError = String(localized: "Write what you want the expert to do.")
            return
        }
        let typedMessage = queued?.content ?? (mentionSegments == nil ? inputText.trimmingCharacters(in: .whitespacesAndNewlines) : inputText)
        let attachmentsToSend = queued == nil ? pendingAttachments : []
        guard queued != nil || !isImportingAttachments else { return }
        guard !typedMessage.isEmpty || !attachmentsToSend.isEmpty else { return }
        if container.chatManager.currentConversationId == nil, !restoreUnsentConfiguration() {
            if availableModels.isEmpty { activeAlert = .noModelWarning }
            else { openModelTab() }
            return
        }
        guard let expectedModel = selectedModel else {
            refreshCoreModelSelection()
            if selectedModel != nil { return }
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
            if let queued, let owner = queueOwner {
                // The Core queue owns this text until admission. Leave the editor's CAS ticket untouched.
                var submission = ConversationComposerDraftStore()
                submission.select(owner)
                submission.current.text = queued.content
                prepared = try container.chatManager.submissionUseCase.prepare(initialParameters: nil, drafts: &submission, expectedModel: expectedModel)
                submittingQueueID = queued.id
            } else {
                prepared = try container.chatManager.submissionUseCase.prepare(
                    initialParameters: container.chatManager.currentConversationId == nil ? composerDrafts.current.configuration?.parameters : nil,
                    drafts: &composerDrafts, expectedModel: expectedModel)
            }
        } catch {
            if error is IOSChatModelChanged { refreshCoreModelSelection() }
            attachmentImportMessage = error.localizedDescription
            return
        }
        // Keep the keyboard dismissed when the editor becomes editable again.
        composerFocused = false
        NolaHaptics.send()
        let conversationId = prepared.conversationID
        let execution = prepared.execution

        let userMessageId = prepared.identity.visibleUserMessageID
        let assistantMessageId = prepared.identity.visibleAssistantMessageID
        let stageTurn: @MainActor @Sendable () -> Void = {
            guard responseAssistantIDs[conversationId] != assistantMessageId else { return }
            let pair = [
                ChatMessage(id: userMessageId, role: .user, content: userMessage, includeInContext: true,
                            metadata: userAttachmentMeta ?? [:]),
                ChatMessage(id: assistantMessageId, role: .assistant, content: "", includeInContext: true)
            ]
            responseAssistantIDs[conversationId] = assistantMessageId
            submittedTurns[conversationId] = pair
            guard container.chatManager.currentConversationId == conversationId else { return }
            activeResponseConversationID = conversationId
            activeAssistantMessageID = assistantMessageId
            if queued == nil {
                messages.append(contentsOf: pair)
            } else {
                // The journal may already have delivered one of these IDs.
                messages = ChatSubmissionPresentationPolicy.merging(persisted: messages, submitted: pair)
            }
            container.logger.log(.debug, "ChatView", "Submission presentation staged", metadata: [
                "conversationId": conversationId.uuidString,
                "visibleCount": String(messageSlots.count),
                "submittedCount": String(pair.count)
            ])
        }
        // The queue item itself is the pending presentation. Do not show it
        // as a sent chat message until Core confirms this exact submission.
        if queued == nil { stageTurn() }

        let responseStateCancellable: AnyCancellable? = observeAssistantDraftStream(
            execution: execution, assistantId: assistantMessageId, afterUserId: userMessageId
        )

        let capabilities = Set([
            hybridFilesEnabled ? "files_read" : nil,
            hybridFilesEnabled ? "files_write" : nil,
            hybridClipboardEnabled ? "clipboard" : nil,
            hybridLocationEnabled ? "location" : nil,
            hybridCalendarEnabled ? "calendar" : nil,
            hybridDataSourcesEnabled ? "data_sources" : nil,
        ].compactMap { $0 })

        let queue = queued == nil ? nil : conversationQueue
        let revision = queueRevision, selection = queueSelection, turn = UUID()
        queueTurn = turn
        queueAdvance = nil
        if queued == nil { autoSendIDs.removeAll() }
        container.chatManager.submissionUseCase.start(prepared, input: .init(
            prompt: promptMessage, displayText: userMessage, metadata: userAttachmentMeta,
            attachments: attachmentsToSend,
            responseStyle: selectedResponseStyle,
            preferredHostID: container.chatManager.preferredNativeAppHostId,
            hybridToolsEnabled: hybridSurfaceActive, hybridCapabilities: capabilities, selectedExperts: selectedExperts,
            expertMentions: mentionSegments, expertSelectionSourceEpoch: selectedExpertSourceEpoch, queuedMessageID: queued?.id),
            observers: [responseStateCancellable].compactMap { $0 }, onCommit: {
                if let queued, let queue {
                    stageTurn()
                    acknowledgeQueueItem(queued, owner: conversationId, runtime: queue, selection: selection, revision: revision)
                }
            }, onSettled: { completedNormally in
                guard turn == queueTurn, selection == queueSelection, queueOwner == conversationId else { return }
                if completedNormally, queueAdvance == nil, queueError == nil {
                    if let next = queuedMessages.first(where: { $0.id != queued?.id }), autoSendIDs.contains(next.id) {
                        queueAdvance = .item(next)
                    } else if queueBusy {
                        queueAdvance = .awaitingEnqueue(queueRevision)
                    }
                }
                resumeQueueIfReady()
            }) { result in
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
                // Expose post-stream actions before refreshing any open inspector.
                if responseAssistantIDs[conversationId] == assistantMessageId {
                    responseAssistantIDs[conversationId] = nil
                }
                if activeAssistantMessageID == assistantMessageId {
                    activeAssistantMessageID = nil
                    activeResponseConversationID = nil
                }

                refreshAfterTurn(for: conversationId)
            } catch {
                if let queued, selection == queueSelection, revision == queueRevision, submittingQueueID == queued.id {
                    submittingQueueID = nil
                    queueAdvance = nil
                    if error is IOSStaleQueuedMessage { pauseStaleQueue() }
                    else if !(error is CancellationError) { queueError = .failure }
                }
                if error is IOSStaleQueuedMessage { return }
                if error is CancellationError {
                    let hasPartial = !execution.currentResponse.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || !execution.thinking.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                        || !execution.hostToolEvents.isEmpty
                        || !execution.agentTraceProjection.activities.isEmpty
                    if hasPartial {
                        updateAssistantDraft(
                            assistantId: assistantMessageId,
                            afterUserId: userMessageId,
                            content: execution.currentResponse,
                            thinking: execution.thinking,
                            thinkingFinished: true,
                            hostToolEvents: execution.hostToolEvents,
                            traceActivities: execution.agentTraceProjection.activities,
                            tracePhase: execution.agentTraceProjection.phase,
                            taskProjection: execution.agentTaskProjection.tasks.isEmpty ? nil : execution.agentTaskProjection,
                            metadata: execution.latestResponseMeta
                        )
                    } else if container.chatManager.currentConversationId == conversationId {
                        messages.removeAll { $0.id == assistantMessageId }
                    }
                    applyCommittedAssistantProjection(execution.committedAssistantProjection)
                    return
                }
                if error is IOSLocalRunAdmissionError {
                    do {
                        if queued == nil { _ = try composerDrafts.restoreRejectedSubmission(prepared.draft, conversationID: conversationId) }
                    } catch { attachmentImportMessage = error.localizedDescription }
                    submittedTurns.removeValue(forKey: conversationId)
                    if container.chatManager.currentConversationId == conversationId {
                        messages.removeAll { $0.id == userMessageId || $0.id == assistantMessageId }
                        container.chatManager.followLocalRun()
                    }
                    return
                }
                if queued == nil, let rejection = ChatManager.mainExpertRejection(error), rejection.permitsDraftRestore {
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
                let routeChanged = error is IOSChatModelChanged
                let rejectedBeforeDispatch = routeChanged || (!hasPartialProgress
                    && execution.committedAssistantProjection == nil
                    && (error is DeviceAgentCoordinatorError || error is IOSApplicationRuntimeError || error is IOSConversationPermissionError))
                if rejectedBeforeDispatch {
                    submittedTurns.removeValue(forKey: conversationId)
                    var feedback = displayedError
                    let restoreDraft = routeChanged || error is IOSConversationPermissionError
                    if queued == nil, restoreDraft {
                        do { _ = try composerDrafts.restoreRejectedSubmission(prepared.draft, conversationID: conversationId) }
                        catch { feedback = error.localizedDescription }
                    }
                    if container.chatManager.currentConversationId == conversationId {
                        messages.removeAll { $0.id == userMessageId || $0.id == assistantMessageId }
                        if routeChanged { refreshCoreModelSelection() }
                        if queued == nil, !restoreDraft, inputText.isEmpty, pendingAttachments.isEmpty {
                            composerDrafts.current = prepared.draft.originalDraft
                        }
                        errorPresentation.observe(.error(feedback), conversationID: conversationId)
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
        queueTurn = UUID()
        queueAdvance = nil
        autoSendIDs.removeAll()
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
        func applyDraft(_ rows: inout [ChatMessage]) -> Bool {
            ChatMessageDraftReducer.upsertAssistant(
                in: &rows,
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
        if let slot = messageSlots.last(where: { $0.message.id == assistantId }) {
            slot.update(applyDraft)
        } else {
            _ = applyDraft(&messages)
        }
    }

    private func applyCommittedAssistantProjection(_ snapshot: IOSCommittedAssistantProjection?) {
        guard let snapshot, container.chatManager.ownsCommittedAssistantProjection(snapshot),
              let conversationID = container.chatManager.currentConversationId else { return }
        // A queued A2UI action starts a canonical Run without the composer's
        // optimistic bubble. Hydrate its committed window before merging the
        // first assistant projection; never fabricate a local Message owner.
        let messageID = UUID(uuidString: snapshot.message.messageID)
            ?? IOSCanonicalMessageIdentity.stableUUID(for: snapshot.message.messageID)
        if !messageSlots.contains(where: { $0.message.role == .assistant && $0.message.id == messageID }) {
            loadMessages(for: conversationID)
        }
        // A late query for a sidebar-hidden conversation cannot create or
        // mutate a bubble in the currently selected conversation.
        messageSlots.last { $0.message.id == messageID }?.update { row in
            ChatMessageDraftReducer.applyCommitted(snapshot, in: &row, conversationID: conversationID.uuidString)
        }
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
            // Once the rows are replaced the previous owner is no longer
            // confirmed, even if we switch back before this read completes.
            conversationLoadRecovery.retire()
            historySequence = nil
            historyBeforeOrdinal = nil
            hasMoreHistory = false
            currentConversationTitle = L10n.chatConversationDefaultTitle
            messages = submittedTurns[owner] ?? []
        }
        let worker = openingRequest?.take(for: owner, revision: container.chatManager.runtimeSnapshot(for: owner)?.revision)
            ?? IOSOpeningHistory.start(owner: owner, runtime: container.applicationRuntime)
        let apply: @MainActor @Sendable () async -> Void = {
            let result = await withTaskCancellationHandler(operation: { await worker.result }, onCancel: { worker.cancel() })
            guard !Task.isCancelled, container.chatManager.currentConversationId == owner else { return }
            openingHistory = nil
            loadMessages(for: owner, openedWindow: result)
        }
        // An already finished read can render in the first layout pass. A slow
        // read always suspends without blocking navigation or the main thread.
        if #available(iOS 26, *) {
            openingHistory = Task.immediate(operation: apply)
        } else {
            openingHistory = Task(operation: apply)
        }
    }

    private func loadEarlierHistory() async throws -> Bool {
        guard let owner = container.chatManager.currentConversationId,
              let cursor = historyBeforeOrdinal, let sequence = historySequence,
              let first = messageSlots.first?.message.id, !processingState.blocksInput else { return false }
        let page = try await container.applicationRuntime.loadConversationProjectionWindowV1Async(
            id: owner.uuidString, beforeOrdinal: cursor, limit: 80, contentByteLimit: 512_000)
        guard !Task.isCancelled, owner == container.chatManager.currentConversationId,
              historyBeforeOrdinal == cursor, historySequence == sequence,
              messageSlots.first?.message.id == first, !processingState.blocksInput else { return false }
        guard page.eventSequence == sequence else { openHistory(for: owner); return false }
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

    /// Reconciles persisted projection state after a turn completes without clearing visible
    /// bubbles or running 512 KB SQLite/JSON decoding synchronously on `@MainActor`.
    private func reloadMessagesAfterTurn(for owner: UUID) {
        guard container.chatManager.currentConversationId == owner else { return }
        guard container.conversationStore is LocalConversationStore else {
            loadMessages(for: owner)
            return
        }
        openingHistory?.cancel()
        let worker = IOSOpeningHistory.start(owner: owner, runtime: container.applicationRuntime)
        openingHistory = Task { @MainActor in
            let result = await withTaskCancellationHandler(operation: { await worker.result }, onCancel: { worker.cancel() })
            guard !Task.isCancelled, container.chatManager.currentConversationId == owner else { return }
            openingHistory = nil
            loadMessages(for: owner, openedWindow: result)
        }
    }

    private func loadMessages(for convId: UUID?, openedWindow: Result<IOSOpeningHistory, Error>? = nil) {
        guard convId == container.chatManager.currentConversationId else { return }
        openingHistory?.cancel()
        openingHistory = nil
        container.logger.log(.debug, "ChatView", "Loading conversation presentation", metadata: [
            "conversationId": convId?.uuidString ?? "none",
            "visibleCount": String(messageSlots.count),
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
                let rawPresented = ready?.messages ?? IOSConversationProjectionPresenter.messages(from: projection)
                let presented = conversationLoadRecovery.confirmedConversationID == id
                    ? ChatMessageDraftReducer.preservingHydratedJournals(in: rawPresented, existing: messages)
                    : rawPresented
                if let ready {
                    IOSOpeningHistory.log.debug("Applying page after \(String(describing: ready.started.duration(to: .now)), privacy: .public)")
                }
                messages = ChatSubmissionPresentationPolicy.merging(
                    persisted: presented, submitted: submittedTurns[id] ?? []
                )
                conversationLoadRecovery.didLoad(id)
                container.logger.log(.debug, "ChatView", "Canonical presentation applied", metadata: [
                    "conversationId": id.uuidString,
                    "persistedCount": String(presented.count),
                    "visibleCount": String(messageSlots.count)
                ])
                submittedTurns[id] = ChatSubmissionPresentationPolicy.pendingSubmission(
                    submittedTurns[id], persisted: presented
                )
                let unappliedHeads = ChatMessageDraftReducer.unappliedJournalHeads(window.assistantJournalHeads, in: messages)
                if !unappliedHeads.isEmpty {
                    container.chatManager.refreshJournalPresentations(unappliedHeads)
                }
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
    private func loadCompactionSource(_ request: IOSCompactionSourceRequest) async -> ChatCompactionSourceLookupResult {
        guard let conversationID = container.chatManager.currentConversationId,
              request.conversationID == conversationID,
              let projectionStore = container.conversationStore as? ConversationProjectionStore,
              ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: messages)
        else { return .failed }
        if let target = ChatCompactionSourceNavigator.targetMessageID(sourceItemIDs: request.sourceItemIDs, messages: messages) {
            return .found(target)
        }

        let isLocal = container.conversationStore is LocalConversationStore
        let runtime = container.applicationRuntime
        func fetchWindow(beforeOrdinal: Int64?) async throws -> IOSConversationProjectionWindowV1 {
            if isLocal {
                return try await runtime.loadConversationProjectionWindowV1Async(
                    id: conversationID.uuidString, beforeOrdinal: beforeOrdinal, limit: 80, contentByteLimit: 512_000)
            }
            return try projectionStore.loadConversationProjectionWindow(
                conversationId: conversationID, beforeOrdinal: beforeOrdinal, limit: 80, contentByteLimit: 512_000)
        }

        let initialWindow: IOSConversationProjectionWindowV1
        do { initialWindow = try await fetchWindow(beforeOrdinal: nil) }
        catch {
            container.logger.log(.error, "ChatView", "Failed to establish compacted source history snapshot", metadata: ["error": error.localizedDescription])
            return .failed
        }
        let initialMessages = IOSConversationProjectionPresenter.messages(from: initialWindow.projection)
        guard !Task.isCancelled, container.chatManager.currentConversationId == conversationID,
              ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: messages) else { return .failed }

        let expectedRevision = initialWindow.projection.revision
        let expectedEventSequence = initialWindow.eventSequence
        var requestFoundInSnapshot = ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: initialMessages)
        var nextCursor = initialWindow.beforeOrdinal, canLoadMore = initialWindow.hasMore
        var stagedOlderPages: [[ChatMessage]] = [], stagedJournalHeads: [IOSAssistantJournalCursor] = []
        var stagedBeforeOrdinal = initialWindow.beforeOrdinal, stagedHasMore = initialWindow.hasMore

        func commitStaged() {
            messages = ChatCompactionSourceNavigator.mergingFetchedOlderPages(stagedOlderPages, into: messages)
            historySequence = expectedEventSequence; historyBeforeOrdinal = stagedBeforeOrdinal; hasMoreHistory = stagedHasMore
            container.chatManager.refreshJournalPresentations(stagedJournalHeads)
        }

        while canLoadMore, let cursor = nextCursor {
            guard container.chatManager.currentConversationId == conversationID,
                  ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: messages) else { return .failed }
            do {
                let window = try await fetchWindow(beforeOrdinal: cursor)
                let older = IOSConversationProjectionPresenter.messages(from: window.projection)
                guard !Task.isCancelled, container.chatManager.currentConversationId == conversationID,
                      ChatCompactionSourceNavigator.belongsToSnapshot(window, revision: expectedRevision, eventSequence: expectedEventSequence),
                      ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: messages) else { return .failed }
                stagedOlderPages.append(older)
                stagedJournalHeads.append(contentsOf: window.assistantJournalHeads)
                requestFoundInSnapshot = requestFoundInSnapshot || ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: older)
                stagedBeforeOrdinal = window.beforeOrdinal; stagedHasMore = window.hasMore
                if let target = ChatCompactionSourceNavigator.targetMessageID(sourceItemIDs: request.sourceItemIDs, messages: older) {
                    guard requestFoundInSnapshot else { return .failed }
                    commitStaged(); return .found(target)
                }
                guard ChatCompactionSourceNavigator.canContinue(previousCursor: cursor, nextCursor: window.beforeOrdinal, hasMore: window.hasMore) else {
                    guard requestFoundInSnapshot else { return .failed }
                    commitStaged(); return .exhausted
                }
                canLoadMore = window.hasMore; nextCursor = window.beforeOrdinal
                await Task.yield()
            } catch {
                guard !Task.isCancelled, container.chatManager.currentConversationId == conversationID else { return .failed }
                container.logger.log(.error, "ChatView", "Failed to load compacted source history", metadata: ["error": error.localizedDescription])
                return .failed
            }
        }
        return .exhausted
    }

    // Computing the detailed token breakdown reads every message. Only the
    // context and execution sheets display it, so keep it off the push path.
    private func refreshContextUsage(includeBreakdown: Bool) async {
        guard !Task.isCancelled, let owner = container.chatManager.currentConversationId else { return }
        let usage: ConversationContextUsage?
        if includeBreakdown {
            usage = await container.chatManager.contextUsage(for: owner)
        } else {
            usage = container.chatManager.committedContextUsage(for: owner)
        }
        guard !Task.isCancelled, owner == container.chatManager.currentConversationId else { return }
        currentContextUsage = usage
    }

    private func applyConversationModel(_ conversation: Conversation) {
        // A Core projection never writes a new selection or pins an inherited default.
        selectedModel = conversation.selectedModelInfo
        missingModelID = selectedModel != nil ? nil : conversation.botModelOverride
            ?? conversation.modelSelectionID.flatMap { $0.split(separator: ":", maxSplits: 1).last.map(String.init) }
        if let model = selectedModel {
            if container.chatManager.selectedModelInfo != model {
                container.chatManager.selectModel(model, persistAsDefault: false)
            }
            container.chatManager.updateCachedHostPinnedSHA256(for: conversation.id, model: model)
            refreshHostSkillsIfNeeded(for: model)
        } else {
            container.chatManager.selectedModelInfo = nil
            container.chatManager.modelFallbackNotice = conversation.modelUnavailableReason
        }
    }

    // The final bubble and its controls do not depend on the editor. Read the
    // conversation and the (potentially large) memory and capability catalog
    // once, off the main actor, without blocking the next submission.
    @concurrent
    nonisolated private static func readAfterTurn(
        _ id: UUID, store: LocalConversationStore, profiles: CanonicalChatMemoryProfileStore?
    ) async throws -> (Conversation, ChatMemoryProfile?)? {
        try Task.checkCancellation()
        guard let conversation = try store.getConversation(conversationId: id) else { return nil }
        try Task.checkCancellation()
        return (conversation, profiles?.loadProfile())
    }

    private func refreshAfterTurn(for owner: UUID) {
        guard container.chatManager.currentConversationId == owner else { return }
        guard let store = container.conversationStore as? LocalConversationStore,
              let profiles = container.chatMemoryProfileStore as? CanonicalChatMemoryProfileStore else {
            loadConversationState(for: owner)
            return
        }
        afterTurnRefresh?.cancel()
        let model = selectedModel
        let readProfile = !isShowingContextSheet
        afterTurnRefresh = Task { @MainActor in
            do {
                guard let (conversation, profile) = try await Self.readAfterTurn(owner, store: store, profiles: readProfile ? profiles : nil),
                      !Task.isCancelled, owner == container.chatManager.currentConversationId,
                      !container.chatManager.processingState.blocksInput,
                      model == selectedModel, permissionChangeID == nil else { return }
                applyConversationState(conversation, for: owner, profile: profile)
            } catch is CancellationError {
            } catch {
                container.logger.log(.warn, "ChatView", "Unable to refresh conversation after reply", metadata: [
                    "conversationId": owner.uuidString, "error": error.localizedDescription
                ])
            }
        }
    }

    private func loadConversationState(for convId: UUID?, reloadEditor: Bool = false, opening: Bool = false) {
        afterTurnRefresh?.cancel()
        let selected = convId.flatMap { container.chatManager.conversation(for: $0) }
        let profile = reloadEditor || !isShowingContextSheet ? container.chatManager.chatMemoryProfile() : nil
        applyConversationState(selected, for: convId, profile: profile, reloadEditor: reloadEditor, opening: opening)
    }

    private func applyConversationState(_ selected: Conversation?, for convId: UUID?, profile: ChatMemoryProfile?,
                                        reloadEditor: Bool = false, opening: Bool = false) {
        conversationResponseStyle = selected?.promptResponseStyle
        currentExecutionBackend = selected?.executionBackend ?? "nola"
        selectedExternalModelID = ""
        selectedReasoningEffort = ""
        currentHostModelOverride = nil
        if let convId, selected?.selectedModelInfo?.isWebBackend == true,
           let scope = hostChatScope, scope.local == convId,
           let cached = container.chatManager.runtimeSnapshot(for: convId),
           AppleRemoteHostAPI.sameOwner(cached.conversationID, scope.remote) {
            applyHostControl(cached)
        }
        if let convId, selected?.selectedModelInfo?.isWebBackend != true {
            let runtime = container.applicationRuntime
            Task { @MainActor in
                guard let localSnap = try? await runtime.conversationRuntimeSnapshotAsync(conversationID: convId.uuidString),
                      !Task.isCancelled, container.chatManager.currentConversationId == convId else { return }
                container.chatManager.recordRuntimeSnapshot(localSnap, for: convId)
                let localModel = localSnap.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let localEffort = localSnap.control.reasoningEffort?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                selectedExternalModelID = localModel
                selectedReasoningEffort = localEffort
                currentHostModelOverride = localModel.isEmpty ? nil : localModel
            }
        }
        permissionMode = selected?.permissionMode ?? container.chatManager.draftPermissionMode
        failedPermissionMode = nil
        permissionChangeID = nil
        permissionApplicationStatus = container.chatManager.permissionConfigurationStatus(conversationID: convId)
        if let profile, reloadEditor || !isShowingContextSheet {
            memoryEditorBaseline = profile
            currentLongTermMemory = profile.longTermMemory
            currentUserPreferences = profile.userPreferences
            currentMCPServers = profile.mcpServers
            currentUploadedSkills = profile.uploadedSkills
            currentUploadedDocuments = profile.uploadedDocuments
        }
        guard let conversation = selected else {
            if convId == nil {
                activeBotIdentity = nil
                _ = restoreUnsentConfiguration()
            }
            if reloadEditor || !isShowingContextSheet {
                currentSessionMemory = ""; currentKnowledgePoints = ""; currentConversationWiki = ""
            }
            currentPromptTemplateID = nil; currentContextUsage = nil
            return
        }
        activeBotIdentity = conversation.botIdentity
        container.logger.log(.debug, "ChatView", "Loaded conversation state", metadata: [
            "conversationId": convId?.uuidString ?? "nil",
            "botId": conversation.botIdentity?.id ?? "none",
            "botName": conversation.botIdentity?.name ?? "none",
            "model": conversation.selectedModelInfo?.name ?? "none"
        ])
        if reloadEditor || !isShowingContextSheet {
            currentSessionMemory = conversation.sessionMemory
            currentKnowledgePoints = conversation.knowledgePoints
            currentConversationWiki = conversation.wiki
        }
        currentPromptTemplateID = conversation.selectedPromptTemplateID
        applyConversationModel(conversation)
        guard !opening, isShowingContextSheet || isShowingMoreSettingsSheet else { return }
        Task { @MainActor in
            guard container.chatManager.currentConversationId == convId else { return }
            await refreshContextUsage(includeBreakdown: isShowingContextSheet)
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
        currentVerifyHostEndpoint = nil
        hostFolder = nil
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
            hostConnectionReason = nil
            hostConnectionPhase = resolvedModel?.isWebBackend == true ? .unconfigured : .notApplicable
            hostSkillsFetchTask?.cancel()
            hostSkillsFetchTask = nil
            hostSkillsInFlightKey = nil
            hostSkillsRequestID = nil
            clearHostResources()
            return
        }
        let (baseURL, resolvedToken, expectedHostID) = connection
        // Resolve pairing once per refresh, never while constructing the input dock.
        hostPresentation = (baseURL, IOSPairedHostRoster.profile(forBaseURL: baseURL.absoluteString)?.computerName)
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
        // Keep one stationary, disabled retry control until the probe ends.
        let retrying = hostConnectionPhase == .unavailable && hostSkillsLastFailureKey == requestKey
        let refreshing = hostConnectionPhase == .connected && hostSkillsLastSuccessKey == requestKey
        if !retrying && !refreshing { hostConnectionPhase = .checking }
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
                    expectedHostId: expectedHostID), retry: force)
                let elapsedMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - probeStart) * 1000.0).rounded()))
                let transport = IOSPairedHostRoster.transportLabel(for: baseURL)
                guard !Task.isCancelled, hostSkillsRequestID == requestID else { return }
                guard settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion else {
                    throw WebHostPairingFailure.unsupportedPermissionProtocol
                }
                guard settings.host_identity?.id == expectedHostID else {
                    throw WebHostPairingFailure.identityChanged
                }
                if currentVerifyHostEndpoint == nil || hostSkillsLastSuccessKey != requestKey {
                    currentVerifyHostEndpoint = IOSVerifyHostEndpoint(client: try WebAgentProvider.makeEndpoint(
                        baseURL: baseURL, token: resolvedToken, pinnedCertificateSHA256: model.tlsCertificateSHA256,
                        registerPairedTailcat: false
                    ))
                }
                currentHostComputerUseStatus = settings.computer_use
                currentHostNativeBrowserStatus = settings.native_browser
                currentHostExecutionBackends = settings.execution_backends
                currentHostSettings = settings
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
                    .map { s in
                        let name = s.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? tr("chat.host_skill.default_name", "Host Skill", comment: "Fallback host skill name") : s.name.trimmingCharacters(in: .whitespacesAndNewlines)
                        let id = hostSkillIDsByName[name.lowercased()] ?? UUID(); hostSkillIDsByName[name.lowercased()] = id
                        return UserUploadedContextItem(id: id, name: name, content: s.content,
                            description: "\(tr("chat.host_skill.description_prefix", "From Web host.", comment: "Prefix for host skill description")) \(s.description ?? "")".trimmingCharacters(in: .whitespacesAndNewlines),
                            enabled: s.enabled ?? true, packageReference: s.packageReference)
                    }
                currentHostUploadedDocuments = settings.uploaded_documents
                    .filter { !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                    .map { d in
                        let name = d.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? tr("chat.host_document.default_name", "Host Document", comment: "Fallback host document name") : d.name.trimmingCharacters(in: .whitespacesAndNewlines)
                        let id = hostDocumentIDsByName[name.lowercased()] ?? UUID(); hostDocumentIDsByName[name.lowercased()] = id
                        return UserUploadedContextItem(id: id, name: name, content: d.content,
                            description: "\(tr("chat.host_document.description_prefix", "From Web host.", comment: "Prefix for host document description")) \(d.description ?? d.kind ?? "")".trimmingCharacters(in: .whitespacesAndNewlines),
                            enabled: d.enabled ?? true)
                    }
                currentHostMCPServers = settings.mcp_servers.map { srv in
                    let name = srv.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? tr("chat.host_mcp.default_name", "Host MCP Server", comment: "Fallback host MCP server name") : srv.name.trimmingCharacters(in: .whitespacesAndNewlines)
                    let id = hostMCPServerIDsByIdentity[srv.serverID.lowercased()] ?? UUID(); hostMCPServerIDsByIdentity[srv.serverID.lowercased()] = id
                    return UserMCPServer(id: id, name: name, endpoint: srv.endpoint.trimmingCharacters(in: .whitespacesAndNewlines),
                        description: "\(tr("chat.host_mcp.description_prefix", "From Web host.", comment: "Prefix for host MCP server description")) \(srv.description ?? "")".trimmingCharacters(in: .whitespacesAndNewlines),
                        enabled: srv.enabled ?? true, serverID: srv.serverID, availability: srv.availability,
                        protocolVersion: srv.protocolVersion, tools: srv.tools, resources: srv.resources,
                        resourceTemplates: srv.resourceTemplates, prompts: srv.prompts)
                }
                hostSkillsLastSuccessKey = requestKey
                hostSkillsLastSuccessAt = Date()
                hostSkillsLastFailureKey = nil
                hostSkillsLastFailureAt = nil
                hostConnectionReason = nil
                hostConnectionPhase = .connected
            } catch is CancellationError {
                return
            } catch {
                guard !Task.isCancelled, hostSkillsRequestID == requestID else { return }
                hostSkillsLastFailureKey = requestKey
                hostSkillsLastFailureAt = Date()
                hostConnectionReason = error is WebHostPairingFailure ? webHostPairingErrorMessage(error) : nil
                clearHostResources()
                hostConnectionPhase = .unavailable
                container.logger.log(.warn, "ChatView", "Failed to load host skills", metadata: ["error": error.localizedDescription])
            }
        }
    }
}

private struct IOSV2UserQuestionCard: View {
    @ObservedObject var editor: ChatManager.QuestionReplyEditor
    let onRespond: (String?) async throws -> Void

    var body: some View {
        IOSQuestionCard(question: editor.prompt.question, options: editor.prompt.options,
                        answer: $editor.text, submitting: editor.submitting, error: editor.error,
                        submitAnswer: submitAnswer)
    }

    private func submitAnswer(_ answer: String?) {
        guard !editor.submitting else { return }
        Task { @MainActor in
            guard !editor.submitting else { return }
            editor.error = nil
            do { try await onRespond(answer) }
            catch { editor.error = error.localizedDescription }
        }
    }
}

struct IOSQuestionCard: View {
    @Environment(\.colorScheme) private var colorScheme
    let question: String
    let options: [String]
    @Binding var answer: String
    let submitting: Bool
    var error: String?
    var optionPrefix = "chat.v2.question.option"
    let submitAnswer: (String?) -> Void

    private var trimmedAnswer: String { answer.trimmingCharacters(in: .whitespacesAndNewlines) }
    /// Core puts what the options mean below the question.
    private var parts: [String] { question.components(separatedBy: "\n\n") }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                Text(verbatim: parts[0])
                    .font(.body.weight(.semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .accessibilityAddTraits(.isHeader)
                Button { submitAnswer(nil) } label: {
                    Text("chat.v2.question.skip")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .layoutPriority(1)
                .accessibilityIdentifier("chat.v2.question.skip")
            }
            if parts.count > 1 {
                Text(verbatim: parts.dropFirst().joined(separator: "\n\n"))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !options.isEmpty {
                AppleBadgeFlowLayout(spacing: 8) {
                    ForEach(Array(options.enumerated()), id: \.offset) { index, option in
                        Button { NolaHaptics.selection(); submitAnswer(option) } label: {
                            HStack(spacing: 8) {
                                Text(verbatim: option)
                                    .font(.subheadline.weight(.medium))
                                    .multilineTextAlignment(.leading)
                                    .fixedSize(horizontal: false, vertical: true)
                                Image(systemName: "paperplane")
                                    .font(.footnote)
                                    .accessibilityHidden(true)
                            }
                            .foregroundStyle(DesignTokens.contentColor)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .frame(minWidth: 44, minHeight: 44)
                            .background(DesignTokens.choiceFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md))
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.nolaTactileControl)
                        .accessibilityHint(Text("chat.v2.question.option_hint"))
                        .accessibilityIdentifier("\(optionPrefix).\(index)")
                    }
                }
            }
            HStack(alignment: .bottom, spacing: 4) {
                TextField("chat.v2.question.placeholder", text: $answer, axis: .vertical)
                    .lineLimit(1...4)
                    .textFieldStyle(.plain)
                    .padding(.leading, DesignTokens.spacing_md)
                    .padding(.vertical, 6)
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("chat.v2.question.input")
                Button {
                    guard !trimmedAnswer.isEmpty else { return }
                    submitAnswer(trimmedAnswer)
                } label: {
                    Group {
                        if submitting {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "arrow.up.circle.fill")
                                .font(.title)
                                .foregroundStyle(trimmedAnswer.isEmpty ? DesignTokens.secondaryContentColor : DesignTokens.contentColor)
                        }
                    }
                    .frame(minWidth: 44, minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileControl)
                .disabled(trimmedAnswer.isEmpty)
                .accessibilityLabel(submitting ? Text("chat.v2.question.sending") : Text("chat.v2.question.submit"))
                .accessibilityIdentifier("chat.v2.question.submit")
            }
            .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_md).strokeBorder(DesignTokens.borderColor))
            if let error = error {
                Label(error, systemImage: "exclamationmark.triangle")
                    .font(.subheadline).foregroundStyle(DesignTokens.dangerColor)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.v2.question.error")
            }
        }
        .disabled(submitting)
        .padding(.horizontal, 12)
        .padding(.top, 4)
        .padding(.bottom, 12)
        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(DesignTokens.glassRimColor(for: colorScheme), lineWidth: 1))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.v2.userQuestionCard")
    }
}

private struct IOSConversationAccessSheet: View {
    @Environment(\.locale) private var locale
    let owner: UUID; let runtime: IOSApplicationRuntime; let store: (any ConversationStore)?
    let model: String?; let remote: Bool; let deviceSourcesEnabled: Bool
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.scenePhase) private var scenePhase
    @State private var requestingSource: DataSourceType?
    @State private var systemPermission: [DataSourceType: AuthorizationStatus] = [:]
    @State private var permissionFailureSource: DataSourceType?
    @State private var blocked: Set<String>?
    @State private var systemSources: IOSConversationAccess.SystemSources?
    @State private var selections: [String: IOSCanonicalDataSourceContextSelection] = [:]
    @State private var accessRevision = 0
    @State private var failure: String?

    private var sources: [URLDataSource] {
        (container.urlFetcher?.sources ?? []).sorted { lhs, rhs in
            lhs.enabled != rhs.enabled ? lhs.enabled : lhs.name.localizedCaseInsensitiveCompare(rhs.name) == .orderedAscending
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                if remote && !deviceSourcesEnabled {
                    Label(String(localized: "chat.access.host"), systemImage: "desktopcomputer")
                    Text(String(localized: "chat.more_settings.hybrid_device_tools.hint"))
                }
                if !remote {
                    Section(String(localized: "chat.access.tools")) {
                        ForEach(IOSConversationAccess.allCases) { group in
                            Toggle(NSLocalizedString("chat.access." + group.rawValue, comment: ""), isOn: Binding(
                                get: { blocked.map { !$0.contains(group.rawValue) } ?? false },
                                set: { allowed in
                                    do {
                                        blocked = try IOSConversationAccess.policy(owner.uuidString, runtime: runtime, change: (group, allowed)).blocked
                                        try reloadSources(); failure = nil
                                    } catch { failure = error.localizedDescription }
                                }))
                                .disabled(blocked == nil)
                                .listRowInsets(EdgeInsets(top: 2, leading: 16, bottom: 2, trailing: 16))
                                .accessibilityIdentifier("chat.access." + group.rawValue)
                        }
                    }
                }
                if !remote || deviceSourcesEnabled {
                    Section(String(localized: "chat.access.sources")) {
                        ForEach(DataSourceType.systemSources, id: \.self) { type in
                            let key = type.conversationSourceKey
                            sourceToggle(type.displayName, key: key, allowed: systemSources?.allowed.contains(key) == true, systemType: type)
                                .disabled(systemSources?.selectable.contains(key) != true && systemSources?.allowed.contains(key) != true)
                            if permissionFailureSource == type, let failure {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(failure).foregroundStyle(.secondary)
                                    Button(L10n.string("permission.go_to_settings")) { container.openAppSettings() }.accessibilityIdentifier("chat.access.open_system_settings")
                                }
                            }
                            if systemSources?.allowed.contains(key) == true, let status = systemPermission[type],
                               status != .authorized || (type == .health && !container.healthDataSourceEnabled) {
                                if [.denied, .insufficient, .restricted].contains(status) || (type == .health && container.healthDataSourceEnabled && HealthDataSource.hasCompletedAuthorizationRequest) {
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
                            sourceToggle(source.name, key: key, allowed: selections[key]?.enabled == true).disabled(selections[key]?.canSelect != true)
                            if let selection = selections[key], !selection.canSelect, selection.localOverride == .enabled {
                                Button(ApplePermissionText(locale)("dataSources.revokeAccess")) { saveSelection(key, allowed: false) }
                                    .accessibilityLabel(source.name + " · " + ApplePermissionText(locale)("dataSources.revokeAccess"))
                                    .accessibilityIdentifier("chat.access.revoke." + key)
                            }
                        }
                    }.disabled(systemSources == nil || (!remote && blocked == nil))
                }
                if permissionFailureSource == nil, let failure { Text(failure).foregroundStyle(DesignTokens.dangerColor) }
            }
            .toggleStyle(NolaFullRowToggleStyle()).navigationTitle(Text("chat.access.title")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(L10n.close) { dismiss() } } }
            .task(id: scenePhase) { if scenePhase == .active, !remote || deviceSourcesEnabled { await refreshSystemPermissions() } }
            .onReceive(NotificationCenter.default.publisher(for: .nolaCustomSourcesUpdated)) { _ in accessRevision &+= 1 }
            .onCoreChange([.conversationState]) { accessRevision &+= 1 }
            .task(id: accessRevision) {
                guard !remote || deviceSourcesEnabled else { return }
                do {
                    let resolved = try await runtime.resolveDataSourcesAsync(conversationID: owner.uuidString, model: model)
                    guard !Task.isCancelled else { return }
                    try applySources(resolved)
                    if !remote { blocked = try IOSConversationAccess.policy(owner.uuidString, runtime: runtime).blocked }
                } catch { if !Task.isCancelled { failure = error.localizedDescription } }
            }
        }
    }

    private func reloadSources() throws {
        let resolved = try runtime.resolveDataSources(conversationID: owner.uuidString, model: model)
        try applySources(resolved)
    }

    private func applySources(_ resolved: [IOSCanonicalDataSourceContextSelection]) throws {
        systemSources = try IOSConversationAccess.systemSources(owner.uuidString, runtime: runtime)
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
                    permissionFailureSource = type; return
                }
                saveSelection(key, allowed: true)
            } catch { failure = error.localizedDescription; permissionFailureSource = type }
        }
    }

    private func saveSelection(_ key: String, allowed: Bool) {
        do {
            guard let store = store as? LocalConversationStore else { throw IOSApplicationRuntimeError.invalidResponse }
            try store.setSourceSelection(owner: owner, source: key, allowed: allowed, model: model)
            try reloadSources(); failure = nil; permissionFailureSource = nil
        } catch { failure = error.localizedDescription }
    }

    private func sourceToggle(_ name: String, key: String, allowed: Bool, systemType: DataSourceType? = nil) -> some View {
        Toggle(name, isOn: Binding(get: { allowed }, set: { value in
            if value, let type = systemType, systemPermission[type] != .authorized || (type == .health && !container.healthDataSourceEnabled) {
                requestSource(type, key: key)
            } else { saveSelection(key, allowed: value) }
        }))
        .disabled(systemType != nil && requestingSource != nil)
        .listRowInsets(EdgeInsets(top: 2, leading: 16, bottom: 2, trailing: 16))
        .accessibilityIdentifier("chat.access.source." + key)
    }
}

struct IOSHostWorkspacePickerSheet: View {
    enum Tab: Int, CaseIterable, Identifiable { case workspace = 0, models = 1; var id: Int { rawValue } }
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    let hostDisplayName: String; let isHostOnline: Bool; let baseURL: URL; let token: String
    let expectedHostID: String?
    let pinnedCertificateSHA256: String?; let conversationId: String
    let currentWorkspaceRoot: String?; let isScratchWorkspace: Bool
    let hostModels: [WebAgentProvider.HostAgentSettings.HostModelProfile]
    let defaultModelProfileID, defaultModelID, currentModelOverride: String?
    let executionBackends: [WebAgentProvider.HostAgentSettings.ExecutionBackend]
    let currentExecutionBackend: String
    let selectedReasoningEffort: String
    let initialTab: Tab
    let onWorkspaceUpdated: ((String, Bool) -> Void)?
    private var canEditWorkspace: Bool { !conversationId.isEmpty && onWorkspaceUpdated != nil }
    private var canEditModel: Bool { !conversationId.isEmpty && onModelUpdated != nil }
    private var canEditBackend: Bool { onSelectBackend != nil }
    let onModelUpdated: ((WebAgentProvider.HostAgentSettings.HostModelProfile, String?) -> Void)?
    let onSelectBackend: ((String) -> Void)?
    let onSelectExternalModel: ((String) -> Void)?
    let onSelectReasoningEffort: ((String) -> Void)?

    @State private var selectedTab: Tab
    @State private var listing: IOSHostWorkspaceDirectoryListing?
    @State private var activeWorkspacePath: String?
    @State private var activeIsScratch: Bool
    @State private var activeModelOverride: String?
    @State private var activeBackendID: String
    @State private var activeReasoningEffort: String
    @State private var externalModelQuery = ""
    @State private var showCustomPathInput = false
    @State private var customPathDraft = ""
    @State private var isLoading = false
    @State private var isUpdating = false
    @State private var folderLoad = 0
    @State private var switchingModelID: String?
    @State private var errorMessage: String?

    init(
        hostDisplayName: String, isHostOnline: Bool = true, baseURL: URL, token: String, expectedHostID: String? = nil,
        pinnedCertificateSHA256: String?, conversationId: String, currentWorkspaceRoot: String?,
        isScratchWorkspace: Bool, hostModels: [WebAgentProvider.HostAgentSettings.HostModelProfile],
        defaultModelProfileID: String?, defaultModelID: String?, currentModelOverride: String? = nil,
        executionBackends: [WebAgentProvider.HostAgentSettings.ExecutionBackend] = [],
        currentExecutionBackend: String = "nola",
        selectedReasoningEffort: String = "",
        initialTab: Tab = .workspace, onWorkspaceUpdated: ((String, Bool) -> Void)? = nil,
        onModelUpdated: ((WebAgentProvider.HostAgentSettings.HostModelProfile, String?) -> Void)? = nil,
        onSelectBackend: ((String) -> Void)? = nil,
        onSelectExternalModel: ((String) -> Void)? = nil,
        onSelectReasoningEffort: ((String) -> Void)? = nil
    ) {
        self.hostDisplayName = hostDisplayName; self.isHostOnline = isHostOnline; self.baseURL = baseURL; self.token = token
        self.expectedHostID = expectedHostID
        self.pinnedCertificateSHA256 = pinnedCertificateSHA256; self.conversationId = conversationId
        self.currentWorkspaceRoot = currentWorkspaceRoot; self.isScratchWorkspace = isScratchWorkspace
        self.hostModels = hostModels; self.defaultModelProfileID = defaultModelProfileID; self.defaultModelID = defaultModelID
        self.currentModelOverride = currentModelOverride
        self.executionBackends = executionBackends
        self.currentExecutionBackend = currentExecutionBackend
        self.selectedReasoningEffort = selectedReasoningEffort
        self.initialTab = initialTab
        self.onWorkspaceUpdated = onWorkspaceUpdated; self.onModelUpdated = onModelUpdated
        self.onSelectBackend = onSelectBackend
        self.onSelectExternalModel = onSelectExternalModel
        self.onSelectReasoningEffort = onSelectReasoningEffort
        _selectedTab = State(initialValue: initialTab); _activeWorkspacePath = State(initialValue: currentWorkspaceRoot)
        _activeIsScratch = State(initialValue: isScratchWorkspace); _activeModelOverride = State(initialValue: currentModelOverride)
        _activeBackendID = State(initialValue: currentExecutionBackend)
        _activeReasoningEffort = State(initialValue: selectedReasoningEffort)
    }

    private func isDefaultModel(_ profile: WebAgentProvider.HostAgentSettings.HostModelProfile) -> Bool {
        (defaultModelProfileID.map { !$0.isEmpty && profile.id == $0 } ?? false)
            || (defaultModelID.map { !$0.isEmpty && profile.modelName == $0 } ?? false)
    }

    private func isSelectedModel(_ profile: WebAgentProvider.HostAgentSettings.HostModelProfile) -> Bool {
        if let ov = activeModelOverride?.trimmingCharacters(in: .whitespacesAndNewlines), !ov.isEmpty {
            return profile.id == ov || profile.modelName == ov
        }
        return isDefaultModel(profile)
    }

    private func tabButton(_ tab: Tab, title: String) -> some View {
        let isSelected = selectedTab == tab
        let primaryFg = DesignTokens.contentColor
        let secondaryFg = DesignTokens.secondaryContentColor
        return Button { selectedTab = tab; errorMessage = nil } label: {
            VStack(spacing: 8) {
                Text(title).font(.subheadline.weight(isSelected ? .semibold : .medium)).foregroundStyle(isSelected ? primaryFg : secondaryFg).lineLimit(1)
                Rectangle().fill(isSelected ? primaryFg : Color.clear).frame(height: 2)
            }.frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier(tab == .workspace ? "chat.host_sheet.tab.workspace" : "chat.host_sheet.tab.models")
    }

    private var hairlineBottom: some View { Rectangle().fill(DesignTokens.hairlineBorderColor(for: colorScheme)).frame(height: 0.5) }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                HStack(spacing: 0) {
                    tabButton(.workspace, title: NSLocalizedString("chat.host_sheet.tab.directory", value: "Directory", comment: "Host sheet directory tab"))
                    tabButton(.models, title: NSLocalizedString("chat.host_sheet.tab.models", value: "Host Models", comment: "Host sheet models tab"))
                }.padding(.top, 8).overlay(alignment: .bottom) { hairlineBottom }

                HStack(spacing: 6) {
                    Text(NSLocalizedString("chat.host_sheet.current_host_prefix", value: "Current Host:", comment: "Current host strip prefix")).foregroundStyle(.secondary)
                    Text(hostDisplayName).fontWeight(.semibold).foregroundStyle(.primary).lineLimit(1).truncationMode(.tail)
                    Circle().fill(isHostOnline ? DesignTokens.successColor : Color.secondary).frame(width: 7, height: 7)
                    Spacer(minLength: 0)
                }.font(.caption).padding(.horizontal, 16).padding(.vertical, 10).overlay(alignment: .bottom) { hairlineBottom }

                if !canEditWorkspace && !canEditModel {
                    HStack(alignment: .top, spacing: 8) {
                        Image(systemName: "info.circle.fill")
                            .font(.footnote)
                            .foregroundStyle(DesignTokens.primaryColor)
                            .padding(.top, 1)
                        Text(NSLocalizedString("chat.host_sheet.readonly_preview", value: "Viewing host overview. Open a chat to switch workspace or model for that conversation.", comment: "Host sheet read-only preview banner"))
                            .font(.footnote)
                            .foregroundStyle(.primary)
                            .fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.14 : 0.08))
                    .overlay(alignment: .bottom) { hairlineBottom }
                    .accessibilityIdentifier("chat.host_sheet.readonly_banner")
                }

                if let errorMessage, !errorMessage.isEmpty {
                    HStack(spacing: 8) {
                        Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(DesignTokens.dangerColor)
                        Text(errorMessage).font(.footnote).foregroundStyle(DesignTokens.dangerColor).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 0)
                    }.padding(.horizontal, 16).padding(.vertical, 10).background(DesignTokens.dangerColor.opacity(0.10))
                }

                if selectedTab == .workspace { workspaceTabContent } else { modelsTabContent }
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.close) { dismiss() }.disabled(isUpdating || switchingModelID != nil)
                }
            }
            .task(id: selectedTab) {
                if selectedTab == .workspace, listing == nil { await loadDirectories(path: nil) }
            }
            .onChange(of: currentWorkspaceRoot) { _, path in
                guard !isUpdating else { return }
                activeWorkspacePath = path
                activeIsScratch = isScratchWorkspace
            }
            .interactiveDismissDisabled(isUpdating || switchingModelID != nil)
        }.presentationDetents([.medium, .large])
    }

    private var workspaceTabContent: some View {
        List {
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .center, spacing: 10) {
                        Image(systemName: "folder").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                        Text(activeWorkspacePath ?? String(localized: "chat.host_workspace.default_label"))
                            .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                            .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        Spacer(minLength: 4)
                        if activeWorkspacePath != nil {
                            Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                        }
                    }
                    if activeIsScratch {
                        HStack(spacing: 6) {
                            Text(NSLocalizedString("model.host.workspace.sandbox", value: "Sandbox", comment: "Sandbox workspace badge"))
                                .font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.warningColor)
                                .padding(.horizontal, 7).padding(.vertical, 2).background(DesignTokens.warningColor.opacity(0.14), in: Capsule())
                            Text(NSLocalizedString("chat.host_workspace.sandbox_note", value: "Isolated scratch directory", comment: "Scratch workspace note"))
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                }
                .padding(14)
                .background(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).fill(DesignTokens.primaryColor.opacity(colorScheme == .dark ? 0.14 : 0.08)))
                .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
                .listRowInsets(EdgeInsets(top: 6, leading: 16, bottom: 6, trailing: 16)).listRowBackground(Color.clear)

                if canEditWorkspace {
                    Button { Task { await applyWorkspace("default") } } label: {
                        Label(NSLocalizedString("chat.host_workspace.reset_default", value: "Reset to default", comment: "Reset host workspace to default"),
                              systemImage: "arrow.counterclockwise").font(.subheadline)
                    }.disabled(isUpdating).accessibilityIdentifier("chat.host_workspace.reset_default")
                }
            }

            if canEditWorkspace, let recent = listing?.recent_workspaces, !recent.isEmpty {
                Section(NSLocalizedString("chat.host_workspace.recent_section", value: "Recent Directories", comment: "Recent host directories section")) {
                    ForEach(recent, id: \.self) { path in
                        let lastComp = (path.replacingOccurrences(of: "\\", with: "/") as NSString).lastPathComponent
                        Button { Task { await applyWorkspace(path) } } label: {
                            HStack(spacing: 10) {
                                Image(systemName: "clock").font(.caption).foregroundStyle(.secondary)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(lastComp.isEmpty ? path : lastComp).font(.subheadline).foregroundStyle(.primary).lineLimit(1)
                                    Text(IOSPairedHostRoster.abbreviateWorkspacePath(path)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle)
                                }
                                Spacer(minLength: 4)
                                if activeWorkspacePath == path { Image(systemName: "checkmark").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor) }
                            }
                        }.disabled(isUpdating)
                    }
                }
            }

            Section {
                if let currentPath = listing?.path, !currentPath.isEmpty {
                    VStack(alignment: .leading, spacing: 10) {
                        HStack(spacing: 6) {
                            Image(systemName: "folder.fill").font(.caption).foregroundStyle(DesignTokens.primaryColor)
                            Text(IOSPairedHostRoster.abbreviateWorkspacePath(currentPath)).font(.caption.monospaced()).foregroundStyle(.secondary).lineLimit(2).truncationMode(.middle)
                        }
                        HStack(spacing: 10) {
                            Button { Task { await loadDirectories(path: listing?.parent) } } label: {
                                Label(NSLocalizedString("chat.host_workspace.up", value: "Up", comment: "Go up one directory"), systemImage: "arrow.up.left")
                                    .font(.caption.weight(.medium)).padding(.horizontal, 10).padding(.vertical, 6).background(Color.primary.opacity(0.07), in: Capsule(style: .continuous))
                            }.buttonStyle(.borderless).frame(minHeight: 44).disabled(isLoading || isUpdating)
                            .accessibilityIdentifier("chat.host_workspace.up")
                            Spacer(minLength: 4)
                            if canEditWorkspace {
                                Button { Task { await applyWorkspace(currentPath) } } label: {
                                    Text(NSLocalizedString("chat.host_workspace.use_this", value: "Use this directory", comment: "Use current browsed directory"))
                                        .font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.onActionColor)
                                        .padding(.horizontal, 12).padding(.vertical, 6).background(DesignTokens.primaryColor, in: Capsule(style: .continuous))
                                }.buttonStyle(.borderless).disabled(isUpdating).accessibilityIdentifier("chat.host_workspace.use_this")
                            }
                        }
                    }.padding(.vertical, 4)
                }

                if isLoading {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(NSLocalizedString("chat.host_workspace.loading", value: "Loading directories…", comment: "Loading host directories")).font(.caption).foregroundStyle(.secondary)
                    }
                } else if let entries = listing?.entries, !entries.isEmpty {
                    ForEach(entries) { entry in
                        HStack(spacing: 8) {
                            Button { Task { await loadDirectories(path: entry.path) } } label: {
                                HStack(spacing: 8) {
                                    Image(systemName: entry.is_root ? "externaldrive.fill" : "folder.fill").foregroundStyle(DesignTokens.primaryColor)
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(entry.name).font(.subheadline).foregroundStyle(.primary).lineLimit(1)
                                        if entry.is_root { Text(IOSPairedHostRoster.abbreviateWorkspacePath(entry.path)).font(.caption2).foregroundStyle(.secondary).lineLimit(1).truncationMode(.middle) }
                                    }
                                    Spacer(minLength: 4)
                                    Image(systemName: "chevron.forward").font(.caption2).foregroundStyle(.tertiary)
                                }.contentShape(Rectangle())
                            }.buttonStyle(.borderless).disabled(isLoading || isUpdating)
                            if canEditWorkspace {
                                Button { Task { await applyWorkspace(entry.path) } } label: {
                                    Text(NSLocalizedString("chat.host_workspace.select", value: "Use", comment: "Select workspace directory"))
                                        .font(.caption.weight(.medium)).padding(.horizontal, 10).padding(.vertical, 5).background(Color.primary.opacity(0.07), in: Capsule(style: .continuous))
                                }.buttonStyle(.borderless).disabled(isUpdating)
                            }
                        }
                    }
                } else {
                    Text(NSLocalizedString("chat.host_workspace.empty_dirs", value: "No shareable directories available. Configure shared root directories on your Host.", comment: "No shareable directories available"))
                        .font(.caption).foregroundStyle(.secondary)
                }

                if canEditWorkspace {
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
                    }.accessibilityIdentifier("chat.host_workspace.custom_path")

                    if showCustomPathInput {
                        HStack(spacing: 8) {
                            TextField(NSLocalizedString("chat.host_workspace.custom_path_placeholder", value: "/path/to/workspace", comment: "Custom workspace path placeholder"), text: $customPathDraft)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().font(.subheadline).accessibilityIdentifier("chat.host_workspace.custom_path_field")
                            Button {
                                let trimmed = customPathDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                                guard !trimmed.isEmpty else { return }
                                Task { await applyWorkspace(trimmed) }
                            } label: {
                                Text(NSLocalizedString("chat.host_workspace.apply", value: "Apply", comment: "Apply custom workspace path")).font(.subheadline.weight(.semibold)).padding(.horizontal, 14)
                            }.buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
                                .disabled(isUpdating || customPathDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                .accessibilityIdentifier("chat.host_workspace.custom_path_apply")
                        }
                    }
                }
            } header: {
                Text(NSLocalizedString("chat.host_workspace.browse_section", value: "Shareable Directories", comment: "Shareable host directories section"))
            } footer: {
                if canEditWorkspace {
                    Text(NSLocalizedString("chat.host_workspace.scope_footer", value: "Switching directory only affects the current conversation and does not change other sessions' workspaces.", comment: "Workspace switch conversation scope footer"))
                        .font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    private var activeBackend: WebAgentProvider.HostAgentSettings.ExecutionBackend? {
        executionBackends.first { $0.id == activeBackendID }
    }

    private func backendAccent(_ id: String) -> Color {
        NolaExternalAgent.find(id)?.accent(colorScheme) ?? DesignTokens.primaryColor
    }

    private var modelsTabContent: some View {
        let isExternal = activeBackendID != "nola"
        let tone = backendAccent(activeBackendID)
        let extModels = activeBackend?.modelChoices ?? []
        let filteredExtModels: [WebAgentProvider.HostAgentSettings.ExecutionBackend.Model] = {
            let q = externalModelQuery.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !q.isEmpty else { return extModels }
            return extModels.filter { $0.display_name.localizedCaseInsensitiveContains(q) || $0.id.localizedCaseInsensitiveContains(q) }
        }()
        let activeExtModel = extModels.first { $0.id == activeModelOverride }
            ?? extModels.first { $0.id == activeBackend?.default_model_id }
            ?? extModels.first
        let effortOptions: [String] = isExternal
            ? (activeExtModel?.reasoning_efforts ?? [])
            : ["automatic", "low", "medium", "high"]
        let effectiveEffort = activeReasoningEffort.trimmingCharacters(in: .whitespacesAndNewlines)
        return List {
            if !executionBackends.isEmpty {
                Section {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(executionBackends) { backend in
                                let isSelected = backend.id == activeBackendID
                                let isAvailable = backend.availabilityState == .available
                                let chipTone = backendAccent(backend.id)
                                Button {
                                    guard isAvailable else { return }
                                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                    withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) {
                                        activeBackendID = backend.id
                                        activeModelOverride = nil
                                        activeReasoningEffort = ""
                                        externalModelQuery = ""
                                    }
                                    onSelectBackend?(backend.id)
                                } label: {
                                    HStack(spacing: 6) {
                                        Circle().fill(isAvailable ? chipTone : Color.secondary.opacity(0.4)).frame(width: 6, height: 6)
                                        Text(backend.display_name)
                                            .font(.subheadline.weight(isSelected ? .semibold : .regular))
                                            .foregroundStyle(isSelected ? Color.primary : Color.secondary)
                                        if let ver = backend.version, !ver.isEmpty, backend.id != "nola" {
                                            Text("v\(ver)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                                        }
                                    }
                                    .padding(.horizontal, 12).padding(.vertical, 8)
                                    .background(isSelected ? chipTone.opacity(0.15) : Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: Capsule())
                                    .overlay(Capsule().stroke(isSelected ? chipTone.opacity(0.45) : Color.clear, lineWidth: 1))
                                }
                                .buttonStyle(.plain)
                                .disabled(!isAvailable || !canEditBackend)
                                .opacity(isAvailable ? 1 : 0.45)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    .listRowInsets(EdgeInsets(top: 8, leading: 16, bottom: 8, trailing: 16))
                } header: {
                    Text(String(localized: "chat.execution_unit.choose"))
                }
            }

            if isExternal {
                Section {
                    if extModels.count > 8 {
                        TextField(String(localized: "model.picker.search"), text: $externalModelQuery)
                            .textFieldStyle(.roundedBorder)
                    }
                    if extModels.isEmpty {
                        Text(NSLocalizedString("model.host.models.empty", value: "Add or enable a model on the computer.", comment: "No host models configured"))
                            .font(.subheadline).foregroundStyle(.secondary)
                    } else {
                        ForEach(filteredExtModels) { m in
                            let selected = activeModelOverride == m.id
                                || ((activeModelOverride?.isEmpty ?? true) && m.id == activeBackend?.default_model_id)
                            let row = HStack(spacing: 10) {
                                Text(m.display_name)
                                    .font(.subheadline.weight(selected ? .semibold : .regular))
                                    .foregroundStyle(.primary)
                                    .lineLimit(1)
                                Spacer(minLength: 4)
                                if let ctx = m.context_window, ctx > 0 {
                                    Text(verbatim: ApplePromptUsage.contextSize(Int(ctx))).font(.caption.monospaced()).foregroundStyle(.secondary)
                                }
                                if selected { Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(tone) }
                            }.contentShape(Rectangle())
                            if onSelectExternalModel != nil && !conversationId.isEmpty {
                                Button {
                                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                    activeModelOverride = m.id
                                    onSelectExternalModel?(m.id)
                                    dismiss()
                                } label: { row }
                                .buttonStyle(.plain)
                            } else {
                                row.accessibilityElement(children: .combine)
                            }
                        }
                    }
                } header: {
                    Text(String(localized: "chat.host_workspace.models_section"))
                }
            } else {
                Section {
                    if hostModels.isEmpty {
                        Text(NSLocalizedString("model.host.models.empty", value: "Add or enable a model on the computer.", comment: "No host models configured")).font(.subheadline).foregroundStyle(.secondary)
                    } else {
                        ForEach(hostModels) { profile in
                            let selected = isSelectedModel(profile)
                            let isLocal = profile.source == "local" || profile.id.hasPrefix("local:")
                            let row = HStack(spacing: 10) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(profile.displayName).font(.subheadline.weight(selected ? .semibold : .regular)).foregroundStyle(.primary).lineLimit(1)
                                    if let provider = profile.provider, !provider.isEmpty {
                                        Text(isLocal ? NSLocalizedString("chat.model.group.device", value: "Local", comment: "Local model") : provider)
                                            .font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                                    }
                                }
                                Spacer(minLength: 4)
                                if isDefaultModel(profile) {
                                    Text(NSLocalizedString("model.host.models.default_badge", value: "Default", comment: "Default host model badge"))
                                        .font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                                        .padding(.horizontal, 7).padding(.vertical, 2).background(DesignTokens.primaryColor.opacity(0.12), in: Capsule())
                                }
                                if switchingModelID == profile.id { ProgressView().controlSize(.small) }
                                else if selected { Image(systemName: "checkmark").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor) }
                            }.contentShape(Rectangle())
                            if canEditModel {
                                Button { Task { await applyModelOverride(profile) } } label: { row }
                                    .buttonStyle(.plain)
                                    .disabled(switchingModelID != nil)
                                    .accessibilityIdentifier("chat.host_sheet.model.\(profile.id)")
                            } else {
                                row.accessibilityElement(children: .combine)
                            }
                        }
                    }
                } header: {
                    Text(String(localized: "chat.host_workspace.models_section"))
                } footer: {
                    if canEditModel {
                        Text(NSLocalizedString("chat.host_sheet.models_footer", value: "Selecting a Host model applies to the current conversation.", comment: "Host model selection footer"))
                            .font(.caption).foregroundStyle(.secondary)
                    } else {
                        Text(NSLocalizedString("chat.host_sheet.models_preview_footer", value: "Open a conversation to switch execution engine and model per chat.", comment: "Preview mode footer"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                }
            }

            if !effortOptions.isEmpty && onSelectReasoningEffort != nil && !conversationId.isEmpty {
                Section {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(effortOptions, id: \.self) { level in
                                let isSelected = effectiveEffort.isEmpty
                                    ? level.caseInsensitiveCompare("automatic") == .orderedSame
                                    : effectiveEffort.caseInsensitiveCompare(level) == .orderedSame
                                Button {
                                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                    let next = level.caseInsensitiveCompare("automatic") == .orderedSame ? "" : level
                                    activeReasoningEffort = next
                                    onSelectReasoningEffort?(next)
                                } label: {
                                    Text(ReasoningEffortPresentation.label(level))
                                        .font(.caption.weight(isSelected ? .semibold : .regular))
                                        .foregroundStyle(isSelected ? tone : Color.primary)
                                        .padding(.horizontal, 12).padding(.vertical, 7)
                                        .background(isSelected ? tone.opacity(0.15) : Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: Capsule())
                                        .overlay(Capsule().stroke(isSelected ? tone.opacity(0.45) : Color.clear, lineWidth: 1))
                                }
                                .buttonStyle(.plain)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                } header: {
                    Text(String(localized: "reasoning.effort.title", table: "Reasoning"))
                }
            }
        }
    }

    @MainActor
    private func loadDirectories(path: String?) async {
        folderLoad &+= 1
        let revision = folderLoad
        isLoading = true
        errorMessage = nil
        defer { if folderLoad == revision { isLoading = false } }
        do {
            let result = try await WebAgentProvider.fetchWorkspaceDirectories(baseURL: baseURL, token: token, path: path, pinnedCertificateSHA256: pinnedCertificateSHA256)
            guard !Task.isCancelled, folderLoad == revision else { return }
            listing = result
            if conversationId.isEmpty, activeWorkspacePath == nil, let def = result.default_workspace_dir {
                activeWorkspacePath = def
                activeIsScratch = result.is_scratch_workspace
            }
        } catch { if !Task.isCancelled, folderLoad == revision { errorMessage = error.localizedDescription } }
    }

    @MainActor
    private func applyWorkspace(_ targetPath: String) async {
        guard canEditWorkspace, let onWorkspaceUpdated, !isUpdating else { return }
        folderLoad &+= 1
        isLoading = false
        isUpdating = true; errorMessage = nil; defer { isUpdating = false }
        do {
            let updated = try await WebAgentProvider.updateConversationWorkspace(
                baseURL: baseURL, token: token, conversationId: conversationId, workspaceRoot: targetPath,
                expectedHostID: expectedHostID, pinnedCertificateSHA256: pinnedCertificateSHA256
            )
            activeWorkspacePath = updated.workspaceRoot; activeIsScratch = updated.isScratch
            onWorkspaceUpdated(updated.workspaceRoot, updated.isScratch); dismiss()
        } catch { errorMessage = error.localizedDescription }
    }

    @MainActor
    private func applyModelOverride(_ profile: WebAgentProvider.HostAgentSettings.HostModelProfile) async {
        guard canEditModel, switchingModelID == nil else { return }
        switchingModelID = profile.id; errorMessage = nil; defer { switchingModelID = nil }
        let targetID = profile.id.isEmpty ? profile.modelName : profile.id
        do {
            let resolved = try await WebAgentProvider.updateConversationModelOverride(baseURL: baseURL, token: token, conversationId: conversationId, modelOverride: targetID, pinnedCertificateSHA256: pinnedCertificateSHA256)
            activeModelOverride = resolved ?? targetID
            onModelUpdated?(profile, activeModelOverride); dismiss()
        } catch { errorMessage = error.localizedDescription }
    }
}

private struct IOSRuntimePickerSheetView: View {
    @Environment(\.colorScheme) private var colorScheme
    let backends: [WebAgentProvider.HostAgentSettings.ExecutionBackend]
    let currentExecutionBackend: String
    @Binding var selectedExternalModelID: String
    @Binding var selectedReasoningEffort: String
    let accentForBackend: (String) -> Color
    let onSelectBackend, onSelectModel, onSelectReasoningEffort: (String) -> Void
    let onDismiss: () -> Void

    private var activeBackend: WebAgentProvider.HostAgentSettings.ExecutionBackend? { backends.first { $0.id == currentExecutionBackend } }
    private var isExternal: Bool { currentExecutionBackend != "nola" }
    private var activeModels: [WebAgentProvider.HostAgentSettings.ExecutionBackend.Model] { activeBackend?.modelChoices ?? [] }
    private var activeModel: WebAgentProvider.HostAgentSettings.ExecutionBackend.Model? {
        activeModels.first { $0.id == selectedExternalModelID } ?? activeModels.first { $0.id == activeBackend?.default_model_id } ?? activeModels.first
    }
    private var primaryFg: Color { DesignTokens.contentColor }
    private var secondaryFg: Color { DesignTokens.secondaryContentColor }
    private var unselectedFill: Color { colorScheme == .dark ? .white.opacity(0.08) : .black.opacity(0.05) }

    var body: some View {
        let tone = accentForBackend(currentExecutionBackend), efforts = activeModel?.reasoning_efforts ?? []
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(String(localized: "chat.execution_unit.choose")).font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                        ScrollView(.horizontal, showsIndicators: false) { HStack(spacing: 8) { ForEach(backends, content: engineChip) } }
                    }
                    if isExternal && !activeModels.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(String(localized: "chat.host_workspace.models_section")).font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                            VStack(spacing: 6) { ForEach(activeModels) { modelRow($0, tone: tone) } }
                        }
                    }
                    if isExternal && !efforts.isEmpty { effortSection(efforts: efforts, tone: tone) }
                }.padding(16)
            }
            .background(DesignTokens.backgroundColor.ignoresSafeArea()).presentationBackground(DesignTokens.backgroundColor)
            .navigationTitle(String(localized: "chat.execution_unit.choose")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button(String(localized: "common.done"), action: onDismiss) } }
        }
    }

    private func engineChip(_ backend: WebAgentProvider.HostAgentSettings.ExecutionBackend) -> some View {
        let isSelected = backend.id == currentExecutionBackend, isAvailable = backend.availabilityState == .available, tone = accentForBackend(backend.id)
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            withAnimation(.spring(response: 0.3, dampingFraction: 0.84)) { onSelectBackend(backend.id) }
        } label: {
            HStack(spacing: 6) {
                Circle().fill(isAvailable ? tone : secondaryFg.opacity(0.4)).frame(width: 6, height: 6)
                Text(backend.display_name).font(.subheadline.weight(isSelected ? .semibold : .regular)).foregroundStyle(primaryFg)
                if let ver = backend.version, !ver.isEmpty, backend.id != "nola" { Text("v\(ver)").font(.caption2.monospaced()).foregroundStyle(secondaryFg) }
            }
            .padding(.horizontal, 12).padding(.vertical, 8)
            .background(isSelected ? tone.opacity(0.14) : unselectedFill, in: Capsule())
            .overlay(Capsule().stroke(isSelected ? tone.opacity(0.4) : Color.clear, lineWidth: 1))
        }.buttonStyle(.plain).disabled(!isAvailable).opacity(isAvailable ? 1 : 0.45)
    }

    private func modelRow(_ m: WebAgentProvider.HostAgentSettings.ExecutionBackend.Model, tone: Color) -> some View {
        let selected = selectedExternalModelID == m.id || (selectedExternalModelID.isEmpty && m.id == activeBackend?.default_model_id)
        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) { selectedExternalModelID = m.id }
            onSelectModel(m.id)
        } label: {
            HStack {
                Text(m.display_name).font(.subheadline.weight(selected ? .semibold : .regular)).foregroundStyle(primaryFg)
                Spacer()
                if let ctx = m.context_window, ctx > 0 { Text(verbatim: ApplePromptUsage.contextSize(Int(ctx))).font(.caption.monospaced()).foregroundStyle(secondaryFg) }
                if selected { Image(systemName: "checkmark.circle.fill").foregroundStyle(tone) }
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .background(selected ? tone.opacity(0.14) : (colorScheme == .dark ? .white.opacity(0.08) : .black.opacity(0.04)), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        }.buttonStyle(.plain)
    }

    private func effortSection(efforts: [String], tone: Color) -> some View {
        let defaultEff = activeBackend?.default_reasoning_effort ?? activeModel?.default_reasoning_effort
        let effectiveSelected = selectedReasoningEffort.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack(alignment: .leading, spacing: 8) {
            Text(String(localized: "reasoning.effort.title", table: "Reasoning")).font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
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
                                .font(.caption.weight(isSelected ? .semibold : .regular)).foregroundStyle(isSelected ? tone : primaryFg)
                                .padding(.horizontal, 12).padding(.vertical, 7)
                                .background(isSelected ? tone.opacity(0.14) : unselectedFill, in: Capsule())
                                .overlay(Capsule().stroke(isSelected ? tone.opacity(0.4) : Color.clear, lineWidth: 1))
                        }.buttonStyle(.plain)
                    }
                }
            }
        }
    }
}

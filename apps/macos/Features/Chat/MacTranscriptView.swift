// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Renders the macOS transcript window and owns scroll-follow/history navigation behavior.

import AppKit
import SwiftUI

struct MacUISurfaceContext: Equatable {
    let readChanges: (AppleUISurfaceIdentity, UInt64?) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue>
    let preview: (AppleUIPreviewInput<MacCanonicalJSONValue>) async throws -> AppleUIPreviewResult<MacCanonicalJSONValue>
    let readRevision: (AppleUISurfaceReference) async throws -> AppleUISnapshot<MacCanonicalJSONValue>?
    let pendingSubmission: (AppleUISurfaceIdentity) throws -> AppleUISubmission<MacCanonicalJSONValue>?
    let submit: (AppleUISubmission<MacCanonicalJSONValue>) async -> AppleUISubmissionOutcome<MacCanonicalJSONValue>
    var permitsFollowupActions = true
    var readLocalSource: () throws -> Bool = { false }
    var identityToken: ObjectIdentifier? = nil
    var scope: MacMessageSurfaceScope? = nil

    static func == (lhs: MacUISurfaceContext, rhs: MacUISurfaceContext) -> Bool {
        guard let lhsToken = lhs.identityToken, let rhsToken = rhs.identityToken else {
            return false
        }
        return lhsToken == rhsToken
            && lhs.scope == rhs.scope
            && lhs.permitsFollowupActions == rhs.permitsFollowupActions
    }
}

enum MacTranscriptMessageMotionPolicy {
    static func appendedIDs(
        previousConversationID: String?,
        conversationID: String,
        previous: [UUID]?,
        current: [UUID]
    ) -> Set<UUID> {
        guard previousConversationID == conversationID,
              let previous, current.count > previous.count,
              current.prefix(previous.count).elementsEqual(previous) else { return [] }
        return Set(current.dropFirst(previous.count))
    }
}
private struct MacTranscriptReadOnlyKey: EnvironmentKey {
    static let defaultValue = false
}
extension EnvironmentValues {
    var macTranscriptReadOnly: Bool {
        get { self[MacTranscriptReadOnlyKey.self] }
        set { self[MacTranscriptReadOnlyKey.self] = newValue }
    }
}

private struct MacUISurfaceContextKey: EnvironmentKey {
    static let defaultValue: MacUISurfaceContext? = nil
}
extension EnvironmentValues {
    var uiSurfaceContext: MacUISurfaceContext? {
        get { self[MacUISurfaceContextKey.self] }
        set { self[MacUISurfaceContextKey.self] = newValue }
    }
}

struct MacTranscriptView: View {
    let conversationID: String
    let messages: [MacChatMessage]
    let isRunning: Bool
    let liveActivities: [MacAgentActivity]
    let searchText: String
    var focusedSearchMessageID: UUID? = nil
    var searchNavigationToken: UUID = UUID()
    let bottomClearance: CGFloat
    var viewportStore: MacTranscriptViewportStore? = nil
    var terminalRevision: UInt64 = 0
    var scrollToLatestToken: Int = 0
    let onSendTaskGuidance: (String, String, String) -> Void
    let onRequestTaskCancellation: (String, String) -> Void
    var resolveTaskRunID: ((MacChatMessage) -> String?)? = nil
    var hasEarlierStoredMessages = false
    var isViewingHistory = false
    var isLoadingHistoryPage = false
    var onLoadEarlierHistory: () -> Void = {}
    var onReturnToLatestHistory: () -> Void = {}
    var onLocateCompactionSource: (MacCompactionSourceRequest) async -> MacCompactionSourceNavigator.Outcome = { _ in .end }
    var previewUI: (AppleUIPreviewInput<MacCanonicalJSONValue>) async throws -> AppleUIPreviewResult<MacCanonicalJSONValue> = { _ in throw MacRemoteHostError.invalidResponse }
    var readUIChanges: (AppleUISurfaceIdentity, UInt64?) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue> = { _, _ in throw MacRemoteHostError.invalidResponse }
    var readUIRevision: (AppleUISurfaceReference) async throws -> AppleUISnapshot<MacCanonicalJSONValue>? = { _ in nil }
    var pendingUI: (AppleUISurfaceIdentity) throws -> AppleUISubmission<MacCanonicalJSONValue>? = { _ in nil }
    var submitUI: (AppleUISubmission<MacCanonicalJSONValue>) async -> AppleUISubmissionOutcome<MacCanonicalJSONValue> = { _ in .rejected(String(localized: "Interactive controls are unavailable.", table: "Chat")) }
    var readLocalSource: () throws -> Bool = { false }
    var permitsFollowupUIActions = true
    var sourceAuthors: [String: String] = [:]
    var botIdentity: AppleBotReplyIdentity? = nil
    var activityWait: MacActivityWait? = nil
    var modelRetry: String? = nil
    @State private var scrollController = MacTranscriptScrollController()
    @State private var journalResidency = MacJournalPresentationResidency()
    @State private var trackedConversationID = ""
    @State private var revealedConversationID = ""
    @State private var showsSwitchLoadingIndicator = false
    @State private var visibleMessageLimit = 20
    @State private var compactionSourceNotice: String?
    @State private var compactionNavigationID: UUID?
    @State private var knownMessageIDs: [UUID]?
    @State private var knownMessageConversationID: String?

    var body: some View {
        let windowLimit = trackedConversationID == conversationID
            ? visibleMessageLimit
            : (viewportStore?.snapshot(for: conversationID)?.visibleMessageLimit ?? 20)
        let transcriptWindow = MacTranscriptWindowPolicy.project(
            messages,
            isRunning: isRunning,
            visibleMessageLimit: windowLimit
        )
        let messageIDs = messages.map(\.id)
        let enteringMessageIDs: Set<UUID> = if isRunning,
            knownMessageConversationID == conversationID,
            let previous = knownMessageIDs,
            messages.count > previous.count
        {
            MacTranscriptMessageMotionPolicy.appendedIDs(
                previousConversationID: knownMessageConversationID,
                conversationID: conversationID,
                previous: previous,
                current: messageIDs
            )
        } else {
            []
        }
        let lastMessageID = messages.last?.id

        VStack(spacing: 0) {
            VStack(spacing: 0) {
                if let compactionSourceNotice {
                    MacInlineNotice(
                        title: String(localized: "Original context", table: "Chat"),
                        message: compactionSourceNotice,
                        kind: .failure,
                        dismiss: { self.compactionSourceNotice = nil }
                    )
                    .padding(.horizontal, MacDesignTokens.Layout.chatTranscriptHorizontalPadding)
                    .padding(.top, MacDesignTokens.Spacing.sm)
                    .transition(.opacity.combined(with: .move(edge: .top)))
                }
            }
            .animation(.spring(response: 0.24, dampingFraction: 0.86), value: compactionSourceNotice != nil)

            GeometryReader { availableSpace in
            let transcriptWidth = MacChatBubbleLayout.transcriptWidth(
                availableWidth: availableSpace.size.width
            )

            ScrollViewReader { proxy in
                ScrollView {
                // The window policy already bounds resident messages. Keep one
                // measured container: lazy height estimates feeding native follow
                // can oscillate, and moving the previous tail to another parent
                // destroys its disclosure/editor identity on every new message.
                VStack(spacing: 24) {
                    if isViewingHistory {
                        Button(action: onReturnToLatestHistory) {
                            Label(String(localized: "Go to Latest Message"), systemImage: "arrow.down.circle")
                        }
                        .buttonStyle(.plain)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                        .disabled(isLoadingHistoryPage)
                        .accessibilityIdentifier("chat.history.returnToLatest")
                    }
                    if transcriptWindow.hasEarlierVisibleMessages || hasEarlierStoredMessages {
                        Button {
                            if transcriptWindow.hasEarlierVisibleMessages {
                                visibleMessageLimit += 10
                            } else { onLoadEarlierHistory() }
                        } label: {
                            Label(
                                String(localized: "Load earlier messages"),
                                systemImage: "arrow.up.circle"
                            )
                        }
                        .buttonStyle(.plain)
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 6)
                        .disabled(isLoadingHistoryPage)
                        .accessibilityIdentifier("chat.history.loadEarlier")
                        .onAppear {
                            guard !scrollController.followsLatest, !isLoadingHistoryPage else { return }
                            if transcriptWindow.hasEarlierVisibleMessages {
                                visibleMessageLimit += 10
                            } else if hasEarlierStoredMessages {
                                onLoadEarlierHistory()
                            }
                        }
                    }
                    ForEach(transcriptWindow.messages) { message in
                        let isEntering = !enteringMessageIDs.isEmpty && enteringMessageIDs.contains(message.id)
                        messageRow(message, transcriptWidth: transcriptWidth, lastMessageID: lastMessageID)
                            .transition(isEntering
                                ? .opacity
                                : .identity)
                            .transaction { transaction in
                                if isEntering {
                                    transaction.animation = .easeOut(duration: 0.19)
                                }
                            }
                    }
                    Color.clear
                        .frame(height: max(0, bottomClearance - 22))
                        .id("latest")
                        .background {
                            MacTranscriptLatestAnchor(controller: scrollController)
                        }
                }
                .environment(\.macTranscriptVisibleHeight, availableSpace.size.height)
                .frame(width: transcriptWidth)
                .padding(.horizontal, MacDesignTokens.Layout.chatTranscriptHorizontalPadding)
                .padding(.top, 24)
                .frame(maxWidth: .infinity)
                .background {
                    MacTranscriptScrollObserver(controller: scrollController)
                    .frame(width: 0, height: 0)
                }
            }
            .allowsHitTesting(revealedConversationID == conversationID)
            .opacity(revealedConversationID == conversationID ? 1 : 0)
            .animation(revealedConversationID == conversationID ? .easeOut(duration: 0.12) : nil, value: revealedConversationID == conversationID)
            .overlay {
                if revealedConversationID != conversationID && showsSwitchLoadingIndicator {
                    MacConversationLoadingView()
                        .transition(.opacity)
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: .macCompactionSourceRequested)) {
                notification in
                guard let request = notification.object as? MacCompactionSourceRequest,
                      !request.sourceItemIDs.isEmpty,
                      request.matches(conversationID: conversationID, messages: messages) else { return }
                guard compactionNavigationID == nil else { return }
                let requestID = UUID()
                compactionNavigationID = requestID
                let navigationGeneration = scrollController.beginNavigation()
                Task { @MainActor in
                    let outcome = await onLocateCompactionSource(request)
                    // A retired request cannot clear a newer session's pending
                    // navigation, even when the old async read finishes last.
                    guard compactionNavigationID == requestID else { return }
                    compactionNavigationID = nil
                    guard scrollController.acceptsNavigation(navigationGeneration) else { return }
                    switch outcome {
                    case .found(let target, let page):
                        // A canonical page may contain more than the default
                        // tail slice. Make the exact matched item renderable
                        // before asking ScrollViewReader to locate it.
                        visibleMessageLimit = max(visibleMessageLimit, page.messages.count)
                        await Task.yield()
                        guard scrollController.acceptsNavigation(navigationGeneration) else { return }
                        proxy.scrollTo(target, anchor: .center)
                    case .end:
                        compactionSourceNotice = String(localized: "mac.chat.compaction_source.not_found")
                    case .stalled:
                        compactionSourceNotice = String(localized: "mac.chat.compaction_source.cursor_stalled")
                    case .snapshotChanged:
                        compactionSourceNotice = String(localized: "mac.chat.compaction_source.snapshot_changed")
                    case .readError:
                        compactionSourceNotice = String(localized: "mac.chat.compaction_source.read_failed")
                    case .cancelled:
                        break
                    }
                }
            }
            .task(id: conversationID) {
                let isSwitching = trackedConversationID != conversationID
                if isSwitching {
                    trackedConversationID = conversationID
                    compactionNavigationID = nil
                    compactionSourceNotice = nil
                    showsSwitchLoadingIndicator = false
                    visibleMessageLimit = windowLimit
                    scrollController.reset(conversationID: conversationID, viewportStore: viewportStore)
                    scrollController.validateReadingAnchor(in: transcriptWindow.messages.map(\.id))
                }
                if revealedConversationID != conversationID {
                    // Wait for AppKit layout of the target conversation's tail row,
                    // stable document height, and initial visible journal body hydration
                    // to settle, snapping directly to the latest position while hidden so
                    // switching conversations never shows visible scrolling.
                    let targetTailMessageID = transcriptWindow.messages.last?.id
                    let tailJournalKeys = transcriptWindow.messages.suffix(6).compactMap { $0.journalReference?.ownerKey }
                    let deadline = ContinuousClock.now + .milliseconds(600)
                    let showLoaderAt = ContinuousClock.now + .milliseconds(120)
                    var settledPasses = 0
                    var previousHeight: CGFloat = -1
                    while ContinuousClock.now < deadline {
                        guard !Task.isCancelled else { return }
                        scrollController.reconcileLayout()
                        let currentHeight = scrollController.currentDocumentHeight
                        let heightStable = currentHeight > 0 && abs(currentHeight - previousHeight) < 0.5
                        previousHeight = currentHeight
                        let tailLaidOut = scrollController.hasLaidOutMarker(for: targetTailMessageID)
                        let hydrated = tailJournalKeys.isEmpty || !journalResidency.hasHydratingEntries(for: tailJournalKeys)
                        if scrollController.initialViewportReady && tailLaidOut && heightStable && hydrated {
                            settledPasses += 1
                            // Require two consecutive stable frames after hydration so
                            // late document-height expansion cannot shift after reveal.
                            if settledPasses >= 2 { break }
                        } else {
                            settledPasses = 0
                            if ContinuousClock.now >= showLoaderAt && !showsSwitchLoadingIndicator {
                                showsSwitchLoadingIndicator = true
                            }
                        }
                        do { try await Task.sleep(for: .milliseconds(16)) } catch { return }
                    }
                    guard !Task.isCancelled, trackedConversationID == conversationID else { return }
                    scrollController.reconcileLayout()
                    await Task.yield()
                    guard !Task.isCancelled, trackedConversationID == conversationID else { return }
                    scrollController.reconcileLayout()
                    scrollController.markInitialViewportRevealed()
                    showsSwitchLoadingIndicator = false
                    revealedConversationID = conversationID
                } else {
                    // Rapid A -> B -> A switch while B was still unrevealed resets
                    // `scrollController.settlesWithoutAnimation = true` even though
                    // `revealedConversationID` is still A; always clear settle mode.
                    scrollController.reconcileLayout()
                    scrollController.markInitialViewportRevealed()
                    showsSwitchLoadingIndicator = false
                }
            }
            .onChange(of: transcriptWindow.messages.map(\.id)) { _, ids in
                guard trackedConversationID == conversationID else { return }
                scrollController.validateReadingAnchor(in: ids)
            }
            .onChange(of: transcriptWindow.messages.compactMap { $0.journalReference?.ownerKey }, initial: true) { _, keys in
                journalResidency.retain(Set(keys))
            }
            .onChange(of: visibleMessageLimit) { _, limit in
                viewportStore?.setVisibleLimit(limit, for: conversationID)
            }
            .onDisappear {
                scrollController.saveViewport()
                compactionNavigationID = nil
                journalResidency.removeAll()
            }
            .onChange(of: terminalRevision) { _, _ in
                scrollController.contentChanged()
            }
            .onChange(of: scrollToLatestToken) { _, _ in
                scrollController.returnToLatest()
            }
            .onChange(of: messageIDs, initial: true) { _, ids in
                handleMessageIDsChange(ids)
            }
            .onChange(of: conversationID, initial: true) { _, id in
                // New history is a replacement, never a live append animation.
                // Reset scrollController synchronously before AppKit resizes the
                // reused NSScrollView so height clamping cannot corrupt follow intent.
                knownMessageIDs = nil
                knownMessageConversationID = id
                scrollController.reset(conversationID: id, viewportStore: viewportStore)
            }
            .onChange(of: isRunning, initial: true) { _, running in
                handleIsRunningChange(running)
            }
            .onChange(of: searchNavigationToken) { _, _ in
                guard let targetID = focusedSearchMessageID else { return }
                let navigationGeneration = scrollController.beginNavigation()
                if let targetIndex = messages.firstIndex(where: { $0.id == targetID }) {
                    let requiredVisible = messages.count - targetIndex
                    if requiredVisible > visibleMessageLimit {
                        visibleMessageLimit = requiredVisible
                    }
                }
                Task { @MainActor in
                    await Task.yield()
                    guard scrollController.acceptsNavigation(navigationGeneration) else { return }
                    withAnimation(.easeOut(duration: 0.18)) {
                        proxy.scrollTo(targetID, anchor: .center)
                    }
                }
            }
            .overlay(alignment: .bottomTrailing) {
                if revealedConversationID == conversationID {
                    MacTranscriptFollowControl(controller: scrollController, bottomClearance: bottomClearance)
                }
            }
                // Follow is viewport intent, not an animation of the document.
                // Animating this ancestor also animates simultaneous text reflow.
            }
            }
        }
        .animation(.easeOut(duration: 0.18), value: compactionSourceNotice)
    }

    private func handleMessageIDsChange(_ ids: [UUID]) {
        if knownMessageConversationID == conversationID,
           let previousIDs = knownMessageIDs,
           ids != previousIDs {
            let previousSet = Set(previousIDs)
            let appendedNewUserMessage = messages.contains { message in
                !previousSet.contains(message.id) && message.role == .user
            }
            if appendedNewUserMessage {
                scrollController.revealSubmittedUserTurn()
            }
        }
        knownMessageIDs = ids
        knownMessageConversationID = conversationID
        let activeAssistant = messages.last.flatMap { $0.role == .assistant ? $0 : nil }
        scrollController.updateRunContext(
            isRunning: isRunning,
            activeAssistantID: activeAssistant?.id,
            written: activeAssistant?.text.isEmpty == false
        )
    }

    private func handleIsRunningChange(_ running: Bool) {
        let activeAssistant = messages.last.flatMap { $0.role == .assistant ? $0 : nil }
        scrollController.updateRunContext(
            isRunning: running,
            activeAssistantID: activeAssistant?.id,
            written: activeAssistant?.text.isEmpty == false
        )
        scrollController.contentChanged()
    }

    private func messageRow(_ message: MacChatMessage, transcriptWidth: CGFloat, lastMessageID: UUID?) -> some View {
        VStack(alignment: .leading, spacing: 12) {
        if let source = sourceAuthors[message.canonicalMessageID ?? ""] {
            Text(source).font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .trailing)
                .accessibilityIdentifier("expert.message.author." + (message.canonicalMessageID ?? ""))
        }
        MacMessageSurfaceContent(scope: .init(conversationID: conversationID,
                messageID: message.canonicalMessageID ?? message.journalReference?.cursor.identity.assistant_message_id ?? "",
                runID: message.journalReference?.cursor.identity.run_id),
            context: .init(readChanges: readUIChanges, preview: previewUI,
                readRevision: readUIRevision, pendingSubmission: pendingUI, submit: submitUI, permitsFollowupActions: permitsFollowupUIActions, readLocalSource: readLocalSource, identityToken: ObjectIdentifier(scrollController)),
            isCurrent: { trackedConversationID == conversationID }) {
        let resolvedTaskRunID = resolveTaskRunID?(message) ?? message.journalReference?.cursor.identity.run_id
        let isActiveAssistantTail = isRunning && message.role == .assistant && message.id == lastMessageID
        MacEquatableMessageRow(
            conversationID: conversationID,
            message: message,
            transcriptWidth: transcriptWidth,
            isStreaming: isActiveAssistantTail,
            liveActivities: isActiveAssistantTail ? liveActivities : [],
            isSearchMatch: !searchText.isEmpty && message.text.localizedCaseInsensitiveContains(searchText),
            resolvedTaskRunID: resolvedTaskRunID,
            canControlTasks: resolvedTaskRunID != nil,
            userDisplayName: sourceAuthors[message.canonicalMessageID ?? ""],
            botIdentity: botIdentity,
            journalPresentationOwner: message.journalReference.map { journalResidency.owner(for: $0) },
            onSendTaskGuidance: onSendTaskGuidance,
            onRequestTaskCancellation: onRequestTaskCancellation
        )
        .equatable()
        .environment(\.macActivityWait, isActiveAssistantTail ? activityWait : nil)
        .environment(\.macModelRetry, isActiveAssistantTail ? modelRetry : nil)
        }
        }
        .id(message.id)
        .background {
            MacTranscriptMessageAnchor(messageID: message.id, controller: scrollController)
        }
    }

}

private struct MacEquatableMessageRow: View, Equatable {
    let conversationID: String
    let message: MacChatMessage
    let transcriptWidth: CGFloat
    let isStreaming: Bool
    let liveActivities: [MacAgentActivity]
    let isSearchMatch: Bool
    let resolvedTaskRunID: String?
    let canControlTasks: Bool
    let userDisplayName: String?
    let botIdentity: AppleBotReplyIdentity?
    let journalPresentationOwner: MacJournalPresentationOwner?
    let onSendTaskGuidance: (String, String, String) -> Void
    let onRequestTaskCancellation: (String, String) -> Void

    static func == (lhs: MacEquatableMessageRow, rhs: MacEquatableMessageRow) -> Bool {
        lhs.conversationID == rhs.conversationID
            && lhs.message == rhs.message
            && lhs.transcriptWidth == rhs.transcriptWidth
            && lhs.isStreaming == rhs.isStreaming
            && lhs.liveActivities == rhs.liveActivities
            && lhs.isSearchMatch == rhs.isSearchMatch
            && lhs.resolvedTaskRunID == rhs.resolvedTaskRunID
            && lhs.canControlTasks == rhs.canControlTasks
            && lhs.userDisplayName == rhs.userDisplayName
            && lhs.botIdentity == rhs.botIdentity
            && lhs.journalPresentationOwner === rhs.journalPresentationOwner
    }

    var body: some View {
        MacMessageView(
            conversationID: conversationID,
            message: message,
            transcriptWidth: transcriptWidth,
            isStreaming: isStreaming,
            liveActivities: liveActivities,
            isSearchMatch: isSearchMatch,
            onSendTaskGuidance: { taskID, text in
                guard let runID = resolvedTaskRunID else { return }
                onSendTaskGuidance(taskID, runID, text)
            },
            onRequestTaskCancellation: { taskID in
                guard let runID = resolvedTaskRunID else { return }
                onRequestTaskCancellation(taskID, runID)
            },
            canControlTasks: canControlTasks,
            userDisplayName: userDisplayName,
            botIdentity: botIdentity,
            journalPresentationOwner: journalPresentationOwner
        )
    }
}

/// Observe viewport intent here, not in the body that projects all message
/// rows. Beginning a scroll only changes this control's visibility.
struct MacTranscriptFollowControl: View {
    let controller: MacTranscriptScrollController
    let bottomClearance: CGFloat

    var body: some View {
        ZStack {
            if !controller.followsLatest {
                Button { controller.returnToLatest() } label: {
                    Image(systemName: "arrow.down")
                        .font(.system(size: 11, weight: .semibold))
                        .frame(width: 28, height: 28)
                        .background(MacDesignColor.surfaceRaised, in: Circle())
                        .overlay { Circle().stroke(MacDesignColor.borderSubtle, lineWidth: 0.75) }
                }
                .buttonStyle(MacPressFeedbackButtonStyle(contentInsets: .init()))
                .accessibilityIdentifier("chat.transcript.followLatest")
                .padding(.trailing, 18)
                .padding(.bottom, bottomClearance + 8)
                .help(String(localized: "Go to Latest Message"))
                .accessibilityLabel(String(localized: "Go to Latest Message"))
                .transition(.scale(scale: 0.94).combined(with: .opacity))
            }
        }
        .animation(.easeOut(duration: 0.16), value: controller.followsLatest)
    }
}

nonisolated func macChatMessageIsVisible(_ message: MacChatMessage, isActive: Bool) -> Bool {
    if isActive || message.role != .assistant || message.journalReference != nil
        || !message.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
        return true
    }
    return message.presentation?.hasVisibleContent == true
}

struct MacTranscriptLatestAnchor: NSViewRepresentable {
    let controller: MacTranscriptScrollController

    func makeNSView(context: Context) -> AnchorView {
        let view = AnchorView()
        view.controller = controller
        controller.registerLatestAnchor(view)
        return view
    }

    func updateNSView(_ view: AnchorView, context: Context) {
        controller.registerLatestAnchor(view)
    }

    static func dismantleNSView(_ view: AnchorView, coordinator: ()) {
        view.controller?.unregisterLatestAnchor(view)
        view.controller = nil
    }

    final class AnchorView: NSView {
        weak var controller: MacTranscriptScrollController?

        override func setFrameOrigin(_ newOrigin: NSPoint) {
            guard frame.origin != newOrigin else { return }
            super.setFrameOrigin(newOrigin)
            controller?.contentChanged()
        }

        override func setFrameSize(_ newSize: NSSize) {
            guard frame.size != newSize else { return }
            super.setFrameSize(newSize)
            controller?.contentChanged()
        }

        override func viewDidMoveToSuperview() {
            super.viewDidMoveToSuperview()
            controller?.contentChanged()
        }
    }
}

struct MacTranscriptMessageAnchor: NSViewRepresentable {
    let messageID: UUID
    let controller: MacTranscriptScrollController
    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        controller.register(messageID: messageID, view: view)
        return view
    }
    func updateNSView(_ view: NSView, context: Context) {
        if context.coordinator.messageID != messageID {
            context.coordinator.controller.unregister(messageID: context.coordinator.messageID, view: view)
            context.coordinator.messageID = messageID
            controller.register(messageID: messageID, view: view)
        }
    }
    func makeCoordinator() -> Coordinator { Coordinator(messageID: messageID, controller: controller) }
    static func dismantleNSView(_ view: NSView, coordinator: Coordinator) {
        coordinator.controller.unregister(messageID: coordinator.messageID, view: view)
    }
    @MainActor final class Coordinator {
        var messageID: UUID
        let controller: MacTranscriptScrollController
        init(messageID: UUID, controller: MacTranscriptScrollController) {
            self.messageID = messageID
            self.controller = controller
        }
    }
}

struct MacTranscriptScrollObserver: NSViewRepresentable {
    let controller: MacTranscriptScrollController

    func makeCoordinator() -> Coordinator { Coordinator(controller: controller) }
    func makeNSView(context: Context) -> NSView {
        let view = AttachmentView(frame: .zero)
        view.didAttach = { [weak coordinator = context.coordinator] view in
            coordinator?.attachWhenReady(to: view)
        }
        context.coordinator.attachWhenReady(to: view)
        return view
    }
    func updateNSView(_ view: NSView, context: Context) {
        context.coordinator.attachWhenReady(to: view)
    }
    static func dismantleNSView(_ view: NSView, coordinator: Coordinator) {
        (view as? AttachmentView)?.didAttach = nil
        coordinator.detach()
    }

    private final class AttachmentView: NSView {
        var didAttach: ((NSView) -> Void)?
        override func viewDidMoveToSuperview() {
            super.viewDidMoveToSuperview()
            didAttach?(self)
        }
        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            didAttach?(self)
        }
    }

    @MainActor final class Coordinator {
        let controller: MacTranscriptScrollController
        private weak var scrollView: NSScrollView?
        nonisolated(unsafe) private var observations: [NSObjectProtocol] = []
        private var generation: UInt64 = 0
        private var pendingAttachment = false
        private var pendingWheelEnd: DispatchWorkItem?
        nonisolated(unsafe) private var wheelMonitor: Any?

        init(controller: MacTranscriptScrollController) { self.controller = controller }

        deinit {
            let remainingObservations = observations
            observations.removeAll()
            remainingObservations.forEach(NotificationCenter.default.removeObserver)
            if let monitor = wheelMonitor {
                wheelMonitor = nil
                if Thread.isMainThread {
                    NSEvent.removeMonitor(monitor)
                } else {
                    nonisolated(unsafe) let captured = monitor
                    DispatchQueue.main.async {
                        NSEvent.removeMonitor(captured)
                    }
                }
            }
        }

        func attachWhenReady(to view: NSView) {
            guard !pendingAttachment else { return }
            if let scrollView, view.enclosingScrollView === scrollView { return }
            pendingAttachment = true
            let generation = generation
            DispatchQueue.main.async { [weak self, weak view] in
                guard let self, self.generation == generation else { return }
                self.pendingAttachment = false
                guard let scroll = view?.enclosingScrollView else { return }
                self.attach(scroll)
            }
        }

        func detach() {
            generation &+= 1
            pendingAttachment = false
            pendingWheelEnd?.cancel()
            pendingWheelEnd = nil
            observations.forEach(NotificationCenter.default.removeObserver)
            observations.removeAll()
            if let wheelMonitor { NSEvent.removeMonitor(wheelMonitor) }
            wheelMonitor = nil
            scrollView = nil
            controller.detach()
        }

        private func observe(_ name: Notification.Name, object: AnyObject,
                             action: @escaping @MainActor () -> Void) {
            observations.append(NotificationCenter.default.addObserver(
                forName: name, object: object, queue: .main
            ) { _ in MainActor.assumeIsolated { action() } })
        }

        func attach(_ scroll: NSScrollView) {
            guard scrollView !== scroll else { return }
            detach()
            scrollView = scroll
            let canvasColor = NSColor(named: "NolaCanvas") ?? NSColor(MacDesignColor.canvas)
            scroll.drawsBackground = true
            scroll.backgroundColor = canvasColor
            scroll.contentView.drawsBackground = true
            scroll.contentView.backgroundColor = canvasColor
            controller.attach(scroll)
            // Discrete mouse wheels have no live-scroll phases. Attribute only events
            // aimed at this scroll view, never a nested code/output scroll region.
            wheelMonitor = NSEvent.addLocalMonitorForEvents(matching: .scrollWheel) { [weak self] event in
                MainActor.assumeIsolated {
                    guard let self, let scroll = self.scrollView,
                          event.phase.isEmpty, event.momentumPhase.isEmpty,
                          event.window === scroll.window,
                          let hit = scroll.window?.contentView?.hitTest(event.locationInWindow),
                          (hit as? NSScrollView ?? hit.enclosingScrollView) === scroll else { return }
                    self.controller.userBeganScrolling()
                    self.pendingWheelEnd?.cancel()
                    let generation = self.controller.generation
                    let work = DispatchWorkItem { [weak self] in
                        guard let self, self.controller.generation == generation else { return }
                        self.pendingWheelEnd = nil
                        self.controller.userEndedScrolling(distanceFromBottom: self.distanceFromBottom())
                    }
                    self.pendingWheelEnd = work
                    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150), execute: work)
                }
                return event
            }
            scroll.contentView.postsBoundsChangedNotifications = true
            observe(NSView.boundsDidChangeNotification, object: scroll.contentView) { [weak self] in
                // Tracks both viewport resizes and non-live-scroll origin updates
                // (scrollbar thumb dragging, track clicks, PageUp/Home).
                self?.controller.viewportChanged()
            }
            if let document = scroll.documentView {
                document.postsFrameChangedNotifications = true
                observe(NSView.frameDidChangeNotification, object: document) { [weak self] in
                    self?.controller.contentChanged()
                }
            }
            observe(NSScrollView.willStartLiveScrollNotification, object: scroll) { [weak self] in
                self?.controller.userBeganScrolling()
            }
            observe(NSScrollView.didLiveScrollNotification, object: scroll) { [weak self] in
                guard let self else { return }
                self.controller.userScrolled(distanceFromBottom: self.distanceFromBottom())
            }
            observe(NSScrollView.didEndLiveScrollNotification, object: scroll) { [weak self] in
                guard let self else { return }
                self.controller.userEndedScrolling(distanceFromBottom: self.distanceFromBottom())
            }
        }

        private func distanceFromBottom() -> CGFloat {
            controller.distanceFromLatest()
        }
    }
}

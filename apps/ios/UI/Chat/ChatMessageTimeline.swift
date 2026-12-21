// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatMessageTimeline logic in the iOS UI layer.
// - Interfaces:
//   - ChatMessageTimeline
// - APIs:
//   - none
//
import SwiftUI
import Combine
import Observation

private extension View {
    @ViewBuilder
    func initialChatOffset(enabled: Bool = true) -> some View {
        if enabled, #available(iOS 18.0, *) {
            defaultScrollAnchor(.bottom, for: .initialOffset)
        } else {
            // iOS 17 and restored non-latest bookmarks use explicit scroll restoration.
            self
        }
    }
}

// A short transcript needs no height estimates during keyboard and alert transitions.
private struct ChatTranscriptStack<Content: View>: View {
    let compact: Bool
    @ViewBuilder let content: () -> Content

    var body: some View {
        if compact {
            VStack(alignment: .leading, spacing: 20, content: content)
                .scrollTargetLayout()
        } else {
            LazyVStack(alignment: .leading, spacing: 20, content: content)
                .scrollTargetLayout()
        }
    }
}

private struct ChatUserScrollObserver: ViewModifier {
    let began: () -> Void
    let ended: () -> Void

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content.onScrollPhaseChange { _, phase in
                switch phase {
                case .tracking, .interacting: began()
                case .idle: ended()
                default: break // Keep the gesture active through deceleration.
                }
            }
        } else {
            // Older systems cannot report deceleration. A drag pauses follow;
            // releasing the drag re-evaluates whether the viewport is at latest.
            content.simultaneousGesture(DragGesture(minimumDistance: 4)
                .onChanged { _ in began() }
                .onEnded { _ in ended() })
        }
    }
}

private nonisolated struct ChatTimelineMessageIdentity: Hashable, Sendable {
    let conversationID: UUID?
    let messageID: UUID
}

enum ChatTimelineFollowPolicy {
    static func acceptsAsyncResult(
        startedConversationID: UUID?,
        currentConversationID: UUID?,
        isCancelled: Bool
    ) -> Bool {
        !isCancelled && startedConversationID == currentConversationID
    }
}

enum ChatTimelineMessageMotionPolicy {
    static func appendedIDs(
        previousConversationID: UUID?,
        conversationID: UUID?,
        previous: [UUID]?,
        current: [UUID]
    ) -> Set<UUID> {
        guard previousConversationID == conversationID,
              let previous, current.count > previous.count,
              current.prefix(previous.count).elementsEqual(previous) else { return [] }
        return Set(current.dropFirst(previous.count))
    }

    static func containsAppendedUserMessage(
        previousConversationID: UUID?,
        conversationID: UUID?,
        previous: [UUID]?,
        current: [ChatMessage]
    ) -> Bool {
        let appended = appendedIDs(
            previousConversationID: previousConversationID,
            conversationID: conversationID,
            previous: previous,
            current: current.map(\.id)
        )
        guard !appended.isEmpty else { return false }
        return current.contains { appended.contains($0.id) && $0.role == .user }
    }
}

enum ChatCompactionSourceNavigator {
    static func belongsToSnapshot(
        _ window: IOSConversationProjectionWindowV1,
        revision: UInt64,
        eventSequence: UInt64
    ) -> Bool {
        window.projection.revision == revision && window.eventSequence == eventSequence
    }

    static func accepts(
        _ request: IOSCompactionSourceRequest,
        conversationID: UUID?,
        messages: [ChatMessage]
    ) -> Bool {
        guard request.conversationID == conversationID,
              !request.sourceItemIDs.isEmpty else { return false }
        return messages.contains { message in
            message.canonicalParts.contains { part in
                guard case let .compaction(
                    partID, _, _, sourceItemIDs, sourceFingerprint, _, _
                ) = part else { return false }
                return partID == request.compactionPartID
                    && sourceItemIDs == request.sourceItemIDs
                    && sourceFingerprint == request.sourceFingerprint
            }
        }
    }

    static func targetMessageID(
        sourceItemIDs: [String],
        messages: [ChatMessage]
    ) -> UUID? {
        let sourceIDs = Set(sourceItemIDs)
        return messages.first { message in
            if let canonicalMessageID = message.metadata["nola.canonicalMessageID"],
               sourceIDs.contains(canonicalMessageID) {
                return true
            }
            return message.canonicalParts.contains { sourceIDs.contains($0.partID) }
        }?.id
    }

    static func mergingOlder(_ older: [ChatMessage], into loaded: [ChatMessage]) -> [ChatMessage] {
        mergingFetchedOlderPages([older], into: loaded)
    }

    /// Lookup requests fetch pages from the current window toward older history.
    /// Commit them oldest-page first so locating a source several pages back does
    /// not invert canonical transcript order. Merge with the latest live suffix
    /// at commit time so streaming updates received during lookup are retained.
    static func mergingFetchedOlderPages(
        _ pagesNewestToOldest: [[ChatMessage]],
        into loaded: [ChatMessage]
    ) -> [ChatMessage] {
        var seen = Set<String>()
        return (pagesNewestToOldest.reversed().flatMap { $0 } + loaded).filter { message in
            seen.insert(canonicalIdentity(of: message)).inserted
        }
    }

    private static func canonicalIdentity(of message: ChatMessage) -> String {
        message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString
    }

    static func canContinue(
        previousCursor: Int64,
        nextCursor: Int64?,
        hasMore: Bool
    ) -> Bool {
        guard hasMore, let nextCursor else { return false }
        return nextCursor < previousCursor
    }
}

enum ChatCompactionSourceLookupResult: Equatable {
    case found(UUID)
    case exhausted
    case failed
}

/// Geometry changes arrive during layout. Publish only the last viewport
/// result after a display interval, rather than feeding scrollTo back into the
/// same layout frame. A main-queue hop alone can still run within that frame.
@MainActor
final class ChatTimelineGeometryUpdates: ObservableObject {
    // This bookmark is consumed on navigation only. Publishing it during layout
    // can invalidate the same lazy stack that is reporting the visible row.
    var visibleMessageID: UUID?
    var distance: CGFloat = 0
    private var pending: (() -> Void)?
    private var scheduled = false
    private var generation: UInt64 = 0

    private var contentBottom: CGFloat?
    private var viewportHeight: CGFloat = 0

    func submit(bottom: CGFloat? = nil, height: CGFloat? = nil, apply: @escaping () -> Void) {
        if let bottom { contentBottom = bottom }
        if let height { viewportHeight = height }
        guard let contentBottom, viewportHeight > 0 else { return }
        distance = max(0, contentBottom - viewportHeight)
        pending = apply
        guard !scheduled else { return }
        scheduled = true
        let token = generation
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(16)) { [weak self] in
            guard let self, self.generation == token else { return }
            self.scheduled = false
            let update = self.pending
            self.pending = nil
            update?()
        }
    }

    func cancel() {
        generation &+= 1
        scheduled = false
        pending = nil
    }
}

/// Isolated observable state observed ONLY by the floating scroll-to-bottom button
/// so toggling follow/latest visibility never invalidates the timeline or its bubbles.
@MainActor @Observable
private final class ChatTimelineFollowButtonState {
    var followsLatest = true
    var isAtLatest = true
}

private struct ChatLatestMessageFloatingButton: View {
    let state: ChatTimelineFollowButtonState
    let hasMessages: Bool
    let onTap: () -> Void

    private var isVisible: Bool {
        !state.followsLatest && !state.isAtLatest && hasMessages
    }

    var body: some View {
        Group {
            if isVisible {
                Button(action: onTap) {
                    Image(systemName: "arrow.down")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(width: 36, height: 36)
                        .glassSurface(in: Circle())
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .padding(.bottom, 8)
                .accessibilityLabel(NSLocalizedString("chat.scroll.latest", value: "Jump to latest message", comment: "Jump to latest chat message"))
                .accessibilityIdentifier("chat.scroll.latest")
                .transition(.opacity.combined(with: .scale(scale: 0.88)))
            }
        }
        .animation(.spring(response: 0.28, dampingFraction: 0.84), value: isVisible)
    }
}

private struct ChatScrollContentMetrics: Equatable {
    let contentHeight: Int
    let containerHeight: Int
}

private struct ChatLegacyContentBottomObserver: ViewModifier {
    let onBottomChange: (CGFloat) -> Void

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content
        } else {
            content.onGeometryChange(for: CGRect.self) {
                $0.frame(in: .named("chat-timeline-viewport"))
            } action: { frame in
                onBottomChange(frame.maxY)
            }
        }
    }
}

private struct ChatScrollViewportObserver: ViewModifier {
    let onLegacyHeightChange: (CGFloat) -> Void
    let onIsAtBottomChange: (Bool) -> Void
    let onContentMetricsChange: () -> Void

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content
                .onScrollGeometryChange(for: Bool.self) { geometry in
                    let distance = max(0, geometry.contentSize.height - geometry.visibleRect.maxY)
                    return distance <= 36
                } action: { _, isAtBottom in
                    onIsAtBottomChange(isAtBottom)
                }
                .onScrollGeometryChange(for: ChatScrollContentMetrics.self) { geometry in
                    ChatScrollContentMetrics(
                        contentHeight: Int(geometry.contentSize.height.rounded()),
                        containerHeight: Int(geometry.containerSize.height.rounded())
                    )
                } action: { _, _ in
                    onContentMetricsChange()
                }
        } else {
            content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                onLegacyHeightChange(height)
            }
        }
    }
}

// Navigation-only state: never owns transcript or execution state.
@MainActor
final class ChatReadingPositions {
    struct Bookmark {
        var visibleID: UUID?
        var followsLatest: Bool
    }
    var conversations: [UUID: Bookmark] = [:]
}

struct ChatMessageTimeline: View {
    @EnvironmentObject var container: ServiceContainer
    private let bottomAnchorID = "chat.timeline.end"
    @StateObject private var geometryUpdates = ChatTimelineGeometryUpdates()
    @State private var followState = ChatTimelineFollowButtonState()
    @State private var restoredReadingPosition = false
    @State private var learningMessage: ChatMessage?
    @State private var followGeneration: UInt64 = 0
    @State private var userScrolling = false
    @State private var reengageFollowAtLatestOnDeceleration = false
    @State private var sourceLookupMessage: String?
    @State private var sourceLookupInProgress = false
    @State private var sourceLookupTask: Task<Void, Never>?
    @State private var sourceLookupID: UUID?
    @State private var knownMessageIDs: [UUID]?
    @State private var knownMessageConversationID: UUID?

    let conversationID: UUID?
    let messages: [ChatMessage]
    var isHydrating: Bool = false
    let activeAssistantMessageID: UUID?
    let retrievalInProgress: Bool
    let hasModels: Bool
    let selectedModel: ModelInfo?
    let hybridDeviceToolsEnabled: Bool
    let hostConnectionPhase: ChatHostConnectionPhase
    let pendingHostPermissionRequest: HostAgentPermissionRequest?
    let onLoadCompactionSource: (IOSCompactionSourceRequest) async -> ChatCompactionSourceLookupResult
    let onSuggestion: (String) -> Void
    let onPrimaryAction: () -> Void
    let onHostPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    var readingPositions: ChatReadingPositions? = nil
    var ownerIsRunning: Bool = false
    var hasEarlierHistory = false
    var onLoadEarlier: () async throws -> Bool = { false }
    @State private var prependAnchor: ChatTimelineMessageIdentity?
    @State private var earlierTask: Task<Void, Never>?
    @State private var messageEditorSource: IOSMessageEditorSource?
    var onEditAndResend: ((AppleMessageEditSubmission) async throws -> Void)? = nil
    var onRetryAssistantMessage: ((ChatMessage) -> Void)? = nil
    var onQuoteMessage: ((String) -> Void)? = nil
    var scrollToMessageID: Binding<UUID?> = .constant(nil)
    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                timelineContent
                    .containerRelativeFrame(.horizontal, alignment: .leading)
                    .modifier(ChatLegacyContentBottomObserver { bottom in
                        geometryUpdates.submit(bottom: bottom) {
                            updateFollowState(with: proxy)
                        }
                    })
            }
            // Start the lazy stack at the newest rows before the first frame unless
            // restoring a saved non-latest reading position.
            .initialChatOffset(enabled: initialRestoredBookmarkID == nil)
            // Observe the reading position without pinning the old top row when
            // a new turn or a keyboard resize moves the end of the transcript.
            .scrollPosition(id: Binding<ChatTimelineMessageIdentity?>(
                get: { nil },
                set: { row in
                    guard let row, row.conversationID == conversationID else { return }
                    geometryUpdates.visibleMessageID = row.messageID
                }
            ), anchor: .top)
            .onChange(of: prependAnchor) { _, anchor in
                guard let anchor else { return }
                prependAnchor = nil
                guard anchor.conversationID == conversationID, !userScrolling else { return }
                proxy.scrollTo(anchor, anchor: .top)
            }
            // The chat uses its own header rather than a system navigation bar.
            // Clip to the explicit viewport so bounced/scrolled text cannot paint
            // over that header or the status bar's safe area.
            .clipped()
            .accessibilityIdentifier("chat.timeline.viewport")
            .scrollDismissesKeyboard(.interactively)
            .coordinateSpace(name: "chat-timeline-viewport")
            .onChange(of: messages.map(\.id), initial: true) { _, ids in
                let appendedUserMessage = ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
                    previousConversationID: knownMessageConversationID,
                    conversationID: conversationID,
                    previous: knownMessageIDs,
                    current: messages
                )
                knownMessageIDs = ids
                knownMessageConversationID = conversationID
                if appendedUserMessage {
                    reengageFollowAtLatestOnDeceleration = false
                    userScrolling = false
                    followState.followsLatest = true
                    cancelFollow()
                    // The previous layout can still report distance zero here.
                    // Scroll after the new targets have entered the lazy stack.
                    let generation = followGeneration
                    DispatchQueue.main.async {
                        guard generation == followGeneration, followState.followsLatest, !userScrolling else { return }
                        scrollToLatest(with: proxy)
                    }
                }
                guard !ids.isEmpty, !restoredReadingPosition else { return }
                restoredReadingPosition = true
                // Lazy row estimates change as rich text is measured. Restore a real
                // row in the loaded window, never a pixel offset from a prior layout.
                if !appendedUserMessage, let conversationID,
                   let bookmark = readingPositions?.conversations[conversationID],
                   !bookmark.followsLatest, let id = bookmark.visibleID, ids.contains(id) {
                    followState.followsLatest = false
                    cancelFollow()
                    let target = ChatTimelineMessageIdentity(conversationID: conversationID, messageID: id)
                    let generation = followGeneration
                    proxy.scrollTo(target, anchor: .top)
                    DispatchQueue.main.async {
                        guard generation == followGeneration, !followState.followsLatest, !userScrolling else { return }
                        var transaction = Transaction(animation: nil)
                        transaction.disablesAnimations = true
                        withTransaction(transaction) {
                            proxy.scrollTo(target, anchor: .top)
                        }
                    }
                } else {
                    followState.followsLatest = true
                    scrollToLatest(with: proxy)
                }
            }
            .modifier(ChatScrollViewportObserver(
                onLegacyHeightChange: { height in
                    geometryUpdates.submit(height: height) {
                        updateFollowState(with: proxy)
                    }
                },
                onIsAtBottomChange: { isAtBottom in
                    if followState.isAtLatest != isAtBottom {
                        followState.isAtLatest = isAtBottom
                    }
                    geometryUpdates.distance = isAtBottom ? 0 : 100
                    if isAtBottom && !userScrolling && reengageFollowAtLatestOnDeceleration {
                        reengageFollowAtLatestOnDeceleration = false
                        followState.followsLatest = true
                    }
                },
                onContentMetricsChange: {
                    followMeasuredContent(with: proxy)
                }
            ))
            .modifier(ChatUserScrollObserver(began: {
                    reengageFollowAtLatestOnDeceleration = false
                    userScrolling = true
                    followState.followsLatest = false
                    cancelFollow()
                }, ended: {
                    if userScrolling {
                        userScrolling = false
                        followState.followsLatest = followState.isAtLatest
                        if followState.followsLatest {
                            reengageFollowAtLatestOnDeceleration = false
                            followMeasuredContent(with: proxy)
                        } else if #unavailable(iOS 18.0) {
                            reengageFollowAtLatestOnDeceleration = true
                        }
                    }
                }))
            .onChange(of: scrollToMessageID.wrappedValue) { _, targetID in
                guard let targetID else { return }
                scrollToCompactionSource(targetID, with: proxy)
                scrollToMessageID.wrappedValue = nil
            }
            .onReceive(NotificationCenter.default.publisher(for: .chatCompactionSourceRequested)) {
                notification in
                guard let request = notification.object as? IOSCompactionSourceRequest,
                      ChatCompactionSourceNavigator.accepts(
                        request,
                        conversationID: conversationID,
                        messages: messages
                      ),
                      !sourceLookupInProgress else { return }
                let sourceItemIDs = request.sourceItemIDs
                if let messageID = ChatCompactionSourceNavigator.targetMessageID(
                        sourceItemIDs: sourceItemIDs,
                        messages: messages
                      ) {
                    scrollToCompactionSource(messageID, with: proxy)
                    return
                }
                sourceLookupInProgress = true
                cancelFollow()
                followState.followsLatest = false
                userScrolling = false
                let navigationGeneration = followGeneration
                let startedConversationID = conversationID
                sourceLookupTask?.cancel()
                let lookupID = UUID()
                sourceLookupID = lookupID
                sourceLookupTask = Task { @MainActor in
                    defer {
                        if sourceLookupID == lookupID {
                            sourceLookupInProgress = false
                            sourceLookupTask = nil
                            sourceLookupID = nil
                        }
                    }
                    let result = await onLoadCompactionSource(request)
                    guard sourceLookupID == lookupID, ChatTimelineFollowPolicy.acceptsAsyncResult(
                        startedConversationID: startedConversationID,
                        currentConversationID: conversationID,
                        isCancelled: Task.isCancelled
                    ) else { return }
                    guard followGeneration == navigationGeneration else { return }
                    switch result {
                    case .found(let messageID):
                        // Wait for the prepended page to enter the LazyVStack.
                        await Task.yield()
                        guard !Task.isCancelled, followGeneration == navigationGeneration else { return }
                        scrollToCompactionSource(messageID, with: proxy)
                    case .exhausted:
                        sourceLookupMessage = NSLocalizedString(
                            "chat.compaction.source_unavailable",
                            value: "The original context is no longer available in this conversation.",
                            comment: "Shown after all history pages were searched for compacted source content"
                        )
                    case .failed:
                        sourceLookupMessage = NSLocalizedString(
                            "chat.compaction.source_load_failed",
                            value: "Original context could not be loaded.",
                            comment: "Shown when loading compacted source history fails"
                        )
                    }
                }
            }
            .onChange(of: conversationID) { oldID, _ in
                if let oldID, restoredReadingPosition {
                    readingPositions?.conversations[oldID] = .init(
                        visibleID: geometryUpdates.visibleMessageID, followsLatest: followState.followsLatest)
                }
                // Do not treat the first hydrated history for a newly selected
                // conversation as a live append from the previous transcript.
                knownMessageIDs = nil
                knownMessageConversationID = conversationID
                geometryUpdates.cancel()
                earlierTask?.cancel()
                earlierTask = nil
                sourceLookupTask?.cancel()
                sourceLookupTask = nil
                sourceLookupID = nil
                sourceLookupInProgress = false
                sourceLookupMessage = nil
                cancelFollow()
                userScrolling = false
                reengageFollowAtLatestOnDeceleration = false
                geometryUpdates.visibleMessageID = nil
                restoredReadingPosition = false
                followState.followsLatest = conversationID.flatMap { readingPositions?.conversations[$0]?.followsLatest } ?? true
                if followState.followsLatest {
                    followMeasuredContent(with: proxy)
                }
            }
            .overlay(alignment: .bottom) {
                ChatLatestMessageFloatingButton(
                    state: followState,
                    hasMessages: !messages.isEmpty
                ) {
                    NolaHaptics.selection()
                    cancelFollow()
                    userScrolling = false
                    followState.followsLatest = true
                    followState.isAtLatest = true
                    followMeasuredContent(with: proxy)
                }
            }
            .onDisappear {
                if let conversationID, restoredReadingPosition {
                    readingPositions?.conversations[conversationID] = .init(
                        visibleID: geometryUpdates.visibleMessageID, followsLatest: followState.followsLatest)
                }
                geometryUpdates.cancel()
                earlierTask?.cancel()
                earlierTask = nil
                sourceLookupTask?.cancel()
                sourceLookupTask = nil
                sourceLookupID = nil
                sourceLookupInProgress = false
                cancelFollow()
            }
        }
        .sheet(item: $messageEditorSource) { source in
            IOSMessageEditSheet(conversationID: source.conversationID, message: source.message,
                sourceRevision: source.sourceRevision, ownerIsRunning: ownerIsRunning, submit: onEditAndResend)
        }
        .onChange(of: conversationID) { _, _ in messageEditorSource = nil }
        .sheet(item: $learningMessage) { message in
            ChatLearningFeedbackSheet(message: message) { statement, appliesToFuture in
                saveLearningFeedback(statement, appliesToFuture: appliesToFuture, message: message)
            }
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
        .alert(
            NSLocalizedString("chat.compaction.source_title", value: "Original context", comment: "Compaction source dialog title"),
            isPresented: Binding(
                get: { sourceLookupMessage != nil },
                set: { if !$0 { sourceLookupMessage = nil } }
            )
        ) {
            Button(L10n.ok, role: .cancel) { sourceLookupMessage = nil }
        } message: {
            Text(sourceLookupMessage ?? "")
        }
    }

    private func scrollToCompactionSource(_ messageID: UUID, with proxy: ScrollViewProxy) {
        cancelFollow()
        userScrolling = false
        reengageFollowAtLatestOnDeceleration = false
        followState.followsLatest = false
        withAnimation(DesignTokens.responsiveAnimation) {
            proxy.scrollTo(ChatTimelineMessageIdentity(conversationID: conversationID, messageID: messageID), anchor: .center)
        }
    }

    @ViewBuilder
    private var timelineContent: some View {
        let appendedMessageIDs = ChatTimelineMessageMotionPolicy.appendedIDs(
            previousConversationID: knownMessageConversationID,
            conversationID: conversationID,
            previous: knownMessageIDs,
            current: messages.map(\.id)
        )
        let enteringIDs = activeAssistantMessageID == nil ? Set<UUID>() : appendedMessageIDs
        if messages.isEmpty {
            if isHydrating {
                ProgressView()
                    .frame(maxWidth: .infinity)
                    .containerRelativeFrame(.vertical)
            } else {
                ZStack {
                    // Center short content, but let large text grow beyond the viewport.
                    Color.clear.containerRelativeFrame(.vertical)
                    ChatEmptyStateCard(
                        hasModels: hasModels,
                        selectedModel: selectedModel,
                        hybridDeviceToolsEnabled: hybridDeviceToolsEnabled,
                        hostConnectionPhase: hostConnectionPhase,
                        onSuggestion: onSuggestion,
                        onPrimaryAction: onPrimaryAction
                    )
                }
                .transition(.opacity.combined(with: .scale(scale: 0.98)))
            }
        } else {
            let resolvedHostPinnedSHA256 = ChatManager.hostPinnedSHA256(for: selectedModel)
                ?? container.chatManager.cachedHostPinnedSHA256(for: conversationID)
            // Keep the paging control mounted even when the lazy stack recycles its top rows.
            VStack(alignment: .leading, spacing: 20) {
                if hasEarlierHistory {
                    Button {
                        guard earlierTask == nil, let anchor = messages.first?.id else { return }
                        cancelFollow()
                        followState.followsLatest = false
                        let generation = followGeneration
                        earlierTask = Task { @MainActor in
                            defer { if !Task.isCancelled { earlierTask = nil } }
                            do {
                                guard try await onLoadEarlier() else { return }
                                guard !Task.isCancelled, generation == followGeneration else { return }
                                // Resolve the target after SwiftUI has applied the prepended rows.
                                prependAnchor = ChatTimelineMessageIdentity(conversationID: conversationID, messageID: anchor)
                            } catch {
                                if !Task.isCancelled { sourceLookupMessage = String(localized: "chat.history.load_failed") }
                            }
                        }
                    } label: {
                        Text("chat.history.loadEarlier")
                            .font(.footnote)
                            .frame(maxWidth: .infinity, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .disabled(earlierTask != nil || ownerIsRunning || sourceLookupInProgress)
                    .accessibilityIdentifier("chat.history.loadEarlier")
                    .onAppear {
                        guard !followState.followsLatest,
                              earlierTask == nil,
                              !ownerIsRunning,
                              !sourceLookupInProgress,
                              let anchor = messages.first?.id else { return }
                        let generation = followGeneration
                        earlierTask = Task { @MainActor in
                            defer { if !Task.isCancelled { earlierTask = nil } }
                            do {
                                guard try await onLoadEarlier() else { return }
                                guard !Task.isCancelled, generation == followGeneration else { return }
                                prependAnchor = ChatTimelineMessageIdentity(conversationID: conversationID, messageID: anchor)
                            } catch {
                                if !Task.isCancelled { sourceLookupMessage = String(localized: "chat.history.load_failed") }
                            }
                        }
                    }
                }
                let firstNonEmptyUserIndex = messages.firstIndex(where: {
                    $0.role == .user && !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                })
                ChatTranscriptStack(compact: messages.count <= 12 && !hasEarlierHistory) {
                    ForEach(Array(messages.enumerated()), id: \.element.id) { index, message in
                        let isLatestAssistant = (messages.last?.id == message.id) && message.role == .assistant
                        let isActiveAssistant = message.role == .assistant
                            && (activeAssistantMessageID == message.id || message.isCanonicalLive)
                        let isRetrieving = isActiveAssistant && retrievalInProgress
                        let canRetryAssistant = message.role == .assistant
                            && onRetryAssistantMessage != nil
                            && (firstNonEmptyUserIndex.map { index > $0 } ?? false)
                        VStack(alignment: .leading, spacing: 2) {
                            ChatBubble(
                                conversationID: conversationID,
                                message: message,
                                isLatestAssistant: isLatestAssistant,
                                isStreaming: isActiveAssistant,
                                isRetrieving: isRetrieving,
                                pendingHostPermissionRequest: isActiveAssistant ? pendingHostPermissionRequest : nil,
                                onHostPermissionDecision: onHostPermissionDecision,
                                ownerIsRunning: ownerIsRunning,
                                hostPinnedSHA256: resolvedHostPinnedSHA256,
                                presentMessageEditor: { messageEditorSource = $0 },
                                onRetry: canRetryAssistant ? { onRetryAssistantMessage?(message) } : nil,
                                onQuote: onQuoteMessage
                            )
                            if message.role == .assistant, let cursor = message.canonicalJournalCursor {
                                IOSCanonicalRunFeedbackView(cursor: cursor, store: container.applicationRuntime,
                                    isRunning: isActiveAssistant && ownerIsRunning)
                            }

                        }
                        .accessibilityElement(children: .contain)
                        .id(ChatTimelineMessageIdentity(conversationID: conversationID, messageID: message.id))
                        .transition(enteringIDs.contains(message.id)
                            ? .opacity.combined(with: .offset(y: 8))
                            : .identity)
                        .transaction { transaction in
                            if enteringIDs.contains(message.id) {
                                transaction.animation = .easeOut(duration: 0.19)
                            }
                        }
                    }
                    // Keep the end independent of the final bubble's changing measured height.
                    Color.clear.frame(height: 8)
                        .id(bottomAnchorID)
                }
                .transition(.opacity)
                .animation(.easeOut(duration: 0.18), value: messages.isEmpty)
            }
            .frame(maxWidth: 760, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .center)
            .padding(.horizontal, 16)
            .padding(.top, 16)
        }
    }

    private var initialRestoredBookmarkID: UUID? {
        guard let conversationID,
              let bookmark = readingPositions?.conversations[conversationID],
              !bookmark.followsLatest,
              let id = bookmark.visibleID,
              messages.contains(where: { $0.id == id }) else {
            return nil
        }
        return id
    }

    private func saveLearningFeedback(
        _ statement: String,
        appliesToFuture: Bool,
        message: ChatMessage
    ) -> Bool {
        let eventID = UUID().uuidString
        let event = IntelligenceEvent(
            id: eventID,
            source: "user_feedback",
            kind: "response_correction",
            subject: message.id.uuidString,
            summary: statement,
            importance: 0.9,
            confidence: 1.0,
            tags: ["user_confirmed", appliesToFuture ? "future_preference" : "answer_feedback"],
            dedupeKey: appliesToFuture ? "user-preference-\(statement.lowercased().hashValue)" : nil
        )
        let candidates = appliesToFuture ? [
            IntelligenceMemoryCandidate(
                semanticKey: "user-preference-\(statement.lowercased().hashValue)",
                kind: .procedural,
                statement: statement,
                confidence: 1.0,
                sourceEventIDs: [eventID],
                tags: ["user_confirmed", "response_preference"]
            )
        ] : []
        let outcome = IntelligenceTaskOutcome(
            taskType: "conversation_response",
            route: "chat",
            model: selectedModel?.name ?? "unknown",
            success: true,
            userCorrected: true
        )
        let response = container.applicationRuntime.ingestIntelligence(
            IntelligenceIngestRequest(
                events: [event],
                memoryCandidates: candidates,
                outcomes: [outcome]
            )
        )
        return ChatLearningFeedbackDraft.didPersist(response)
    }

    private func updateFollowState(with proxy: ScrollViewProxy) {
        let latest = geometryUpdates.distance <= 36
        if followState.isAtLatest != latest { followState.isAtLatest = latest }
        if latest && !userScrolling && reengageFollowAtLatestOnDeceleration {
            reengageFollowAtLatestOnDeceleration = false
            followState.followsLatest = true
        }
        followMeasuredContent(with: proxy)
    }

    private func followMeasuredContent(with proxy: ScrollViewProxy) {
        guard followState.followsLatest, !userScrolling, !messages.isEmpty else { return }
        if #unavailable(iOS 18.0) {
            guard geometryUpdates.distance > 1 else { return }
        }
        var transaction = Transaction(animation: nil)
        transaction.disablesAnimations = true
        withTransaction(transaction) {
            scrollToLatest(with: proxy)
        }
    }

    private func scrollToLatest(with proxy: ScrollViewProxy) {
        guard !messages.isEmpty else { return }
        proxy.scrollTo(bottomAnchorID, anchor: .bottom)
    }

    private func cancelFollow() {
        followGeneration &+= 1
    }
}

enum ChatLearningFocus: String, CaseIterable, Identifiable {
    case concise
    case detailed
    case tone
    case context
    case correction

    var id: String { rawValue }

    var title: String {
        switch self {
        case .concise: return NSLocalizedString("chat.learning.focus.concise", value: fallbackTitle, comment: "Response correction focus")
        case .detailed: return NSLocalizedString("chat.learning.focus.detailed", value: fallbackTitle, comment: "Response correction focus")
        case .tone: return NSLocalizedString("chat.learning.focus.tone", value: fallbackTitle, comment: "Response correction focus")
        case .context: return NSLocalizedString("chat.learning.focus.context", value: fallbackTitle, comment: "Response correction focus")
        case .correction: return NSLocalizedString("chat.learning.focus.correction", value: fallbackTitle, comment: "Response correction focus")
        }
    }

    var statement: String {
        switch self {
        case .concise: return NSLocalizedString("chat.learning.statement.concise", value: fallbackStatement, comment: "Default learned preference")
        case .detailed: return NSLocalizedString("chat.learning.statement.detailed", value: fallbackStatement, comment: "Default learned preference")
        case .tone: return NSLocalizedString("chat.learning.statement.tone", value: fallbackStatement, comment: "Default learned preference")
        case .context: return NSLocalizedString("chat.learning.statement.context", value: fallbackStatement, comment: "Default learned preference")
        case .correction: return NSLocalizedString("chat.learning.statement.correction", value: fallbackStatement, comment: "Default learned preference")
        }
    }

    private var fallbackTitle: String {
        switch self {
        case .concise: return "More concise"
        case .detailed: return "More depth"
        case .tone: return "Adjust tone"
        case .context: return "Use more context"
        case .correction: return "Correct a fact"
        }
    }

    private var fallbackStatement: String {
        switch self {
        case .concise: return "Lead with the conclusion and keep future answers concise."
        case .detailed: return "Provide deeper analysis and the necessary supporting detail."
        case .tone: return "Adapt the tone of future answers to my communication preference."
        case .context: return "Use the available conversation and personal context more fully before answering."
        case .correction: return "Remember my correction when answering similar factual questions."
        }
    }
}

struct ChatLearningFeedbackDraft {
    var focus: ChatLearningFocus = .concise
    var note = ""
    var appliesToFuture = false
    private(set) var saveFailed = false

    var isDirty: Bool { focus != .concise || !note.isEmpty || appliesToFuture || saveFailed }

    var statement: String {
        let detail = note.trimmingCharacters(in: .whitespacesAndNewlines)
        return detail.isEmpty ? focus.statement : "\(focus.statement) \(detail)"
    }

    mutating func save(using persist: (String, Bool) -> Bool) -> Bool {
        let saved = persist(statement, appliesToFuture)
        saveFailed = !saved
        return saved
    }

    static func didPersist(_ response: [String: AgentCoreJSONValue]?) -> Bool {
        guard case .bool(true)? = response?["ok"] else { return false }
        return true
    }
}

private struct ChatLearningFeedbackSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    let message: ChatMessage
    let onSave: (String, Bool) -> Bool

    @State private var draft = ChatLearningFeedbackDraft()
    @State private var showDiscardConfirmation = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(NSLocalizedString("chat.learning.title", value: "Teach Nola to understand you", comment: "Learning sheet title"))
                            .font(.title3.weight(.semibold))
                        Text(NSLocalizedString("chat.learning.subtitle", value: "Save a correction in local personal intelligence records, linked to this answer. Saving does not regenerate the answer.", comment: "Learning sheet explanation"))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text(NSLocalizedString("chat.learning.preview", value: "This answer", comment: "Answer preview label"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text(message.content)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(3)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(12)
                            .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(ChatLearningFocus.allCases) { item in
                                Button {
                                    withAnimation(.easeOut(duration: 0.18)) { draft.focus = item }
                                } label: {
                                    Text(item.title)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(draft.focus == item ? DesignTokens.choiceSelectedForegroundColor : DesignTokens.contentColor)
                                        .padding(.horizontal, 14)
                                        .frame(minHeight: 44)
                                        .background(
                                            Capsule().fill(draft.focus == item ? DesignTokens.choiceSelectedFillColor : DesignTokens.choiceFillColor)
                                        )
                                        .overlay(
                                            Capsule().strokeBorder(
                                                draft.focus == item ? DesignTokens.choiceSelectedBorderColor(for: colorScheme) : DesignTokens.borderColor,
                                                lineWidth: 1
                                            )
                                        )
                                }
                                .buttonStyle(.nolaTactileControl)
                                .accessibilityAddTraits(draft.focus == item ? .isSelected : [])
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text(NSLocalizedString("chat.learning.note", value: "What should change?", comment: "Correction detail label"))
                            .font(.subheadline.weight(.semibold))
                        TextEditor(text: $draft.note)
                            .accessibilityLabel(NSLocalizedString("chat.learning.note", value: "What should change?", comment: "Correction detail label"))
                            .font(.body)
                            .frame(minHeight: 86)
                            .padding(8)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                            .overlay(alignment: .topLeading) {
                                if draft.note.isEmpty {
                                    Text(NSLocalizedString("chat.learning.note.placeholder", value: "Tell Nola exactly how this answer should improve", comment: "Correction detail placeholder"))
                                        .font(.body)
                                        .foregroundStyle(.tertiary)
                                        .padding(.horizontal, 13)
                                        .padding(.vertical, 16)
                                        .allowsHitTesting(false)
                                }
                            }
                    }

                    VStack(alignment: .leading, spacing: 4) {
                        Toggle(
                            NSLocalizedString("chat.learning.future", value: "Use in future answers", comment: "Persist correction toggle"),
                            isOn: $draft.appliesToFuture
                        )
                        .font(.body.weight(.medium))
                        Text(NSLocalizedString("chat.learning.future.detail", value: "When enabled, also save a lasting preference for future answers. When off, save only the correction record, not a lasting preference.", comment: "Persist correction explanation"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    .padding(.bottom, 12)

                    if draft.saveFailed {
                        Label(NSLocalizedString("chat.learning.save_failed", value: "Could not save the correction. Your draft is still here; try again.", comment: "Feedback save error"), systemImage: "exclamationmark.triangle")
                            .font(.callout)
                            .foregroundStyle(.red)
                            .accessibilityIdentifier("chat.learning.save_error")
                    }
                }
                .padding(20)
            }
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(NSLocalizedString("chat.learning.cancel", value: "Cancel", comment: "Cancel learning feedback")) {
                        if draft.isDirty { showDiscardConfirmation = true } else { dismiss() }
                    }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(NSLocalizedString("chat.learning.save", value: "Save correction", comment: "Save learning feedback")) {
                        if draft.save(using: onSave) { dismiss() }
                    }
                    .fontWeight(.semibold)
                }
            }
        }
        .interactiveDismissDisabled(draft.isDirty)
        .confirmationDialog(NSLocalizedString("common.discard_changes", value: "Discard Changes?", comment: "Discard changes title"), isPresented: $showDiscardConfirmation, titleVisibility: .visible) {
            Button(NSLocalizedString("common.discard", value: "Discard", comment: "Discard changes"), role: .destructive) { dismiss() }
            Button(L10n.cancel, role: .cancel) { }
        }
    }
}

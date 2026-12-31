// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit
import os
import Combine
import Observation

/// Prevents SwiftUI `LazyVStack` height re-estimation from leaving `UIScrollView.contentOffset.y`
/// stranded in blank space below `maxOffsetY` when not actively dragged or rubber-banding.
/// While `follows` is set, it also moves the view with content that grows at the end.
struct ChatScrollViewOvershootClamp: UIViewRepresentable {
    var follows = false

    func makeUIView(context: Context) -> ClampProbeView { ClampProbeView() }
    func updateUIView(_ uiView: ClampProbeView, context: Context) {
        uiView.attachIfNeeded()
        if uiView.follows != follows { uiView.follows = follows }
    }
    static func dismantleUIView(_ uiView: ClampProbeView, coordinator: ()) { uiView.follows = false }

    final class ClampProbeView: UIView {
        private weak var observedScrollView: UIScrollView?
        private var observations: [NSKeyValueObservation] = []
        private var clampScheduled = false
        private var glideLink: CADisplayLink?
        var follows = false { didSet { if follows { startGlide() } else { endGlide() } } }

        override init(frame: CGRect) {
            super.init(frame: frame)
            isUserInteractionEnabled = false
            isHidden = true
            isAccessibilityElement = false
        }

        @available(*, unavailable)
        required init?(coder: NSCoder) { fatalError() }

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window == nil {
                endGlide()
                observations.removeAll()
                observedScrollView = nil
            } else {
                attachIfNeeded()
            }
        }

        private static func findScrollView(in root: UIView) -> UIScrollView? {
            if let scroll = root as? UIScrollView, !(scroll is UITextView) { return scroll }
            for child in root.subviews {
                if let found = findScrollView(in: child) { return found }
            }
            return nil
        }

        func attachIfNeeded() {
            guard window != nil else { return }
            var cursor = superview
            var found: UIScrollView?
            while let view = cursor {
                if let scroll = view as? UIScrollView, !(scroll is UITextView) {
                    found = scroll
                    break
                }
                cursor = view.superview
            }
            if found == nil, let parent = superview?.superview ?? superview {
                found = Self.findScrollView(in: parent)
            }
            guard let scrollView = found else { return }
            guard observedScrollView !== scrollView else { return }
            observations.removeAll()
            observedScrollView = scrollView
            // Only clamp when `contentSize.height` shrinks (LazyVStack actual height reconciliation
            // collapsing below an existing offset). Never interfere while contentSize is growing
            // during initial `.defaultScrollAnchor(.bottom)` layout.
            observations = [
                scrollView.observe(\.contentSize, options: [.old, .new]) { [weak self] _, change in
                    let shrank = change.oldValue.flatMap { old in
                        change.newValue.map { $0.height > 0 && $0.height < old.height - 0.5 }
                    } ?? false
                    MainActor.assumeIsolated {
                        if shrank { self?.scheduleClampCheck() }
                        self?.startGlide()
                    }
                },
                scrollView.observe(\.bounds, options: [.new]) { [weak self] _, _ in
                    MainActor.assumeIsolated {
                        self?.scheduleClampCheck()
                        self?.startGlide()
                    }
                },
                scrollView.observe(\.adjustedContentInset, options: [.new]) { [weak self] _, _ in
                    MainActor.assumeIsolated {
                        self?.scheduleClampCheck()
                        self?.startGlide()
                    }
                }
            ]
            scheduleClampCheck()
            startGlide()
        }

        /// How far the end of the content is below the visible area. Nothing while a finger moves the view.
        private var distanceToEnd: CGFloat {
            guard let sv = observedScrollView, sv.window != nil,
                  !sv.isTracking, !sv.isDragging, !sv.isDecelerating,
                  sv.bounds.height > 0, sv.contentSize.height > 0 else { return 0 }
            let inset = sv.adjustedContentInset
            return max(-inset.top, sv.contentSize.height + inset.bottom - sv.bounds.height) - sv.contentOffset.y
        }

        private func startGlide() {
            guard follows, glideLink == nil, distanceToEnd > 0.5 else { return }
            let link = CADisplayLink(target: ChatFollowFrameTarget(self), selector: #selector(ChatFollowFrameTarget.frame(_:)))
            link.add(to: .main, forMode: .common)
            glideLink = link
        }

        private func endGlide() {
            glideLink?.invalidate()
            glideLink = nil
        }

        fileprivate func glide(for elapsed: TimeInterval) {
            let gap = distanceToEnd
            guard follows, gap > 0.5, let sv = observedScrollView else { endGlide(); return }
            sv.contentOffset.y += gap < sv.bounds.height ? AppleFollowGlide.step(gap, elapsed: elapsed) : gap
        }

        private func scheduleClampCheck() {
            guard let sv = observedScrollView,
                  !sv.isTracking, !sv.isDragging, !sv.isDecelerating,
                  sv.bounds.height > 0, sv.contentSize.height > 0 else { return }
            let inset = sv.adjustedContentInset
            let maxOffsetY = max(-inset.top, sv.contentSize.height + inset.bottom - sv.bounds.height)
            guard sv.contentOffset.y > maxOffsetY + 1.5, !clampScheduled else { return }
            clampScheduled = true
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.clampScheduled = false
                guard let sv = self.observedScrollView,
                      sv.window != nil,
                      !sv.isTracking, !sv.isDragging, !sv.isDecelerating,
                      sv.bounds.height > 0, sv.contentSize.height > 0 else { return }
                let inset = sv.adjustedContentInset
                let maxOffsetY = max(-inset.top, sv.contentSize.height + inset.bottom - sv.bounds.height)
                if sv.contentOffset.y > maxOffsetY + 1.0 {
                    sv.setContentOffset(CGPoint(x: sv.contentOffset.x, y: maxOffsetY), animated: false)
                }
            }
        }
    }
}

/// A display link keeps its target alive. This one lets the view go.
private final class ChatFollowFrameTarget: NSObject {
    private weak var view: ChatScrollViewOvershootClamp.ClampProbeView?
    private var previous: CFTimeInterval?
    init(_ view: ChatScrollViewOvershootClamp.ClampProbeView) { self.view = view }

    @objc func frame(_ link: CADisplayLink) {
        guard let view else { link.invalidate(); return }
        let elapsed = previous.map { link.timestamp - $0 } ?? link.duration
        previous = link.timestamp
        view.glide(for: elapsed)
    }
}

private extension View {
    @ViewBuilder
    func initialChatOffset(enabled: Bool = true) -> some View {
        if #available(iOS 18.0, *) {
            defaultScrollAnchor(enabled ? .bottom : .top, for: .initialOffset)
        } else { self }
    }
}

private let transcriptRowSpacing: CGFloat = 20

private struct ChatTranscriptStack<Content: View>: View {
    let compact: Bool
    @ViewBuilder let content: () -> Content

    var body: some View {
        if compact {
            VStack(alignment: .leading, spacing: transcriptRowSpacing, content: content).scrollTargetLayout()
        } else {
            LazyVStack(alignment: .leading, spacing: transcriptRowSpacing, content: content).scrollTargetLayout()
        }
    }
}

// Keep a single, reachable scroll target in long lazy transcripts. When Core
// resolves a request the controls leave immediately. Only their measured
// space is needed while the rest of the transcript moves back into place.
private struct ChatTimelineEnd: View {
    let request: HostAgentPermissionRequest?
    let onDecision: (String, HostAgentPermissionDecision) -> Void
    @State private var reviewHeight: CGFloat = 0

    var body: some View {
        VStack(spacing: 0) {
            ReasoningReveal(expanded: request != nil) {
                if let request {
                    HostPermissionDecisionCard(request: request, onPermissionDecision: onDecision)
                        .id(request.id)
                        .padding(.bottom, transcriptRowSpacing)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                            if height.isFinite && height > 0 { reviewHeight = height }
                        }
                } else {
                    Color.clear.frame(height: reviewHeight)
                }
            }
            Color.clear.frame(height: 8)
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
                default: break
                }
            }
        } else {
            content.simultaneousGesture(DragGesture(minimumDistance: 4).onChanged { _ in began() }.onEnded { _ in ended() })
        }
    }
}

private nonisolated struct ChatTimelineMessageIdentity: Hashable, Sendable {
    let conversationID: UUID?
    let messageID: UUID
}

private struct ChatTimelineIndex: Equatable {
    let conversationID: UUID?
    let ids: [UUID]
}

// A lazy stack must be able to resolve offscreen targets from ForEach itself,
// before SwiftUI instantiates the bubble that will render the message.
private struct ChatTimelineRow: Identifiable {
    let id: ChatTimelineMessageIdentity
    let index: Int
}

enum ChatTimelineFollowPolicy {
    static func acceptsAsyncResult(startedConversationID: UUID?, currentConversationID: UUID?, isCancelled: Bool) -> Bool {
        !isCancelled && startedConversationID == currentConversationID
    }
}

enum ChatTimelineMessageMotionPolicy {
    static func appendedIDs(previousConversationID: UUID?, conversationID: UUID?, previous: [UUID]?, current: [UUID]) -> Set<UUID> {
        guard previousConversationID == conversationID, let previous, current.count > previous.count,
              current.prefix(previous.count).elementsEqual(previous) else { return [] }
        return Set(current.dropFirst(previous.count))
    }

    static func containsAppendedUserMessage(previousConversationID: UUID?, conversationID: UUID?, previous: [UUID]?, current: [ChatMessage]) -> Bool {
        let appended = appendedIDs(previousConversationID: previousConversationID, conversationID: conversationID, previous: previous, current: current.map(\.id))
        return !appended.isEmpty && current.contains { appended.contains($0.id) && $0.role == .user }
    }
}

enum ChatCompactionSourceNavigator {
    static func belongsToSnapshot(_ window: IOSConversationProjectionWindowV1, revision: UInt64, eventSequence: UInt64) -> Bool {
        window.projection.revision == revision && window.eventSequence == eventSequence
    }

    static func accepts(_ request: IOSCompactionSourceRequest, conversationID: UUID?, messages: [ChatMessage]) -> Bool {
        guard request.conversationID == conversationID, !request.sourceItemIDs.isEmpty else { return false }
        return messages.contains { message in
            message.canonicalParts.contains { part in
                guard case let .compaction(partID, _, _, sourceItemIDs, sourceFingerprint, _, _) = part else { return false }
                return partID == request.compactionPartID && sourceItemIDs == request.sourceItemIDs && sourceFingerprint == request.sourceFingerprint
            }
        }
    }

    static func targetMessageID(sourceItemIDs: [String], messages: [ChatMessage]) -> UUID? {
        let sourceIDs = Set(sourceItemIDs)
        return messages.first { message in
            if let canonicalMessageID = message.metadata["nola.canonicalMessageID"], sourceIDs.contains(canonicalMessageID) { return true }
            return message.canonicalParts.contains { sourceIDs.contains($0.partID) }
        }?.id
    }

    static func mergingOlder(_ older: [ChatMessage], into loaded: [ChatMessage]) -> [ChatMessage] {
        mergingFetchedOlderPages([older], into: loaded)
    }

    static func mergingFetchedOlderPages(_ pagesNewestToOldest: [[ChatMessage]], into loaded: [ChatMessage]) -> [ChatMessage] {
        var seen = Set<String>()
        return (pagesNewestToOldest.reversed().flatMap { $0 } + loaded).filter { message in
            seen.insert(message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString).inserted
        }
    }

    static func canContinue(previousCursor: Int64, nextCursor: Int64?, hasMore: Bool) -> Bool {
        guard hasMore, let nextCursor else { return false }
        return nextCursor < previousCursor
    }
}

enum ChatCompactionSourceLookupResult: Equatable {
    case found(UUID)
    case exhausted
    case failed
}

@MainActor
final class ChatTimelineGeometryUpdates: ObservableObject {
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
        schedule(apply)
    }

    func schedule(_ apply: @escaping () -> Void) {
        pending = apply
        guard !scheduled else { return }
        scheduled = true
        let token = generation
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(32)) { [weak self] in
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

@MainActor @Observable
private final class ChatTimelineFollowButtonState {
    var followsLatest = true
    var isAtLatest = true
}

/// Moves the transcript with a reply that is arriving, and for a moment after it for the sources
/// and actions below. Only this view depends on the follow state, not the rows.
private struct ChatTimelineFollower: View {
    let state: ChatTimelineFollowButtonState
    let isLive: Bool
    @State private var moves = false

    var body: some View {
        ChatScrollViewOvershootClamp(follows: moves && state.followsLatest)
            .task(id: isLive) {
                if isLive { moves = true; return }
                guard moves else { return }
                try? await Task.sleep(for: .milliseconds(500))
                if !Task.isCancelled { moves = false }
            }
    }
}

private struct ChatLatestMessageFloatingButton: View {
    @Environment(\.colorScheme) private var colorScheme
    let state: ChatTimelineFollowButtonState
    let hasMessages: Bool
    let onTap: () -> Void

    private var isVisible: Bool { !state.followsLatest && !state.isAtLatest && hasMessages }

    var body: some View {
        Group {
            if isVisible {
                Button(action: onTap) {
                    Image(systemName: "arrow.down")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(width: 36, height: 36)
                        .background(DesignTokens.elevatedColor, in: Circle())
                        .overlay(Circle().strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .padding(.trailing, 14)
                .padding(.bottom, 8)
                .accessibilityLabel(NSLocalizedString("chat.scroll.latest", value: "Jump to latest message", comment: "Jump to latest chat message"))
                .accessibilityIdentifier("chat.scroll.latest")
                .transition(.opacity.combined(with: .scale(scale: 0.88)))
            }
        }
        .animation(.spring(response: 0.28, dampingFraction: 0.84), value: isVisible)
    }
}

private struct ChatContentGeometryObserver: ViewModifier {
    let onLegacyBottomChange: (CGFloat) -> Void
    let onHeightChange: () -> Void

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            // Lazy row estimates change several times during initial positioning.
            // Observe the laid-out stack independently of scroll offset changes.
            content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { _ in onHeightChange() }
        } else {
            content.onGeometryChange(for: CGFloat.self) { $0.frame(in: .named("chat-timeline-viewport")).maxY } action: { onLegacyBottomChange($0) }
        }
    }
}

private struct ChatScrollViewportObserver: ViewModifier {
    let onLegacyHeightChange: (CGFloat) -> Void
    let onIsAtBottomChange: (Bool) -> Void
    let onViewportHeightChange: (CGFloat) -> Void
    let onContentMetricsChange: () -> Void

    @ViewBuilder func body(content: Content) -> some View {
        if #available(iOS 18.0, *) {
            content
                .onScrollGeometryChange(for: Bool.self) {
                    let remaining = $0.contentSize.height - $0.visibleRect.maxY
                    return remaining >= -48 && remaining <= 36
                } action: { _, isAtBottom in
                    onIsAtBottomChange(isAtBottom)
                }
                .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                    onViewportHeightChange(height)
                    onContentMetricsChange()
                }
        } else {
            content.onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                onViewportHeightChange(height)
                onLegacyHeightChange(height)
            }
        }
    }
}

@MainActor
final class ChatReadingPositions {
    struct Bookmark { var visibleID: UUID?; var followsLatest: Bool }
    var conversations: [UUID: Bookmark] = [:]
}

struct ChatMessageTimeline: View {
    @EnvironmentObject var container: ServiceContainer
    private let bottomAnchorID = "chat.timeline.end"
    @StateObject private var geometryUpdates = ChatTimelineGeometryUpdates()
    @State private var followState = ChatTimelineFollowButtonState()
    @State private var replyHold = AppleReplyHold()
    @State private var restoredReadingPosition = false
    @State private var learningMessage: ChatMessage?
    @State private var followGeneration: UInt64 = 0
    @State private var userScrolling = false
    @State private var reengageFollowAtLatestOnDeceleration = false
    @State private var viewportHeight: CGFloat = 0
    @State private var sourceLookupMessage: String?
    @State private var sourceLookupInProgress = false
    @State private var sourceLookupTask: Task<Void, Never>?
    @State private var sourceLookupID: UUID?
    @State private var knownMessageIDs: [UUID]?
    @State private var knownMessageConversationID: UUID?
    @State private var revealedConversationID: UUID?
    @State private var revealTask: Task<Void, Never>?
    @State private var initialFollowSettleUntil: TimeInterval = 0

    private var shouldAutoFollowLayoutChanges: Bool {
        activeAssistantMessageID != nil
            || ownerIsRunning
            || pendingHostPermissionRequest != nil
            || (!userScrolling && followState.followsLatest && ProcessInfo.processInfo.systemUptime < initialFollowSettleUntil)
    }

    private var isCompactTranscript: Bool {
        messages.count <= 12 && !hasEarlierHistory
    }

    private var isPresentationReady: Bool {
        if isHydrating { return false }
        guard let conversationID else { return true }
        if messages.isEmpty || revealedConversationID == conversationID { return true }
        // Eager short transcripts (`VStack`) lay out completely in frame 0 with `.bottom` initial offset.
        // Virtualized `LazyVStack` transcripts position via `ScrollViewProxy` before revealing so iOS 26+/27
        // never leaves bottom rows unmaterialized or flashes an intermediate top-to-bottom jump.
        if #available(iOS 18.0, *), isCompactTranscript, revealedConversationID == nil, initialRestoredBookmarkID == nil {
            return true
        }
        return false
    }

    let conversationID: UUID?
    let messages: [ChatMessage]
    var isHydrating: Bool = false
    let activeAssistantMessageID: UUID?
    var modelRetry: String? = nil
    let modelChoices: ChatModelChoices
    let modelNotice: String?
    private var selectedModel: ModelInfo? { modelChoices.selectedModel }
    let hybridDeviceToolsEnabled: Bool
    let hostConnectionPhase: ChatHostConnectionPhase
    let pendingHostPermissionRequest: HostAgentPermissionRequest?
    var hasPendingUserQuestion = false
    let onLoadCompactionSource: (IOSCompactionSourceRequest) async -> ChatCompactionSourceLookupResult
    let onSuggestion: (String) -> Void
    let onPrimaryAction: () -> Void
    var onOpenHost: (() -> Void)? = nil
    var loadingModels = false
    var modelCatalogFailed = false
    let onHostPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    var readingPositions: ChatReadingPositions? = nil
    var ownerIsRunning: Bool = false
    var hasEarlierHistory = false
    var onLoadEarlier: () async throws -> Bool = { false }
    @State private var prependAnchor: ChatTimelineMessageIdentity?
    @State private var earlierControlVisible = false
    @State private var earlierTask: Task<Void, Never>?
    @State private var messageEditorSource: IOSMessageEditorSource?
    var onEditAndResend: ((AppleMessageEditSubmission) async throws -> Void)? = nil
    var onRetryAssistantMessage: ((ChatMessage) -> Void)? = nil
    var onQuoteMessage: ((String) -> Void)? = nil
    var scrollToMessageID: Binding<UUID?> = .constant(nil)
    var scrollToPermissionID: Binding<String?> = .constant(nil)
    var botIdentity: AppleBotReplyIdentity? = nil
    var readOnlyHistoryOwner: String? = nil
    var surfaceInteractionsEnabled: Bool = true
    var awaitingApprovalOverride: Bool = false
    var showsWaitingDot: Bool = false
    var emptyHistoryPlaceholder: String? = nil
    var viewportAccessibilityIdentifier: String = "chat.timeline.viewport"

    var body: some View {
        ZStack {
            // SwiftUI applies the initial bottom anchor once, at mount. A
            // loading placeholder would consume it before the first page
            // exists, leaving a cold conversation at the oldest loaded row.
            if isHydrating {
                Color.clear
            } else {
                transcript
                    .opacity(isPresentationReady ? 1 : 0)
                    .allowsHitTesting(isPresentationReady)
                    .accessibilityHidden(!isPresentationReady)
            }
            if !isPresentationReady {
                // Use the same delayed, text-sized pulse as a waiting reply.
                // Its task is cancelled automatically if the read finishes first.
                IOSReplyWaitingDot(label: Text("notification.loading"))
                    .accessibilityIdentifier("chat.timeline.loading")
                    .transition(.opacity)
                    .allowsHitTesting(false)
            }
        }
        .animation(DesignTokens.disclosureAnimation, value: isPresentationReady)
        .sheet(item: $messageEditorSource) { source in
            IOSMessageEditSheet(conversationID: source.conversationID, message: source.message, sourceRevision: source.sourceRevision, ownerIsRunning: ownerIsRunning, submit: onEditAndResend)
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
            isPresented: Binding(get: { sourceLookupMessage != nil }, set: { if !$0 { sourceLookupMessage = nil } })
        ) {
            Button(L10n.ok, role: .cancel) { sourceLookupMessage = nil }
        } message: {
            Text(sourceLookupMessage ?? "")
        }
    }

    private var transcript: some View {
        let timeline = ChatTimelineIndex(conversationID: conversationID, ids: messages.map(\.id))
        return ScrollViewReader { proxy in
            ScrollView {
                timelineContent(for: timeline, with: proxy)
                    .containerRelativeFrame(.horizontal, alignment: .leading)
                    .modifier(ChatContentGeometryObserver(
                        onLegacyBottomChange: { bottom in
                            geometryUpdates.submit(bottom: bottom) { updateFollowState(with: proxy) }
                        },
                        onHeightChange: {
                            if shouldAutoFollowLayoutChanges {
                                scheduleMeasuredFollow(with: proxy)
                            }
                        }
                    ))
            }
            .initialChatOffset(enabled: isCompactTranscript && initialRestoredBookmarkID == nil)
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
            .clipped()
            .background(ChatTimelineFollower(
                state: followState,
                isLive: (activeAssistantMessageID != nil || ownerIsRunning) && pendingHostPermissionRequest == nil
            ).frame(width: 0, height: 0))
            .accessibilityIdentifier(viewportAccessibilityIdentifier)
            .scrollDismissesKeyboard(.interactively)
            .coordinateSpace(name: "chat-timeline-viewport")
            .onChange(of: timeline, initial: true) { _, new in
                if knownMessageConversationID != new.conversationID {
                    switchConversation(from: knownMessageConversationID)
                }
                handleMessageIDsChange(new.ids, with: proxy)
            }
            .modifier(ChatScrollViewportObserver(
                onLegacyHeightChange: { height in geometryUpdates.submit(height: height) { updateFollowState(with: proxy) } },
                onIsAtBottomChange: { isAtBottom in
                    if followState.isAtLatest != isAtBottom { followState.isAtLatest = isAtBottom }
                    geometryUpdates.distance = isAtBottom ? 0 : 100
                    // If the user scrolled down and reached the bottom, unconditionally re-engage
                    // live follow so slow tail output keeps flowing into view without manual swipes.
                    if isAtBottom && !userScrolling && reengageFollowAtLatestOnDeceleration {
                        reengageFollowAtLatestOnDeceleration = false
                        followState.followsLatest = true
                    }
                },
                onViewportHeightChange: { height in
                    guard height.isFinite && height > 0 else { return }
                    let shrank = viewportHeight > 0 && height < viewportHeight - 8
                    if abs(viewportHeight - height) > 0.5 {
                        viewportHeight = height
                    }
                    if shrank || shouldAutoFollowLayoutChanges {
                        scheduleMeasuredFollow(with: proxy)
                    }
                },
                onContentMetricsChange: {
                    if shouldAutoFollowLayoutChanges {
                        scheduleMeasuredFollow(with: proxy)
                    }
                }
            ))
            .modifier(ChatUserScrollObserver(began: {
                initialFollowSettleUntil = 0
                reengageFollowAtLatestOnDeceleration = false
                userScrolling = true
                followState.followsLatest = false
                cancelFollow()
            }, ended: {
                if userScrolling {
                    userScrolling = false
                    if followState.isAtLatest {
                        reengageFollowAtLatestOnDeceleration = false
                        followState.followsLatest = true
                        followMeasuredContent(with: proxy)
                    } else {
                        followState.followsLatest = false
                        if earlierControlVisible && hasEarlierHistory {
                            triggerLoadEarlier(cancelFollowFirst: false)
                        } else {
                            reengageFollowAtLatestOnDeceleration = true
                        }
                    }
                }
            }))
            .onChange(of: scrollToPermissionID.wrappedValue) { _, id in
                guard let id else { return }
                scrollToPermissionID.wrappedValue = nil
                guard pendingHostPermissionRequest?.id == id else { return }
                cancelFollow()
                userScrolling = false
                reengageFollowAtLatestOnDeceleration = false
                followState.followsLatest = true
                withAnimation(DesignTokens.responsiveAnimation) {
                    scrollToLatest(with: proxy)
                }
            }
            .onChange(of: scrollToMessageID.wrappedValue) { _, targetID in
                guard let targetID else { return }
                scrollToCompactionSource(targetID, with: proxy)
                scrollToMessageID.wrappedValue = nil
            }
            .onReceive(NotificationCenter.default.publisher(for: .chatCompactionSourceRequested)) { notification in
                handleCompactionSourceNotification(notification, with: proxy)
            }
            .onAppear {
                IOSOpeningHistory.log.debug("Transcript mounted")
                scheduleRevealIfNeeded()
            }
            .onChange(of: activeAssistantMessageID) { _, nextID in
                if nextID == nil && !ownerIsRunning {
                    // Cancel any 32ms-delayed streaming follow task as soon as streaming ends
                    // so late layout adjustments never fight user touch scrolling.
                    initialFollowSettleUntil = 0
                    geometryUpdates.cancel()
                    cancelFollow()
                }
            }
            .onChange(of: ownerIsRunning) { _, running in
                if !running && activeAssistantMessageID == nil {
                    initialFollowSettleUntil = 0
                    geometryUpdates.cancel()
                    cancelFollow()
                }
            }
            .overlay(alignment: .bottomTrailing) {
                ChatLatestMessageFloatingButton(state: followState, hasMessages: !messages.isEmpty && pendingHostPermissionRequest == nil) {
                    NolaHaptics.selection()
                    cancelFollow()
                    userScrolling = false
                    followState.followsLatest = true
                    followState.isAtLatest = true
                    withAnimation(DesignTokens.responsiveAnimation) {
                        scrollToLatest(with: proxy)
                    }
                }
            }
            .onDisappear {
                if let conversationID, restoredReadingPosition {
                    readingPositions?.conversations[conversationID] = .init(visibleID: geometryUpdates.visibleMessageID, followsLatest: followState.followsLatest)
                }
                resetTransientTasks()
            }
        }
    }

    private func switchConversation(from oldID: UUID?) {
        if let oldID, restoredReadingPosition {
            readingPositions?.conversations[oldID] = .init(visibleID: geometryUpdates.visibleMessageID, followsLatest: followState.followsLatest)
        }
        knownMessageIDs = nil
        knownMessageConversationID = conversationID
        resetTransientTasks()
        sourceLookupMessage = nil
        userScrolling = false
        reengageFollowAtLatestOnDeceleration = false
        geometryUpdates.visibleMessageID = nil
        restoredReadingPosition = false
        followState.followsLatest = conversationID.flatMap { readingPositions?.conversations[$0]?.followsLatest } ?? true
    }

    private func resetTransientTasks() {
        geometryUpdates.cancel()
        earlierTask?.cancel(); earlierTask = nil
        sourceLookupTask?.cancel(); sourceLookupTask = nil
        revealTask?.cancel(); revealTask = nil
        sourceLookupID = nil
        sourceLookupInProgress = false
        cancelFollow()
    }

    private func scheduleRevealIfNeeded() {
        revealTask?.cancel()
        revealTask = nil
        guard !isHydrating, let targetID = conversationID else { return }
        if messages.isEmpty {
            revealedConversationID = targetID
            return
        }
        if revealedConversationID == targetID { return }
        if #available(iOS 18.0, *), isCompactTranscript, initialRestoredBookmarkID == nil {
            revealedConversationID = targetID
            return
        }
        revealTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(90))
            guard !Task.isCancelled, conversationID == targetID, !isHydrating else { return }
            revealedConversationID = targetID
            Logger.shared.log(.debug, "ChatTimeline", "Timeline revealed", metadata: [
                "conversationId": targetID.uuidString, "count": String(messages.count),
                "phase": followState.followsLatest ? "latest" : "reading"
            ])
        }
    }

    private func handleMessageIDsChange(_ ids: [UUID], with proxy: ScrollViewProxy) {
        let appendedUserMessage = ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
            previousConversationID: knownMessageConversationID, conversationID: conversationID, previous: knownMessageIDs, current: messages
        )
        knownMessageIDs = ids
        knownMessageConversationID = conversationID
        if !ids.isEmpty { scheduleRevealIfNeeded() }
        if appendedUserMessage {
            replyHold.expectReply()
            reengageFollowAtLatestOnDeceleration = false
            userScrolling = false
            followState.followsLatest = true
            cancelFollow()
            let generation = followGeneration
            // A reader at the end glides on to the new question with `ChatTimelineFollower`.
            // From elsewhere the view goes there at once, and so it does if the glide did not arrive.
            let glides = followState.isAtLatest && activeAssistantMessageID != nil
            DispatchQueue.main.asyncAfter(deadline: .now() + (glides ? 0.6 : 0)) {
                guard generation == followGeneration, followState.followsLatest, !userScrolling,
                      !glides || !followState.isAtLatest else { return }
                scrollToLatest(with: proxy)
            }
        }
        guard !ids.isEmpty, !restoredReadingPosition else { return }
        restoredReadingPosition = true
        if !appendedUserMessage, let conversationID,
           let bookmark = readingPositions?.conversations[conversationID],
           !bookmark.followsLatest, let id = bookmark.visibleID, ids.contains(id) {
            initialFollowSettleUntil = 0
            followState.followsLatest = false
            cancelFollow()
            let target = ChatTimelineMessageIdentity(conversationID: conversationID, messageID: id)
            let generation = followGeneration
            proxy.scrollTo(target, anchor: .top)
            DispatchQueue.main.async {
                guard generation == followGeneration, !followState.followsLatest, !userScrolling else { return }
                var transaction = Transaction(animation: nil)
                transaction.disablesAnimations = true
                withTransaction(transaction) { proxy.scrollTo(target, anchor: .top) }
            }
        } else {
            initialFollowSettleUntil = ProcessInfo.processInfo.systemUptime + 0.38
            followState.followsLatest = true
            let generation = followGeneration
            let lastRow = messages.last.map { ChatTimelineMessageIdentity(conversationID: conversationID, messageID: $0.id) }
            var transaction = Transaction(animation: nil)
            transaction.disablesAnimations = true
            withTransaction(transaction) {
                if let lastRow, pendingHostPermissionRequest == nil {
                    proxy.scrollTo(lastRow, anchor: .bottom)
                }
                scrollToLatest(with: proxy)
            }
            DispatchQueue.main.async {
                guard generation == followGeneration, followState.followsLatest, !userScrolling else { return }
                var transaction = Transaction(animation: nil)
                transaction.disablesAnimations = true
                withTransaction(transaction) {
                    if let lastRow, pendingHostPermissionRequest == nil {
                        proxy.scrollTo(lastRow, anchor: .bottom)
                    }
                    scrollToLatest(with: proxy)
                }
            }
        }
    }

    private func handleCompactionSourceNotification(_ notification: Notification, with proxy: ScrollViewProxy) {
        guard let request = notification.object as? IOSCompactionSourceRequest,
              ChatCompactionSourceNavigator.accepts(request, conversationID: conversationID, messages: messages),
              !sourceLookupInProgress else { return }
        if let messageID = ChatCompactionSourceNavigator.targetMessageID(sourceItemIDs: request.sourceItemIDs, messages: messages) {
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
                    sourceLookupInProgress = false; sourceLookupTask = nil; sourceLookupID = nil
                }
            }
            let result = await onLoadCompactionSource(request)
            guard sourceLookupID == lookupID,
                  ChatTimelineFollowPolicy.acceptsAsyncResult(startedConversationID: startedConversationID, currentConversationID: conversationID, isCancelled: Task.isCancelled),
                  followGeneration == navigationGeneration else { return }
            switch result {
            case .found(let messageID):
                await Task.yield()
                guard !Task.isCancelled, followGeneration == navigationGeneration else { return }
                scrollToCompactionSource(messageID, with: proxy)
            case .exhausted:
                sourceLookupMessage = NSLocalizedString("chat.compaction.source_unavailable", value: "The original context is no longer available in this conversation.", comment: "Shown after all history pages were searched for compacted source content")
            case .failed:
                sourceLookupMessage = NSLocalizedString("chat.compaction.source_load_failed", value: "Original context could not be loaded.", comment: "Shown when loading compacted source history fails")
            }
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

    private func triggerLoadEarlier(cancelFollowFirst: Bool) {
        guard hasEarlierHistory, earlierTask == nil, !ownerIsRunning, !sourceLookupInProgress,
              let anchor = messages.first?.id else { return }
        if cancelFollowFirst {
            cancelFollow()
            followState.followsLatest = false
        }
        let generation = followGeneration
        earlierTask = Task { @MainActor in
            defer { if !Task.isCancelled { earlierTask = nil } }
            do {
                guard try await onLoadEarlier(), !Task.isCancelled, generation == followGeneration else { return }
                prependAnchor = ChatTimelineMessageIdentity(conversationID: conversationID, messageID: anchor)
            } catch {
                if !Task.isCancelled { sourceLookupMessage = String(localized: "chat.history.load_failed") }
            }
        }
    }

    @ViewBuilder
    private func timelineContent(for timeline: ChatTimelineIndex, with proxy: ScrollViewProxy) -> some View {
        let enteringIDs = activeAssistantMessageID == nil ? Set<UUID>() : ChatTimelineMessageMotionPolicy.appendedIDs(
            previousConversationID: knownMessageConversationID, conversationID: conversationID, previous: knownMessageIDs, current: timeline.ids
        )
        if messages.isEmpty {
            if let emptyHistoryPlaceholder {
                VStack {
                    Spacer(minLength: 0)
                    if showsWaitingDot {
                        IOSReplyWaitingDot()
                    } else if !ownerIsRunning {
                        Text(verbatim: emptyHistoryPlaceholder)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .center)
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity)
                .containerRelativeFrame(.vertical)
            } else {
                ZStack {
                    Color.clear.containerRelativeFrame(.vertical)
                    ChatEmptyStateCard(
                        modelChoices: modelChoices, modelNotice: modelNotice,
                        hybridDeviceToolsEnabled: hybridDeviceToolsEnabled,
                        hostConnectionPhase: hostConnectionPhase,
                        onSuggestion: onSuggestion, onPrimaryAction: onPrimaryAction,
                        onOpenHost: onOpenHost, loadingModels: loadingModels, modelCatalogFailed: modelCatalogFailed
                    )
                }
                .transition(.opacity.combined(with: .scale(scale: 0.98)))
            }
        } else {
            let resolvedHostPinnedSHA256 = ChatManager.hostPinnedSHA256(for: selectedModel)
                ?? container.chatManager.cachedHostPinnedSHA256(for: conversationID)
            VStack(alignment: .leading, spacing: 20) {
                if hasEarlierHistory {
                    Button { triggerLoadEarlier(cancelFollowFirst: true) } label: {
                        HStack(spacing: 8) {
                            if earlierTask != nil { ProgressView().controlSize(.small) }
                            Text("chat.history.loadEarlier").font(.subheadline)
                        }
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .disabled(earlierTask != nil || ownerIsRunning || sourceLookupInProgress)
                    .accessibilityIdentifier("chat.history.loadEarlier")
                    // The header lives outside the lazy stack. Its appearance alone says
                    // nothing about whether the reader actually scrolled to earlier history.
                    .onGeometryChange(for: Bool.self) { geometry in
                        let frame = geometry.frame(in: .named("chat-timeline-viewport"))
                        return frame.maxY >= 0 && frame.minY <= 80
                    } action: { visible in
                        earlierControlVisible = visible
                        if #unavailable(iOS 18.0), visible, !userScrolling, reengageFollowAtLatestOnDeceleration {
                            triggerLoadEarlier(cancelFollowFirst: false)
                        }
                    }
                    .onDisappear { earlierControlVisible = false }
                }
                let firstNonEmptyUserIndex = messages.firstIndex {
                    $0.role == .user && !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                }
                let interactionOwner = activeAssistantMessageID ?? messages.last?.id
                let rows = timeline.ids.indices.lazy.map { index in
                    ChatTimelineRow(id: .init(conversationID: timeline.conversationID, messageID: timeline.ids[index]), index: index)
                }
                ChatTranscriptStack(compact: messages.count <= 12 && !hasEarlierHistory) {
                    ForEach(rows) { row in
                        let index = row.index
                        let message = messages[index]
                        let isLatestAssistant = (messages.last?.id == message.id) && message.role == .assistant
                        let isActiveAssistant = message.role == .assistant && (activeAssistantMessageID == message.id || message.isCanonicalLive)
                        let ownsInteraction = message.role == .assistant && message.id == interactionOwner
                        let canRetryAssistant = message.role == .assistant && onRetryAssistantMessage != nil && (firstNonEmptyUserIndex.map { index > $0 } ?? false)
                        VStack(alignment: .leading, spacing: 2) {
                            ChatBubble(
                                conversationID: readOnlyHistoryOwner == nil ? conversationID : nil, message: message,
                                isLatestAssistant: isLatestAssistant, isStreaming: isActiveAssistant,
                                modelRetry: isActiveAssistant ? modelRetry : nil,
                                hasPendingUserQuestion: ownsInteraction && hasPendingUserQuestion,
                                awaitingApproval: ownsInteraction && (pendingHostPermissionRequest != nil || awaitingApprovalOverride),
                                ownerIsRunning: ownerIsRunning,
                                surfaceInteractionsEnabled: surfaceInteractionsEnabled,
                                readOnlyHistoryOwner: readOnlyHistoryOwner,
                                hostPinnedSHA256: resolvedHostPinnedSHA256,
                                presentMessageEditor: readOnlyHistoryOwner == nil ? { messageEditorSource = $0 } : nil,
                                onRetry: canRetryAssistant ? { onRetryAssistantMessage?(message) } : nil,
                                onQuote: onQuoteMessage,
                                botIdentity: botIdentity
                            )
                            if message.role == .assistant, let cursor = message.canonicalJournalCursor {
                                IOSCanonicalRunFeedbackView(cursor: cursor, store: container.applicationRuntime, isRunning: isActiveAssistant && ownerIsRunning)
                            }
                        }
                        .accessibilityElement(children: .contain)
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                            if isActiveAssistant || isLatestAssistant, followState.followsLatest,
                               replyHold.holds(message.id, written: !message.content.isEmpty, height: height, viewport: viewportHeight) {
                                followState.followsLatest = false
                                reengageFollowAtLatestOnDeceleration = false
                                cancelFollow()
                                if height > viewportHeight {
                                    // It appeared whole, below the question. Its beginning moves up to be read.
                                    withAnimation(DesignTokens.responsiveAnimation) {
                                        proxy.scrollTo(ChatTimelineMessageIdentity(conversationID: conversationID, messageID: message.id), anchor: .top)
                                    }
                                }
                            }
                        }
                        .transition(enteringIDs.contains(message.id) ? .opacity.combined(with: .offset(y: 8)) : .identity)
                        .transaction { if enteringIDs.contains(message.id) { $0.animation = .easeOut(duration: 0.19) } }
                    }
                    if activeAssistantMessageID == nil && showsWaitingDot {
                        IOSReplyWaitingDot()
                    }
                    // Keep reviews outside the assistant's prose measurement. A tall
                    // approval must not trip the reading ceiling or become an
                    // unreachable nested scroll target in a lazy history.
                    ChatTimelineEnd(request: pendingHostPermissionRequest, onDecision: onHostPermissionDecision)
                        .id(bottomAnchorID)
                }
            }
            .frame(maxWidth: 760, alignment: .leading)
            .frame(maxWidth: .infinity, alignment: .center)
            .padding(.horizontal, 16)
            .padding(.top, 16)
        }
    }

    private var initialRestoredBookmarkID: UUID? {
        guard let conversationID, let bookmark = readingPositions?.conversations[conversationID],
              !bookmark.followsLatest, let id = bookmark.visibleID, messages.contains(where: { $0.id == id }) else { return nil }
        return id
    }

    private func saveLearningFeedback(_ statement: String, appliesToFuture: Bool, message: ChatMessage) -> Bool {
        let eventID = UUID().uuidString
        let semanticKey = "user-preference-\(statement.lowercased().hashValue)"
        let event = IntelligenceEvent(
            id: eventID, source: "user_feedback", kind: "response_correction", subject: message.id.uuidString,
            summary: statement, importance: 0.9, confidence: 1.0,
            tags: ["user_confirmed", appliesToFuture ? "future_preference" : "answer_feedback"],
            dedupeKey: appliesToFuture ? semanticKey : nil
        )
        let candidates = appliesToFuture ? [
            IntelligenceMemoryCandidate(semanticKey: semanticKey, kind: .procedural, statement: statement, confidence: 1.0, sourceEventIDs: [eventID], tags: ["user_confirmed", "response_preference"])
        ] : []
        let outcome = IntelligenceTaskOutcome(taskType: "conversation_response", route: "chat", model: selectedModel?.name ?? "unknown", success: true, userCorrected: true)
        let response = container.applicationRuntime.ingestIntelligence(IntelligenceIngestRequest(events: [event], memoryCandidates: candidates, outcomes: [outcome]))
        return ChatLearningFeedbackDraft.didPersist(response)
    }

    private func updateFollowState(with proxy: ScrollViewProxy) {
        let latest = geometryUpdates.distance <= 44
        if followState.isAtLatest != latest { followState.isAtLatest = latest }
        if latest && !userScrolling && reengageFollowAtLatestOnDeceleration {
            reengageFollowAtLatestOnDeceleration = false
            followState.followsLatest = true
        }
        followMeasuredContent(with: proxy)
    }

    private func scheduleMeasuredFollow(with proxy: ScrollViewProxy) {
        guard followState.followsLatest, !userScrolling else { return }
        let generation = followGeneration
        geometryUpdates.schedule {
            guard generation == followGeneration else { return }
            followMeasuredContent(with: proxy)
        }
    }

    private func followMeasuredContent(with proxy: ScrollViewProxy) {
        // `ChatTimelineFollower` moves with a reply. This is for a request that needs an answer, which shows
        // from its top, and for a chat that has just opened, while its rows still find their height.
        guard pendingHostPermissionRequest != nil || ProcessInfo.processInfo.systemUptime < initialFollowSettleUntil else { return }
        guard followState.followsLatest, !userScrolling, !messages.isEmpty else { return }
        var transaction = Transaction(animation: nil)
        transaction.disablesAnimations = true
        withTransaction(transaction) { scrollToLatest(with: proxy) }
    }

    private func scrollToLatest(with proxy: ScrollViewProxy) {
        guard !messages.isEmpty else { return }
        proxy.scrollTo(bottomAnchorID, anchor: pendingHostPermissionRequest == nil ? .bottom : .top)
    }

    private func cancelFollow() { followGeneration &+= 1 }
}

enum ChatLearningFocus: String, CaseIterable, Identifiable {
    case concise, detailed, tone, context, correction
    var id: String { rawValue }

    var title: String {
        switch self {
        case .concise: return NSLocalizedString("chat.learning.focus.concise", value: "More concise", comment: "Response correction focus")
        case .detailed: return NSLocalizedString("chat.learning.focus.detailed", value: "More depth", comment: "Response correction focus")
        case .tone: return NSLocalizedString("chat.learning.focus.tone", value: "Adjust tone", comment: "Response correction focus")
        case .context: return NSLocalizedString("chat.learning.focus.context", value: "Use more context", comment: "Response correction focus")
        case .correction: return NSLocalizedString("chat.learning.focus.correction", value: "Correct a fact", comment: "Response correction focus")
        }
    }

    var statement: String {
        switch self {
        case .concise: return NSLocalizedString("chat.learning.statement.concise", value: "Lead with the conclusion and keep future answers concise.", comment: "Default learned preference")
        case .detailed: return NSLocalizedString("chat.learning.statement.detailed", value: "Provide deeper analysis and the necessary supporting detail.", comment: "Default learned preference")
        case .tone: return NSLocalizedString("chat.learning.statement.tone", value: "Adapt the tone of future answers to my communication preference.", comment: "Default learned preference")
        case .context: return NSLocalizedString("chat.learning.statement.context", value: "Use the available conversation and personal context more fully before answering.", comment: "Default learned preference")
        case .correction: return NSLocalizedString("chat.learning.statement.correction", value: "Remember my correction when answering similar factual questions.", comment: "Default learned preference")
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
                        Text(NSLocalizedString("chat.learning.title", value: "Teach Nola to understand you", comment: "Learning sheet title")).font(.title3.weight(.semibold))
                        Text(NSLocalizedString("chat.learning.subtitle", value: "Save a correction in local personal intelligence records, linked to this answer. Saving does not regenerate the answer.", comment: "Learning sheet explanation"))
                            .font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text(NSLocalizedString("chat.learning.preview", value: "This answer", comment: "Answer preview label")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        Text(message.content)
                            .font(.subheadline).foregroundStyle(.secondary).lineLimit(3)
                            .frame(maxWidth: .infinity, alignment: .leading).padding(12)
                            .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    }

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 8) {
                            ForEach(ChatLearningFocus.allCases) { item in
                                let selected = draft.focus == item
                                Button { withAnimation(.easeOut(duration: 0.18)) { draft.focus = item } } label: {
                                    Text(item.title)
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(selected ? DesignTokens.choiceSelectedForegroundColor : DesignTokens.contentColor)
                                        .padding(.horizontal, 14).frame(minHeight: 44)
                                        .background(Capsule().fill(selected ? DesignTokens.choiceSelectedFillColor : DesignTokens.choiceFillColor))
                                        .overlay(Capsule().strokeBorder(selected ? DesignTokens.choiceSelectedBorderColor(for: colorScheme) : DesignTokens.borderColor, lineWidth: 1))
                                }
                                .buttonStyle(.nolaTactileControl)
                                .accessibilityAddTraits(selected ? .isSelected : [])
                            }
                        }
                    }

                    VStack(alignment: .leading, spacing: 8) {
                        Text(NSLocalizedString("chat.learning.note", value: "What should change?", comment: "Correction detail label")).font(.subheadline.weight(.semibold))
                        TextEditor(text: $draft.note)
                            .accessibilityLabel(NSLocalizedString("chat.learning.note", value: "What should change?", comment: "Correction detail label"))
                            .font(.body).frame(minHeight: 86).padding(8).scrollContentBackground(.hidden)
                            .background(DesignTokens.elevatedColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                            .overlay(alignment: .topLeading) {
                                if draft.note.isEmpty {
                                    Text(NSLocalizedString("chat.learning.note.placeholder", value: "Tell Nola exactly how this answer should improve", comment: "Correction detail placeholder"))
                                        .font(.body).foregroundStyle(.tertiary).padding(.horizontal, 13).padding(.vertical, 16).allowsHitTesting(false)
                                }
                            }
                    }

                    VStack(alignment: .leading, spacing: 4) {
                        Toggle(NSLocalizedString("chat.learning.future", value: "Use in future answers", comment: "Persist correction toggle"), isOn: $draft.appliesToFuture).font(.body.weight(.medium))
                        Text(NSLocalizedString("chat.learning.future.detail", value: "When enabled, also save a lasting preference for future answers. When off, save only the correction record, not a lasting preference.", comment: "Persist correction explanation"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    .padding(.bottom, 12)

                    if draft.saveFailed {
                        Label(NSLocalizedString("chat.learning.save_failed", value: "Could not save the correction. Your draft is still here; try again.", comment: "Feedback save error"), systemImage: "exclamationmark.triangle")
                            .font(.callout).foregroundStyle(DesignTokens.dangerColor).accessibilityIdentifier("chat.learning.save_error")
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
            Button(L10n.cancel, role: .cancel) {}
        }
    }
}

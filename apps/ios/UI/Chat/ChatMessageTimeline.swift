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
    var initialTarget: UUID? = nil

    func makeUIView(context: Context) -> ClampProbeView { ClampProbeView() }
    func updateUIView(_ uiView: ClampProbeView, context: Context) {
        uiView.attachIfNeeded()
        if uiView.initialTarget != initialTarget { uiView.initialTarget = initialTarget }
        if uiView.follows != follows { uiView.follows = follows }
    }
    static func dismantleUIView(_ uiView: ClampProbeView, coordinator: ()) {
        uiView.initialTarget = nil
        uiView.follows = false
    }

    final class ClampProbeView: UIView {
        private weak var observedScrollView: UIScrollView?
        private var observations: [NSKeyValueObservation] = []
        private var clampScheduled = false
        private var glideLink: CADisplayLink?
        private var positioning = false
        var initialTarget: UUID? {
            didSet {
                positioning = initialTarget != nil
                startGlide()
            }
        }
        var follows = false { didSet { if follows { startGlide() } else if !positioning { endGlide() } } }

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

        func attachIfNeeded() {
            guard window != nil else { return }
            // The probe belongs to the transcript content. A sibling search can
            // attach to a nested code block, or miss the viewport on cold entry.
            var cursor = superview
            var found: UIScrollView?
            while let view = cursor {
                if let scroll = view as? UIScrollView, !(scroll is UITextView) {
                    found = scroll
                    break
                }
                cursor = view.superview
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

        private func bottomOffset(_ sv: UIScrollView) -> CGFloat? {
            guard sv.window != nil, sv.bounds.height > 0, sv.contentSize.height > 0 else { return nil }
            guard !sv.isTracking, !sv.isDragging, !sv.isDecelerating else {
                positioning = false
                return nil
            }
            let inset = sv.adjustedContentInset
            return max(-inset.top, sv.contentSize.height + inset.bottom - sv.bounds.height)
        }

        private func startGlide() {
            guard glideLink == nil, positioning || follows,
                  let sv = observedScrollView, let bottom = bottomOffset(sv),
                  bottom - sv.contentOffset.y > 0.5 else { return }
            let link = CADisplayLink(target: ChatFollowFrameTarget(self), selector: #selector(ChatFollowFrameTarget.frame(_:)))
            link.add(to: .main, forMode: .common)
            glideLink = link
        }

        private func endGlide() {
            glideLink?.invalidate()
            glideLink = nil
        }

        fileprivate func glide(for elapsed: TimeInterval) {
            guard let sv = observedScrollView, let bottom = bottomOffset(sv) else { endGlide(); return }
            let gap = bottom - sv.contentOffset.y
            if positioning {
                // History can re-estimate its height long after several identical
                // frames. Stop ticking at rest; a later bounds/size change wakes us
                // until an interaction, navigation or the next turn takes over.
                if gap > 0.5 { sv.contentOffset.y = bottom }
                endGlide()
                return
            }
            guard follows, gap > 0.5 else { endGlide(); return }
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
    func initialChatOffset(enabled: Bool, settling: Bool) -> some View {
        if #available(iOS 18.0, *) {
            defaultScrollAnchor(enabled ? .bottom : .top, for: .initialOffset)
                .defaultScrollAnchor(enabled && settling ? .bottom : nil, for: .sizeChanges)
        } else { self }
    }
}

private let transcriptRowSpacing: CGFloat = 20

// A lazy prefix can re-estimate its height by several screens without moving
// the offset of a separately laid-out reply below it. Keep all message rows
// in one scroll target layout. The end marker remains reachable independently.
private struct ChatTranscriptStack<Row: View, Footer: View>: View {
    let timeline: ChatTimelineIndex
    let compact: Bool
    @ViewBuilder let row: (ChatTimelineRow) -> Row
    @ViewBuilder let footer: () -> Footer

    var body: some View {
        let rows = timeline.ids.indices.lazy.map { index in
            ChatTimelineRow(id: .init(conversationID: timeline.conversationID, messageID: timeline.ids[index]), index: index)
        }
        if compact {
            VStack(alignment: .leading, spacing: transcriptRowSpacing) {
                ForEach(rows, content: row)
                footer()
            }
            .scrollTargetLayout()
        } else {
            LazyVStack(alignment: .leading, spacing: transcriptRowSpacing) {
                ForEach(rows, content: row)
            }
            .scrollTargetLayout()
            footer()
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
    var visibleAnchor: CGFloat = 0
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
    var initialTarget: UUID?
}

/// Moves the transcript with a reply that is arriving, and for a moment after it for the sources
/// and actions below. Only this view depends on the follow state, not the rows.
private struct ChatTimelineFollower: View {
    let state: ChatTimelineFollowButtonState
    let isLive: Bool
    @State private var moves = false

    var body: some View {
        ChatScrollViewOvershootClamp(follows: moves && state.followsLatest,
                                    initialTarget: state.followsLatest ? state.initialTarget : nil)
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
    struct Bookmark {
        var visibleID: UUID?
        var followsLatest: Bool
        var anchor: CGFloat = 0
    }
    var conversations: [UUID: Bookmark] = [:]
}

/// SwiftUI observes a single message inside the row. The chat shell owns
/// membership and order, and never subscribes to the stream of row contents.
@MainActor final class ChatMessageSlot: ObservableObject {
    @Published private(set) var message: ChatMessage
    init(_ message: ChatMessage) { self.message = message }

    func update(_ apply: (inout [ChatMessage]) -> Bool) {
        var row = [message]
        guard apply(&row), row.count == 1, row[0].id == message.id else { return }
        message = row[0]
    }
}

private struct ChatObservedRow<Content: View>: View {
    @ObservedObject var slot: ChatMessageSlot
    @ViewBuilder let content: (ChatMessage) -> Content

    var body: some View { content(slot.message) }
}

struct ChatMessageTimeline: View {
    @EnvironmentObject var container: ServiceContainer
    private let bottomAnchorID = "chat.timeline.end"
    @StateObject private var geometryUpdates = ChatTimelineGeometryUpdates()
    @State private var followState = ChatTimelineFollowButtonState()
    @State private var interfaceUse = AppleInterfaceUse()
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
    @State private var knownLayout: (index: ChatTimelineIndex, compact: Bool)?

    private var isCompactTranscript: Bool {
        guard slots.count <= 12, !hasEarlierHistory else { return false }
        // A handful of long replies can span dozens of screens. Decide when
        // membership changes so a delta, a late page body or a seal cannot
        // replace the stack under the reader. The tail may still be growing.
        if let knownLayout, knownLayout.index.conversationID == conversationID,
           knownLayout.index.ids.elementsEqual(slots.lazy.map { $0.message.id }) {
            return knownLayout.compact
        }
        var remaining = 4096
        for slot in slots.dropLast() {
            remaining -= slot.message.content.utf8.count
            if remaining <= 0 { return false }
        }
        return true
    }

    let conversationID: UUID?
    let slots: [ChatMessageSlot]
    private var messages: [ChatMessage] { slots.map(\.message) }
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
                // The reply dot intentionally starts transparent. Reading history
                // needs a visible first frame even while the main actor lays out rows.
                ProgressView("notification.loading")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .accessibilityIdentifier("chat.timeline.loading")
                    .allowsHitTesting(false)
            } else {
                transcript
            }
        }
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
        let timeline = ChatTimelineIndex(conversationID: conversationID, ids: slots.map(\.message.id))
        return ScrollViewReader { proxy in
            ScrollView {
                timelineContent(for: timeline, with: proxy)
                    .containerRelativeFrame(.horizontal, alignment: .leading)
                    .background(ChatTimelineFollower(
                        state: followState,
                        isLive: (activeAssistantMessageID != nil || ownerIsRunning) && pendingHostPermissionRequest == nil
                    ).frame(width: 0, height: 0))
                    .modifier(ChatContentGeometryObserver(
                        onLegacyBottomChange: { bottom in
                            geometryUpdates.submit(bottom: bottom) { updateFollowState(with: proxy) }
                        },
                        onHeightChange: {
                            if pendingHostPermissionRequest != nil {
                                scheduleMeasuredFollow(with: proxy)
                            }
                        }
                    ))
            }
            .initialChatOffset(
                enabled: initialRestoredBookmarkID == nil && pendingHostPermissionRequest == nil,
                settling: !restoredReadingPosition || followState.initialTarget != nil
            )
            .onChange(of: prependAnchor) { _, anchor in
                guard let anchor else { return }
                prependAnchor = nil
                guard anchor.conversationID == conversationID, !userScrolling else { return }
                proxy.scrollTo(anchor, anchor: .top)
            }
            .environment(\.appleInterfaceUse, interfaceUse)
            .onChange(of: activeAssistantMessageID != nil || ownerIsRunning, initial: true) { _, live in
                // Someone who uses an interface in the reply keeps it in place. The text below goes on without moving it.
                interfaceUse.begins = !live ? {} : {
                    guard followState.followsLatest else { return }
                    reengageFollowAtLatestOnDeceleration = false
                    followState.followsLatest = false
                    cancelFollow()
                }
            }
            .clipped()
            .accessibilityIdentifier(viewportAccessibilityIdentifier)
            .scrollDismissesKeyboard(.interactively)
            .coordinateSpace(name: "chat-timeline-viewport")
            .onChange(of: timeline, initial: true) { _, new in
                if knownLayout?.index.conversationID != new.conversationID {
                    switchConversation(from: knownLayout?.index.conversationID)
                }
                handleMessageIDsChange(new, with: proxy)
            }
            .modifier(ChatScrollViewportObserver(
                onLegacyHeightChange: { height in geometryUpdates.submit(height: height) { updateFollowState(with: proxy) } },
                onIsAtBottomChange: { isAtBottom in
                    if followState.isAtLatest != isAtBottom { followState.isAtLatest = isAtBottom }
                    geometryUpdates.distance = isAtBottom ? 0 : 100
                    // If the user scrolled down and reached the bottom, unconditionally re-engage
                    // live follow so slow tail output keeps flowing into view without manual swipes.
                    if isAtBottom && !slots.isEmpty && !userScrolling && reengageFollowAtLatestOnDeceleration {
                        reengageFollowAtLatestOnDeceleration = false
                        followState.followsLatest = true
                    }
                },
                onViewportHeightChange: { height in
                    guard height.isFinite && height > 0 else { return }
                    if abs(viewportHeight - height) > 0.5 {
                        viewportHeight = height
                    }
                },
                onContentMetricsChange: {
                    if pendingHostPermissionRequest != nil {
                        scheduleMeasuredFollow(with: proxy)
                    }
                }
            ))
            .modifier(ChatUserScrollObserver(began: {
                guard !userScrolling else { return }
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
            }
            .onChange(of: activeAssistantMessageID) { _, nextID in
                if nextID != nil {
                    followState.initialTarget = nil
                } else if !ownerIsRunning {
                    geometryUpdates.cancel()
                    cancelFollow()
                }
            }
            .onChange(of: ownerIsRunning) { _, running in
                if !running && activeAssistantMessageID == nil {
                    geometryUpdates.cancel()
                    cancelFollow()
                }
            }
            .overlay(alignment: .bottomTrailing) {
                ChatLatestMessageFloatingButton(state: followState, hasMessages: !slots.isEmpty && pendingHostPermissionRequest == nil) {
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
                saveReadingPosition(for: conversationID)
                resetTransientTasks()
            }
        }
    }

    private func saveReadingPosition(for id: UUID?) {
        guard let id, restoredReadingPosition else { return }
        readingPositions?.conversations[id] = .init(
            visibleID: geometryUpdates.visibleMessageID,
            followsLatest: followState.followsLatest,
            anchor: geometryUpdates.visibleAnchor
        )
    }

    private func switchConversation(from oldID: UUID?) {
        saveReadingPosition(for: oldID)
        knownLayout = nil
        resetTransientTasks()
        sourceLookupMessage = nil
        userScrolling = false
        reengageFollowAtLatestOnDeceleration = false
        geometryUpdates.visibleMessageID = nil
        geometryUpdates.visibleAnchor = 0
        restoredReadingPosition = false
        followState.followsLatest = conversationID.flatMap { readingPositions?.conversations[$0]?.followsLatest } ?? true
    }

    private func resetTransientTasks() {
        geometryUpdates.cancel()
        earlierTask?.cancel(); earlierTask = nil
        sourceLookupTask?.cancel(); sourceLookupTask = nil
        sourceLookupID = nil
        sourceLookupInProgress = false
        cancelFollow()
    }

    private func handleMessageIDsChange(_ timeline: ChatTimelineIndex, with proxy: ScrollViewProxy) {
        let ids = timeline.ids
        // Releasing a handoff clears its rows before onDisappear saves the
        // bookmark. The resulting empty viewport is not a scroll to the end.
        if ids.isEmpty { reengageFollowAtLatestOnDeceleration = false }
        let appendedUserMessage = ChatTimelineMessageMotionPolicy.containsAppendedUserMessage(
            previousConversationID: knownLayout?.index.conversationID, conversationID: conversationID, previous: knownLayout?.index.ids, current: messages
        )
        knownLayout = (timeline, isCompactTranscript)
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
            followState.followsLatest = false
            cancelFollow()
            let target = ChatTimelineMessageIdentity(conversationID: conversationID, messageID: id)
            let generation = followGeneration
            let anchor = UnitPoint(x: 0.5, y: bookmark.anchor)
            proxy.scrollTo(target, anchor: anchor)
            DispatchQueue.main.async {
                guard generation == followGeneration, !followState.followsLatest, !userScrolling else { return }
                var transaction = Transaction(animation: nil)
                transaction.disablesAnimations = true
                withTransaction(transaction) { proxy.scrollTo(target, anchor: anchor) }
            }
        } else {
            followState.followsLatest = true
            if pendingHostPermissionRequest != nil {
                followMeasuredContent(with: proxy)
                scheduleMeasuredFollow(with: proxy)
            } else {
                if activeAssistantMessageID == nil && !ownerIsRunning {
                    followState.initialTarget = ids.last
                    if #unavailable(iOS 18.0), !isCompactTranscript {
                        var transaction = Transaction(animation: nil)
                        transaction.disablesAnimations = true
                        withTransaction(transaction) { scrollToLatest(with: proxy) }
                    }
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
              let anchor = slots.first?.message.id else { return }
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
            previousConversationID: knownLayout?.index.conversationID, conversationID: conversationID, previous: knownLayout?.index.ids, current: timeline.ids
        )
        if slots.isEmpty {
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
                let firstNonEmptyUserIndex = slots.firstIndex {
                    $0.message.role == .user && $0.message.content.contains(where: { !$0.isWhitespace })
                }
                let interactionOwner = activeAssistantMessageID ?? slots.last?.message.id
                ChatTranscriptStack(timeline: timeline, compact: isCompactTranscript) { row in
                    let index = row.index
                    ChatObservedRow(slot: slots[index]) { message in
                        let isLatestAssistant = (timeline.ids.last == message.id) && message.role == .assistant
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
                        // A row ID alone would restore the beginning of a long answer.
                        // Match the same point of the row and viewport when returning.
                        .onGeometryChange(for: CGFloat?.self) { geometry in
                            let rect = geometry.frame(in: .named("chat-timeline-viewport"))
                            guard rect.minY <= transcriptRowSpacing, rect.maxY > 0 else { return nil }
                            let travel = rect.height - viewportHeight
                            return travel > 0 ? min(1, max(0, -rect.minY / travel)) : 0
                        } action: { anchor in
                            guard let anchor else { return }
                            geometryUpdates.visibleMessageID = message.id
                            geometryUpdates.visibleAnchor = anchor
                        }
                        .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { height in
                            if isActiveAssistant || (isLatestAssistant && replyHold.watches(message.id)), followState.followsLatest,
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
                } footer: {
                    if activeAssistantMessageID == nil && showsWaitingDot {
                        IOSReplyWaitingDot()
                    }
                    // A tall review should not trip the reading ceiling for the reply.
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
              !bookmark.followsLatest, let id = bookmark.visibleID, slots.contains(where: { $0.message.id == id }) else { return nil }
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
        // Reviews open at the top of the card, even when it is taller than the viewport.
        guard pendingHostPermissionRequest != nil else { return }
        guard followState.followsLatest, !userScrolling, !slots.isEmpty else { return }
        var transaction = Transaction(animation: nil)
        transaction.disablesAnimations = true
        withTransaction(transaction) { scrollToLatest(with: proxy) }
    }

    private func scrollToLatest(with proxy: ScrollViewProxy) {
        guard !slots.isEmpty else { return }
        proxy.scrollTo(bottomAnchorID, anchor: pendingHostPermissionRequest == nil ? .bottom : .top)
    }

    private func cancelFollow() {
        followGeneration &+= 1
        followState.initialTarget = nil
    }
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

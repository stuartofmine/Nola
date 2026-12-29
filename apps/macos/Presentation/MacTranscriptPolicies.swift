// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Pure transcript window, follow, navigation, animation, and context publication policies.

import Foundation
import SwiftUI
import AppKit
import Observation
import QuartzCore

/// Window-local presentation state. It contains no messages, execution state or Store writes.
@MainActor
final class MacTranscriptViewportStore {
    struct Snapshot: Equatable {
        var messageID: UUID?
        var offset: CGFloat = 0
        var followsLatest = true
        var visibleMessageLimit = 20
    }
    private var snapshots: [String: Snapshot] = [:]
    func snapshot(for conversationID: String) -> Snapshot? { snapshots[conversationID] }
    func save(_ snapshot: Snapshot, for conversationID: String) {
        guard !conversationID.isEmpty else { return }
        snapshots[conversationID] = snapshot
    }
    func setVisibleLimit(_ limit: Int, for conversationID: String) {
        var snapshot = snapshots[conversationID] ?? Snapshot()
        snapshot.visibleMessageLimit = limit
        save(snapshot, for: conversationID)
    }
}

@MainActor
enum MacTranscriptScrollActivity {
    private static var gestures: [String: Int] = [:]
    static var isScrolling: Bool { !gestures.isEmpty }
    static func isScrolling(in id: String) -> Bool { gestures[id] != nil }
    static func begin(_ id: String) { gestures[id, default: 0] += 1 }
    static func end(_ id: String) {
        guard let count = gestures[id] else { return }
        if count == 1 { gestures.removeValue(forKey: id) }
        else { gestures[id] = count - 1 }
    }

    /// Coalesce only presentation work. Keep a bounded cadence during long
    /// gestures and resume within one frame of release without queuing callbacks.
    static func yieldToScroll(in id: String) async throws {
        guard isScrolling(in: id) else { return }
        let deadline = ContinuousClock.now + .milliseconds(240)
        while isScrolling(in: id), ContinuousClock.now < deadline {
            try await Task.sleep(for: .milliseconds(12))
        }
    }
}

@MainActor
private final class MacStreamingGrowthVelocityTracker {
    private var samples: [(time: TimeInterval, height: CGFloat)] = []
    private let windowSeconds: TimeInterval = 1.2
    private let minSustainedSeconds: TimeInterval = 0.45
    private let readingPaceCeilingPtPerSec: CGFloat = 190

    func reset() { samples.removeAll(keepingCapacity: true) }

    func record(height: CGFloat, at now: TimeInterval = ProcessInfo.processInfo.systemUptime) {
        guard height.isFinite, height > 0 else { return }
        samples.append((now, height))
        let cutoff = now - windowSeconds
        while samples.count > 2, let first = samples.first, first.time < cutoff {
            samples.removeFirst()
        }
    }

    func exceedsReadingPace(at now: TimeInterval = ProcessInfo.processInfo.systemUptime) -> Bool {
        guard let oldest = samples.first, let newest = samples.last else { return false }
        let span = newest.time - oldest.time
        guard span >= minSustainedSeconds, now - newest.time <= 0.6 else { return false }
        let growth = newest.height - oldest.height
        guard growth > 44 else { return false }
        return (growth / CGFloat(span)) > readingPaceCeilingPtPerSec
    }
}

/// Owns viewport intent independently of asynchronous layout observations.
/// Geometry can satisfy an intent, but cannot manufacture a user gesture.
@MainActor @Observable
final class MacTranscriptScrollController {
    enum Intent: Equatable { case latest, reading, locating }
    private(set) var intent: Intent = .latest
    @ObservationIgnored private(set) var generation: UInt64 = 0
    @ObservationIgnored private var isActivelyScrolling = false
    @ObservationIgnored private weak var scrollView: NSScrollView?
    @ObservationIgnored private var pendingLayout: DispatchWorkItem?
    @ObservationIgnored private var pendingViewportSave: DispatchWorkItem?
    @ObservationIgnored private var userInteracting = false
    @ObservationIgnored private var observedUserScroll = false
    @ObservationIgnored private var conversationID = ""
    @ObservationIgnored private var viewportStore: MacTranscriptViewportStore?
    private struct Anchor { let messageID: UUID; let offset: CGFloat }
    private final class Marker { weak var view: NSView?; init(_ view: NSView) { self.view = view } }
    @ObservationIgnored private var markers: [UUID: Marker] = [:]
    @ObservationIgnored private var readingAnchor: Anchor?
    @ObservationIgnored private weak var latestAnchor: NSView?
    @ObservationIgnored private var requiresLatestAnchor = false
    @ObservationIgnored private var viewportSize: NSSize = .zero
    @ObservationIgnored private var lastObservedOrigin: NSPoint = .zero
    @ObservationIgnored private var lastObservedDocumentHeight: CGFloat = 0
    @ObservationIgnored private var followLockUntil: TimeInterval = 0
    @ObservationIgnored private var animatesNextReconcile = false
    @ObservationIgnored private var settlesWithoutAnimation = true
    @ObservationIgnored private var isProgrammaticScroll = false
    @ObservationIgnored private var programmaticAnimationGeneration: UInt64?
    @ObservationIgnored private var isRunActive = false
    @ObservationIgnored private var activeAssistantMessageID: UUID?
    @ObservationIgnored private var explicitLiveFollow = false
    @ObservationIgnored private let velocityTracker = MacStreamingGrowthVelocityTracker()

    var followsLatest: Bool { intent == .latest }
    var isScrolling: Bool { isActivelyScrolling }

    private func setIntent(_ next: Intent) {
        guard intent != next else { return }
        intent = next
    }

    private func setScrolling(_ active: Bool) {
        guard isActivelyScrolling != active else { return }
        isActivelyScrolling = active
        Logger.shared.log(.debug, "MacTranscript", active ? "Scroll began" : "Scroll ended",
                          metadata: ["conversationId": conversationID, "phase": String(describing: intent)])
        if active {
            MacTranscriptScrollActivity.begin(conversationID)
        } else {
            MacTranscriptScrollActivity.end(conversationID)
        }
    }

    func reset(conversationID: String, viewportStore: MacTranscriptViewportStore? = nil) {
        guard self.conversationID != conversationID else { return }
        saveViewport()
        setScrolling(false)
        self.viewportStore = viewportStore
        self.conversationID = conversationID
        generation &+= 1
        let snapshot = viewportStore?.snapshot(for: conversationID)
        setIntent(snapshot?.followsLatest == false ? .reading : .latest)
        userInteracting = false
        explicitLiveFollow = false
        isRunActive = false
        activeAssistantMessageID = nil
        velocityTracker.reset()
        animatesNextReconcile = false
        settlesWithoutAnimation = true
        programmaticAnimationGeneration = nil
        readingAnchor = snapshot.flatMap { value in value.messageID.map { Anchor(messageID: $0, offset: value.offset) } }
        invalidateLayout()
        if let document = scrollView?.documentView, document.bounds.height > 0 {
            reconcileLayout()
        }
        contentChanged()
    }

    func markInitialViewportRevealed() {
        settlesWithoutAnimation = false
    }

    func saveViewport() {
        cancelPendingViewportSave()
        if intent == .reading { captureReadingAnchor() }
        guard let viewportStore, !conversationID.isEmpty else { return }
        // A locating request is transient; preserve the previously saved reading intent.
        guard intent != .locating else { return }
        var snapshot = viewportStore.snapshot(for: conversationID) ?? .init()
        snapshot.messageID = readingAnchor?.messageID
        snapshot.offset = readingAnchor?.offset ?? 0
        snapshot.followsLatest = followsLatest
        viewportStore.save(snapshot, for: conversationID)
    }

    private func scheduleViewportSave() {
        pendingViewportSave?.cancel()
        let generation = generation
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.generation == generation else { return }
            self.pendingViewportSave = nil
            self.saveViewport()
        }
        pendingViewportSave = work
        DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(150), execute: work)
    }

    private func cancelPendingViewportSave() {
        pendingViewportSave?.cancel()
        pendingViewportSave = nil
    }

    func attach(_ scrollView: NSScrollView) {
        guard self.scrollView !== scrollView else { return }
        detach()
        self.scrollView = scrollView
        viewportSize = scrollView.contentView.bounds.size
        lastObservedOrigin = scrollView.contentView.bounds.origin
        lastObservedDocumentHeight = scrollView.documentView?.bounds.height ?? 0
        if let document = scrollView.documentView, document.bounds.height > 0 {
            reconcileLayout()
        }
        contentChanged()
    }

    func detach() {
        saveViewport()
        generation &+= 1
        invalidateLayout()
        scrollView = nil
        userInteracting = false
        setScrolling(false)
        lastObservedDocumentHeight = 0
        followLockUntil = 0
        animatesNextReconcile = false
        isProgrammaticScroll = false
        programmaticAnimationGeneration = nil
    }

    func userBeganScrolling() {
        generation &+= 1
        userInteracting = true
        explicitLiveFollow = false
        setScrolling(true)
        observedUserScroll = false
        followLockUntil = 0
        animatesNextReconcile = false
        programmaticAnimationGeneration = nil
        setIntent(.reading)
        cancelPendingViewportSave()
        invalidateLayout()
    }

    func userScrolled(distanceFromBottom: CGFloat) {
        guard userInteracting else { return }
        observedUserScroll = true
        setIntent(distanceFromBottom <= 2 ? .latest : .reading)
    }

    func userEndedScrolling(distanceFromBottom: CGFloat) {
        // A session switch, explicit navigation, or jump-to-latest can retire
        // the gesture before AppKit delivers its final notification.
        guard userInteracting else { return }
        // Async hydration can change geometry after the last real scroll event.
        // Ending a gesture must not reinterpret that reflow as user intent.
        // Discrete wheels have no didLiveScroll event, so sample their endpoint.
        if !observedUserScroll { userScrolled(distanceFromBottom: distanceFromBottom) }
        userInteracting = false
        setScrolling(false)
        saveViewport()
        if intent != .reading {
            contentChanged()
        }
    }

    // Mounted AppKit markers can disappear during layout. Only a populated
    // projection can tell us that the bookmarked row has actually gone away.
    func validateReadingAnchor(in ids: [UUID]) {
        guard intent == .reading, !userInteracting, !ids.isEmpty else { return }
        if let readingAnchor, ids.contains(readingAnchor.messageID) { return }
        readingAnchor = nil
        setIntent(.latest)
        animatesNextReconcile = false
        saveViewport()
        invalidateLayout()
        contentChanged()
    }

    func updateRunContext(isRunning: Bool, activeAssistantID: UUID?) {
        let nextAssistantID = isRunning ? activeAssistantID : nil
        if !isRunning || nextAssistantID != activeAssistantMessageID {
            explicitLiveFollow = false
            velocityTracker.reset()
        }
        isRunActive = isRunning
        activeAssistantMessageID = nextAssistantID
    }

    func revealSubmittedUserTurn() {
        generation &+= 1
        explicitLiveFollow = false
        setIntent(.latest)
        userInteracting = false
        setScrolling(false)
        followLockUntil = ProcessInfo.processInfo.systemUptime + 0.25
        programmaticAnimationGeneration = nil
        animatesNextReconcile = true
        saveViewport()
        invalidateLayout()
        contentChanged()
    }

    func returnToLatest() {
        generation &+= 1
        if isRunActive { explicitLiveFollow = true }
        setIntent(.latest)
        userInteracting = false
        setScrolling(false)
        followLockUntil = ProcessInfo.processInfo.systemUptime + 0.35
        programmaticAnimationGeneration = nil
        animatesNextReconcile = true
        saveViewport()
        invalidateLayout()
        contentChanged()
    }

    func beginNavigation() -> UInt64 {
        generation &+= 1
        userInteracting = false
        setScrolling(false)
        animatesNextReconcile = false
        programmaticAnimationGeneration = nil
        setIntent(.locating)
        cancelPendingViewportSave()
        invalidateLayout()
        return generation
    }

    func acceptsNavigation(_ generation: UInt64) -> Bool {
        self.generation == generation && intent == .locating
    }

    func register(messageID: UUID, view: NSView) {
        guard markers[messageID]?.view !== view else { return }
        markers[messageID] = Marker(view)
        contentChanged()
    }

    func unregister(messageID: UUID, view: NSView) {
        if markers[messageID]?.view === view { markers.removeValue(forKey: messageID) }
    }

    func registerLatestAnchor(_ view: NSView) {
        guard latestAnchor !== view else { return }
        requiresLatestAnchor = true
        latestAnchor = view
        contentChanged()
    }

    func unregisterLatestAnchor(_ view: NSView) {
        if latestAnchor === view { latestAnchor = nil }
    }

    var currentDocumentHeight: CGFloat {
        scrollView?.documentView?.bounds.height ?? 0
    }

    func hasLaidOutMarker(for messageID: UUID?) -> Bool {
        guard let messageID else { return true }
        guard let document = scrollView?.documentView,
              let view = markers[messageID]?.view else { return false }
        return view.isDescendant(of: document) && view.bounds.height > 0
    }

    var initialViewportReady: Bool {
        guard let scrollView, scrollView.contentView.bounds.height > 0,
              let document = scrollView.documentView, document.bounds.height > 0 else { return false }
        switch intent {
        case .latest:
            return latestAnchor?.isDescendant(of: document) == true && distanceFromLatest() <= 1
        case .reading:
            guard let readingAnchor, let view = markers[readingAnchor.messageID]?.view else { return false }
            return view.isDescendant(of: document) && view.bounds.height > 0
        case .locating:
            return true
        }
    }

    func distanceFromLatest() -> CGFloat {
        guard let scrollView, let document = scrollView.documentView else { return .infinity }
        let visible = scrollView.documentVisibleRect
        if let latestAnchor, latestAnchor.isDescendant(of: document) {
            let frame = latestAnchor.convert(latestAnchor.bounds, to: document)
            guard frame.width > 0 else { return .infinity }
            return max(0, document.isFlipped ? frame.maxY - visible.maxY : visible.minY - frame.minY)
        }
        guard !requiresLatestAnchor else { return .infinity }
        return max(0, document.isFlipped
            ? document.bounds.maxY - visible.maxY : visible.minY - document.bounds.minY)
    }

    private func captureReadingAnchor() {
        guard let scrollView, let document = scrollView.documentView else { return }
        let visible = scrollView.documentVisibleRect
        let frames = markers.compactMap { id, marker -> (UUID, NSRect)? in
            guard let view = marker.view, view.isDescendant(of: document) else { return nil }
            return (id, view.convert(view.bounds, to: document))
        }.filter { $0.1.intersects(visible) }
        let first = frames.sorted { document.isFlipped ? $0.1.minY < $1.1.minY : $0.1.maxY > $1.1.maxY }.first
        guard let (id, frame) = first else { return }
        readingAnchor = Anchor(messageID: id, offset: document.isFlipped
            ? visible.minY - frame.minY : visible.maxY - frame.maxY)
    }

    func contentChanged() {
        guard scrollView != nil, !userInteracting, programmaticAnimationGeneration == nil else { return }
        if settlesWithoutAnimation {
            invalidateLayout()
            reconcileLayout()
            return
        }
        guard pendingLayout == nil else { return }
        let generation = generation
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.generation == generation else { return }
            self.pendingLayout = nil
            self.reconcileLayout()
        }
        pendingLayout = work
        // Coalesce stream/layout notifications to one reconciliation per frame.
        // Do not debounce: a continuous stream must not postpone following.
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0 / 60.0, execute: work)
    }

    func viewportChanged() {
        guard let bounds = scrollView?.contentView.bounds else { return }
        let previousOrigin = lastObservedOrigin
        let previousDocumentHeight = lastObservedDocumentHeight
        let currentDocumentHeight = scrollView?.documentView?.bounds.height ?? previousDocumentHeight
        let sizeChanged = bounds.size != viewportSize
        let originChanged = bounds.origin != previousOrigin
        let documentHeightChanged = abs(currentDocumentHeight - previousDocumentHeight) > 0.5
        viewportSize = bounds.size
        lastObservedOrigin = bounds.origin
        lastObservedDocumentHeight = currentDocumentHeight
        if settlesWithoutAnimation {
            if sizeChanged || documentHeightChanged || originChanged {
                contentChanged()
            }
            return
        }
        if isProgrammaticScroll || programmaticAnimationGeneration == generation {
            if sizeChanged || documentHeightChanged { contentChanged() }
            return
        }
        if sizeChanged {
            contentChanged()
            return
        }
        // Scrollbar thumb drags, track clicks, and PageUp/Home change the clip
        // origin without firing live-scroll notifications. Respect non-programmatic
        // origin changes so auto-follow never fights user scrollbar/keyboard navigation,
        // but never mistake document height growth during streaming/send for a user scroll.
        guard originChanged, !userInteracting else { return }
        let distance = distanceFromLatest()
        guard distance.isFinite else { return }
        switch intent {
        case .latest:
            let isFlipped = scrollView?.documentView?.isFlipped ?? true
            let movedAwayFromLatest = isFlipped
                ? (bounds.origin.y < previousOrigin.y - 0.5)
                : (bounds.origin.y > previousOrigin.y + 0.5)
            if movedAwayFromLatest && distance > 4 {
                generation &+= 1
                explicitLiveFollow = false
                animatesNextReconcile = false
                programmaticAnimationGeneration = nil
                setIntent(.reading)
                invalidateLayout()
                scheduleViewportSave()
                break
            }
            if ProcessInfo.processInfo.systemUptime < followLockUntil || documentHeightChanged {
                if documentHeightChanged {
                    contentChanged()
                }
                break
            }
        case .reading:
            if distance <= 2 {
                setIntent(.latest)
                scheduleViewportSave()
            } else {
                scheduleViewportSave()
            }
        case .locating:
            break
        }
    }

    /// Called after AppKit layout, also testable with a real NSScrollView.
    func reconcileLayout() {
        guard !userInteracting,
              let scrollView, let document = scrollView.documentView else { return }
        let clip = scrollView.contentView
        let minimumY = document.bounds.minY
        let maximumY = max(minimumY, document.bounds.maxY - clip.bounds.height)
        let targetY: CGFloat
        switch intent {
        case .latest:
            if let latestAnchor, latestAnchor.isDescendant(of: document) {
                // The eager footer is the actual transcript end. A lazy history
                // can leave a temporarily larger document extent after terminal
                // reflow; following that estimate would display empty space.
                let frame = latestAnchor.convert(latestAnchor.bounds, to: document)
                guard frame.width > 0, frame.minY.isFinite, frame.maxY.isFinite else { return }
                targetY = min(maximumY, max(minimumY,
                    document.isFlipped ? frame.maxY - clip.bounds.height : frame.minY))
            } else {
                // Once a transcript has a measured end, a transient remount
                // must not send the viewport to a stale document estimate.
                guard !requiresLatestAnchor else { return }
                targetY = document.isFlipped ? maximumY : minimumY
            }
            if isRunActive && !explicitLiveFollow,
               let assistantID = activeAssistantMessageID,
               let assistantView = markers[assistantID]?.view,
               assistantView.isDescendant(of: document) {
                let assistantFrame = assistantView.convert(assistantView.bounds, to: document)
                if assistantFrame.minY.isFinite && assistantFrame.maxY.isFinite && clip.bounds.height > 0 {
                    velocityTracker.record(height: assistantFrame.height)
                    let topMargin = min(140, clip.bounds.height * 0.22)
                    let exceedsPace = velocityTracker.exceedsReadingPace()
                    if document.isFlipped {
                        let readingCeilingY = max(minimumY, min(maximumY, assistantFrame.minY - topMargin))
                        if exceedsPace && targetY > readingCeilingY + 2 {
                            let cappedY = max(clip.bounds.origin.y, readingCeilingY)
                            if cappedY > clip.bounds.origin.y + 0.5 {
                                isProgrammaticScroll = true
                                clip.scroll(to: NSPoint(x: clip.bounds.origin.x, y: cappedY))
                                scrollView.reflectScrolledClipView(clip)
                                lastObservedOrigin = clip.bounds.origin
                                lastObservedDocumentHeight = document.bounds.height
                                isProgrammaticScroll = false
                            }
                            animatesNextReconcile = false
                            followLockUntil = 0
                            captureReadingAnchor()
                            setIntent(.reading)
                            scheduleViewportSave()
                            return
                        }
                    } else {
                        let readingCeilingY = max(minimumY, min(maximumY, assistantFrame.maxY + topMargin - clip.bounds.height))
                        if exceedsPace && targetY < readingCeilingY - 2 {
                            let cappedY = min(clip.bounds.origin.y, readingCeilingY)
                            if cappedY < clip.bounds.origin.y - 0.5 {
                                isProgrammaticScroll = true
                                clip.scroll(to: NSPoint(x: clip.bounds.origin.x, y: cappedY))
                                scrollView.reflectScrolledClipView(clip)
                                lastObservedOrigin = clip.bounds.origin
                                lastObservedDocumentHeight = document.bounds.height
                                isProgrammaticScroll = false
                            }
                            animatesNextReconcile = false
                            followLockUntil = 0
                            captureReadingAnchor()
                            setIntent(.reading)
                            scheduleViewportSave()
                            return
                        }
                    }
                }
            }
        case .reading:
            if document.isFlipped && clip.bounds.origin.y > maximumY + 1 {
                targetY = maximumY
            } else {
                guard pendingViewportSave == nil,
                      let anchor = readingAnchor, let view = markers[anchor.messageID]?.view,
                      view.isDescendant(of: document) else { return }
                let frame = view.convert(view.bounds, to: document)
                targetY = max(minimumY, min(maximumY,
                    (document.isFlipped ? frame.minY : frame.maxY - clip.bounds.height) + anchor.offset))
            }
        case .locating:
            return
        }
        let shouldAnimate = animatesNextReconcile
            && !settlesWithoutAnimation
            && intent == .latest
            && scrollView.window != nil
        animatesNextReconcile = false
        guard abs(clip.bounds.origin.y - targetY) > 0.5 else { return }
        let targetPoint = NSPoint(x: clip.bounds.origin.x, y: targetY)
        if shouldAnimate {
            let animationGeneration = generation
            programmaticAnimationGeneration = animationGeneration
            isProgrammaticScroll = true
            let finish: @MainActor @Sendable () -> Void = { [weak self, weak scrollView, weak clip] in
                guard let self, let scrollView, let clip,
                      self.scrollView === scrollView, self.generation == animationGeneration,
                      self.programmaticAnimationGeneration == animationGeneration else { return }
                self.programmaticAnimationGeneration = nil
                self.isProgrammaticScroll = true
                scrollView.reflectScrolledClipView(clip)
                self.lastObservedOrigin = clip.bounds.origin
                self.lastObservedDocumentHeight = scrollView.documentView?.bounds.height ?? self.lastObservedDocumentHeight
                self.isProgrammaticScroll = false
                // Catch up once if streaming changed the target during the animation.
                self.contentChanged()
            }
            NSAnimationContext.runAnimationGroup { context in
                context.duration = MacDesignTokens.Motion.selection
                context.timingFunction = CAMediaTimingFunction(name: .easeOut)
                clip.animator().setBoundsOrigin(targetPoint)
            } completionHandler: {
                Task { @MainActor in finish() }
            }
            lastObservedOrigin = clip.bounds.origin
            lastObservedDocumentHeight = document.bounds.height
            isProgrammaticScroll = false
        } else {
            isProgrammaticScroll = true
            defer {
                lastObservedOrigin = clip.bounds.origin
                lastObservedDocumentHeight = document.bounds.height
                isProgrammaticScroll = false
            }
            clip.scroll(to: targetPoint)
            scrollView.reflectScrolledClipView(clip)
        }
    }

    private func invalidateLayout() {
        pendingLayout?.cancel()
        pendingLayout = nil
    }
}

nonisolated func macContinuousStatusAnimationEnabled(
    isActive: Bool,
    isVisible: Bool = true
) -> Bool {
    isActive && isVisible
}

struct MacTranscriptWindow {
    let messages: [MacChatMessage]
    let hasEarlierVisibleMessages: Bool
    let inspectedMessageCount: Int
}

enum MacTranscriptWindowPolicy {
    static func project(
        _ messages: [MacChatMessage],
        isRunning: Bool,
        visibleMessageLimit: Int
    ) -> MacTranscriptWindow {
        let limit = max(1, visibleMessageLimit)
        let byteBudget = max(160_000, limit * 8_000)
        let activeMessageID = isRunning ? messages.last?.id : nil
        var selected: [MacChatMessage] = []
        selected.reserveCapacity(min(limit, messages.count))
        var consumedBytes = 0
        var inspectedMessageCount = 0
        var hasEarlierVisibleMessages = false

        for message in messages.reversed() {
            inspectedMessageCount += 1
            guard macChatMessageIsVisible(
                message,
                isActive: message.id == activeMessageID
            ) else { continue }
            if selected.count >= limit {
                hasEarlierVisibleMessages = true
                break
            }
            let messageBytes = message.text.utf8.count
            if !selected.isEmpty, consumedBytes + messageBytes > byteBudget {
                hasEarlierVisibleMessages = true
                break
            }
            selected.append(message)
            consumedBytes += messageBytes
        }

        return MacTranscriptWindow(
            messages: selected.reversed(),
            hasEarlierVisibleMessages: hasEarlierVisibleMessages,
            inspectedMessageCount: inspectedMessageCount
        )
    }
}

struct MacCompactionSourceRequest: Equatable {
    let conversationID: String
    let messageID: UUID
    let compactionPartID: String
    let sourceItemIDs: [String]
    let sourceFingerprint: String

    func matches(conversationID: String, messages: [MacChatMessage]) -> Bool {
        guard self.conversationID == conversationID,
              let message = messages.first(where: { $0.id == messageID }) else { return false }
        return message.presentation?.renderedCompactionReferences.contains(where: { reference in
            reference.id == compactionPartID
                && reference.sourceItemIDs == sourceItemIDs
                && reference.sourceFingerprint == sourceFingerprint
        }) == true
    }
}

enum MacCompactionSourceNavigator {
    enum LoadError: Error {
        case snapshotChanged
    }

    struct Page: Equatable {
        let requestedBeforeOrdinal: Int64?
        let beforeOrdinal: Int64?
        let hasMore: Bool
        let messages: [MacChatMessage]
    }

    enum Outcome: Equatable {
        case found(messageID: UUID, page: Page)
        case end
        case stalled
        case snapshotChanged
        case readError
        case cancelled
    }

    static func targetMessageID(
        sourceItemIDs: [String],
        messages: [MacChatMessage]
    ) -> UUID? {
        let sourceIDs = Set(sourceItemIDs)
        return messages.first { message in
            guard let canonicalItemIDs = message.canonicalItemIDs else { return false }
            return !canonicalItemIDs.isDisjoint(with: sourceIDs)
        }?.id
    }

    static func locate(
        sourceItemIDs: [String],
        initialPage: Page,
        loadEarlier: (Int64) async throws -> Page
    ) async -> Outcome {
        var page = initialPage
        var requestedCursors = Set<Int64>()
        while true {
            if let target = targetMessageID(sourceItemIDs: sourceItemIDs, messages: page.messages) {
                return .found(messageID: target, page: page)
            }
            guard page.hasMore else { return .end }
            guard let cursor = page.beforeOrdinal,
                  requestedCursors.insert(cursor).inserted,
                  page.requestedBeforeOrdinal == nil || cursor < page.requestedBeforeOrdinal! else {
                return .stalled
            }
            do {
                page = try await loadEarlier(cursor)
            } catch LoadError.snapshotChanged {
                return .snapshotChanged
            } catch is CancellationError {
                return .cancelled
            } catch {
                return .readError
            }
        }
    }
}

nonisolated enum MacVisibleRunStatePolicy {
    static func isRunning(
        internalIsRunning: Bool,
        activeConversationID: String?,
        terminalObservedConversationIDs: Set<String>
    ) -> Bool {
        guard internalIsRunning, let activeConversationID else { return false }
        return !terminalObservedConversationIDs.contains(activeConversationID)
    }
}

enum MacContextSnapshotPublicationPolicy {
    static func shouldPublish(
        current: MacConversationContextSnapshot?,
        next: MacConversationContextSnapshot
    ) -> Bool {
        guard let current else { return true }
        guard current != next else { return false }
        // Context occupancy may be coalesced; provider cache evidence is an
        // independent metric and must never wait for an occupancy bucket change.
        guard current.conversationCacheUsage == next.conversationCacheUsage,
              current.cacheUsage == next.cacheUsage,
              current.cachedInputTokens == next.cachedInputTokens,
              current.cacheWriteInputTokens == next.cacheWriteInputTokens,
              current.promptCacheDiagnostic == next.promptCacheDiagnostic,
              current.measurement == next.measurement,
              current.promptCacheMeasurement == next.promptCacheMeasurement else {
            return true
        }
        guard current.breakdown == next.breakdown,
              current.contextWindowTokens == next.contextWindowTokens,
              current.promptTokenLimit == next.promptTokenLimit,
              current.isEstimated == next.isEstimated else {
            return true
        }
        return usageBucket(current) != usageBucket(next)
    }

    private static func usageBucket(_ snapshot: MacConversationContextSnapshot) -> Int {
        let window = max(1, snapshot.contextWindowTokens)
        return Int(
            (Double(max(0, snapshot.usedTokens)) / Double(window) * 1_000)
                .rounded(.down)
        )
    }
}

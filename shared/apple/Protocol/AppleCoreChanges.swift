// SPDX-License-Identifier: AGPL-3.0-only
// What changed in Core, by topic. Core decides which stored records affect
// which topic, so a page names the topics it shows and never tracks writers.
import Foundation
import SwiftUI

/// Same names as `ChangeTopic` in nola-types.
nonisolated enum AppleCoreTopic: String, CaseIterable, Sendable {
    case conversations, activity, models, memory, automations, agents, capabilities
    case goals, notifications, devices, channels, permissions, settings, updates
    case conversationState = "conversation_state"
    case dataSources = "data_sources"
}

@MainActor
final class AppleCoreChanges {
    static let shared = AppleCoreChanges()

    /// Posted by the runtimes after a command that may have written.
    nonisolated static let didWrite = Notification.Name("nola.core.didWrite")

    private nonisolated struct Page: Decodable, Sendable {
        let cursor: String
        let reset: Bool
        let topics: [String]
    }

    private static let pollInterval: Duration = .milliseconds(1_500)
    private static let retryInterval: Duration = .seconds(5)

    private var counts: [String: Int] = [:]
    private var cursor: String?
    private var listeners: [UUID: AsyncStream<Void>.Continuation] = [:]
    private var reader: Task<Void, Never>?
    private var wake: AsyncStream<Void>.Continuation?
    private var writeObserver: NSObjectProtocol?

    private init() {
        writeObserver = NotificationCenter.default.addObserver(forName: Self.didWrite, object: nil, queue: nil) { _ in
            // Never deliver on `.main`: posting would then wait for the main
            // thread, which can itself be waiting for the writer.
            Task { @MainActor in _ = AppleCoreChanges.shared.wake?.yield() }
        }
    }

    /// Changes seen so far for these topics. Compare it to find missed changes.
    func version(of topics: Set<AppleCoreTopic>) -> Int {
        topics.reduce(0) { $0 + (counts[$1.rawValue] ?? 0) }
    }

    /// One element per batch of changes. Reading stops when nobody listens. The
    /// cursor is kept, so a page that returns still learns what it missed.
    func updates() -> AsyncStream<Void> {
        let id = UUID()
        let (stream, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        listeners[id] = continuation
        continuation.onTermination = { _ in Task { @MainActor in AppleCoreChanges.shared.remove(id) } }
        if reader == nil { start() }
        return stream
    }

    private func remove(_ id: UUID) {
        listeners[id] = nil
        guard listeners.isEmpty else { return }
        reader?.cancel()
        reader = nil
        wake?.finish()
        wake = nil
    }

    private func start() {
        let (writes, continuation) = AsyncStream<Void>.makeStream(bufferingPolicy: .bufferingNewest(1))
        wake = continuation
        reader = Task { [weak self] in
            var write = writes.makeAsyncIterator()
            while !Task.isCancelled {
                guard let self else { return }
                let read = await self.read()
                guard !Task.isCancelled else { return }
                // A write from this app wakes at once. The timer covers agent
                // runs and other processes that share the same store.
                let timer = Task {
                    try? await Task.sleep(for: read ? Self.pollInterval : Self.retryInterval)
                    if !Task.isCancelled { continuation.yield() }
                }
                _ = await write.next()
                timer.cancel()
            }
        }
    }

    private func read() async -> Bool {
        let since = cursor
        let page = await Task.detached(priority: .utility) { try? Self.fetch(since: since) }.value
        guard let page else { return false }
        guard !Task.isCancelled else { return true }
        cursor = page.cursor
        guard since != nil else { return true }
        // A restored store starts a new sequence, so everything may differ.
        let changed = page.reset ? AppleCoreTopic.allCases.map(\.rawValue) : page.topics
        guard !changed.isEmpty else { return true }
        for topic in changed { counts[topic, default: 0] += 1 }
        for listener in listeners.values { listener.yield() }
        return true
    }

    private nonisolated static func fetch(since cursor: String?) throws -> Page? {
        let command = AppleDynamicRPCCommand(type: "changes_since", ["cursor": cursor])
        #if os(macOS)
        return try MacApplicationPort.shared.executeCommand(command)
        #else
        return try IOSApplicationRuntime.shared?.executeCommand(command)
        #endif
    }
}

private struct AppleCoreChangeModifier: ViewModifier {
    let topics: Set<AppleCoreTopic>
    let refresh: @MainActor () -> Void
    #if os(macOS)
    // A visible NSHostingView can have no SwiftUI scene and report .background.
    // Let SwiftUI cancel its subscription when the view actually disappears.
    private var paused: Bool { false }
    #else
    @Environment(\.scenePhase) private var scenePhase
    private var paused: Bool { scenePhase == .background }
    #endif
    @State private var seen: Int?

    func body(content: Content) -> some View {
        content.task(id: paused) {
            guard !paused else { return }
            let changes = AppleCoreChanges.shared
            let updates = changes.updates()
            catchUp(changes)
            for await _ in updates { catchUp(changes) }
        }
    }

    private func catchUp(_ changes: AppleCoreChanges) {
        let version = changes.version(of: topics)
        defer { seen = version }
        if let seen, seen != version { refresh() }
    }
}

extension View {
    /// Runs `refresh` when one of `topics` changed, and once on return when it
    /// changed in between. The first load stays with the page. `refresh` must
    /// keep the current content and any draft until new data arrives.
    func onCoreChange(_ topics: Set<AppleCoreTopic>, refresh: @escaping @MainActor () -> Void) -> some View {
        modifier(AppleCoreChangeModifier(topics: topics, refresh: refresh))
    }
}

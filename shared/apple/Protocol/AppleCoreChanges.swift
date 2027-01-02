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

/// A conversation that works by itself, or waits for the person. Core finds and words it.
nonisolated struct AppleLiveChat: Decodable, Hashable, Sendable {
    let waiting: Bool
    let text: String
}

/// What conversation lists mark on their rows, by conversation. A view that
/// reads it is drawn again when it changes.
@MainActor
@Observable
final class AppleLiveChats {
    static let shared = AppleLiveChats()
    fileprivate(set) var chats: [String: AppleLiveChat] = [:]

    private init() {}

    subscript(id: String) -> AppleLiveChat? { chats[id] ?? chats[id.lowercased()] }

    /// What a closed group or a hidden list shows. A chat that needs the person comes first.
    func summary(of ids: some Sequence<String>) -> AppleLiveChat? {
        let live = ids.compactMap { self[$0] }
        return live.first(where: \.waiting) ?? live.first
    }

    func waiting(except id: String?) -> AppleLiveChat? {
        // An app can write an identifier in capitals.
        chats.first { $0.value.waiting && $0.key.caseInsensitiveCompare(id ?? "") != .orderedSame }?.value
    }
}

/// Takes the place of a preview line while a conversation works or waits.
struct AppleLiveLine: View {
    let chat: AppleLiveChat

    var body: some View {
        HStack(spacing: 6) {
            AppleLiveDot(chat: chat)
            Text(verbatim: chat.text).foregroundStyle(chat.waiting ? AnyShapeStyle(Color("NolaWarning")) : AnyShapeStyle(.secondary)).lineLimit(1)
        }
    }
}

struct AppleLiveDot: View {
    #if os(macOS)
    private static let running = MacDesignColor.info
    #else
    private static let running = DesignTokens.infoColor
    #endif
    let chat: AppleLiveChat

    var body: some View {
        Image(systemName: "circle.fill").font(.system(size: 7))
            .foregroundStyle(chat.waiting ? Color("NolaWarning") : Self.running)
            .symbolEffect(.pulse, options: .repeating, isActive: !chat.waiting)
            .accessibilityHidden(true)
    }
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
        let live: [String: AppleLiveChat]?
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
        let since = cursor, locale = ComposerCommand.locale
        let page = await Task.detached(priority: .utility) { try? Self.fetch(since: since, locale: locale) }.value
        guard let page else {
            AppleLiveChats.shared.chats = [:]
            return false
        }
        guard !Task.isCancelled else { return true }
        cursor = page.cursor
        let live = page.live ?? [:]
        if AppleLiveChats.shared.chats != live { AppleLiveChats.shared.chats = live }
        // A restored store starts a new sequence, so everything may differ. The first answer
        // names what changed moments ago, perhaps after a page had begun to read.
        let changed = since != nil && page.reset ? AppleCoreTopic.allCases.map(\.rawValue) : page.topics
        guard !changed.isEmpty else { return true }
        for topic in changed { counts[topic, default: 0] += 1 }
        for listener in listeners.values { listener.yield() }
        return true
    }

    private nonisolated static func fetch(since cursor: String?, locale: String) throws -> Page? {
        let command = AppleDynamicRPCCommand(type: "changes_since", ["cursor": cursor, "locale": locale])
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

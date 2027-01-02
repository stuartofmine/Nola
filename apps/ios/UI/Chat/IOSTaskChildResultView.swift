// SPDX-License-Identifier: AGPL-3.0-only
// The conversation of a task that the agent handed out. It is only read here; its own agent answers in it.
import SwiftUI

struct IOSTaskChildResultView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.scenePhase) private var scenePhase
    let source: IOSTaskConversation
    let running: Bool
    @State private var messages: [ChatMessage] = []
    @State private var title = ""
    @State private var beforeOrdinal: Int64?
    @State private var hasMore = false
    @State private var loading = false
    @State private var failure: String?

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 20) {
                Text(String(localized: "Task conversation · Read only"))
                    .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity)
                if hasMore {
                    Button(String(localized: "Load earlier messages")) { Task { await load(earlier: true) } }
                        .buttonStyle(NolaSecondaryButtonStyle()).disabled(loading).frame(maxWidth: .infinity)
                }
                ForEach(messages, id: \.id) { message in
                    ChatBubble(conversationID: nil, message: message, isLatestAssistant: false,
                        isStreaming: running && message.id == messages.last?.id, surfaceInteractionsEnabled: false,
                        readOnlyHistoryOwner: source.child)
                }
                if loading && messages.isEmpty { ProgressView().frame(maxWidth: .infinity) }
                if let failure {
                    NolaProblemNotice(text: failure) {
                        Button(String(localized: "common.retry")) { Task { await load(earlier: false) } }
                    }
                    .accessibilityIdentifier("chat.task.result.error")
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 20)
        }
        .defaultScrollAnchor(running ? .bottom : .top)
        .background(DesignTokens.backgroundColor)
        .navigationTitle(title.isEmpty ? String(localized: "Task result") : title)
        .navigationBarTitleDisplayMode(.inline)
        .accessibilityIdentifier("chat.task.result.readOnly")
        .task(id: "\(source.child):\(running):\(scenePhase == .active)") {
            await load(earlier: false)
            // The task works on, here or on the paired computer.
            while running, scenePhase == .active, !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(3)) } catch { return }
                await load(earlier: false)
            }
        }
    }

    @MainActor private func load(earlier: Bool) async {
        guard !loading else { return }
        loading = true
        defer { loading = false }
        do {
            let window = try await container.chatManager.loadTaskConversation(source, beforeOrdinal: earlier ? beforeOrdinal : nil)
            try Task.checkCancellation()
            if earlier || messages.isEmpty {
                beforeOrdinal = window.beforeOrdinal; hasMore = window.hasMore
            }
            // The newest page follows the task and keeps the older ones that were already read.
            let page = IOSConversationProjectionPresenter.messages(from: window.projection)
            let fresh = Set(page.map(\.id)), kept = messages.filter { !fresh.contains($0.id) }
            let next = earlier ? page + kept : kept + page
            if messages != next { messages = next }
            title = window.projection.title
            failure = nil
        } catch is CancellationError {
        } catch { failure = error.localizedDescription }
    }
}

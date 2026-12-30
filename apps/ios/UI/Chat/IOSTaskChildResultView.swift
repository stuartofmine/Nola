// SPDX-License-Identifier: AGPL-3.0-only
// Read-only inspection of a Core-verified task child; the parent remains selected.
import SwiftUI

struct IOSTaskChildResultView: View {
    @EnvironmentObject private var container: ServiceContainer
    let destination: AppleTaskChildDestination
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
                    .font(.caption).foregroundStyle(.secondary)
                if hasMore {
                    Button(String(localized: "Load earlier messages")) {
                        Task { await load(earlier: true) }
                    }.disabled(loading).frame(minHeight: 44)
                }
                ForEach(messages, id: \.id) { message in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(message.role == .user ? String(localized: "Task instructions") : String(localized: "Assistant"))
                            .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                        if !message.thinking.isEmpty {
                            DisclosureGroup(String(localized: "Reasoning")) {
                                ChatMarkdownView(content: message.thinking)
                            }
                            .disclosureGroupStyle(NolaRowDisclosureStyle())
                            .font(.callout).foregroundStyle(.secondary)
                        }
                        ForEach(message.compactionNotes) { note in
                            Text(verbatim: note.title).font(.footnote).foregroundStyle(.secondary)
                        }
                        if !message.content.isEmpty { ChatMarkdownView(content: message.content) }
                        if !message.hostToolEvents.isEmpty {
                            let tools = message.toolsByCallID
                            ForEach(message.hostToolEvents) { event in
                                HostToolActivityHeader(events: [event], parts: tools[event.id].map { [.tool($0)] } ?? [],
                                    currentToolCallID: event.id, hasPendingUserQuestion: false,
                                    hasPendingPermission: false, isLive: message.isCanonicalLive, standalone: true)
                            }
                        }
                    }.frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityElement(children: .contain)
                        .accessibilityIdentifier("chat.task.result.\(message.role == .assistant ? "assistant" : "instructions").\(message.id.uuidString)")
                }
                if loading && messages.isEmpty { ProgressView().frame(maxWidth: .infinity) }
                if let failure {
                    Text(failure).font(.callout).foregroundStyle(.secondary)
                        .accessibilityIdentifier("chat.task.result.error")
                    Button(String(localized: "common.retry")) { Task { await load(earlier: false) } }
                        .frame(minHeight: 44)
                }
            }.padding(20).textSelection(.enabled)
        }
        .background(DesignTokens.backgroundColor)
        .navigationTitle(title.isEmpty ? String(localized: "Task result") : title)
        .navigationBarTitleDisplayMode(.inline)
        .accessibilityIdentifier("chat.task.result.readOnly")
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Button { Task { await load(earlier: false) } } label: {
                    Image(systemName: "arrow.clockwise").frame(minWidth: 44, minHeight: 44)
                }.disabled(loading).accessibilityLabel(String(localized: "Refresh"))
            }
        }
        .task(id: destination) { await load(earlier: false) }
    }

    @MainActor private func load(earlier: Bool) async {
        guard !loading else { return }
        loading = true
        defer { loading = false }
        do {
            let result = try await container.chatManager.loadTaskChildWindow(destination,
                beforeOrdinal: earlier ? beforeOrdinal : nil)
            try Task.checkCancellation()
            if earlier {
                let existing = Set(messages.map(\.id))
                messages = result.messages.filter { !existing.contains($0.id) } + messages
            } else { messages = result.messages }
            title = result.window.projection.title
            beforeOrdinal = result.window.beforeOrdinal
            hasMore = result.window.hasMore
            failure = nil
        } catch is CancellationError {
            // Navigation away leaves the parent draft and execution unchanged.
        } catch { failure = error.localizedDescription }
    }
}

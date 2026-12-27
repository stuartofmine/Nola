// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// The writer uses Foundation UUIDs. Reading uses the exact case-sensitive Core key.
struct IOSReadOnlyConversationHistory: View {
    struct Selection: Identifiable { let id: String }
    let selection: Selection
    let runtime: IOSApplicationRuntime
    @Environment(\.dismiss) private var dismiss
    @State private var actions = IOSConversationActions()
    @State private var messages: [ChatMessage] = []
    @State private var title = ""
    @State private var beforeOrdinal: Int64?
    @State private var loaded = false
    @State private var loading = false
    @State private var error: String?
    private var isAutomation: Bool { AppleActivityConversation.isAutomation(selection.id) }

    var body: some View {
        NavigationStack {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 18) {
                    if let error {
                        Text(error).foregroundStyle(.primary)
                        Button("common.retry") { Task { await load() } }
                            .frame(minHeight: 44)
                    } else if (loading || !loaded) && messages.isEmpty {
                        ProgressView().frame(maxWidth: .infinity)
                    } else if beforeOrdinal != nil {
                        Button("chat.history.loadEarlier") { Task { await load() } }
                            .disabled(loading)
                            .frame(maxWidth: .infinity, minHeight: 44)
                    } else if messages.isEmpty {
                        Text(isAutomation
                            ? String(localized: "activity.automationNoMessages")
                            : String(localized: "chat.history.no_messages"))
                            .frame(maxWidth: .infinity, alignment: .center)
                    }
                    ForEach(messages) { message in
                        ChatBubble(conversationID: nil, message: message, isLatestAssistant: false,
                            isStreaming: false, isRetrieving: false, pendingHostPermissionRequest: nil,
                            onHostPermissionDecision: { _, _ in }, surfaceInteractionsEnabled: false,
                            readOnlyHistoryOwner: selection.id)
                    }
                }
                .padding(20)
            }
            .background(DesignTokens.chatBackgroundColor)
            .navigationTitle(title.isEmpty && isAutomation ? String(localized: "activity.automationTabFallback") : title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                if loaded && !actions.locked {
                    ToolbarItem(placement: .topBarLeading) {
                        Menu { IOSConversationActionButtons(actions: actions, allowsSideQuestion: false) } label: {
                            Label("chat.more_settings.title", systemImage: "ellipsis.circle")
                        }
                        .accessibilityIdentifier("chat.history.more")
                    }
                }
                ToolbarItem(placement: .confirmationAction) { Button(L10n.done) { dismiss() } }
            }
            .safeAreaInset(edge: .bottom) {
                Text(isAutomation
                    ? String(localized: "activity.automationReadOnly")
                    : String(localized: "chat.history.otherClientReadOnly"))
                    .font(.footnote)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .frame(maxWidth: .infinity).padding(12).background(DesignTokens.backgroundColor)
            }
            .accessibilityIdentifier("chat.history.exactReader")
            .disabled(actions.locked)
            .allowsHitTesting(!actions.locked)
            .accessibilityHidden(actions.locked)
            .blur(radius: actions.locked ? 16 : 0)
            .overlay {
                if actions.locked { IOSLockedConversation { dismiss() } }
            }
            .modifier(IOSConversationActionPresentation(actions: actions))
            .task(id: selection.id) { await actions.observe(.local(runtime, selection.id)) }
            .task { await load() }
        }
    }

    private func load() async {
        guard !loading else { return }
        loading = true
        error = nil
        defer { loading = false }
        let owner = selection.id, before = beforeOrdinal, runtime = runtime
        do {
            let window = try await Task.detached {
                try runtime.loadConversationProjectionWindowV1(id: owner, beforeOrdinal: before,
                    limit: 40, contentByteLimit: 512_000)
            }.value
            try Task.checkCancellation()
            guard IOSCommittedAssistantProjection.sameConversation(window.projection.conversationID, owner) else { throw IOSApplicationRuntimeError.invalidResponse }
            if window.hasMore {
                guard let next = window.beforeOrdinal, before.map({ next < $0 }) ?? true else {
                    throw IOSApplicationRuntimeError.invalidResponse
                }
            }
            let known = Set(messages.map(\.id))
            let earlier = IOSConversationProjectionPresenter.messages(from: window.projection).filter { !known.contains($0.id) }
            messages.insert(contentsOf: earlier, at: 0)
            beforeOrdinal = window.hasMore ? window.beforeOrdinal : nil
            title = IOSConversationTitlePresentationPolicy.displayTitle(window.projection.title,
                conversationID: owner, fallback: L10n.chatConversationDefaultTitle)
            loaded = true
        } catch is CancellationError {
            return
        } catch {
            self.error = isAutomation ? String(localized: "activity.automationUnavailable") : error.localizedDescription
        }
    }
}

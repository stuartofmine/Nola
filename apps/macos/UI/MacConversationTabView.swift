// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// The conversation of a task that the agent handed out, here or on a paired computer.
struct MacTaskConversation: Hashable, Sendable {
    let id, conversationID, parentID, title: String
}

/// A conversation that is only read here, in a tab of the main window: a run of an automation, or a task of the agent.
struct MacConversationTabView: View {
    struct Status: Equatable { let text, tone: String; let isRunning: Bool }

    let conversationID: String
    let fallbackTitle: String
    /// A task has its state from the conversation that handed it out. A run of an automation says it itself.
    var task: Status? = nil
    var isTask = false
    let onBack: () -> Void
    var onContinueInChat: ((String) -> Void)? = nil
    @Environment(\.locale) private var locale
    @State private var history: MacConversationWindowModel
    @State private var failed = false
    @State private var branching = false
    @State private var branchError: String?
    @State private var operation = Operation.latest
    @State private var requestID = 0

    private enum Operation { case latest, earlier, refresh }

    init(conversationID: String, fallbackTitle: String, history: MacConversationWindowModel, task: Status? = nil, isTask: Bool = false,
         onBack: @escaping () -> Void, onContinueInChat: ((String) -> Void)? = nil) {
        self.conversationID = conversationID
        self.fallbackTitle = fallbackTitle
        self._history = State(initialValue: history)
        (self.task, self.isTask) = (task, isTask)
        self.onBack = onBack
        self.onContinueInChat = onContinueInChat
    }

    private var relayLabel: AppleRelayText { AppleRelayText(locale) }

    private var displayTitle: String {
        if let title = history.window?.projection.title.trimmingCharacters(in: .whitespacesAndNewlines),
           !title.isEmpty {
            return title
        }
        let trimmed = fallbackTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? (isTask ? String(localized: "Task") : relayLabel("connections.automationTabFallback")) : trimmed
    }

    private var status: Status? {
        if isTask { return task }
        let key: String.LocalizationValue
        switch history.window?.projection.activeRun?.state {
        case .pending: key = "activity.status.queued"
        case .running: key = "activity.status.running"
        case .waitingForInput: key = "activity.status.waiting_input"
        case .waitingForPermission: key = "activity.tab.attention"
        case .completed, .sealed, .cancelled, .failed, nil: return nil
        }
        return .init(text: String(localized: key), tone: "active", isRunning: true)
    }

    private var isRunning: Bool { status?.isRunning == true }
    private var unavailable: String {
        isTask ? String(localized: "Couldn’t load the messages of this task") : relayLabel("connections.automationUnavailable")
    }

    var body: some View {
        VStack(spacing: 0) {
            header
            Divider()
            if let branchError, !branchError.isEmpty {
                MacInlineNotice(message: branchError, kind: .failure)
                    .padding(.horizontal, 28)
                    .padding(.top, 12)
            }
            if failed && !history.messages.isEmpty {
                MacInlineNotice(message: unavailable, kind: .failure,
                                actionTitle: String(localized: "common.retry"), action: { request(operation) })
                    .padding(.horizontal, 28)
                    .padding(.top, 12)
            }
            if !history.messages.isEmpty {
                MacTranscriptView(
                    conversationID: conversationID,
                    messages: history.messages,
                    isRunning: isRunning && !history.isViewingHistory,
                    liveActivities: [],
                    searchText: "",
                    bottomClearance: 24,
                    hasEarlierStoredMessages: history.hasEarlierMessages,
                    isViewingHistory: history.isViewingHistory,
                    isLoadingHistoryPage: history.isLoading,
                    onLoadEarlierHistory: { request(.earlier) },
                    onReturnToLatestHistory: { request(.latest) },
                    readLocalSource: { true },
                    permitsFollowupUIActions: false
                )
                .environment(\.macTranscriptReadOnly, true)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if failed {
                ContentUnavailableView {
                    Label(unavailable, systemImage: "exclamationmark.circle")
                } actions: {
                    Button("common.retry") { request(operation) }
                        .buttonStyle(MacActionButtonStyle())
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if history.window == nil || isRunning {
                MacConversationLoadingView()
            } else {
                ContentUnavailableView {
                    Label(isTask ? String(localized: "No messages yet") : relayLabel("connections.automationNoMessages"), systemImage: symbol)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MacDesignColor.canvas)
        .task(id: "\(requestID):\(task?.isRunning == true)") { await readAndFollow() }
    }

    private var symbol: String { isTask ? "arrow.triangle.branch" : "clock.arrow.circlepath" }

    private var header: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(MacDesignColor.brand)
                .frame(width: 36, height: 36)
                .background(MacDesignColor.brand.opacity(0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 8) {
                    Text(displayTitle)
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if let status {
                        Text(verbatim: status.text)
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(dispatchTone(status.tone))
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(dispatchTone(status.tone).opacity(0.12), in: Capsule())
                    }
                }
                Text(isTask ? String(localized: "Task conversation · Read only") : relayLabel("connections.automationReadOnly"))
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 8)
            Button(action: onBack) {
                Label(isTask ? String(localized: "Back to Chat") : relayLabel("connections.backToAutomations"), systemImage: "arrow.uturn.backward")
                    .font(.system(size: 14, weight: .medium))
            }
            .buttonStyle(MacActionButtonStyle())
            if !history.messages.isEmpty, onContinueInChat != nil {
                Button {
                    continueInChat()
                } label: {
                    Label(String(localized: "Continue in Chat"), systemImage: "bubble.left.and.bubble.right")
                        .font(.system(size: 14, weight: .medium))
                }
                .buttonStyle(.nolaProminent)
                .disabled(branching)
                .accessibilityIdentifier("automation.session.continueInChat")
            }
            Button { request(.refresh) } label: {
                Label(AppleWorkerText(locale)("refresh"), systemImage: "arrow.clockwise")
                    .font(.system(size: 14, weight: .medium))
            }
            .buttonStyle(MacActionButtonStyle())
            .disabled(history.isLoading)
        }
        .frame(maxWidth: 1040)
        .padding(.horizontal, 28)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .center)
        .background(MacDesignColor.canvas)
    }

    private func continueInChat() {
        guard !branching, let onContinueInChat else { return }
        branching = true
        branchError = nil
        let sourceID = conversationID
        Task { @MainActor in
            defer { branching = false }
            do {
                let nextID = try await Task.detached {
                    try MacApplicationPort.shared.branchConversation(sourceID)
                }.value
                onContinueInChat(nextID)
            } catch {
                branchError = error.localizedDescription
            }
        }
    }

    private func request(_ action: Operation) {
        operation = action
        requestID &+= 1
    }

    private func readAndFollow() async {
        failed = false
        do {
            // These conversations are deliberately not in the chat directory.
            // Read the selected Core window directly and subscribe only while the run is active.
            switch operation {
            case .earlier:
                try await history.loadEarlier()
            case .refresh where history.window != nil:
                _ = try await history.refreshIfChanged()
            case .latest, .refresh:
                try await history.select(conversationID: conversationID)
            }
            while !Task.isCancelled, !history.isViewingHistory, isRunning {
                if history.isLoading {
                    try await Task.sleep(for: .milliseconds(120))
                    continue
                }
                _ = try await history.refreshIfChanged(waitMilliseconds: 1_500, coalescingMilliseconds: 80)
            }
        } catch is CancellationError {
            return
        } catch {
            guard !Task.isCancelled else { return }
            failed = true
        }
    }
}

/// Opens the conversation of a task, and shows the state that the chat it belongs to has for it.
struct MacTaskTab: View {
    let model: MacWorkspaceModel
    let task: MacTaskConversation
    let onBack: () -> Void
    @State private var history: MacConversationWindowModel?
    @State private var status: MacConversationTabView.Status?
    @State private var failure: String?
    @State private var changes = 0

    var body: some View {
        Group {
            if let history {
                MacConversationTabView(conversationID: task.conversationID, fallbackTitle: task.title, history: history,
                                       task: status, isTask: true, onBack: onBack)
            } else if let failure {
                ContentUnavailableView {
                    Label(failure, systemImage: "exclamationmark.circle")
                } actions: {
                    Button("common.retry", action: open).buttonStyle(MacActionButtonStyle())
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity).background(MacDesignColor.canvas)
            } else {
                MacConversationLoadingView().onAppear(perform: open)
            }
        }
        .task(id: changes) { await followStatus() }
        .onCoreChange([.activity]) { changes += 1 }
    }

    private func followStatus() async {
        while !Task.isCancelled {
            let entry = try? await model.inspectorProgress(conversationID: task.parentID).0
            guard !Task.isCancelled else { return }
            if let item = entry?.tasks.first(where: { $0.id == task.id }) {
                status = item.status_text.map { .init(text: $0, tone: item.tone ?? "", isRunning: item.isActive) }
                if !item.isActive { return }
            }
            do { try await Task.sleep(for: .seconds(3)) } catch { return }
        }
    }

    private func open() {
        do { (history, failure) = (try model.taskConversationWindow(task), nil) } catch { failure = error.localizedDescription }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// Renders an automation execution conversation as a peer tab inside the main workspace
/// without spawning a new OS window or polluting the left sidebar conversation list.
struct MacAutomationSessionTabView: View {
    let conversationID: String
    let fallbackTitle: String
    let onBackToAutomations: () -> Void
    var onContinueInChat: ((String) -> Void)? = nil
    @Environment(\.locale) private var locale
    @State private var history: MacConversationWindowModel
    @State private var failed = false
    @State private var branching = false
    @State private var branchError: String?
    @State private var operation = Operation.latest
    @State private var requestID = 0

    private enum Operation { case latest, earlier, refresh }

    init(conversationID: String, fallbackTitle: String, history: MacConversationWindowModel,
         onBackToAutomations: @escaping () -> Void, onContinueInChat: ((String) -> Void)? = nil) {
        self.conversationID = conversationID
        self.fallbackTitle = fallbackTitle
        self._history = State(initialValue: history)
        self.onBackToAutomations = onBackToAutomations
        self.onContinueInChat = onContinueInChat
    }

    private var relayLabel: AppleRelayText { AppleRelayText(locale) }

    private var displayTitle: String {
        if let title = history.window?.projection.title.trimmingCharacters(in: .whitespacesAndNewlines),
           !title.isEmpty {
            return title
        }
        let trimmed = fallbackTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? relayLabel("connections.automationTabFallback") : trimmed
    }

    private var activeStatus: LocalizedStringKey? {
        switch history.window?.projection.activeRun?.state {
        case .pending: "activity.status.queued"
        case .running: "activity.status.running"
        case .waitingForInput: "activity.status.waiting_input"
        case .waitingForPermission: "activity.tab.attention"
        case .completed, .sealed, .cancelled, .failed, nil: nil
        }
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
                MacInlineNotice(message: relayLabel("connections.automationUnavailable"), kind: .failure,
                                actionTitle: String(localized: "common.retry"), action: { request(operation) })
                    .padding(.horizontal, 28)
                    .padding(.top, 12)
            }
            if !history.messages.isEmpty {
                MacTranscriptView(
                    conversationID: conversationID,
                    messages: history.messages,
                    isRunning: activeStatus != nil && !history.isViewingHistory,
                    liveActivities: [],
                    searchText: "",
                    bottomClearance: 24,
                    onSendTaskGuidance: { _, _, _ in },
                    onRequestTaskCancellation: { _, _ in },
                    hasEarlierStoredMessages: history.hasEarlierMessages,
                    isViewingHistory: history.isViewingHistory,
                    isLoadingHistoryPage: history.isLoading,
                    onLoadEarlierHistory: { request(.earlier) },
                    onReturnToLatestHistory: { request(.latest) },
                    onLocateCompactionSource: { await history.locateCompactionSource(request: $0) },
                    readLocalSource: { true },
                    permitsFollowupUIActions: false
                )
                .environment(\.macTranscriptReadOnly, true)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if failed {
                ContentUnavailableView {
                    Label(relayLabel("connections.automationUnavailable"), systemImage: "exclamationmark.circle")
                } actions: {
                    Button("common.retry") { request(operation) }
                        .buttonStyle(MacActionButtonStyle())
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if history.window == nil || activeStatus != nil {
                MacConversationLoadingView()
            } else {
                ContentUnavailableView {
                    Label(relayLabel("connections.automationNoMessages"), systemImage: "clock.arrow.circlepath")
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MacDesignColor.canvas)
        .task(id: requestID) { await readAndFollow() }
    }

    private var header: some View {
        HStack(spacing: 12) {
            Image(systemName: "clock.arrow.circlepath")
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
                    if let activeStatus {
                        Text(activeStatus)
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(MacDesignColor.brand)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.brand.opacity(0.12), in: Capsule())
                    }
                }
                Text(relayLabel("connections.automationReadOnly"))
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 8)
            Button(action: onBackToAutomations) {
                Label(relayLabel("connections.backToAutomations"), systemImage: "arrow.uturn.backward")
                    .font(.system(size: 14, weight: .medium))
            }
            .buttonStyle(MacActionButtonStyle())
            if !history.messages.isEmpty, onContinueInChat != nil {
                Button {
                    continueInChat()
                } label: {
                    Label(continueInChatLabel, systemImage: "bubble.left.and.bubble.right")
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

    private var continueInChatLabel: String {
        let lang = (locale.language.languageCode?.identifier ?? Locale.preferredLanguages.first ?? "en").lowercased()
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return "在對話中繼續" }
        if lang.hasPrefix("zh") { return "在对话中继续" }
        if lang.hasPrefix("ja") { return "チャットで続ける" }
        if lang.hasPrefix("ko") { return "대화에서 계속하기" }
        if lang.hasPrefix("de") { return "Im Chat fortsetzen" }
        if lang.hasPrefix("es") { return "Continuar en el chat" }
        if lang.hasPrefix("fr") { return "Continuer dans le chat" }
        if lang.hasPrefix("ru") { return "Продолжить в чате" }
        if lang.hasPrefix("pt") { return "Continuar no chat" }
        if lang.hasPrefix("ar") { return "المتابعة في المحادثة" }
        if lang.hasPrefix("it") { return "Continua nella chat" }
        if lang.hasPrefix("hi") { return "चैट में जारी रखें" }
        if lang.hasPrefix("id") || lang.hasPrefix("in") { return "Lanjutkan di Obrolan" }
        return "Continue in Chat"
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
            // Automation sessions are deliberately excluded from the chat directory.
            // Read the selected Core window directly and subscribe only while the run is active.
            switch operation {
            case .earlier:
                try await history.loadEarlier()
            case .refresh where history.window != nil:
                _ = try await history.refreshIfChanged()
            case .latest, .refresh:
                try await history.select(conversationID: conversationID)
            }
            while !Task.isCancelled, !history.isViewingHistory, activeStatus != nil {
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

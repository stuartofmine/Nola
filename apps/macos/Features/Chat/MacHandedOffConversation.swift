// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

private typealias MacHandoffSession = AppleHostHandoffSession<MacHandoffActions>

/// The selected computer and its credentials live only for the lifetime of
/// this sheet. Never register its chat in the local conversation repository.
@MainActor
private final class MacHandoffActions: AppleHandoffActions {
    let continuity = MacConversationContinuity()
    private var client: AppleHostConversationClient?

    func bindHandoff(_ client: AppleHostConversationClient?) {
        self.client = client
        continuity.question = nil
    }

    func ask(_ text: String, answered: (() -> Void)? = nil) {
        guard let client else { return }
        continuity.question = .init(owner: client.owner, source: .handoff(client), prompt: text, answered: answered)
    }

    static func render(_ row: AppleHostMessageWindow.Row, id: UUID) -> MacChatMessage {
        render(id: id, user: row.role == "user", text: row.content ?? "", timestamp: row.createdAtMs,
               status: row.status, reasoning: row.reasoning ?? "", tools: row.toolCalls ?? [],
               progress: row.status == "completed" ? row.replyProgress : nil, attribution: row.reply_attribution)
    }

    static func render(_ turn: AppleLiveTurnSnapshot) -> MacChatMessage {
        render(id: MacHandoffSession.liveID(turn.runID), user: false, text: turn.text,
               timestamp: turn.startedAtMs, status: "running", reasoning: turn.reasoning, tools: turn.toolCalls,
               progress: turn.replyProgress, attribution: turn.replyAttribution)
    }

    private static func render(id: UUID, user: Bool, text: String, timestamp: Int64?, status: String?,
                               reasoning: String, tools: [AppleLiveTurnToolCall], progress: AppleReplyProgress?,
                               attribution: AppleReplyAttribution?) -> MacChatMessage {
        let created = timestamp.map { Date(timeIntervalSince1970: Double($0) / 1_000) } ?? .now
        let parts = user ? nil : progress?.split(text)
        let body = parts?.answer ?? text
        var message = MacChatMessage(id: id, role: user ? .user : .assistant, text: body, createdAt: created)
        guard !user else { return message }
        let live = status == "running"
        message.replyAttribution = attribution
        message.deliveryState = status.flatMap(MacChatMessage.DeliveryState.init(rawValue:)) ?? .completed
        var presentation = MacAssistantPresentation()
        let trace = [reasoning, parts?.progress ?? ""].filter { !$0.isEmpty }.joined(separator: "\n\n")
        if !trace.isEmpty {
            presentation.upsertCoreThinking(partID: id.uuidString + "-reasoning", title: String(localized: "Thinking"),
                detail: trace, isComplete: !live || (progress.map { $0.activeReasoningStartUTF16 == nil }
                    ?? (!body.isEmpty || !tools.isEmpty)))
        }
        for tool in tools {
            let state: MacAssistantTrace.State
            switch tool.effectiveStatus {
            case "cancelled": state = .cancelled
            case "running": state = .running
            case "succeeded", "completed": state = .completed
            case "failed": state = .failed
            default: continue
            }
            presentation.upsertTool(externalID: tool.id, title: tool.name, detail: tool.summary ?? "", state: state,
                                    arguments: MacHandoffSession.json(tool.arguments), result: tool.summary)
        }
        if !body.isEmpty {
            let node = MacAssistantTextNode(id: id, blockID: id, kind: .markdownBlock, text: body)
            if live { presentation.updateMutableTextNode(node) }
            else { presentation.append([node]) }
        }
        presentation.isComplete = !live
        message.presentation = presentation
        return message
    }
}

struct MacHandedOffConversation: View {
    let host: AppleContinuityHost
    let storeEpoch: String?
    let row: AppleHostConversation
    let onReturn: () -> Void
    @Environment(\.locale) private var locale
    @State private var session = MacHandoffSession()
    @State private var confirmDiscard = false
    @State private var exportProblem: String?

    private var copy: AppleContinuityText { .init(locale) }
    private var title: String { row.displayTitle ?? copy("untitled") }
    private var working: Bool { session.starting || session.releasing }

    var body: some View {
        @Bindable var continuity = session.actions.continuity
        VStack(spacing: 0) {
            if session.active {
                header
                Divider()
                MacHandedOffTranscriptHost(session: session, rowID: row.id)
                MacHandedOffComposerHost(session: session, rowID: row.id, exportProblem: $exportProblem)
            } else if working {
                ProgressView(copy(session.releasing ? "releasing" : "takingOver"))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if let reason = session.failure {
                failure(reason)
            } else {
                confirmation
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .interactiveDismissDisabled(session.active || working || !session.draft.isEmpty)
        .sheet(item: $continuity.question) { MacSideQuestionSheet(item: $0) }
        .alert(copy("discardDraft"), isPresented: $confirmDiscard) {
            Button("Cancel", role: .cancel) {}
            if session.active {
                Button(copy("discardAndRelease"), role: .destructive) { leave() }
            } else {
                Button("Discard", role: .destructive, action: onReturn)
            }
        } message: {
            if session.active { Text(verbatim: copy("releaseHint")) }
        }
        .onChange(of: host.stillSelected) { _, valid in
            if !valid { session.end(reason: "hostChanged") }
        }
        .onDisappear { session.end() }
    }

    private func leave() {
        guard session.active || session.returnUnconfirmed else { onReturn(); return }
        Task { if await session.release() { onReturn() } }
    }

    private var confirmation: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    Text(verbatim: copy("confirmTitle")).font(.title2.bold())
                    VStack(alignment: .leading, spacing: 12) {
                        Label(host.displayName, systemImage: "desktopcomputer").font(.headline)
                        Text(verbatim: title).font(.title3.weight(.semibold)).textSelection(.enabled)
                        if !row.summary.isEmpty { Text(verbatim: row.summary) }
                        Divider()
                        if let date = row.changedAt {
                            LabeledContent(copy("recent")) { Text(date, format: .dateTime.year().month().day().hour().minute()) }
                        }
                        LabeledContent(copy("conversationID")) {
                            Text(verbatim: row.id).font(.callout.monospaced()).textSelection(.enabled)
                        }
                    }
                    .padding(18).background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14))
                    Label(copy("desktopConfirm"), systemImage: "lock").fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(24)
            }
            .defaultScrollAnchor(.center, for: .alignment)
            .scrollBounceBehavior(.basedOnSize)
            HStack {
                Spacer()
                Button("Cancel", action: onReturn).keyboardShortcut(.cancelAction)
                    .accessibilityIdentifier("chat.handoff.cancel")
                Button(copy("takeOver")) {
                    Task { await session.acquire(host: host, storeEpoch: storeEpoch, row: row) }
                }
                .buttonStyle(.nolaProminent).accessibilityIdentifier("chat.handoff.confirm")
            }.controlSize(.large).padding(20)
        }
    }

    @ViewBuilder private func failure(_ reason: String) -> some View {
        VStack(spacing: 16) {
            Image(systemName: reason == "locked" ? "lock" : "exclamationmark.circle").font(.largeTitle)
            Text(verbatim: title).font(.headline).lineLimit(2)
            Text(verbatim: copy(reason)).multilineTextAlignment(.center)
            if !session.draft.isEmpty {
                ScrollView { Text(verbatim: session.draft).textSelection(.enabled) }
                    .padding(12).background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 10))
            }
            HStack {
                Button(copy("chooseOther")) {
                    if !session.draft.isEmpty { confirmDiscard = true }
                    else { onReturn() }
                }
                if session.returnUnconfirmed {
                    Button(copy("retry"), action: leave).buttonStyle(.nolaProminent)
                }
            }
        }.padding(24)
    }

    private var header: some View {
        HStack(spacing: 12) {
            Image(systemName: "desktopcomputer").font(.title2)
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: title).font(.headline).lineLimit(1)
                Text(verbatim: copy("inControl") + " · " + host.displayName).font(.callout).lineLimit(2)
            }
            Spacer(minLength: 8)
            Menu {
                let actions = session.actions.continuity
                let copyTitle = actions.copiedOwner == row.id ? copy("copiedID") : copy("copyID")
                Button(copyTitle) { actions.copy(row.id) }
                Button(copy("export")) {
                    guard let client = session.client else { return }
                    actions.export(owner: row.id, title: title, source: .handoff(client), locale: locale) { error in
                        exportProblem = error
                    }
                }.disabled(actions.showingExport)
            } label: {
                Image(systemName: "ellipsis.circle").font(.title3)
            }
            .menuStyle(.borderlessButton).menuIndicator(.hidden).fixedSize()
            .accessibilityLabel(copy("actions")).accessibilityIdentifier("chat.handoff.actions")
            Button(copy("release")) {
                if session.draft.isEmpty { leave() }
                else { confirmDiscard = true }
            }.help(copy("releaseHint")).accessibilityIdentifier("chat.handoff.release")
        }.padding(18)
    }

}

/// Isolated transcript host for macOS handed-off conversations so draft edits never
/// invalidate or re-layout `MacMessageView` rows on every keystroke.
private struct MacHandedOffTranscriptHost: View {
    let session: MacHandoffSession
    let rowID: String
    @Environment(\.locale) private var locale

    private var copy: AppleContinuityText { .init(locale) }

    var body: some View {
        let turn = session.snapshot?.liveTurn.flatMap { $0.runID == session.snapshot?.activeRunID ? $0 : nil }
        let live = turn.map(MacHandoffActions.render)
        GeometryReader { proxy in
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if session.before != nil {
                        Button("Load earlier messages") { Task { await session.loadEarlier() } }
                            .frame(maxWidth: .infinity).disabled(session.loadingEarlier)
                    }
                    ForEach(session.transcriptRows(live: live)) { message in
                        MacMessageView(conversationID: rowID, message: message,
                            transcriptWidth: MacChatBubbleLayout.transcriptWidth(availableWidth: proxy.size.width - 40),
                            isStreaming: message.id == live?.id, liveActivities: [], isSearchMatch: false,
                            onSendTaskGuidance: { _, _ in }, onRequestTaskCancellation: { _ in }, canControlTasks: false)
                    }
                    if live == nil && session.busy && session.pending == nil {
                        ProgressView().controlSize(.small)
                    }
                }
                .padding(20)
            }
            .defaultScrollAnchor(.bottom)
            .overlay {
                if session.messages.isEmpty, !session.busy {
                    Label(copy("inControl"), systemImage: "bubble.left.and.bubble.right").foregroundStyle(.secondary)
                }
            }
        }
    }
}

/// Isolated composer host for macOS handed-off conversations so typing stays strictly local
/// to the bottom composer bar.
private struct MacHandedOffComposerHost: View {
    @Bindable var session: MacHandoffSession
    let rowID: String
    @Binding var exportProblem: String?
    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme
    @FocusState private var composing: Bool
    @State private var focusRequest = 0

    private var copy: AppleContinuityText { .init(locale) }
    private var canSend: Bool {
        !session.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !session.draftInFlight && !session.changing && session.warning != "uncertain"
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let serverError = session.serverError, !serverError.isEmpty {
                MacInlineNotice(message: serverError, kind: .failure, dismiss: session.dismissServerError)
                    .accessibilityIdentifier("chat.handoff.serverError")
            } else if let warning = session.warning {
                HStack {
                    Label(copy(warning), systemImage: "exclamationmark.circle")
                    Spacer()
                    Button(copy("retry")) { Task { await session.retryRead(userInitiated: true) } }
                }
            } else if let exportProblem {
                HStack {
                    Text(verbatim: exportProblem)
                    Spacer()
                    Button(copy("close")) { self.exportProblem = nil }
                }
            }
            if let pending = session.pending {
                MacHandoffInteraction(pending: pending, session: session).id(pending.requestID)
            }
            AppleHandoffQueue(session: session, editing: composing)
            HStack(alignment: .bottom, spacing: 10) {
                MacComposerTextEditor(
                    text: $session.draft,
                    conversationID: rowID,
                    focused: $composing,
                    focusRequest: focusRequest,
                    onPasteAttachments: { false },
                    onDropAttachments: { _ in false },
                    onSubmit: { if canSend { session.send(locale: locale) } },
                    submitsReturn: true,
                    editorAccessibilityIdentifier: "chat.handoff.input",
                    placeholder: String(localized: "Message Nola", locale: locale),
                    maxHeight: 140,
                    isDarkOverride: colorScheme == .dark
                )
                .focused($composing)
                .frame(minHeight: 30, maxHeight: 140, alignment: .bottom)
                .fixedSize(horizontal: false, vertical: true)
                if session.busy {
                    Button { session.stopActiveRun() } label: {
                        Image(systemName: "stop.fill")
                    }.disabled(session.changing).help("Stop").accessibilityLabel("Stop")
                }
                let enqueue = session.busy && !ComposerCommand.isTemporaryQuestion(session.draft)
                let send = enqueue ? AppleQueueCopy.queueSend : String(localized: "Send", locale: locale)
                Button { session.send(locale: locale) } label: {
                    Image(systemName: enqueue ? "text.badge.plus" : "arrow.up").font(.body.bold())
                }
                .help(send).accessibilityLabel(send).buttonStyle(.nolaProminent)
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(!canSend)
                .accessibilityIdentifier("chat.handoff.send")
            }
            .controlSize(.large).padding(12)
            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14))
        }
        .padding([.horizontal, .bottom], 16)
        .onAppear { composing = true; focusRequest &+= 1 }
    }
}

private struct MacHandoffInteraction: View {
    let pending: AppleRuntimePendingInteraction
    let session: MacHandoffSession
    @State private var answer = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if pending.kind == "approval" {
                AppleHandoffApproval(pending: pending) { allow in
                    session.mutate { try await $0.resolve(pending, allow: allow) }
                }
            } else if pending.kind == "user_question", let question = pending.question {
                AppleInteractionScroll {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(verbatim: question).font(.headline)
                        AppleBadgeFlowLayout(spacing: 8) {
                            ForEach(Array((pending.options ?? []).enumerated()), id: \.offset) { _, option in
                                Button { session.mutate { try await $0.resolve(pending, answer: option) } } label: {
                                    Text(verbatim: option).fixedSize(horizontal: false, vertical: true)
                                }
                            }
                        }
                    }
                }
                HStack {
                    TextField("Your message", text: $answer, axis: .vertical).lineLimit(1...3)
                    Button("Send") {
                        let value = answer.trimmingCharacters(in: .whitespacesAndNewlines)
                        session.mutate { try await $0.resolve(pending, answer: value) }
                    }.disabled(answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    Button("Skip") { session.mutate { try await $0.resolve(pending) } }
                }
            }
        }
        .disabled(session.changing || session.warning == "uncertain")
    }
}

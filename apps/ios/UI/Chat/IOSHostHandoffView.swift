// SPDX-License-Identifier: Apache-2.0
import SwiftUI

/// Never materialize a Host-owned conversation as a new local UUID. In
/// particular, a Mac session and an iOS draft can have the same visible ID.
struct IOSHostConversationPicker: View {
    let onConnect: () -> Void
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @State private var host: AppleContinuityHost?
    @State private var rows: [AppleHostConversation] = []
    @State private var query = ""
    @State private var loading = false
    @State private var error: String?
    @State private var selected: AppleHostConversation?
    private var copy: AppleContinuityText { AppleContinuityText(locale) }

    private var matches: [AppleHostConversation] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !needle.isEmpty else { return rows }
        return rows.filter { row in
            [row.id, row.title, row.workspace_display_name, row.botName].contains {
                $0?.localizedCaseInsensitiveContains(needle) == true
            }
        }
    }

    var body: some View {
        NavigationStack {
            List {
                Section {
                    if loading && rows.isEmpty {
                        ProgressView().frame(maxWidth: .infinity).listRowSeparator(.hidden)
                    } else if let error {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(verbatim: copy(error))
                            if error == "connectHost" {
                                Button("model.web_host.title", action: onConnect)
                                    .frame(minHeight: 44)
                                    .accessibilityIdentifier("chat.handoff.connect")
                            } else {
                                Button(copy("retry")) { Task { await load() } }.frame(minHeight: 44)
                            }
                        }
                    } else if rows.isEmpty {
                        Text(verbatim: copy("hostEmpty"))
                    } else if matches.isEmpty {
                        Text("chat.history.no_results")
                    } else {
                        ForEach(matches) { row in conversation(row) }
                    }
                } header: {
                    VStack(alignment: .leading, spacing: 6) {
                        if let host { Label(host.displayName, systemImage: "desktopcomputer").font(.headline) }
                        Text(verbatim: copy("hostHint")).font(.subheadline)
                    }
                    .foregroundStyle(.primary).textCase(nil).padding(.vertical, 8)
                }
            }
            .listStyle(.insetGrouped)
            .searchable(text: $query, prompt: Text("chat.history.search"))
            .navigationTitle(copy("hostConversations"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(copy("close")) { dismiss() }.accessibilityIdentifier("chat.handoff.close")
                }
            }
            .refreshable { await load() }
            .task(id: selected?.id) {
                guard selected == nil else { return }
                await load()
                // A returned conversation must become selectable again even
                // if the user leaves this list open on the second phone.
                while !Task.isCancelled, selected == nil, rows.contains(where: { $0.handoff?.active == true }) {
                    do { try await Task.sleep(for: .seconds(12)) } catch { return }
                    await load()
                }
            }
            .navigationDestination(item: $selected) { row in
                if let host { IOSHostHandoffView(host: host, row: row) }
            }
        }
    }

    private func conversation(_ row: AppleHostConversation) -> some View {
        let locked = row.handoff?.active == true
        return Button { selected = row } label: {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 5) {
                    Text(verbatim: row.title.flatMap { $0.isEmpty ? nil : $0 } ?? row.id)
                        .font(.body.weight(.medium)).foregroundStyle(.primary).lineLimit(2)
                    let detail = [row.botName, row.workspace_display_name].compactMap { $0 }.filter { !$0.isEmpty }
                    if !detail.isEmpty {
                        Text(verbatim: detail.joined(separator: " · ")).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                    }
                    if locked { Label(copy("locked"), systemImage: "lock.fill").font(.subheadline).foregroundStyle(.primary) }
                }
                Spacer(minLength: 0)
                if !locked {
                    Text(verbatim: copy("takeOver")).font(.subheadline.weight(.medium))
                        .foregroundStyle(DesignTokens.primaryColor)
                }
            }
            .frame(maxWidth: .infinity, minHeight: 50).contentShape(Rectangle())
        }
        .buttonStyle(.plain).disabled(locked || loading)
        .accessibilityIdentifier("chat.handoff.select." + row.id)
    }

    private func load() async {
        guard !loading, selected == nil else { return }
        loading = true
        error = nil
        defer { loading = false }
        do {
            let current = try AppleContinuityHost.active()
            let list = try await current.conversations()
            guard !Task.isCancelled, selected == nil else { return }
            guard current.stillSelected else { throw AppleContinuityError.unpaired }
            host = current
            rows = list
        } catch {
            if !Task.isCancelled {
                host = nil
                rows = []
                self.error = IOSConversationActions.failure(error, fallback: "loadFailed")
            }
        }
    }
}

@MainActor @Observable private final class IOSHostHandoffSession {
    let actions = IOSConversationActions()
    private(set) var client: AppleHostConversationClient?
    private(set) var starting = false
    private(set) var releasing = false
    private(set) var failure: String?
    private(set) var warning: String?
    private(set) var snapshot: AppleConversationRuntimeSnapshot?
    private(set) var messages: [ChatMessage] = []
    private(set) var before: Int64?
    private(set) var loadingEarlier = false
    private(set) var sending = false
    private(set) var changing = false
    var draft = "" {
        didSet {
            guard oldValue != draft else { return }
            draftVersion = UUID()
            if ConversationComposerDraftStore.isTemporaryQuestion(draft) {
                if beforeSideQuestion == nil { beforeSideQuestion = oldValue }
            } else {
                beforeSideQuestion = nil
            }
        }
    }
    private var beforeSideQuestion: String?
    private var draftVersion = UUID()
    private var pendingVersion: UUID?
    private var generation = UUID()
    private var readID = UUID()
    private var deadline: ContinuousClock.Instant = .now
    private var renewal: Task<Void, Never>?
    private var polling: Task<Void, Never>?
    private var writer: Task<Void, Never>?
    private var transport: Task<Void, Never>?

    var active: Bool { client != nil && snapshot != nil && !releasing }
    var busy: Bool { snapshot?.activeRunID != nil || sending }
    var draftInFlight: Bool { pendingVersion == draftVersion }
    var pending: AppleRuntimePendingInteraction? {
        guard let snapshot, let first = snapshot.pendingInteractions.first,
              AppleRemoteHostAPI.sameOwner(first.conversationID, snapshot.conversationID),
              first.runId == nil || first.runId == snapshot.activeRunID else { return nil }
        return first
    }

    func acquire(host: AppleContinuityHost, row: AppleHostConversation) async {
        guard !starting, client == nil, !releasing else { return }
        starting = true
        failure = nil
        warning = nil
        let attempt = UUID()
        generation = attempt
        defer { if generation == attempt { starting = false } }
        do {
            guard host.stillSelected else { throw AppleContinuityError.unpaired }
            let candidate = try AppleHostConversationClient(host: host, owner: row.id, takeOver: true)
            let start = ContinuousClock.now
            let grant: AppleConversationHandoff
            do {
                grant = try await candidate.status("acquire")
            } catch {
                // Even a lost response can leave the lease alive. The same
                // key can only retire this attempt, never another phone's.
                if !(error is AppleContinuityError), (error as? URLError)?.code != .resourceUnavailable {
                    Self.relinquish(candidate)
                }
                throw error
            }
            guard grant.active, grant.owned else { throw AppleContinuityError.locked }
            guard grant.ttl_ms > 0 else {
                Self.relinquish(candidate)
                throw AppleContinuityError.expired
            }
            guard generation == attempt, !Task.isCancelled, host.stillSelected else {
                Self.relinquish(candidate)
                throw AppleContinuityError.expired
            }
            client = candidate
            deadline = start.advanced(by: .milliseconds(min(60_000, grant.ttl_ms)))
            actions.bind(.host(candidate))
            renewal = Task { [weak self] in
                while !Task.isCancelled {
                    do { try await Task.sleep(for: .seconds(20)) } catch { return }
                    guard let self, let client = self.authorized(attempt) else { return }
                    let sent = ContinuousClock.now
                    do {
                        let renewed = try await client.status("renew")
                        guard self.generation == attempt else { return }
                        guard renewed.active, renewed.owned, renewed.ttl_ms > 0 else { throw AppleContinuityError.expired }
                        self.deadline = sent.advanced(by: .milliseconds(min(60_000, renewed.ttl_ms)))
                    } catch {
                        if self.generation == attempt { self.end(reason: IOSConversationActions.failure(error)) }
                        return
                    }
                }
            }
            try await refresh(attempt, history: true)
            guard generation == attempt else { return }
            polling = Task { [weak self] in
                while !Task.isCancelled {
                    let delay = self?.busy == true ? 850 : 4_000
                    do { try await Task.sleep(for: .milliseconds(delay)) } catch { return }
                    guard let self, self.generation == attempt else { return }
                    do { try await self.refresh(attempt) }
                    catch { self.report(error, attempt: attempt, fallback: "loadFailed") }
                }
            }
        } catch {
            guard generation == attempt else { return }
            end(reason: IOSConversationActions.failure(error))
        }
    }

    private func authorized(_ attempt: UUID) -> AppleHostConversationClient? {
        guard generation == attempt, let client else { return nil }
        guard ContinuousClock.now < deadline, client.host.stillSelected else {
            end(reason: "expired")
            return nil
        }
        return client
    }

    private static func relinquish(_ client: AppleHostConversationClient) {
        Task { _ = try? await client.status("release") }
    }

    @discardableResult
    private func detach(reason: String?) -> AppleHostConversationClient? {
        let owned = client
        generation = UUID()
        renewal?.cancel()
        polling?.cancel()
        transport?.cancel()
        writer?.cancel()
        renewal = nil; polling = nil; writer = nil; transport = nil
        actions.bind(nil)
        client = nil
        snapshot = nil
        messages = []
        before = nil
        failure = reason
        starting = false
        sending = false
        pendingVersion = nil
        changing = false
        loadingEarlier = false
        return owned
    }

    func end(reason: String? = nil) {
        if let owned = detach(reason: reason) { Self.relinquish(owned) }
    }

    func release() async -> Bool {
        guard !releasing else { return false }
        guard let owned = detach(reason: nil) else { return true }
        releasing = true
        defer { releasing = false }
        do {
            let state = try await owned.status("release")
            guard !state.owned else { throw AppleContinuityError.invalid }
            return true
        } catch {
            failure = IOSConversationActions.failure(error)
            return false
        }
    }

    private func report(_ error: Error, attempt: UUID, fallback: String) {
        guard generation == attempt else { return }
        let key = IOSConversationActions.failure(error, fallback: fallback)
        if key == "expired" || key == "locked" || key == "connectHost" { end(reason: key) }
        else if warning != "uncertain" { warning = key }
    }

    func retryRead(userInitiated: Bool = false) async {
        let attempt = generation
        do { try await refresh(attempt, history: true, clearWarning: userInitiated) }
        catch { report(error, attempt: attempt, fallback: "loadFailed") }
    }

    private func refresh(_ attempt: UUID, history: Bool = false, clearWarning: Bool = false) async throws {
        guard let owner = authorized(attempt) else { return }
        let request = UUID()
        readID = request
        let next = try await owner.snapshot()
        guard generation == attempt, readID == request else { return }
        if history || snapshot?.activeRunID != next.activeRunID {
            let page = try await owner.history()
            guard generation == attempt, readID == request else { return }
            let rows = Self.bubbles(page)
            if let first = rows.first, let overlap = messages.firstIndex(where: { $0.id == first.id }) {
                messages = Array(messages.prefix(overlap)) + rows
            } else {
                messages = rows
                before = page.beforeOrdinal
            }
        }
        snapshot = next
        if clearWarning || warning == "loadFailed" { warning = nil }
    }

    func loadEarlier() async {
        let attempt = generation
        guard !loadingEarlier, let cursor = before, let client = authorized(attempt) else { return }
        loadingEarlier = true
        defer { if generation == attempt { loadingEarlier = false } }
        do {
            let page = try await client.history(before: cursor)
            guard generation == attempt, before == cursor else { return }
            let current = Set(messages.map(\.id))
            messages.insert(contentsOf: Self.bubbles(page).filter { !current.contains($0.id) }, at: 0)
            before = page.beforeOrdinal
        } catch { report(error, attempt: attempt, fallback: "loadFailed") }
    }

    private static func bubbles(_ page: AppleHostMessageWindow) -> [ChatMessage] {
        var seen = Set<UUID>()
        return page.messages.compactMap { row in
            let id = AppleCanonicalMessageIdentity.stableUUID(for: row.id)
            guard !row.id.isEmpty, seen.insert(id).inserted, row.role == "assistant" || row.role == "user" else { return nil }
            return ChatMessage(id: id, role: row.role == "user" ? .user : .assistant, content: row.content ?? "",
                thinking: row.reasoning ?? "", thinkingFinished: true, hostToolEvents: tools(row.toolCalls ?? []),
                replyAttribution: row.reply_attribution)
        }
    }

    private static func tools(_ calls: [AppleLiveTurnToolCall]) -> [HostAgentToolEvent] {
        calls.compactMap { call in
            let status: HostAgentToolEvent.Status
            switch call.effectiveStatus {
            case "cancelled": status = .cancelled
            case "running": status = .running
            case "succeeded", "completed": status = .succeeded
            case "failed": status = .failed
            default: return nil
            }
            return HostAgentToolEvent(id: call.id, name: call.name, argsPreview: json(call.arguments),
                                      status: status, text: call.summary ?? "", textIsCoreSummary: true)
        }
    }

    static func json(_ value: AppleCoreJSONValue?) -> String {
        guard let value, let data = try? AppleJSONCodec.encoder.encode(value) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    var live: ChatMessage? {
        guard let snapshot, let turn = snapshot.liveTurn, turn.runID == snapshot.activeRunID else { return nil }
        return ChatMessage(id: AppleCanonicalMessageIdentity.stableUUID(for: turn.runID + ":assistant"),
            role: .assistant, content: turn.text, thinking: turn.reasoning, thinkingFinished: !turn.text.isEmpty,
            hostToolEvents: Self.tools(turn.toolCalls), replyAttribution: turn.replyAttribution)
    }

    func send(locale: Locale, queued: AppleQueuedMessageItem? = nil) {
        let attempt = generation
        guard let client = authorized(attempt), !changing, !draftInFlight, warning != "uncertain" else { return }
        let version = draftVersion
        var text = queued?.content ?? draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        if queued == nil, let parsed = ComposerCommand.parseIOSInput(draft), parsed.command == .btw {
            guard !parsed.argument.isEmpty else { warning = "sideEmpty"; return }
            let originalDraft = beforeSideQuestion ?? ""
            warning = nil
            actions.ask(parsed.argument) {
                if self.generation == attempt && self.draftVersion == version { self.draft = originalDraft }
            }
            return
        }
        if queued == nil && text.hasPrefix("//") { text.removeFirst() }
        guard !sending, snapshot?.activeRunID == nil else {
            if queued == nil {
                let content = text
                mutate { current in
                    try await current.enqueue(content)
                    if self.generation == attempt && self.draftVersion == version { self.draft = "" }
                }
            }
            return
        }
        guard queued == nil || queued == snapshot?.queuedMessages.first else { return }
        sending = true
        pendingVersion = queued == nil ? version : nil
        warning = nil
        let content = text
        transport = Task { [self] in
            defer { if generation == attempt { sending = false; pendingVersion = nil; transport = nil } }
            do {
                try await client.send(content, queuedID: queued?.id, locale: locale.identifier) { [weak self] in
                    guard let self, self.generation == attempt else { return }
                    if queued == nil, self.draftVersion == version { self.draft = "" }
                    Task { await self.retryRead() }
                }
            } catch {
                report(error, attempt: attempt, fallback: "uncertain")
            }
            guard generation == attempt else { return }
            await retryRead()
        }
    }

    func mutate(stopping: Bool = false, _ body: @escaping @MainActor (AppleHostConversationClient) async throws -> Void) {
        let attempt = generation
        guard let client = authorized(attempt), !changing, stopping || warning != "uncertain" else { return }
        changing = true
        warning = nil
        writer = Task {
            defer { if generation == attempt { changing = false; writer = nil } }
            do {
                try await body(client)
                try await refresh(attempt, history: true)
            } catch { report(error, attempt: attempt, fallback: "uncertain") }
        }
    }
}

private struct IOSHostHandoffView: View {
    let host: AppleContinuityHost
    let row: AppleHostConversation
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @State private var session = IOSHostHandoffSession()
    @State private var confirmDiscard = false
    @FocusState private var focused: Bool
    private var copy: AppleContinuityText { AppleContinuityText(locale) }

    private func leave() {
        Task { if await session.release() { dismiss() } }
    }

    var body: some View {
        Group {
            if session.active {
                transcript
                    .safeAreaInset(edge: .bottom, spacing: 0) { composer }
                    .modifier(IOSConversationActionPresentation(actions: session.actions))
            } else if let reason = session.failure {
                VStack(spacing: 12) {
                    Image(systemName: reason == "locked" ? "lock.fill" : "desktopcomputer").font(.largeTitle)
                    Text(verbatim: copy(reason)).font(.headline)
                    if reason == "locked" { Text(verbatim: copy("lockedHint")).font(.subheadline) }
                    if reason != "upgradeHost" && reason != "connectHost" {
                        Button(copy("takeOver")) { Task { await session.acquire(host: host, row: row) } }
                            .buttonStyle(.borderedProminent)
                            .accessibilityIdentifier("chat.handoff.retry")
                    }
                }
                .padding(24).multilineTextAlignment(.center)
                .accessibilityIdentifier("chat.handoff.inactive")
            } else {
                ProgressView(copy(session.releasing ? "release" : "takingOver"))
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(DesignTokens.chatBackgroundColor)
        .navigationBarBackButtonHidden()
        .navigationTitle(row.title ?? row.id)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    focused = false
                    if session.draft.isEmpty { leave() } else { confirmDiscard = true }
                } label: {
                    if session.active {
                        Text(verbatim: copy("release"))
                    } else {
                        Label("common.back", systemImage: "chevron.backward")
                    }
                }
                .disabled(session.releasing)
                .accessibilityIdentifier("chat.handoff.release")
            }
            if session.active {
                ToolbarItem(placement: .primaryAction) {
                    Menu { IOSConversationActionButtons(actions: session.actions) } label: {
                        Label("chat.more_settings.title", systemImage: "ellipsis.circle")
                    }
                    .accessibilityIdentifier("chat.handoff.more")
                }
            }
        }
        .interactiveDismissDisabled(session.starting || session.releasing || !session.draft.isEmpty)
        .alert("common.discard_changes", isPresented: $confirmDiscard) {
            Button("common.cancel", role: .cancel) {}
            Button("common.discard", role: .destructive, action: leave)
                .accessibilityIdentifier("chat.handoff.discard")
        }
        .task {
            guard session.failure == nil, scenePhase != .background else { return }
            await session.acquire(host: host, row: row)
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background { session.end(reason: "expired") }
        }
        .onDisappear { session.end() }
    }

    private var transcript: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 18) {
                if session.before != nil {
                    Button("chat.history.loadEarlier") { Task { await session.loadEarlier() } }
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .disabled(session.loadingEarlier)
                }
                if session.messages.isEmpty && !session.busy {
                    Text("chat.history.no_messages").foregroundStyle(.secondary)
                        .frame(maxWidth: .infinity, alignment: .center)
                }
                ForEach(session.messages) { message in
                    bubble(message, live: false)
                }
                if let live = session.live, live.id != session.messages.last?.id {
                    bubble(live, live: true)
                } else if session.busy {
                    ProgressView().controlSize(.small)
                }
            }
            .padding(16)
        }
        .defaultScrollAnchor(.bottom)
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .top) {
            Label(copy("inControl") + " · " + host.displayName, systemImage: "lock.open.fill")
                .font(.footnote.weight(.medium)).foregroundStyle(.primary)
                .frame(maxWidth: .infinity).padding(.vertical, 8)
                .background(.thinMaterial)
                .accessibilityIdentifier("chat.handoff.active")
        }
        .accessibilityIdentifier("chat.handoff.history")
    }

    private func bubble(_ message: ChatMessage, live: Bool) -> some View {
        ChatBubble(conversationID: nil, message: message, isLatestAssistant: live, isStreaming: live,
            isRetrieving: false, pendingHostPermissionRequest: nil, onHostPermissionDecision: { _, _ in },
            surfaceInteractionsEnabled: false, readOnlyHistoryOwner: row.id)
    }

    private var composer: some View {
        VStack(spacing: 8) {
            if let warning = session.warning {
                HStack {
                    Text(verbatim: copy(warning)).font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
                    Button(copy("retry")) { Task { await session.retryRead(userInitiated: true) } }
                        .frame(minHeight: 44)
                }
                .accessibilityIdentifier("chat.handoff.warning")
            }
            if let pending = session.pending {
                IOSHandoffInteraction(pending: pending, session: session).id(pending.requestID)
            }
            if let items = session.snapshot?.queuedMessages, let first = items.first {
                HStack {
                    Text(verbatim: AppleQueueCopy.queuedHeader(count: items.count)).font(.footnote)
                    Text(verbatim: first.content).font(.subheadline).lineLimit(1)
                    Spacer(minLength: 0)
                    if !session.busy {
                        Button(AppleQueueCopy.steerNow) { session.send(locale: locale, queued: first) }
                            .frame(minHeight: 44)
                    }
                    Button { session.mutate { try await $0.removeQueued(first) } } label: {
                        Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(AppleQueueCopy.queueRemove)
                }
                .disabled(session.changing || session.warning == "uncertain")
            }
            HStack(alignment: .bottom, spacing: 8) {
                TextField("chat.input.placeholder", text: $session.draft, axis: .vertical)
                    .focused($focused).lineLimit(1...4).padding(.horizontal, 14)
                    .frame(minHeight: 44)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 20))
                    .accessibilityIdentifier("chat.handoff.input")
                if let run = session.snapshot?.activeRunID {
                    Button {
                        session.mutate(stopping: true) { try await $0.stop(run) }
                    } label: {
                        Image(systemName: "stop.fill").foregroundStyle(.primary)
                            .frame(width: 44, height: 44).background(Color.primary.opacity(0.08), in: Circle())
                    }
                    .disabled(session.changing || session.snapshot?.phase == .cancelling)
                    .accessibilityLabel(Text("chat.composer.stop_generation"))
                    .accessibilityIdentifier("chat.handoff.stop")
                }
                let side = ComposerCommand.parseIOSInput(session.draft)?.command == .btw
                let enqueue = session.busy && !side
                Button {
                    focused = false
                    session.send(locale: locale)
                } label: {
                    Image(systemName: side ? "questionmark" : enqueue ? "text.badge.plus" : "arrow.up")
                        .font(.body.weight(.bold)).frame(width: 44, height: 44)
                        .foregroundStyle(.white).background(DesignTokens.primaryColor, in: Circle())
                }
                .disabled(session.changing || session.draftInFlight || session.warning == "uncertain"
                    || session.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityLabel(side ? copy("ask") : enqueue ? AppleQueueCopy.queueSend : String(localized: "chat.send"))
                .accessibilityIdentifier("chat.handoff.send")
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 10)
        .background(.regularMaterial)
    }
}

private struct IOSHandoffInteraction: View {
    let pending: AppleRuntimePendingInteraction
    let session: IOSHostHandoffSession
    @State private var answer = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if pending.kind == "approval" {
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        Text("chat.host_tool.permission.title").font(.headline)
                        if let tool = pending.toolName { Text(verbatim: localizedHostToolDisplayName(tool)).font(.subheadline.weight(.medium)) }
                        if let reason = pending.reason { Text(verbatim: reason) }
                        if let target = pending.targetPreview { Text(verbatim: target) }
                        let arguments = IOSHostHandoffSession.json(pending.arguments)
                        if !arguments.isEmpty {
                            Text(verbatim: arguments).font(.callout.monospaced()).textSelection(.enabled)
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 156)
                HStack {
                    Button("chat.host_tool.permission.reject", role: .destructive) {
                        session.mutate { try await $0.resolve(pending, allow: false) }
                    }
                    Spacer()
                    Button("chat.host_tool.permission.allow_once") {
                        session.mutate { try await $0.resolve(pending, allow: true) }
                    }
                    .accessibilityIdentifier("chat.handoff.approve")
                }
                .buttonStyle(.bordered)
            } else if pending.kind == "user_question", let question = pending.question {
                ScrollView {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(verbatim: question).font(.subheadline.weight(.semibold))
                        ForEach(Array((pending.options ?? []).enumerated()), id: \.offset) { index, option in
                            Button { session.mutate { try await $0.resolve(pending, answer: option) } } label: {
                                Text(verbatim: option).frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                            }
                            .buttonStyle(.bordered).accessibilityIdentifier("chat.handoff.option.\(index)")
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 146)
                HStack {
                    TextField("chat.input.placeholder", text: $answer, axis: .vertical).lineLimit(1...3).textFieldStyle(.roundedBorder)
                    Button("chat.send") {
                        let text = answer.trimmingCharacters(in: .whitespacesAndNewlines)
                        session.mutate { try await $0.resolve(pending, answer: text) }
                    }.disabled(answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    Button("common.skip") { session.mutate { try await $0.resolve(pending) } }
                }
            }
        }
        .disabled(session.changing || session.warning == "uncertain")
    }
}

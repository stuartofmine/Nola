// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import Observation

/// The paired computer card supplies the source. Selecting still opens a
/// directory, with a separate explicit confirmation before any acquisition.
struct IOSHostConversationsEntry: View {
    let action: () -> Void
    @Environment(\.locale) private var locale

    var body: some View {
        let copy = AppleContinuityText(locale)
        Button(action: action) {
            HStack(spacing: DesignTokens.spacing_md) {
                Image(systemName: "bubble.left.and.bubble.right")
                    .font(.body).frame(width: DesignTokens.spacing_xl).accessibilityHidden(true)
                Text(verbatim: copy("hostConversations")).font(.body.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: DesignTokens.spacing_xs)
                Image(systemName: "chevron.forward")
                    .font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                    .accessibilityHidden(true)
            }
            .foregroundStyle(DesignTokens.contentColor)
            .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
            .contentShape(Rectangle())
        }
        .accessibilityHint(Text(verbatim: copy("hostEntryHint")))
        .buttonStyle(.nolaTactileControl)
    }
}

/// Never materialize a Host-owned conversation as a new local UUID. In
/// particular, a Mac session and an iOS draft can have the same visible ID.
struct IOSHostConversationPicker: View {
    var expectedEndpoint: URL? = nil
    var expectedHostID: String? = nil
    let onConnect: () -> Void
    private struct Selection: Identifiable {
        let id = UUID()
        let profile: IOSPairedHostProfile
    }
    @State private var selection: Selection?

    var body: some View {
        // Scope all rows, searches, in-flight reads and the store epoch to
        // this selection. A late reply cannot repopulate another directory.
        let chosenProfile = selection?.profile
        IOSHostConversationDirectory(expectedEndpoint: chosenProfile?.baseURL ?? expectedEndpoint,
                                     expectedHostID: chosenProfile?.hostID ?? expectedHostID,
                                     chosenProfile: chosenProfile, onConnect: onConnect,
                                     onChoose: { selection = Selection(profile: $0) })
            .id(selection?.id)
    }
}

private struct IOSHostConversationDirectory: View {
    let expectedEndpoint: URL?
    let expectedHostID: String?
    let chosenProfile: IOSPairedHostProfile?
    let onConnect: () -> Void
    let onChoose: (IOSPairedHostProfile) -> Void
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @State private var host: AppleContinuityHost?
    @State private var hostName = ""
    @State private var catalog = AppleHostChatDirectory()
    @State private var query = ""
    private var rows: [AppleHostConversation] { catalog.rows }
    private var nextOffset: Int? { catalog.nextOffset }
    @State private var loading = false
    @State private var error: String?
    @State private var selected: AppleHostConversation?
    @State private var pairedComputers: [IOSPairedHostProfile] = []
    @State private var choosingComputer = false
    private var copy: AppleContinuityText { AppleContinuityText(locale) }
    private var visible: Bool { selected == nil && scenePhase == .active }
    private var watchingLocks: Bool {
        visible && !choosingComputer && rows.count <= AppleHostChatDirectory.pageSize
            && rows.contains(where: { $0.handoff?.active == true })
    }

    private var matches: [AppleHostConversation] { catalog.matching(query) }

    var body: some View {
        NavigationStack {
            Group {
                if host != nil {
                    directory
                } else if let error {
                    disconnected(error)
                } else {
                    VStack(spacing: 18) {
                        ProgressView { if !hostName.isEmpty { Text(verbatim: hostName) } }
                        if pairedComputers.count > 1 { switchButton }
                    }
                }
            }
            .navigationTitle(copy("hostTitle"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(copy("close")) { dismiss() }.accessibilityIdentifier("chat.handoff.close")
                }
            }
            .navigationDestination(item: $selected) { row in
                if let host {
                    ChatView(
                        handoffTarget: IOSHostHandoffTarget(host: host, hostName: hostName, storeEpoch: catalog.storeEpoch, row: row),
                        autoAcquire: false
                    ) {
                        selected = nil
                    }
                }
            }
            .navigationDestination(isPresented: $choosingComputer) { computerList }
            .task(id: visible) {
                if visible, error != "hostChanged" { await load() }
            }
            // Tie polling to the actual directory, including an initial load
            // that failed offline and only succeeded on a manual retry.
            .task(id: watchingLocks) {
                while !Task.isCancelled, watchingLocks {
                    do { try await Task.sleep(for: .seconds(12)) } catch { return }
                    await load(automatic: true)
                }
            }
        }
    }

    private var switchButton: some View {
        Button(copy("switchHost")) {
            pairedComputers = AppleContinuityHost.directoryProfiles()
            if pairedComputers.count > 1 { choosingComputer = true }
            else { onConnect() }
        }
        .font(.subheadline.weight(.medium)).buttonStyle(.borderless)
        .accessibilityIdentifier("chat.handoff.switch")
    }

    private func computerDetail(_ profile: IOSPairedHostProfile) -> String {
        if let url = profile.baseURL, !AppleHostConnectionSetup.isRelayLogicalOrigin(url),
           let name = url.host {
            let address = url.port.map { "\(name):\($0)" } ?? name
            if address != profile.computerName { return address }
        }
        // A relay's internal address is not a user-facing device name.
        return String(profile.hostID.suffix(8))
    }

    private var computerList: some View {
        List {
            Section {
                ForEach(pairedComputers) { profile in
                    let current = (host?.hostID ?? expectedHostID) == profile.hostID
                    Button {
                        if current && host?.stillSelected == true { choosingComputer = false }
                        else { onChoose(profile) }
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "desktopcomputer").accessibilityHidden(true)
                            VStack(alignment: .leading, spacing: 4) {
                                Text(verbatim: profile.computerName).font(.headline)
                                Text(verbatim: computerDetail(profile)).font(.subheadline)
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                            }
                            Spacer(minLength: 8)
                            if current {
                                Image(systemName: "checkmark").foregroundStyle(DesignTokens.contentColor)
                                    .accessibilityHidden(true)
                            }
                        }
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityAddTraits(current ? .isSelected : [])
                    .accessibilityIdentifier("chat.handoff.computer." + profile.hostID)
                }
            } header: {
                Text("navigation.directoryComputerHint").font(.subheadline).textCase(nil)
                    .foregroundStyle(DesignTokens.contentColor)
            }
            Section {
                Button(action: onConnect) {
                    Label("model.host.add_host", systemImage: "plus")
                }
                .accessibilityIdentifier("chat.handoff.connect")
            }
        }
        .navigationTitle(copy("switchHost"))
        .navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden()
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button("common.cancel") { choosingComputer = false }
                    .accessibilityIdentifier("chat.handoff.computer.cancel")
            }
        }
    }

    private func disconnected(_ reason: String) -> some View {
        ContentUnavailableView {
            Label(hostName.isEmpty ? copy("hostTitle") : hostName, systemImage: "desktopcomputer")
        } description: {
            Text(verbatim: copy(reason)).font(.body).foregroundStyle(DesignTokens.contentColor)
        } actions: {
            if reason == "connectHost" {
                Button(copy("connectAction"), action: onConnect)
                    .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                    .accessibilityIdentifier("chat.handoff.connect")
                if pairedComputers.count > 1 { switchButton }
            } else {
                Button(reason == "hostChanged" ? String(localized: "verify.refresh") : copy("retry")) {
                    Task { await load() }
                }
                .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                .disabled(loading)
                .accessibilityIdentifier("chat.handoff.refresh")
                switchButton
            }
        }
    }

    private var directory: some View {
        let filtered = matches
        return List {
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 10) {
                    Label(hostName, systemImage: "desktopcomputer")
                        .font(.headline).lineLimit(2).truncationMode(.middle)
                    Spacer(minLength: 0)
                    switchButton
                }
                Text(verbatim: copy("hostHint"))
                    .font(.subheadline).foregroundStyle(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true)
                IOSHubSearchField(searchText: $query, prompt: copy("hostSearch"), identifier: "chat.handoff.search")
                    .padding(.top, DesignTokens.spacing_sm)
            }
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 8, leading: 10, bottom: 8, trailing: 10))
            .listRowSeparator(.hidden)

            Section {
                if let error {
                    HStack {
                        Label(copy(error), systemImage: "exclamationmark.triangle")
                            .font(.subheadline)
                        Spacer(minLength: 8)
                        Button(copy("retry")) { Task { await load() } }
                            .buttonStyle(.borderless).disabled(loading)
                    }
                }
                if rows.isEmpty && error == nil {
                    if loading {
                        ProgressView().frame(maxWidth: .infinity)
                    } else {
                        Text(verbatim: copy("hostEmpty"))
                    }
                } else if filtered.isEmpty && !rows.isEmpty {
                    HStack {
                        Text("chat.history.no_results")
                        Spacer(minLength: 8)
                        Button("chat.history.search.clear") { query = "" }
                            .buttonStyle(.borderless)
                    }
                }
                ForEach(filtered) { row in conversation(row) }
                if nextOffset != nil {
                    Button {
                        Task { await load(earlier: true) }
                    } label: {
                        HStack {
                            if loading { ProgressView().controlSize(.small) }
                            Text(verbatim: copy("loadEarlier"))
                        }
                        .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
                    }
                    .disabled(loading).accessibilityIdentifier("chat.handoff.earlier")
                }
            }
            .listRowBackground(DesignTokens.surfaceColor)
        }
        .listStyle(.insetGrouped)
        .scrollDismissesKeyboard(.interactively)
        .refreshable { await load() }
    }

    private func conversation(_ row: AppleHostConversation) -> some View {
        let heldHere = host.map { container.activeHandoff.isHolding(hostID: $0.hostID, conversationID: row.id) } == true
        let locked = row.handoff?.active == true && !heldHere
        let title = row.displayTitle ?? copy("untitled")
        let showID = row.displayTitle == nil || catalog.repeatedTitles.contains(title)
        return Button { selected = row } label: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if heldHere {
                        Circle()
                            .fill(DesignTokens.successColor)
                            .frame(width: 8, height: 8)
                            .accessibilityHidden(true)
                    } else if row.isPinned == true {
                        Image(systemName: "pin.fill").font(.footnote)
                            .accessibilityLabel(Text("chat.conversations.section.pinned"))
                    } else if row.isArchived == true {
                        Image(systemName: "archivebox").font(.footnote)
                    }
                    Text(verbatim: title).font(.body.weight(.semibold)).lineLimit(2)
                    Spacer(minLength: 0)
                    if let date = row.changedAt {
                        AppleRelativeTime(date: date)
                            .font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(1).layoutPriority(1)
                    }
                    if !locked {
                        Image(systemName: "chevron.forward")
                            .font(.footnote.weight(.semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .accessibilityHidden(true)
                    }
                }
                if !row.summary.isEmpty || showID {
                    let details = [showID ? "#" + row.id.suffix(8) : "", row.summary].filter { !$0.isEmpty }
                    Text(verbatim: details.joined(separator: " · "))
                        .font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                }
                if heldHere {
                    Label(copy("here"), systemImage: "iphone.and.arrow.forward")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(DesignTokens.successColor)
                } else if let live = row.live { AppleLiveLine(chat: live).font(.subheadline) }
                if locked {
                    Label(copy("locked"), systemImage: "lock.fill").font(.subheadline.weight(.medium))
                }
            }
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: DesignTokens.rowHeightCompact, alignment: .leading)
            .contentShape(Rectangle())
            .foregroundStyle(DesignTokens.contentColor)
        }
        // A locked chat still needs a legible title, project and lock reason.
        // Avoid the additional dimming applied by the system plain style.
        .buttonStyle(.nolaTactileCard).disabled(locked)
        .accessibilityValue(Text(verbatim: locked ? "" : (heldHere ? copy("here") : copy("available"))))
        .accessibilityIdentifier("chat.handoff.select." + row.id)
    }

    private func displayName(_ current: AppleContinuityHost, reported: String?) -> String {
        let url = current.endpoint.baseURL
        let address = url.host.map { host in url.port.map { "\(host):\($0)" } ?? host }
        if let saved = pairedComputers.first(where: { $0.hostID == current.hostID }),
           let base = saved.baseURL, AppleHostConnectionSetup.sameEndpoint(base, url) {
            let savedName = saved.computerName.trimmingCharacters(in: .whitespacesAndNewlines)
            if !savedName.isEmpty && pairedComputers.contains(where: {
                $0.id != saved.id && $0.computerName.localizedCaseInsensitiveCompare(savedName) == .orderedSame
            }) {
                return savedName + " · " + computerDetail(saved)
            }
            if !savedName.isEmpty, savedName != url.absoluteString, savedName != address, savedName != url.host {
                return savedName
            }
        }
        return IOSPairedHostProfile.computerName(for: url, reported: reported)
    }

    private func load(earlier: Bool = false, automatic: Bool = false) async {
        guard !loading, visible, !earlier || nextOffset != nil else { return }
        loading = true
        defer { loading = false }
        var resolved = false
        do {
            if !earlier { pairedComputers = AppleContinuityHost.directoryProfiles() }
            let current: AppleContinuityHost
            if let host { current = host }
            else if let chosenProfile { current = try .directoryHost(chosenProfile) }
            else if let expectedEndpoint, let expectedHostID, !pairedComputers.isEmpty {
                guard let target = pairedComputers.first(where: { profile in
                    profile.hostID == expectedHostID &&
                        profile.baseURL.map { AppleHostConnectionSetup.sameEndpoint($0, expectedEndpoint) } == true
                }) else { throw AppleContinuityError.unpaired }
                current = try .directoryHost(target)
            } else { current = try .active() }
            resolved = true
            guard current.stillSelected, expectedHostID == nil || current.hostID == expectedHostID,
                  expectedEndpoint.map({ AppleHostConnectionSetup.sameEndpoint($0, current.endpoint.baseURL) }) != false
            else { throw AppleContinuityError.unpaired }
            if host == nil { hostName = displayName(current, reported: nil) }
            let next = try await catalog.loading(current, earlier: earlier, automatic: automatic)
            guard !Task.isCancelled, visible else { return }
            hostName = displayName(current, reported: next.reportedName)
            host = current
            catalog = next
            error = nil
        } catch {
            guard !Task.isCancelled, visible else { return }
            var reason = IOSConversationActions.failure(error, fallback: "loadFailed")
            if reason == "connectHost" || host?.stillSelected != true {
                if host != nil || (resolved && reason == "connectHost") { reason = "hostChanged" }
                if reason == "hostChanged" || reason == "connectHost" {
                    hostName = chosenProfile?.computerName ?? ""
                }
                host = nil
                catalog = AppleHostChatDirectory()
            }
            self.error = reason
        }
    }
}

extension IOSConversationActions: AppleHandoffActions {
    func bindHandoff(_ client: AppleHostConversationClient?) { bind(client.map(IOSConversationSource.host)) }

    static func render(_ row: AppleHostMessageWindow.Row, id: UUID) -> ChatMessage {
        var metadata = ["nola.canonicalMessageID": row.id]
        metadata[ChatConversationSurfaceMeta.stateKey] = row.status
        return ChatMessage(id: id, role: row.role == "user" ? .user : .assistant, content: row.content ?? "",
            thinking: row.reasoning ?? "", thinkingFinished: true, hostToolEvents: IOSHostHandoffSession.tools(row.toolCalls ?? []),
            metadata: metadata, replyAttribution: row.reply_attribution,
            replyProgress: row.status == "completed" ? row.replyProgress : nil)
    }
}

typealias IOSHostHandoffSession = AppleHostHandoffSession<IOSConversationActions>

/// App-scoped owner of the active handed-off computer conversation on iOS so
/// navigating back to the conversation list or switching tabs keeps the lease
/// alive in the background until the user explicitly returns it to the computer.
@MainActor @Observable final class IOSActiveHandoffManager {
    private(set) var target: IOSHostHandoffTarget?
    private(set) var session: IOSHostHandoffSession?

    var isHolding: Bool {
        guard target != nil, let session else { return false }
        return session.active || session.starting || session.releasing || session.returnUnconfirmed
    }

    func matches(_ candidate: IOSHostHandoffTarget) -> Bool {
        guard let target else { return false }
        return target.host.hostID == candidate.host.hostID
            && target.row.id.caseInsensitiveCompare(candidate.row.id) == .orderedSame
    }

    func isHolding(hostID: String, conversationID: String) -> Bool {
        guard isHolding, let target else { return false }
        return target.host.hostID == hostID
            && target.row.id.caseInsensitiveCompare(conversationID) == .orderedSame
    }

    func existingSession(for candidate: IOSHostHandoffTarget) -> IOSHostHandoffSession? {
        guard matches(candidate) else { return nil }
        return session
    }

    @discardableResult
    func beginSession(for candidate: IOSHostHandoffTarget) -> IOSHostHandoffSession {
        if let existing = existingSession(for: candidate) {
            if !existing.active && !existing.starting && !existing.releasing && !existing.returnUnconfirmed {
                existing.startAcquire(host: candidate.host, storeEpoch: candidate.storeEpoch, row: candidate.row)
            }
            return existing
        }
        session?.end()
        let fresh = IOSHostHandoffSession()
        target = candidate
        session = fresh
        fresh.startAcquire(host: candidate.host, storeEpoch: candidate.storeEpoch, row: candidate.row)
        return fresh
    }

    func releaseCurrent() async -> Bool {
        guard let current = session else {
            target = nil
            return true
        }
        let released = await current.release()
        if released, session === current {
            target = nil
            session = nil
        }
        return released
    }

    func clearIfFailed(for candidate: IOSHostHandoffTarget) {
        guard matches(candidate), let current = session else { return }
        if !current.active && !current.starting && !current.releasing && !current.returnUnconfirmed {
            target = nil
            session = nil
        }
    }

    func refreshLeaseOnForeground() {
        session?.renewIfNeeded()
    }
}

private extension AppleHostHandoffSession where Actions == IOSConversationActions {
    static func tools(_ calls: [AppleLiveTurnToolCall]) -> [HostAgentToolEvent] {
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

    var live: ChatMessage? {
        guard let snapshot, let turn = snapshot.liveTurn, turn.runID == snapshot.activeRunID else { return nil }
        return ChatMessage(id: Self.liveID(turn.runID),
            role: .assistant, content: turn.text, thinking: turn.reasoning,
            thinkingFinished: turn.replyProgress.map { $0.activeReasoningStartUTF16 == nil }
                ?? (!turn.text.isEmpty || !turn.toolCalls.isEmpty),
            hostToolEvents: Self.tools(turn.toolCalls), replyAttribution: turn.replyAttribution,
            replyProgress: turn.replyProgress)
    }
}

struct IOSHostHandoffTarget: Hashable, Identifiable {
    let host: AppleContinuityHost
    let hostName: String
    let storeEpoch: String?
    let row: AppleHostConversation

    var id: String { "\(host.hostID)::\(row.id)::\(storeEpoch ?? "")" }

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.host.hostID == rhs.host.hostID
            && lhs.host.endpoint.baseURL == rhs.host.endpoint.baseURL
            && lhs.storeEpoch == rhs.storeEpoch
            && lhs.row.id == rhs.row.id
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(host.hostID)
        hasher.combine(host.endpoint.baseURL)
        hasher.combine(storeEpoch)
        hasher.combine(row.id)
    }
}

/// Handed-off computer conversation hosted directly inside `ChatView`, reusing the exact
/// `ChatTopBarHandoffHeader`, `ChatMessageTimeline`, and `ChatComposer` as ordinary chats while
/// keeping the ephemeral lease and remote draft strictly isolated from local `ConversationStore`.
struct IOSHostHandoffSurface: View {
    let target: IOSHostHandoffTarget
    let autoAcquire: Bool
    var onBack: (() -> Void)? = nil
    private var host: AppleContinuityHost { target.host }
    private var hostName: String { target.hostName }
    private var storeEpoch: String? { target.storeEpoch }
    private var row: AppleHostConversation { target.row }
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @State private var standbySession = IOSHostHandoffSession()
    @State private var hasAutoStarted = false
    @State private var confirmLeave = false
    @State private var confirmLeaveHasDraft = false
    // UIKit (`ChatPasteAwareEditor`) owns the text responder. Using `@FocusState` without a
    // SwiftUI `.focused(...)` binding always reads `false` and dismisses the keyboard on the
    // very first keystroke.
    @State private var focused = false
    private var session: IOSHostHandoffSession {
        container.activeHandoff.existingSession(for: target) ?? standbySession
    }
    private var copy: AppleContinuityText { AppleContinuityText(locale) }
    private var title: String { row.displayTitle ?? copy("untitled") }
    // Scope reading positions to this computer and store as well as the chat.
    // Requests and message actions continue to use the original row ID.
    private var timelineConversationID: UUID { AppleCanonicalMessageIdentity.stableUUID(for: target.id) }
    private var handoffBotIdentity: AppleBotReplyIdentity? {
        guard let name = row.botName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty else { return nil }
        return AppleBotReplyIdentity(id: row.botId ?? row.id, name: name, avatarColor: nil)
    }
    private var headerTitle: String {
        if let bot = handoffBotIdentity { return "\(bot.name) · \(hostName)" }
        return hostName
    }
    private var reviewing: Bool {
        !autoAcquire && !session.active && !session.starting && !session.releasing && session.failure == nil
    }

    private func closeView() {
        if let onBack { onBack() } else { dismiss() }
    }

    private func requestRelease() {
        focused = false
        let hasDraft = !session.draft.isEmpty
        if hasDraft || session.active {
            confirmLeaveHasDraft = hasDraft
            confirmLeave = true
        } else {
            leave()
        }
    }

    private func leave() {
        guard session.active || session.starting || session.returnUnconfirmed else {
            container.activeHandoff.clearIfFailed(for: target)
            closeView()
            return
        }
        Task {
            if container.activeHandoff.matches(target) {
                if await container.activeHandoff.releaseCurrent() { closeView() }
            } else if await session.release() {
                closeView()
            }
        }
    }

    private var statusDotColor: Color {
        if session.failure != nil || session.warning != nil { return DesignTokens.dangerColor }
        if session.starting || session.releasing || !session.active { return DesignTokens.warningColor }
        return DesignTokens.successColor
    }

    private var unifiedTopBar: some View {
        ChatTopBarHandoffHeader(
            hostName: headerTitle,
            statusDotColor: statusDotColor,
            backLabel: L10n.chatTitle,
            backIdentifier: reviewing ? "chat.handoff.cancel" : "chat.handoff.back",
            backDisabled: session.releasing,
            showsTrailingMenu: session.active,
            releaseLabel: session.active ? copy("release") : nil,
            releaseIdentifier: "chat.handoff.release",
            releaseDisabled: session.releasing,
            onRelease: session.active ? { requestRelease() } : nil,
            onBack: {
                focused = false
                if !session.active && !session.starting && !session.returnUnconfirmed {
                    container.activeHandoff.clearIfFailed(for: target)
                }
                closeView()
            },
            centerMenu: {
                Section(title) {
                    if session.active {
                        Button(role: .destructive) {
                            requestRelease()
                        } label: {
                            Label(copy("release"), systemImage: "desktopcomputer")
                        }
                    } else if session.failure != nil {
                        Button {
                            beginAcquire()
                        } label: {
                            Label(copy("retry"), systemImage: "arrow.clockwise")
                        }
                    }
                }
            },
            trailingMenu: {
                IOSConversationActionButtons(actions: session.actions)
                Divider()
                Button(role: .destructive) {
                    requestRelease()
                } label: {
                    Label(copy("release"), systemImage: "arrow.uturn.backward")
                }
            }
        )
    }

    private func beginAcquire() {
        guard scenePhase == .active else { return }
        _ = container.activeHandoff.beginSession(for: target)
    }

    @ViewBuilder
    private var mainContent: some View {
        ZStack {
            if session.active {
                VStack(spacing: 0) {
                    IOSHostHandoffTranscriptHost(
                        session: session,
                        timelineConversationID: timelineConversationID,
                        handoffBotIdentity: handoffBotIdentity,
                        rowID: row.id,
                        onQuoteFocus: { focused = true }
                    )
                    IOSHostHandoffComposerHost(
                        session: session,
                        focused: $focused,
                        hostName: hostName,
                        handoffBotIdentity: handoffBotIdentity
                    )
                }
                .modifier(IOSConversationActionPresentation(actions: session.actions))
            } else if session.starting || session.releasing || (autoAcquire && session.failure == nil) {
                ProgressView(copy(session.releasing ? "releasing" : "takingOver"))
            } else if let reason = session.failure {
                inactive(reason)
            } else {
                confirmation
            }
        }
    }

    var body: some View {
        mainContent
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(DesignTokens.chatBackgroundColor.ignoresSafeArea())
        .safeAreaInset(edge: .top, spacing: 0) { unifiedTopBar }
        .toolbar(.hidden, for: .navigationBar)
        .navigationBarBackButtonHidden(true)
        .background {
            ChatNavigationGestureBridge(
                isEnabled: !session.releasing,
                hidesTabBarOnPush: true
            )
            .frame(width: 0, height: 0)
        }
        .interactiveDismissDisabled(session.releasing)
        .alert(confirmLeaveHasDraft ? copy("discardDraft") : copy("release"),
               isPresented: $confirmLeave) {
            Button("common.cancel", role: .cancel) {}.accessibilityIdentifier("chat.handoff.keep")
            if !confirmLeaveHasDraft {
                Button(copy("release"), action: leave).accessibilityIdentifier("chat.handoff.return")
            } else {
                Button(session.active ? copy("discardAndRelease") : String(localized: "common.discard"),
                       role: .destructive, action: leave)
                    .accessibilityIdentifier("chat.handoff.discard")
            }
        } message: {
            if session.active { Text(verbatim: copy("releaseHint")) }
        }
        .onAppear {
            if autoAcquire, scenePhase == .active, !hasAutoStarted, !session.active, session.failure == nil {
                hasAutoStarted = true
                beginAcquire()
            }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .active {
                if autoAcquire, !hasAutoStarted, !session.active, session.failure == nil {
                    hasAutoStarted = true
                    beginAcquire()
                } else if session.active {
                    container.activeHandoff.refreshLeaseOnForeground()
                }
            }
        }
        .onDisappear {
            // Keep active handoff leases alive in the background so users can browse
            // the conversation list or other chats and return seamlessly.
            container.activeHandoff.clearIfFailed(for: target)
        }
    }

    private var confirmation: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                VStack(alignment: .leading, spacing: 12) {
                    Label(hostName, systemImage: "desktopcomputer").font(.headline)
                    Divider()
                    Text(verbatim: title).font(.title3.weight(.semibold)).lineLimit(4)
                    if !row.summary.isEmpty {
                        Text(verbatim: row.summary).font(.subheadline)
                    }
                    if let date = row.changedAt {
                        confirmationDetail(copy("recent")) {
                            Text(date, format: .dateTime.year().month().day().hour().minute())
                        }
                    }
                    confirmationDetail(copy("conversationID")) {
                        Text(verbatim: row.id)
                            .font(.footnote.monospaced())
                            .textSelection(.enabled)
                    }
                }
                .padding(18)
                .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
                Label {
                    Text(verbatim: copy("confirmHint")).font(.body).fixedSize(horizontal: false, vertical: true)
                } icon: {
                    Image(systemName: "lock").foregroundStyle(DesignTokens.secondaryContentColor)
                }
                Button { beginAcquire() } label: {
                    Text(verbatim: copy("takeOver")).font(.headline)
                        .frame(maxWidth: .infinity).contentShape(Rectangle())
                }
                .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                .disabled(session.starting)
                .accessibilityIdentifier("chat.handoff.confirm")
            }
            .padding(20)
        }
    }

    // Keep the full identifier selectable. A two-column LabeledContent
    // truncates UUIDs, even when there is room on the line below.
    private func confirmationDetail(_ title: String, @ViewBuilder value: () -> some View) -> some View {
        let label = Text(verbatim: title)
        let detail = value().foregroundStyle(DesignTokens.secondaryContentColor)
        return ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 0) {
                label.fixedSize()
                Spacer(minLength: 12)
                detail.fixedSize()
            }
            VStack(alignment: .leading, spacing: 4) {
                label
                detail
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .font(.subheadline)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func inactive(_ reason: String) -> some View {
        ScrollView {
            VStack(spacing: 14) {
                Image(systemName: reason == "locked" ? "lock.fill" : "desktopcomputer")
                    .font(.largeTitle).accessibilityHidden(true)
                Text(verbatim: copy(reason)).font(.headline)
                if reason == "locked" { Text(verbatim: copy("lockedHint")).font(.body) }
                if !session.draft.isEmpty {
                    Text(verbatim: session.draft).font(.body).textSelection(.enabled)
                        .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
                }
                if session.returnUnconfirmed {
                    Button(copy("retry"), action: leave)
                        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                        .accessibilityIdentifier("chat.handoff.retryReturn")
                } else if ["upgradeHost", "hostChanged", "connectHost", "releaseFailed", "locked"].contains(reason) {
                    Button(copy("chooseOther")) {
                        if session.draft.isEmpty { closeView() } else {
                            confirmLeaveHasDraft = true
                            confirmLeave = true
                        }
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                } else {
                    Button(copy("takeOver")) { beginAcquire() }
                        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                        .accessibilityIdentifier("chat.handoff.retry")
                }
            }
            .padding(24).frame(maxWidth: .infinity).multilineTextAlignment(.center)
        }
        .accessibilityIdentifier("chat.handoff.inactive")
    }

}

/// Isolated transcript host for handed-off computer conversations so typing in `session.draft`
/// or toggling keyboard focus never invalidates or flickers `ChatMessageTimeline`.
private struct IOSHostHandoffTranscriptHost: View {
    let session: IOSHostHandoffSession
    let timelineConversationID: UUID
    @Environment(\.chatReadingPositions) private var readingPositions
    let handoffBotIdentity: AppleBotReplyIdentity?
    let rowID: String
    let onQuoteFocus: () -> Void

    var body: some View {
        let live = session.live
        let rows = session.transcriptRows(live: live)
        let showsWaiting = live == nil && ChatAssistantPresentation.waitingForFirstPart(
            live: session.draftInFlight || session.snapshot?.activeRunID != nil,
            input: session.pending != nil
        )
        ChatMessageTimeline(
            conversationID: timelineConversationID,
            slots: rows.map(ChatMessageSlot.init),
            activeAssistantMessageID: live?.id,
            modelChoices: ChatModelChoices(
                selectedModel: nil,
                modelCatalog: ChatModelMenuCatalog(profiles: []),
                hybridDeviceToolsEnabled: false,
                onConfigure: {},
                onSelectModel: { _ in }
            ),
            modelNotice: nil,
            hybridDeviceToolsEnabled: false,
            hostConnectionPhase: .connected,
            pendingHostPermissionRequest: nil,
            hasPendingUserQuestion: session.pending?.kind == "user_question",
            onLoadCompactionSource: { _ in .exhausted },
            onSuggestion: { _ in },
            onPrimaryAction: {},
            onHostPermissionDecision: { _, _ in },
            readingPositions: readingPositions,
            ownerIsRunning: session.busy,
            hasEarlierHistory: session.before != nil,
            onLoadEarlier: {
                let previous = session.before
                await session.loadEarlier()
                return session.before != previous
            },
            onQuoteMessage: { quote in
                let trimmed = quote.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !trimmed.isEmpty else { return }
                let quoted = trimmed.split(separator: "\n", omittingEmptySubsequences: false)
                    .map { "> \($0)" }.joined(separator: "\n")
                let existing = session.draft.trimmingCharacters(in: .whitespacesAndNewlines)
                session.draft = existing.isEmpty ? "\(quoted)\n\n" : "\(session.draft)\n\n\(quoted)\n\n"
                onQuoteFocus()
            },
            botIdentity: handoffBotIdentity,
            readOnlyHistoryOwner: rowID,
            surfaceInteractionsEnabled: false,
            awaitingApprovalOverride: session.pending?.kind == "approval",
            showsWaitingDot: showsWaiting,
            emptyHistoryPlaceholder: NSLocalizedString("chat.history.no_messages", value: "No messages yet", comment: "Empty handed-off conversation"),
            viewportAccessibilityIdentifier: "chat.handoff.history"
        )
    }
}

/// Isolated composer host for handed-off computer conversations so draft edits stay strictly
/// local to the bottom bar without triggering parent body or timeline re-renders.
private struct IOSHostHandoffComposerHost: View {
    @Bindable var session: IOSHostHandoffSession
    @Binding var focused: Bool
    let hostName: String
    let handoffBotIdentity: AppleBotReplyIdentity?
    @Environment(\.locale) private var locale

    private var copy: AppleContinuityText { AppleContinuityText(locale) }

    private func sendDraft() {
        focused = false
        // Let the lease owner route temporary questions before sending or queueing.
        let temporary = ComposerCommand.parseIOSInput(session.draft)?.command == .btw
        session.send(locale: locale, parseSlashCommands: temporary)
    }

    var body: some View {
        VStack(spacing: 6) {
            if let serverError = session.serverError, !serverError.isEmpty {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(DesignTokens.dangerColor)
                        .padding(.top, 2)
                    Text(verbatim: serverError)
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                    Button(copy("close")) { session.dismissServerError() }
                        .frame(minHeight: 44)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(DesignTokens.dangerColor.opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                .padding(.horizontal, 12)
                .accessibilityIdentifier("chat.handoff.serverError")
            }
            if let warning = session.warning {
                HStack {
                    Text(verbatim: copy(warning)).font(.subheadline).frame(maxWidth: .infinity, alignment: .leading)
                    Button(copy("retry")) { Task { await session.retryRead(userInitiated: true) } }
                        .frame(minHeight: 44)
                }
                .padding(.horizontal, 16)
                .accessibilityIdentifier("chat.handoff.warning")
            }
            if let pending = session.pending {
                IOSHandoffInteraction(pending: pending, session: session)
                    .id(pending.requestID)
                    .padding(.horizontal, 12)
            }
            AppleHandoffQueue(session: session, editing: focused)
                .padding(.horizontal, 12)
            ChatComposer(
                inputText: $session.draft,
                attachments: [],
                attachmentMessage: nil,
                isImportingAttachments: false,
                isEditable: !session.changing && !session.draftInFlight && session.warning != "uncertain",
                isGenerating: session.busy,
                focus: $focused,
                onBeginAttachFiles: nil,
                onRemoveAttachment: { _ in },
                onSend: sendDraft,
                onStop: {
                    session.stopActiveRun()
                },
                permissionReady: session.pending == nil,
                queueReady: !session.changing && !session.draftInFlight && session.warning != "uncertain",
                onQueueMessage: sendDraft,
                placeholderText: String(
                    format: NSLocalizedString("chat.composer.placeholder_host", value: "Message %@…",
                        comment: "Composer placeholder when connected to a remote host"),
                    handoffBotIdentity?.name ?? hostName
                ),
                accessibilityPrefix: "chat.handoff",
                accessControl: EmptyView()
            )
        }
        .background(DesignTokens.chatBackgroundColor)
    }
}

private struct IOSHandoffInteraction: View {
    let pending: AppleRuntimePendingInteraction
    let session: IOSHostHandoffSession
    @State private var answer = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if pending.kind == "approval" {
                AppleHandoffApproval(pending: pending) { allow in
                    session.mutate { try await $0.resolve(pending, allow: allow) }
                }
            } else if pending.kind == "user_question", let question = pending.question {
                AppleInteractionScroll {
                    IOSQuestionCard(question: question, options: pending.options ?? [], answer: $answer,
                                    submitting: session.changing, optionPrefix: "chat.handoff.option") { response in
                        session.mutate { try await $0.resolve(pending, answer: response) }
                    }
                }
            }
        }
        .disabled(session.changing || session.warning == "uncertain")
    }
}

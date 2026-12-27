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
                if let host { IOSHostHandoffView(host: host, hostName: hostName, storeEpoch: catalog.storeEpoch, row: row) }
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
                    await load()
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
        let locked = row.handoff?.active == true
        let title = row.displayTitle ?? copy("untitled")
        let showID = row.displayTitle == nil || catalog.repeatedTitles.contains(title)
        return Button { selected = row } label: {
            VStack(alignment: .leading, spacing: 6) {
                HStack(alignment: .firstTextBaseline, spacing: 8) {
                    if row.isPinned == true {
                        Image(systemName: "pin.fill").font(.footnote)
                            .accessibilityLabel(Text("chat.conversations.section.pinned"))
                    } else if row.isArchived == true {
                        Image(systemName: "archivebox").font(.footnote)
                    }
                    Text(verbatim: title).font(.body.weight(.semibold)).lineLimit(2)
                    Spacer(minLength: 0)
                    if let date = row.changedAt {
                        Text(date, format: .relative(presentation: .named, unitsStyle: .abbreviated))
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
        .accessibilityValue(Text(verbatim: locked ? "" : copy("available")))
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

    private func load(earlier: Bool = false) async {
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
            let next = try await catalog.loading(current, earlier: earlier)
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

private typealias IOSHostHandoffSession = AppleHostHandoffSession<IOSConversationActions>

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

private struct IOSHostHandoffView: View {
    let host: AppleContinuityHost
    let hostName: String
    let storeEpoch: String?
    let row: AppleHostConversation
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @State private var session = IOSHostHandoffSession()
    @State private var requested = false
    @State private var confirmLeave = false
    @State private var showingActions = false
    @FocusState private var focused: Bool
    private var copy: AppleContinuityText { AppleContinuityText(locale) }
    private var title: String { row.displayTitle ?? copy("untitled") }
    private var reviewing: Bool {
        !session.active && !session.starting && !session.releasing && session.failure == nil
    }

    private func leave() {
        guard session.active else { dismiss(); return }
        Task { if await session.release() { dismiss() } }
    }

    var body: some View {
        Group {
            if session.active {
                transcript
                    .safeAreaInset(edge: .bottom, spacing: 0) { composer }
                    .modifier(IOSConversationActionPresentation(actions: session.actions))
            } else if session.starting || session.releasing {
                ProgressView(copy(session.releasing ? "releasing" : "takingOver"))
            } else if let reason = session.failure {
                inactive(reason)
            } else {
                confirmation
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(DesignTokens.chatBackgroundColor)
        .navigationBarBackButtonHidden()
        .navigationTitle(reviewing ? copy("confirmTitle") : title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .cancellationAction) {
                Button {
                    focused = false
                    if session.active || !session.draft.isEmpty { confirmLeave = true }
                    else { dismiss() }
                } label: {
                    if session.active {
                        Text(verbatim: copy("release"))
                    } else if reviewing {
                        Text("common.cancel")
                    } else {
                        Label("common.back", systemImage: "chevron.backward")
                    }
                }
                .disabled(session.releasing)
                .accessibilityIdentifier(reviewing ? "chat.handoff.cancel" : "chat.handoff.release")
            }
            if session.active {
                ToolbarItem(placement: .primaryAction) {
                    Button {
                        focused = false
                        showingActions = true
                    } label: {
                        Label("More", systemImage: "ellipsis.circle")
                    }
                    .accessibilityIdentifier("chat.handoff.more")
                    .confirmationDialog("More", isPresented: $showingActions, titleVisibility: .hidden) {
                        IOSConversationActionButtons(actions: session.actions)
                        Button("common.cancel", role: .cancel) {}
                    }
                }
            }
        }
        .interactiveDismissDisabled(session.active || session.starting || session.releasing || !session.draft.isEmpty)
        .alert(session.draft.isEmpty ? copy("release") : copy("discardDraft"),
               isPresented: $confirmLeave) {
            Button("common.cancel", role: .cancel) {}.accessibilityIdentifier("chat.handoff.keep")
            if session.draft.isEmpty {
                Button(copy("release"), action: leave).accessibilityIdentifier("chat.handoff.return")
            } else {
                Button(session.active ? copy("discardAndRelease") : String(localized: "common.discard"),
                       role: .destructive, action: leave)
                    .accessibilityIdentifier("chat.handoff.discard")
            }
        } message: {
            if session.active { Text(verbatim: copy("releaseHint")) }
        }
        .task(id: requested) {
            guard requested else { return }
            defer { requested = false }
            guard scenePhase == .active, !Task.isCancelled else { return }
            await session.acquire(host: host, storeEpoch: storeEpoch, row: row)
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background, !reviewing { session.end(reason: "expired") }
        }
        .onDisappear { session.end() }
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
                Button { requested = true } label: {
                    Text(verbatim: copy("takeOver")).font(.headline)
                        .frame(maxWidth: .infinity).contentShape(Rectangle())
                }
                .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                .disabled(requested)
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
                    Button(copy("retry")) { Task { if await session.release() { dismiss() } } }
                        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                        .accessibilityIdentifier("chat.handoff.retryReturn")
                } else if ["upgradeHost", "hostChanged", "connectHost", "releaseFailed", "locked"].contains(reason) {
                    Button(copy("chooseOther")) {
                        if session.draft.isEmpty { dismiss() } else { confirmLeave = true }
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                } else {
                    Button(copy("takeOver")) { requested = true }
                        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                        .accessibilityIdentifier("chat.handoff.retry")
                }
            }
            .padding(24).frame(maxWidth: .infinity).multilineTextAlignment(.center)
        }
        .accessibilityIdentifier("chat.handoff.inactive")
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
                let live = session.live
                ForEach(session.transcriptRows(live: live)) { message in
                    bubble(message, live: live?.id == message.id)
                }
                if live == nil && ChatAssistantPresentation.waitingForFirstPart(
                    live: session.draftInFlight || session.snapshot?.activeRunID != nil, input: session.pending != nil
                ) {
                    IOSReplyWaitingDot()
                }
            }
            .padding(16)
        }
        .defaultScrollAnchor(session.messages.isEmpty && !session.busy ? .center : .bottom)
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .top) {
            Label(copy("inControl") + " · " + hostName, systemImage: "iphone")
                .font(.footnote.weight(.medium)).foregroundStyle(.primary)
                .lineLimit(2).multilineTextAlignment(.center)
                .frame(maxWidth: .infinity).padding(.vertical, 8).padding(.horizontal, 12)
                .background(.thinMaterial)
                .accessibilityIdentifier("chat.handoff.active")
        }
        .accessibilityIdentifier("chat.handoff.history")
    }

    private func bubble(_ message: ChatMessage, live: Bool) -> some View {
        ChatBubble(conversationID: nil, message: message, isLatestAssistant: live, isStreaming: live,
            isRetrieving: false, pendingHostPermissionRequest: nil,
            hasPendingUserQuestion: live && session.pending?.kind == "user_question",
            hasHandoffApproval: live && session.pending?.kind == "approval",
            onHostPermissionDecision: { _, _ in },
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
                TextField("chat.input.placeholder", text: $session.draft,
                          prompt: .nolaFieldPrompt(L10n.chatInputPlaceholder), axis: .vertical)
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
                let canSend = !session.changing && !session.draftInFlight && session.warning != "uncertain"
                    && !session.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                Button {
                    focused = false
                    session.send(locale: locale)
                } label: {
                    Image(systemName: side ? "questionmark" : enqueue ? "text.badge.plus" : "arrow.up")
                        .font(.body.weight(.bold)).frame(width: 44, height: 44)
                        .foregroundStyle(DesignTokens.onActionColor).background(DesignTokens.actionColor, in: Circle())
                }
                .disabled(!canSend).opacity(canSend ? 1 : 0.4)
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
                    TextField("chat.input.placeholder", text: $answer,
                              prompt: .nolaFieldPrompt(L10n.chatInputPlaceholder), axis: .vertical)
                        .lineLimit(1...3).textFieldStyle(.roundedBorder)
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

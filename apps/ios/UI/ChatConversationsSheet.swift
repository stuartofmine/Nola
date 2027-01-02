// SPDX-License-Identifier: AGPL-3.0-only
import Combine
import SwiftUI
import UIKit

nonisolated enum IOSConversationTitlePresentationPolicy {
    static func displayTitle(_ title: String?, conversationID: String?, fallback: String) -> String {
        let normalized = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return isRuntimePlaceholder(normalized, conversationID: conversationID) ? fallback : normalized
    }

    static let defaultPlaceholderTitles: Set<String> = [
        "New conversation", "New Conversation", "Untitled", "Untitled conversation", "Untitled Conversation", "Conversation", "Conversation (restored)",
        "未命名对话", "新对话", "会话", "未命名", "会话（已恢复）",
        "未命名對話", "新對話", "會話", "會話（已恢復）",
        "新しい会話", "無題の会話", "無題", "会話", "会話（復元）",
        "새 대화", "제목 없는 대화", "제목 없음", "대화", "대화 (복원됨)",
        "Neue Unterhaltung", "Unbenannte Unterhaltung", "Unbenannt", "Unterhaltung", "Unterhaltung (wiederhergestellt)",
        "Nueva conversación", "Conversación sin título", "Sin título", "Conversación", "Conversación (restaurada)",
        "Nouvelle conversation", "Conversation sans titre", "Sans titre", "Conversation (restaurée)",
        "Новый диалог", "Безымянный диалог", "Без названия", "Диалог", "Диалог (восстановлен)",
    ]

    static func isRuntimePlaceholder(_ title: String, conversationID: String?) -> Bool {
        let normalized = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return true }
        if defaultPlaceholderTitles.contains(normalized) || UUID(uuidString: normalized) != nil || isLegacySessionPlaceholder(normalized) { return true }
        guard let canonicalID = conversationID?.trimmingCharacters(in: .whitespacesAndNewlines), !canonicalID.isEmpty else { return false }
        let prefix = String(canonicalID.prefix(8))
        return normalized == canonicalID
            || normalized == "Conversation \(prefix)"
            || normalized == String(format: String(localized: "Conversation %@"), prefix)
    }

    private static func isLegacySessionPlaceholder(_ value: String) -> Bool {
        guard value.hasPrefix("Session ") else { return false }
        let suffix = value.dropFirst("Session ".count)
        return suffix.count == 8 && suffix.allSatisfy(\.isHexDigit)
    }
}

nonisolated struct IOSConversationListPreview: Sendable {
    let lastActiveAt: Date
    let revision: Int64
    let checkedOnVisit: Int
    var hasCurrentMessage = false
    var draft: String?
    var message = ""
    var hasRoom = false
    var experts: [String] = []
    var error: String?

    func matches(_ query: String) -> Bool {
        message.localizedStandardContains(query) || draft?.localizedStandardContains(query) == true
            || experts.contains { $0.localizedStandardContains(query) }
    }

    static func missing(in entries: [IOSConversationDirectoryEntry], cache: [UUID: Self], visit: Int) -> [IOSConversationDirectoryEntry] {
        entries.filter { cache[$0.id]?.checkedOnVisit != visit }
    }

    static func read(_ entry: IOSConversationDirectoryEntry, runtime: IOSApplicationRuntime, previous: Self?, visit: Int) async -> Self {
        var result = Self(lastActiveAt: entry.lastActiveAt, revision: entry.revision, checkedOnVisit: visit)
        do {
            if entry.canonicalID.caseInsensitiveCompare(entry.id.uuidString) == .orderedSame {
                result.draft = try FileConversationDraftRepository.scoped(to: runtime).textPreview(.conversation(entry.id))
            }
        } catch {
            result.draft = previous?.draft
            result.error = error.localizedDescription
        }
        do {
            let association = try IOSAgentRoomService(runtime: runtime).forConversation(entry.canonicalID)
            result.hasRoom = association != nil
            result.experts = association?.room.room.participants.filter(\.active).map(\.displayName) ?? []
        } catch {
            result.hasRoom = previous?.hasRoom ?? false
            result.experts = previous?.experts ?? []
        }
        if let previous, previous.lastActiveAt == entry.lastActiveAt, previous.revision == entry.revision, previous.hasCurrentMessage {
            result.message = previous.message
            result.hasCurrentMessage = true
            return result
        }
        do {
            result.message = try runtime.conversationPreview(id: entry.canonicalID)
            result.hasCurrentMessage = true
        } catch {
            result.message = previous?.message ?? ""
            result.error = error.localizedDescription
        }
        return result
    }
}

nonisolated enum IOSConversationOrganizationStore {
    static let autoArchiveDaysKey = "nola.ios.conversationAutoArchiveDays"
    /// Archived chats that earlier versions remembered on this iPhone only.
    private static let localArchiveKey = "nola.ios.archivedConversations"

    static func normalizedKey(for id: UUID) -> String { id.uuidString.lowercased() }
    static var localArchive: Set<String> {
        get { Set((UserDefaults.standard.stringArray(forKey: localArchiveKey) ?? []).map { $0.lowercased() }) }
        set {
            if newValue.isEmpty { UserDefaults.standard.removeObject(forKey: localArchiveKey) }
            else { UserDefaults.standard.set(newValue.sorted(), forKey: localArchiveKey) }
        }
    }

    static func workspaceDisplayName(for path: String?) -> String {
        let trimmed = (path ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            return NSLocalizedString("chat.conversations.default_workspace", value: "Default Workspace", comment: "Fallback workspace group header")
        }
        let clean = trimmed.hasSuffix("/") && trimmed.count > 1 ? String(trimmed.dropLast()) : trimmed
        let last = URL(fileURLWithPath: clean).lastPathComponent
        return last.isEmpty ? clean : last
    }
}

@MainActor
enum IOSConversationDirectoryCache {
    static var directorySnapshot: [IOSCanonicalConversationSummary]?
    static var conversations: [IOSConversationDirectoryEntry] = []
}

struct ChatConversationsList: View {
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @State private var showHostConversations = false
    @State private var openHostSetup = false
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @AppStorage(AppleAppearancePreference.storageKey) private var appearance = "system"
    private var autoArchiveDays: Int { container.archiveDaysControl.value }
    let onSelect: (UUID?) -> Void
    var onContinueExpert: (IOSExpertHistoryContinuation) -> Void = { _ in }
    var onOpenHostConversation: ((IOSHostHandoffTarget) -> Void)? = nil
    @State private var expandedParents: Set<UUID> = []
    @State private var conversations: [IOSConversationDirectoryEntry]
    @State private var hostProfiles: [IOSPairedHostProfile] = AppleContinuityHost.directoryProfiles()
    @State private var userPinnedHostProfileID: String?
    @State private var activeContinuityHost: AppleContinuityHost?
    @State private var activeHostDisplayName = ""
    @State private var hostCatalog = AppleHostChatDirectory()
    @State private var hostDirectoryRequest: UUID?
    @State private var hostSelectionRevision = 0
    private var hostDirectoryLoading: Bool { hostDirectoryRequest != nil }
    @State private var hostDirectoryError: (reason: String, earlier: Bool)?
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @State private var previews: [UUID: IOSConversationListPreview] = [:]
    @State private var directorySnapshot: [IOSCanonicalConversationSummary]?
    @Binding var search: String
    @FocusState private var searchFocused: Bool
    @State private var pendingDelete: IOSConversationDirectoryEntry?
    @State private var renameTarget: (id: UUID, baseline: String)?
    @State private var renameDraft = ""
    @State private var directoryRequest: UUID?
    @State private var loadError: String?
    @State private var previewRefreshRevision = 0
    @State private var needsResponseOnly = false
    @State private var persistedWaitingIDs: Set<UUID> = []
    @State private var questionOwners: Set<UUID> = []
    @State private var pinReadFailure: (host: String, retryAfter: ContinuousClock.Instant)?
    @State private var hostPins: [String: WebAgentProvider.ConversationPin] = [:]
    @State private var writingIDs: Set<UUID> = []
    /// Archived here by an earlier version and not yet handed to Core.
    @State private var unmovedArchive = IOSConversationOrganizationStore.localArchive
    @State private var isArchivedSectionExpanded = false
    @State private var isFilteredArchiveExpanded = true

    init(
        search: Binding<String>,
        onSelect: @escaping (UUID?) -> Void,
        onContinueExpert: @escaping (IOSExpertHistoryContinuation) -> Void = { _ in },
        onOpenHostConversation: ((IOSHostHandoffTarget) -> Void)? = nil
    ) {
        self._search = search
        self.onSelect = onSelect
        self.onContinueExpert = onContinueExpert
        self.onOpenHostConversation = onOpenHostConversation
        self._directorySnapshot = State(initialValue: IOSConversationDirectoryCache.directorySnapshot)
        self._conversations = State(initialValue: IOSConversationDirectoryCache.conversations)
    }

    private struct PreviewLoadIdentity: Hashable { let lastActiveAt: Date; let refreshRevision: Int; let searching: Bool }
    private struct SearchIndexIdentity: Hashable { let active: Bool; let revision: Int }

    private var showListControls: Bool { !conversations.isEmpty || !hostCatalog.rows.isEmpty || !search.isEmpty || needsResponseOnly || searchFocused }
    private var query: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var visibleHostConversations: [AppleHostConversation] {
        guard !needsResponseOnly else { return [] }
        let localIDs = Set(conversations.map { $0.canonicalID.lowercased() })
        return hostCatalog.matching(query).filter { row in
            !localIDs.contains(row.id.lowercased())
                && !(activeContinuityHost.map { container.activeHandoff.isHolding(hostID: $0.hostID, conversationID: row.id) } ?? false)
        }
    }

    private func shelf(_ row: IOSConversationDirectoryEntry) -> AppleConversationShelf {
        row.hostBaseURL == nil ? row.shelf : (hostPins[row.canonicalID]?.shelf(for: row.shelf) ?? row.shelf)
    }

    /// Filed away by someone, or quiet for longer than the setting allows.
    private func isArchived(_ row: IOSConversationDirectoryEntry) -> Bool {
        shelf(row).isFiled(days: autoArchiveDays, active: row.id == container.chatManager.currentConversationId)
            || (!shelf(row).isPinned && unmovedArchive.contains(IOSConversationOrganizationStore.normalizedKey(for: row.id)))
    }

    private func pairedProvider(for row: IOSConversationDirectoryEntry) -> WebAgentProvider? {
        guard let host = WebAgentProvider.activePairedHostCredentials(),
              row.hostBaseURL == host.baseURL.absoluteString,
              WebAgentProvider.Config.normalizedFingerprint(row.hostCertificate) == WebAgentProvider.Config.normalizedFingerprint(host.pinnedCertificateSHA256),
              let identity = ModelSelectionManager.pairedWebHostIdentity(for: host.baseURL) else { return nil }
        return WebAgentProvider(config: .init(baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedCertificateSHA256, expectedHostId: identity))
    }

    private func setShelf(_ row: IOSConversationDirectoryEntry, _ change: AppleConversationShelf.Change) async throws {
        let id = row.canonicalID
        if row.hostBaseURL != nil {
            guard let provider = pairedProvider(for: row), let pin = hostPins[id] else { throw IOSApplicationRuntimeError.invalidResponse }
            try await provider.setConversationShelf(id, change, expectedRevision: pin.configurationRevision)
        } else {
            guard let revision = row.configurationRevision else { throw IOSApplicationRuntimeError.invalidResponse }
            let runtime = container.applicationRuntime
            try await Task.detached {
                let patch = String(decoding: try AppleJSONCodec.encoder.encode(change.patch), as: UTF8.self)
                let result = try runtime.patchConversationConfiguration(id: id, expectedRevision: revision, patchJSON: patch, updatedAtMs: Int64(Date.now.timeIntervalSince1970 * 1000))
                try result.requireCommitted()
                guard change.patch.allSatisfy({ result.snapshot?[$0.key] == .bool($0.value) }) else { throw IOSApplicationRuntimeError.invalidResponse }
            }.value
        }
    }

    private func organize(_ row: IOSConversationDirectoryEntry, _ change: AppleConversationShelf.Change) {
        guard writingIDs.insert(row.id).inserted else { return }
        Task {
            defer { writingIDs.remove(row.id) }
            do {
                try await setShelf(row, change)
                if unmovedArchive.remove(IOSConversationOrganizationStore.normalizedKey(for: row.id)) != nil {
                    IOSConversationOrganizationStore.localArchive = unmovedArchive
                }
                NolaHaptics.selection()
                await refresh()
            } catch {
                await refresh()
                loadError = StorageError.saveFailed(String(localized: "chat.history.retry")).localizedDescription
            }
        }
    }

    /// Hands the chats archived on this iPhone alone to Core, once each. A chat
    /// on a computer that is out of reach waits for the next visit.
    private func moveLocalArchiveToCore() async {
        var waiting = IOSConversationOrganizationStore.localArchive
        guard !waiting.isEmpty, directorySnapshot != nil, loadError == nil else { return }
        let known = Set(conversations.map { IOSConversationOrganizationStore.normalizedKey(for: $0.id) })
        waiting.formIntersection(known)
        var moved = false
        for row in conversations {
            let key = IOSConversationOrganizationStore.normalizedKey(for: row.id)
            guard waiting.contains(key), !Task.isCancelled else { continue }
            if !shelf(row).isArchived, !shelf(row).isPinned {
                let saved: Void?
                if let rawURL = row.hostBaseURL, let hostURL = URL(string: rawURL) {
                    saved = try? await IOSHostReadGate.read(from: hostURL, retry: false) {
                        try await setShelf(row, .archived(true))
                    }
                } else {
                    saved = try? await setShelf(row, .archived(true))
                }
                guard saved != nil else { continue }
                moved = true
            }
            waiting.remove(key)
        }
        IOSConversationOrganizationStore.localArchive = waiting
        unmovedArchive = waiting
        if moved { await refresh() }
    }

    private func sections() -> (pinned: [IOSConversationDirectoryEntry], regular: [IOSConversationDirectoryEntry], archived: [IOSConversationDirectoryEntry]) {
        let term = query
        var pinned = [IOSConversationDirectoryEntry](), regular = [IOSConversationDirectoryEntry](), archived = [IOSConversationDirectoryEntry]()
        for row in conversations {
            if needsResponseOnly && !waiting(row.id) { continue }
            guard term.isEmpty || title(row).localizedStandardContains(term) || previews[row.id]?.matches(term) == true || (row.workspaceRoot?.localizedStandardContains(term) == true) else { continue }
            if shelf(row).isPinned { pinned.append(row) }
            else if isArchived(row) { archived.append(row) }
            else { regular.append(row) }
        }
        // Mobile displays a flat conversation list without workspace grouping.
        return (pinned, regular, archived)
    }

    private var ambientCanvas: some View {
        (colorScheme == .dark ? Color.black : DesignTokens.backgroundColor)
            .ignoresSafeArea()
    }

    var body: some View {
        let (pinnedConversations, regularConversations, archivedConversations) = sections()
        let hostConversations = visibleHostConversations
        // A paired directory and the local shelf resolve independently. Don't
        // announce "no results" or remove the picker while the host is pending.
        let awaitingHost = !hostProfiles.isEmpty && activeContinuityHost == nil && hostDirectoryError == nil
        let hasHostSection = !needsResponseOnly && (awaitingHost || hostDirectoryLoading || hostDirectoryError != nil
            || !hostConversations.isEmpty || (hostProfiles.count > 1 && query.isEmpty))
        let archiveExpanded = needsResponseOnly || !query.isEmpty ? $isFilteredArchiveExpanded : $isArchivedSectionExpanded
        VStack(spacing: 0) {
            pinnedTopBar.padding(.horizontal, pageInset).padding(.top, 8).padding(.bottom, 6)
            List {
                if showListControls {
                    listHeader.listRowInsets(EdgeInsets()).listRowSeparator(.hidden).listRowBackground(Color.clear)
                }
                if let loadError {
                    Section {
                        Text(loadError).foregroundStyle(DesignTokens.contentColor)
                        Button(String(localized: "common.retry")) { Task { await refresh() } }
                    }
                    .listRowBackground(Color.clear).listRowSeparatorTint(DesignTokens.borderColor)
                    .accessibilityIdentifier("chat.history.error")
                }
                if directorySnapshot == nil && loadError == nil && !hasHostSection {
                    ProgressView().frame(maxWidth: .infinity).listRowSeparator(.hidden).listRowBackground(Color.clear)
                } else if conversations.isEmpty && !hasHostSection && query.isEmpty && !needsResponseOnly && loadError == nil {
                    emptyConversationsView.listRowSeparator(.hidden).listRowBackground(Color.clear)
                } else if loadError == nil && pinnedConversations.isEmpty && regularConversations.isEmpty && archivedConversations.isEmpty && !hasHostSection {
                    if !query.isEmpty && !IOSConversationListPreview.missing(in: conversations, cache: previews, visit: previewRefreshRevision).isEmpty {
                        ProgressView().frame(maxWidth: .infinity).listRowSeparator(.hidden).listRowBackground(Color.clear)
                    } else {
                        NolaEmptyPage(
                            icon: query.isEmpty ? "checkmark.circle" : "magnifyingglass",
                            title: query.isEmpty && needsResponseOnly ? "activity.emptyResponse" : "chat.history.no_results"
                        ) {
                            Button {
                                dismissSearchKeyboard()
                                search = ""
                                needsResponseOnly = false
                            } label: {
                                Text(needsResponseOnly ? LocalizedStringKey("activity.resetFilters") : "chat.history.search.clear")
                            }
                            .accessibilityIdentifier("chat.conversations.reset")
                        }
                        .listRowSeparator(.hidden).listRowBackground(Color.clear)
                    }
                }
                if container.activeHandoff.isHolding,
                   let heldTarget = container.activeHandoff.target,
                   let heldSession = container.activeHandoff.session {
                    activeHandoffSection(target: heldTarget, session: heldSession)
                }
                if !pinnedConversations.isEmpty {
                    Section {
                        ForEach(pinnedConversations, id: \.id) { conversationRow($0) }
                    } header: {
                        IOSHubSectionHeader(
                            title: String(localized: "chat.conversations.section.pinned", defaultValue: "Pinned"),
                            dotColor: DesignTokens.warningColor
                        )
                        .textCase(nil)
                    }
                }
                if !regularConversations.isEmpty {
                    Section {
                        ForEach(regularConversations, id: \.id) { conversationRow($0) }
                    } header: {
                        if !pinnedConversations.isEmpty || hasHostSection {
                            IOSHubSectionHeader(title: String(localized: "workspace.today.recent"))
                                .textCase(nil)
                        }
                    }
                }
                if hasHostSection {
                    hostConversationsSection(hostConversations)
                }
                if !archivedConversations.isEmpty {
                    Section {
                        Button {
                            withAnimation(DesignTokens.disclosureAnimation) { archiveExpanded.wrappedValue.toggle() }
                        } label: {
                            HStack(spacing: 8) {
                                Image(systemName: "archivebox").font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
                                Text(String(format: NSLocalizedString("chat.conversations.section.archived_count", value: "Archived (%d)", comment: "Collapsible archived conversations section header"), archivedConversations.count))
                                    .font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                                Spacer()
                                Image(systemName: archiveExpanded.wrappedValue ? "chevron.down" : "chevron.forward")
                                    .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            }
                            .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowSeparator(.hidden).listRowBackground(Color.clear)
                        .listRowInsets(EdgeInsets(top: 10, leading: pageInset, bottom: 4, trailing: pageInset))
                        .accessibilityIdentifier("chat.conversations.archived.toggle")

                        if archiveExpanded.wrappedValue {
                            ForEach(archivedConversations, id: \.id) { conversationRow($0) }
                        }
                    }
                }
            }
            .listStyle(.plain)
            .modifier(IOSWorkspaceTopEdge())
            .scrollContentBackground(.hidden)
            .background(Color.clear)
            .accessibilityIdentifier("chat.conversations.list")
            .scrollDismissesKeyboard(.interactively)
        }
        .background(ambientCanvas)
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(horizontalSizeClass == .compact ? .hidden : .visible, for: .navigationBar)
        .toolbarBackground(.hidden, for: .navigationBar)
        .task { await container.archiveDaysControl.refresh(from: container.applicationRuntime) }
        .sheet(isPresented: $showHostConversations, onDismiss: {
            guard openHostSetup else { return }
            openHostSetup = false
            NotificationCenter.default.post(name: .nolaOpenModelTab, object: IOSModelSetupSection.host,
                                            userInfo: ["connectionsTab": true])
        }) {
            IOSHostConversationPicker {
                openHostSetup = true
                showHostConversations = false
            }
            .environmentObject(container)
        }
        .task {
            await refresh(automatic: true)
            await moveLocalArchiveToCore()
        }
        // The host directory must not wait for local shelf migration or for
        // the paired pin request at the end of the local list refresh.
        .task(id: hostSelectionRevision) {
            await refreshHostDirectory(retry: hostSelectionRevision != 0)
        }
        .onReceive(NotificationCenter.default.publisher(for: ModelSelectionManager.webHostCredentialsChanged).receive(on: RunLoop.main)) { _ in
            selectHost(nil)
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaConversationRenamed).receive(on: RunLoop.main)) { _ in
            Task { await refresh(automatic: true) }
        }
        .onCoreChange([.conversations, .agents]) { Task { await refresh(automatic: true) } }
        .task(id: previewRefreshRevision) { await observeQuestions() }
        .onChange(of: query) { _, _ in isFilteredArchiveExpanded = true }
        .onChange(of: needsResponseOnly) { _, _ in isFilteredArchiveExpanded = true }
        .onChange(of: scenePhase) { oldPhase, newPhase in
            if newPhase == .active {
                container.activeHandoff.refreshLeaseOnForeground()
            }
            guard oldPhase == .background else { return }
            if conversations.contains(where: { $0.hostBaseURL != nil }) {
                Task { await refresh(automatic: true) }
            }
            Task { await refreshHostDirectory(retry: false) }
        }
        .refreshable {
            async let local: Void = refresh(forcePreviews: true)
            await refreshHostDirectory(retry: true)
            await local
        }
        .task(id: SearchIndexIdentity(active: !query.isEmpty, revision: previewRefreshRevision)) {
            guard !query.isEmpty else { return }
            for entry in IOSConversationListPreview.missing(in: conversations, cache: previews, visit: previewRefreshRevision) {
                guard !Task.isCancelled else { return }
                await loadPreview(entry)
            }
        }
        .alert(String(localized: "chat.history.delete.title"), isPresented: Binding(get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }), presenting: pendingDelete) { conversation in
            Button(L10n.commonDelete, role: .destructive) {
                pendingDelete = nil
                Task {
                    do {
                        try await container.chatManager.clearConversation(conversation.id)
                        await refresh()
                    } catch {
                        await refresh()
                        loadError = error.localizedDescription
                    }
                }
            }
            Button(L10n.cancel, role: .cancel) { pendingDelete = nil }
        }
        .alert(String(localized: "chat.conversations.rename", defaultValue: "Rename Conversation"), isPresented: Binding(get: { renameTarget != nil }, set: { if !$0 { renameTarget = nil } }), presenting: renameTarget) { target in
            TextField(String(localized: "chat.conversations.title_field", defaultValue: "Title"), text: $renameDraft)
            Button(L10n.cancel, role: .cancel) { renameTarget = nil }
            Button(L10n.done) {
                renameTarget = nil
                let trimmed = renameDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !trimmed.isEmpty, trimmed != target.baseline else { return }
                do {
                    try container.conversationStore?.updateConversationTitle(conversationId: target.id, title: trimmed)
                    if container.chatManager.currentConversationId == target.id {
                        NotificationCenter.default.post(name: .nolaConversationRenamed, object: target.id, userInfo: ["title": trimmed])
                    }
                    Task { await refresh() }
                } catch { loadError = error.localizedDescription }
            }
        }
    }


    @ViewBuilder
    private func activeHandoffSection(target: IOSHostHandoffTarget, session: IOSHostHandoffSession) -> some View {
        let copy = AppleContinuityText(locale)
        let displayTitle = target.row.displayTitle ?? copy("untitled")
        let dotColor: Color = session.failure != nil || session.warning != nil
            ? DesignTokens.dangerColor
            : (session.releasing || session.starting ? DesignTokens.warningColor : DesignTokens.successColor)
        let subtitle: String = {
            if session.releasing { return copy("releasing") }
            if session.starting { return copy("takingOver") }
            let trimmedDraft = session.draft.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedDraft.isEmpty { return "\(String(localized: "chat.history.draft")) · \(trimmedDraft)" }
            if session.busy { return String(localized: "chat.history.running") }
            return "\(target.hostName) · \(copy("here"))"
        }()
        Section {
            HStack(spacing: 12) {
                Button {
                    dismissSearchKeyboard()
                    if let onOpenHostConversation {
                        onOpenHostConversation(target)
                    } else {
                        showHostConversations = true
                    }
                } label: {
                    HStack(spacing: 11) {
                        ZStack {
                            Circle()
                                .fill(dotColor.opacity(colorScheme == .dark ? 0.22 : 0.14))
                                .frame(width: 36, height: 36)
                            Image(systemName: "desktopcomputer")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(dotColor)
                        }
                        .accessibilityHidden(true)
                        VStack(alignment: .leading, spacing: 3) {
                            HStack(spacing: 6) {
                                Circle()
                                    .fill(dotColor)
                                    .frame(width: 7, height: 7)
                                    .accessibilityHidden(true)
                                Text(verbatim: displayTitle)
                                    .font(.callout.weight(.semibold))
                                    .foregroundStyle(DesignTokens.contentColor)
                                    .lineLimit(1)
                            }
                            Text(verbatim: subtitle)
                                .font(.subheadline)
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .lineLimit(1)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("chat.handoff.active.resume")

                Button {
                    Task {
                        if await container.activeHandoff.releaseCurrent() {
                            await refreshHostDirectory(retry: true)
                        }
                    }
                } label: {
                    Group {
                        if session.releasing {
                            ProgressView().controlSize(.small)
                        } else {
                            Text(verbatim: copy("release"))
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .foregroundStyle(DesignTokens.contentColor)
                    .padding(.horizontal, 12)
                    .frame(minHeight: 32)
                    .background(DesignTokens.rowFillColor, in: Capsule(style: .continuous))
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(session.releasing)
                .accessibilityIdentifier("chat.handoff.list.release")
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .fill(DesignTokens.surfaceColor)
                    .overlay(
                        RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                            .strokeBorder(dotColor.opacity(colorScheme == .dark ? 0.35 : 0.25), lineWidth: 1)
                    )
            )
            .listRowSeparator(.hidden)
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 6, leading: pageInset, bottom: 6, trailing: pageInset))
        } header: {
            IOSHubSectionHeader(title: copy("here"), dotColor: dotColor)
                .textCase(nil)
        }
    }

    @ViewBuilder
    private func hostConversationsSection(_ rows: [AppleHostConversation]) -> some View {
        let copy = AppleContinuityText(locale)
        let headerTitle = activeHostDisplayName.isEmpty ? copy("hostTitle") : activeHostDisplayName
        Section {
            if let failure = hostDirectoryError {
                HStack(spacing: 10) {
                    Image(systemName: "wifi.exclamationmark")
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Text(verbatim: copy(failure.reason))
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button(copy("retry")) { Task { await refreshHostDirectory(earlier: failure.earlier, retry: true) } }
                        .font(.subheadline.weight(.medium))
                        .buttonStyle(.borderless)
                        .disabled(hostDirectoryLoading)
                }
                .padding(.vertical, 6)
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 0, leading: pageInset, bottom: 0, trailing: pageInset))
            } else if rows.isEmpty && (activeContinuityHost == nil || hostDirectoryLoading) {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(verbatim: headerTitle)
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 10)
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
                .listRowInsets(EdgeInsets(top: 0, leading: pageInset, bottom: 0, trailing: pageInset))
            } else if rows.isEmpty && hostCatalog.rows.isEmpty {
                Text(verbatim: copy("hostEmpty"))
                    .font(.subheadline)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .listRowBackground(Color.clear)
            }
            if !rows.isEmpty {
                ForEach(rows) { row in
                    hostConversationRow(row)
                }
                if hostCatalog.nextOffset != nil && query.isEmpty && hostDirectoryError == nil {
                    Button {
                        Task { await refreshHostDirectory(earlier: true) }
                    } label: {
                        HStack(spacing: 8) {
                            if hostDirectoryLoading { ProgressView().controlSize(.small) }
                            Text(verbatim: copy("loadEarlier"))
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .frame(maxWidth: .infinity, minHeight: 44)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .disabled(hostDirectoryLoading)
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 0, leading: pageInset, bottom: 0, trailing: pageInset))
                    .accessibilityIdentifier("chat.handoff.earlier")
                }
            }
        } header: {
            HStack(spacing: 6) {
                Image(systemName: "desktopcomputer")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(DesignTokens.successColor)
                    .accessibilityHidden(true)
                Text(verbatim: headerTitle)
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .lineLimit(1)
                Spacer(minLength: 8)
                if hostProfiles.count > 1 {
                    Menu {
                        ForEach(hostProfiles) { profile in
                            Button {
                                selectHost(profile.hostID)
                            } label: {
                                if profile.hostID == (activeContinuityHost?.hostID ?? userPinnedHostProfileID) {
                                    Label(profile.computerName, systemImage: "checkmark")
                                } else {
                                    Text(verbatim: profile.computerName)
                                }
                            }
                        }
                    } label: {
                        Label(copy("switchHost"), systemImage: "arrow.left.arrow.right")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                    }
                    .buttonStyle(.plain)
                }
                if hostDirectoryLoading {
                    if !rows.isEmpty { ProgressView().controlSize(.mini) }
                } else {
                    Button {
                        Task { await refreshHostDirectory(retry: true) }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .frame(width: 28, height: 28)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text(String(localized: "common.refresh")))
                }
            }
            .textCase(nil)
        }
    }

    private func hostConversationRow(_ row: AppleHostConversation) -> some View {
        let copy = AppleContinuityText(locale)
        let locked = row.handoff?.active == true
        let displayTitle = row.displayTitle ?? copy("untitled")
        return Button {
            dismissSearchKeyboard()
            guard let host = activeContinuityHost, host.stillSelected else {
                showHostConversations = true
                return
            }
            let target = IOSHostHandoffTarget(
                host: host,
                hostName: activeHostDisplayName.isEmpty ? copy("hostTitle") : activeHostDisplayName,
                storeEpoch: hostCatalog.storeEpoch,
                row: row
            )
            if let onOpenHostConversation {
                onOpenHostConversation(target)
            } else {
                showHostConversations = true
            }
        } label: {
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    if locked {
                        Image(systemName: "lock.fill")
                            .font(.caption)
                            .foregroundStyle(DesignTokens.warningColor)
                            .accessibilityLabel(Text(verbatim: copy("locked")))
                    }
                    Text(verbatim: displayTitle)
                        .font(.callout.weight(.medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(1)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let date = row.changedAt {
                        Text(date, format: Calendar.current.isDateInToday(date) ? .dateTime.hour().minute() : .dateTime.month().day())
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(DesignTokens.mutedContentColor)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                }
                HStack(spacing: 6) {
                    if locked {
                        Text(verbatim: copy("locked"))
                            .font(.subheadline)
                            .foregroundStyle(DesignTokens.warningColor)
                            .lineLimit(1)
                    } else if let live = row.live {
                        AppleLiveLine(chat: live).font(.subheadline)
                    } else if !row.summary.isEmpty {
                        Text(verbatim: row.summary)
                            .font(.subheadline)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(1)
                    } else {
                        Text(verbatim: activeHostDisplayName)
                            .font(.subheadline)
                            .foregroundStyle(DesignTokens.mutedContentColor)
                            .lineLimit(1)
                    }
                }
            }
            .padding(.vertical, 11)
            .frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(locked)
        .opacity(locked ? 0.65 : 1)
        .listRowSeparator(.visible)
        .listRowSeparatorTint(IOSHubPalette.hairline(colorScheme))
        .listRowBackground(Color.clear)
        .listRowInsets(EdgeInsets(top: 0, leading: pageInset, bottom: 0, trailing: pageInset))
        .accessibilityIdentifier("chat.handoff.select." + row.id)
    }

    private func selectHost(_ id: String?) {
        // Retire the previous rows and their owner together, before an old
        // network response has a chance to populate the new selection.
        userPinnedHostProfileID = id
        hostDirectoryRequest = nil
        activeContinuityHost = nil
        activeHostDisplayName = hostProfiles.first { $0.hostID == id }?.computerName ?? ""
        hostCatalog = AppleHostChatDirectory()
        hostDirectoryError = nil
        hostSelectionRevision += 1
    }

    private func refreshHostDirectory(earlier: Bool = false, retry: Bool = false) async {
        guard !hostDirectoryLoading, !Task.isCancelled else { return }
        let profiles = AppleContinuityHost.directoryProfiles()
        hostProfiles = profiles
        guard !profiles.isEmpty else {
            activeContinuityHost = nil
            activeHostDisplayName = ""
            hostCatalog = AppleHostChatDirectory()
            hostDirectoryError = nil
            return
        }
        let request = UUID()
        hostDirectoryRequest = request
        defer { if hostDirectoryRequest == request { hostDirectoryRequest = nil } }
        do {
            let chosen: AppleContinuityHost
            if earlier, let current = activeContinuityHost {
                chosen = current
            } else if let pinnedID = userPinnedHostProfileID,
                      let profile = profiles.first(where: { $0.hostID == pinnedID }) {
                chosen = try .directoryHost(profile)
            } else {
                userPinnedHostProfileID = nil
                chosen = try .active()
            }
            let baseCatalog = (earlier && activeContinuityHost?.hostID == chosen.hostID) ? hostCatalog : AppleHostChatDirectory()
            let next = try await baseCatalog.loading(chosen, earlier: earlier, automatic: !retry)
            guard !Task.isCancelled, hostDirectoryRequest == request, chosen.stillSelected else { return }
            activeContinuityHost = chosen
            let savedName = profiles.first(where: { $0.hostID == chosen.hostID })?.computerName.trimmingCharacters(in: .whitespacesAndNewlines)
            if let savedName, !savedName.isEmpty {
                activeHostDisplayName = savedName
            } else {
                activeHostDisplayName = IOSPairedHostProfile.computerName(for: chosen.endpoint.baseURL, reported: next.reportedName)
            }
            hostCatalog = next
            hostDirectoryError = nil
        } catch {
            guard !Task.isCancelled, hostDirectoryRequest == request else { return }
            let reason = IOSConversationActions.failure(error, fallback: "loadFailed")
            hostDirectoryError = (reason, earlier)
            if activeContinuityHost == nil {
                let selected = userPinnedHostProfileID.flatMap { id in profiles.first { $0.hostID == id } }
                activeHostDisplayName = (selected ?? IOSPairedHostRoster.activeProfile())?.computerName ?? ""
            }
        }
    }

    private func conversationSummary(_ conversation: IOSConversationDirectoryEntry, isActive: Bool) -> some View {
        let preview = previews[conversation.id]
        let date = conversation.lastActiveAt
        let bot = conversation.botReplyIdentity
        let displayTitle = title(conversation)
        return HStack(alignment: .center, spacing: 11) {
            if let bot {
                AppleBotAvatarBadge(bot: bot, size: 38)
            }
            VStack(alignment: .leading, spacing: 4) {
                HStack(alignment: .firstTextBaseline, spacing: 7) {
                    if waiting(conversation.id), !questionOwners.contains(conversation.id) {
                        Image(systemName: "hand.raised.fill").font(.caption).foregroundStyle(DesignTokens.warningColor)
                            .accessibilityLabel(Text("workspace.today.needsResponse"))
                    }
                    if let bot {
                        HStack(spacing: 4) {
                            Text(verbatim: bot.name)
                                .font(.callout.weight(.semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                                .lineLimit(1)
                            if displayTitle.caseInsensitiveCompare(bot.name) != .orderedSame {
                                Text(verbatim: "·")
                                    .font(.callout)
                                    .foregroundStyle(.tertiary)
                                Text(displayTitle)
                                    .font(.callout.weight(isActive ? .semibold : .regular))
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                    .lineLimit(1)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    } else {
                        Text(displayTitle).font(.callout.weight(isActive ? .semibold : .medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
                    }
                    Text(date, format: Calendar.current.isDateInToday(date) ? .dateTime.hour().minute() : .dateTime.month().day())
                        .font(.caption.monospacedDigit()).foregroundStyle(DesignTokens.mutedContentColor).fixedSize(horizontal: true, vertical: false)
                }
                HStack(spacing: 6) {
                    if let experts = preview?.experts, !experts.isEmpty {
                        Label(experts.count == 1 ? experts[0] : String(experts.count), systemImage: "person.2")
                            .font(.caption).lineLimit(1).frame(maxWidth: 100, alignment: .leading)
                    }
                    if questionOwners.contains(conversation.id) {
                        Label("activity.status.waiting_input", systemImage: "questionmark.bubble")
                            .foregroundStyle(DesignTokens.primaryColor)
                    } else if let draft = preview?.draft, !draft.isEmpty {
                        Text("chat.history.draft").foregroundStyle(DesignTokens.warningColor).fixedSize()
                        Text(verbatim: draft).lineLimit(1)
                    } else if let error = preview?.error {
                        Text(verbatim: error).font(.caption).lineLimit(3)
                            .accessibilityIdentifier("chat.conversation.previewError.\(conversation.id.uuidString.lowercased())")
                    } else if let live = AppleLiveChats.shared[conversation.canonicalID] {
                        AppleLiveLine(chat: live)
                    } else if let execution = container.chatManager.conversationExecutions[conversation.id] {
                        // A chat on another computer, which the Core of this iPhone does not run.
                        ChatConversationLivePreview(execution: execution, preview: preview?.message ?? "")
                    } else if let preview {
                        Text(verbatim: preview.message.isEmpty ? String(localized: "chat.history.no_messages") : preview.message).lineLimit(1)
                    } else {
                        // Reserve one Dynamic Type line until Core supplies this row's preview.
                        Text(verbatim: " ").hidden().accessibilityHidden(true)
                    }
                }
                .font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
            }
        }
        .padding(.vertical, 11)
        .frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
        .overlay(alignment: .leading) {
            if isActive { Capsule().fill(DesignTokens.contentColor).frame(width: 2, height: 16).padding(.leading, -10) }
        }
        .contentShape(Rectangle())
    }

    private func conversationRow(_ conversation: IOSConversationDirectoryEntry) -> some View {
        let isActive = container.chatManager.currentConversationId == conversation.id
        let isLocalCanonical = conversation.canonicalID.caseInsensitiveCompare(conversation.id.uuidString) == .orderedSame
        let pinned = shelf(conversation).isPinned
        let archived = isArchived(conversation)
        let pinLabel = pinned ? String(localized: "chat.conversations.unpin", defaultValue: "Unpin") : String(localized: "chat.conversations.pin", defaultValue: "Pin")
        let pinIcon = pinned ? "pin.slash" : "pin"
        let archiveLabel = archived ? String(localized: "chat.conversations.unarchive", defaultValue: "Move out of archive") : String(localized: "chat.conversations.archive", defaultValue: "Archive")
        let archiveIcon = archived ? "tray.and.arrow.up" : "archivebox"
        let isRunning = container.chatManager.conversationExecutions[conversation.id]?.processingState.blocksInput == true
        return VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .center, spacing: 4) {
                Button {
                    dismissSearchKeyboard()
                    guard isLocalCanonical else {
                        NotificationCenter.default.post(name: .nolaOpenChatTab, object: conversation.canonicalID)
                        return
                    }
                    onSelect(conversation.id)
                } label: {
                    conversationSummary(conversation, isActive: isActive)
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(isActive ? .isSelected : [])
                .accessibilityIdentifier("chat.conversation.\(conversation.id.uuidString.lowercased())")
                .task(id: PreviewLoadIdentity(lastActiveAt: conversation.lastActiveAt, refreshRevision: previewRefreshRevision, searching: !query.isEmpty)) {
                    if query.isEmpty { await loadPreview(conversation) }
                }
                .contextMenu {
                    Button(pinLabel, systemImage: pinIcon) { organize(conversation, .pinned(!pinned)) }
                    Button(archiveLabel, systemImage: archiveIcon) { organize(conversation, .archived(!archived)) }
                    if isLocalCanonical {
                        Button(String(localized: "chat.conversations.rename", defaultValue: "Rename"), systemImage: "pencil") {
                            let current = title(conversation)
                            renameDraft = current
                            renameTarget = (conversation.id, current)
                        }
                        Button(isRunning ? String(localized: "chat.history.stop_before_delete") : L10n.commonDelete, systemImage: "trash", role: .destructive) { pendingDelete = conversation }
                            .disabled(isRunning)
                    }
                }
                if previews[conversation.id]?.hasRoom == true {
                    Button {
                        dismissSearchKeyboard()
                        if !expandedParents.insert(conversation.id).inserted { expandedParents.remove(conversation.id) }
                    } label: {
                        Image(systemName: expandedParents.contains(conversation.id) ? "chevron.down" : "chevron.forward")
                            .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            .frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(Text("expert.history.title"))
                    .accessibilityValue(expandedParents.contains(conversation.id) ? Text("expert.history.expanded") : Text("expert.history.collapsed"))
                    .accessibilityIdentifier("chat.children.toggle." + conversation.id.uuidString.lowercased())
                }
            }
            if expandedParents.contains(conversation.id) {
                IOSExpertChildrenBranch(parentID: conversation.canonicalID, runtime: container.applicationRuntime, refreshRevision: previewRefreshRevision, onContinue: onContinueExpert)
                    .padding(.leading, 18)
            }
        }
        .padding(.vertical, 0)
        .listRowSeparator(.visible)
        .listRowSeparatorTint(IOSHubPalette.hairline(colorScheme))
        .listRowBackground(
            isActive
                ? (colorScheme == .dark ? Color.white.opacity(0.06) : Color.black.opacity(0.04))
                : Color.clear
        )
        .listRowInsets(EdgeInsets(top: 0, leading: pageInset, bottom: 0, trailing: pageInset))
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            Button { organize(conversation, .pinned(!pinned)) } label: { Label(pinLabel, systemImage: pinIcon) }
                .tint(.orange)
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if isLocalCanonical {
                Button(role: .destructive) { pendingDelete = conversation } label: { Label(L10n.commonDelete, systemImage: "trash") }
                    .tint(.red).disabled(isRunning)
                Button {
                    let current = title(conversation)
                    renameDraft = current
                    renameTarget = (conversation.id, current)
                } label: {
                    Label(String(localized: "chat.conversations.rename", defaultValue: "Rename"), systemImage: "pencil")
                }
                .tint(Color(red: 72 / 255, green: 72 / 255, blue: 78 / 255))
            }
            Button { organize(conversation, .archived(!archived)) } label: { Label(archiveLabel, systemImage: archiveIcon) }.tint(.indigo)
        }
    }

    private func startConversation() {
        dismissSearchKeyboard()
        // A first visit to the model guide is a draft, not a saved conversation.
        // Keep configured chats on their existing canonical creation path.
        if container.chatManager.getCurrentModel() == nil {
            onSelect(nil)
            return
        }
        guard let id = container.chatManager.startConversation(title: nil, language: nil) else {
            loadError = String(localized: "chat.history.create_failed")
            return
        }
        directoryRequest = nil
        directorySnapshot = nil
        onSelect(id)
    }

    private var emptyConversationsView: some View {
        NolaEmptyPage(icon: "bubble.left.and.bubble.right", title: "chat.history.empty.title", message: "chat.history.empty.message") {
            Button(action: startConversation) {
                Label("chat.history.empty.action", systemImage: "square.and.pencil")
            }
            .accessibilityIdentifier("chat.conversations.start")
        }
    }

    private func toolbarIcon(_ image: Image, selected: Bool = false) -> some View {
        image.resizable().scaledToFit()
            .frame(width: 16, height: 16).foregroundStyle(DesignTokens.contentColor)
            .frame(width: 36, height: 36)
            .glassSurface(in: Circle(), strong: selected, borderColor: DesignTokens.hairlineBorderColor(for: colorScheme), borderWidth: 0.65, interactive: false)
            .frame(width: 44, height: 44).contentShape(Circle())
    }

    private var pinnedTopBar: some View {
        HStack {
            IOSWorkspacePageHeading(title: L10n.chatTitle)
            HStack(spacing: 0) {
                if showListControls {
                    Menu {
                        Picker("notifications.filter.title", selection: $needsResponseOnly) {
                            Text("activity.all").tag(false)
                            Text("workspace.today.needsResponse").tag(true)
                        }
                        .pickerStyle(.inline)
                    } label: {
                        toolbarIcon(Image(systemName: needsResponseOnly ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease"), selected: needsResponseOnly)
                    }
                    .accessibilityLabel(Text("notifications.filter.title"))
                    .accessibilityValue(needsResponseOnly ? Text("workspace.today.needsResponse") : Text("activity.all"))
                    .accessibilityIdentifier("chat.conversations.filter")
                }
                if hostProfiles.isEmpty {
                    let copy = AppleContinuityText(locale)
                    Button {
                        dismissSearchKeyboard()
                        NotificationCenter.default.post(name: .nolaOpenModelTab, object: IOSModelSetupSection.host,
                                                        userInfo: ["connectionsTab": true])
                    } label: {
                        toolbarIcon(Image(systemName: "desktopcomputer"))
                    }
                    .buttonStyle(.nolaTactileControl)
                    .accessibilityLabel(Text(verbatim: copy("hostTitle")))
                    .accessibilityHint(Text(verbatim: copy("hostEntryHint")))
                    .accessibilityIdentifier("chat.conversations.host")
                }
                Button(action: startConversation) {
                    toolbarIcon(Image("nola-edit").renderingMode(.template))
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(Text(String(localized: "chat.history.empty.action")))
                .accessibilityIdentifier("chat.conversations.new")
            }
        }
        .frame(minHeight: 52)
    }

    private var listHeader: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 9) {
                Image("nola-search").renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 16, height: 16).foregroundStyle(.secondary).accessibilityHidden(true)
                TextField("", text: $search, prompt: Text(String(localized: "chat.history.search")).foregroundColor(.secondary))
                    .font(.subheadline).focused($searchFocused).submitLabel(.search).autocorrectionDisabled()
                    .onSubmit { dismissSearchKeyboard() }
                    .accessibilityIdentifier("chat.conversations.search")
                if !search.isEmpty {
                    Button { search = "" } label: {
                        Image(systemName: "xmark.circle.fill").font(.subheadline).foregroundStyle(.secondary).frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(Text("chat.history.search.clear"))
                    .accessibilityIdentifier("chat.conversations.search.clear")
                }
            }
            .padding(.leading, 16).padding(.trailing, search.isEmpty ? 16 : 2).frame(minHeight: 42)
            .glassSurface(
                in: Capsule(style: .continuous), strong: searchFocused,
                borderColor: searchFocused ? DesignTokens.focusBorderColor(for: colorScheme) : DesignTokens.hairlineBorderColor(for: colorScheme),
                borderWidth: searchFocused ? 1.0 : 0.75, interactive: false
            )
            .contentShape(Capsule())
            .onTapGesture { searchFocused = true }
            if needsResponseOnly {
                Button { needsResponseOnly = false } label: {
                    Label("workspace.today.needsResponse", systemImage: "xmark.circle.fill")
                        .font(.footnote.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(minHeight: 44).contentShape(Rectangle())
                }
                .accessibilityIdentifier("chat.conversations.filter.clear")
            }
        }
        .buttonStyle(.plain)
        .padding(.horizontal, pageInset).padding(.vertical, 6).background(Color.clear)
    }

    // Observe question availability even for rows hidden by the response
    // filter. Streaming deltas must not re-filter the entire directory.
    @MainActor private func observeQuestions() async {
        let executions = container.chatManager.conversationExecutions
        func update() {
            let owners = Set<UUID>(executions.compactMap { $0.value.pendingV2UserQuestion == nil ? nil : $0.key })
            if owners != questionOwners { questionOwners = owners }
        }
        update()
        let changes = executions.values.map {
            $0.$pendingV2UserQuestions.map(\.isEmpty).removeDuplicates().dropFirst()
        }
        for await _ in Publishers.MergeMany(changes).values {
            guard !Task.isCancelled else { return }
            update()
        }
    }

    private func waiting(_ id: UUID) -> Bool {
        if persistedWaitingIDs.contains(id) || questionOwners.contains(id) { return true }
        guard let execution = container.chatManager.conversationExecutions[id] else { return false }
        return execution.pendingHostPermissionRequest != nil
            || execution.localAgentPermissionRequest != nil
    }

    private func dismissSearchKeyboard() {
        searchFocused = false
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }

    private func title(_ conversation: IOSConversationDirectoryEntry) -> String {
        IOSConversationTitlePresentationPolicy.displayTitle(conversation.title, conversationID: conversation.id.uuidString, fallback: L10n.chatConversationDefaultTitle)
    }

    private func loadPreview(_ entry: IOSConversationDirectoryEntry) async {
        let previous = previews[entry.id]
        guard previous?.checkedOnVisit != previewRefreshRevision else { return }
        let runtime = container.applicationRuntime
        let revision = previewRefreshRevision
        let preview = await Task.detached(priority: .utility) {
            await IOSConversationListPreview.read(entry, runtime: runtime, previous: previous, visit: revision)
        }.value
        guard !Task.isCancelled, previewRefreshRevision == revision else { return }
        previews[entry.id] = preview
    }

    private func refresh(forcePreviews: Bool = false, automatic: Bool = false) async {
        let runtime = container.applicationRuntime, request = UUID()
        directoryRequest = request
        do {
            let previous = directorySnapshot
            let (snapshot, directory, waitingIDs) = try await Task.detached {
                let snapshot = try runtime.listRootConversations()
                let changed = forcePreviews || snapshot != previous
                let directory = changed ? try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime, summaries: snapshot) : nil
                let waitingIDs: Set<UUID>? = (try? IOSWorkspaceReadFacts.snapshot(runtime: runtime)).map { facts in
                    Set(facts.conversations.filter(\.needs_response).compactMap { UUID(uuidString: $0.conversation_id) })
                }
                return (snapshot, directory, waitingIDs)
            }.value
            guard !Task.isCancelled, directoryRequest == request else { return }
            if let waitingIDs { persistedWaitingIDs = waitingIDs }
            if let directory {
                let ids = Set(directory.map(\.id))
                previews = previews.filter { ids.contains($0.key) }
                if forcePreviews { for id in previews.keys { previews[id]?.hasCurrentMessage = false } }
                expandedParents.formIntersection(ids)
                conversations = directory
                directorySnapshot = snapshot
                IOSConversationDirectoryCache.conversations = directory
                IOSConversationDirectoryCache.directorySnapshot = snapshot
            }
            previewRefreshRevision += 1
            loadError = nil
            let remote = conversations.filter { $0.hostBaseURL != nil }
            guard let first = remote.first(where: { pairedProvider(for: $0) != nil }),
                  let provider = pairedProvider(for: first), let host = provider.journalSourceHostID else { return }
            if automatic, let failure = pinReadFailure, failure.host == host, ContinuousClock.now < failure.retryAfter { return }
            let ids = remote.filter { $0.hostBaseURL == first.hostBaseURL && $0.hostCertificate == first.hostCertificate }
            let pins: [String: WebAgentProvider.ConversationPin]
            do {
                pins = try await provider.conversationPins(ids.map(\.canonicalID), retry: !automatic)
            } catch {
                guard directoryRequest == request, !Task.isCancelled else { return }
                // Reachability is shared with chat and handoff. Only pin-specific
                // failures (e.g. hosts without pin support) need a separate pause.
                if IOSHostReadGate.offlineCode(error) == nil, !(error is CancellationError),
                   (error as? URLError)?.code != .cancelled {
                    pinReadFailure = (host, .now.advanced(by: .seconds(60)))
                }
                return
            }
            guard directoryRequest == request, !Task.isCancelled, let current = pairedProvider(for: first), provider.sameExpertConnection(as: current) else { return }
            pinReadFailure = nil
            hostPins.merge(pins) { _, latest in latest }
        } catch {
            if !Task.isCancelled && directoryRequest == request { loadError = error.localizedDescription }
        }
    }
}

private struct ChatConversationLivePreview: View {
    @ObservedObject var execution: ChatManager
    let preview: String

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            if execution.pendingHostPermissionRequest != nil || execution.localAgentPermissionRequest != nil {
                Label(String(localized: "chat.history.awaiting_permission"), systemImage: "hand.raised").foregroundStyle(DesignTokens.primaryColor)
            } else if execution.pendingV2UserQuestion == nil, execution.processingState.blocksInput {
                Label(String(localized: "chat.history.running"), systemImage: "ellipsis.circle").foregroundStyle(DesignTokens.primaryColor)
            }
            if !preview.isEmpty {
                Text(verbatim: preview).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1)
            } else if !execution.processingState.blocksInput {
                Text(String(localized: "chat.history.no_messages")).foregroundStyle(DesignTokens.mutedContentColor).lineLimit(1)
            }
        }
        .font(.subheadline)
    }
}

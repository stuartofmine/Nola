// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents the Chat tab conversation list and per-owner activity.
// - Interfaces:
//   - ChatConversationsList
// - APIs:
//   - none
//
import SwiftUI
import UIKit

nonisolated enum IOSConversationTitlePresentationPolicy {
    static func displayTitle(
        _ title: String?,
        conversationID: String?,
        fallback: String
    ) -> String {
        let normalized = title?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        guard !isRuntimePlaceholder(normalized, conversationID: conversationID) else {
            return fallback
        }
        return normalized
    }

    static let defaultPlaceholderTitles: Set<String> = [
        // en
        "New conversation", "New Conversation", "Untitled", "Untitled conversation", "Untitled Conversation", "Conversation", "Conversation (restored)",
        // zh-Hans
        "未命名对话", "新对话", "会话", "未命名", "会话（已恢复）",
        // zh-Hant
        "未命名對話", "新對話", "會話", "會話（已恢復）",
        // ja
        "新しい会話", "無題の会話", "無題", "会話", "会話（復元）",
        // ko
        "새 대화", "제목 없는 대화", "제목 없음", "대화", "대화 (복원됨)",
        // de
        "Neue Unterhaltung", "Unbenannte Unterhaltung", "Unbenannt", "Unterhaltung", "Unterhaltung (wiederhergestellt)",
        // es
        "Nueva conversación", "Conversación sin título", "Sin título", "Conversación", "Conversación (restaurada)",
        // fr
        "Nouvelle conversation", "Conversation sans titre", "Sans titre", "Conversation (restaurée)",
        // ru
        "Новый диалог", "Безымянный диалог", "Без названия", "Диалог", "Диалог (восстановлен)",
    ]

    static func isRuntimePlaceholder(_ title: String, conversationID: String?) -> Bool {
        let normalized = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return true }
        if defaultPlaceholderTitles.contains(normalized) {
            return true
        }
        if UUID(uuidString: normalized) != nil || isLegacySessionPlaceholder(normalized) {
            return true
        }
        guard let conversationID else { return false }
        let canonicalID = conversationID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !canonicalID.isEmpty else { return false }
        let runtimeFallback = String(
            format: String(localized: "Conversation %@"),
            String(canonicalID.prefix(8))
        )
        let canonicalFallback = "Conversation \(canonicalID.prefix(8))"
        return normalized == canonicalID
            || normalized == canonicalFallback
            || normalized == runtimeFallback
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

    // Search covers the whole directory even when its rows have never appeared.
    static func missing(in entries: [IOSConversationDirectoryEntry],
                        cache: [UUID: Self], visit: Int) -> [IOSConversationDirectoryEntry] {
        entries.filter { cache[$0.id]?.checkedOnVisit != visit }
    }

    static func read(_ entry: IOSConversationDirectoryEntry, runtime: IOSApplicationRuntime,
                     previous: Self?, visit: Int) async -> Self {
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
            // A transient association read must not remove an existing disclosure.
            result.hasRoom = previous?.hasRoom ?? false
            result.experts = previous?.experts ?? []
        }
        // Drafts and room membership have independent lifetimes. The message
        // projection can be reused only after a successful read of this revision.
        if let previous, previous.lastActiveAt == entry.lastActiveAt,
           previous.revision == entry.revision, previous.hasCurrentMessage {
            result.message = previous.message
            result.hasCurrentMessage = true
            return result
        }
        do {
            let window = try runtime.loadConversationProjectionWindowV1(id: entry.canonicalID,
                beforeOrdinal: nil, limit: 2, contentByteLimit: 4096)
            let text = Self.extractLastPreviewText(from: window.projection)
            result.message = Self.flattenMarkdownPreview(text)
            result.hasCurrentMessage = true
        } catch {
            result.message = previous?.message ?? ""
            result.error = error.localizedDescription
        }
        return result
    }

    private static func extractLastPreviewText(from projection: IOSConversationProjectionV1) -> String {
        let byID = Dictionary(projection.messages.map { ($0.messageID, $0) }, uniquingKeysWith: { _, latest in latest })
        var seen = Set<String>()
        let orderedIDs = (
            projection.surface.committedMessageIDs
                + [projection.surface.liveMessageID].compactMap { $0 }
                + projection.messages.map(\.messageID)
        ).filter { seen.insert($0).inserted }

        for id in orderedIDs.reversed() {
            guard let message = byID[id], message.role != .system else { continue }
            let joined = message.parts.compactMap { part -> String? in
                if case .text(let value) = part, value.isDisclosed {
                    return value.markdown
                }
                return nil
            }.joined(separator: "\n")
            if !joined.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return joined
            }
        }
        return ""
    }

    // Strip presentation markers from the excerpt only. Preserve C#, paths and identifiers.
    static func flattenMarkdownPreview(_ text: String) -> String {
        String(text.prefix(320))
            .replacingOccurrences(of: #"(?m)^[ \t]*(?:#{1,6}|>|[-+*])[ \t]+"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: CorePresentationPolicy.excerptLinkPattern, with: "$1", options: .regularExpression)
            .replacingOccurrences(of: #"(\*\*|`+|~~)(.+?)\1"#, with: "$2", options: .regularExpression)
            .split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
    }
}

nonisolated enum IOSConversationOrganizationStore {
    static let archivedKey = "nola.ios.archivedConversations"
    static let groupByWorkspaceKey = "nola.ios.groupConversationsByWorkspace"
    static let autoArchiveDaysKey = "nola.ios.conversationAutoArchiveDays"
    static let coreGroupByWorkspaceKey = "conversations.group_by_workspace"
    static let coreAutoArchiveDaysKey = "conversations.auto_archive_days"

    private struct WrappedSetting<Value: Codable>: Codable {
        let schemaVersion: Int
        let value: Value
    }

    static func decodeCoreValue<Value: Codable>(_ type: Value.Type, from rawJSON: String) -> Value? {
        let trimmed = rawJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "null", let data = trimmed.data(using: .utf8) else {
            return nil
        }
        let decoder = JSONDecoder()
        if let wrapped = try? decoder.decode(WrappedSetting<Value>.self, from: data),
           wrapped.schemaVersion == 1 {
            return wrapped.value
        }
        return try? decoder.decode(Value.self, from: data)
    }

    @discardableResult
    static func syncFromCore(
        runtime: IOSApplicationRuntime,
        defaults: UserDefaults = .standard
    ) -> (groupByWorkspace: Bool?, autoArchiveDays: Int?) {
        var coreGroup: Bool?
        var coreDays: Int?
        if let setting = try? runtime.productSetting(key: coreGroupByWorkspaceKey),
           let value = decodeCoreValue(Bool.self, from: setting.valueJSON) {
            coreGroup = value
            if defaults.object(forKey: groupByWorkspaceKey) == nil
                || defaults.bool(forKey: groupByWorkspaceKey) != value {
                defaults.set(value, forKey: groupByWorkspaceKey)
            }
        }
        if let setting = try? runtime.productSetting(key: coreAutoArchiveDaysKey),
           let rawValue = decodeCoreValue(Int.self, from: setting.valueJSON) {
            let clamped = min(max(rawValue, 0), 365)
            coreDays = clamped
            if defaults.object(forKey: autoArchiveDaysKey) == nil
                || defaults.integer(forKey: autoArchiveDaysKey) != clamped {
                defaults.set(clamped, forKey: autoArchiveDaysKey)
            }
        }
        return (coreGroup, coreDays)
    }

    static func persistGroupByWorkspace(
        _ enabled: Bool,
        runtime: IOSApplicationRuntime,
        defaults: UserDefaults = .standard
    ) {
        defaults.set(enabled, forKey: groupByWorkspaceKey)
        if let existing = try? runtime.productSetting(key: coreGroupByWorkspaceKey),
           decodeCoreValue(Bool.self, from: existing.valueJSON) == enabled {
            return
        }
        _ = try? runtime.putProductSetting(
            key: coreGroupByWorkspaceKey,
            valueJSON: enabled ? "true" : "false",
            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
        )
    }

    static func persistAutoArchiveDays(
        _ days: Int,
        runtime: IOSApplicationRuntime,
        defaults: UserDefaults = .standard
    ) {
        let clamped = min(max(days, 0), 365)
        defaults.set(clamped, forKey: autoArchiveDaysKey)
        if let existing = try? runtime.productSetting(key: coreAutoArchiveDaysKey),
           decodeCoreValue(Int.self, from: existing.valueJSON) == clamped {
            return
        }
        _ = try? runtime.putProductSetting(
            key: coreAutoArchiveDaysKey,
            valueJSON: String(clamped),
            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
        )
    }

    static func normalizedKey(for id: UUID) -> String {
        id.uuidString.lowercased()
    }

    static func loadArchived(defaults: UserDefaults = .standard) -> Set<String> {
        Set((defaults.stringArray(forKey: archivedKey) ?? []).map { $0.lowercased() })
    }

    static func saveArchived(_ ids: Set<String>, defaults: UserDefaults = .standard) {
        defaults.set(Array(ids).sorted(), forKey: archivedKey)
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

    static func isAutoArchived(
        _ row: IOSConversationDirectoryEntry,
        autoArchiveDays: Int,
        activeConversationID: UUID? = nil,
        now: Date = Date()
    ) -> Bool {
        guard autoArchiveDays > 0, !row.isPinned else { return false }
        if let activeConversationID, row.id == activeConversationID { return false }
        let ref = row.lastUserMessageAt ?? row.lastActiveAt
        return now.timeIntervalSince(ref) >= TimeInterval(autoArchiveDays) * 86_400
    }
}

@MainActor
enum IOSConversationDirectoryCache {
    static var directorySnapshot: [IOSCanonicalConversationSummary]?
    static var conversations: [IOSConversationDirectoryEntry] = []
}

/// The Chat tab's root list. It owns search/scroll state while a conversation is pushed.
struct ChatConversationsList: View {
    @Environment(\.scenePhase) private var scenePhase
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @AppStorage(AppleAppearancePreference.storageKey) private var appearance = "system"
    @AppStorage(IOSConversationOrganizationStore.groupByWorkspaceKey) private var groupByWorkspace = true
    @AppStorage(IOSConversationOrganizationStore.autoArchiveDaysKey) private var autoArchiveDays = 7
    @State private var collapsedWorkspaces: Set<String> = []
    let onSelect: (UUID) -> Void
    var onContinueExpert: (IOSExpertHistoryContinuation) -> Void = { _ in }
    @State private var expandedParents: Set<UUID> = []
    @State private var conversations: [IOSConversationDirectoryEntry]
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @State private var previews: [UUID: IOSConversationListPreview] = [:]
    @State private var directorySnapshot: [IOSCanonicalConversationSummary]?
    @Binding var search: String

    init(search: Binding<String>, onSelect: @escaping (UUID) -> Void,
         onContinueExpert: @escaping (IOSExpertHistoryContinuation) -> Void = { _ in }) {
        self._search = search
        self.onSelect = onSelect
        self.onContinueExpert = onContinueExpert
        self._directorySnapshot = State(initialValue: IOSConversationDirectoryCache.directorySnapshot)
        self._conversations = State(initialValue: IOSConversationDirectoryCache.conversations)
    }
    @FocusState private var searchFocused: Bool
    @State private var pendingDelete: IOSConversationDirectoryEntry?
    @State private var renameTarget: (id: UUID, baseline: String)?
    @State private var renameDraft = ""
    @State private var directoryRequest: UUID?
    @State private var loadError: String?
    @State private var previewRefreshRevision = 0
    @State private var needsResponseOnly = false
    @State private var persistedWaitingIDs: Set<UUID> = []
    @State private var pinReadFailure: (host: String, retryAfter: ContinuousClock.Instant)?
    @State private var hostPins: [String: WebAgentProvider.ConversationPin] = [:]
    @State private var writingIDs: Set<UUID> = []
    @State private var archivedIDs: Set<String> = IOSConversationOrganizationStore.loadArchived()
    @State private var isArchivedSectionExpanded = false

    private struct PreviewLoadIdentity: Hashable {
        let lastActiveAt: Date
        let refreshRevision: Int
        let searching: Bool
    }

    private var showListControls: Bool {
        !conversations.isEmpty || !search.isEmpty || needsResponseOnly || searchFocused
    }

    private var query: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }

    private struct SearchIndexIdentity: Hashable {
        let active: Bool
        let revision: Int
    }

    private func isPinned(_ row: IOSConversationDirectoryEntry) -> Bool {
        guard row.hostBaseURL != nil else { return row.isPinned }
        return hostPins[row.canonicalID]?.isPinned ?? row.isPinned
    }

    private func isArchived(_ row: IOSConversationDirectoryEntry) -> Bool {
        !isPinned(row) && archivedIDs.contains(IOSConversationOrganizationStore.normalizedKey(for: row.id))
    }

    private func pairedProvider(for row: IOSConversationDirectoryEntry) -> WebAgentProvider? {
        guard let host = WebAgentProvider.activePairedHostCredentials(),
              row.hostBaseURL == host.baseURL.absoluteString,
              WebAgentProvider.Config.normalizedFingerprint(row.hostCertificate) ==
                WebAgentProvider.Config.normalizedFingerprint(host.pinnedCertificateSHA256),
              let identity = ModelSelectionManager.pairedWebHostIdentity(for: host.baseURL) else { return nil }
        return WebAgentProvider(config: .init(baseURL: host.baseURL, token: host.token,
            pinnedCertificateSHA256: host.pinnedCertificateSHA256, expectedHostId: identity))
    }

    private func setPin(_ row: IOSConversationDirectoryEntry, pinned: Bool) async throws {
        let id = row.canonicalID
        if row.hostBaseURL != nil {
            guard let provider = pairedProvider(for: row), let pin = hostPins[id] else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            try await provider.setConversationPin(id, pinned: pinned, expectedRevision: pin.configurationRevision)
        } else {
            guard let revision = row.configurationRevision else { throw IOSApplicationRuntimeError.invalidResponse }
            let runtime = container.applicationRuntime
            try await Task.detached {
                let patch = String(decoding: try JSONEncoder().encode(["isPinned": pinned]), as: UTF8.self)
                let result = try runtime.patchConversationConfiguration(id: id, expectedRevision: revision,
                    patchJSON: patch, updatedAtMs: Int64(Date.now.timeIntervalSince1970 * 1000))
                try result.requireCommitted()
                guard result.snapshot?["isPinned"] == .bool(pinned) else { throw IOSApplicationRuntimeError.invalidResponse }
            }.value
        }
    }

    private func togglePin(_ id: UUID) { organize(id, archive: false) }
    private func toggleArchive(_ id: UUID) { organize(id, archive: true) }

    private func organize(_ id: UUID, archive: Bool) {
        guard let row = conversations.first(where: { $0.id == id }), writingIDs.insert(id).inserted else { return }
        let key = IOSConversationOrganizationStore.normalizedKey(for: id)
        let wasPinned = isPinned(row)
        let willArchive = archive && !isArchived(row)
        Task {
            defer { writingIDs.remove(id) }
            do {
                if !archive || (willArchive && wasPinned) {
                    try await setPin(row, pinned: !archive && !wasPinned)
                }
                if willArchive { archivedIDs.insert(key) } else { archivedIDs.remove(key) }
                IOSConversationOrganizationStore.saveArchived(archivedIDs)
                NolaHaptics.selection()
                await refresh()
            } catch {
                await refresh()
                loadError = StorageError.saveFailed(String(localized: "chat.history.retry")).localizedDescription
            }
        }
    }

    private func removeOrganizationState(for id: UUID) {
        let key = IOSConversationOrganizationStore.normalizedKey(for: id)
        if archivedIDs.remove(key) != nil {
            IOSConversationOrganizationStore.saveArchived(archivedIDs)
        }
    }

    private struct IOSWorkspaceGroup: Identifiable {
        let id: String
        let label: String
        let entries: [IOSConversationDirectoryEntry]
    }

    private func sections() -> (pinned: [IOSConversationDirectoryEntry], regular: [IOSConversationDirectoryEntry], workspaceGroups: [IOSWorkspaceGroup], archived: [IOSConversationDirectoryEntry]) {
        let term = query
        let now = Date()
        let activeConversationID = container.chatManager.currentConversationId
        var pinned = [IOSConversationDirectoryEntry]()
        var regular = [IOSConversationDirectoryEntry]()
        var archived = [IOSConversationDirectoryEntry]()
        for row in conversations {
            if needsResponseOnly && !waiting(row.id) { continue }
            guard term.isEmpty || title(row).localizedStandardContains(term) || previews[row.id]?.matches(term) == true || (row.workspaceRoot?.localizedStandardContains(term) == true) else { continue }
            if isPinned(row) { pinned.append(row) }
            else if archivedIDs.contains(IOSConversationOrganizationStore.normalizedKey(for: row.id))
                || IOSConversationOrganizationStore.isAutoArchived(
                    row,
                    autoArchiveDays: autoArchiveDays,
                    activeConversationID: activeConversationID,
                    now: now
                ) {
                archived.append(row)
            } else {
                regular.append(row)
            }
        }
        var workspaceGroups: [IOSWorkspaceGroup] = []
        if groupByWorkspace && term.isEmpty {
            var order: [String] = []
            var buckets: [String: (label: String, items: [IOSConversationDirectoryEntry], latest: Date)] = [:]
            for row in regular {
                let key = (row.workspaceRoot ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                if var bucket = buckets[key] {
                    bucket.items.append(row)
                    if row.lastActiveAt > bucket.latest { bucket.latest = row.lastActiveAt }
                    buckets[key] = bucket
                } else {
                    order.append(key)
                    buckets[key] = (IOSConversationOrganizationStore.workspaceDisplayName(for: key), [row], row.lastActiveAt)
                }
            }
            workspaceGroups = order
                .compactMap { key -> (IOSWorkspaceGroup, Date)? in
                    guard let b = buckets[key] else { return nil }
                    return (IOSWorkspaceGroup(id: key, label: b.label, entries: b.items), b.latest)
                }
                .sorted { $0.1 > $1.1 }
                .map(\.0)
        }
        return (pinned, regular, workspaceGroups, archived)
    }

    private var ambientCanvas: some View {
        ZStack {
            DesignTokens.backgroundColor
            LinearGradient(
                colors: colorScheme == .dark
                    ? [Color.white.opacity(0.055), Color.accentColor.opacity(0.035), Color.clear]
                    : [Color.white.opacity(0.75), Color.accentColor.opacity(0.03), Color.clear],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            )
        }
        .ignoresSafeArea()
    }

    var body: some View {
        let (pinnedConversations, regularConversations, workspaceGroups, archivedConversations) = sections()
        VStack(spacing: 0) {
            pinnedTopBar
                .padding(.horizontal, pageInset)
                .padding(.top, 8)
                .padding(.bottom, 6)
            List {
                if showListControls {
                    listHeader
                        .listRowInsets(EdgeInsets())
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                }
            if let loadError {
                Section {
                    Text(loadError).foregroundStyle(.secondary)
                    Button(String(localized: "common.retry")) { Task { await refresh() } }
                }
                .listRowBackground(Color.clear)
                .listRowSeparatorTint(DesignTokens.borderColor)
                .accessibilityIdentifier("chat.history.error")
            }
            if directorySnapshot == nil && loadError == nil {
                ProgressView()
                    .frame(maxWidth: .infinity)
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
            } else if conversations.isEmpty && query.isEmpty && !needsResponseOnly && loadError == nil {
                emptyConversationsView
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
            } else if loadError == nil && pinnedConversations.isEmpty && regularConversations.isEmpty && archivedConversations.isEmpty {
                if !query.isEmpty && !IOSConversationListPreview.missing(in: conversations, cache: previews, visit: previewRefreshRevision).isEmpty {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                } else {
                    Text(String(localized: "chat.history.no_results"))
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 20)
                        .listRowSeparator(.hidden)
                        .listRowBackground(Color.clear)
                }
            }
            if !pinnedConversations.isEmpty {
                Section {
                    ForEach(pinnedConversations, id: \.id) { conversation in
                        conversationRow(conversation)
                    }
                } header: {
                    Label(
                        String(localized: "chat.conversations.section.pinned", defaultValue: "Pinned"),
                        systemImage: "pin.fill"
                    )
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .textCase(nil)
                }
            }
            if !regularConversations.isEmpty {
                if groupByWorkspace && query.isEmpty {
                    ForEach(workspaceGroups) { group in
                        let isCollapsed = collapsedWorkspaces.contains(group.id)
                        Section {
                            if !isCollapsed {
                                ForEach(group.entries, id: \.id) { conversation in
                                    conversationRow(conversation)
                                }
                            }
                        } header: {
                            Button {
                                withAnimation(DesignTokens.disclosureAnimation) {
                                    if isCollapsed {
                                        collapsedWorkspaces.remove(group.id)
                                    } else {
                                        collapsedWorkspaces.insert(group.id)
                                    }
                                }
                            } label: {
                                HStack(spacing: 6) {
                                    Image(systemName: isCollapsed ? "chevron.right" : "chevron.down")
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    Image(systemName: "folder")
                                        .font(.caption.weight(.medium))
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                    Text(group.label)
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                        .lineLimit(1)
                                    Text("\(group.entries.count)")
                                        .font(.caption2.weight(.semibold).monospacedDigit())
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 1.5)
                                        .background(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.06), in: Capsule())
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 5)
                                .glassSurface(
                                    in: Capsule(style: .continuous),
                                    strong: false,
                                    borderColor: DesignTokens.hairlineBorderColor(for: colorScheme),
                                    borderWidth: 0.6,
                                    interactive: false
                                )
                                .textCase(nil)
                                .contentShape(Capsule())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                } else {
                    Section {
                        ForEach(regularConversations, id: \.id) { conversation in
                            conversationRow(conversation)
                        }
                    } header: {
                        if !pinnedConversations.isEmpty {
                            Text("workspace.today.recent")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .textCase(nil)
                        }
                    }
                }
            }
            if !archivedConversations.isEmpty {
                Section {
                    Button {
                        withAnimation(DesignTokens.disclosureAnimation) {
                            isArchivedSectionExpanded.toggle()
                        }
                    } label: {
                        HStack(spacing: 8) {
                            Image(systemName: "archivebox")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                            Text(String(
                                format: NSLocalizedString(
                                    "chat.conversations.section.archived_count",
                                    value: "Archived (%d)",
                                    comment: "Collapsible archived conversations section header"
                                ),
                                archivedConversations.count
                            ))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            Spacer()
                            Image(systemName: (isArchivedSectionExpanded || !query.isEmpty) ? "chevron.down" : "chevron.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 6)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowSeparator(.hidden)
                    .listRowBackground(Color.clear)
                    .listRowInsets(EdgeInsets(top: 10, leading: pageInset, bottom: 4, trailing: pageInset))
                    .accessibilityIdentifier("chat.conversations.archived.toggle")

                    if isArchivedSectionExpanded || !query.isEmpty {
                        ForEach(archivedConversations, id: \.id) { conversation in
                            conversationRow(conversation)
                        }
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
        .task {
            let runtime = container.applicationRuntime
            let synced = await Task.detached {
                IOSConversationOrganizationStore.syncFromCore(runtime: runtime)
            }.value
            if let coreGroup = synced.groupByWorkspace, groupByWorkspace != coreGroup {
                groupByWorkspace = coreGroup
            }
            if let coreDays = synced.autoArchiveDays, autoArchiveDays != coreDays {
                autoArchiveDays = coreDays
            }
            await refresh(automatic: true)
        }
        .onChange(of: scenePhase) { oldPhase, _ in
            guard oldPhase == .background, conversations.contains(where: { $0.hostBaseURL != nil }) else { return }
            Task { await refresh(automatic: true) }
        }
        .refreshable { await refresh(forcePreviews: true) }
        .task(id: SearchIndexIdentity(active: !query.isEmpty, revision: previewRefreshRevision)) {
            guard !query.isEmpty else { return }
            for entry in IOSConversationListPreview.missing(in: conversations, cache: previews, visit: previewRefreshRevision) {
                guard !Task.isCancelled else { return }
                await loadPreview(entry)
            }
        }
        .alert(String(localized: "chat.history.delete.title"), isPresented: Binding(
            get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }
        ), presenting: pendingDelete) { conversation in
            Button(L10n.commonDelete, role: .destructive) {
                pendingDelete = nil
                Task {
                    do {
                        try await container.chatManager.clearConversation(conversation.id)
                        removeOrganizationState(for: conversation.id)
                        await refresh()
                    } catch {
                        await refresh()
                        loadError = error.localizedDescription
                    }
                }
            }
            Button(L10n.cancel, role: .cancel) { pendingDelete = nil }
        }
        .alert(String(localized: "chat.conversations.rename", defaultValue: "Rename Conversation"), isPresented: Binding(
            get: { renameTarget != nil }, set: { if !$0 { renameTarget = nil } }
        ), presenting: renameTarget) { target in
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

    private func conversationSummary(_ conversation: IOSConversationDirectoryEntry, isActive: Bool) -> some View {
        let preview = previews[conversation.id]
        let date = conversation.lastActiveAt
        return VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 7) {
                if waiting(conversation.id) {
                    Image(systemName: "hand.raised.fill")
                        .font(.caption)
                        .foregroundStyle(DesignTokens.warningColor)
                        .accessibilityLabel(Text("workspace.today.needsResponse"))
                }
                Text(title(conversation))
                    .font(.callout.weight(isActive ? .semibold : .medium))
                    .foregroundStyle(DesignTokens.contentColor)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Text(date, format: Calendar.current.isDateInToday(date) ? .dateTime.hour().minute() : .dateTime.month().day())
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(DesignTokens.mutedContentColor)
                    .fixedSize(horizontal: true, vertical: false)
            }
            HStack(spacing: 6) {
                if let experts = preview?.experts, !experts.isEmpty {
                    Label(experts.count == 1 ? experts[0] : String(experts.count), systemImage: "person.2")
                        .font(.caption).lineLimit(1).frame(maxWidth: 100, alignment: .leading)
                }
                if let draft = preview?.draft, !draft.isEmpty {
                    Text("chat.history.draft").foregroundStyle(DesignTokens.warningColor).fixedSize()
                    Text(verbatim: draft).lineLimit(1)
                } else if let error = preview?.error {
                    Text(verbatim: error).font(.caption).lineLimit(3)
                        .accessibilityIdentifier("chat.conversation.previewError.\(conversation.id.uuidString.lowercased())")
                } else if let execution = container.chatManager.executionForConversation(conversation.id) {
                    ChatConversationLivePreview(execution: execution, fallback: preview?.message ?? "")
                } else if let preview {
                    Text(verbatim: preview.message.isEmpty ? String(localized: "chat.history.no_messages") : preview.message)
                        .lineLimit(1)
                }
            }
            .font(.subheadline)
            .foregroundStyle(DesignTokens.secondaryContentColor)
        }
        .padding(.vertical, 11)
        .frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
        .overlay(alignment: .leading) {
            if isActive {
                Capsule().fill(DesignTokens.contentColor).frame(width: 2, height: 16)
                    .padding(.leading, -10)
            }
        }
        .contentShape(Rectangle())
    }

    private func conversationRow(_ conversation: IOSConversationDirectoryEntry) -> some View {
        let isActive = container.chatManager.currentConversationId == conversation.id
        return VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .center, spacing: 4) {
                Button {
                    dismissSearchKeyboard()
                    guard conversation.canonicalID.caseInsensitiveCompare(conversation.id.uuidString) == .orderedSame else {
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
                    let pinned = isPinned(conversation)
                    let archived = isArchived(conversation)
                    Button(
                        pinned
                            ? String(localized: "chat.conversations.unpin", defaultValue: "Unpin")
                            : String(localized: "chat.conversations.pin", defaultValue: "Pin"),
                        systemImage: pinned ? "pin.slash" : "pin"
                    ) {
                        togglePin(conversation.id)
                    }
                    Button(
                        archived
                            ? String(localized: "chat.conversations.unarchive", defaultValue: "Unarchive")
                            : String(localized: "chat.conversations.archive", defaultValue: "Archive"),
                        systemImage: archived ? "tray.and.arrow.up" : "archivebox"
                    ) {
                        toggleArchive(conversation.id)
                    }
                    if conversation.canonicalID.caseInsensitiveCompare(conversation.id.uuidString) == .orderedSame {
                        Button(String(localized: "chat.conversations.rename", defaultValue: "Rename"),
                               systemImage: "pencil") {
                            let current = title(conversation)
                            renameDraft = current
                            renameTarget = (conversation.id, current)
                        }
                        let isRunning = container.chatManager.executionForConversation(conversation.id)?.processingState.blocksInput == true
                        Button(isRunning ? String(localized: "chat.history.stop_before_delete") : L10n.commonDelete,
                               systemImage: "trash", role: .destructive) { pendingDelete = conversation }
                            .disabled(isRunning)
                    }
                }
                if previews[conversation.id]?.hasRoom == true {
                    Button {
                        dismissSearchKeyboard()
                        if !expandedParents.insert(conversation.id).inserted { expandedParents.remove(conversation.id) }
                    } label: {
                        Image(systemName: expandedParents.contains(conversation.id) ? "chevron.down" : "chevron.right")
                            .font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            .frame(width: 44, height: 44).contentShape(Rectangle())
                    }.buttonStyle(.plain)
                    .accessibilityLabel(Text("expert.history.title"))
                    .accessibilityValue(expandedParents.contains(conversation.id) ? Text("expert.history.expanded") : Text("expert.history.collapsed"))
                    .accessibilityIdentifier("chat.children.toggle." + conversation.id.uuidString.lowercased())
                }
            }
            if expandedParents.contains(conversation.id) {
                IOSExpertChildrenBranch(parentID: conversation.canonicalID, runtime: container.applicationRuntime,
                    refreshRevision: previewRefreshRevision, onContinue: onContinueExpert)
                    .padding(.leading, 20)
            }
        }
        .padding(.vertical, 2)
        .listRowSeparator(.visible)
        .listRowSeparatorTint(DesignTokens.hairlineBorderColor(for: colorScheme))
        .listRowBackground(Color.clear)
        .listRowInsets(EdgeInsets(top: 2, leading: pageInset, bottom: 2, trailing: pageInset))
        .swipeActions(edge: .leading, allowsFullSwipe: true) {
            let pinned = isPinned(conversation)
            Button {
                togglePin(conversation.id)
            } label: {
                Label(
                    pinned
                        ? String(localized: "chat.conversations.unpin", defaultValue: "Unpin")
                        : String(localized: "chat.conversations.pin", defaultValue: "Pin"),
                    systemImage: pinned ? "pin.slash" : "pin"
                )
            }
            // Native swipe actions keep their white glyph even when the app tint turns white.
            .tint(DesignTokens.choiceSelectedFillColor)
        }
        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
            if conversation.canonicalID.caseInsensitiveCompare(conversation.id.uuidString) == .orderedSame {
                let isRunning = container.chatManager.executionForConversation(conversation.id)?.processingState.blocksInput == true
                Button(role: .destructive) {
                    pendingDelete = conversation
                } label: {
                    Label(L10n.commonDelete, systemImage: "trash")
                }
                .tint(.red)
                .disabled(isRunning)

                Button {
                    let current = title(conversation)
                    renameDraft = current
                    renameTarget = (conversation.id, current)
                } label: {
                    Label(String(localized: "chat.conversations.rename", defaultValue: "Rename"), systemImage: "pencil")
                }
                .tint(DesignTokens.choiceSelectedFillColor)
            }

            let archived = isArchived(conversation)
            Button {
                toggleArchive(conversation.id)
            } label: {
                Label(
                    archived
                        ? String(localized: "chat.conversations.unarchive", defaultValue: "Unarchive")
                        : String(localized: "chat.conversations.archive", defaultValue: "Archive"),
                    systemImage: archived ? "tray.and.arrow.up" : "archivebox"
                )
            }
            .tint(.indigo)
        }
    }

    private func startConversation() {
        dismissSearchKeyboard()
        guard let id = container.chatManager.startConversation(title: nil, language: nil) else {
            loadError = String(localized: "chat.history.create_failed")
            return
        }
        // The snapshot predates this conversation. Invalidate any older read as well.
        directoryRequest = nil
        directorySnapshot = nil
        onSelect(id)
    }

    private var emptyConversationsView: some View {
        VStack(spacing: 12) {
            Image(systemName: "bubble.left.and.bubble.right")
                .font(.title2.weight(.medium))
                .foregroundStyle(.secondary)
                .frame(height: 34)
            Text(String(localized: "chat.history.empty.title"))
                .font(.headline)
            Text(String(localized: "chat.history.empty.message"))
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
            Button(action: startConversation) {
                Label(String(localized: "chat.history.empty.action"), systemImage: "square.and.pencil")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.nolaTactileControl)
            .padding(.top, 6)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 80)
        .padding(.horizontal, 24)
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
                        Image(systemName: needsResponseOnly ? "line.3.horizontal.decrease.circle.fill" : "line.3.horizontal.decrease")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(DesignTokens.contentColor)
                            .frame(width: 36, height: 36)
                            .glassSurface(
                                in: Circle(),
                                strong: needsResponseOnly,
                                borderColor: DesignTokens.hairlineBorderColor(for: colorScheme),
                                borderWidth: 0.65,
                                interactive: false
                            )
                            .frame(width: 44, height: 44)
                            .contentShape(Circle())
                    }
                    .accessibilityLabel(Text("notifications.filter.title"))
                    .accessibilityValue(needsResponseOnly ? Text("workspace.today.needsResponse") : Text("activity.all"))
                    .accessibilityIdentifier("chat.conversations.filter")
                }
                Button(action: startConversation) {
                    Image("nola-edit").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 16, height: 16)
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(width: 36, height: 36)
                        .glassSurface(
                            in: Circle(),
                            strong: false,
                            borderColor: DesignTokens.hairlineBorderColor(for: colorScheme),
                            borderWidth: 0.65,
                            interactive: false
                        )
                        .frame(width: 44, height: 44)
                        .contentShape(Circle())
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
                    .frame(width: 16, height: 16).foregroundStyle(.secondary)
                    .accessibilityHidden(true)
                TextField("", text: $search, prompt: Text(String(localized: "chat.history.search")).foregroundColor(.secondary))
                    .font(.subheadline).focused($searchFocused)
                    .submitLabel(.search).autocorrectionDisabled()
                    .onSubmit { dismissSearchKeyboard() }
                    .accessibilityIdentifier("chat.conversations.search")
                if !search.isEmpty {
                    Button {
                        search = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                            .font(.subheadline).foregroundStyle(.secondary)
                            .frame(width: 44, height: 44).contentShape(Rectangle())
                    }
                    .accessibilityLabel(Text("chat.history.search.clear"))
                    .accessibilityIdentifier("chat.conversations.search.clear")
                }
            }
            .padding(.leading, 16).padding(.trailing, search.isEmpty ? 16 : 2)
            .frame(minHeight: 42)
            .glassSurface(
                in: Capsule(style: .continuous),
                strong: searchFocused,
                borderColor: searchFocused
                    ? DesignTokens.focusBorderColor(for: colorScheme)
                    : DesignTokens.hairlineBorderColor(for: colorScheme),
                borderWidth: searchFocused ? 1.0 : 0.75,
                interactive: false
            )
            .contentShape(Capsule())
            .onTapGesture { searchFocused = true }
            if needsResponseOnly {
                Button { needsResponseOnly = false } label: {
                    Label("workspace.today.needsResponse", systemImage: "xmark.circle.fill")
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityIdentifier("chat.conversations.filter.clear")
            }
        }
        .buttonStyle(.plain)
        .padding(.horizontal, pageInset)
        .padding(.vertical, 6)
        .background(Color.clear)
    }

    private func waiting(_ id: UUID) -> Bool {
        if persistedWaitingIDs.contains(id) { return true }
        guard let execution = container.chatManager.executionForConversation(id) else { return false }
        return execution.pendingHostPermissionRequest != nil
            || execution.localAgentPermissionRequest != nil
            || execution.remoteRunNeedsResume
            || execution.unknownEffectRecovery != nil
    }
    private func dismissSearchKeyboard() {
        searchFocused = false
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
    }

    private func title(_ conversation: IOSConversationDirectoryEntry) -> String {
        IOSConversationTitlePresentationPolicy.displayTitle(conversation.title,
            conversationID: conversation.id.uuidString, fallback: L10n.chatConversationDefaultTitle)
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
            if let waitingIDs {
                persistedWaitingIDs = waitingIDs
            }
            if let directory {
                let ids = Set(directory.map(\.id))
                previews = previews.filter { ids.contains($0.key) }
                if forcePreviews {
                    for id in previews.keys { previews[id]?.hasCurrentMessage = false }
                }
                expandedParents.formIntersection(ids)
                conversations = directory
                directorySnapshot = snapshot
                IOSConversationDirectoryCache.conversations = directory
                IOSConversationDirectoryCache.directorySnapshot = snapshot
            }
            previewRefreshRevision += 1
            // History is local. A Host read can update pin metadata, never list membership.
            loadError = nil
            let remote = conversations.filter { $0.hostBaseURL != nil }
            guard let first = remote.first(where: { pairedProvider(for: $0) != nil }),
                  let provider = pairedProvider(for: first), let host = provider.journalSourceHostID else { return }
            if automatic, let failure = pinReadFailure, failure.host == host,
               ContinuousClock.now < failure.retryAfter { return }
            let ids = remote.filter { $0.hostBaseURL == first.hostBaseURL && $0.hostCertificate == first.hostCertificate }
            let pins: [String: WebAgentProvider.ConversationPin]
            do {
                pins = try await provider.conversationPins(ids.map(\.canonicalID))
            } catch {
                guard directoryRequest == request, !Task.isCancelled else { return }
                if (error as? URLError)?.code != .cancelled {
                    pinReadFailure = (host, .now.advanced(by: .seconds(60)))
                }
                return
            }
            guard directoryRequest == request, !Task.isCancelled, let current = pairedProvider(for: first),
                  provider.sameExpertConnection(as: current) else { return }
            pinReadFailure = nil
            hostPins.merge(pins) { _, latest in latest }
        } catch {
            if !Task.isCancelled && directoryRequest == request { loadError = error.localizedDescription }
        }
    }
}

private struct ChatConversationLivePreview: View {
    @ObservedObject var execution: ChatManager
    let fallback: String
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            if execution.pendingHostPermissionRequest != nil || execution.localAgentPermissionRequest != nil {
                Label(String(localized: "chat.history.awaiting_permission"), systemImage: "hand.raised")
                    .foregroundStyle(DesignTokens.primaryColor)
            } else if execution.processingState.blocksInput {
                Label(String(localized: "chat.history.running"), systemImage: "ellipsis.circle")
                    .foregroundStyle(DesignTokens.primaryColor)
            }
            let preview = execution.currentResponse.isEmpty ? fallback : IOSConversationListPreview.flattenMarkdownPreview(execution.currentResponse)
            if !preview.isEmpty {
                Text(verbatim: preview).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1)
            } else if !execution.processingState.blocksInput {
                Text(String(localized: "chat.history.no_messages"))
                    .foregroundStyle(DesignTokens.mutedContentColor).lineLimit(1)
            }
        }.font(.subheadline)
    }
}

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

private struct ConversationFilterBounds: PreferenceKey {
    static var defaultValue: [Bool: Anchor<CGRect>] { [:] }

    static func reduce(value: inout [Bool: Anchor<CGRect>], nextValue: () -> [Bool: Anchor<CGRect>]) {
        value.merge(nextValue(), uniquingKeysWith: { _, latest in latest })
    }
}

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

    static func isRuntimePlaceholder(_ title: String, conversationID: String?) -> Bool {
        let normalized = title.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty else { return true }
        if ["New conversation", "New Conversation", "Untitled", "Untitled conversation", "Untitled Conversation", "未命名对话", "新对话"].contains(normalized) {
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

    private static func flattenMarkdownPreview(_ text: String) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        let slice = trimmed.count > 320 ? String(trimmed.prefix(320)) : trimmed
        var out = String()
        out.reserveCapacity(slice.count)
        var lastWasSpace = false
        for ch in slice {
            if ch.isNewline || ch == "\t" || ch == " " {
                if !lastWasSpace {
                    out.append(" ")
                    lastWasSpace = true
                }
            } else if ch == "*" || ch == "`" || ch == "#" || ch == "_" || ch == "~" {
                continue
            } else {
                out.append(ch)
                lastWasSpace = false
            }
        }
        return out.trimmingCharacters(in: .whitespaces)
    }
}

nonisolated enum IOSConversationOrganizationStore {
    static let pinnedKey = "nola.ios.pinnedConversations"
    static let archivedKey = "nola.ios.archivedConversations"

    static func normalizedKey(for id: UUID) -> String {
        id.uuidString.lowercased()
    }

    static func loadPinned(defaults: UserDefaults = .standard) -> Set<String> {
        Set((defaults.stringArray(forKey: pinnedKey) ?? []).map { $0.lowercased() })
    }

    static func loadArchived(defaults: UserDefaults = .standard) -> Set<String> {
        Set((defaults.stringArray(forKey: archivedKey) ?? []).map { $0.lowercased() })
    }

    static func savePinned(_ ids: Set<String>, defaults: UserDefaults = .standard) {
        defaults.set(Array(ids).sorted(), forKey: pinnedKey)
    }

    static func saveArchived(_ ids: Set<String>, defaults: UserDefaults = .standard) {
        defaults.set(Array(ids).sorted(), forKey: archivedKey)
    }
}

/// The Chat tab's root list. It owns search/scroll state while a conversation is pushed.
struct ChatConversationsList: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @AppStorage(AppleAppearancePreference.storageKey) private var appearance = "system"
    let onSelect: (UUID) -> Void
    var onContinueExpert: (IOSExpertHistoryContinuation) -> Void = { _ in }
    @State private var expandedParents: Set<UUID> = []
    @State private var conversations: [IOSConversationDirectoryEntry] = []
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @State private var previews: [UUID: IOSConversationListPreview] = [:]
    @State private var directorySnapshot: [IOSCanonicalConversationSummary]?
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Binding var search: String

    init(search: Binding<String>, onSelect: @escaping (UUID) -> Void,
         onContinueExpert: @escaping (IOSExpertHistoryContinuation) -> Void = { _ in }) {
        self._search = search
        self.onSelect = onSelect
        self.onContinueExpert = onContinueExpert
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
    @State private var pinnedIDs: Set<String> = IOSConversationOrganizationStore.loadPinned()
    @State private var archivedIDs: Set<String> = IOSConversationOrganizationStore.loadArchived()
    @State private var isArchivedSectionExpanded = false

    private struct PreviewLoadIdentity: Hashable {
        let lastActiveAt: Date
        let refreshRevision: Int
        let searching: Bool
    }

    private var query: String { search.trimmingCharacters(in: .whitespacesAndNewlines) }

    private struct SearchIndexIdentity: Hashable {
        let active: Bool
        let revision: Int
    }

    private var visibleConversations: [IOSConversationDirectoryEntry] {
        let candidates = conversations.filter { !needsResponseOnly || waiting($0.id) }
        let term = query
        guard !term.isEmpty else { return candidates }
        return candidates.filter {
            title($0).localizedStandardContains(term) || previews[$0.id]?.matches(term) == true
        }
    }

    private func isPinned(_ id: UUID) -> Bool {
        pinnedIDs.contains(IOSConversationOrganizationStore.normalizedKey(for: id))
    }

    private func isArchived(_ id: UUID) -> Bool {
        archivedIDs.contains(IOSConversationOrganizationStore.normalizedKey(for: id))
    }

    private func togglePin(_ id: UUID) {
        let key = IOSConversationOrganizationStore.normalizedKey(for: id)
        if pinnedIDs.contains(key) {
            pinnedIDs.remove(key)
        } else {
            pinnedIDs.insert(key)
            if archivedIDs.remove(key) != nil {
                IOSConversationOrganizationStore.saveArchived(archivedIDs)
            }
        }
        IOSConversationOrganizationStore.savePinned(pinnedIDs)
        NolaHaptics.selection()
    }

    private func toggleArchive(_ id: UUID) {
        let key = IOSConversationOrganizationStore.normalizedKey(for: id)
        if archivedIDs.contains(key) {
            archivedIDs.remove(key)
        } else {
            archivedIDs.insert(key)
            if pinnedIDs.remove(key) != nil {
                IOSConversationOrganizationStore.savePinned(pinnedIDs)
            }
        }
        IOSConversationOrganizationStore.saveArchived(archivedIDs)
        NolaHaptics.selection()
    }

    private func removeOrganizationState(for id: UUID) {
        let key = IOSConversationOrganizationStore.normalizedKey(for: id)
        if pinnedIDs.remove(key) != nil {
            IOSConversationOrganizationStore.savePinned(pinnedIDs)
        }
        if archivedIDs.remove(key) != nil {
            IOSConversationOrganizationStore.saveArchived(archivedIDs)
        }
    }

    private var pinnedConversations: [IOSConversationDirectoryEntry] {
        visibleConversations.filter { isPinned($0.id) && !isArchived($0.id) }
    }

    private var regularConversations: [IOSConversationDirectoryEntry] {
        visibleConversations.filter { !isPinned($0.id) && !isArchived($0.id) }
    }

    private var archivedConversations: [IOSConversationDirectoryEntry] {
        visibleConversations.filter { isArchived($0.id) }
    }

    var body: some View {
        VStack(spacing: 0) {
            pinnedTopBar
                .padding(.horizontal, pageInset)
                .padding(.top, 8)
                .padding(.bottom, 6)
                .background(DesignTokens.backgroundColor)
            List {
                listHeader
                    .listRowInsets(EdgeInsets())
                    .listRowSeparator(.hidden)
                    .listRowBackground(DesignTokens.backgroundColor)
            if let loadError {
                Section {
                    Text(loadError).foregroundStyle(.secondary)
                    Button(String(localized: "common.retry")) { Task { await refresh() } }
                }
                .listRowBackground(DesignTokens.backgroundColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
                .accessibilityIdentifier("chat.history.error")
            }
            if directorySnapshot == nil && loadError == nil {
                ProgressView()
                    .frame(maxWidth: .infinity)
                    .listRowSeparator(.hidden)
                    .listRowBackground(DesignTokens.backgroundColor)
            } else if conversations.isEmpty && query.isEmpty && !needsResponseOnly && loadError == nil {
                emptyConversationsView
                    .listRowSeparator(.hidden)
                    .listRowBackground(DesignTokens.backgroundColor)
            } else if loadError == nil && visibleConversations.isEmpty {
                if !query.isEmpty && !IOSConversationListPreview.missing(in: conversations, cache: previews, visit: previewRefreshRevision).isEmpty {
                    ProgressView()
                        .frame(maxWidth: .infinity)
                        .listRowSeparator(.hidden)
                        .listRowBackground(DesignTokens.backgroundColor)
                } else {
                    Text(String(localized: "chat.history.no_results"))
                        .foregroundStyle(.secondary)
                        .padding(.vertical, 20)
                        .listRowSeparator(.hidden)
                        .listRowBackground(DesignTokens.backgroundColor)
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
                Section {
                    ForEach(regularConversations, id: \.id) { conversation in
                        conversationRow(conversation)
                    }
                }
            }
            if !archivedConversations.isEmpty {
                Section {
                    Button {
                        withAnimation(reduceMotion ? nil : DesignTokens.disclosureAnimation) {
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
                    .listRowBackground(DesignTokens.backgroundColor)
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
        .background(DesignTokens.backgroundColor)
        .accessibilityIdentifier("chat.conversations.list")
        .scrollDismissesKeyboard(.interactively)
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(horizontalSizeClass == .compact ? .hidden : .visible, for: .navigationBar)
        .toolbarBackground(.hidden, for: .navigationBar)
        .task { await refresh() }
        .refreshable { await refresh(forcePreviews: true) }
        .task(id: SearchIndexIdentity(active: !query.isEmpty, revision: previewRefreshRevision)) {
            guard !query.isEmpty else { return }
            for entry in IOSConversationListPreview.missing(in: conversations, cache: previews, visit: previewRefreshRevision) {
                guard !Task.isCancelled else { return }
                await loadPreview(entry)
            }
        }
        .confirmationDialog(String(localized: "chat.history.delete.title"), isPresented: Binding(
            get: { pendingDelete != nil }, set: { if !$0 { pendingDelete = nil } }
        ), presenting: pendingDelete) { conversation in
            Button(L10n.chatClearAction, role: .destructive) {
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
        )) {
            TextField(String(localized: "chat.conversations.title_field", defaultValue: "Title"), text: $renameDraft)
            Button(L10n.cancel, role: .cancel) { renameTarget = nil }
            Button(L10n.done) {
                guard let target = renameTarget else { return }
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
                                HStack(alignment: .top, spacing: 0) {
                                    VStack(alignment: .leading, spacing: 6) {
                                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                                            if waiting(conversation.id) {
                                                Circle()
                                                    .fill(DesignTokens.actionColor)
                                                    .frame(width: 7, height: 7)
                                                    .accessibilityHidden(true)
                                            }
                                            if isPinned(conversation.id) {
                                                Image(systemName: "pin.fill")
                                                    .font(.system(size: 10, weight: .semibold))
                                                    .foregroundStyle(DesignTokens.primaryColor)
                                                    .accessibilityHidden(true)
                                            }
                                            Text(title(conversation)).font(.body.weight(isActive ? .semibold : .medium))
                                                .foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                                                .layoutPriority(1)
                                            if let experts = previews[conversation.id]?.experts, !experts.isEmpty {
                                                HStack(spacing: 3) {
                                                    Image(systemName: "person.2.fill")
                                                        .font(.system(size: 9, weight: .semibold))
                                                    Text(experts.count == 1 ? experts[0] : "\(experts.count)")
                                                        .lineLimit(1)
                                                }
                                                .font(.caption2.weight(.medium))
                                                .foregroundStyle(DesignTokens.actionColor)
                                                .padding(.horizontal, 6)
                                                .padding(.vertical, 2)
                                                .background(DesignTokens.accentSubtleColor, in: Capsule())
                                            }
                                            Spacer(minLength: 8)
                                            Text(conversation.lastActiveAt, format: Calendar.current.isDateInToday(conversation.lastActiveAt) ? .dateTime.hour().minute() : .dateTime.month().day())
                                                .font(.caption).foregroundStyle(.secondary)
                                                .fixedSize(horizontal: true, vertical: false)
                                        }
                                        if let draft = previews[conversation.id]?.draft, !draft.isEmpty {
                                            (Text(String(localized: "chat.history.draft")).foregroundColor(DesignTokens.warningColor) + Text(verbatim: " · " + draft).foregroundColor(.secondary))
                                                .font(.subheadline).lineLimit(1)
                                        } else if let previewError = previews[conversation.id]?.error {
                                            Text(previewError).font(.caption).foregroundStyle(.secondary)
                                                .lineLimit(3)
                                                .accessibilityIdentifier("chat.conversation.previewError.\(conversation.id.uuidString.lowercased())")
                                        } else if let execution = container.chatManager.executionForConversation(conversation.id) {
                                            ChatConversationLivePreview(execution: execution, fallback: previews[conversation.id]?.message ?? "")
                                        } else if let preview = previews[conversation.id] {
                                            Text(preview.message.isEmpty ? String(localized: "chat.history.no_messages") : preview.message)
                                                .font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
                                        }

                                    }
                                }.frame(maxWidth: .infinity, minHeight: 55, alignment: .leading)
                                    .padding(.horizontal, isActive ? 14 : 4)
                                    .padding(.vertical, isActive ? 10 : 4)
                                    .background {
                                        if isActive {
                                            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                                                .fill(DesignTokens.activePillColor)
                                                .overlay {
                                                    RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                                                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                                                }
                                        }
                                    }
                                    .contentShape(Rectangle())
                            }
                            .buttonStyle(.nolaTactileCard)
                            .accessibilityIdentifier("chat.conversation.\(conversation.id.uuidString.lowercased())")
                            .task(id: PreviewLoadIdentity(lastActiveAt: conversation.lastActiveAt, refreshRevision: previewRefreshRevision, searching: !query.isEmpty)) {
                                if query.isEmpty { await loadPreview(conversation) }
                            }
                            .contextMenu {
                                let pinned = isPinned(conversation.id)
                                let archived = isArchived(conversation.id)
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
                                    Button(isRunning ? String(localized: "chat.history.stop_before_delete") : L10n.chatClearAction,
                                           systemImage: "trash", role: .destructive) { pendingDelete = conversation }
                                        .disabled(isRunning)
                                }
                            }
                            if previews[conversation.id]?.hasRoom == true { Button {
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
                    .listRowSeparator(isActive ? .hidden : .visible, edges: .bottom)
                    .listRowSeparatorTint(DesignTokens.hairlineBorderColor(for: colorScheme))
                    .listRowBackground(DesignTokens.backgroundColor)
                    .listRowInsets(EdgeInsets(top: 6, leading: pageInset - 4, bottom: 6, trailing: pageInset - 4))
                    .swipeActions(edge: .leading, allowsFullSwipe: true) {
                        let pinned = isPinned(conversation.id)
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
                        .tint(DesignTokens.primaryColor)
                    }
                    .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                        if conversation.canonicalID.caseInsensitiveCompare(conversation.id.uuidString) == .orderedSame {
                            let isRunning = container.chatManager.executionForConversation(conversation.id)?.processingState.blocksInput == true
                            Button(role: .destructive) {
                                pendingDelete = conversation
                            } label: {
                                Label(L10n.chatClearAction, systemImage: "trash")
                            }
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

                        let archived = isArchived(conversation.id)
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

    private var emptyConversationsView: some View {
        VStack(spacing: 12) {
            Image(systemName: "bubble.left.and.bubble.right")
                .font(.title2.weight(.medium))
                .foregroundStyle(.secondary)
                .frame(width: 52, height: 52)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
            Text(String(localized: "chat.history.empty.title"))
                .font(.headline)
            Text(String(localized: "chat.history.empty.message"))
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
            Button {
                dismissSearchKeyboard()
                if let id = container.chatManager.startConversation(title: nil, language: nil) {
                    onSelect(id)
                } else {
                    loadError = String(localized: "chat.history.create_failed")
                }
            } label: {
                Label(String(localized: "chat.history.empty.action"), systemImage: "square.and.pencil")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.choiceSelectedForegroundColor)
                    .padding(.horizontal, 20)
                    .frame(minHeight: 44)
                    .background(DesignTokens.choiceSelectedFillColor, in: Capsule(style: .continuous))
                    .overlay(
                        Capsule(style: .continuous)
                            .strokeBorder(DesignTokens.choiceSelectedBorderColor, lineWidth: 1)
                    )
            }
            .buttonStyle(.nolaTactileControl)
            .padding(.top, 6)
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 48)
        .padding(.horizontal, 24)
    }

    private var pinnedTopBar: some View {
        HStack {
            IOSWorkspacePageHeading(title: L10n.chatTitle)
            HStack {
                Button {
                    dismissSearchKeyboard()
                    if let id = container.chatManager.startConversation(title: nil, language: nil) {
                        onSelect(id)
                    } else { loadError = String(localized: "chat.history.create_failed") }
                } label: {
                    Image("nola-edit").renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 17, height: 17)
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(width: 44, height: 44)
                        .glassSurface(in: Circle())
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
        VStack(alignment: .leading, spacing: 12) {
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
            .frame(minHeight: 44)
            .glassSurface(
                in: Capsule(style: .continuous),
                showShadow: false,
                borderColor: searchFocused
                    ? DesignTokens.focusBorderColor(for: colorScheme)
                    : DesignTokens.glassRimColor(for: colorScheme),
                borderWidth: 1
            )
            .contentShape(Capsule(style: .continuous))
            .onTapGesture { searchFocused = true }
            HStack(spacing: 3) {
                filterButton("activity.all", waitingOnly: false)
                filterButton("workspace.today.needsResponse", waitingOnly: true)
            }
            .padding(3)
            .backgroundPreferenceValue(ConversationFilterBounds.self) { anchors in
                GeometryReader { proxy in
                    if let anchor = anchors[needsResponseOnly] {
                        let target = proxy[anchor]
                        Capsule(style: .continuous)
                            .fill(DesignTokens.activePillColor)
                            .overlay {
                                Capsule(style: .continuous)
                                    .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.5)
                            }
                            .frame(width: target.width, height: target.height)
                            .position(x: target.midX, y: target.midY)
                            .animation(reduceMotion ? nil : DesignTokens.disclosureAnimation, value: needsResponseOnly)
                    }
                }
                .allowsHitTesting(false)
                .accessibilityHidden(true)
            }
            .background(
                Capsule(style: .continuous)
                    .fill(DesignTokens.rowFillColor)
                    .overlay {
                        Capsule(style: .continuous)
                            .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                    }
            )
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(.plain)
        .padding(.horizontal, pageInset)
        .padding(.top, 4).padding(.bottom, 14)
        .background(DesignTokens.backgroundColor)
    }

    private func waiting(_ id: UUID) -> Bool {
        if persistedWaitingIDs.contains(id) { return true }
        guard let execution = container.chatManager.executionForConversation(id) else { return false }
        return execution.pendingHostPermissionRequest != nil
            || execution.localAgentPermissionRequest != nil
            || execution.remoteRunNeedsResume
            || execution.unknownEffectRecovery != nil
    }
    private func filterButton(_ key: String, waitingOnly: Bool) -> some View {
        let selected = needsResponseOnly == waitingOnly
        return Button { needsResponseOnly = waitingOnly } label: {
            Text(LocalizedStringKey(key))
                .font(.system(size: 13.5, weight: selected ? .semibold : .medium))
                .foregroundStyle(selected ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                .padding(.horizontal, 14).padding(.vertical, 8)
                .frame(minHeight: 38)
                .anchorPreference(key: ConversationFilterBounds.self, value: .bounds) { [waitingOnly: $0] }
                .contentShape(Rectangle())
        }
        .buttonStyle(.nolaTactileControl)
        .accessibilityAddTraits(selected ? .isSelected : [])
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

    private func refresh(forcePreviews: Bool = false) async {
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
            }
            previewRefreshRevision += 1
            loadError = nil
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
            let preview = execution.currentResponse.isEmpty ? fallback : execution.currentResponse
            if !preview.isEmpty {
                Text(preview).foregroundStyle(.secondary).lineLimit(2)
            } else if !execution.processingState.blocksInput {
                Text(String(localized: "chat.history.no_messages"))
                    .foregroundStyle(.secondary).lineLimit(2)
            }
        }.font(.subheadline)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents workspace navigation and conversation selection commands.

import AppKit
import Observation
import SwiftUI
import UniformTypeIdentifiers

struct MacSidebarPluginPagesSection: View {
    let pages: [MacPluginPageSummary]
    let isPluginSectionActive: Bool
    let selectedPluginID: String?
    let badges: [String: Int]
    let onSelectPage: (MacPluginPageSummary) -> Void
    var onTogglePin: ((MacPluginPageSummary) -> Void)? = nil
    var onRefresh: (() -> Void)? = nil

    @Environment(\.colorScheme) private var colorScheme
    @State private var isExpanded = false

    private static let collapsedLimit = 4

    private var orderedPages: [MacPluginPageSummary] {
        pages.sorted { lhs, rhs in
            if lhs.defaultPinned != rhs.defaultPinned {
                return lhs.defaultPinned && !rhs.defaultPinned
            }
            if lhs.order != rhs.order {
                return lhs.order < rhs.order
            }
            return lhs.localizedTitle().localizedCaseInsensitiveCompare(rhs.localizedTitle()) == .orderedAscending
        }
    }

    private var visiblePages: [MacPluginPageSummary] {
        let ordered = orderedPages
        if isExpanded || ordered.count <= Self.collapsedLimit {
            return ordered
        }
        return Array(ordered.prefix(Self.collapsedLimit))
    }

    private var overflowCount: Int {
        max(0, orderedPages.count - Self.collapsedLimit)
    }

    private func resolvedSymbol(for page: MacPluginPageSummary) -> String {
        let candidate = page.resolvedSymbolName
        if NSImage(systemSymbolName: candidate, accessibilityDescription: nil) != nil {
            return candidate
        }
        return "puzzlepiece.extension"
    }

    var body: some View {
        if !pages.isEmpty {
            VStack(spacing: 2) {
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(visiblePages) { page in
                            let isSelected = isPluginSectionActive && selectedPluginID == page.id
                            let badgeCount = badges[page.id] ?? 0
                            Button {
                                onSelectPage(page)
                            } label: {
                                HStack(spacing: 8) {
                                    Image(systemName: resolvedSymbol(for: page))
                                        .font(.system(size: 13.5, weight: isSelected ? .semibold : .regular))
                                        .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                                        .frame(width: 18, alignment: .center)

                                    Text(verbatim: page.localizedTitle())
                                        .font(.system(size: 13.5, weight: isSelected ? .semibold : .regular))
                                        .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                                        .lineLimit(1)
                                        .truncationMode(.tail)

                                    Spacer(minLength: 4)

                                    if badgeCount > 0 {
                                        Text(verbatim: badgeCount > 99 ? "99+" : "\(badgeCount)")
                                            .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                                            .foregroundStyle(isSelected ? MacDesignColor.brand : (colorScheme == .dark ? Color.white.opacity(0.85) : Color("NolaTextSecondary")))
                                            .padding(.horizontal, 6)
                                            .padding(.vertical, 1.5)
                                            .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
                                    }
                                }
                                .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                                .padding(.horizontal, 11)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isSelected))
                            .help(page.pluginId)
                            .accessibilityAddTraits(isSelected ? .isSelected : [])
                            .accessibilityIdentifier("workspace.nav.plugin." + page.id)
                            .contextMenu {
                                if let onTogglePin {
                                    Button(page.defaultPinned
                                        ? String(localized: "Unpin")
                                        : String(localized: "Pin")
                                    ) {
                                        onTogglePin(page)
                                    }
                                }
                                if let onRefresh {
                                    Button(String(localized: "mac.plugin.refresh")) {
                                        onRefresh()
                                    }
                                }
                            }
                        }
                    }
                }
                .scrollIndicators(.hidden)
                .frame(maxHeight: CGFloat(min(isExpanded ? 8 : Self.collapsedLimit, visiblePages.count)) * 36)

                if overflowCount > 0 {
                    Button {
                        withAnimation(.easeOut(duration: 0.16)) {
                            isExpanded.toggle()
                        }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: isExpanded ? "chevron.up" : "chevron.down")
                                .font(.system(size: 10.5, weight: .semibold))
                            Text(isExpanded
                                ? String(localized: "mac.sidebar.less_plugins")
                                : String(format: String(localized: "mac.sidebar.more_plugins"), overflowCount)
                            )
                            .font(.system(size: 12, weight: .medium))
                            Spacer(minLength: 0)
                        }
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.72) : Color("NolaTextSecondary"))
                        .frame(maxWidth: .infinity, minHeight: 28, alignment: .leading)
                        .padding(.horizontal, 11)
                        .background(MacDesignColor.subtleFill.opacity(0.6), in: Capsule(style: .continuous))
                        .contentShape(Capsule(style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .macButtonPointer()
                    .padding(.top, 2)
                    .accessibilityIdentifier("workspace.nav.plugin.more")
                }
            }
            .padding(4)
            .background(MacDesignColor.subtleFill.opacity(0.45), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .padding(.horizontal, 10)
            .padding(.top, 10)
            .padding(.bottom, 4)
            .accessibilityIdentifier("workspace.nav.plugin.section")
        }
    }
}

@MainActor
private final class RenameEditorAnchorRef {
    weak var view: NSView?
}

private struct RenameEditorBoundsAnchor: NSViewRepresentable {
    let ref: RenameEditorAnchorRef

    func makeNSView(context: Context) -> NSView {
        let view = NSView(frame: .zero)
        ref.view = view
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        ref.view = nsView
    }
}

struct MacConversationSidebar: View {
    @Bindable var model: MacWorkspaceModel
    @Binding var selectedSection: MacWorkspaceSection
    let selectConversation: (String) -> Void
    let loadParticipantNames: (String) async throws -> [String]
    var pluginPages: [MacPluginPageSummary] = []
    var selectedPluginID: String?
    var pluginBadges: [String: Int] = [:]
    var openPluginPage: (MacPluginPageSummary) -> Void = { _ in }
    var togglePluginPagePinned: ((MacPluginPageSummary) -> Void)? = nil
    var refreshPluginPages: (() -> Void)? = nil
    var isConnectionsSelected: Bool = false
    var onOpenConnections: (() -> Void)? = nil
    var onOpenHostChats: (() -> Void)? = nil
    var onOpenSettings: (() -> Void)? = nil
    @Environment(\.locale) private var locale
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var isSearchHovering = false
    @FocusState private var isSearchFocused: Bool
    @State private var deletionTarget: MacConversation?
    @State private var isCancellingRename = false
    @FocusState private var focusedRenameID: String?
    @State private var renameClickOutsideMonitor: Any?
    @State private var renameEditorAnchor = RenameEditorAnchorRef()
    private var preferences: MacConversationPreferences { model.conversationPreferences }
    private var groupByWorkspace: Bool { preferences.grouped.value }
    private var autoArchiveDays: Int { preferences.days.value }
    private var workspaceOrder: [String] { preferences.order.value }
    @State private var collapsedWorkspaces: Set<String> = []
    private enum WorkspaceDropEdge: Equatable {
        case before
        case after
    }

    @State private var draggingWorkspaceID: String?
    @State private var dropTargetWorkspaceID: String?
    @State private var dropTargetEdge: WorkspaceDropEdge = .before
    @State private var workspaceGroupHeights: [String: CGFloat] = [:]
    @State private var hoveredWorkspaceHeaderID: String?
    @State private var isArchivedExpanded = false

    private func beginWorkspaceDrag(_ id: String) -> NSItemProvider {
        guard preferences.order.canEdit else { return NSItemProvider() }
        draggingWorkspaceID = id
        let provider = NSItemProvider()
        // The id never leaves the view or enters the system pasteboard.
        provider.registerDataRepresentation(forTypeIdentifier: UTType.utf8PlainText.identifier, visibility: .ownProcess) { completion in
            completion(Data("Nola".utf8), nil)
            return nil
        }
        return provider
    }

    private struct WorkspaceGroup: Identifiable {
        let id: String
        let label: String
        let fullPath: String
        let conversations: [MacConversation]
    }

    private func normalizedWorkspaceKey(for path: String?, botId: String? = nil) -> String {
        let trimmed = (path ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return "" }
        // A paired Windows Host's path is an opaque key, not a local relative URL.
        if trimmed.hasPrefix("\\\\") || trimmed.dropFirst().hasPrefix(":\\") || trimmed.dropFirst().hasPrefix(":/") {
            let normalized = trimmed.replacingOccurrences(of: "\\", with: "/")
            if normalized.contains("/.nola/bots/")
                || normalized.contains("/.nola/scratch")
                || normalized.contains("/.nola/worktrees/")
                || normalized.contains("/Nola/Runtime/")
                || normalized.hasSuffix("/Nola/Workspace") {
                return ""
            }
            if let botId, !botId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
               normalized.lowercased().hasSuffix("/workspace"),
               normalized.lowercased().contains("/bots/") {
                return ""
            }
            return trimmed
        }
        let standardized = URL(fileURLWithPath: trimmed).standardizedFileURL.path
        let scratchPath = MacAppEnvironment.shared.scratchWorkspaceURL.standardizedFileURL.path
        if standardized == scratchPath
            || standardized.hasSuffix("/Nola/Runtime/Scratch")
            || standardized.hasSuffix("/Nola/Workspace")
            || standardized.contains("/Nola/Runtime/")
            || standardized.contains("/.nola/bots/")
            || standardized.contains("/.nola/scratch")
            || standardized.contains("/.nola/worktrees/") {
            return ""
        }
        if let botId, !botId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           standardized.lowercased().hasSuffix("/workspace"),
           standardized.lowercased().contains("/bots/") {
            return ""
        }
        return standardized.hasSuffix("/") && standardized.count > 1
            ? String(standardized.dropLast())
            : standardized
    }

    private func workspaceDisplayName(for clean: String) -> (label: String, fullPath: String) {
        guard !clean.isEmpty else {
            let fallback = String(localized: "mac.sidebar.default_workspace", defaultValue: "Default Workspace")
            return (fallback, fallback)
        }
        let last = clean.split(whereSeparator: { $0 == "/" || $0 == "\\" }).last.map(String.init) ?? clean
        return (last.isEmpty ? clean : last, clean)
    }

    private func isArchived(_ conversation: MacConversation, now: Date = .now) -> Bool {
        conversation.shelf.isFiled(days: autoArchiveDays, active: model.selectedConversationID == conversation.id, now: now)
    }

    private func partitionedConversations() -> (pinned: [MacConversation], active: [MacConversation], workspaceGroups: [WorkspaceGroup], archived: [MacConversation]) {
        let filtered = model.filteredConversations
        let isSearching = !model.searchText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        if isSearching {
            return ([], filtered, [], [])
        }
        let now = Date()
        var pinnedList: [MacConversation] = []
        var activeList: [MacConversation] = []
        var archivedList: [MacConversation] = []
        pinnedList.reserveCapacity(filtered.count)
        activeList.reserveCapacity(filtered.count)
        for conversation in filtered {
            if conversation.isPinned {
                pinnedList.append(conversation)
            } else if isArchived(conversation, now: now) {
                archivedList.append(conversation)
            } else {
                activeList.append(conversation)
            }
        }
        var workspaceGroups: [WorkspaceGroup] = []
        if groupByWorkspace {
            var buckets: [String: (label: String, fullPath: String, items: [MacConversation])] = [:]
            for conversation in activeList {
                let key = normalizedWorkspaceKey(for: conversation.workspaceRoot, botId: conversation.botId)
                if var bucket = buckets[key] {
                    bucket.items.append(conversation)
                    buckets[key] = bucket
                } else {
                    let info = workspaceDisplayName(for: key)
                    buckets[key] = (info.label, info.fullPath, [conversation])
                }
            }
            let savedIndex = Dictionary(workspaceOrder.enumerated().map { ($0.element, $0.offset) }, uniquingKeysWith: { first, _ in first })
            workspaceGroups = buckets.keys
                .sorted { lhs, rhs in
                    switch (savedIndex[lhs], savedIndex[rhs]) {
                    case let (l?, r?): return l < r
                    case (_?, nil): return true
                    case (nil, _?): return false
                    case (nil, nil):
                        if lhs.isEmpty != rhs.isEmpty { return lhs.isEmpty }
                        let lLabel = buckets[lhs]?.label ?? lhs
                        let rLabel = buckets[rhs]?.label ?? rhs
                        let cmp = lLabel.localizedCaseInsensitiveCompare(rLabel)
                        return cmp == .orderedSame ? lhs < rhs : cmp == .orderedAscending
                    }
                }
                .compactMap { key in
                    guard let b = buckets[key] else { return nil }
                    return WorkspaceGroup(id: key, label: b.label, fullPath: b.fullPath, conversations: b.items)
                }
        }
        return (pinnedList, activeList, workspaceGroups, archivedList)
    }

    private func reorderWorkspaces(from sourceID: String, to targetID: String, edge: WorkspaceDropEdge, currentIDs: [String]) {
        guard sourceID != targetID, currentIDs.contains(sourceID), currentIDs.contains(targetID) else { return }
        let control = preferences.order
        guard control.canEdit else {
            if control.readFailed { model.conversationOperationError = String(localized: "settings.preference.read_failed") }
            return
        }
        var seen = Set<String>()
        let original = workspaceOrder
        let visible = Set(currentIDs)
        var reordered = currentIDs.filter { $0 != sourceID }
        guard let target = reordered.firstIndex(of: targetID) else { return }
        reordered.insert(sourceID, at: edge == .before ? target : target + 1)
        guard reordered != currentIDs else { return }
        var iterator = reordered.makeIterator()
        let merged = (original + currentIDs).filter { seen.insert($0).inserted }.map { id in
            visible.contains(id) ? (iterator.next() ?? id) : id
        }
        withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) {
            control.save(merged, in: preferences.store) { saved in
                if !saved { model.conversationOperationError = String(localized: "settings.preference.save_failed") }
            }
        }
    }

    private struct WorkspaceGroupDropDelegate: DropDelegate {
        let targetID: String
        let targetHeight: CGFloat
        let currentIDs: [String]
        @Binding var draggingID: String?
        @Binding var dropTargetID: String?
        @Binding var dropTargetEdge: WorkspaceDropEdge
        let onReorder: (String, String, WorkspaceDropEdge, [String]) -> Void

        private func resolvedEdge(for info: DropInfo) -> WorkspaceDropEdge {
            let threshold = max(24, targetHeight) * 0.5
            return info.location.y < threshold ? .before : .after
        }

        func validateDrop(info: DropInfo) -> Bool {
            draggingID != nil && info.hasItemsConforming(to: [.utf8PlainText])
        }

        func dropEntered(info: DropInfo) {
            guard draggingID != targetID else { return }
            dropTargetID = targetID
            dropTargetEdge = resolvedEdge(for: info)
        }

        func dropUpdated(info: DropInfo) -> DropProposal? {
            if draggingID != targetID {
                dropTargetID = targetID
                dropTargetEdge = resolvedEdge(for: info)
            }
            return DropProposal(operation: .move)
        }

        func dropExited(info: DropInfo) {
            if dropTargetID == targetID {
                dropTargetID = nil
            }
        }

        func performDrop(info: DropInfo) -> Bool {
            guard let source = draggingID else { return false }
            if source != targetID {
                onReorder(source, targetID, resolvedEdge(for: info), currentIDs)
            }
            draggingID = nil
            dropTargetID = nil
            return true
        }
    }


    var body: some View {
        VStack(spacing: 0) {
            MacSidebarPluginPagesSection(
                pages: pluginPages,
                isPluginSectionActive: selectedSection == .pluginPage,
                selectedPluginID: selectedPluginID,
                badges: pluginBadges,
                onSelectPage: openPluginPage,
                onTogglePin: togglePluginPagePinned,
                onRefresh: refreshPluginPages
            )

            VStack(spacing: 2) {
                ForEach(MacWorkspaceSection.sidebarSections.filter { $0 != .chat }) { section in
                    let isSelected = selectedSection == section
                    Button {
                        selectedSection = section
                    } label: {
                        Label(section.title, systemImage: section.symbol)
                            .font(.system(size: 13.5, weight: isSelected ? .semibold : .regular))
                            .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                            .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                            .padding(.horizontal, 11)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isSelected))
                    .accessibilityAddTraits(isSelected ? .isSelected : [])
                    .accessibilityIdentifier("workspace.nav." + section.rawValue)
                }
            }
            .padding(.horizontal, 10)
            .padding(.top, pluginPages.isEmpty ? 12 : 4)
            Spacer().frame(height: 12)

            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(height: 1)
                .padding(.horizontal, 12)

            HStack(spacing: 7) {
                HStack(spacing: 7) {
                    Image("nola-search").renderingMode(.template).resizable().scaledToFit().frame(width: 15, height: 15)
                        .font(.system(size: 13.5, weight: .medium))
                        .foregroundStyle(.secondary)
                    TextField(String(localized: "Search conversations"), text: $model.searchText)
                        .textFieldStyle(.plain)
                        .focusEffectDisabled()
                        .font(.system(size: 12.5))
                        .focused($isSearchFocused)
                    if !model.searchText.isEmpty {
                        Button {
                            model.searchText = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .foregroundStyle(.tertiary)
                        }
                        .buttonStyle(MacInlineIconButtonStyle(size: 22))
                        .help(String(localized: "Clear Search"))
                        .accessibilityLabel(String(localized: "Clear"))
                    }
                }
                .padding(.horizontal, 12)
                .frame(height: 36)
                .background(
                    isSearchFocused ? MacDesignColor.surfaceRaised : (isSearchHovering ? MacDesignColor.hover : MacDesignColor.panel),
                    in: Capsule(style: .continuous)
                )
                .overlay {
                    Capsule(style: .continuous)
                        .strokeBorder(
                            isSearchFocused ? MacDesignColor.brand.opacity(0.65) : MacDesignColor.glassRim,
                            lineWidth: isSearchFocused ? 1.25 : 1
                        )
                }
                .contentShape(Capsule(style: .continuous))
                .onHover { isSearchHovering = $0 }
                .animation(.easeOut(duration: 0.16), value: isSearchHovering)
                .animation(.easeOut(duration: 0.16), value: isSearchFocused)


            }
            .padding(.horizontal, 10)
            .padding(.top, 10)
            .padding(.bottom, onOpenHostChats == nil ? 12 : 5)

            if let onOpenHostChats {
                let copy = AppleContinuityText(locale)
                Button {
                    isSearchFocused = false
                    onOpenHostChats()
                } label: {
                    Label(copy("hostTitle"), systemImage: "desktopcomputer")
                        .font(.system(size: 13.5, weight: .medium))
                        .foregroundStyle(Color("NolaTextPrimary"))
                        .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                        .padding(.horizontal, 11)
                        .contentShape(Rectangle())
                }
                .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: false))
                .help(copy("hostConversations"))
                .accessibilityIdentifier("sidebar.hostChats")
                .padding(.horizontal, 10)
                .padding(.bottom, 6)
            }

            ScrollView {
                let groups = partitionedConversations()
                let pinned = groups.pinned
                let active = groups.active
                let workspaceGroups = groups.workspaceGroups
                let archived = groups.archived
                let isSearching = !model.searchText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                LazyVStack(alignment: .leading, spacing: 3) {
                    if isSearching {
                        conversationRows(active)
                    } else {
                        if !pinned.isEmpty {
                            conversationSection(String(localized: "Pinned"), conversations: pinned)
                        }

                        if groupByWorkspace {
                            let orderedGroupIDs = workspaceGroups.map(\.id)
                            VStack(alignment: .leading, spacing: 3) {
                                ForEach(workspaceGroups) { group in
                                    let isCollapsed = collapsedWorkspaces.contains(group.id)
                                    let isDragging = draggingWorkspaceID == group.id
                                    let isDropTarget = dropTargetWorkspaceID == group.id && draggingWorkspaceID != group.id
                                    VStack(alignment: .leading, spacing: 3) {
                                        draggableWorkspaceGroupHeader(
                                            group: group,
                                            isCollapsed: isCollapsed,
                                            isDragging: isDragging,
                                            orderedIDs: orderedGroupIDs
                                        )
                                        .onDrag { beginWorkspaceDrag(group.id) }
                                        if !isCollapsed {
                                            conversationRows(group.conversations)
                                        }
                                    }
                                    .contentShape(Rectangle())
                                    .background {
                                        GeometryReader { proxy in
                                            Color.clear
                                                .onAppear { workspaceGroupHeights[group.id] = proxy.size.height }
                                                .onChange(of: proxy.size.height) { _, newHeight in
                                                    workspaceGroupHeights[group.id] = newHeight
                                                }
                                        }
                                    }
                                    .opacity(isDragging ? 0.45 : 1)
                                    .scaleEffect(isDragging ? 0.985 : 1)
                                    .background(
                                        isDropTarget ? MacDesignColor.brand.opacity(0.06) : Color.clear,
                                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    )
                                    .overlay(alignment: dropTargetEdge == .before ? .top : .bottom) {
                                        if isDropTarget {
                                            HStack(spacing: 4) {
                                                Circle()
                                                    .fill(MacDesignColor.brand)
                                                    .frame(width: 6, height: 6)
                                                Capsule()
                                                    .fill(MacDesignColor.brand)
                                                    .frame(height: 2.5)
                                            }
                                            .padding(.horizontal, 4)
                                            .offset(y: dropTargetEdge == .before ? -1 : 1)
                                            .transition(.opacity)
                                        }
                                    }
                                    .onDrop(of: [.utf8PlainText], delegate: WorkspaceGroupDropDelegate(
                                        targetID: group.id,
                                        targetHeight: workspaceGroupHeights[group.id] ?? 32,
                                        currentIDs: orderedGroupIDs,
                                        draggingID: $draggingWorkspaceID,
                                        dropTargetID: $dropTargetWorkspaceID,
                                        dropTargetEdge: $dropTargetEdge,
                                        onReorder: reorderWorkspaces
                                    ))
                                }
                            }
                            .animation(.easeOut(duration: 0.15), value: draggingWorkspaceID)
                            .animation(.easeOut(duration: 0.15), value: dropTargetWorkspaceID)
                        } else if pinned.isEmpty {
                            conversationRows(active)
                        } else {
                            conversationSection(String(localized: "Recent"), conversations: active)
                        }

                        if !archived.isEmpty {
                            Rectangle()
                                .fill(MacDesignColor.hairline)
                                .frame(height: 1)
                                .padding(.horizontal, 4)
                                .padding(.top, 8)
                            collapsibleGroupHeader(
                                title: String(localized: "mac.sidebar.archived", defaultValue: "Archived"),
                                symbol: "archivebox",
                                conversations: archived,
                                isCollapsed: !isArchivedExpanded,
                                tooltip: nil
                            ) {
                                withAnimation(.easeOut(duration: 0.16)) {
                                    isArchivedExpanded.toggle()
                                }
                            }
                            if isArchivedExpanded {
                                conversationRows(archived)
                            }
                        }
                    }

                    if pinned.isEmpty && active.isEmpty && archived.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(model.searchText.isEmpty
                                ? String(localized: "No conversations yet")
                                : String(localized: "No matching conversations"))
                                .font(.system(size: 12))
                                .foregroundStyle(.secondary)
                            if !model.searchText.isEmpty {
                                Button(String(localized: "Clear Search")) { model.searchText = "" }
                                    .buttonStyle(MacActionButtonStyle())
                                    .foregroundStyle(MacDesignColor.brand)
                            }
                        }
                        .padding(10)
                        .accessibilityIdentifier("mac-sidebar-conversation-empty")
                    }
                }
                .padding(.horizontal, 9)
                .padding(.bottom, 10)
            }
            .background(Color.clear)
            .task { await preferences.refresh() }
            .task(id: draggingWorkspaceID) {
                // AppKit can finish outside every drop target, including on Escape.
                guard let source = draggingWorkspaceID else { return }
                do {
                    repeat { try await Task.sleep(for: .milliseconds(160)) }
                    while NSEvent.pressedMouseButtons & 1 != 0
                    if draggingWorkspaceID == source {
                        draggingWorkspaceID = nil
                        dropTargetWorkspaceID = nil
                    }
                } catch { return }
            }
            .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
                Task { await preferences.refresh() }
            }
            .onReceive(NotificationCenter.default.publisher(for: .nolaMacPersistentDataDidChange)) { _ in
                Task { await preferences.refresh() }
            }
            if preferences.readFailed {
                Button {
                    Task { await preferences.refresh() }
                } label: {
                    Label(String(localized: "Retry"), systemImage: "arrow.clockwise")
                        .foregroundStyle(MacDesignColor.brand)
                }
                .help(String(localized: "settings.preference.read_failed"))
                .buttonStyle(.plain)
                .macButtonPointer()
            }

            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(height: 1)
                .padding(.horizontal, 12)

            if let onOpenConnections {
                Button(action: onOpenConnections) {
                    HStack(spacing: 10) {
                        Image("nola-host")
                            .renderingMode(.template)
                            .resizable()
                            .scaledToFit()
                            .frame(width: 15, height: 15)
                            .frame(width: 18, alignment: .center)
                        Text(AppleRelayText(locale)("connections.tabTitle"))
                            .font(.system(size: 13.5, weight: isConnectionsSelected ? .semibold : .medium))
                        Spacer()
                    }
                    .foregroundStyle(isConnectionsSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                    .padding(.horizontal, 13)
                    .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
                    .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isConnectionsSelected))
                .padding(.horizontal, 10)
                .padding(.top, 6)
                .accessibilityIdentifier("sidebar.connections")
            }

            MacWorkspaceSettingsRow(isSelected: false) {
                if let onOpenSettings {
                    onOpenSettings()
                } else {
                    openSettings()
                }
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
        }
        .onChange(of: model.renamingConversationID) { _, conversationID in
            if conversationID != nil {
                isCancellingRename = false
                installRenameClickOutsideMonitor()
            } else {
                removeRenameClickOutsideMonitor()
            }
            Task { @MainActor in
                await Task.yield()
                focusedRenameID = conversationID
            }
        }
        .onDisappear { removeRenameClickOutsideMonitor() }
        .onChange(of: focusedRenameID) { previousID, focusedID in
            guard !isCancellingRename,
                  previousID != nil,
                  focusedID == nil,
                  model.renamingConversationID == previousID else { return }
            Task { @MainActor in
                await Task.yield()
                guard !isCancellingRename,
                      focusedRenameID == nil,
                      model.renamingConversationID == previousID else { return }
                model.commitRename()
            }
        }
        .confirmationDialog(
            String(localized: "Delete Conversation?", table: "Chat"),
            isPresented: Binding(get: { deletionTarget != nil }, set: { if !$0 { deletionTarget = nil } }),
            titleVisibility: .visible,
            presenting: deletionTarget
        ) { conversation in
            Button(String(localized: "Delete"), role: .destructive) {
                model.deleteConversation(conversation)
                deletionTarget = nil
            }
            Button(String(localized: "Cancel"), role: .cancel) { deletionTarget = nil }
        } message: { conversation in
            Text(String(format: String(localized: "Delete the conversation “%@”? This cannot be undone. Generated workspace files are kept.", table: "Chat"), conversation.title))
        }
        .alert(String(localized: "Conversation"), isPresented: Binding(
            get: { model.conversationOperationError != nil },
            set: { if !$0 { model.conversationOperationError = nil } }
        )) {
            Button(String(localized: "OK"), role: .cancel) { model.conversationOperationError = nil }
        } message: {
            Text(model.conversationOperationError ?? "")
        }
    }

    @ViewBuilder
    private func conversationSection(_ title: String, conversations: [MacConversation]) -> some View {
        if !conversations.isEmpty {
            sidebarSectionLabel(title)
                .padding(.horizontal, 3)
                .padding(.top, 5)
                .padding(.bottom, 2)
            conversationRows(conversations)
        }
    }

    private func sidebarSectionLabel(_ title: String) -> some View {
        Text(title)
            .font(.system(size: 12, weight: .semibold))
            .foregroundStyle(.secondary)
    }

    private func draggableWorkspaceGroupHeader(
        group: WorkspaceGroup,
        isCollapsed: Bool,
        isDragging: Bool,
        orderedIDs: [String]
    ) -> some View {
        let isHovered = hoveredWorkspaceHeaderID == group.id
        let position = orderedIDs.firstIndex(of: group.id) ?? 0
        let canMove = preferences.order.canEdit
        func move(_ offset: Int) {
            guard canMove, orderedIDs.indices.contains(position + offset) else { return }
            reorderWorkspaces(from: group.id, to: orderedIDs[position + offset],
                              edge: offset < 0 ? .before : .after, currentIDs: orderedIDs)
        }
        return Button {
            withAnimation(.easeOut(duration: 0.16)) {
                if isCollapsed { collapsedWorkspaces.remove(group.id) }
                else { collapsedWorkspaces.insert(group.id) }
            }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(isCollapsed ? 0 : 90))
                    .frame(width: 10, alignment: .center)
                Image(systemName: "folder")
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(.secondary)
                Text(verbatim: group.label)
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 4)
                Image(systemName: "line.3.horizontal")
                    .font(.system(size: 9.5, weight: .medium))
                    .foregroundStyle(.tertiary)
                    .opacity((isHovered || isDragging) && orderedIDs.count > 1 ? 1 : 0)
                    .accessibilityHidden(true)
                if isCollapsed { liveDot(group.conversations) }
                Text(verbatim: "\(group.conversations.count)")
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
            }
            .frame(maxWidth: .infinity, minHeight: 26, alignment: .leading)
            .padding(.horizontal, 6)
            .background(
                isHovered ? MacDesignColor.hover.opacity(0.65) : Color.clear,
                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
            )
            .contentShape(Rectangle())
            .onHover { hovering in
                hoveredWorkspaceHeaderID = hovering ? group.id : (hoveredWorkspaceHeaderID == group.id ? nil : hoveredWorkspaceHeaderID)
            }
        }
        .buttonStyle(.plain)
        .macButtonPointer()
        .onKeyPress(keys: [.upArrow, .downArrow]) { press in
            guard press.modifiers.intersection([.option, .command, .control, .shift]) == .option, canMove else { return .ignored }
            move(press.key == .upArrow ? -1 : 1)
            return .handled
        }
        .contextMenu {
            if orderedIDs.count > 1 {
                Button(String(localized: "settings.moveWorkspaceUp"), systemImage: "arrow.up") { move(-1) }
                    .disabled(!canMove || position == 0)
                Button(String(localized: "settings.moveWorkspaceDown"), systemImage: "arrow.down") { move(1) }
                    .disabled(!canMove || position + 1 == orderedIDs.count)
            }
        }
        .padding(.top, 5)
        .help(group.fullPath.isEmpty ? group.label : group.fullPath)
        .accessibilityIdentifier("mac.sidebar.workspace.\(position)")
    }

    /// A closed group must not hide that a chat in it needs the person.
    @ViewBuilder
    private func liveDot(_ conversations: [MacConversation]) -> some View {
        if let live = AppleLiveChats.shared.summary(of: conversations.lazy.map(\.id)) {
            AppleLiveDot(chat: live).help(live.text)
        }
    }

    private func collapsibleGroupHeader(
        title: String,
        symbol: String,
        conversations: [MacConversation],
        isCollapsed: Bool,
        tooltip: String?,
        action: @escaping () -> Void
    ) -> some View {
        Button(action: action) {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .rotationEffect(.degrees(isCollapsed ? 0 : 90))
                    .frame(width: 10, alignment: .center)
                Image(systemName: symbol)
                    .font(.system(size: 11.5, weight: .medium))
                    .foregroundStyle(.secondary)
                Text(verbatim: title)
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                Spacer(minLength: 4)
                if isCollapsed { liveDot(conversations) }
                Text(verbatim: "\(conversations.count)")
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 1.5)
                    .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
            }
            .frame(maxWidth: .infinity, minHeight: 26, alignment: .leading)
            .padding(.horizontal, 6)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .macButtonPointer()
        .padding(.top, 5)
        .help(tooltip ?? title)
    }

    @ViewBuilder
    private func conversationRows(_ conversations: [MacConversation]) -> some View {
        ForEach(conversations) { conversation in
            let locked = model.continuity.locked(conversation.id)
            if !locked && model.renamingConversationID == conversation.id {
                inlineRenameRow(conversation)
                    .transition(.opacity.combined(with: .scale(scale: 0.985)))
            } else {
                let isSelected = selectedSection == .chat && model.selectedConversationID == conversation.id
                Button {
                    selectConversation(conversation.id)
                } label: {
                    if locked {
                        Label(MacConversationTitlePolicy.displayTitle(conversation.title, conversationID: conversation.id),
                              systemImage: "lock.fill")
                            .font(.system(size: 13, weight: .medium)).lineLimit(1)
                            .foregroundStyle(.primary)
                            .padding(.horizontal, 13)
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                            .contentShape(Rectangle())
                            .help(AppleContinuityText(locale)("locked"))
                            .accessibilityValue(AppleContinuityText(locale)("locked"))
                    } else {
                        MacConversationRow(
                            conversation: conversation,
                            isSelected: isSelected,
                            loadParticipantNames: loadParticipantNames
                        )
                    }
                }
                .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isSelected, fillsRow: true))
                .accessibilityAddTraits(isSelected ? .isSelected : [])
                .accessibilityIdentifier("workspace.conversation." + conversation.id)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contextMenu {
                    Button("Open in New Window") {
                        openWindow(value: conversation.id)
                    }
                    if conversation.isPersisted {
                        MacConversationActions(model: model, conversation: conversation)
                        Divider()
                    }
                    Button("Rename…") { model.beginRenaming(conversation) }
                        .disabled(locked)
                    Button(
                        conversation.isPinned
                            ? String(localized: "Unpin")
                            : String(localized: "Pin")
                    ) {
                        model.shelve(conversation, .pinned(!conversation.isPinned))
                    }
                    .disabled(locked || !conversation.isPersisted)
                    Button(
                        isArchived(conversation)
                            ? String(localized: "mac.sidebar.unarchive", defaultValue: "Move Out of Archive")
                            : String(localized: "mac.sidebar.archive", defaultValue: "Archive")
                    ) {
                        model.shelve(conversation, .archived(!isArchived(conversation)))
                    }
                    .disabled(locked || !conversation.isPersisted)
                    Divider()
                    Button("Delete", role: .destructive) {
                        deletionTarget = conversation
                    }
                    .disabled(locked || (model.activeConversationID == conversation.id)
                        || model.deletingConversationIDs.contains(conversation.id))
                }
            }
        }
    }

    private func inlineRenameRow(_ conversation: MacConversation) -> some View {
        HStack(spacing: 5) {
            TextField(String(localized: "Conversation name"), text: $model.renameDraft)
                .textFieldStyle(.plain)
                .font(.system(size: 14, weight: .medium))
                .focused($focusedRenameID, equals: conversation.id)
                .onSubmit { model.commitRename() }
                .onExitCommand { cancelRename() }

            Button {
                model.commitRename()
            } label: {
                Image(systemName: "checkmark")
                    .font(.system(size: 10.5, weight: .semibold))
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 24))
            .disabled(model.renameDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            .help(String(localized: "Rename"))
            .accessibilityLabel(String(localized: "Rename"))

            Button(action: cancelRename) {
                Image(systemName: "xmark")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(.secondary)
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 24))
            .help(String(localized: "Cancel"))
            .accessibilityLabel(String(localized: "Cancel"))
        }
        .padding(.horizontal, 9)
        .frame(minHeight: 38)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            Color.accentColor.opacity(0.10),
            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
        )
        .background(RenameEditorBoundsAnchor(ref: renameEditorAnchor))
        .overlay {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(Color.accentColor.opacity(0.28), lineWidth: 0.75)
        }
        .accessibilityElement(children: .contain)
    }

    private func installRenameClickOutsideMonitor() {
        removeRenameClickOutsideMonitor()
        renameClickOutsideMonitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { event in
            guard !isCancellingRename, model.renamingConversationID != nil else { return event }
            guard let anchorView = renameEditorAnchor.view,
                  let hostingWindow = anchorView.window,
                  event.window === hostingWindow else { return event }
            let localPoint = anchorView.convert(event.locationInWindow, from: nil)
            if anchorView.bounds.contains(localPoint) {
                return event
            }
            model.commitRename()
            hostingWindow.makeFirstResponder(nil)
            return event
        }
    }

    private func removeRenameClickOutsideMonitor() {
        if let monitor = renameClickOutsideMonitor {
            NSEvent.removeMonitor(monitor)
            renameClickOutsideMonitor = nil
        }
    }

    private func cancelRename() {
        isCancellingRename = true
        model.renamingConversationID = nil
        model.renameDraft = ""
        focusedRenameID = nil
    }
}

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents workspace navigation and conversation selection commands.

import AppKit
import Observation
import SwiftUI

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
    var onOpenSettings: (() -> Void)? = nil
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var isSearchHovering = false
    @FocusState private var isSearchFocused: Bool
    @State private var deletionTarget: MacConversation?
    @State private var isCancellingRename = false
    @FocusState private var focusedRenameID: String?

    private func partitionedConversations() -> (pinned: [MacConversation], recent: [MacConversation]) {
        let filtered = model.filteredConversations
        var pinnedList: [MacConversation] = []
        var recentList: [MacConversation] = []
        pinnedList.reserveCapacity(filtered.count)
        recentList.reserveCapacity(filtered.count)
        for conversation in filtered {
            if conversation.isPinned {
                pinnedList.append(conversation)
            } else {
                recentList.append(conversation)
            }
        }
        return (pinnedList, recentList)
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
            .padding(.bottom, 12)

            ScrollView {
                let groups = partitionedConversations()
                let pinned = groups.pinned
                let recent = groups.recent
                LazyVStack(alignment: .leading, spacing: 3) {
                    if !pinned.isEmpty {
                        conversationSection(String(localized: "Pinned"), conversations: pinned)
                    }

                    if pinned.isEmpty { conversationRows(recent) }
                    else { conversationSection(String(localized: "Recent"), conversations: recent) }
                    if pinned.isEmpty && recent.isEmpty {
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

            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(height: 1)
                .padding(.horizontal, 12)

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
            }
            Task { @MainActor in
                await Task.yield()
                focusedRenameID = conversationID
            }
        }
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

    @ViewBuilder
    private func conversationRows(_ conversations: [MacConversation]) -> some View {
        ForEach(conversations) { conversation in
            if model.renamingConversationID == conversation.id {
                inlineRenameRow(conversation)
                    .transition(.opacity.combined(with: .scale(scale: 0.985)))
            } else {
                let isSelected = selectedSection == .chat && model.selectedConversationID == conversation.id
                Button {
                    selectConversation(conversation.id)
                } label: {
                    MacConversationRow(
                        conversation: conversation,
                        isSelected: isSelected,
                        loadParticipantNames: loadParticipantNames
                    )
                }
                .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isSelected, fillsRow: true))
                .accessibilityAddTraits(isSelected ? .isSelected : [])
                .accessibilityIdentifier("workspace.conversation." + conversation.id)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contextMenu {
                    Button("Open in New Window") {
                        openWindow(value: conversation.id)
                    }
                    Button("Rename…") { model.beginRenaming(conversation) }
                    Button(
                        conversation.isPinned
                            ? String(localized: "Unpin")
                            : String(localized: "Pin")
                    ) {
                        model.togglePinned(conversation)
                    }
                    Divider()
                    Button("Delete", role: .destructive) {
                        deletionTarget = conversation
                    }
                    .disabled((model.activeConversationID == conversation.id)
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
        .overlay {
            RoundedRectangle(cornerRadius: 8, style: .continuous)
                .stroke(Color.accentColor.opacity(0.28), lineWidth: 0.75)
        }
        .accessibilityElement(children: .contain)
    }

    private func cancelRename() {
        isCancellingRename = true
        model.renamingConversationID = nil
        model.renameDraft = ""
        focusedRenameID = nil
    }
}

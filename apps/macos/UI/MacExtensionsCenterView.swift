// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents built-in, workspace, and connected-host Skills, MCP, agents, commands, and plugins.

import AppKit
import Combine
import SwiftUI

private func macExtensionsText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if keyed != key {
        return keyed
    }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

private func macMCPStateText(_ state: MacMCPCapabilitySummary.State) -> String {
    switch state {
    case .configured:
        return macExtensionsText("mac.extensions.mcp.configured", "Configured")
    case .connected:
        return macExtensionsText("mac.extensions.mcp.connected", "Connected")
    case .authorizationRequired:
        return macExtensionsText("mac.extensions.mcp.authorization_required", "Authorization Required")
    case .unavailable:
        return String(localized: "Unavailable")
    }
}

private func macMCPSummaryText(_ summary: MacMCPCapabilitySummary) -> String {
    let counts = "\(summary.tools.count) \(String(localized: "Tools")) · "
        + "\(summary.resources.count) \(macExtensionsText("mac.extensions.mcp.resources", "Resources")) · "
        + "\(summary.resourceTemplates.count) \(macExtensionsText("mac.extensions.mcp.templates", "Templates")) · "
        + "\(summary.prompts.count) \(macExtensionsText("mac.extensions.mcp.prompts", "Prompts"))"
    guard summary.state == .connected else { return macMCPStateText(summary.state) }
    return "\(macMCPStateText(summary.state)) · \(counts)"
}

final class MacExtensionsNavigationState: ObservableObject {
    @Published var centerTab: MacExpertsAndSkillsCenterView.Tab = {
        #if DEBUG
        if ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] != nil,
           let tab = ProcessInfo.processInfo.environment["NOLA_CAPTURE_EXTENSIONS_TAB"].flatMap(MacExpertsAndSkillsCenterView.Tab.init(rawValue:)) { return tab }
        #endif
        return .experts
    }()
    @Published var selectedID: String?
    @Published var sourceFilter: MacExtensionsCenterView.SourceFilter = .thisMac
    @Published var query = ""
    // The active editor owns its draft and decides whether leaving is safe.
    // Navigation forwards intent; it never mirrors dirty or saving state.
    var leaveHandler: ((@escaping () -> Void) -> Void)?

    func requestLeave(_ action: @escaping () -> Void) {
        if let leaveHandler { leaveHandler(action) } else { action() }
    }

    static func routeTabLeave(
        activeTab: MacExpertsAndSkillsCenterView.Tab,
        skillsNavigation: MacExtensionsNavigationState,
        mcpNavigation: MacExtensionsNavigationState,
        expertsHasUnsavedChanges: Bool,
        onConfirmExpertsLeave: (@escaping () -> Void) -> Void,
        action: @escaping () -> Void
    ) {
        switch activeTab {
        case .skills:
            skillsNavigation.requestLeave(action)
        case .mcp:
            mcpNavigation.requestLeave(action)
        case .experts:
            if expertsHasUnsavedChanges {
                onConfirmExpertsLeave(action)
            } else {
                action()
            }
        case .plugins:
            action()
        }
    }
}

@MainActor
final class MacExtensionEditorExitState: ObservableObject {
    @Published private(set) var needsConfirmation = false
    private var pendingAction: (() -> Void)?

    func request(hasChanges: Bool, isSaving: Bool, action: @escaping () -> Void) {
        guard !isSaving, pendingAction == nil else { return }
        guard hasChanges else { action(); return }
        pendingAction = action
        needsConfirmation = true
    }

    func cancel() {
        pendingAction = nil
        needsConfirmation = false
    }

    func discard(isSaving: Bool, discardDraft: () -> Void) {
        guard !isSaving, let action = pendingAction else { return }
        cancel()
        discardDraft()
        action()
    }
}

struct MacExtensionsCenterView: View {
    enum SourceFilter: String, CaseIterable, Identifiable {
        case all
        case thisMac
        case connectedHost

        var id: String { rawValue }
        var title: String {
            switch self {
            case .all: return macExtensionsText("mac.extensions.source.all", "All")
            case .thisMac: return macExtensionsText("mac.extensions.source.this_mac", "This Mac")
            case .connectedHost: return macExtensionsText("mac.extensions.source.connected_host", "Connected Host")
            }
        }
    }

    @StateObject private var catalog: MacExtensionsCatalogLoader
    private var items: [MacExtensionItem] { catalog.items }
    @StateObject private var navigation: MacExtensionsNavigationState
    private var selectedID: String? {
        get { navigation.selectedID }
        nonmutating set { navigation.selectedID = newValue }
    }
    private var sourceFilter: SourceFilter { navigation.sourceFilter }
    private var query: String {
        get { navigation.query }
        nonmutating set { navigation.query = newValue }
    }
    private var isLoading: Bool { catalog.isLoading }
    private var errorMessage: String? {
        get { catalog.errorMessage }
        nonmutating set { catalog.errorMessage = newValue }
    }
    @State private var pendingRemoval: MacExtensionItem?
    @State private var mcpEditorMode: MacMCPServerEditorMode?
    @State private var isGitHubSkillInstallPresented = false
    private var hasRemovedBuiltInSkills: Bool { catalog.hasRemovedBuiltInSkills }
    @State private var workspaceURL: URL?
    @State private var chromeSnapshot = MacChromeMessagingService.shared.snapshot()
    @State private var isChromeManagerPresented = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    private let store: MacApplicationPort
    private let activeWorkspaceURL: URL?
    private let visibleKinds: [MacExtensionItem.Kind]
    private let showsPageHeader: Bool
    let navigationAction: (() -> Void)?

    init(
        remoteHost: any MacRemoteHostManaging,
        kinds: [MacExtensionItem.Kind] = MacExtensionItem.Kind.allCases,
        showsPageHeader: Bool = true,
        navigationAction: (() -> Void)? = nil,
        navigation: MacExtensionsNavigationState = MacExtensionsNavigationState(),
        catalog: MacExtensionsCatalogLoader? = nil,
        activeWorkspaceURL: URL? = nil,
        store: MacApplicationPort = .shared
    ) {
        self.store = store
        _catalog = StateObject(wrappedValue: catalog ?? MacExtensionsCatalogLoader(
            local: { try await MacExtensionsService.shared.localExtensions(workspaceURL: $0, store: store) },
            host: {
                guard await remoteHost.isConfigured() else { return [] }
                return try await remoteHost.fetchExtensions()
            },
            removedSkills: { try MacBuiltInSkillRegistry.hasRemovedSkills(store: store) }
        ))
        self.activeWorkspaceURL = activeWorkspaceURL
        _workspaceURL = State(initialValue: activeWorkspaceURL ?? MacSecurityScopedBookmarkStore.shared.restoreWorkspace())
        visibleKinds = kinds
        self.showsPageHeader = showsPageHeader
        self.navigationAction = navigationAction
        _navigation = StateObject(wrappedValue: navigation)
    }

    var body: some View {
        Group {
            if let selectedItem {
                MacExtensionDetail(
                    item: selectedItem,
                    store: store,
                    navigation: navigation,
                    externalErrorMessage: $catalog.errorMessage,
                    onClose: { selectedID = nil },
                    onEnabledChange: { setEnabled($0, for: selectedItem) },
                    onRemove: { pendingRemoval = selectedItem },
                    onSaved: { refresh() }
                )
                .id(selectedItem.id)
            } else {
                catalogContent
            }
        }
        .toolbar(removing: .sidebarToggle)
        .task { await load(includeHost: sourceFilter != .thisMac) }
        .onChange(of: activeWorkspaceURL) { _, updatedURL in
            let resolved = updatedURL ?? MacSecurityScopedBookmarkStore.shared.restoreWorkspace()
            if workspaceURL != resolved {
                workspaceURL = resolved
                refresh()
            }
        }
        .onReceive(
            NotificationCenter.default.publisher(for: .macChromeBridgeStatusDidChange)
                .receive(on: RunLoop.main)
        ) { _ in
            chromeSnapshot = MacChromeMessagingService.shared.snapshot()
        }
        .onChange(of: sourceFilter) { _, source in
            Task { await load(includeHost: source != .thisMac) }
        }
        .confirmationDialog(
            macExtensionsText("mac.extensions.remove.title", "Remove extension?"),
            isPresented: Binding(
                get: { pendingRemoval != nil },
                set: { if !$0 { pendingRemoval = nil } }
            ),
            titleVisibility: .visible,
            presenting: pendingRemoval
        ) { item in
            Button(macExtensionsText("mac.extensions.action.cancel", "Cancel"), role: .cancel) {
                pendingRemoval = nil
            }
            Button(macExtensionsText("mac.extensions.action.remove", "Remove"), role: .destructive) {
                remove(item)
            }
        } message: { item in
            if item.id.hasPrefix("managed-mcp:") {
                Text(String(format: macExtensionsText("mac.extensions.remove_mcp.message", "Delete MCP server %1$@ from this Mac?"), item.title))
            } else if item.installedSkillID != nil {
                Text(String(format: macExtensionsText("mac.extensions.remove_skill.message", "Remove skill %1$@ from this Mac?"), item.title))
            } else {
                Text(String(format: macExtensionsText("mac.extensions.remove.message", "Remove %1$@ from this Mac? You can restore built-in Skills later."), item.title))
            }
        }
        .sheet(isPresented: $isChromeManagerPresented) {
            MacChromeExtensionManagerView()
                .frame(minWidth: 560, minHeight: 430)
        }
        .sheet(item: $mcpEditorMode) { mode in
            MacMCPServerEditorSheet(
                mode: mode,
                store: store,
                onSaved: {
                    mcpEditorMode = nil
                    refresh()
                },
                onCancel: { mcpEditorMode = nil }
            )
        }
        .sheet(isPresented: $isGitHubSkillInstallPresented) {
            MacGitHubSkillInstallSheet(
                store: store,
                onInstalled: {
                    refresh()
                },
                onClose: {
                    isGitHubSkillInstallPresented = false
                }
            )
        }
        .onDisappear {
            catalog.invalidate()
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: errorMessage)
    }

    private var catalogContent: some View {
        VStack(spacing: 0) {
            if showsPageHeader {
                MacPageHeader(
                    LocalizedStringKey(navigationTitle),
                    symbol: "shippingbox",
                    navigationAction: navigationAction
                ) {
                    EmptyView()
                } actions: {
                    if showsBrowserIntegration {
                        Button {
                            isChromeManagerPresented = true
                        } label: {
                            ZStack(alignment: .topTrailing) {
                                Image(systemName: "globe")
                                Circle()
                                    .fill(chromeSnapshot.isExtensionConnected ? MacDesignColor.success : MacDesignColor.warning)
                                    .frame(width: 7, height: 7)
                                    .offset(x: 4, y: -3)
                            }
                        }
                        .macToolbarIcon()
                        .help(chromeConnectionDescription)
                        .accessibilityLabel(macExtensionsText("mac.extensions.chrome.title", "Chrome Extension"))
                        .accessibilityValue(chromeConnectionDescription)
                    }
                    Button(action: refresh) {
                        Image(systemName: "arrow.clockwise")
                    }
                    .macToolbarIcon()
                    .disabled(isLoading)
                    .help(macExtensionsText("mac.extensions.action.refresh", "Refresh Extensions"))
                    .accessibilityLabel(macExtensionsText("mac.extensions.action.refresh", "Refresh Extensions"))
                }
            }

            if let errorMessage {
                MacInlineNotice(
                    title: macExtensionsText("mac.extensions.error.title", "Extensions Error"),
                    message: errorMessage,
                    kind: .failure,
                    dismiss: { self.errorMessage = nil }
                )
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.vertical, MacDesignTokens.Spacing.sm)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }

            if isLoading && items.isEmpty {
                MacLoadingState(
                    macExtensionsText("mac.extensions.loading", "Discovering extensions…")
                )
            } else {
                catalogToolbar
                Divider().opacity(0.55)
                MacExtensionGallery(
                    items: filteredItems,
                    emptyDescription: emptyDescription,
                    onSelect: { selectedID = $0.id },
                    onEnabledChange: { item, enabled in
                        setEnabled(enabled, for: item)
                    },
                    onRemove: { pendingRemoval = $0 },
                    onEditMCP: { openMCPEditor(for: $0) }
                )
            }
        }
        .background(MacPageBackground())
    }

    @ViewBuilder
    private var localCatalogActions: some View {
        if sourceFilter != .connectedHost {
            scopeMenu
            if visibleKinds.contains(.skill) {
                installGitHubSkillButton
            }
            if visibleKinds.contains(.mcp) {
                addMCPButton
            }
        }
    }

    private var catalogToolbar: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) {
                sourcePicker
                localCatalogActions
                if !showsPageHeader {
                    toolbarRefreshButton
                }
                Spacer(minLength: 8)
                searchField.frame(width: 248)
            }

            VStack(spacing: 10) {
                HStack(spacing: 10) {
                    sourcePicker
                    Spacer(minLength: 6)
                    localCatalogActions
                    if !showsPageHeader {
                        toolbarRefreshButton
                    }
                }
                searchField.frame(maxWidth: .infinity)
            }
        }
        .padding(.horizontal, MacDesignTokens.Spacing.xl)
        .padding(.vertical, MacDesignTokens.Spacing.md)
        .background {
            Rectangle()
                .fill(reduceTransparency ? AnyShapeStyle(MacDesignColor.chrome) : AnyShapeStyle(.ultraThinMaterial))
                .overlay(MacDesignColor.chrome.opacity(0.72))
        }
    }

    @ViewBuilder
    private var scopeMenu: some View {
        Menu {
            Button {
                Task {
                    if let selected = await MacSecurityScopedBookmarkStore.shared.chooseWorkspace() {
                        workspaceURL = selected
                        refresh()
                    }
                }
            } label: {
                Label(
                    macExtensionsText("mac.extensions.action.choose_workspace", "Choose Workspace"),
                    systemImage: "folder.badge.plus"
                )
            }
            if hasRemovedBuiltInSkills {
                Divider()
                Button {
                    let store = self.store
                    Task {
                        do {
                            try await Task.detached(priority: .userInitiated) {
                                try MacBuiltInSkillRegistry.restoreBuiltInSkills(store: store)
                            }.value
                            refresh()
                        } catch {
                            errorMessage = error.localizedDescription
                        }
                    }
                } label: {
                    Label(
                        macExtensionsText("mac.extensions.action.reset", "Reset"),
                        systemImage: "arrow.uturn.backward.circle"
                    )
                }
            }
        } label: {
            Label(
                workspaceURL?.lastPathComponent
                    ?? macExtensionsText("mac.extensions.action.choose_workspace", "Choose Workspace"),
                systemImage: "folder"
            )
            .font(.system(size: 12, weight: .medium))
            .lineLimit(1)
        }
        .menuStyle(MacPillMenuStyle(height: 28))
        .foregroundStyle(workspaceURL == nil ? Color.secondary : MacDesignColor.brand)
        .help(macExtensionsText("mac.extensions.action.choose_workspace", "Choose Workspace"))
        .accessibilityLabel(macExtensionsText("mac.extensions.action.choose_workspace", "Choose Workspace"))
    }

    private var installGitHubSkillButton: some View {
        Button {
            isGitHubSkillInstallPresented = true
        } label: {
            Label(
                macExtensionsText("mac.extensions.action.install_github_skill", "Install from GitHub…"),
                systemImage: "arrow.down.circle"
            )
            .font(.system(size: 12, weight: .medium))
        }
        .buttonStyle(MacActionButtonStyle())
        .controlSize(.small)
        .disabled(isLoading)
        .accessibilityIdentifier("mac.extensions.action.install_github_skill")
    }

    private var addMCPButton: some View {
        Button {
            mcpEditorMode = .add
        } label: {
            Label(
                macExtensionsText("mac.extensions.action.add_mcp", "Add MCP"),
                systemImage: "plus"
            )
            .font(.system(size: 12, weight: .medium))
        }
        .buttonStyle(MacActionButtonStyle())
        .controlSize(.small)
        .disabled(isLoading)
        .accessibilityIdentifier("mac.extensions.action.add_mcp")
    }

    private var toolbarRefreshButton: some View {
        Button(action: refresh) {
            Image(systemName: "arrow.clockwise")
        }
        .buttonStyle(.borderless)
        .disabled(isLoading)
        .help(macExtensionsText("mac.extensions.action.refresh", "Refresh Extensions"))
        .accessibilityLabel(macExtensionsText("mac.extensions.action.refresh", "Refresh Extensions"))
    }

    private var sourcePicker: some View {
        ViewThatFits(in: .horizontal) {
            Picker(macExtensionsText("mac.extensions.source.label", "Source"), selection: $navigation.sourceFilter) {
                ForEach(SourceFilter.allCases) { filter in
                    Text(filter.title).tag(filter)
                }
            }
            .labelsHidden()
            .pickerStyle(.segmented)
            .frame(width: 228)

            Picker(macExtensionsText("mac.extensions.source.label", "Source"), selection: $navigation.sourceFilter) {
                ForEach(SourceFilter.allCases) { filter in
                    Text(filter.title).tag(filter)
                }
            }
            .labelsHidden()
            .pickerStyle(.menu)
        }
    }

    private var searchField: some View {
        HStack(spacing: 7) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 11, weight: .medium))
                .foregroundStyle(.secondary)
            TextField(macExtensionsText("mac.extensions.search", "Search Skills and MCP"), text: $navigation.query)
                .textFieldStyle(.plain)
                .font(.system(size: 13))
            if !query.isEmpty {
                Button {
                    query = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 22))
                .accessibilityLabel(macExtensionsText("mac.extensions.search.clear", "Clear search"))
            }
        }
        .padding(.leading, 12)
        .padding(.trailing, query.isEmpty ? 12 : 4)
        .frame(height: 36)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 10))
    }

    private var chromeConnectionDescription: String {
        if chromeSnapshot.isExtensionConnected {
            return macExtensionsText("mac.extensions.chrome.connected", "Connected to Chrome")
        }
        if !chromeSnapshot.isExtensionPrepared {
            return macExtensionsText("mac.extensions.chrome.unavailable", "Extension files are unavailable")
        }
        return macExtensionsText("mac.extensions.chrome.ready", "Ready to connect")
    }

    private var filteredItems: [MacExtensionItem] {
        let normalized = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return catalogItems.filter { item in
            let sourceMatches: Bool
            switch sourceFilter {
            case .all: sourceMatches = true
            case .thisMac: sourceMatches = item.source != .connectedHost
            case .connectedHost: sourceMatches = item.source == .connectedHost
            }
            guard sourceMatches else { return false }
            return normalized.isEmpty
                || item.title.localizedCaseInsensitiveContains(normalized)
                || item.detail.localizedCaseInsensitiveContains(normalized)
        }
    }

    private var catalogItems: [MacExtensionItem] {
        items.filter { visibleKinds.contains($0.kind) }
    }

    private var navigationTitle: String {
        Set(visibleKinds) == Set([.skill, .mcp])
            ? macExtensionsText("mac.extensions.title.skills_mcp", "Skills and MCP")
            : macExtensionsText("mac.extensions.title.all", "Extensions")
    }

    private var showsBrowserIntegration: Bool {
        Set(visibleKinds) != Set([.skill, .mcp])
    }

    private var selectedItem: MacExtensionItem? {
        guard let selectedID else { return nil }
        return items.first { $0.id == selectedID }
    }

    private var emptyDescription: String {
        if sourceFilter == .connectedHost {
            return macExtensionsText("mac.extensions.empty.host", "Configure Connected Host, then refresh to load its managed extensions.")
        }
        return macExtensionsText("mac.extensions.empty.local", "Built-in Skills and extensions from the selected workspace appear here.")
    }

    private func refresh() {
        Task { await load(includeHost: sourceFilter != .thisMac) }
    }

    private func load(includeHost: Bool) async {
        await catalog.load(includeHost: includeHost, workspaceURL: workspaceURL)
        guard !Task.isCancelled, !catalog.isLoading, catalog.errorMessage == nil else { return }
        if let selectedID, !filteredItems.contains(where: { $0.id == selectedID }) {
            self.selectedID = nil
        }
    }

    @ViewBuilder
    private func contextMenu(for item: MacExtensionItem) -> some View {
        if item.source == .builtIn {
            Text(macExtensionsText("mac.extensions.context.included", "Included with Nola"))
            Toggle(
                macExtensionsText("mac.extensions.metric.enabled", "Enabled"),
                isOn: Binding(
                    get: { item.isEnabled },
                    set: { setEnabled($0, for: item) }
                )
            )
            Divider()
            Button(macExtensionsText("mac.extensions.action.remove", "Remove"), role: .destructive) {
                pendingRemoval = item
            }
        } else if item.installedSkillID != nil {
            Toggle(macExtensionsText("mac.extensions.metric.enabled", "Enabled"), isOn: Binding(
                get: { item.isEnabled }, set: { setEnabled($0, for: item) }
            ))
            Button(macExtensionsText("mac.extensions.action.remove", "Remove"), role: .destructive) {
                pendingRemoval = item
            }
        } else if item.id.hasPrefix("managed-mcp:") {
            Toggle(
                macExtensionsText("mac.extensions.metric.enabled", "Enabled"),
                isOn: Binding(
                    get: { item.isEnabled },
                    set: { setEnabled($0, for: item) }
                )
            )
            Button(macExtensionsText("mac.extensions.action.edit_mcp", "Edit MCP Server")) {
                openMCPEditor(for: item)
            }
            Divider()
            Button(macExtensionsText("mac.extensions.action.remove", "Remove"), role: .destructive) {
                pendingRemoval = item
            }
        } else if let path = item.path {
            let url = URL(fileURLWithPath: path)
            if item.kind == .skill || item.kind == .mcp {
                Toggle(
                    macExtensionsText("mac.extensions.metric.enabled", "Enabled"),
                    isOn: Binding(
                        get: { item.isEnabled },
                        set: { setEnabled($0, for: item) }
                    )
                )
                Divider()
            }
            Button(macExtensionsText("mac.extensions.action.open", "Open")) {
                NSWorkspace.shared.open(url, configuration: .init()) { _, error in
                    if let error { Task { @MainActor in errorMessage = error.localizedDescription } }
                }
            }
            Button(macExtensionsText("mac.extensions.action.reveal", "Reveal in Finder")) { NSWorkspace.shared.activateFileViewerSelecting([url]) }
            Divider()
            Button(macExtensionsText("mac.extensions.action.copy_path", "Copy Path")) {
                NSPasteboard.general.clearContents()
                if !NSPasteboard.general.setString(path, forType: .string) {
                    errorMessage = String(localized: "Nola could not update the clipboard.")
                }
            }
        } else {
            Text(macExtensionsText("mac.extensions.context.managed_host", "Managed by Connected Host"))
        }
    }

    private func setEnabled(_ enabled: Bool, for item: MacExtensionItem) {
        let store = self.store
        Task {
            do {
                let mutated = try await Task.detached(priority: .userInitiated) { () -> Bool in
                    if let id = MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id) {
                        try MacBuiltInSkillRegistry.setEnabled(enabled, for: id, store: store)
                        return true
                    } else if let id = item.installedSkillID {
                        guard let editor = try store.skillEditor(id), editor.record.gitHubSourceURL != nil else {
                            throw MacExtensionsServiceError.contentUnavailable
                        }
                        _ = try store.setSkillEnabled(
                            editor,
                            enabled: enabled,
                            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
                        )
                        return true
                    } else if item.kind == .skill, item.source != .connectedHost {
                        try MacLocalSkillActivationStore.setEnabled(enabled, itemID: item.id, store: store)
                        return true
                    } else if item.kind == .mcp, item.source != .connectedHost {
                        try MacLocalMCPActivationStore.setEnabled(enabled, itemID: item.id, store: store)
                        return true
                    }
                    return false
                }.value
                if mutated {
                    refresh()
                }
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func openMCPEditor(for item: MacExtensionItem) {
        Task {
            do {
                let draft = try await MacExtensionsService.shared.managedMCPDraft(forItemID: item.id, store: store)
                    ?? MacManagedMCPServerDraft(displayName: item.title)
                mcpEditorMode = .edit(item: item, draft: draft)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func remove(_ item: MacExtensionItem) {
        pendingRemoval = nil
        let store = self.store
        if let id = item.installedSkillID {
            Task {
                do {
                    try await Task.detached(priority: .userInitiated) {
                        guard let editor = try store.skillEditor(id), editor.record.gitHubSourceURL != nil else {
                            throw MacExtensionsServiceError.contentUnavailable
                        }
                        _ = try store.deleteUserSkill(
                            editor,
                            deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
                        )
                    }.value
                    if selectedID == item.id { selectedID = nil }
                    refresh()
                } catch { errorMessage = error.localizedDescription }
            }
            return
        }
        if item.id.hasPrefix("managed-mcp:") {
            Task {
                do {
                    _ = try await MacExtensionsService.shared.deleteManagedMCPServer(itemID: item.id, store: store)
                    if selectedID == item.id { selectedID = nil }
                    refresh()
                } catch {
                    errorMessage = error.localizedDescription
                }
            }
            return
        }
        guard let id = MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id) else { return }
        Task {
            do {
                try await Task.detached(priority: .userInitiated) {
                    try MacBuiltInSkillRegistry.remove(id, store: store)
                }.value
                if selectedID == item.id { selectedID = nil }
                refresh()
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

struct MacExtensionCatalogSection: Identifiable, Equatable {
    let kind: MacExtensionItem.Kind
    let functionalCategory: MacSkillFunctionalCategory?
    let items: [MacExtensionItem]

    var id: String { functionalCategory?.rawValue ?? kind.rawValue }
    var title: String { functionalCategory?.localizedTitle ?? kind.title }
    var symbol: String { functionalCategory?.symbol ?? kind.symbol }
}

enum MacExtensionCatalog {
    static func sections(for items: [MacExtensionItem]) -> [MacExtensionCatalogSection] {
        var sections = MacSkillFunctionalCategory.allCases.compactMap { category in
            let matching = sorted(items.filter { item in
                guard item.kind == .skill else { return false }
                guard let skillID = MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id) else {
                    return category == .custom
                }
                return skillID.functionalCategory == category
            })
            return matching.isEmpty ? nil : MacExtensionCatalogSection(
                kind: .skill,
                functionalCategory: category,
                items: matching
            )
        }
        sections.append(contentsOf: MacExtensionItem.Kind.allCases.compactMap { kind in
            guard kind != .skill else { return nil }
            let matching = sorted(items.filter { $0.kind == kind })
            return matching.isEmpty ? nil : MacExtensionCatalogSection(
                kind: kind,
                functionalCategory: nil,
                items: matching
            )
        })
        return sections
    }

    private static func sorted(_ items: [MacExtensionItem]) -> [MacExtensionItem] {
        items.sorted { lhs, rhs in
            if lhs.source != rhs.source {
                if lhs.source == .builtIn { return true }
                if rhs.source == .builtIn { return false }
                return lhs.source.rawValue < rhs.source.rawValue
            }
            return lhs.title.localizedCaseInsensitiveCompare(rhs.title) == .orderedAscending
        }
    }
}

struct MacExtensionGallery: View {
    let items: [MacExtensionItem]
    let emptyDescription: String
    let onSelect: (MacExtensionItem) -> Void
    let onEnabledChange: (MacExtensionItem, Bool) -> Void
    let onRemove: (MacExtensionItem) -> Void
    var onEditMCP: ((MacExtensionItem) -> Void)? = nil

    private var sections: [MacExtensionCatalogSection] {
        MacExtensionCatalog.sections(for: items)
    }

    var body: some View {
        if sections.isEmpty {
            MacEmptyState(
                LocalizedStringKey(macExtensionsText("mac.extensions.empty.title", "No Extensions")),
                description: LocalizedStringKey(emptyDescription),
                symbol: "shippingbox"
            ) {}
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 32) {
                    ForEach(sections) { section in
                        VStack(alignment: .leading, spacing: 14) {
                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                Image(systemName: section.symbol)
                                    .font(.system(size: 13, weight: .semibold))
                                    .foregroundStyle(MacDesignColor.brand)
                                    .accessibilityHidden(true)
                                Text(section.title)
                                    .font(.system(size: 16, weight: .semibold))
                                Text("\(section.items.count)")
                                    .font(.system(size: 11, weight: .medium, design: .rounded))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 7)
                                    .frame(height: 20)
                                    .background(
                                        Color.primary.opacity(0.045),
                                        in: Capsule(style: .continuous)
                                    )
                            }

                            LazyVGrid(
                                columns: [GridItem(.adaptive(minimum: 300, maximum: 420), spacing: 14)],
                                alignment: .leading,
                                spacing: 14
                            ) {
                                ForEach(section.items) { item in
                                    MacExtensionGalleryCard(
                                        item: item,
                                        onEnabledChange: (item.source != .connectedHost && (item.kind == .skill || item.kind == .mcp))
                                            ? { onEnabledChange(item, $0) }
                                            : nil,
                                        action: { onSelect(item) }
                                    )
                                    .contextMenu {
                                        if item.source == .builtIn || item.installedSkillID != nil {
                                            Button {
                                                onEnabledChange(item, !item.isEnabled)
                                            } label: {
                                                Label(
                                                    item.isEnabled
                                                        ? macExtensionsText("mac.extensions.action.disable", "Disable")
                                                        : macExtensionsText("mac.extensions.action.enable", "Enable"),
                                                    systemImage: item.isEnabled ? "pause.circle" : "play.circle"
                                                )
                                            }
                                            Divider()
                                            Button(role: .destructive) {
                                                onRemove(item)
                                            } label: {
                                                Label(macExtensionsText("mac.extensions.action.remove", "Remove"), systemImage: "trash")
                                            }
                                        } else if item.id.hasPrefix("managed-mcp:") {
                                            Button {
                                                onEnabledChange(item, !item.isEnabled)
                                            } label: {
                                                Label(
                                                    item.isEnabled
                                                        ? macExtensionsText("mac.extensions.action.disable", "Disable")
                                                        : macExtensionsText("mac.extensions.action.enable", "Enable"),
                                                    systemImage: item.isEnabled ? "pause.circle" : "play.circle"
                                                )
                                            }
                                            if let onEditMCP {
                                                Button {
                                                    onEditMCP(item)
                                                } label: {
                                                    Label(macExtensionsText("mac.extensions.action.edit_mcp", "Edit MCP Server"), systemImage: "slider.horizontal.3")
                                                }
                                            }
                                            Divider()
                                            Button(role: .destructive) {
                                                onRemove(item)
                                            } label: {
                                                Label(macExtensionsText("mac.extensions.action.remove", "Remove"), systemImage: "trash")
                                            }
                                        } else if let path = item.path {
                                            let url = URL(fileURLWithPath: path)
                                            if item.kind == .skill || item.kind == .mcp {
                                                Button {
                                                    onEnabledChange(item, !item.isEnabled)
                                                } label: {
                                                    Label(
                                                        item.isEnabled
                                                            ? macExtensionsText("mac.extensions.action.disable", "Disable")
                                                            : macExtensionsText("mac.extensions.action.enable", "Enable"),
                                                        systemImage: item.isEnabled ? "pause.circle" : "play.circle"
                                                    )
                                                }
                                                Divider()
                                            }
                                            Button {
                                                NSWorkspace.shared.open(url)
                                            } label: {
                                                Label(macExtensionsText("mac.extensions.action.open", "Open"), systemImage: "arrow.up.forward.app")
                                            }
                                            Button {
                                                NSWorkspace.shared.activateFileViewerSelecting([url])
                                            } label: {
                                                Label(macExtensionsText("mac.extensions.action.reveal", "Reveal in Finder"), systemImage: "folder")
                                            }
                                            Button {
                                                NSPasteboard.general.clearContents()
                                                NSPasteboard.general.setString(path, forType: .string)
                                            } label: {
                                                Label(macExtensionsText("mac.extensions.action.copy_path", "Copy Path"), systemImage: "doc.on.doc")
                                            }
                                        } else {
                                            Text(macExtensionsText("mac.extensions.context.managed_host", "Managed by Connected Host"))
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                .padding(MacDesignTokens.Spacing.xxl)
                .frame(maxWidth: MacDesignTokens.Layout.contentWidth)
                .frame(maxWidth: .infinity)
            }
        }
    }

}

private struct MacExtensionGalleryCard: View {
    let item: MacExtensionItem
    let onEnabledChange: ((Bool) -> Void)?
    let action: () -> Void
    @State private var isHovering = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        ZStack(alignment: .bottomTrailing) {
            Button(action: action) {
                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .top, spacing: 12) {
                        Image(systemName: cardSymbol)
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(cardTint)
                            .frame(width: 40, height: 40)
                            .background(
                                MacDesignColor.surfaceRaised,
                                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                            )
                        VStack(alignment: .leading, spacing: 4) {
                            Text(item.title)
                                .font(.system(size: 15, weight: .semibold))
                                .foregroundStyle(.primary)
                                .lineLimit(2)
                            Text(categoryTitle)
                                .font(.system(size: 12, weight: .medium))
                                .foregroundStyle(cardTint)
                                .lineLimit(1)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    Text(item.detail.isEmpty ? item.kind.title : item.detail)
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                        .frame(maxWidth: .infinity, alignment: .topLeading)

                    if let summary = item.mcpSummary {
                        Text(macMCPSummaryText(summary))
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(summary.state == .connected ? MacDesignColor.success : Color.secondary)
                            .lineLimit(2)
                    }

                    HStack {
                        Label(item.source.title, systemImage: sourceSymbol)
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(.secondary)
                        Spacer(minLength: 8)
                        if onEnabledChange == nil {
                            MacStatusBadge(
                                title: item.isEnabled
                                    ? macExtensionsText("mac.extensions.status.enabled", "Enabled")
                                    : macExtensionsText("mac.extensions.status.disabled", "Disabled"),
                                tint: item.isEnabled ? MacDesignColor.success : Color.secondary,
                                symbol: item.isEnabled ? "checkmark" : "power"
                            )
                        } else {
                            Color.clear.frame(width: 48, height: 1)
                        }
                    }
                    .frame(minHeight: 28)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("\(item.title), \(item.source.title)")
            .accessibilityHint(macExtensionsText("mac.extensions.action.open_details", "Open details"))
            .accessibilityIdentifier("mac.extensions.details.\(item.id)")
            if let onEnabledChange {
                Toggle(
                    macExtensionsText("mac.extensions.metric.enabled", "Enabled"),
                    isOn: Binding(
                        get: { item.isEnabled },
                        set: onEnabledChange
                    )
                )
                .toggleStyle(.macSwitchControl)
                .accessibilityLabel(item.title)
                .accessibilityIdentifier("mac.extensions.toggle.\(item.id)")
                .padding(.trailing, 16)
                .padding(.bottom, 14)
            }
        }
        .frame(maxWidth: .infinity, alignment: .topLeading)
        .background(
            isHovering ? MacDesignColor.surfaceRaised : MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(
                    isHovering ? MacDesignColor.brand.opacity(0.38) : MacDesignColor.glassRim,
                    lineWidth: 1
                )
        }
        .contentShape(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .onHover { hovering in
            withAnimation(reduceMotion ? nil : .easeOut(duration: 0.16)) {
                isHovering = hovering
            }
        }

    }

    private var skillCategory: MacSkillFunctionalCategory? {
        MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id)?.functionalCategory
    }

    private var cardSymbol: String {
        skillCategory?.symbol ?? item.kind.symbol
    }

    private var categoryTitle: String {
        skillCategory?.localizedTitle ?? item.kind.title
    }

    private var cardTint: Color {
        if item.source == .connectedHost { return .orange }
        switch skillCategory {
        case .documents: return .blue
        case .dataAnalysis: return .green
        case .designPresentations: return .pink
        case .communication: return .cyan
        case .planningAutomation: return .orange
        case .knowledgeResearch: return .indigo
        case .workspace: return .teal
        case .custom, .none: return MacDesignColor.brand
        }
    }

    private var sourceSymbol: String {
        switch item.source {
        case .builtIn: return "shippingbox.fill"
        case .workspace: return "folder"
        case .global: return "desktopcomputer"
        case .connectedHost: return "network"
        }
    }
}

private struct MacChromeExtensionManagerView: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    @State private var snapshot = MacChromeMessagingService.shared.snapshot()
    @State private var errorMessage: String?
    @State private var checkMessage: String?
    @State private var isPerformingAction = false
    private let playwright = MacPlaywrightRuntimeService.shared.snapshot()

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "network")
                    .font(.system(size: 18, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                    .frame(width: 42, height: 42)
                    .background(
                        Color.accentColor.opacity(0.10),
                        in: RoundedRectangle(cornerRadius: 12)
                    )
                VStack(alignment: .leading, spacing: 3) {
                    Text(macExtensionsText("mac.extensions.chrome.title", "Chrome Extension"))
                        .font(.system(size: 18, weight: .semibold))
                    Text(macExtensionsText("mac.extensions.chrome.subtitle", "Chrome connects directly to Nola for Mac."))
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button(macExtensionsText("mac.extensions.action.done", "Done")) { dismiss() }
                    .keyboardShortcut(.defaultAction)
            }
            .padding(22)

            Divider()

            if let errorMessage {
                MacInlineNotice(
                    title: macExtensionsText("mac.extensions.error.title", "Extensions Error"),
                    message: errorMessage,
                    kind: .failure,
                    dismiss: { self.errorMessage = nil }
                )
                .padding(.horizontal, 22)
                .padding(.top, 14)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }

            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    HStack(spacing: 14) {
                        ZStack {
                            Circle().fill(MacDesignColor.info.opacity(0.12))
                            Image(systemName: "safari")
                                .font(.system(size: 17, weight: .semibold))
                                .foregroundStyle(MacDesignColor.info)
                        }
                        .frame(width: 44, height: 44)
                        VStack(alignment: .leading, spacing: 4) {
                            Text(macExtensionsText("mac.extensions.browser.managed.title", "Nola Managed Browser"))
                                .font(.system(size: 14, weight: .semibold))
                            Text(playwright.isAvailable
                                 ? macExtensionsText("mac.extensions.browser.managed.ready", "Playwright is built in. Nola opens an isolated Chrome session when a browser task needs it.")
                                 : macExtensionsText("mac.extensions.browser.managed.unavailable", "The Playwright runtime is missing from this build."))
                                .font(.system(size: 11.5))
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer()
                        Label(
                            playwright.isAvailable
                                ? macExtensionsText("mac.extensions.browser.managed.available", "Available")
                                : macExtensionsText("mac.extensions.browser.managed.missing", "Missing"),
                            systemImage: playwright.isAvailable ? "checkmark.circle.fill" : "exclamationmark.triangle.fill"
                        )
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(playwright.isAvailable ? MacDesignColor.success : MacDesignColor.warning)
                    }
                    .padding(16)
                    .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                            .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                    )

                    HStack(alignment: .firstTextBaseline, spacing: 9) {
                        Image(systemName: "arrow.triangle.branch")
                            .foregroundStyle(.secondary)
                        Text(macExtensionsText("mac.extensions.browser.paths", "Use the managed browser for reliable automation. Use the Chrome extension when Nola must work with your current tabs or signed-in Chrome session."))
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.horizontal, 4)

                    Divider()

                    HStack(spacing: 14) {
                        ZStack {
                            Circle().fill(phaseColor.opacity(0.12))
                            Image(systemName: phaseSymbol)
                                .font(.system(size: 17, weight: .semibold))
                                .foregroundStyle(phaseColor)
                        }
                        .frame(width: 44, height: 44)

                        VStack(alignment: .leading, spacing: 4) {
                            Text(phaseTitle)
                                .font(.system(size: 14, weight: .semibold))
                            Text(phaseDetail)
                                .font(.system(size: 11.5))
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 20)
                        Button(action: performPrimaryAction) {
                            HStack(spacing: 7) {
                                if isPerformingAction {
                                    ProgressView().controlSize(.small)
                                }
                                Text(primaryActionTitle)
                            }
                            .frame(minWidth: 112)
                        }
                        .buttonStyle(.nolaProminent)
                        .disabled(isPerformingAction)
                    }
                    .padding(16)
                    .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                    .overlay(
                        RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                            .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                    )

                    HStack(spacing: 0) {
                        connectionStage(
                            title: macExtensionsText("mac.extensions.chrome.mac_service", "Mac Service"),
                            isComplete: snapshot.isServiceRunning
                        )
                        stageConnector(isComplete: snapshot.isServiceRunning)
                        connectionStage(
                            title: macExtensionsText("mac.extensions.chrome.native_connector", "Native Connector"),
                            isComplete: snapshot.isNativeHostInstalled && snapshot.isExtensionPrepared
                        )
                        stageConnector(isComplete: snapshot.isExtensionConnected)
                        connectionStage(
                            title: macExtensionsText("mac.extensions.chrome.browser", "Chrome"),
                            isComplete: snapshot.isExtensionConnected
                        )
                    }
                    .padding(.horizontal, 8)

                    if !snapshot.isExtensionConnected {
                        VStack(alignment: .leading, spacing: 10) {
                        Text(macExtensionsText("mac.extensions.chrome.connect", "Connect Chrome"))
                            .font(.system(size: 13, weight: .semibold))
                        instruction(
                            number: 1,
                            text: macExtensionsText("mac.extensions.chrome.step.open", "Open Chrome Extensions and enable Developer mode.")
                        )
                        instruction(
                            number: 2,
                            text: macExtensionsText("mac.extensions.chrome.step.load", "Choose Load unpacked and select Nola's extension folder.")
                        )
                        instruction(
                            number: 3,
                            text: macExtensionsText("mac.extensions.chrome.step.keep_running", "Keep Nola for Mac running while using browser tools.")
                        )
                        }
                        .padding(16)
                        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                        )
                    } else if !snapshot.capabilities.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(macExtensionsText("mac.extensions.chrome.available_actions", "Available actions"))
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(.secondary)
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 6) {
                                    ForEach(snapshot.capabilities, id: \.self) { capability in
                                        Text(capability.replacingOccurrences(of: "_", with: " "))
                                            .font(.system(size: 9.5, weight: .medium))
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 5)
                                            .background(MacDesignColor.success.opacity(0.08), in: Capsule())
                                    }
                                }
                            }
                        }
                    }

                    DisclosureGroup(macExtensionsText("mac.extensions.chrome.advanced", "Setup and diagnostics")) {
                        HStack(spacing: 10) {
                        Button {
                            if !MacChromeMessagingService.shared.openChromeExtensions() {
                                errorMessage = macExtensionsText("mac.extensions.chrome.chrome_missing", "Google Chrome is not installed.")
                            }
                        } label: {
                            Label(macExtensionsText("mac.extensions.chrome.open_extensions", "Open Chrome Extensions"), systemImage: "arrow.up.forward.app")
                        }
                        .buttonStyle(.nolaProminent)

                        Button {
                            MacChromeMessagingService.shared.revealExtension()
                        } label: {
                            Label(macExtensionsText("mac.extensions.chrome.show_folder", "Show Extension Folder"), systemImage: "folder")
                        }
                        .buttonStyle(MacActionButtonStyle())

                        Spacer()

                        Button {
                            do {
                                try MacChromeMessagingService.shared.reinstall()
                                refresh()
                            } catch {
                                errorMessage = error.localizedDescription
                            }
                        } label: {
                            Label(macExtensionsText("mac.extensions.chrome.repair", "Repair"), systemImage: "wrench.and.screwdriver")
                        }
                        .buttonStyle(.borderless)
                        }
                        .padding(.top, 10)
                    }
                    .disclosureGroupStyle(MacRowDisclosureStyle())
                    .font(.system(size: 11.5, weight: .medium))

                    if let checkMessage {
                        Label(checkMessage, systemImage: snapshot.isExtensionConnected ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                            .font(.system(size: 10.5))
                            .foregroundStyle(snapshot.isExtensionConnected ? MacDesignColor.success : MacDesignColor.warning)
                            .transition(.opacity.combined(with: .move(edge: .top)))
                    }

                    if let lastSeen = snapshot.lastSeen {
                        Text(String(
                            format: macExtensionsText("mac.extensions.chrome.last_connected", "Last connected %@"),
                            lastSeen.formatted(date: .abbreviated, time: .standard)
                        ))
                            .font(.system(size: 10.5))
                            .foregroundStyle(.tertiary)
                    }
                }
                .padding(22)
            }
        }
        .background(MacPageBackground())
        .onReceive(
            NotificationCenter.default.publisher(for: .macChromeBridgeStatusDidChange)
                .receive(on: RunLoop.main)
        ) { _ in
            refresh()
        }
        .task { refresh() }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: errorMessage)
    }

    private var phaseTitle: String {
        switch snapshot.phase {
        case .connected: macExtensionsText("mac.extensions.chrome.phase.connected", "Chrome is ready")
        case .waitingForChrome: macExtensionsText("mac.extensions.chrome.phase.waiting", "Waiting for Chrome")
        case .installationRequired: macExtensionsText("mac.extensions.chrome.phase.install", "Connection setup required")
        case .serviceStopped: macExtensionsText("mac.extensions.chrome.phase.stopped", "Browser service is stopped")
        case .chromeUnavailable: macExtensionsText("mac.extensions.chrome.phase.unavailable", "Chrome is unavailable")
        case .failed: macExtensionsText("mac.extensions.chrome.phase.failed", "Browser connection needs attention")
        }
    }

    private var phaseDetail: String {
        if let error = snapshot.errorMessage, !error.isEmpty { return error }
        switch snapshot.phase {
        case .connected: return macExtensionsText("mac.extensions.chrome.detail.connected", "Nola can inspect and operate your active Chrome tabs.")
        case .waitingForChrome: return macExtensionsText("mac.extensions.chrome.detail.waiting", "Open Chrome and enable the Nola extension to finish connecting.")
        case .installationRequired: return macExtensionsText("mac.extensions.chrome.detail.install", "Install the local connector before enabling the extension in Chrome.")
        case .serviceStopped: return macExtensionsText("mac.extensions.chrome.detail.stopped", "Start the local browser service. It only listens on this Mac.")
        case .chromeUnavailable: return macExtensionsText("mac.extensions.chrome.detail.unavailable", "Install Google Chrome before configuring browser control.")
        case .failed: return macExtensionsText("mac.extensions.chrome.detail.failed", "Repair the connection and run the test again.")
        }
    }

    private var phaseColor: Color {
        switch snapshot.phase {
        case .connected: .green
        case .waitingForChrome, .installationRequired, .serviceStopped: .orange
        case .chromeUnavailable, .failed: .red
        }
    }

    private var phaseSymbol: String {
        switch snapshot.phase {
        case .connected: "checkmark.circle.fill"
        case .waitingForChrome: "network"
        case .installationRequired: "puzzlepiece.extension"
        case .serviceStopped: "power"
        case .chromeUnavailable: "exclamationmark.triangle.fill"
        case .failed: "wrench.and.screwdriver.fill"
        }
    }

    private var primaryActionTitle: String {
        switch snapshot.phase {
        case .connected: macExtensionsText("mac.extensions.chrome.test", "Test connection")
        case .waitingForChrome: macExtensionsText("mac.extensions.chrome.open_extensions", "Open Chrome Extensions")
        case .chromeUnavailable: macExtensionsText("mac.extensions.chrome.open_download", "Open Chrome website")
        default: macExtensionsText("mac.extensions.chrome.start", "Set up connection")
        }
    }

    private func connectionStage(title: String, isComplete: Bool) -> some View {
        VStack(spacing: 6) {
            Image(systemName: isComplete ? "checkmark.circle.fill" : "circle")
                .foregroundStyle(isComplete ? MacDesignColor.success : Color.secondary.opacity(0.55))
            Text(title)
                .font(.system(size: 9.5, weight: .medium))
                .foregroundStyle(isComplete ? .primary : .secondary)
        }
        .frame(width: 112)
    }

    private func stageConnector(isComplete: Bool) -> some View {
        Rectangle()
            .fill(isComplete ? MacDesignColor.success.opacity(0.5) : Color.secondary.opacity(0.18))
            .frame(height: 1)
            .frame(maxWidth: .infinity)
            .offset(y: -9)
    }

    private func performPrimaryAction() {
        guard !isPerformingAction else { return }
        switch snapshot.phase {
        case .chromeUnavailable:
            NSWorkspace.shared.open(URL(string: "https://www.google.com/chrome/")!)
        case .connected:
            isPerformingAction = true
            Task {
                let result = await Task.detached {
                    MacChromeMessagingService.shared.checkConnection()
                }.value
                checkMessage = result.message
                isPerformingAction = false
                refresh()
            }
        case .waitingForChrome, .installationRequired, .serviceStopped, .failed:
            isPerformingAction = true
            Task {
                let outcome = await Task.detached { () -> Result<String, Error> in
                    do {
                        return .success(try MacChromeMessagingService.shared.beginExtensionInstallation())
                    } catch {
                        return .failure(error)
                    }
                }.value
                switch outcome {
                case .success(let path):
                    checkMessage = String(
                        format: macExtensionsText(
                            "mac.extensions.chrome.setup_opened",
                            "Chrome Extensions is open. Turn on Developer mode, choose Load unpacked, and select %@. The path is already copied."
                        ),
                        path
                    )
                case .failure(let error):
                    errorMessage = error.localizedDescription
                }
                isPerformingAction = false
                refresh()
            }
        }
    }

    private func instruction(number: Int, text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 9) {
            Text(String(number))
                .font(.system(size: 9.5, weight: .bold, design: .rounded))
                .foregroundStyle(Color.accentColor)
                .frame(width: 20, height: 20)
                .background(Color.accentColor.opacity(0.10), in: Circle())
            Text(text)
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
        }
    }

    private func refresh() {
        snapshot = MacChromeMessagingService.shared.snapshot()
    }
}

private struct MacExtensionRow: View {
    let item: MacExtensionItem

    var body: some View {
        HStack(spacing: 9) {
            Image(systemName: item.kind.symbol)
                .foregroundStyle(item.source == .connectedHost ? MacDesignColor.warning : Color.accentColor)
                .frame(width: 17)
            VStack(alignment: .leading, spacing: 2) {
                Text(item.title)
                    .font(.system(size: 11.5, weight: .medium))
                    .lineLimit(1)
                Text(item.detail.isEmpty ? item.source.title : item.detail)
                    .font(.system(size: 9.5))
                    .foregroundStyle(.tertiary)
                    .lineLimit(1)
            }
            Spacer(minLength: 5)
            Circle()
                .fill(item.isEnabled ? MacDesignColor.success : Color.secondary.opacity(0.35))
                .frame(width: 6, height: 6)
        }
        .padding(.vertical, 2)
    }
}

private struct MacExtensionDetail: View {
    let item: MacExtensionItem
    let store: MacApplicationPort
    let navigation: MacExtensionsNavigationState
    @State private var expandedMCPSections: Set<String> = []
    @Binding var externalErrorMessage: String?
    let onClose: () -> Void
    let onEnabledChange: (Bool) -> Void
    let onRemove: () -> Void
    var onSaved: () -> Void = {}

    @State private var document: MacExtensionDocument?
    @State private var draft = ""
    @State private var savedContent = ""
    @State private var isLoading = false
    @State private var isSaving = false
    @State private var errorMessage: String?
    @State private var hasBuiltInOverride = false
    @StateObject private var exitState = MacExtensionEditorExitState()
    @State private var showsSavedConfirmation = false
    @State private var feedbackID = UUID()
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var hasUnsavedChanges: Bool {
        document?.isEditable == true && draft != savedContent
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Button(action: requestClose) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 12, weight: .semibold))
                }
                .macToolbarIcon()
                .disabled(isSaving)
                .help(macExtensionsText("mac.extensions.action.back", "Back"))
                .accessibilityLabel(macExtensionsText("mac.extensions.action.back", "Back"))

                Image(systemName: detailSymbol)
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(detailTint)
                    .frame(width: 38, height: 38)
                    .background(detailTint.opacity(0.10), in: RoundedRectangle(cornerRadius: 10))
                VStack(alignment: .leading, spacing: 3) {
                    Text(item.title)
                        .font(.system(size: 17, weight: .semibold))
                    Text("\(item.kind.title) · \(item.source.title)")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                }
                Spacer()
                if let document {
                    MacStatusBadge(
                        title: document.isEditable
                            ? macExtensionsText("mac.extensions.detail.editable", "Editable")
                            : macExtensionsText("mac.extensions.detail.read_only", "Read Only"),
                        tint: document.isEditable ? detailTint : Color.secondary,
                        symbol: document.isEditable ? "pencil.line" : "lock.fill"
                    )
                }
            }
            .padding(.horizontal, 22)
            .padding(.vertical, 15)

            Divider()

            if let visibleErrorMessage {
                MacInlineNotice(
                    title: macExtensionsText("mac.extensions.error.title", "Extensions Error"),
                    message: visibleErrorMessage,
                    kind: .failure,
                    dismiss: {
                        errorMessage = nil
                        externalErrorMessage = nil
                    }
                )
                .padding(.horizontal, 22)
                .padding(.vertical, MacDesignTokens.Spacing.sm)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }

            HStack(spacing: 14) {
                Text(item.detail.isEmpty ? macExtensionsText("mac.extensions.detail.no_description", "No description provided.") : item.detail)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .textSelection(.enabled)
                Spacer()
                if item.source == .builtIn || (item.source != .connectedHost && (item.kind == .skill || item.kind == .mcp)) {
                    HStack(spacing: 8) {
                        Text(item.isEnabled
                            ? macExtensionsText("mac.extensions.status.enabled", "Enabled")
                            : macExtensionsText("mac.extensions.status.disabled", "Disabled"))
                            .font(.system(size: 11.5, weight: .medium))
                            .foregroundStyle(.secondary)
                        Toggle(
                            macExtensionsText("mac.extensions.status.enabled", "Enabled"),
                            isOn: Binding(
                                get: { item.isEnabled },
                                set: onEnabledChange
                            )
                        )
                        .toggleStyle(.macSwitchControl)
                        .accessibilityLabel(item.title)
                    }
                }
                if item.source == .builtIn || item.installedSkillID != nil || item.id.hasPrefix("managed-mcp:") {
                    Menu {
                        Button(macExtensionsText("mac.extensions.action.remove", "Remove"), role: .destructive) {
                            requestExit(onRemove)
                        }
                    } label: {
                        Image(systemName: "ellipsis")
                    }
                    .menuStyle(MacToolbarMenuStyle())
                    .disabled(isSaving)
                    .help(macExtensionsText("mac.extensions.action.remove", "Remove"))
                    .accessibilityLabel(macExtensionsText("mac.extensions.action.remove", "Remove"))
                }
            }
            .padding(.horizontal, 22)
            .padding(.vertical, 11)

            Divider()

            contentPanel
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MacPageBackground())
        .background(MacEditorWindowCloseGuard(
            shouldPreventClose: { hasUnsavedChanges || isSaving },
            onCloseAttempt: {},
            onCloseAttemptWithWindow: { window in
                requestExit { window.performClose(nil) }
            }
        ).frame(width: 0, height: 0))
        .onAppear { navigation.leaveHandler = requestExit }
        .onDisappear {
            navigation.leaveHandler = nil
            exitState.cancel()
        }
        .task(id: item.installedSkillID != nil && item.isEnabled) {
            if !(item.source == .connectedHost && item.mcpSummary != nil) {
                await loadDocument(preservingDraft: item.installedSkillID != nil)
            }
        }
        .confirmationDialog(
            macExtensionsText("mac.extensions.detail.discard_title", "Discard unsaved changes?"),
            isPresented: Binding(
                get: { exitState.needsConfirmation },
                set: { if !$0 { exitState.cancel() } }
            ),
            titleVisibility: .visible
        ) {
            Button(macExtensionsText("mac.extensions.detail.discard", "Discard Changes"), role: .destructive) {
                exitState.discard(isSaving: isSaving) { draft = savedContent }
            }
            Button(macExtensionsText("mac.extensions.action.cancel", "Cancel"), role: .cancel) {
                exitState.cancel()
            }
        }
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: visibleErrorMessage)
    }

    private var visibleErrorMessage: String? {
        errorMessage ?? externalErrorMessage
    }

    private var skillCategory: MacSkillFunctionalCategory? {
        MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id)?.functionalCategory
    }

    private var detailSymbol: String {
        skillCategory?.symbol ?? item.kind.symbol
    }

    private var detailTint: Color {
        if item.source == .connectedHost { return .orange }
        switch skillCategory {
        case .documents: return .blue
        case .dataAnalysis: return .green
        case .designPresentations: return .pink
        case .communication: return .cyan
        case .planningAutomation: return .orange
        case .knowledgeResearch: return .indigo
        case .workspace: return .teal
        case .custom, .none: return MacDesignColor.brand
        }
    }

    @ViewBuilder
    private var contentPanel: some View {
        if item.source == .connectedHost, let summary = item.mcpSummary {
            mcpCatalogPanel(summary)
        } else if isLoading {
            MacLoadingState(macExtensionsText("mac.extensions.detail.loading", "Loading…"))
        } else if let document {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Text(macExtensionsText("mac.extensions.detail.content", "Content"))
                        .font(.system(size: 11.5, weight: .semibold))
                    Text(document.format.rawValue)
                        .font(.system(size: 9.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 3)
                        .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 5))
                    Group {
                        if hasUnsavedChanges {
                            Label(macExtensionsText("mac.extensions.detail.unsaved", "Unsaved Changes"), systemImage: "circle.fill")
                                .foregroundStyle(.orange)
                        } else if showsSavedConfirmation {
                            Label(macExtensionsText("mac.extensions.detail.saved", "Saved"), systemImage: "checkmark.circle.fill")
                                .foregroundStyle(.green)
                        }
                    }
                    .font(.system(size: 9.5, weight: .medium))
                    .frame(width: 116, alignment: .leading)
                    Spacer()
                    Button(document.url.isFileURL ? macExtensionsText("mac.extensions.action.copy_path", "Copy Path") : String(localized: "Copy")) {
                        NSPasteboard.general.clearContents()
                        if !NSPasteboard.general.setString(document.url.isFileURL ? document.url.path : document.url.absoluteString, forType: .string) {
                            errorMessage = String(localized: "Nola could not update the clipboard.")
                        }
                    }
                    .buttonStyle(.borderless)
                    if !item.id.hasPrefix("managed-mcp:") {
                        Button {
                            NSWorkspace.shared.open(document.url, configuration: .init()) { _, error in
                                if let error { Task { @MainActor in errorMessage = error.localizedDescription } }
                            }
                        } label: {
                            Label(macExtensionsText("mac.extensions.detail.open_externally", "Open Externally"), systemImage: "arrow.up.forward.app")
                        }
                        .buttonStyle(.borderless)
                    }
                    if document.isEditable {
                        if item.source == .builtIn && hasBuiltInOverride {
                            Button(macExtensionsText("mac.extensions.detail.restore_builtin", "Restore Built-in")) {
                                requestExit { Task { await restoreBuiltInDocument() } }
                            }
                            .buttonStyle(.borderless)
                            .disabled(isSaving)
                        }
                        Button(macExtensionsText("mac.extensions.detail.revert", "Revert")) {
                            draft = savedContent
                        }
                        .disabled(!hasUnsavedChanges || isSaving)
                        Button {
                            Task { await saveDocument() }
                        } label: {
                            if isSaving {
                                ProgressView()
                                    .controlSize(.small)
                            } else {
                                Text(macExtensionsText("mac.extensions.detail.save", "Save"))
                            }
                        }
                        .keyboardShortcut("s", modifiers: .command)
                        .disabled(!hasUnsavedChanges || isSaving)
                    }
                }
                .padding(.horizontal, 16)
                .frame(height: 44)

                Divider()

                if document.isEditable {
                    TextEditor(text: $draft)
                        .font(.system(size: 12, design: .monospaced))
                        .scrollContentBackground(.hidden)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 8)
                        .background(MacDesignColor.panel)
                } else {
                    ScrollView([.horizontal, .vertical]) {
                        Text(draft.isEmpty ? macExtensionsText("mac.extensions.detail.no_content", "No content available.") : draft)
                            .font(.system(size: 12, design: .monospaced))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .topLeading)
                            .padding(16)
                    }
                    .background(MacDesignColor.panel)
                }

                HStack {
                    Text(document.url.isFileURL ? document.url.path : document.url.absoluteString)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Spacer()
                    Text("\(draft.count.formatted()) \(macExtensionsText("mac.extensions.detail.characters", "characters"))")
                }
                .font(.system(size: 9.5, design: .monospaced))
                .foregroundStyle(.tertiary)
                .padding(.horizontal, 16)
                .frame(height: 30)
            }
        } else {
            MacEmptyState(
                LocalizedStringKey(macExtensionsText("mac.extensions.detail.unavailable", "Content Unavailable")),
                description: LocalizedStringKey(
                    item.source == .connectedHost
                        ? macExtensionsText("mac.extensions.detail.host_unavailable", "Connected Host did not provide editable content.")
                        : macExtensionsText("mac.extensions.detail.item_unavailable", "No content is available for this item.")
                ),
                symbol: item.source == .connectedHost ? "network.slash" : "doc.questionmark"
            ) {}
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func mcpCatalogPanel(_ summary: MacMCPCapabilitySummary) -> some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack(alignment: .top, spacing: 12) {
                    Image(systemName: summary.state == .connected ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                        .font(.system(size: 20, weight: .semibold))
                        .foregroundStyle(summary.state == .connected ? MacDesignColor.success : MacDesignColor.warning)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(macExtensionsText("mac.extensions.mcp.catalog", "Capability Catalog"))
                            .font(.system(size: 14, weight: .semibold))
                        Text(macMCPSummaryText(summary))
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                        if let protocolVersion = summary.protocolVersion, !protocolVersion.isEmpty {
                            Text("MCP \(protocolVersion)")
                                .font(.system(size: 10.5, design: .monospaced))
                                .foregroundStyle(.tertiary)
                        }
                    }
                }

                mcpNamesSection(String(localized: "Tools"), symbol: "hammer", names: summary.tools)
                mcpNamesSection(macExtensionsText("mac.extensions.mcp.resources", "Resources"), symbol: "doc.text", names: summary.resources)
                mcpNamesSection(macExtensionsText("mac.extensions.mcp.templates", "Templates"), symbol: "square.stack.3d.up", names: summary.resourceTemplates)
                mcpNamesSection(macExtensionsText("mac.extensions.mcp.prompts", "Prompts"), symbol: "text.bubble", names: summary.prompts)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(22)
        }
    }

    private static let mcpCollapsedLimit = 24

    private func mcpNamesSection(_ title: String, symbol: String, names: [String]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Label("\(title) · \(names.count)", systemImage: symbol)
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(.secondary)
            if names.isEmpty {
                Text("—")
                    .foregroundStyle(.tertiary)
            } else {
                LazyVStack(alignment: .leading, spacing: 6) {
                    ForEach(expandedMCPSections.contains(title) ? names : Array(names.prefix(Self.mcpCollapsedLimit)), id: \.self) { name in
                        Text(name)
                            .font(.system(size: 11, design: .monospaced))
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 7)
                            .background(Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 7))
                    }
                    if names.count > Self.mcpCollapsedLimit {
                        let expanded = expandedMCPSections.contains(title)
                        Button(expanded ? String(localized: "Show less") : String(localized: "Show all (\(names.count))")) {
                            if expanded { expandedMCPSections.remove(title) } else { expandedMCPSections.insert(title) }
                        }
                        .buttonStyle(.link)
                        .font(.system(size: 11.5))
                    }
                }
            }
        }
    }

    private func loadDocument(preservingDraft: Bool = false) async {
        isLoading = document == nil
        defer { isLoading = false }
        do {
            let loaded = try await MacExtensionsService.shared.document(for: item, store: store)
            guard !Task.isCancelled else { return }
            if preservingDraft && hasUnsavedChanges {
                // Toggling enabled changes the record revision while leaving the draft open.
                if loaded.content == savedContent { document = loaded }
                return
            }
            document = loaded
            draft = loaded.content
            savedContent = loaded.content
            if let skillID = MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id) {
                let store = self.store
                let overridePresent = await Task.detached(priority: .userInitiated) {
                    MacBuiltInSkillRegistry.hasOverride(for: skillID, store: store)
                }.value
                guard !Task.isCancelled else { return }
                hasBuiltInOverride = overridePresent
            }
        } catch MacExtensionsServiceError.contentUnavailable {
            document = nil
        } catch {
            document = nil
            errorMessage = error.localizedDescription
        }
    }

    private func saveDocument() async {
        guard hasUnsavedChanges, !isSaving else { return }
        isSaving = true
        defer { isSaving = false }
        do {
            let saved = try await MacExtensionsService.shared.save(draft, for: item, expectedRevision: document?.canonicalSkillRevision, store: store)
            document = saved
            savedContent = saved.content
            if item.source == .builtIn {
                hasBuiltInOverride = true
            }
            onSaved()
            showsSavedConfirmation = true
            feedbackID = UUID()
            let feedback = feedbackID
            Task { @MainActor in
                do { try await Task.sleep(for: .seconds(1.8)) } catch { return }
                guard feedbackID == feedback else { return }
                showsSavedConfirmation = false
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func requestClose() {
        requestExit(onClose)
    }

    private func requestExit(_ action: @escaping () -> Void) {
        exitState.request(hasChanges: hasUnsavedChanges, isSaving: isSaving, action: action)
    }

    private func restoreBuiltInDocument() async {
        guard let skillID = MacBuiltInSkillRegistry.skillID(forExtensionItemID: item.id) else {
            return
        }
        isSaving = true
        defer { isSaving = false }
        let store = self.store
        do {
            try await Task.detached(priority: .userInitiated) {
                try MacBuiltInSkillRegistry.resetOverride(for: skillID, store: store)
                try MacBuiltInSkillRegistry.synchronizeCatalog(store: store)
                try MacBuiltInSkillRegistry.installTrustedRouter()
            }.value
            hasBuiltInOverride = false
            onSaved()
            await loadDocument()
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

extension OpenSettingsAction {
    func openHostConnections() {
        UserDefaults.standard.set("connections", forKey: "nola.mac.settings.category")
        self()
    }
}

struct MacExpertsAndSkillsCenterView: View {
    enum Tab: String, CaseIterable, Identifiable {
        case experts
        case skills
        case mcp
        case plugins

        var id: String { rawValue }
        var title: String {
            switch self {
            case .experts: String(localized: "Experts")
            case .skills: String(localized: "Skills")
            case .mcp: String(localized: "MCP")
            case .plugins: String(localized: "Plugins")
            }
        }
    }

    @ObservedObject var roomWorkspace: MacAgentRoomWorkspace
    let remoteHost: any MacRemoteHostManaging
    @ObservedObject var skillsNavigation: MacExtensionsNavigationState
    var activeWorkspaceURL: URL? = nil
    let pluginLibrary: MacDesktopPluginLibrary?
    let pluginLibraryError: String?
    let onOpenPluginPage: (MacDesktopPluginPage) -> Void
    @StateObject private var skillsTabNavigation = MacExtensionsNavigationState()
    @StateObject private var mcpNavigation = MacExtensionsNavigationState()
    @Environment(\.openURL) private var openURL
    @Environment(\.openSettings) private var openSettings
    @State private var openingPlugins = false
    @State private var pluginError: String?
    @State private var expertsHasUnsavedChanges = false
    @State private var pendingExpertLeaveAction: (() -> Void)?

    init(
        roomWorkspace: MacAgentRoomWorkspace,
        remoteHost: any MacRemoteHostManaging,
        skillsNavigation: MacExtensionsNavigationState,
        activeWorkspaceURL: URL? = nil, pluginLibrary: MacDesktopPluginLibrary? = nil,
        pluginLibraryError: String? = nil, onOpenPluginPage: @escaping (MacDesktopPluginPage) -> Void = { _ in }
    ) {
        self.pluginLibrary = pluginLibrary
        self.pluginLibraryError = pluginLibraryError
        self.onOpenPluginPage = onOpenPluginPage
        self.roomWorkspace = roomWorkspace
        self.remoteHost = remoteHost
        self.skillsNavigation = skillsNavigation
        self.activeWorkspaceURL = activeWorkspaceURL

    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Picker(String(localized: "Capability library"), selection: Binding(get: { skillsNavigation.centerTab }, set: { next in
                    guard next != skillsNavigation.centerTab else { return }
                    requestLeaveActiveTab { skillsNavigation.centerTab = next }
                })) {
                    ForEach(Tab.allCases) { tab in
                        Text(tab.title).tag(tab).accessibilityIdentifier("workspace.extensions.tab." + tab.id)
                    }
                }
                .accessibilityIdentifier("workspace.extensions.tabs")
                .pickerStyle(.segmented)
                .labelsHidden()
                .fixedSize()
                Spacer(minLength: 0)
            }
            .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
            .padding(.vertical, 10)
            .background(MacDesignColor.canvas)

            Rectangle()
                .fill(MacDesignColor.borderSubtle)
                .frame(height: 1)

            switch skillsNavigation.centerTab {
            case .plugins:
                ScrollView {
                    VStack(alignment: .leading, spacing: 20) {
                        MacRuntimePluginManagerView(library: pluginLibrary, libraryError: pluginLibraryError,
                            openPage: onOpenPluginPage, openPairedHost: openPairedPlugins, openingPairedHost: openingPlugins)
                        if openingPlugins { ProgressView().controlSize(.small) }
                        if let pluginError { Text(pluginError).font(.callout).foregroundStyle(.secondary).textSelection(.enabled) }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(MacDesignTokens.Layout.pageGutter)
                }
            case .experts:
                MacExpertDirectoryManagementView(
                    workspace: roomWorkspace,
                    showsCloseButton: false,
                    onUnsavedChangesChanged: { expertsHasUnsavedChanges = $0 }
                )
            case .skills:
                MacExtensionsCenterView(
                    remoteHost: remoteHost,
                    kinds: [.skill],
                    showsPageHeader: false,
                    navigation: skillsTabNavigation,
                    activeWorkspaceURL: activeWorkspaceURL
                )
            case .mcp:
                MacExtensionsCenterView(
                    remoteHost: remoteHost,
                    kinds: [.mcp],
                    showsPageHeader: false,
                    navigation: mcpNavigation,
                    activeWorkspaceURL: activeWorkspaceURL
                )
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MacPageBackground())
        .onAppear {
            skillsNavigation.leaveHandler = requestLeaveActiveTab
        }
        .onDisappear {
            skillsNavigation.leaveHandler = nil
            pendingExpertLeaveAction = nil
        }
        .confirmationDialog(
            String(localized: "Discard unsaved changes?"),
            isPresented: Binding(
                get: { pendingExpertLeaveAction != nil },
                set: { if !$0 { pendingExpertLeaveAction = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button(String(localized: "Discard Changes"), role: .destructive) {
                let action = pendingExpertLeaveAction
                pendingExpertLeaveAction = nil
                expertsHasUnsavedChanges = false
                action?()
            }
            Button(String(localized: "Keep Editing"), role: .cancel) {
                pendingExpertLeaveAction = nil
            }
        }
    }

    private func requestLeaveActiveTab(_ action: @escaping () -> Void) {
        MacExtensionsNavigationState.routeTabLeave(
            activeTab: skillsNavigation.centerTab,
            skillsNavigation: skillsTabNavigation,
            mcpNavigation: mcpNavigation,
            expertsHasUnsavedChanges: expertsHasUnsavedChanges,
            onConfirmExpertsLeave: { pendingExpertLeaveAction = $0 },
            action: action
        )
    }
    private func openPairedPlugins() {
        guard !openingPlugins else { return }
        openingPlugins = true
        pluginError = nil
        Task { @MainActor in
            defer { openingPlugins = false }
            do {
                guard await remoteHost.isConfigured() else {
                    openSettings.openHostConnections()
                    return
                }
                let url = try await remoteHost.requestWebManagementURL(target: "/capabilities?tab=plugins")
                openURL(url)
            } catch {
                pluginError = error.localizedDescription
            }
        }
    }

}

private enum MacMCPServerEditorMode: Identifiable {
    case add
    case edit(item: MacExtensionItem, draft: MacManagedMCPServerDraft)

    var id: String {
        switch self {
        case .add: return "add"
        case .edit(let item, _): return "edit:\(item.id)"
        }
    }
}

private struct MacMCPServerEditorSheet: View {
    let store: MacApplicationPort
    let mode: MacMCPServerEditorMode
    let onSaved: () -> Void
    let onCancel: () -> Void

    private let originalDraft: MacManagedMCPServerDraft
    @State private var confirmsDiscard = false
    @State private var draft: MacManagedMCPServerDraft
    @State private var isSaving = false
    @State private var errorMessage: String?

    init(
        mode: MacMCPServerEditorMode,
        store: MacApplicationPort,
        onSaved: @escaping () -> Void,
        onCancel: @escaping () -> Void
    ) {
        self.mode = mode
        self.store = store
        self.onSaved = onSaved
        self.onCancel = onCancel
        originalDraft = switch mode {
        case .add: MacManagedMCPServerDraft()
        case .edit(_, let existing): existing
        }
        _draft = State(initialValue: originalDraft)
    }

    private var title: String {
        switch mode {
        case .add: return macExtensionsText("mac.extensions.mcp_editor.add_title", "Add MCP Server")
        case .edit: return macExtensionsText("mac.extensions.mcp_editor.edit_title", "Edit MCP Server")
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text(title)
                .font(.system(size: 16, weight: .semibold))

            Form {
                TextField(
                    macExtensionsText("mac.extensions.mcp_editor.name", "Name"),
                    text: $draft.displayName
                )
                .accessibilityIdentifier("mac.mcp.editor.name")
                Picker(
                    macExtensionsText("mac.extensions.mcp_editor.transport", "Transport"),
                    selection: $draft.transport
                ) {
                    ForEach(MacManagedMCPServerDraft.Transport.allCases) { transport in
                        Text(transport.title).tag(transport)
                    }
                }
                .pickerStyle(.segmented)

                if draft.transport == .stdio {
                    TextField(
                        macExtensionsText("mac.extensions.mcp_editor.command", "Command"),
                        text: $draft.stdioCommand
                    )
                    TextField(
                        macExtensionsText("mac.extensions.mcp_editor.args", "Arguments (one per line)"),
                        text: $draft.argumentsText,
                        axis: .vertical
                    )
                    .lineLimit(2...4)
                    TextField(
                        macExtensionsText("mac.extensions.mcp_editor.cwd", "Working Directory (optional)"),
                        text: $draft.workingDirectory
                    )
                    TextField(
                        macExtensionsText("mac.extensions.mcp_editor.env", "Environment (KEY=VALUE lines)"),
                        text: $draft.environmentText,
                        axis: .vertical
                    )
                    .lineLimit(2...5)
                } else {
                    TextField(
                        macExtensionsText("mac.extensions.mcp_editor.url", "Endpoint URL"),
                        text: $draft.httpEndpointURL
                    )
                    TextField(
                        macExtensionsText("mac.extensions.mcp_editor.headers", "Headers (Key: Value lines)"),
                        text: $draft.headersText,
                        axis: .vertical
                    )
                    .lineLimit(2...5)
                }
                TextField(
                    macExtensionsText("mac.extensions.mcp_editor.timeout_ms", "Timeout (ms, optional)"),
                    text: $draft.timeoutMilliseconds
                )

                Toggle(
                    macExtensionsText("mac.extensions.metric.enabled", "Enabled"),
                    isOn: $draft.enabled
                )
                .toggleStyle(.macSwitch)
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .disabled(isSaving)

            if let errorMessage {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(MacDesignColor.danger)
            }

            HStack {
                if isSaving {
                    ProgressView()
                        .controlSize(.small)
                }
                Spacer()
                Button(macExtensionsText("mac.extensions.action.cancel", "Cancel")) {
                    if draft == originalDraft { onCancel() } else { confirmsDiscard = true }
                }
                    .accessibilityIdentifier("mac.mcp.editor.cancel")
                    .keyboardShortcut(.cancelAction)
                    .disabled(isSaving)
                Button(macExtensionsText("mac.extensions.detail.save", "Save")) {
                    save()
                }
                .buttonStyle(.nolaProminent)
                .accessibilityIdentifier("mac.mcp.editor.save")
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(isSaving || draft.displayName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || draft.commandOrURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .confirmationDialog(macExtensionsText("mac.extensions.detail.discard_title", "Discard unsaved changes?"),
                            isPresented: $confirmsDiscard, titleVisibility: .visible) {
            Button(String(localized: "Keep Editing"), role: .cancel) {}
            Button(macExtensionsText("mac.extensions.detail.discard", "Discard Changes"), role: .destructive,
                   action: onCancel)
        }
        .padding(20)
        .frame(width: 460)
        .frame(minHeight: 340, idealHeight: 420)
        .background(MacDesignColor.canvas)
        .interactiveDismissDisabled(isSaving || draft != originalDraft)
    }

    private func save() {
        guard !isSaving else { return }
        isSaving = true
        errorMessage = nil
        let capturedDraft = draft
        Task {
            do {
                switch mode {
                case .add:
                    _ = try await MacExtensionsService.shared.createManagedMCPServer(capturedDraft, store: store)
                case .edit(let item, _):
                    _ = try await MacExtensionsService.shared.updateManagedMCPServer(itemID: item.id, draft: capturedDraft, store: store)
                }
                await MainActor.run {
                    isSaving = false
                    onSaved()
                }
            } catch {
                await MainActor.run {
                    isSaving = false
                    errorMessage = error.localizedDescription
                }
            }
        }
    }
}

@MainActor
private struct MacGitHubSkillInstallSheet: View {
    let store: MacApplicationPort
    let onInstalled: () -> Void
    let onClose: () -> Void

    @State private var searchQuery = ""
    @State private var searchResults: [MacGitHubSkillSearchResult] = []
    @State private var isSearching = false
    @State private var hasSearched = false
    @State private var searchTask: Task<Void, Never>?

    @State private var directSource = ""
    @State private var directSkillPath = ""

    @State private var installingTarget: String?
    @State private var installedTargets: Set<String> = []
    @State private var errorMessage: String?
    @State private var successMessage: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .center) {
                Text(macExtensionsText("mac.extensions.github_skill.title", "Install Skill from GitHub"))
                    .font(.system(size: 16, weight: .semibold))
                Spacer()
                Button(macExtensionsText("mac.extensions.action.close", "Close")) {
                    onClose()
                }
                .keyboardShortcut(.cancelAction)
                .accessibilityIdentifier("mac.extensions.github_skill.close")
            }

            if let errorMessage {
                MacInlineNotice(
                    title: macExtensionsText("mac.extensions.github_skill.error_title", "GitHub Skill Error"),
                    message: errorMessage,
                    kind: .failure,
                    dismiss: { self.errorMessage = nil }
                )
            }

            if let successMessage {
                MacInlineNotice(
                    title: macExtensionsText("mac.extensions.github_skill.installed_title", "Skill Installed"),
                    message: successMessage,
                    kind: .success,
                    dismiss: { self.successMessage = nil }
                )
            }

            VStack(alignment: .leading, spacing: 10) {
                Text(macExtensionsText("mac.extensions.github_skill.search_section", "Search GitHub Skills"))
                    .font(.system(size: 13, weight: .semibold))

                HStack(spacing: 8) {
                    TextField(
                        macExtensionsText("mac.extensions.github_skill.search_placeholder", "Search GitHub Skills"),
                        text: $searchQuery
                    )
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { performSearch() }
                    .accessibilityIdentifier("mac.extensions.github_skill.search_input")

                    Button(action: performSearch) {
                        if isSearching {
                            ProgressView()
                                .controlSize(.small)
                                .frame(width: 48)
                        } else {
                            Text(macExtensionsText("mac.extensions.github_skill.search_action", "Search"))
                        }
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .disabled(isSearching || searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("mac.extensions.github_skill.search_button")
                }

                Group {
                    if isSearching && searchResults.isEmpty {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text(macExtensionsText("mac.extensions.github_skill.searching", "Searching GitHub…"))
                                .font(.system(size: 12))
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, minHeight: 120)
                    } else if hasSearched && searchResults.isEmpty {
                        Text(macExtensionsText("mac.extensions.github_skill.no_results", "No matching GitHub skills found."))
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, minHeight: 120)
                    } else if !searchResults.isEmpty {
                        ScrollView {
                            LazyVStack(spacing: 8) {
                                ForEach(searchResults) { result in
                                    searchResultRow(result)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                        .frame(minHeight: 150, maxHeight: 220)
                    } else {
                        Text(macExtensionsText("mac.extensions.github_skill.search_hint", "Search GitHub repositories for Nola skills or install directly by repository below."))
                            .font(.system(size: 12))
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, minHeight: 90, alignment: .leading)
                    }
                }
            }

            Divider()

            VStack(alignment: .leading, spacing: 10) {
                Text(macExtensionsText("mac.extensions.github_skill.direct_section", "Direct Install"))
                    .font(.system(size: 13, weight: .semibold))

                TextField(
                    macExtensionsText("mac.extensions.github_skill.source_placeholder", "owner/repo or https://github.com/owner/repo"),
                    text: $directSource
                )
                .textFieldStyle(.roundedBorder)
                .onSubmit { installDirect() }
                .accessibilityIdentifier("mac.extensions.github_skill.source_input")

                HStack(spacing: 8) {
                    TextField(
                        macExtensionsText("mac.extensions.github_skill.path_placeholder", "Skill path (optional, e.g. skills/audit)"),
                        text: $directSkillPath
                    )
                    .textFieldStyle(.roundedBorder)
                    .onSubmit { installDirect() }
                    .accessibilityIdentifier("mac.extensions.github_skill.path_input")

                    Button(action: installDirect) {
                        if installingTarget == "__direct__" {
                            ProgressView()
                                .controlSize(.small)
                                .frame(width: 56)
                        } else {
                            Text(macExtensionsText("mac.extensions.github_skill.install_action", "Install"))
                        }
                    }
                    .buttonStyle(.borderedProminent)
                    .disabled(installingTarget != nil || directSource.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("mac.extensions.github_skill.direct_install_button")
                }
            }
        }
        .padding(20)
        .frame(minWidth: 540, idealWidth: 600, minHeight: 460, idealHeight: 540)
        .background(MacDesignColor.canvas)
        .onDisappear {
            searchTask?.cancel()
            searchTask = nil
        }
    }

    private func searchResultRow(_ result: MacGitHubSkillSearchResult) -> some View {
        let isInstallingThis = installingTarget == result.repo
        let isInstalled = installedTargets.contains(result.repo)
        return HStack(alignment: .center, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 8) {
                    Text(result.repo)
                        .font(.system(size: 13, weight: .semibold))
                        .lineLimit(1)
                    if let stars = result.stars {
                        HStack(spacing: 3) {
                            Image(systemName: "star.fill")
                                .font(.system(size: 10))
                                .foregroundStyle(.orange)
                            Text("\(stars)")
                                .font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                if let description = result.description?.trimmingCharacters(in: .whitespacesAndNewlines),
                   !description.isEmpty {
                    Text(description)
                        .font(.system(size: 12))
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                }
            }
            Spacer(minLength: 8)
            Button {
                install(source: result.repo, skillPath: nil, targetKey: result.repo)
            } label: {
                if isInstallingThis {
                    ProgressView()
                        .controlSize(.small)
                        .frame(width: 52)
                } else if isInstalled {
                    Label(
                        macExtensionsText("mac.extensions.github_skill.installed_badge", "Installed"),
                        systemImage: "checkmark"
                    )
                    .font(.system(size: 12, weight: .medium))
                } else {
                    Text(macExtensionsText("mac.extensions.github_skill.install_action", "Install"))
                        .font(.system(size: 12, weight: .medium))
                }
            }
            .buttonStyle(MacActionButtonStyle())
            .controlSize(.small)
            .disabled(installingTarget != nil)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    private func performSearch() {
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        searchTask?.cancel()
        isSearching = true
        errorMessage = nil
        let store = self.store
        let cancellation = MacApplicationQueryCancellation()
        searchTask = Task {
            do {
                let worker = Task.detached(priority: .userInitiated) {
                    try Task.checkCancellation()
                    return try store.searchGitHubSkills(query: trimmed, limit: 10, cancellation: cancellation)
                }
                let results = try await withTaskCancellationHandler {
                    try await worker.value
                } onCancel: {
                    cancellation.cancel()
                    worker.cancel()
                }
                guard !Task.isCancelled else { return }
                searchResults = results
                hasSearched = true
                isSearching = false
            } catch is CancellationError {
                isSearching = false
            } catch {
                guard !Task.isCancelled else { return }
                isSearching = false
                hasSearched = true
                errorMessage = error.localizedDescription
            }
        }
    }

    private func installDirect() {
        let trimmedSource = directSource.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSource.isEmpty else { return }
        let trimmedPath = directSkillPath.trimmingCharacters(in: .whitespacesAndNewlines)
        install(
            source: trimmedSource,
            skillPath: trimmedPath.isEmpty ? nil : trimmedPath,
            targetKey: "__direct__"
        )
    }

    private func install(source: String, skillPath: String?, targetKey: String) {
        guard installingTarget == nil else { return }
        installingTarget = targetKey
        errorMessage = nil
        successMessage = nil
        let store = self.store
        Task {
            do {
                let installed = try await Task.detached(priority: .userInitiated) {
                    try store.installGitHubSkill(source: source, skillPath: skillPath)
                }.value
                installingTarget = nil
                installedTargets.insert(source)
                if let repo = installed.repo, !repo.isEmpty {
                    installedTargets.insert(repo)
                }
                let displayName = installed.loadName ?? installed.name
                successMessage = String(
                    format: macExtensionsText("mac.extensions.github_skill.installed_message", "Installed %1$@."),
                    displayName
                )
                onInstalled()
            } catch {
                installingTarget = nil
                errorMessage = error.localizedDescription
            }
        }
    }
}

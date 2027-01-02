// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements MainTabView logic in the iOS UI layer.
// - Interfaces:
//   - MainTabView
//   - NolaTab
//   - DeepLinkKey
//   - View
//   - EdgeBorder
// - APIs:
//   - none
//
//
//  MainTabView.swift
//  Nola
//
//  Main tab navigation shell.
//

import SwiftUI
import os
import UIKit

struct MainTabView: View {
    @SceneStorage("main.selectedTab") private var selectedTabRawValue = NolaTab.chat.rawValue
    @SceneStorage("main.workspacePage") private var workspacePage = IOSWorkspacePage.activity

    var body: some View {
        IOSMainTabs(selectedTabRawValue: $selectedTabRawValue, workspacePage: $workspacePage)
    }
}

extension EnvironmentValues {
    @Entry var chatReadingPositions: ChatReadingPositions? = nil
}

struct IOSMainTabs: View {
    @Binding var selectedTabRawValue: String
    @Binding var workspacePage: IOSWorkspacePage
    @EnvironmentObject var container: ServiceContainer
    @State private var connectionRequest: IOSModelSetupSection?
    private struct ChatModelSetup: Identifiable {
        let id = UUID()
        let section: IOSModelSetupSection
        let owner: UUID?
    }
    @State private var chatModelSetup: ChatModelSetup?
    @State private var informationPath: [IOSWorkspaceDestination] = []
    @State private var informationRequests: [IOSWorkspaceDestination] = []
    @State private var historySelection: IOSReadOnlyConversationHistory.Selection?
    @State private var requestedConversationID: UUID?
    // All chat and host pickers in this window share the reader's position.
    @State private var readingPositions = ChatReadingPositions()

    var body: some View {
        Group {
            if #available(iOS 18.0, *) {
                tabs
                    .tabViewStyle(.sidebarAdaptable)
            } else {
                tabs
            }
        }
        .environmentObject(container)
        // All tabs and presented sheets share this catalog, including while
        // the data sources page isn't mounted.
        .onCoreChange([.dataSources]) { container.urlFetcher?.reloadCanonicalSources() }
        .tint(DesignTokens.actionColor)
        .toggleStyle(NolaSwitchToggleStyle())
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .onChange(of: selectedTabRawValue, initial: true) { _, value in
            // Preserve the destination of scenes saved before these two
            // pages shared a tab.
            if let legacy = IOSWorkspacePage(rawValue: value) {
                workspacePage = legacy
                select(.workspace)
            }
        }
        // A notice can open the app, so its chat may already wait here.
        .onChange(of: AppleNotices.shared.opened, initial: true) { _, chat in
            guard let chat else { return }
            AppleNotices.shared.opened = nil
            openConversation(chat)
        }
        .background { IOSShownChat(chatManager: container.chatManager, isOpen: selectedTabRawValue == NolaTab.chat.rawValue) }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenChatTab)) { note in
            if let exactID = note.object as? String {
                openConversation(exactID)
                return
            }
            requestedConversationID = note.object as? UUID
            select(.chat)
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenModelTab)) { note in
            if note.userInfo?["connectionsTab"] as? Bool == true {
                connectionRequest = note.object as? IOSModelSetupSection ?? .host
                select(.connections)
                return
            }
            chatModelSetup = ChatModelSetup(
                section: note.object as? IOSModelSetupSection ?? .service,
                owner: container.chatManager.currentConversationId
            )
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenSettingsTab)) { _ in
            select(.settings)
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenWorkspace)) { note in
            if let destination = IOSWorkspaceDestination(page: note.object as? Int ?? -1) {
                enqueueInformation(destination)
            } else {
                workspacePage = .information
                select(.workspace)
            }
        }
        .sheet(item: $historySelection) { selection in
            IOSReadOnlyConversationHistory(selection: selection, runtime: container.applicationRuntime)
                .environmentObject(container)
        }
        .sheet(item: $chatModelSetup) { request in
            IOSWorkspaceManagementSheet(destination: .models, initialModelSection: request.section,
                onModelConfigured: { model in
                    guard chatModelSetup?.id == request.id,
                          request.owner == container.chatManager.currentConversationId else { return }
                    NotificationCenter.default.post(name: .nolaModelConfigured, object: model,
                        userInfo: ["owner": request.owner?.uuidString ?? "unsent"])
                    chatModelSetup = nil
                }).environmentObject(container).toggleStyle(NolaSwitchToggleStyle())
        }
        .environment(\.chatReadingPositions, readingPositions)
    }

    private var tabs: some View {
        TabView(selection: selectedTabBinding) {
            tabContent(.chat)
                .tabItem { Label(L10n.chatTitle, image: NolaTab.chat.icon).accessibilityIdentifier("tab.chat") }
                .tag(NolaTab.chat)
            tabContent(.connections)
                .tabItem { Label(NolaTab.connections.title, image: NolaTab.connections.icon).accessibilityIdentifier("tab.connections") }
                .tag(NolaTab.connections)
            tabContent(.workspace)
                .tabItem { Label(NolaTab.workspace.title, image: NolaTab.workspace.icon).accessibilityIdentifier("tab.workspace") }
                .badge(AppleNotices.shared.badge)
                .tag(NolaTab.workspace)
            tabContent(.settings)
                .tabItem { Label(L10n.settings, image: NolaTab.settings.icon).accessibilityIdentifier("tab.settings") }
                .tag(NolaTab.settings)
        }
        .environment(\.symbolVariants, .none)
    }

    @ViewBuilder
    private func tabContent(_ tab: NolaTab) -> some View {
        switch tab {
        case .chat:
            ChatNavigationView(requestedConversationID: $requestedConversationID)
                .accessibilityIdentifier("screen.chat")
        case .connections:
            ModelsView(initialSection: .host, isRootTab: true, requestedSection: $connectionRequest)
        case .workspace:
            IOSWorkspaceRoot(page: $workspacePage, path: $informationPath, requests: $informationRequests)
        case .settings:
            SettingsView(
                onOpenConversation: { conversationID in
                    if let uuid = UUID(uuidString: conversationID) {
                        requestedConversationID = uuid
                    }
                    selectedTabBinding.wrappedValue = .chat
                }
            )
        }
    }

    private var selectedTabBinding: Binding<NolaTab> {
        Binding(
            get: { NolaTab(rawValue: selectedTabRawValue) ?? .chat },
            set: { nextTab in
                guard nextTab != (NolaTab(rawValue: selectedTabRawValue) ?? .chat) else { return }
                NolaHaptics.selection()
                select(nextTab)
            }
        )
    }

    private func openConversation(_ exactID: String) {
        // The chat page only holds chats that this phone began.
        guard let id = UUID(uuidString: exactID) else {
            historySelection = .init(id: exactID)
            return
        }
        requestedConversationID = id
        select(.chat)
    }

    private func enqueueInformation(_ destination: IOSWorkspaceDestination) {
        workspacePage = .information
        select(.workspace)
        if !informationRequests.contains(destination) { informationRequests.append(destination) }
    }

    private func select(_ tab: NolaTab) {
        selectedTabRawValue = tab.rawValue
    }
}

enum NolaTab: String, Hashable, CaseIterable {
    case chat, connections, workspace, settings

    var title: String {
        switch self {
        case .chat: L10n.chatTitle
        case .connections: String(localized: "navigation.connections")
        case .workspace: String(localized: "navigation.workspace")
        case .settings: L10n.settings
        }
    }

    var icon: String {
        let concept: NolaConcept = switch self {
        case .chat: .chats
        case .connections: .connections
        case .workspace: .workspace
        case .settings: .settings
        }
        return concept.asset
    }
}

/// Tells which chat is on the screen. Apart, so that a reply does not draw the tabs again.
private struct IOSShownChat: View {
    @ObservedObject var chatManager: ChatManager
    let isOpen: Bool
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Color.clear.showsChat(isOpen && scenePhase == .active ? chatManager.currentConversationId?.uuidString : nil)
    }
}

enum IOSWorkspacePage: String, CaseIterable {
    case activity, information
    var title: String {
        self == .activity ? String(localized: "information.activity") : String(localized: "navigation.library")
    }
}

/// Mount each page on first use and retain both navigation stacks. A tab
/// change must not reset library queries, activity filters or scroll positions.
private struct IOSWorkspaceRoot: View {
    @Binding var page: IOSWorkspacePage
    @Binding var path: [IOSWorkspaceDestination]
    @Binding var requests: [IOSWorkspaceDestination]
    @State private var visited = Set<IOSWorkspacePage>()

    var body: some View {
        ZStack {
            ForEach(IOSWorkspacePage.allCases, id: \.self) { item in
                if item == page || visited.contains(item) {
                    Group {
                        if item == .activity {
                            NavigationStack {
                                IOSActivityView(isRootTab: true, workspacePage: $page)
                            }
                        } else {
                            IOSInformationView(path: $path, pendingRequests: $requests, workspacePage: $page)
                        }
                    }
                    .opacity(page == item ? 1 : 0)
                    .transition(.opacity)
                    .allowsHitTesting(page == item)
                    .accessibilityHidden(page != item)
                    .zIndex(page == item ? 1 : 0)
                }
            }
        }
        .animation(DesignTokens.revealAnimation, value: page)
        .onChange(of: page, initial: true) { _, next in
            visited.insert(next)
        }
    }
}

// MARK: - Shared View Helpers

extension View {
    func border(width: CGFloat, edges: [Edge], color: Color) -> some View {
        overlay(EdgeBorder(width: width, edges: edges).foregroundColor(color))
    }
}

struct EdgeBorder: Shape {
    var width: CGFloat
    var edges: [Edge]

    func path(in rect: CGRect) -> Path {
        var path = Path()
        for edge in edges {
            switch edge {
            case .top:
                path.addRect(CGRect(x: rect.minX, y: rect.minY, width: rect.width, height: width))
            case .bottom:
                path.addRect(CGRect(x: rect.minX, y: rect.maxY - width, width: rect.width, height: width))
            case .leading:
                path.addRect(CGRect(x: rect.minX, y: rect.minY, width: width, height: rect.height))
            case .trailing:
                path.addRect(CGRect(x: rect.maxX - width, y: rect.minY, width: width, height: rect.height))
            }
        }
        return path
    }
}

#Preview {
    MainTabView()
        .environmentObject(ServiceContainer())
}

/// Navigation owns pages; ChatManager and the conversation draft store own work.
struct ChatNavigationView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.verticalSizeClass) private var verticalSizeClass
    @Binding var requestedConversationID: UUID?
    private enum Destination: Hashable {
        case compose
        case conversation(UUID)
        case handoff(IOSHostHandoffTarget)
    }
    @State private var path: [Destination] = []
    @State private var splitSelection: Destination = .compose
    @State private var columnVisibility: NavigationSplitViewVisibility = .all
    @State private var openingRequest: IOSOpeningHistory.Request?
    @State private var search = ""
    @State private var expertContinuation: IOSExpertHistoryContinuation?

    private var isRegularSplit: Bool {
        horizontalSizeClass == .regular && verticalSizeClass == .regular
    }

    /// An open screen shows a chat beside the list without a push. Folding it keeps the chat
    /// in which the person writes or waits for a reply.
    private var chatIsInUse: Bool {
        guard let manager = container.chatManager else { return false }
        if manager.processingState.blocksInput { return true }
        let drafts = FileConversationDraftRepository.application()
        let owner: ConversationComposerDraftStore.Owner
        if let id = manager.currentConversationId { owner = .conversation(id) }
        else if let pending = try? drafts.pendingOwner() { owner = .unsent(pending) }
        else { return false }
        guard let draft = try? drafts.load(owner) else { return false }
        return !draft.text.isEmpty || !draft.attachments.isEmpty
    }

    private func prepareConversationSelection(_ id: UUID?) {
        guard let manager = container.chatManager else { return }
        let started = ContinuousClock.now
        expertContinuation = nil
        if manager.currentConversationId != id { manager.currentConversationId = id }
        // Avoid racing an active turn. Its history is read when the destination
        // attaches to live events, just as it is for a deep link.
        if let id, container.conversationStore is LocalConversationStore,
           !manager.processingState.blocksInput, manager.runtimeSnapshot(for: id)?.activeRunID == nil {
            openingRequest = IOSOpeningHistory.Request(
                owner: id, revision: manager.runtimeSnapshot(for: id)?.revision,
                runtime: container.applicationRuntime, started: started
            )
        }
        IOSOpeningHistory.log.debug("Selection to push \(String(describing: started.duration(to: .now)), privacy: .public)")
    }

    private func selectConversation(_ id: UUID?) {
        let next = id.map(Destination.conversation) ?? .compose
        if isRegularSplit {
            prepareConversationSelection(id)
            splitSelection = next
            path = [next]
            return
        }
        guard path.isEmpty else { return }
        prepareConversationSelection(id)
        splitSelection = next
        path.append(next)
    }

    @ViewBuilder
    private var conversationsSidebar: some View {
        ChatConversationsList(
            search: $search,
            onSelect: selectConversation,
            onContinueExpert: { request in
                expertContinuation = request
                container.chatManager.currentConversationId = request.parentID
                let next = Destination.conversation(request.parentID)
                splitSelection = next
                path = [next]
            },
            onOpenHostConversation: { target in
                let next = Destination.handoff(target)
                if isRegularSplit {
                    splitSelection = next
                    path = [next]
                } else {
                    guard path.isEmpty else { return }
                    splitSelection = next
                    path.append(next)
                }
            }
        )
    }

    @ViewBuilder
    private func destinationView(_ destination: Destination, onBack: (() -> Void)?) -> some View {
        switch destination {
        case .handoff(let target):
            ChatView(handoffTarget: target, onBack: onBack)
                .id(destination)
        case .compose, .conversation:
            ChatView(openingRequest: openingRequest,
                     expertHistoryContinuation: expertContinuation, onBack: onBack)
                .id(destination)
        }
    }

    var body: some View {
        Group {
            if isRegularSplit {
                NavigationSplitView(columnVisibility: $columnVisibility) {
                    conversationsSidebar
                        // Wide enough for half of an open iPhone Duo: the system moves the line to the fold.
                        .navigationSplitViewColumnWidth(min: 280, ideal: 320, max: 460)
                } detail: {
                    let splitBack: (() -> Void)? = if case .handoff = splitSelection {
                        {
                            splitSelection = .compose
                            path = []
                        }
                    } else {
                        nil
                    }
                    destinationView(splitSelection, onBack: splitBack)
                }
                .navigationSplitViewStyle(.balanced)
            } else {
                NavigationStack(path: $path) {
                    conversationsSidebar
                        .navigationDestination(for: Destination.self) { destination in
                            destinationView(destination) {
                                guard path.last == destination else { return }
                                path.removeLast()
                            }
                        }
                }
                // Apply the tab bar preference as the route changes. Waiting for the
                // destination to mount gives the composer a transient extra bottom inset.
                .toolbar(path.isEmpty ? .visible : .hidden, for: .tabBar)
            }
        }
        .onChange(of: isRegularSplit) { _, split in
            if split {
                if let active = path.last {
                    splitSelection = active
                } else if let currentID = container.chatManager.currentConversationId {
                    splitSelection = .conversation(currentID)
                } else {
                    splitSelection = .compose
                }
            } else if path.isEmpty && (splitSelection != .compose || chatIsInUse) {
                path = [splitSelection]
            }
        }
        .onChange(of: path, initial: true) { _, value in
            if let last = value.last {
                splitSelection = last
            }
            if value.isEmpty && !isRegularSplit {
                openingRequest = nil
                expertContinuation = nil
            }
        }
        .onChange(of: requestedConversationID, initial: true) { _, id in
            guard let id else { return }
            expertContinuation = nil
            container.chatManager.currentConversationId = id
            let next = Destination.conversation(id)
            splitSelection = next
            path = [next]
            requestedConversationID = nil
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaSearchConversations)) { note in
            search = note.object as? String ?? ""
            if isRegularSplit {
                columnVisibility = .all
            } else {
                path = []
            }
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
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
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.locale) private var locale
    @Environment(\.layoutDirection) private var layoutDirection
    @EnvironmentObject var container: ServiceContainer
    @SceneStorage("main.selectedTab") private var selectedTabRawValue = NolaTab.chat.rawValue
    @State private var overrideSelectedTab: NolaTab?
    @State private var managementDestination: IOSWorkspaceDestination?
    @State private var modelConfigurationFromChat = false
    @State private var modelConfigurationOwner: UUID?
    @State private var informationPath: [IOSWorkspaceDestination] = []
    @State private var informationRequests: [IOSInformationNavigationRequest] = []
    @State private var historySelection: IOSReadOnlyConversationHistory.Selection?
    @State private var requestedConversationID: UUID?
    @State private var pendingNotifDeepLink: String? = nil

    init(initialTab: NolaTab? = nil) {
        _overrideSelectedTab = State(initialValue: initialTab)
    }

    var body: some View {
        Group {
            if horizontalSizeClass == .compact {
                IOSCompactTabContainer(selection: selectedTabBinding.wrappedValue,
                    contentRevision: "\(colorScheme)-\(dynamicTypeSize)-\(locale.identifier)-\(layoutDirection)-\(selectedTabBinding.wrappedValue.rawValue)") { tab in
                    AnyView(tabContent(tab, compact: true)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                        .environmentObject(container)
                        .environment(\.colorScheme, colorScheme)
                        .environment(\.dynamicTypeSize, dynamicTypeSize)
                        .environment(\.locale, locale)
                        .environment(\.layoutDirection, layoutDirection)
                        .environment(\.symbolVariants, .none)
                        .tint(DesignTokens.actionColor)
                        .toggleStyle(NolaSwitchToggleStyle()))
                }
                .ignoresSafeArea(.container)
            } else if #available(iOS 18.0, *) {
                tabs
                    .tabViewStyle(.sidebarAdaptable)
            } else {
                tabs
            }
        }
        .environmentObject(container)
        .tint(DesignTokens.actionColor)
        .toggleStyle(NolaSwitchToggleStyle())
        .toolbarBackground(.visible, for: .tabBar)
        .toolbarBackground(DesignTokens.backgroundColor, for: .tabBar)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .onReceive(container.$pendingNotificationDedupeKey) { newVal in
            guard let key = newVal, !key.isEmpty else { return }
            select(.information)
            enqueueInformation(.records, notificationKey: key)
            // Consume once so repeated identical pushes still trigger.
            DispatchQueue.main.async {
                container.pendingNotificationDedupeKey = nil
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenChatTab)) { note in
            if let exactID = note.object as? String {
                guard let id = UUID(uuidString: exactID) else { return }
                guard id.uuidString == exactID else {
                    historySelection = .init(id: exactID)
                    return
                }
                requestedConversationID = id
            } else {
                requestedConversationID = note.object as? UUID
            }
            select(.chat)
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenModelTab)) { _ in
            pendingNotifDeepLink = nil
            modelConfigurationFromChat = true
            modelConfigurationOwner = container.chatManager.currentConversationId
            managementDestination = .models
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenSettingsTab)) { _ in
            pendingNotifDeepLink = nil
            select(.settings)
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaOpenWorkspace)) { note in
            select(.information)
            if let destination = IOSWorkspaceDestination(page: note.object as? Int ?? -1) {
                enqueueInformation(destination)
            }
        }
        .sheet(item: $historySelection) { selection in
            IOSReadOnlyConversationHistory(selection: selection, runtime: container.applicationRuntime)
                .environmentObject(container)
        }
        .sheet(item: $managementDestination, onDismiss: { pendingNotifDeepLink = nil; modelConfigurationFromChat = false; modelConfigurationOwner = nil }) { destination in
            IOSWorkspaceManagementSheet(destination: destination,
                notificationKey: destination == .records ? pendingNotifDeepLink : nil,
                onModelConfigured: { model in
                    guard modelConfigurationFromChat, modelConfigurationOwner == container.chatManager.currentConversationId else { return }
                    NotificationCenter.default.post(name: .nolaModelConfigured, object: model,
                        userInfo: ["owner": modelConfigurationOwner?.uuidString ?? "unsent"])
                    managementDestination = nil
                }).environmentObject(container).toggleStyle(NolaSwitchToggleStyle())
        }
    }

    private var tabs: some View {
        TabView(selection: selectedTabBinding) {
            tabContent(.chat)
                .tabItem { Label(L10n.chatTitle, image: NolaTab.chat.icon).accessibilityIdentifier("tab.chat") }
                .tag(NolaTab.chat)
            tabContent(.activity)
                .tabItem { Label(String(localized: "information.activity"), image: NolaTab.activity.icon).accessibilityIdentifier("tab.activity") }
                .tag(NolaTab.activity)
            tabContent(.information)
                .tabItem { Label(String(localized: "navigation.library"), image: NolaTab.information.icon).accessibilityIdentifier("tab.information") }
                .tag(NolaTab.information)
            tabContent(.settings)
                .tabItem { Label(L10n.settings, image: NolaTab.settings.icon).accessibilityIdentifier("tab.settings") }
                .tag(NolaTab.settings)
        }
        .environment(\.symbolVariants, .none)
    }

    @ViewBuilder
    private func tabContent(_ tab: NolaTab, compact: Bool = false) -> some View {
        switch tab {
        case .chat:
            ChatNavigationView(requestedConversationID: $requestedConversationID) {
                if compact { compactNavigation(for: .chat) }
            }
            .accessibilityIdentifier("screen.chat")
        case .activity:
            NavigationStack {
                VStack(spacing: 0) {
                    IOSConversationActivityView(isRootTab: true)
                    if compact { compactNavigation(for: .activity) }
                }
            }
        case .information:
            IOSInformationView(
                path: $informationPath,
                pendingRequests: $informationRequests,
                rootFooter: compact ? AnyView(compactNavigation(for: .information)) : nil
            )
        case .settings:
            SettingsView(
                rootFooter: compact ? AnyView(compactNavigation(for: .settings)) : nil
            )
        }
    }

    private func compactNavigation(for tab: NolaTab) -> some View {
        IOSKeyboardAwareBottomBar {
            MainTabBottomBar(
                selectedTab: tab,
                selectedTabBinding: selectedTabBinding
            )
        }
    }

    private var selectedTabBinding: Binding<NolaTab> {
        Binding(
            get: { overrideSelectedTab ?? NolaTab(rawValue: selectedTabRawValue) ?? .chat },
            set: { nextTab in
                let current = overrideSelectedTab ?? NolaTab(rawValue: selectedTabRawValue) ?? .chat
                guard nextTab != current else { return }
                NolaHaptics.selection()
                if overrideSelectedTab != nil {
                    overrideSelectedTab = nextTab
                } else {
                    selectedTabRawValue = nextTab.rawValue
                }
            }
        )
    }

    private func enqueueInformation(_ destination: IOSWorkspaceDestination, notificationKey: String? = nil) {
        guard !informationRequests.contains(where: { $0.destination == destination && $0.notificationKey == notificationKey }) else { return }
        informationRequests.append(IOSInformationNavigationRequest(destination: destination, notificationKey: notificationKey))
    }

    private func select(_ tab: NolaTab) {
        if overrideSelectedTab != nil {
            overrideSelectedTab = tab
        } else {
            selectedTabRawValue = tab.rawValue
        }
    }
}

enum NolaTab: String, Hashable, CaseIterable {
    case activity
    case chat
    case information
    case settings

    var title: String {
        switch self {
        case .activity: String(localized: "information.activity")
        case .chat: L10n.chatTitle
        case .information: String(localized: "navigation.library")
        case .settings: L10n.settings
        }
    }

    var icon: String {
        switch self {
        case .activity: return "nola-bell"
        case .chat: return "nola-chat"
        case .information: return "nola-folder"
        case .settings: return "nola-settings"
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
struct ChatNavigationView<RootFooter: View>: View {
    @EnvironmentObject private var container: ServiceContainer
    @Binding var requestedConversationID: UUID?
    @ViewBuilder let rootFooter: () -> RootFooter
    @State private var path: [UUID] = []
    @State private var readingPositions = ChatReadingPositions()
    @State private var search = ""
    @State private var expertContinuation: IOSExpertHistoryContinuation?

    @State private var selection: Task<Void, Never>?
    @State private var initialHistory: IOSOpeningHistory?

    private func selectConversation(_ id: UUID) {
        let started = ContinuousClock.now
        selection?.cancel()
        expertContinuation = nil
        initialHistory = nil
        let runtime = container.applicationRuntime
        let local = container.conversationStore is LocalConversationStore
        selection = Task { @MainActor in
            // A failed prefetch still opens the normal recovery/retry path.
            let history = local ? try? await IOSOpeningHistory.read(owner: id, runtime: runtime, started: started) : nil
            guard !Task.isCancelled, path.isEmpty else { return }
            initialHistory = history
            if container.chatManager.currentConversationId != id {
                container.chatManager.currentConversationId = id
            }
            IOSOpeningHistory.log.debug("Selection to push \(String(describing: started.duration(to: .now)), privacy: .public)")
            path.append(id)
            selection = nil
        }
    }

    var body: some View {
        NavigationStack(path: $path) {
            VStack(spacing: 0) {
                ChatConversationsList(search: $search, onSelect: selectConversation, onContinueExpert: { request in
                    selection?.cancel()
                    initialHistory = nil
                    expertContinuation = request
                    container.chatManager.currentConversationId = request.parentID
                    path = [request.parentID]
                })
                // Dock the floating capsule cleanly below the list so it never
                // occludes rows, while still travelling with the root on push/pop.
                rootFooter()
            }
            .navigationDestination(for: UUID.self) { id in
                ChatView(readingPositions: readingPositions, expertHistoryContinuation: expertContinuation,
                         history: initialHistory?.owner == id ? initialHistory : nil) {
                    guard path.last == id else { return }
                    path.removeLast()
                }
                    .id(id)
                    .onAppear {
                        guard let history = initialHistory, history.owner == id else { return }
                        IOSOpeningHistory.log.debug("Selection to appear \(String(describing: history.started.duration(to: .now)), privacy: .public)")
                        initialHistory = nil
                    }
                    .toolbar(.hidden, for: .tabBar)
            }
        }
        .onDisappear { selection?.cancel() }
        .onChange(of: path, initial: true) { _, value in
            if value.isEmpty {
                expertContinuation = nil
                initialHistory = nil
            }
        }
        .onChange(of: requestedConversationID, initial: true) { _, id in
            guard let id else { return }
            selection?.cancel()
            initialHistory = nil
            expertContinuation = nil
            container.chatManager.currentConversationId = id
            path = [id]
            requestedConversationID = nil
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaSearchConversations)) { note in
            selection?.cancel()
            search = note.object as? String ?? ""
            path = []
        }
    }
}

/// Keep keyboard-only layout state outside TabView's navigation and focus tree.
private struct IOSKeyboardAwareBottomBar<Content: View>: View {
    @State private var keyboardPresented = false
    @ViewBuilder var content: () -> Content

    var body: some View {
        content()
            .frame(height: keyboardPresented ? 0 : nil)
            .opacity(keyboardPresented ? 0 : 1)
            .clipped()
            .allowsHitTesting(!keyboardPresented)
            .accessibilityHidden(keyboardPresented)
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillShowNotification)) { _ in
                keyboardPresented = true
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in
                keyboardPresented = false
            }
    }
}

private struct MainTabBottomBar: View {
    let selectedTab: NolaTab
    let selectedTabBinding: Binding<NolaTab>
    @Environment(\.colorScheme) private var colorScheme
    @Namespace private var tabIndicator

    var body: some View {
        HStack(spacing: 4) {
            ForEach([NolaTab.chat, .activity, .information, .settings], id: \.self) { tab in
                let isSelected = selectedTab == tab
                Button {
                    withAnimation(.spring(response: 0.28, dampingFraction: 0.84)) {
                        selectedTabBinding.wrappedValue = tab
                    }
                } label: {
                    VStack(spacing: 2) {
                        Image(tab.icon).renderingMode(.template).resizable().scaledToFit()
                            .frame(width: 19, height: 19)
                        Text(tab.title)
                            .font(.system(size: 10, weight: isSelected ? .semibold : .medium))
                            .lineLimit(1)
                            .minimumScaleFactor(0.85)
                    }
                    .foregroundStyle(isSelected ? DesignTokens.contentColor : DesignTokens.mutedContentColor)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background {
                        if isSelected {
                            Capsule(style: .continuous)
                                .fill(colorScheme == .dark ? Color.white.opacity(0.13) : Color.black.opacity(0.065))
                                .matchedGeometryEffect(id: "tab", in: tabIndicator)
                        }
                    }
                    .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityLabel(Text(tab.title))
                .accessibilityIdentifier("main.tab.\(tab.rawValue)")
                .accessibilityAddTraits(isSelected ? .isSelected : [])
            }
        }
        .animation(.spring(response: 0.28, dampingFraction: 0.84), value: selectedTab)
        .padding(4)
        .frame(height: 54)
        .glassSurface(
            in: Capsule(style: .continuous),
            strong: true,
            borderColor: DesignTokens.hairlineBorderColor(for: colorScheme),
            borderWidth: 0.75,
            interactive: false
        )
        .padding(.horizontal, 14)
        .padding(.top, 4)
        .padding(.bottom, 6)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isTabBar)
    }
}

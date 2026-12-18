// SPDX-License-Identifier: Apache-2.0
// Unified cross-platform Notification Center inbox for macOS and iOS.

import SwiftUI
#if os(macOS)
import AppKit
import UserNotifications
typealias MacNotificationCenterView = AppleNotificationCenterView
#elseif os(iOS)
typealias NotificationCenterView = AppleNotificationCenterView
#endif

nonisolated private func appleNotifText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    guard keyed == key else { return keyed }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

nonisolated private enum AppleNotificationDateFormat {
    static func relative(_ date: Date) -> String {
        RelativeDateTimeFormatter().localizedString(for: date, relativeTo: Date())
    }
}

#if os(macOS)
enum MacNotificationCenterLayoutPolicy {
    static func usesCompactNavigation(availableWidth: CGFloat) -> Bool {
        availableWidth < 760
    }
}
#elseif os(iOS)
enum FilterMode: String {
    case all
    case unread

    var title: String {
        switch self {
        case .all: return L10n.notificationsFilterAll
        case .unread: return L10n.notificationsFilterUnread
        }
    }
}

struct NotificationHistoryPages {
    struct Scope: Equatable, Hashable {
        let filter: FilterMode
        let query: String
    }

    private(set) var scope: Scope?
    private(set) var items: [NotificationEntity] = []
    private(set) var hasMore = false
    private(set) var retryMore = false
    private var offset = 0
    var nextOffset: Int { offset }

    mutating func read(scope next: Scope, more: Bool, limit: Int, fetch: (Int) throws -> [NotificationEntity]) throws {
        if more && (next != scope || !hasMore) { return }
        if scope != next {
            self = NotificationHistoryPages()
            scope = next
        }
        let start = more ? offset : 0
        do {
            let page = try fetch(start)
            var seen = more ? Set(items.map(\.id)) : []
            let unseen = page.filter { seen.insert($0.id).inserted }
            if more { items.append(contentsOf: unseen) } else { items = unseen }
            offset = start + page.count
            hasMore = page.count == limit
            retryMore = false
        } catch {
            retryMore = more
            throw error
        }
    }
}

@MainActor
private enum IOSNotificationHistoryCache {
    static var byScope: [NotificationHistoryPages.Scope: NotificationHistoryPages] = [:]
}

private struct NotificationCenterRoute: Hashable {
    let entityId: String?
    let lookupKey: String

    init(entity: NotificationEntity) {
        self.entityId = entity.id
        self.lookupKey = entity.dedupeKey ?? entity.id
    }

    init(lookupKey: String) {
        self.entityId = nil
        self.lookupKey = lookupKey
    }
}
#endif

struct AppleNotificationCenterView: View {
    #if os(macOS)
    private enum Filter: String, CaseIterable, Identifiable {
        case all, unread, scheduled
        var id: String { rawValue }
        var title: String {
            switch self {
            case .all: return appleNotifText("mac.notifications.filter.all", "All")
            case .unread: return appleNotifText("mac.notifications.filter.unread", "Unread")
            case .scheduled: return appleNotifText("mac.notifications.filter.scheduled", "Scheduled")
            }
        }
    }

    @Environment(\.openWindow) private var openWindow
    @State private var store = MacNotificationCenterStore()
    @State private var selection: String?
    @State private var filter = Filter.all
    @State private var query = ""
    @FocusState private var searchFocused: Bool
    @State private var confirmsClearHistory = false
    @State private var pendingRemoval: MacNotificationInboxItem?
    @State private var compactDetailIsPresented = false

    var body: some View {
        VStack(spacing: 0) {
            macHeader
            if let errorMessage = store.errorMessage {
                MacInlineNotice(
                    title: appleNotifText("mac.notifications.error.title", "Notifications Could Not Be Updated"),
                    message: errorMessage,
                    kind: .failure,
                    actionTitle: appleNotifText("mac.notifications.refresh", "Refresh"),
                    action: { Task { await store.refresh() } },
                    dismiss: { store.errorMessage = nil }
                )
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.vertical, MacDesignTokens.Spacing.sm)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
            Divider().opacity(0.55)
            GeometryReader { proxy in
                if MacNotificationCenterLayoutPolicy.usesCompactNavigation(availableWidth: proxy.size.width) {
                    macCompactContent
                } else {
                    HSplitView {
                        macSidebar(showsEmptyState: false)
                            .frame(minWidth: 280, idealWidth: 320, maxWidth: 390)
                        macDetail
                            .frame(minWidth: 420, maxWidth: .infinity, maxHeight: .infinity)
                    }
                }
            }
        }
        .background(MacPageBackground())
        .task { await store.refresh() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacNotificationsDidChange)) { _ in Task { await store.refresh() } }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in Task { await store.refresh() } }
        .onChange(of: filter) { _, _ in selection = nil; compactDetailIsPresented = false }
        .onChange(of: query) { _, _ in
            if let selection, !matchingItems.contains(where: { $0.id == selection }) {
                self.selection = nil; compactDetailIsPresented = false
            }
        }
        .onChange(of: store.items.map(\.id)) { _, ids in
            if let selection, !ids.contains(selection) {
                self.selection = nil; compactDetailIsPresented = false
            }
        }
        .confirmationDialog(appleNotifText("mac.notifications.clear.confirm.title", "Clear Notification History?"), isPresented: $confirmsClearHistory, titleVisibility: .visible) {
            Button(appleNotifText("base.js.confirm.cancel", "Cancel"), role: .cancel) {}
            Button(appleNotifText("mac.notifications.clear_history", "Clear History"), role: .destructive) {
                Task { await store.clearDelivered(); selection = nil }
            }
        } message: {
            Text(appleNotifText("mac.notifications.clear.confirm.message", "Delivered notification history will be removed. Scheduled notifications are kept."))
        }
        .confirmationDialog(
            pendingRemoval?.deliveryState == .scheduled
                ? appleNotifText("mac.notifications.cancel.confirm.title", "Cancel Scheduled Notification?")
                : appleNotifText("mac.notifications.remove.confirm.title", "Remove Notification?"),
            isPresented: Binding(get: { pendingRemoval != nil }, set: { if !$0 { pendingRemoval = nil } }),
            titleVisibility: .visible,
            presenting: pendingRemoval
        ) { item in
            Button(item.deliveryState == .scheduled ? appleNotifText("mac.notifications.cancel", "Cancel Notification") : appleNotifText("mac.notifications.remove", "Remove"), role: .destructive) {
                Task {
                    await store.remove(item)
                    if selection == item.id { selection = nil }
                    pendingRemoval = nil
                }
            }
            Button(appleNotifText("base.js.confirm.cancel", "Cancel"), role: .cancel) { pendingRemoval = nil }
        } message: { item in
            Text(item.deliveryState == .scheduled
                ? appleNotifText("mac.notifications.cancel.confirm.message", "This notification will no longer be delivered at its scheduled time.")
                : appleNotifText("mac.notifications.remove.confirm.message", "This notification will be removed from local history."))
        }
        .animation(.easeOut(duration: 0.18), value: store.errorMessage)
        .animation(MacDesignTokens.Motion.disclosureAnimation, value: compactDetailIsPresented)
    }

    @ViewBuilder
    private var macCompactContent: some View {
        if compactDetailIsPresented, selectedItem != nil {
            VStack(spacing: 0) {
                HStack {
                    Button { compactDetailIsPresented = false } label: {
                        Label(appleNotifText("mac.notifications.title", "Notifications"), systemImage: "chevron.left")
                    }
                    .buttonStyle(.borderless)
                    Spacer()
                }
                .padding(.horizontal, MacDesignTokens.Spacing.lg)
                .padding(.vertical, MacDesignTokens.Spacing.sm)
                .background(MacDesignColor.chrome.opacity(0.96))
                .overlay(alignment: .bottom) { Divider().opacity(0.55) }
                macDetail
            }
            .transition(.move(edge: .trailing).combined(with: .opacity))
        } else {
            macSidebar(showsEmptyState: true).transition(.move(edge: .leading).combined(with: .opacity))
        }
    }

    private var macHeader: some View {
        HStack(spacing: 10) {
            Image(systemName: "bell.badge")
                .font(.system(size: 14, weight: .semibold)).foregroundStyle(Color.accentColor)
                .frame(width: 28, height: 28)
                .background(Color.accentColor.opacity(0.1), in: RoundedRectangle(cornerRadius: 8))
            Text(appleNotifText("mac.notifications.title", "Notifications")).font(.headline)
            Spacer(minLength: 16)
            if store.isLoading && store.items.isEmpty { ProgressView().controlSize(.small) }
            Button { Task { await store.refresh() } } label: { Image(systemName: "arrow.clockwise") }
                .macToolbarIcon().disabled(store.isLoading && store.items.isEmpty)
                .help(appleNotifText("mac.notifications.refresh", "Refresh"))
                .accessibilityLabel(appleNotifText("mac.notifications.refresh", "Refresh"))
            Menu {
                Button(appleNotifText("mac.notifications.mark_all_read", "Mark All Read")) { Task { await store.markAllRead() } }
                    .disabled(store.unreadCount == 0)
                Divider()
                Button(appleNotifText("mac.notifications.clear_history", "Clear History"), role: .destructive) { confirmsClearHistory = true }
                    .disabled(store.items.allSatisfy { $0.deliveryState == .scheduled })
            } label: { Image(systemName: "ellipsis") }
                .menuStyle(MacToolbarMenuStyle())
                .help(appleNotifText("mac.notifications.actions", "Actions"))
                .accessibilityLabel(appleNotifText("mac.notifications.actions", "Actions"))
        }
        .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
        .frame(height: MacDesignTokens.Control.pageHeader)
        .background(MacDesignColor.chrome)
    }

    private func macSidebar(showsEmptyState: Bool) -> some View {
        VStack(spacing: 10) {
            Picker(appleNotifText("mac.notifications.filter.label", "Filter"), selection: $filter) {
                ForEach(Filter.allCases) { Text(filterTitle($0)).tag($0) }
            }
            .pickerStyle(.segmented).labelsHidden()

            HStack(spacing: 6) {
                TextField(appleNotifText("mac.notifications.search", "Search notifications"), text: $query)
                    .textFieldStyle(.roundedBorder).focused($searchFocused)
                    .accessibilityIdentifier("mac.notifications.search")
                if !query.isEmpty {
                    Button { query = ""; searchFocused = true } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary)
                    }
                    .buttonStyle(MacInlineIconButtonStyle(size: 24))
                    .accessibilityIdentifier("mac.notifications.search.clear")
                    .accessibilityLabel(String(localized: "Clear Search"))
                }
            }

            List {
                if needsAuthorizationAttention { authorizationSection }
                if !inboxItems.isEmpty {
                    Section(appleNotifText("mac.notifications.inbox", "Inbox")) {
                        ForEach(inboxItems) { selectableRow($0) }
                    }
                }
                if !scheduledItems.isEmpty {
                    Section(appleNotifText("mac.notifications.scheduled", "Scheduled")) {
                        ForEach(scheduledItems) { selectableRow($0) }
                    }
                }
                if matchingItems.isEmpty, !store.isLoading {
                    (showsEmptyState ? AnyView(macEmptyState) : AnyView(macCompactEmptyState))
                        .listRowBackground(Color.clear)
                }
            }
            .listStyle(.sidebar).scrollContentBackground(.hidden)
        }
        .padding(12)
        .background(MacDesignColor.sidebar)
    }

    private var authorizationSection: some View {
        let (title, symbol, color): (String, String, Color) = {
            switch store.authorizationStatus {
            case .authorized, .provisional, .ephemeral: return (appleNotifText("mac.notifications.status.enabled", "Notifications enabled"), "checkmark.circle.fill", .green)
            case .denied: return (appleNotifText("mac.notifications.status.disabled", "Notifications disabled"), "xmark.circle.fill", .red)
            case .notDetermined: return (appleNotifText("mac.notifications.status.unconfigured", "Notifications not configured"), "questionmark.circle.fill", .orange)
            @unknown default: return (appleNotifText("mac.notifications.status.unavailable", "Notification status unavailable"), "exclamationmark.circle.fill", .secondary)
            }
        }()
        return Section {
            HStack(spacing: 9) {
                Image(systemName: symbol).foregroundStyle(color).frame(width: 18)
                VStack(alignment: .leading, spacing: 2) {
                    Text(title).font(.system(size: 13, weight: .semibold))
                    Text(appleNotifText("mac.notifications.permission.detail", "System delivery permission")).font(.system(size: 11.5)).foregroundStyle(.secondary)
                }
                Spacer()
                if store.authorizationStatus == .notDetermined {
                    Button(appleNotifText("mac.notifications.permission.enable", "Enable")) { Task { await store.requestAuthorization() } }
                        .buttonStyle(.nolaProminent).controlSize(.small)
                } else if store.authorizationStatus == .denied {
                    Button(appleNotifText("mac.notifications.permission.settings", "Open Settings")) {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") { NSWorkspace.shared.open(url) }
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                }
            }
            .padding(.vertical, 4)
        }
    }

    @ViewBuilder
    private var macDetail: some View {
        if store.isLoading && store.items.isEmpty {
            MacLoadingState(appleNotifText("mac.notifications.loading", "Loading notifications…"))
                .frame(maxWidth: .infinity, maxHeight: .infinity).background(MacPageBackground())
        } else if let item = selectedItem {
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    ViewThatFits(in: .horizontal) {
                        HStack(alignment: .top, spacing: 16) {
                            notificationIdentity(item); Spacer(minLength: 18); detailActions(item)
                        }
                        VStack(alignment: .leading, spacing: 16) {
                            notificationIdentity(item); detailActions(item)
                        }
                    }
                    Text(item.body.isEmpty ? appleNotifText("mac.notifications.no_details", "No additional details") : item.body)
                        .font(.body).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        .padding(18).frame(maxWidth: .infinity, alignment: .leading)
                        .macPanel(cornerRadius: MacDesignTokens.Radius.floating)
                }
                .padding(34).frame(maxWidth: 860, alignment: .leading).frame(maxWidth: .infinity, alignment: .topLeading)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).background(MacPageBackground())
        } else if matchingItems.isEmpty && !store.isLoading {
            macEmptyState
        } else {
            ContentUnavailableView(appleNotifText("mac.notifications.select", "Select a Notification"), systemImage: "bell")
        }
    }

    @ViewBuilder
    private var macEmptyState: some View {
        if store.items.isEmpty && filter == .all && query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            VStack(spacing: MacDesignTokens.Spacing.lg) {
                Image(systemName: "bell.slash").font(.system(size: 21, weight: .medium)).foregroundStyle(Color.accentColor)
                    .frame(width: 48, height: 48).background(Color.accentColor.opacity(0.085), in: RoundedRectangle(cornerRadius: 13))
                Text(appleNotifText("mac.notifications.empty.title", "No Notifications")).font(.title3.weight(.semibold))
                Text(appleNotifText("mac.notifications.empty.detail", "Agent completions and scheduled notifications will appear here."))
                    .font(.callout).foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 420)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ContentUnavailableView {
                Label(appleNotifText("mac.notifications.empty.filtered.title", "No Matching Notifications"), systemImage: "line.3.horizontal.decrease.circle")
            } description: {
                Text(appleNotifText("mac.notifications.empty.filtered.detail", "Adjust the search or filter to see more notifications."))
            } actions: {
                Button(appleNotifText("mac.notifications.empty.filtered.reset", "Reset Filters")) {
                    query = ""; filter = .all; searchFocused = true
                }
                .buttonStyle(.nolaProminent).accessibilityIdentifier("mac.notifications.resetFilters")
            }
        }
    }

    private var macCompactEmptyState: some View {
        let isUnfiltered = store.items.isEmpty && filter == .all && query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return VStack(spacing: 6) {
            Image(systemName: isUnfiltered ? "bell.slash" : "line.3.horizontal.decrease.circle").font(.system(size: 16, weight: .medium)).foregroundStyle(.secondary)
            Text(isUnfiltered ? appleNotifText("mac.notifications.empty.title", "No Notifications") : appleNotifText("mac.notifications.empty.filtered.title", "No Matching Notifications"))
                .font(.callout.weight(.medium)).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity).padding(.vertical, 24)
    }

    private func deliveryStatusLabel(_ item: MacNotificationInboxItem, colorForDelivered: Color) -> some View {
        let scheduled = item.deliveryState == .scheduled
        return Label(
            scheduled ? appleNotifText("mac.notifications.status.scheduled", "Scheduled") : appleNotifText("mac.notifications.status.delivered", "Delivered"),
            systemImage: scheduled ? "clock" : "checkmark.circle"
        )
        .font(.caption.weight(.medium))
        .foregroundStyle(scheduled ? MacDesignColor.warning : colorForDelivered)
    }

    private func removeActionTitle(for item: MacNotificationInboxItem) -> String {
        item.deliveryState == .scheduled
            ? appleNotifText("mac.notifications.cancel", "Cancel Notification")
            : appleNotifText("mac.notifications.remove", "Remove")
    }

    private func notificationIdentity(_ item: MacNotificationInboxItem) -> some View {
        HStack(alignment: .top, spacing: 16) {
            Image(systemName: item.deliveryState == .scheduled ? "clock.badge.fill" : "bell.badge.fill")
                .font(.system(size: 24, weight: .medium))
                .foregroundStyle(item.deliveryState == .scheduled ? MacDesignColor.warning : Color.accentColor)
                .frame(width: 48, height: 48).background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 13))
            VStack(alignment: .leading, spacing: 5) {
                Text(appleNotifText(item.title, item.title)).font(.system(size: 19, weight: .semibold)).fixedSize(horizontal: false, vertical: true)
                Text(item.date.formatted(date: .abbreviated, time: .shortened)).font(.callout).foregroundStyle(.secondary)
                deliveryStatusLabel(item, colorForDelivered: MacDesignColor.success)
            }
        }
    }

    private func detailActions(_ item: MacNotificationInboxItem) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) { detailActionButtons(item) }
            VStack(alignment: .leading, spacing: 8) { detailActionButtons(item) }
        }
    }

    @ViewBuilder
    private func detailActionButtons(_ item: MacNotificationInboxItem) -> some View {
        if let conversationID = item.conversationID {
            Button { openConversation(conversationID, from: item) } label: {
                Label(appleNotifText("mac.notifications.open_conversation", "Open Conversation"), systemImage: "arrow.up.forward")
            }.buttonStyle(.nolaProminent)
        }
        if !item.isRead, item.deliveryState != .scheduled {
            Button(appleNotifText("mac.notifications.mark_read", "Mark Read")) { Task { await store.markRead(item) } }
        }
        Button(removeActionTitle(for: item), role: .destructive) { pendingRemoval = item }
    }

    private func row(_ item: MacNotificationInboxItem) -> some View {
        HStack(alignment: .top, spacing: 10) {
            ZStack(alignment: .topTrailing) {
                Image(systemName: item.deliveryState == .scheduled ? "clock.fill" : "bell.fill")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(item.deliveryState == .scheduled ? MacDesignColor.warning : Color.accentColor)
                    .frame(width: 30, height: 30)
                    .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                if !item.isRead, item.deliveryState != .scheduled {
                    Circle().fill(Color.accentColor).frame(width: 7, height: 7)
                        .overlay { Circle().stroke(MacDesignColor.panel, lineWidth: 1.5) }
                        .offset(x: 2, y: -2)
                }
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(appleNotifText(item.title, item.title)).font(.callout.weight(item.isRead ? .regular : .semibold)).lineLimit(1)
                if !item.body.isEmpty {
                    Text(appleNotifText(item.body, item.body)).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                }
                HStack(spacing: 5) {
                    deliveryStatusLabel(item, colorForDelivered: .secondary)
                    Spacer(minLength: 4)
                    Text(AppleNotificationDateFormat.relative(item.date)).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                }
            }
            if item.conversationID != nil {
                Image(systemName: "arrow.up.forward").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
            }
        }
        .padding(.vertical, 6)
        .onTapGesture(count: 2) { if let id = item.conversationID { openConversation(id, from: item) } }
        .contextMenu {
            if let conversationID = item.conversationID {
                Button { openConversation(conversationID, from: item) } label: {
                    Label(appleNotifText("mac.notifications.open_conversation", "Open Conversation"), systemImage: "arrow.up.forward")
                }
                Divider()
            }
            if !item.isRead, item.deliveryState != .scheduled {
                Button(appleNotifText("mac.notifications.mark_read", "Mark Read")) { Task { await store.markRead(item) } }
            }
            Button(removeActionTitle(for: item), role: .destructive) { pendingRemoval = item }
        }
    }

    private func markOpened(_ item: MacNotificationInboxItem) {
        guard !item.isRead, item.deliveryState != .scheduled else { return }
        Task { await store.markRead(item) }
    }

    private func openConversation(_ id: String, from item: MacNotificationInboxItem) {
        markOpened(item)
        openWindow(value: id)
    }

    private func selectableRow(_ item: MacNotificationInboxItem) -> some View {
        Button {
            selection = item.id; compactDetailIsPresented = true; markOpened(item)
        } label: {
            row(item).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .macSelectableListRow(isSelected: selection == item.id)
        .accessibilityAddTraits(selection == item.id ? .isSelected : [])
        .accessibilityIdentifier("mac.notification.item.\(item.id)")
    }

    private var selectedItem: MacNotificationInboxItem? { selection.flatMap { id in store.items.first { $0.id == id } } }
    private var matchingItems: [MacNotificationInboxItem] {
        let trimmed = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return store.items.filter { item in
            let matchesFilter = switch filter {
            case .all: true
            case .unread: item.deliveryState != .scheduled && !item.isRead
            case .scheduled: item.deliveryState == .scheduled
            }
            guard matchesFilter else { return false }
            return trimmed.isEmpty || item.title.localizedCaseInsensitiveContains(trimmed) || item.body.localizedCaseInsensitiveContains(trimmed)
        }
    }
    private var inboxItems: [MacNotificationInboxItem] { matchingItems.filter { $0.deliveryState != .scheduled } }
    private var scheduledItems: [MacNotificationInboxItem] { matchingItems.filter { $0.deliveryState == .scheduled } }
    private var needsAuthorizationAttention: Bool {
        switch store.authorizationStatus {
        case .notDetermined, .denied: return true
        case .authorized, .provisional, .ephemeral: return false
        @unknown default: return true
        }
    }
    private func filterTitle(_ filter: Filter) -> String {
        let count = switch filter {
        case .all: store.items.count
        case .unread: store.unreadCount
        case .scheduled: store.items.filter { $0.deliveryState == .scheduled }.count
        }
        return "\(filter.title) (\(count))"
    }

    #elseif os(iOS)
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject var container: ServiceContainer
    @State private var history: NotificationHistoryPages
    @State private var isLoading: Bool
    @State private var isLoadingMore = false
    @State private var filter: FilterMode = .all
    @State private var query = ""
    @State private var searchPresented = false
    @State private var navPath = NavigationPath()
    @State private var suppressNextNotificationRefresh = false
    @State private var queryRefreshTask: Task<Void, Never>? = nil
    @State private var handledDeepLinkRequest: String?
    @State private var embeddedDeepLink: NotificationCenterRoute?
    @State private var loadError: String?
    @State private var operationError: String?
    @State private var isMarkingAllRead = false

    private let pageSize = 25
    let initialDeepLinkKey: String?
    let ownsNavigationStack: Bool
    let deepLinkRequestID: UUID?

    private var scope: NotificationHistoryPages.Scope {
        .init(filter: filter, query: query.trimmingCharacters(in: .whitespacesAndNewlines))
    }
    private var items: [NotificationEntity] { history.items }

    init(initialDeepLinkKey: String? = nil, ownsNavigationStack: Bool = true, deepLinkRequestID: UUID? = nil) {
        self.initialDeepLinkKey = initialDeepLinkKey
        self.ownsNavigationStack = ownsNavigationStack
        self.deepLinkRequestID = deepLinkRequestID
        let cached = IOSNotificationHistoryCache.byScope[.init(filter: .all, query: "")]
        _history = State(initialValue: cached ?? NotificationHistoryPages())
        _isLoading = State(initialValue: cached == nil)
    }

    var body: some View {
        if ownsNavigationStack {
            NavigationStack(path: $navPath) {
                iosContent.navigationDestination(for: NotificationCenterRoute.self) { detailDestination(for: $0) }
            }
        } else {
            iosContent.navigationDestination(item: $embeddedDeepLink) { detailDestination(for: $0) }
        }
    }

    private var iosContent: some View {
        Group {
            if let loadError, items.isEmpty {
                VStack {
                    NolaInlineEmptyState(
                        icon: "exclamationmark.arrow.triangle.2.circlepath",
                        title: NSLocalizedString("notifications.load_failed.title", value: "Couldn't load notifications", comment: "Notification load error title"),
                        message: loadError, tint: .orange,
                        actionTitle: NSLocalizedString("common.retry", value: "Retry", comment: "Retry"),
                        action: { Task { await loadHistory() } }
                    )
                    .padding(.horizontal, DesignTokens.spacing_lg).padding(.top, DesignTokens.spacing_lg)
                    Spacer()
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else if history.scope == nil || (isLoading && items.isEmpty) {
                ProgressView().controlSize(.regular).tint(DesignTokens.primaryColor).padding(18)
                    .background(DesignTokens.primaryColor.opacity(0.07), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                    .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
                    .frame(maxWidth: .infinity, maxHeight: .infinity).transition(.opacity)
            } else if items.isEmpty {
                iosEmptyState
            } else {
                List {
                    if let errorMessage = loadError ?? operationError {
                        Section {
                            HStack(alignment: .top, spacing: 10) {
                                Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                                Text(errorMessage).font(.footnote).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .leading)
                                if loadError != nil {
                                    Button(NSLocalizedString("common.retry", value: "Retry", comment: "Retry")) {
                                        Task { if history.retryMore { await loadMore() } else { await loadHistory(showLoading: false) } }
                                    }
                                    .buttonStyle(.borderless).frame(minHeight: 44)
                                } else {
                                    Button { operationError = nil } label: {
                                        Image(systemName: "xmark").frame(width: 44, height: 44).contentShape(Rectangle())
                                    }
                                    .buttonStyle(.borderless)
                                    .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close"))
                                }
                            }
                            .listRowBackground(DesignTokens.surfaceColor)
                        }
                    }
                    ForEach(groupedByDay(items.sorted(by: { $0.createdAt > $1.createdAt })), id: \.0) { day, list in
                        Section(header: Text(day)) {
                            ForEach(list) { item in
                                notificationLink(for: item)
                                    .listRowInsets(EdgeInsets(top: 5, leading: 16, bottom: 5, trailing: 16))
                                    .listRowSeparator(.hidden).listRowBackground(Color.clear)
                                    .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                        if !item.isRead {
                                            Button(L10n.notificationsMarkRead) { Task { await markRead(item) } }
                                                .tint(DesignTokens.choiceSelectedFillColor)
                                        }
                                    }
                                    .contextMenu {
                                        if !item.isRead {
                                            Button(L10n.notificationsMarkRead) { Task { await markRead(item) } }
                                        }
                                    }
                            }
                        }
                    }
                    if history.hasMore && loadError == nil {
                        Button { Task { await loadMore() } } label: {
                            HStack {
                                Spacer()
                                if isLoadingMore { ProgressView() } else { Text(L10n.notificationsLoadMore) }
                                Spacer()
                            }
                            .frame(minHeight: 44).contentShape(Rectangle())
                        }
                        .disabled(isLoadingMore).listRowBackground(DesignTokens.backgroundColor)
                    }
                }
                .listStyle(.plain).scrollContentBackground(.hidden)
                .refreshable { await loadHistory(showLoading: false) }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar)
        .navigationTitle(L10n.notificationsTitle)
        .toolbar {
            if ownsNavigationStack {
                ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { dismiss() } }
            }
            ToolbarItem(placement: .navigationBarTrailing) {
                if !items.isEmpty || filter != .all || !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Menu {
                        Picker(L10n.notificationsFilterTitle, selection: $filter) {
                            Text(L10n.notificationsFilterAll).tag(FilterMode.all)
                            Text(L10n.notificationsFilterUnread).tag(FilterMode.unread)
                        }
                    } label: { Label(filter.title, systemImage: "line.3.horizontal.decrease.circle") }
                }
            }
            ToolbarItem(placement: .navigationBarTrailing) {
                if isMarkingAllRead || items.contains(where: { !$0.isRead }) {
                    Button {
                        Task { isMarkingAllRead = true; await markAllRead(); isMarkingAllRead = false }
                    } label: {
                        if isMarkingAllRead { ProgressView() } else { Label(L10n.notificationsMarkAllRead, systemImage: "checkmark.circle") }
                    }
                    .disabled(isMarkingAllRead)
                }
            }
        }
        .searchable(text: $query, isPresented: $searchPresented, placement: .navigationBarDrawer(displayMode: .always), prompt: Text(L10n.notificationsSearchPlaceholder))
        .task(id: deepLinkRequestID?.uuidString ?? initialDeepLinkKey ?? "") {
            let request = deepLinkRequestID?.uuidString ?? initialDeepLinkKey
            await loadHistory(showLoading: history.scope == nil)
            guard !Task.isCancelled, let request, request != handledDeepLinkRequest, let key = initialDeepLinkKey else { return }
            handledDeepLinkRequest = request
            let route = NotificationCenterRoute(lookupKey: key)
            if ownsNavigationStack { navPath.append(route) } else { embeddedDeepLink = route }
        }
        .onChange(of: filter) { _, _ in
            if let cached = IOSNotificationHistoryCache.byScope[scope] {
                history = cached
            }
            Task { await loadHistory(showLoading: false) }
        }
        .onChange(of: query) { _, _ in
            queryRefreshTask?.cancel()
            queryRefreshTask = Task { @MainActor in
                try? await Task.sleep(nanoseconds: 350_000_000)
                guard !Task.isCancelled else { return }
                await loadHistory(showLoading: false)
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaNotificationsUpdated)) { _ in
            if suppressNextNotificationRefresh { suppressNextNotificationRefresh = false; return }
            Task { await loadHistory(showLoading: false) }
        }
        .onDisappear { queryRefreshTask?.cancel(); queryRefreshTask = nil }
    }

    private var iosEmptyState: some View {
        let normalizedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return VStack {
            if !normalizedQuery.isEmpty {
                NolaInlineEmptyState(
                    icon: "magnifyingglass",
                    title: NSLocalizedString("notifications.empty.search.title", value: "No matching notifications", comment: "No matching notifications title"),
                    message: NSLocalizedString("notifications.empty.search.message", value: "Try another search or clear the current query.", comment: "No matching notifications message"),
                    tint: .blue,
                    actionTitle: NSLocalizedString("notifications.empty.search.clear", value: "Clear search", comment: "Clear notification search"),
                    action: { query = ""; searchPresented = false }
                )
            } else {
                NolaInlineEmptyState(
                    icon: filter == .unread ? "checkmark.circle" : "bell.slash",
                    title: filter == .unread
                        ? NSLocalizedString("notifications.empty.unread.title", value: "No unread notifications", comment: "No unread notifications")
                        : NSLocalizedString("notifications.empty.all.title", value: "No notifications yet", comment: "Empty notification history"),
                    message: filter == .unread ? NSLocalizedString("notifications.empty.unread.message", value: "You're all caught up.", comment: "All notifications handled") : nil,
                    tint: filter == .unread ? .green : .secondary
                )
            }
            Spacer()
        }
        .padding(.horizontal, DesignTokens.spacing_lg).padding(.top, DesignTokens.spacing_lg)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func notificationLink(for item: NotificationEntity) -> some View {
        let route = NotificationCenterRoute(entity: item)
        if ownsNavigationStack {
            NavigationLink(value: route) { NotificationCenterRow(entity: item).id(item.id) }
        } else {
            NavigationLink { detailDestination(for: route) } label: { NotificationCenterRow(entity: item).id(item.id) }
        }
    }

    private func detailDestination(for route: NotificationCenterRoute) -> some View {
        let initial = route.entityId.flatMap { id in items.first { $0.id == id } }
            ?? items.first { $0.id == route.lookupKey || $0.dedupeKey == route.lookupKey }
        return NotificationDetailView(dedupeKey: route.lookupKey, notificationId: route.entityId, initialEntity: initial)
            .environmentObject(container)
    }

    @MainActor
    private func loadHistory(showLoading: Bool = true) async {
        if showLoading { isLoading = true }
        do { loadError = nil; try await readPage(more: false) }
        catch {
            loadError = error.localizedDescription
            container.logger.log(.error, "NotificationCenter", "Failed to load notification history", metadata: ["error": error.localizedDescription])
        }
        if showLoading { isLoading = false }
    }

    @MainActor
    private func markRead(_ item: NotificationEntity, refreshList: Bool = true) async {
        operationError = nil
        if let manager = container.notificationManager {
            suppressNextNotificationRefresh = true
            do { try manager.markAsRead(id: item.id) }
            catch {
                suppressNextNotificationRefresh = false
                operationError = error.localizedDescription
                container.logger.log(.error, "NotificationCenter", "Failed to mark local notification read", metadata: ["error": error.localizedDescription])
            }
        }
        if refreshList { await loadHistory(showLoading: false) }
    }

    @MainActor
    private func markAllRead() async {
        operationError = nil
        if let manager = container.notificationManager {
            suppressNextNotificationRefresh = true
            do { try manager.markAllRead() }
            catch {
                suppressNextNotificationRefresh = false
                operationError = error.localizedDescription
                container.logger.log(.error, "NotificationCenter", "Failed to mark local notifications read", metadata: ["error": error.localizedDescription])
            }
        }
        await loadHistory(showLoading: false)
    }

    @MainActor
    private func loadMore() async {
        guard !isLoadingMore, history.scope == scope, history.hasMore else { return }
        isLoadingMore = true
        do { try await readPage(more: true); loadError = nil }
        catch {
            loadError = error.localizedDescription
            container.logger.log(.error, "NotificationCenter", "Failed to load more notifications", metadata: ["error": error.localizedDescription])
        }
        isLoadingMore = false
    }

    @MainActor
    private func readPage(more: Bool) async throws {
        let current = scope
        guard let manager = container.notificationManager else { throw CocoaError(.fileReadUnknown) }
        if more && (history.scope != current || !history.hasMore) { return }
        let start = more ? history.nextOffset : 0
        let page = try await manager.fetchHistoryAsync(limit: pageSize, offset: start, unreadOnly: current.filter == .unread, query: current.query)
        guard scope == current, !Task.isCancelled else { return }
        if more && history.nextOffset != start { return }
        try history.read(scope: current, more: more, limit: pageSize) { _ in page }
        IOSNotificationHistoryCache.byScope[current] = history
    }

    private func groupedByDay(_ list: [NotificationEntity]) -> [(String, [NotificationEntity])] {
        let df = DateFormatter(); df.dateStyle = .medium
        let map = Dictionary(grouping: list) { df.string(from: $0.createdAt) }
        return map.sorted { a, b in
            if let da = df.date(from: a.key), let db = df.date(from: b.key) { return da > db }
            return a.key > b.key
        }
    }

    struct NotificationCenterRow: View {
        let entity: NotificationEntity

        var body: some View {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous).fill(sourceColor.opacity(0.12)).frame(width: 40, height: 40)
                    Image(systemName: sourceIcon).font(.system(size: 16, weight: .semibold)).foregroundStyle(sourceColor)
                }
                VStack(alignment: .leading, spacing: 7) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(entity.title.map { NSLocalizedString($0, value: $0, comment: "Notification title") } ?? L10n.notificationsTitle)
                            .font(.body.weight(entity.isRead ? .medium : .semibold)).foregroundStyle(.primary).lineLimit(2)
                        Spacer(minLength: 6)
                        if !entity.isRead {
                            Circle().fill(DesignTokens.primaryColor).frame(width: 7, height: 7).accessibilityLabel(L10n.notificationsFilterUnread)
                        }
                    }
                    if let body = entity.body, !body.isEmpty {
                        Text(NSLocalizedString(body, value: body, comment: "Notification body")).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                    }
                    HStack(spacing: 8) {
                        Text(sourceLabel).font(.caption.weight(.semibold)).foregroundStyle(sourceColor)
                        Spacer(minLength: 8)
                        Text(AppleNotificationDateFormat.relative(entity.createdAt)).font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            .padding(14)
            .background(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).fill(entity.isRead ? DesignTokens.surfaceColor : DesignTokens.primaryColor.opacity(0.075)))
            .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(entity.isRead ? Color.primary.opacity(0.08) : DesignTokens.primaryColor.opacity(0.22), lineWidth: 1))
            .contentShape(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .accessibilityElement(children: .combine)
            .accessibilityValue(entity.isRead ? L10n.notificationsRead : L10n.notificationsFilterUnread)
        }

        private var sourceStyle: (icon: String, color: Color, label: String) {
            switch entity.source?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "calendar": return ("calendar", .indigo, NSLocalizedString("notifications.source.calendar", value: "Calendar", comment: ""))
            case "reminder": return ("checkmark.circle", DesignTokens.primaryColor, NSLocalizedString("notifications.source.reminder", value: "Reminder", comment: ""))
            case "url", "web": return ("globe", .cyan, NSLocalizedString("notifications.source.web", value: "Web", comment: ""))
            case "health": return ("heart.fill", .pink, NSLocalizedString("notifications.source.health", value: "Health", comment: ""))
            case "contact": return ("person.crop.circle", .teal, NSLocalizedString("notifications.source.contact", value: "Contacts", comment: ""))
            case "agent", "assistant": return ("bell.fill", .secondary, NSLocalizedString("activity.agent", value: "Agent", comment: ""))
            case "automation", "scheduled", "plan": return ("bell.fill", .secondary, NSLocalizedString("activity.plan", value: "Scheduled", comment: ""))
            case "chat", "conversation": return ("bell.fill", .secondary, NSLocalizedString("tab.chat", value: "Chat", comment: ""))
            case "memory": return ("bell.fill", .secondary, NSLocalizedString("memory.title", value: "Memory", comment: ""))
            case "system", "", nil: return ("bell.fill", .secondary, NSLocalizedString("notifications.source.system", value: "System", comment: ""))
            default:
                let raw = entity.source ?? ""
                let localized = NSLocalizedString(raw, value: raw, comment: "")
                return ("bell.fill", .secondary, localized.isEmpty ? NSLocalizedString("notifications.source.system", value: "System", comment: "") : localized)
            }
        }
        private var sourceIcon: String { sourceStyle.icon }
        private var sourceColor: Color { sourceStyle.color }
        private var sourceLabel: String { sourceStyle.label }
    }
    #endif
}

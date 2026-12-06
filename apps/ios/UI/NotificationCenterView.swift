// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements NotificationCenterView logic in the iOS UI layer.
// - Interfaces:
//   - FilterMode
//   - NotificationCenterView
//   - NotificationCenterView_Previews
// - APIs:
//   - none
//
import SwiftUI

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
    struct Scope: Equatable {
        let filter: FilterMode
        let query: String
    }

    private(set) var scope: Scope?
    private(set) var items: [NotificationEntity] = []
    private(set) var hasMore = false
    private(set) var retryMore = false
    private var offset = 0
    var nextOffset: Int { offset }

    mutating func read(scope next: Scope, more: Bool, limit: Int,
                       fetch: (Int) throws -> [NotificationEntity]) throws {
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

struct NotificationCenterView: View {
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject var container: ServiceContainer
    @State private var history = NotificationHistoryPages()
    private var scope: NotificationHistoryPages.Scope {
        .init(filter: filter, query: query.trimmingCharacters(in: .whitespacesAndNewlines))
    }
    // Keep the previous list visible while a new scope (filter/search) is loading.
    private var items: [NotificationEntity] { history.items }
    @State private var isLoading: Bool = true
    @State private var isLoadingMore: Bool = false
    private let pageSize = 25
    @State private var filter: FilterMode = .all
    @State private var query: String = ""
    @State private var searchPresented = false
    @State private var navPath = NavigationPath()
    @State private var suppressNextNotificationRefresh = false
    @State private var queryRefreshTask: Task<Void, Never>? = nil
    @State private var handledDeepLinkRequest: String?
    @State private var embeddedDeepLink: NotificationCenterRoute?
    @State private var loadError: String?
    @State private var operationError: String?
    @State private var isMarkingAllRead = false
    let initialDeepLinkKey: String?
    let ownsNavigationStack: Bool
    let deepLinkRequestID: UUID?

    init(initialDeepLinkKey: String? = nil, ownsNavigationStack: Bool = true, deepLinkRequestID: UUID? = nil) {
        self.initialDeepLinkKey = initialDeepLinkKey
        self.ownsNavigationStack = ownsNavigationStack
        self.deepLinkRequestID = deepLinkRequestID
    }

    var body: some View {
        if ownsNavigationStack {
            NavigationStack(path: $navPath) {
                content
                    .notificationRouteDestination { route in
                        detailDestination(for: route)
                    }
            }
        } else {
            content.navigationDestination(item: $embeddedDeepLink) { route in
                detailDestination(for: route)
            }
        }
    }

    private var content: some View {
        Group {
            if let loadError, items.isEmpty {
                VStack {
                    NolaInlineEmptyState(
                        icon: "exclamationmark.arrow.triangle.2.circlepath",
                        title: NSLocalizedString("notifications.load_failed.title", value: "Couldn't load notifications", comment: "Notification load error title"),
                        message: loadError,
                        tint: .orange,
                        actionTitle: NSLocalizedString("common.retry", value: "Retry", comment: "Retry"),
                        action: {
                            Task { await loadHistory() }
                        }
                    )
                    .padding(.horizontal, DesignTokens.spacing_lg)
                    .padding(.top, DesignTokens.spacing_lg)
                    Spacer()
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else if history.scope == nil || (isLoading && items.isEmpty) {
                ProgressView()
                    .controlSize(.regular)
                    .tint(DesignTokens.primaryColor)
                    .padding(18)
                    .background(
                        DesignTokens.primaryColor.opacity(0.07),
                        in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    )
                    .overlay {
                        RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .transition(.opacity)
            } else if items.isEmpty {
                emptyState
            } else {
                List {
                    if let errorMessage = loadError ?? operationError {
                        Section {
                            HStack(alignment: .top, spacing: 10) {
                                Image(systemName: "exclamationmark.triangle.fill")
                                    .foregroundStyle(.orange)
                                Text(errorMessage)
                                    .font(.footnote)
                                    .foregroundStyle(.secondary)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                if loadError != nil {
                                    Button(NSLocalizedString("common.retry", value: "Retry", comment: "Retry")) {
                                        Task {
                                            if history.retryMore { await loadMore() }
                                            else { await loadHistory(showLoading: false) }
                                        }
                                    }
                                    .buttonStyle(.borderless)
                                    .frame(minHeight: 44)
                                } else {
                                    Button {
                                        operationError = nil
                                    } label: {
                                        Image(systemName: "xmark")
                                            .frame(width: 44, height: 44)
                                            .contentShape(Rectangle())
                                    }
                                    .buttonStyle(.borderless)
                                    .accessibilityLabel(NSLocalizedString("common.close", value: "Close", comment: "Close"))
                                }
                            }
                            .listRowBackground(DesignTokens.surfaceColor)
                        }
                    }
                    ForEach(groupedByDay(items.sorted(by: { $0.createdAt > $1.createdAt })), id: \.0) { (day, list) in
                        Section(header: Text(day)) {
                            ForEach(list) { item in
                                notificationLink(for: item)
                                .listRowInsets(EdgeInsets(top: 5, leading: 16, bottom: 5, trailing: 16))
                                .listRowSeparator(.hidden)
                                .listRowBackground(Color.clear)
                                .swipeActions(edge: .trailing, allowsFullSwipe: true) {
                                    if !item.isRead {
                                        Button(L10n.notificationsMarkRead) {
                                            Task { await markRead(item) }
                                        }
                                        .tint(DesignTokens.choiceSelectedFillColor)
                                    }
                                }
                                .contextMenu {
                                    if !item.isRead {
                                        Button(L10n.notificationsMarkRead) {
                                            Task { await markRead(item) }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if history.hasMore && loadError == nil {
                        Button {
                            Task { await loadMore() }
                        } label: {
                            HStack {
                                Spacer()
                                if isLoadingMore {
                                    ProgressView()
                                } else {
                                    Text(L10n.notificationsLoadMore)
                                }
                                Spacer()
                            }
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .disabled(isLoadingMore)
                        .listRowBackground(DesignTokens.backgroundColor)
                    }
                }
                .listStyle(.plain)
                .scrollContentBackground(.hidden)
                .refreshable {
                    await loadHistory(showLoading: false)
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar)
        .navigationTitle(L10n.notificationsTitle)
        .toolbar {
            if ownsNavigationStack {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.close) { dismiss() }
                }
            }
            ToolbarItem(placement: .navigationBarTrailing) {
                if !items.isEmpty || filter != .all || !query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Menu {
                        Picker(L10n.notificationsFilterTitle, selection: $filter) {
                            Text(L10n.notificationsFilterAll).tag(FilterMode.all)
                            Text(L10n.notificationsFilterUnread).tag(FilterMode.unread)
                        }
                    } label: {
                        Label(filter.title, systemImage: "line.3.horizontal.decrease.circle")
                    }
                }
            }
            ToolbarItem(placement: .navigationBarTrailing) {
                if isMarkingAllRead || items.contains(where: { !$0.isRead }) {
                    Button {
                        Task {
                            isMarkingAllRead = true
                            await markAllRead()
                            isMarkingAllRead = false
                        }
                    } label: {
                        if isMarkingAllRead {
                            ProgressView()
                        } else {
                            Label(L10n.notificationsMarkAllRead, systemImage: "checkmark.circle")
                        }
                    }
                    .disabled(isMarkingAllRead)
                }
            }
        }
        .searchable(
            text: $query, isPresented: $searchPresented,
            placement: .navigationBarDrawer(displayMode: .always),
            prompt: Text(L10n.notificationsSearchPlaceholder)
        )
        .task(id: deepLinkRequestID?.uuidString ?? initialDeepLinkKey ?? "") {
            let request = deepLinkRequestID?.uuidString ?? initialDeepLinkKey
            await loadHistory(showLoading: items.isEmpty)
            guard !Task.isCancelled, let request, request != handledDeepLinkRequest,
                  let key = initialDeepLinkKey else { return }
            handledDeepLinkRequest = request
            let route = NotificationCenterRoute(lookupKey: key)
            if ownsNavigationStack { navPath.append(route) }
            else { embeddedDeepLink = route }
        }
        .onChange(of: filter) { _, _ in Task { await loadHistory(showLoading: false) } }
        .onChange(of: query) { _, _ in
            queryRefreshTask?.cancel()
            queryRefreshTask = Task { @MainActor in
                try? await Task.sleep(nanoseconds: 350_000_000)
                guard !Task.isCancelled else { return }
                await loadHistory(showLoading: false)
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaNotificationsUpdated)) { _ in
            if suppressNextNotificationRefresh {
                suppressNextNotificationRefresh = false
                return
            }
            Task { await loadHistory(showLoading: false) }
        }
        .onDisappear {
            queryRefreshTask?.cancel()
            queryRefreshTask = nil
        }
    }

    @ViewBuilder
    private var emptyState: some View {
        let normalizedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        VStack {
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
                    message: filter == .unread
                        ? NSLocalizedString("notifications.empty.unread.message", value: "You're all caught up.", comment: "All notifications handled")
                        : nil,
                    tint: filter == .unread ? .green : .secondary
                )
            }
            Spacer()
        }
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.top, DesignTokens.spacing_lg)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func notificationLink(for item: NotificationEntity) -> some View {
        let route = NotificationCenterRoute(entity: item)
        if ownsNavigationStack {
            NavigationLink(value: route) {
                NotificationCenterRow(entity: item)
                    .id(item.id)
            }
        } else {
            NavigationLink {
                detailDestination(for: route)
            } label: {
                NotificationCenterRow(entity: item)
                    .id(item.id)
            }
        }
    }

    @ViewBuilder
    private func detailDestination(for route: NotificationCenterRoute) -> some View {
        let initialEntity = initialEntity(for: route)
        NotificationDetailView(
            dedupeKey: route.lookupKey,
            notificationId: route.entityId,
            initialEntity: initialEntity
        )
        .environmentObject(container)
    }

    @MainActor
    private func loadHistory(showLoading: Bool = true) async {
        if showLoading {
            isLoading = true
        }
        do {
            loadError = nil
            try await readPage(more: false)
        } catch {
            loadError = error.localizedDescription
            container.logger.log(.error, "NotificationCenter", "Failed to load notification history", metadata: ["error": error.localizedDescription])
        }
        if showLoading {
            isLoading = false
        }
    }

    @MainActor
    private func markRead(_ item: NotificationEntity, refreshList: Bool = true) async {
        operationError = nil
        if let manager = container.notificationManager {
            suppressNextNotificationRefresh = true
            do {
                try manager.markAsRead(id: item.id)
            } catch {
                suppressNextNotificationRefresh = false
                operationError = error.localizedDescription
                container.logger.log(.error, "NotificationCenter", "Failed to mark local notification read", metadata: ["error": error.localizedDescription])
            }
        }
        if refreshList {
            await loadHistory(showLoading: false)
        }
    }

    @MainActor
    private func markAllRead() async {
        operationError = nil
        if let manager = container.notificationManager {
            suppressNextNotificationRefresh = true
            do {
                try manager.markAllRead()
            } catch {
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
        do {
            try await readPage(more: true)
            loadError = nil
        } catch {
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
        let limit = pageSize
        let start = more ? history.nextOffset : 0
        let page = try await manager.fetchHistoryAsync(limit: limit, offset: start, unreadOnly: current.filter == .unread, query: current.query)
        // Discard stale results if the scope changed (or the list moved) while fetching.
        guard scope == current, !Task.isCancelled else { return }
        if more && history.nextOffset != start { return }
        try history.read(scope: current, more: more, limit: limit) { _ in page }
    }

    private func initialEntity(for route: NotificationCenterRoute) -> NotificationEntity? {
        if let entityId = route.entityId, let exact = items.first(where: { $0.id == entityId }) {
            return exact
        }
        return items.first { $0.id == route.lookupKey || $0.dedupeKey == route.lookupKey }
    }

    private func groupedByDay(_ list: [NotificationEntity]) -> [(String, [NotificationEntity])] {
        var map: [String: [NotificationEntity]] = [:]
        let df = DateFormatter()
        df.dateStyle = .medium
        for it in list {
            let key = df.string(from: it.createdAt)
            var arr = map[key] ?? []
            arr.append(it)
            map[key] = arr
        }
        // Sort keys by most recent day first
        let sorted = map.sorted { a, b in
            // parse back to date for ordering (fallback to string order)
            let dfa = df.date(from: a.key)
            let dfb = df.date(from: b.key)
            if let da = dfa, let db = dfb { return da > db }
            return a.key > b.key
        }
        return sorted.map { ($0.key, $0.value) }
    }

    struct NotificationCenterRow: View {
        let entity: NotificationEntity

        var body: some View {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(sourceColor.opacity(0.12))
                        .frame(width: 40, height: 40)
                    Image(systemName: sourceIcon)
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(sourceColor)
                }

                VStack(alignment: .leading, spacing: 7) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(entity.title.map { NSLocalizedString($0, value: $0, comment: "Notification title") } ?? L10n.notificationsTitle)
                            .font(.body.weight(entity.isRead ? .medium : .semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                        Spacer(minLength: 6)
                        if !entity.isRead {
                            Circle()
                                .fill(DesignTokens.primaryColor)
                                .frame(width: 7, height: 7)
                                .accessibilityLabel(L10n.notificationsFilterUnread)
                        }
                    }

                    if let body = entity.body, !body.isEmpty {
                        Text(NSLocalizedString(body, value: body, comment: "Notification body"))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }

                    HStack(spacing: 8) {
                        Text(sourceLabel)
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(sourceColor)
                        Spacer(minLength: 8)
                        Text(RelativeDateTimeFormatter().localizedString(for: entity.createdAt, relativeTo: Date()))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
            }
            .padding(14)
            .background(
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .fill(
                        entity.isRead
                            ? DesignTokens.surfaceColor
                            : DesignTokens.primaryColor.opacity(0.075)
                    )
            )
            .overlay(
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .strokeBorder(
                        entity.isRead
                            ? Color.primary.opacity(0.08)
                            : DesignTokens.primaryColor.opacity(0.22),
                        lineWidth: 1
                    )
            )
            .contentShape(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .accessibilityElement(children: .combine)
            .accessibilityValue(entity.isRead ? L10n.notificationsRead : L10n.notificationsFilterUnread)
        }

        private var sourceIcon: String {
            switch entity.source?.lowercased() {
            case "calendar": return "calendar"
            case "reminder": return "checkmark.circle"
            case "url", "web": return "globe"
            case "health": return "heart.fill"
            case "contact": return "person.crop.circle"
            default: return "bell.fill"
            }
        }

        private var sourceColor: Color {
            switch entity.source?.lowercased() {
            case "calendar": return .indigo
            case "reminder": return DesignTokens.primaryColor
            case "url", "web": return .cyan
            case "health": return .pink
            case "contact": return .teal
            default: return .secondary
            }
        }

        private var sourceLabel: String {
            switch entity.source?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "calendar":
                return NSLocalizedString("notifications.source.calendar", value: "Calendar", comment: "Notification source calendar")
            case "reminder":
                return NSLocalizedString("notifications.source.reminder", value: "Reminder", comment: "Notification source reminder")
            case "url", "web":
                return NSLocalizedString("notifications.source.web", value: "Web", comment: "Notification source web")
            case "health":
                return NSLocalizedString("notifications.source.health", value: "Health", comment: "Notification source health")
            case "contact":
                return NSLocalizedString("notifications.source.contact", value: "Contacts", comment: "Notification source contacts")
            case "agent", "assistant":
                return NSLocalizedString("activity.agent", value: "Agent", comment: "Notification source agent")
            case "automation", "scheduled", "plan":
                return NSLocalizedString("activity.plan", value: "Scheduled", comment: "Notification source automation")
            case "chat", "conversation":
                return NSLocalizedString("tab.chat", value: "Chat", comment: "Notification source chat")
            case "memory":
                return NSLocalizedString("memory.title", value: "Memory", comment: "Notification source memory")
            case "system", "", nil:
                return NSLocalizedString("notifications.source.system", value: "System", comment: "Notification source system")
            default:
                let raw = entity.source ?? ""
                let localized = NSLocalizedString(raw, value: raw, comment: "Notification source")
                return localized.isEmpty
                    ? NSLocalizedString("notifications.source.system", value: "System", comment: "Notification source system")
                    : localized
            }
        }
    }
}

private extension String {
    var takeIfNotEmpty: String? { isEmpty ? nil : self }
}

private extension View {
    func notificationRouteDestination<Destination: View>(
        @ViewBuilder destination: @escaping (NotificationCenterRoute) -> Destination
    ) -> some View {
        navigationDestination(for: NotificationCenterRoute.self, destination: destination)
    }
}

struct NotificationCenterView_Previews: PreviewProvider {
    static var previews: some View {
        NotificationCenterView()
            .environmentObject(ServiceContainer())
    }
}

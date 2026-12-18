// SPDX-License-Identifier: Apache-2.0
// Unified Apple notification inbox and store models.
import Foundation
#if os(macOS)
import AppKit
import Observation
import UserNotifications
#endif

// MARK: - Shared Ordering Helper

nonisolated enum AppleNotificationOrdering {
    static func sortNewestFirst<Item>(_ items: [Item], date: (Item) -> Date, id: (Item) -> String) -> [Item] {
        items.sorted {
            let lhsDate = date($0)
            let rhsDate = date($1)
            if lhsDate != rhsDate { return lhsDate > rhsDate }
            return id($0) > id($1)
        }
    }
}

// MARK: - macOS Notification Center Store

#if os(macOS)
nonisolated struct MacNotificationInboxItem: Identifiable, Codable, Hashable, Sendable {
    enum DeliveryState: String, Codable, Hashable, Sendable {
        case delivered
        case scheduled
        case history
    }

    let identifier: String
    let title: String
    let body: String
    let date: Date
    let deliveryState: DeliveryState
    let conversationID: String?
    var isRead: Bool

    var id: String { identifier }
}

extension Notification.Name {
    nonisolated static let nolaMacNotificationsDidChange = Notification.Name("nola.mac.notifications.didChange")
}

actor MacNotificationHistoryRepository {
    static let shared = MacNotificationHistoryRepository()

    private let fileManager = FileManager.default
    private let maximumItems = 500
    private let fileURL: URL

    init(supportRoot: URL = MacAppEnvironment.shared.supportRoot) {
        fileURL = supportRoot.appendingPathComponent("Notifications", isDirectory: true)
            .appendingPathComponent("history.json")
    }

    func items() -> [MacNotificationInboxItem] {
        guard let data = try? Data(contentsOf: fileURL),
              let decoded = try? JSONDecoder().decode([MacNotificationInboxItem].self, from: data) else {
            return []
        }
        return AppleNotificationOrdering.sortNewestFirst(decoded, date: \.date, id: \.identifier)
    }

    func record(_ item: MacNotificationInboxItem) {
        var values = items()
        values.removeAll { $0.identifier == item.identifier }
        values.insert(item, at: 0)
        persist(Array(values.prefix(maximumItems)))
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    /// Durable notification consumers must not acknowledge a swallowed write error.
    func recordCommitted(_ item: MacNotificationInboxItem) throws {
        var values: [MacNotificationInboxItem] = []
        if fileManager.fileExists(atPath: fileURL.path) {
            values = try JSONDecoder().decode([MacNotificationInboxItem].self, from: Data(contentsOf: fileURL))
        }
        if values.contains(where: { $0.identifier == item.identifier }) { return }
        values.insert(item, at: 0)
        try fileManager.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try JSONEncoder().encode(Array(values.prefix(maximumItems))).write(to: fileURL, options: .atomic)
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    func markRead(identifier: String, fallbackItem: MacNotificationInboxItem? = nil) {
        var values = items()
        if let index = values.firstIndex(where: { $0.identifier == identifier }) {
            values[index].isRead = true
        } else if var item = fallbackItem {
            item.isRead = true
            values.insert(item, at: 0)
            values = Array(deduplicated(values).prefix(maximumItems))
        } else {
            return
        }
        persist(values)
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    func markAllRead(including deliveredItems: [MacNotificationInboxItem] = []) {
        var values = items()
        for index in values.indices { values[index].isRead = true }
        let existingIDs = Set(values.map(\.identifier))
        let missingDelivered = deliveredItems.compactMap { item -> MacNotificationInboxItem? in
            guard !existingIDs.contains(item.identifier) else { return nil }
            var readItem = item
            readItem.isRead = true
            return readItem
        }
        if !missingDelivered.isEmpty {
            let merged = AppleNotificationOrdering.sortNewestFirst(missingDelivered + values, date: \.date, id: \.identifier)
            values = Array(deduplicated(merged).prefix(maximumItems))
        }
        persist(values)
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    func remove(identifier: String) {
        var values = items()
        values.removeAll { $0.identifier == identifier }
        persist(values)
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    func clear() {
        persist([])
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    func replaceAll(_ restored: [MacNotificationInboxItem]) {
        let sorted = AppleNotificationOrdering.sortNewestFirst(restored, date: \.date, id: \.identifier)
        let values = Array(deduplicated(sorted).prefix(maximumItems))
        persist(values)
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    private func deduplicated(_ values: [MacNotificationInboxItem]) -> [MacNotificationInboxItem] {
        var seen = Set<String>()
        return values.filter { seen.insert($0.identifier).inserted }
    }

    private func persist(_ values: [MacNotificationInboxItem]) {
        do {
            try fileManager.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try JSONEncoder().encode(values).write(to: fileURL, options: .atomic)
        } catch {
            let message = error.localizedDescription
            Task { @MainActor in
                Logger.shared.log(.warn, "MacNotificationHistory", "Unable to persist notification history", metadata: [
                    "error": message,
                ])
            }
        }
    }
}

@MainActor
@Observable
final class MacNotificationCenterStore {
    private static var cachedItems: [MacNotificationInboxItem] = []
    private static var cachedAuthorizationStatus: UNAuthorizationStatus = .notDetermined
    private static var hasLoadedOnce = false

    var items: [MacNotificationInboxItem]
    var authorizationStatus: UNAuthorizationStatus
    var isLoading = false
    var isRefreshing = false
    var errorMessage: String?

    private let center = UNUserNotificationCenter.current()

    init() {
        self.items = Self.cachedItems
        self.authorizationStatus = Self.cachedAuthorizationStatus
    }

    var delivered: [MacNotificationInboxItem] {
        items.filter { $0.deliveryState == .delivered }
    }

    var scheduled: [MacNotificationInboxItem] {
        items.filter { $0.deliveryState == .scheduled }
    }

    var unreadCount: Int {
        items.filter { $0.deliveryState != .scheduled && !$0.isRead }.count
    }

    func refresh() async {
        guard !isRefreshing else { return }
        isRefreshing = true
        isLoading = items.isEmpty && !Self.hasLoadedOnce
        errorMessage = nil
        defer {
            isRefreshing = false
            isLoading = false
        }

        let settings = await center.notificationSettings()
        let deliveredNotifications = await center.deliveredNotifications()
        let pendingRequests = await center.pendingNotificationRequests()
        let historyItems = await MacNotificationHistoryRepository.shared.items()
        authorizationStatus = settings.authorizationStatus

        let readByIdentifier = Dictionary(
            historyItems.map { ($0.identifier, $0.isRead) },
            uniquingKeysWith: { first, _ in first }
        )

        let deliveredItems = deliveredNotifications.map { notification in
            makeItem(
                request: notification.request,
                date: notification.date,
                state: .delivered,
                isRead: readByIdentifier[notification.request.identifier] ?? false
            )
        }
        let pendingItems = pendingRequests.map { request in
            makeItem(
                request: request,
                date: scheduledDate(for: request.trigger),
                state: .scheduled,
                isRead: true
            )
        }
        let deliveredIdentifiers = Set(deliveredItems.map(\.identifier))
        let retainedHistory = historyItems
            .filter { !deliveredIdentifiers.contains($0.identifier) }
            .map {
                MacNotificationInboxItem(
                    identifier: $0.identifier,
                    title: $0.title,
                    body: $0.body,
                    date: $0.date,
                    deliveryState: .history,
                    conversationID: $0.conversationID,
                    isRead: $0.isRead
                )
            }
        items = AppleNotificationOrdering.sortNewestFirst(
            deliveredItems + retainedHistory + pendingItems,
            date: \.date,
            id: \.identifier
        )
        Self.cachedItems = items
        Self.cachedAuthorizationStatus = authorizationStatus
        Self.hasLoadedOnce = true
        updateDockBadge()
    }

    func requestAuthorization() async {
        do {
            _ = try await center.requestAuthorization(options: [.alert, .badge, .sound])
            await refresh()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    func remove(_ item: MacNotificationInboxItem) async {
        switch item.deliveryState {
        case .delivered, .history:
            center.removeDeliveredNotifications(withIdentifiers: [item.identifier])
        case .scheduled:
            center.removePendingNotificationRequests(withIdentifiers: [item.identifier])
        }
        await MacNotificationHistoryRepository.shared.remove(identifier: item.identifier)
        items.removeAll { $0.id == item.id }
        Self.cachedItems = items
        updateDockBadge()
    }

    func clearDelivered() async {
        center.removeAllDeliveredNotifications()
        await MacNotificationHistoryRepository.shared.clear()
        items.removeAll { $0.deliveryState != .scheduled }
        Self.cachedItems = items
        updateDockBadge()
    }

    func markRead(_ item: MacNotificationInboxItem) async {
        guard item.deliveryState != .scheduled else { return }
        await MacNotificationHistoryRepository.shared.markRead(identifier: item.identifier, fallbackItem: item)
        if let index = items.firstIndex(where: { $0.identifier == item.identifier }) {
            items[index].isRead = true
        }
        Self.cachedItems = items
        updateDockBadge()
    }

    func markAllRead() async {
        await MacNotificationHistoryRepository.shared.markAllRead(including: delivered)
        for index in items.indices where items[index].deliveryState != .scheduled {
            items[index].isRead = true
        }
        Self.cachedItems = items
        updateDockBadge()
    }

    private func makeItem(
        request: UNNotificationRequest,
        date: Date,
        state: MacNotificationInboxItem.DeliveryState,
        isRead: Bool
    ) -> MacNotificationInboxItem {
        let content = request.content
        let title = content.title.isEmpty ? String(localized: "Nola notification") : content.title
        return MacNotificationInboxItem(
            identifier: request.identifier,
            title: title,
            body: content.body,
            date: date,
            deliveryState: state,
            conversationID: content.userInfo["conversation_id"] as? String,
            isRead: isRead
        )
    }

    private func updateDockBadge() {
        NSApplication.shared.dockTile.badgeLabel = unreadCount > 0 ? String(unreadCount) : nil
    }

    private func scheduledDate(for trigger: UNNotificationTrigger?) -> Date {
        if let calendarTrigger = trigger as? UNCalendarNotificationTrigger {
            return calendarTrigger.nextTriggerDate() ?? .now
        }
        if let intervalTrigger = trigger as? UNTimeIntervalNotificationTrigger {
            return Date().addingTimeInterval(intervalTrigger.timeInterval)
        }
        return .now
    }
}
#endif

// MARK: - iOS Notification Store

#if os(iOS)
nonisolated public enum NotificationEntityStatus: String, Codable, Sendable {
    case pending
    case sent
    case failed
    case cancelled
}

nonisolated public struct NotificationEntity: Codable, Identifiable, Sendable {
    public var id: String
    public var requestId: String
    public var recordId: String?
    public var dedupeKey: String?
    public var source: String?
    public var title: String?
    public var body: String?
    public var status: NotificationEntityStatus
    public var attempts: Int
    public var sentAt: Date?
    public var deliveredAt: Date?
    public var isRead: Bool
    public var ekIdentifier: String?
    public var userAction: String?
    public var createdAt: Date

    public init(id: String = UUID().uuidString,
                requestId: String,
                recordId: String? = nil,
                dedupeKey: String? = nil,
                source: String? = nil,
                title: String? = nil,
                body: String? = nil,
                status: NotificationEntityStatus = .pending,
                attempts: Int = 0,
                sentAt: Date? = nil,
                deliveredAt: Date? = nil,
                isRead: Bool = false,
                ekIdentifier: String? = nil,
                userAction: String? = nil,
                createdAt: Date = Date()) {
        self.id = id
        self.requestId = requestId
        self.recordId = recordId
        self.dedupeKey = dedupeKey
        self.source = source
        self.title = title
        self.body = body
        self.status = status
        self.attempts = attempts
        self.sentAt = sentAt
        self.deliveredAt = deliveredAt
        self.isRead = isRead
        self.ekIdentifier = ekIdentifier
        self.userAction = userAction
        self.createdAt = createdAt
    }
}

public protocol NotificationStore {
    func save(_ entity: NotificationEntity) throws
    func fetchPending() throws -> [NotificationEntity]
    func fetchHistory(on date: Date) throws -> [NotificationEntity]
    func markSent(id: String) throws
    func markPending(id: String) throws
    func markRead(id: String) throws
    func markAllRead() throws
    func remove(id: String) throws
    nonisolated func fetchAll() throws -> [NotificationEntity]
    func findByDedupeKey(_ dedupeKey: String) throws -> [NotificationEntity]
    func findById(_ id: String) throws -> NotificationEntity?
    func markCancelled(id: String) throws
    func clearAll() throws
}

public extension NotificationStore {
    func clearAll() throws {
        for entity in try fetchAll() {
            try remove(id: entity.id)
        }
    }
}

func notificationStoreNotFoundError(id: String) -> NSError {
    NSError(
        domain: "NotificationStore",
        code: 0,
        userInfo: [NSLocalizedDescriptionKey: "Notification not found: \(id)"]
    )
}

nonisolated func normalizedNotificationOrder(_ entities: [NotificationEntity]) -> [NotificationEntity] {
    AppleNotificationOrdering.sortNewestFirst(entities, date: \.createdAt, id: \.id)
}

extension NotificationEntity {
    mutating func applySent(now: Date = Date()) {
        status = .sent
        sentAt = now
        deliveredAt = now
        attempts += 1
    }

    mutating func applyPending() {
        status = .pending
        sentAt = nil
        deliveredAt = nil
    }

    mutating func applyCancelled() {
        status = .cancelled
    }

    mutating func applyRead() {
        isRead = true
    }
}

/// Simple in-memory store useful for tests and early integration.
public final class InMemoryNotificationStore: NotificationStore {
    nonisolated(unsafe) private var db: [String: NotificationEntity] = [:]
    nonisolated private let lock = NSLock()

    public init() {}

    private func postNotificationsUpdated() {
        AppEventBus.postNotificationsUpdated()
    }

    private func mutateAndNotify(_ mutation: () throws -> Bool) throws {
        var didPost = false
        lock.lock(); defer {
            lock.unlock()
            if didPost { postNotificationsUpdated() }
        }
        didPost = try mutation()
    }

    public func save(_ entity: NotificationEntity) throws {
        try mutateAndNotify {
            db[entity.id] = entity
            return true
        }
    }

    public func fetchPending() throws -> [NotificationEntity] {
        lock.lock(); defer { lock.unlock() }
        return normalizedNotificationOrder(db.values.filter { $0.status == .pending })
    }

    public func fetchHistory(on date: Date) throws -> [NotificationEntity] {
        lock.lock(); defer { lock.unlock() }
        let cal = Calendar.current
        return normalizedNotificationOrder(db.values.filter { cal.isDate($0.createdAt, inSameDayAs: date) })
    }

    nonisolated public func fetchAll() throws -> [NotificationEntity] {
        lock.lock(); defer { lock.unlock() }
        return normalizedNotificationOrder(Array(db.values))
    }

    public func findByDedupeKey(_ dedupeKey: String) throws -> [NotificationEntity] {
        lock.lock(); defer { lock.unlock() }
        return normalizedNotificationOrder(db.values.filter { $0.dedupeKey == dedupeKey })
    }

    public func findById(_ id: String) throws -> NotificationEntity? {
        lock.lock(); defer { lock.unlock() }
        return db[id]
    }

    private func mutateEntity(id: String, _ apply: (inout NotificationEntity) -> Void) throws {
        try mutateAndNotify {
            guard var e = db[id] else { throw notificationStoreNotFoundError(id: id) }
            apply(&e)
            db[id] = e
            return true
        }
    }

    public func markSent(id: String) throws { try mutateEntity(id: id) { $0.applySent() } }
    public func markPending(id: String) throws { try mutateEntity(id: id) { $0.applyPending() } }
    public func markCancelled(id: String) throws { try mutateEntity(id: id) { $0.applyCancelled() } }
    public func markRead(id: String) throws { try mutateEntity(id: id) { $0.applyRead() } }

    public func markAllRead() throws {
        try mutateAndNotify {
            for (k, var e) in db {
                e.applyRead()
                db[k] = e
            }
            return true
        }
    }

    public func remove(id: String) throws {
        try mutateAndNotify {
            db.removeValue(forKey: id)
            return true
        }
    }

    public func clearAll() throws {
        try mutateAndNotify {
            db.removeAll()
            return true
        }
    }
}
#endif

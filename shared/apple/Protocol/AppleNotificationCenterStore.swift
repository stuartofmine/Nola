// SPDX-License-Identifier: AGPL-3.0-only
// Unified Apple notification inbox and store models.
import Foundation
#if os(macOS)
import AppKit
import Observation
import UserNotifications
#endif

nonisolated enum AppleNotificationOrdering {
    static func sortNewestFirst<Item>(_ items: [Item], date: (Item) -> Date, id: (Item) -> String) -> [Item] {
        items.sorted { let l = date($0), r = date($1); return l != r ? l > r : id($0) > id($1) }
    }
}

// MARK: - macOS Notification Center Store

#if os(macOS)
nonisolated struct MacNotificationInboxItem: Identifiable, Codable, Hashable, Sendable {
    enum DeliveryState: String, Codable, Hashable, Sendable { case delivered, scheduled, history }
    let identifier, title, body: String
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
        fileURL = supportRoot.appendingPathComponent("Notifications", isDirectory: true).appendingPathComponent("history.json")
    }

    func items() -> [MacNotificationInboxItem] {
        guard let data = try? Data(contentsOf: fileURL),
              let decoded = try? AppleJSONCodec.decoder.decode([MacNotificationInboxItem].self, from: data) else { return [] }
        return AppleNotificationOrdering.sortNewestFirst(decoded, date: \.date, id: \.identifier)
    }

    func record(_ item: MacNotificationInboxItem) {
        var values = items(); values.removeAll { $0.identifier == item.identifier }; values.insert(item, at: 0)
        saveAndNotify(Array(values.prefix(maximumItems)))
    }

    func recordCommitted(_ item: MacNotificationInboxItem) throws {
        var values: [MacNotificationInboxItem] = fileManager.fileExists(atPath: fileURL.path)
            ? try AppleJSONCodec.decoder.decode([MacNotificationInboxItem].self, from: Data(contentsOf: fileURL)) : []
        if values.contains(where: { $0.identifier == item.identifier }) { return }
        values.insert(item, at: 0)
        try fileManager.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try AppleJSONCodec.encoder.encode(Array(values.prefix(maximumItems))).write(to: fileURL, options: .atomic)
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }

    func markRead(identifier: String, fallbackItem: MacNotificationInboxItem? = nil) {
        var values = items()
        if let index = values.firstIndex(where: { $0.identifier == identifier }) { values[index].isRead = true }
        else if var item = fallbackItem { item.isRead = true; values.insert(item, at: 0); values = Array(deduplicated(values).prefix(maximumItems)) }
        else { return }
        saveAndNotify(values)
    }

    func markAllRead(including deliveredItems: [MacNotificationInboxItem] = []) {
        var values = items()
        for i in values.indices { values[i].isRead = true }
        let existingIDs = Set(values.map(\.identifier))
        let missing = deliveredItems.compactMap { item -> MacNotificationInboxItem? in
            guard !existingIDs.contains(item.identifier) else { return nil }
            var read = item; read.isRead = true; return read
        }
        if !missing.isEmpty {
            let merged = AppleNotificationOrdering.sortNewestFirst(missing + values, date: \.date, id: \.identifier)
            values = Array(deduplicated(merged).prefix(maximumItems))
        }
        saveAndNotify(values)
    }

    func remove(identifier: String) { var v = items(); v.removeAll { $0.identifier == identifier }; saveAndNotify(v) }
    func clear() { saveAndNotify([]) }
    func replaceAll(_ restored: [MacNotificationInboxItem]) {
        saveAndNotify(Array(deduplicated(AppleNotificationOrdering.sortNewestFirst(restored, date: \.date, id: \.identifier)).prefix(maximumItems)))
    }

    private func deduplicated(_ values: [MacNotificationInboxItem]) -> [MacNotificationInboxItem] {
        var seen = Set<String>(); return values.filter { seen.insert($0.identifier).inserted }
    }

    private func saveAndNotify(_ values: [MacNotificationInboxItem]) {
        do {
            try fileManager.createDirectory(at: fileURL.deletingLastPathComponent(), withIntermediateDirectories: true)
            try AppleJSONCodec.encoder.encode(values).write(to: fileURL, options: .atomic)
        } catch {
            let message = error.localizedDescription
            Task { @MainActor in Logger.shared.log(.warn, "MacNotificationHistory", "Unable to persist notification history", metadata: ["error": message]) }
        }
        NotificationCenter.default.post(name: .nolaMacNotificationsDidChange, object: nil)
    }
}

@MainActor @Observable
final class MacNotificationCenterStore {
    private static var cachedItems: [MacNotificationInboxItem] = []
    private static var cachedAuthorizationStatus: UNAuthorizationStatus = .notDetermined
    private static var hasLoadedOnce = false

    typealias CoreNotificationsLoader = @Sendable () throws -> [MacNotificationInboxItem]
    typealias CoreNotificationReadMarker = @Sendable (String?) throws -> Void

    var items: [MacNotificationInboxItem]
    var authorizationStatus: UNAuthorizationStatus
    var isLoading = false
    var isRefreshing = false
    var errorMessage: String?
    private let center = UNUserNotificationCenter.current()
    private let coreNotificationsLoader: CoreNotificationsLoader
    private let coreNotificationReadMarker: CoreNotificationReadMarker

    init(
        coreNotificationsLoader: @escaping CoreNotificationsLoader = {
            let locale = Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first
            return try MacApplicationPort.shared.listCoreNotifications(unreadOnly: false, locale: locale).map { core in
                MacNotificationInboxItem(
                    identifier: "core-notif-\(core.id)",
                    title: core.title,
                    body: core.body,
                    date: Date(timeIntervalSince1970: Double(core.createdAtMs) / 1_000.0),
                    deliveryState: .history,
                    conversationID: core.conversationID,
                    isRead: core.isRead
                )
            }
        },
        coreNotificationReadMarker: @escaping CoreNotificationReadMarker = { id in
            try MacApplicationPort.shared.markCoreNotificationRead(id: id)
        }
    ) {
        self.coreNotificationsLoader = coreNotificationsLoader
        self.coreNotificationReadMarker = coreNotificationReadMarker
        items = Self.cachedItems
        authorizationStatus = Self.cachedAuthorizationStatus
    }

    var delivered: [MacNotificationInboxItem] { items.filter { $0.deliveryState == .delivered } }
    var scheduled: [MacNotificationInboxItem] { items.filter { $0.deliveryState == .scheduled } }
    var unreadCount: Int { items.filter { $0.deliveryState != .scheduled && !$0.isRead }.count }

    func refresh() async {
        guard !isRefreshing else { return }
        isRefreshing = true; isLoading = items.isEmpty && !Self.hasLoadedOnce; errorMessage = nil
        defer { isRefreshing = false; isLoading = false }

        let settings = await center.notificationSettings()
        let deliveredNotifications = await center.deliveredNotifications()
        let pendingRequests = await center.pendingNotificationRequests()
        let historyItems = await MacNotificationHistoryRepository.shared.items()
        let loader = coreNotificationsLoader
        let coreItems = (try? await Task.detached(priority: .utility) { try loader() }.value) ?? []
        authorizationStatus = settings.authorizationStatus

        let coreReadByID = Dictionary(coreItems.map { ($0.identifier, $0.isRead) }, uniquingKeysWith: { first, _ in first })
        let readByID = Dictionary(historyItems.map { ($0.identifier, $0.isRead) }, uniquingKeysWith: { first, _ in first })
        let deliveredItems = deliveredNotifications.map {
            let id = $0.request.identifier
            let isRead = (readByID[id] ?? false) || (coreReadByID[id] ?? false)
            return makeItem(request: $0.request, date: $0.date, state: .delivered, isRead: isRead)
        }
        let pendingItems = pendingRequests.map { makeItem(request: $0, date: scheduledDate(for: $0.trigger), state: .scheduled, isRead: true) }
        var seenIDs = Set(deliveredItems.map(\.identifier))
        let mergedCoreItems = coreItems.compactMap { item -> MacNotificationInboxItem? in
            guard seenIDs.insert(item.identifier).inserted else { return nil }
            let isRead = item.isRead || (readByID[item.identifier] ?? false)
            return MacNotificationInboxItem(
                identifier: item.identifier, title: item.title, body: item.body, date: item.date,
                deliveryState: .history, conversationID: item.conversationID, isRead: isRead
            )
        }
        let retainedHistory = historyItems.compactMap { item -> MacNotificationInboxItem? in
            guard seenIDs.insert(item.identifier).inserted else { return nil }
            return MacNotificationInboxItem(
                identifier: item.identifier, title: item.title, body: item.body, date: item.date,
                deliveryState: .history, conversationID: item.conversationID, isRead: item.isRead
            )
        }
        items = AppleNotificationOrdering.sortNewestFirst(deliveredItems + mergedCoreItems + retainedHistory + pendingItems, date: \.date, id: \.identifier)
        Self.cachedItems = items; Self.cachedAuthorizationStatus = authorizationStatus; Self.hasLoadedOnce = true
        updateDockBadge()
    }

    func requestAuthorization() async {
        do { _ = try await center.requestAuthorization(options: [.alert, .badge, .sound]); await refresh() }
        catch { errorMessage = error.localizedDescription }
    }

    func remove(_ item: MacNotificationInboxItem) async {
        if item.deliveryState == .scheduled { center.removePendingNotificationRequests(withIdentifiers: [item.identifier]) }
        else { center.removeDeliveredNotifications(withIdentifiers: [item.identifier]) }
        await MacNotificationHistoryRepository.shared.remove(identifier: item.identifier)
        items.removeAll { $0.id == item.id }; syncCacheAndBadge()
    }

    func clearDelivered() async {
        center.removeAllDeliveredNotifications()
        await MacNotificationHistoryRepository.shared.clear()
        items.removeAll { $0.deliveryState != .scheduled }; syncCacheAndBadge()
    }

    func markRead(_ item: MacNotificationInboxItem) async {
        guard item.deliveryState != .scheduled else { return }
        await MacNotificationHistoryRepository.shared.markRead(identifier: item.identifier, fallbackItem: item)
        if item.identifier.hasPrefix("core-notif-") {
            let coreID = String(item.identifier.dropFirst("core-notif-".count))
            let marker = coreNotificationReadMarker
            _ = try? await Task.detached(priority: .utility) { try marker(coreID) }.value
        }
        if let index = items.firstIndex(where: { $0.identifier == item.identifier }) { items[index].isRead = true }
        syncCacheAndBadge()
    }

    func markAllRead() async {
        await MacNotificationHistoryRepository.shared.markAllRead(including: delivered)
        let marker = coreNotificationReadMarker
        _ = try? await Task.detached(priority: .utility) { try marker(nil) }.value
        for i in items.indices where items[i].deliveryState != .scheduled { items[i].isRead = true }
        syncCacheAndBadge()
    }

    private func syncCacheAndBadge() { Self.cachedItems = items; updateDockBadge() }
    private func updateDockBadge() { NSApplication.shared.dockTile.badgeLabel = unreadCount > 0 ? String(unreadCount) : nil }

    private func makeItem(request: UNNotificationRequest, date: Date, state: MacNotificationInboxItem.DeliveryState, isRead: Bool) -> MacNotificationInboxItem {
        let c = request.content
        return MacNotificationInboxItem(identifier: request.identifier, title: c.title.isEmpty ? String(localized: "Nola notification") : c.title,
                                        body: c.body, date: date, deliveryState: state, conversationID: c.userInfo["conversation_id"] as? String, isRead: isRead)
    }

    private func scheduledDate(for trigger: UNNotificationTrigger?) -> Date {
        if let cal = trigger as? UNCalendarNotificationTrigger { return cal.nextTriggerDate() ?? .now }
        if let interval = trigger as? UNTimeIntervalNotificationTrigger { return Date().addingTimeInterval(interval.timeInterval) }
        return .now
    }
}
#endif

// MARK: - iOS Notification Store

#if os(iOS)
nonisolated public enum NotificationEntityStatus: String, Codable, Sendable { case pending, sent, failed, cancelled }

nonisolated public struct NotificationEntity: Codable, Identifiable, Sendable {
    public var id, requestId: String
    public var recordId, dedupeKey, source, title, body: String?
    public var status: NotificationEntityStatus
    public var attempts: Int
    public var sentAt, deliveredAt: Date?
    public var isRead: Bool
    public var ekIdentifier, userAction: String?
    public var createdAt: Date

    public init(id: String = UUID().uuidString, requestId: String, recordId: String? = nil, dedupeKey: String? = nil,
                source: String? = nil, title: String? = nil, body: String? = nil, status: NotificationEntityStatus = .pending,
                attempts: Int = 0, sentAt: Date? = nil, deliveredAt: Date? = nil, isRead: Bool = false,
                ekIdentifier: String? = nil, userAction: String? = nil, createdAt: Date = Date()) {
        self.id = id; self.requestId = requestId; self.recordId = recordId; self.dedupeKey = dedupeKey
        self.source = source; self.title = title; self.body = body; self.status = status; self.attempts = attempts
        self.sentAt = sentAt; self.deliveredAt = deliveredAt; self.isRead = isRead
        self.ekIdentifier = ekIdentifier; self.userAction = userAction; self.createdAt = createdAt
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
    func clearAll() throws { for entity in try fetchAll() { try remove(id: entity.id) } }
}

func notificationStoreNotFoundError(id: String) -> NSError {
    NSError(domain: "NotificationStore", code: 0, userInfo: [NSLocalizedDescriptionKey: "Notification not found: \(id)"])
}

nonisolated func normalizedNotificationOrder(_ entities: [NotificationEntity]) -> [NotificationEntity] {
    AppleNotificationOrdering.sortNewestFirst(entities, date: \.createdAt, id: \.id)
}

extension NotificationEntity {
    mutating func applySent(now: Date = Date()) { status = .sent; sentAt = now; deliveredAt = now; attempts += 1 }
    mutating func applyPending() { status = .pending; sentAt = nil; deliveredAt = nil }
    mutating func applyCancelled() { status = .cancelled }
    mutating func applyRead() { isRead = true }
}

public final class InMemoryNotificationStore: NotificationStore {
    nonisolated(unsafe) private var db: [String: NotificationEntity] = [:]
    nonisolated private let lock = NSLock()
    public init() {}

    private func mutateAndNotify(_ mutation: () throws -> Bool) throws {
        var didPost = false
        lock.lock(); defer { lock.unlock(); if didPost { AppEventBus.postNotificationsUpdated() } }
        didPost = try mutation()
    }

    private func mutateEntity(id: String, _ apply: (inout NotificationEntity) -> Void) throws {
        try mutateAndNotify {
            guard var e = db[id] else { throw notificationStoreNotFoundError(id: id) }
            apply(&e); db[id] = e; return true
        }
    }

    public func save(_ entity: NotificationEntity) throws { try mutateAndNotify { db[entity.id] = entity; return true } }
    public func fetchPending() throws -> [NotificationEntity] { lock.lock(); defer { lock.unlock() }; return normalizedNotificationOrder(db.values.filter { $0.status == .pending }) }
    public func fetchHistory(on date: Date) throws -> [NotificationEntity] {
        lock.lock(); defer { lock.unlock() }
        let cal = Calendar.current
        return normalizedNotificationOrder(db.values.filter { cal.isDate($0.createdAt, inSameDayAs: date) })
    }
    nonisolated public func fetchAll() throws -> [NotificationEntity] { lock.lock(); defer { lock.unlock() }; return normalizedNotificationOrder(Array(db.values)) }
    public func findByDedupeKey(_ dedupeKey: String) throws -> [NotificationEntity] { lock.lock(); defer { lock.unlock() }; return normalizedNotificationOrder(db.values.filter { $0.dedupeKey == dedupeKey }) }
    public func findById(_ id: String) throws -> NotificationEntity? { lock.lock(); defer { lock.unlock() }; return db[id] }
    public func markSent(id: String) throws { try mutateEntity(id: id) { $0.applySent() } }
    public func markPending(id: String) throws { try mutateEntity(id: id) { $0.applyPending() } }
    public func markCancelled(id: String) throws { try mutateEntity(id: id) { $0.applyCancelled() } }
    public func markRead(id: String) throws { try mutateEntity(id: id) { $0.applyRead() } }
    public func markAllRead() throws { try mutateAndNotify { for (k, var e) in db { e.applyRead(); db[k] = e }; return true } }
    public func remove(id: String) throws { try mutateAndNotify { db.removeValue(forKey: id); return true } }
    public func clearAll() throws { try mutateAndNotify { db.removeAll(); return true } }
}
#endif

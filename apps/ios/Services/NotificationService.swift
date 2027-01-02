// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import UserNotifications

public enum NotificationServiceError: Error {
    case permissionDenied
    case schedulingFailed(Error)
    case storeError
}

/// Notification service for sending and managing local notifications.
public final class NotificationService {
    
    /// Notification priority levels
    public enum Priority: String, Codable {
        case high       // Urgent, immediate attention needed
        case medium     // Important but not urgent
        case low        // Nice to know, can be delayed
    }
    
    /// Configuration for notification behavior
    public struct Config {
        public var enableSound: Bool
        public var enableBadge: Bool
        public var maxNotificationsPerDay: Int
        public var deduplicationWindow: TimeInterval // seconds
        
        public static let `default` = Config(
            enableSound: true,
            enableBadge: true,
            maxNotificationsPerDay: 10,
            deduplicationWindow: 24 * 3600 // 24 hours
        )
    }
    
    private let config: Config
    private let logger: Logger
    private var sentNotifications: [String: Date] = [:] // dedupeKey -> sent time
    private var notificationMergeMap: [String: [String]] = [:] // dedupeKey -> merged keys

    // Persistence + synchronization: dedup window (24h default) must survive app relaunch,
    // and the in-memory dictionary must be safe to mutate from multiple async callers
    // without calling DispatchQueue.sync from Swift Concurrency tasks (avoids unsafeForcedSync).
    private static let sentNotificationsDefaultsKey = "nola.notifications.sent.v1"
    private let stateLock = NSLock()
    private let persistQueue = DispatchQueue(label: "nola.notificationService.persist", qos: .utility)

    public init(config: Config = .default, logger: Logger) {
        self.config = config
        self.logger = logger
        loadPersistedSentNotifications()
    }

    private func loadPersistedSentNotifications() {
        guard let raw = UserDefaults.standard.dictionary(forKey: Self.sentNotificationsDefaultsKey) as? [String: Double] else { return }
        let cutoff = Date().timeIntervalSince1970 - config.deduplicationWindow
        var restored: [String: Date] = [:]
        for (key, ts) in raw where ts >= cutoff {
            restored[key] = Date(timeIntervalSince1970: ts)
        }
        stateLock.withLock {
            self.sentNotifications = restored
        }
        if restored.count != raw.count {
            persistSentNotifications()
        }
    }

    /// Snapshot the dedup map (lock-protected) and asynchronously write it to UserDefaults.
    private func persistSentNotifications() {
        let snapshot = stateLock.withLock {
            self.sentNotifications.mapValues { $0.timeIntervalSince1970 }
        }
        persistQueue.async {
            UserDefaults.standard.set(snapshot, forKey: Self.sentNotificationsDefaultsKey)
        }
    }

    private func recordSent(_ dedupeKey: String, at date: Date = Date()) {
        stateLock.withLock {
            sentNotifications[dedupeKey] = date
        }
        persistSentNotifications()
    }

    private func sentDate(forKey key: String) -> Date? {
        stateLock.withLock { sentNotifications[key] }
    }

    private func allSentDates() -> [Date] {
        stateLock.withLock { Array(sentNotifications.values) }
    }

    private func removeSent(forKey key: String) {
        stateLock.withLock { _ = sentNotifications.removeValue(forKey: key) }
        persistSentNotifications()
    }

    // MARK: - Permissions

    private func ensureAuthorization(_ center: UNUserNotificationCenter) async throws {
        let settings = await center.notificationSettings()
        switch settings.authorizationStatus {
        case .authorized, .provisional, .ephemeral:
            return
        case .notDetermined:
            // Best-effort: request permission. In background this may fail silently.
            let granted = try await center.requestAuthorization(options: [.alert, .sound, .badge])
            if !granted {
                throw NotificationServiceError.permissionDenied
            }
        case .denied:
            throw NotificationServiceError.permissionDenied
        @unknown default:
            throw NotificationServiceError.permissionDenied
        }
    }
    
    // MARK: - Deduplication and Merging
    
    /// Check if notification should be skipped due to recent send
    private func shouldSkipDueToDuplication(_ dedupeKey: String) -> Bool {
        if let lastSent = sentDate(forKey: dedupeKey) {
            let elapsed = Date().timeIntervalSince(lastSent)
            return elapsed < config.deduplicationWindow
        }
        return false
    }
    
    
    
    // MARK: - Public Methods
    
    /// Send a notification for a candidate event
public func sendNotification(for candidate: NotificationCandidate, priority: Priority = .medium, notificationManager: NotificationManager? = nil) async throws {
        guard UserDefaults.standard.object(forKey: "enableNotifications") as? Bool ?? true else {
            return
        }
        // Check deduplication
        if shouldSkipDueToDuplication(candidate.dedupeKey) {
            logger.log(.debug, "NotificationService", NSLocalizedString("autogen.NotificationService.f93b1b1c", comment: "AUTOGEN"), metadata: ["key": candidate.dedupeKey])
            return
        }

        // Check daily limit
        if hasReachedDailyLimit() {
            logger.log(.warn, "NotificationService", NSLocalizedString("autogen.NotificationService.78d2e66d", comment: "AUTOGEN"))
            return
        }

        let center = UNUserNotificationCenter.current()

        // Ensure system authorization exists (otherwise scheduling may succeed but never display)
        try await ensureAuthorization(center)

        // Persist via NotificationManager if available (idempotent)
        var persistedEntityId: String? = nil
        if let nm = notificationManager {
            do {
                let ne = try nm.post(candidate: candidate)
                persistedEntityId = ne.id
            } catch {
                logger.log(.warn, "NotificationService", "Failed to persist notification candidate", metadata: ["error": error.localizedDescription])
            }
        }

        // Create notification content
        let content = createNotificationContent(for: candidate, priority: priority)

        // Use persisted entity id as request identifier when available
        let identifier = persistedEntityId ?? candidate.dedupeKey

        // Create request
        let request = UNNotificationRequest(
            identifier: identifier,
            content: content,
            trigger: nil // Immediate delivery
        )

        // Send notification
        try await center.add(request)

        // Record sent notification
        recordSent(candidate.dedupeKey)
        if let id = persistedEntityId {
            try? notificationManager?.markAsSent(id: id)
        }
        logger.log(.info, "NotificationService", NSLocalizedString("autogen.NotificationService.7d112e59", comment: "AUTOGEN"), metadata: [
            "key": candidate.dedupeKey,
            "priority": priority.rawValue,
            "title": candidate.event.title
        ])
    }
    
    /// Send a scheduled notification at a specific time
    public func scheduleNotification(
        for candidate: NotificationCandidate,
        at date: Date,
        priority: Priority = .medium,
        notificationManager: NotificationManager? = nil
    ) async throws {
        guard UserDefaults.standard.object(forKey: "enableNotifications") as? Bool ?? true else {
            return
        }
        // Check deduplication
        if shouldSkipDueToDuplication(candidate.dedupeKey) {
            logger.log(.debug, "NotificationService", NSLocalizedString("autogen.NotificationService.337bdb4b", comment: "AUTOGEN"), metadata: ["key": candidate.dedupeKey])
            return
        }

        let center = UNUserNotificationCenter.current()

        // Ensure system authorization exists (otherwise scheduling may succeed but never display)
        try await ensureAuthorization(center)

        // Persist via NotificationManager if available (idempotent)
        var persistedEntityId: String? = nil
        if let nm = notificationManager {
            do {
                let ne = try nm.post(candidate: candidate)
                persistedEntityId = ne.id
            } catch {
                logger.log(.warn, "NotificationService", "Failed to persist scheduled notification candidate", metadata: ["error": error.localizedDescription])
            }
        }

        // Create notification content
        let content = createNotificationContent(for: candidate, priority: priority)

        // Create trigger
        let components = Calendar.current.dateComponents([.year, .month, .day, .hour, .minute], from: date)
        let trigger = UNCalendarNotificationTrigger(dateMatching: components, repeats: false)

        // Use persisted id if available
        let identifier = persistedEntityId ?? candidate.dedupeKey

        // Create request
        let request = UNNotificationRequest(
            identifier: identifier,
            content: content,
            trigger: trigger
        )

        // Schedule notification
        try await center.add(request)

        // Record scheduled notification
        recordSent(candidate.dedupeKey)
        if let id = persistedEntityId {
            try? notificationManager?.markAsSent(id: id)
        }
        logger.log(.info, "NotificationService", NSLocalizedString("autogen.NotificationService.scheduled", comment: "AUTOGEN"), metadata: [
            "key": candidate.dedupeKey,
            "priority": priority.rawValue,
            "scheduledAt": ISO8601DateFormatter().string(from: date)
        ])
    }
    
    /// Cancel a pending notification
    public func cancelNotification(withKey key: String) {
        let center = UNUserNotificationCenter.current()
        center.removePendingNotificationRequests(withIdentifiers: [key])
        removeSent(forKey: key)
        logger.log(.info, "NotificationService", NSLocalizedString("autogen.NotificationService.ac4ec9aa", comment: "AUTOGEN"), metadata: ["key": key])
    }
    
    
    
    /// Setup notification categories with action buttons
    public func setupNotificationCategories() async {
        let center = UNUserNotificationCenter.current()
        
        // Calendar action category
        let calendarCategory = createCalendarCategory()
        
        // Reminder action category
        let reminderCategory = createReminderCategory()
        
        // Contact/Birthday action category
        let contactCategory = createContactCategory()
        
        // Dismiss action category
        let dismissCategory = createDismissCategory()
        
        // Set all categories
        center.setNotificationCategories([
            calendarCategory,
            reminderCategory,
            contactCategory,
            dismissCategory
        ])
        
        logger.log(.info, "NotificationService", NSLocalizedString("autogen.NotificationService.cbd8dc66", comment: "AUTOGEN"))
    }
    
    // MARK: - Private Methods
    
    private func createNotificationContent(
        for candidate: NotificationCandidate,
        priority: Priority,
        createdAt: Date? = nil
    ) -> UNMutableNotificationContent {
        let content = UNMutableNotificationContent()
        
        // Set title based on priority
        content.title = titleForPriority(priority)
        content.body = candidate.text
        
        // Set sound
        if config.enableSound {
            content.sound = priority == .high ? .defaultCritical : .default
        }
        
        // Set badge
        if config.enableBadge {
            content.badge = NSNumber(value: 1)
        }
        
        // Set category for action buttons
        content.categoryIdentifier = candidate.actionType.rawValue
        
        // Add user info. Use provided createdAt if available (canonical source), otherwise now.
        let createdAtDate = createdAt ?? Date()
        let createdAtString = ISO8601DateFormatter().string(from: createdAtDate)
        content.userInfo = [
            "eventId": candidate.event.id,
            "dedupeKey": candidate.dedupeKey,
            "priority": priority.rawValue,
            "source": candidate.event.source.rawValue,
            "createdAt": createdAtString
        ]
        
        // Set interruption level (iOS 15+)
        if #available(iOS 15.0, *) {
            switch priority {
            case .high:
                content.interruptionLevel = .timeSensitive
            case .medium:
                content.interruptionLevel = .active
            case .low:
                content.interruptionLevel = .passive
            }
        }
        
        return content
    }
    
    private func titleForPriority(_ priority: Priority) -> String {
        switch priority {
        case .high:
            return NSLocalizedString("autogen.NotificationService.24221727", comment: "AUTOGEN")
        case .medium:
            return NSLocalizedString("autogen.NotificationService.b92a5a6b", comment: "AUTOGEN")
        case .low:
            return NSLocalizedString("autogen.NotificationService.cd639880", comment: "AUTOGEN")
        }
    }
    
    private func hasReachedDailyLimit() -> Bool {
        let today = Calendar.current.startOfDay(for: Date())
        let todayNotifications = allSentDates().filter { sentDate in
            Calendar.current.isDate(sentDate, inSameDayAs: today)
        }
        return todayNotifications.count >= config.maxNotificationsPerDay
    }
    
    // MARK: - Action Categories
    
    private func createCalendarCategory() -> UNNotificationCategory {
        let openAction = UNNotificationAction(
            identifier: "OPEN_CALENDAR",
            title: NSLocalizedString("autogen.NotificationService.2a8dbcfb", comment: "AUTOGEN"),
            options: [.foreground]
        )
        
        let dismissAction = UNNotificationAction(
            identifier: "DISMISS",
            title: NSLocalizedString("autogen.NotificationService.d84129b8", comment: "AUTOGEN"),
            options: []
        )
        
        return UNNotificationCategory(
            identifier: ActionType.openCalendar.rawValue,
            actions: [openAction, dismissAction],
            intentIdentifiers: [],
            options: []
        )
    }
    
    private func createReminderCategory() -> UNNotificationCategory {
        let openAction = UNNotificationAction(
            identifier: "OPEN_REMINDER",
            title: NSLocalizedString("autogen.NotificationService.766ccd69", comment: "AUTOGEN"),
            options: [.foreground]
        )
        
        let dismissAction = UNNotificationAction(
            identifier: "DISMISS",
            title: NSLocalizedString("autogen.NotificationService.d84129b8", comment: "AUTOGEN"),
            options: []
        )
        
        return UNNotificationCategory(
            identifier: ActionType.openReminder.rawValue,
            actions: [openAction, dismissAction],
            intentIdentifiers: [],
            options: []
        )
    }
    
    private func createContactCategory() -> UNNotificationCategory {
        let openAction = UNNotificationAction(
            identifier: "OPEN_CALENDAR",
            title: NSLocalizedString("autogen.NotificationService.ed2cc287", comment: "AUTOGEN"),
            options: [.foreground]
        )
        
        let dismissAction = UNNotificationAction(
            identifier: "DISMISS",
            title: NSLocalizedString("autogen.NotificationService.c69a9153", comment: "AUTOGEN"),
            options: []
        )
        
        return UNNotificationCategory(
            identifier: "contact_birthday",
            actions: [openAction, dismissAction],
            intentIdentifiers: [],
            options: []
        )
    }
    
    private func createDismissCategory() -> UNNotificationCategory {
        let dismissAction = UNNotificationAction(
            identifier: "DISMISS",
            title: NSLocalizedString("autogen.NotificationService.cb63c62e", comment: "AUTOGEN"),
            options: []
        )
        
        return UNNotificationCategory(
            identifier: ActionType.dismiss.rawValue,
            actions: [dismissAction],
            intentIdentifiers: [],
            options: []
        )
    }
}

// MARK: - Notification Priority Extension

extension NotificationService {
    
}

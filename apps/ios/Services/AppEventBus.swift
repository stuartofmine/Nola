// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements AppEventBus logic in the iOS service layer.
// - Interfaces:
//   - AppEventBus
//   - Notification
// - APIs:
//   - none
//
import Foundation

/// Centralized app-wide event posting facade.
///
/// Benefits:
/// - avoid scattered raw notification names
/// - keep cross-module flow triggers consistent
/// - reduce duplicated NotificationCenter boilerplate
public enum AppEventBus {
    public static func postNotificationsUpdated() {
        NotificationCenter.default.post(name: .nolaNotificationsUpdated, object: nil)
    }
}

public extension Notification.Name {
    static let processedEventsUpdated = Notification.Name("com.nola.processedEvents.updated")
    static let processedEventsRemoved = Notification.Name("com.nola.processedEvents.removed")
    static let remoteNotificationReceived = Notification.Name("com.nola.remote.notification")
    static let notificationResponseReceived = Notification.Name("com.nola.notification.response")
}

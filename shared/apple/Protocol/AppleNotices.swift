// SPDX-License-Identifier: AGPL-3.0-only
// Shows what Core wants the person to hear, and takes it back when it is settled. Core decides both.
#if os(macOS)
import AppKit
#else
import UIKit
#endif
import Observation
import SwiftUI
import UserNotifications

/// What may interrupt the person. Core keeps it for all devices.
nonisolated struct AppleNoticePreferences: Decodable, Equatable, Sendable {
    nonisolated struct Tiers: Decodable, Equatable, Sendable { var critical, actionable, digest: Bool }
    nonisolated struct QuietHours: Decodable, Equatable, Sendable { var enabled: Bool; var start_hour, end_hour: Int }
    var tiers: Tiers
    var quiet_hours: QuietHours
}

/// The switches, in the order of the settings. Their words have the same names.
nonisolated enum AppleNoticeKind: String, CaseIterable, Identifiable {
    case needs, results, finished
    var id: Self { self }
}

@MainActor @Observable
final class AppleNotices {
    static let shared = AppleNotices()

    private nonisolated struct Notice: Decodable, Sendable {
        let id, title, body: String
        let conversation_id: String?
        let sound: Bool
    }
    private nonisolated struct News: Decodable, Sendable {
        let alerts: [Notice]
        let withdrawn: [String]
        let until_ms: Int64
        let unread_count, badge: Int
    }
    private nonisolated struct Saved: Decodable, Sendable { let preferences: AppleNoticePreferences }
    private nonisolated struct Done: Decodable, Sendable { let ok: Bool }

    fileprivate nonisolated static let chatKey = "conversation_id"
    private static let sinceKey = "nola.notices.until"
    private static let wantedKey = "nola.notices.shown"

    private(set) var unread = 0
    /// The number on the icon of the app and on the way to the Activity page.
    private(set) var badge = 0
    private(set) var preferences: AppleNoticePreferences?
    /// A change was not saved.
    private(set) var failed = false
    /// The system refuses. Only its own settings can change that.
    private(set) var blocked = false
    private var allowed = false
    /// Nothing until the person chose, so that the first notice can ask the system.
    private var wanted = UserDefaults.standard.object(forKey: wantedKey) as? Bool
    #if os(iOS)
    /// The chat of a notice that the person opened. The main page takes it, also when it appears later.
    var opened: String?
    #endif

    /// Whether this device shows notices.
    var isOn: Bool { allowed && wanted != false }

    private let center = UNUserNotificationCenter.current()
    private let listener = AppleNoticeListener()
    @ObservationIgnored private var shown: [UUID: String] = [:]
    @ObservationIgnored private var follower: Task<Void, Never>?
    @ObservationIgnored private var taking = false
    @ObservationIgnored private var again = false

    private init() {}

    /// Called once at launch, before the system hands over the notice that started the app.
    func start() {
        guard follower == nil else { return }
        center.delegate = listener
        #if os(macOS)
        let active = NSApplication.didBecomeActiveNotification
        #else
        let active = UIApplication.didBecomeActiveNotification
        #endif
        NotificationCenter.default.addObserver(forName: active, object: nil, queue: nil) { _ in
            // The permission may have changed in the system settings, and the chat on the screen is seen again.
            Task { @MainActor in
                await AppleNotices.shared.readPermission()
                await AppleNotices.shared.take()
            }
        }
        follower = Task {
            let changes = AppleCoreChanges.shared, updates = changes.updates()
            await readPermission()
            leaveOldInbox()
            await take()
            var seen = changes.version(of: [.notifications])
            for await _ in updates where changes.version(of: [.notifications]) != seen {
                seen = changes.version(of: [.notifications])
                await take()
            }
        }
    }

    /// Earlier versions kept notices, and copies of the events in them, in files of their own.
    private func leaveOldInbox() {
        let memory = UserDefaults.standard, old = "enableNotifications"
        // It was also written as off while the system had not been asked yet. That was no choice.
        if wanted == nil, allowed, memory.object(forKey: old) as? Bool == false {
            wanted = false
            memory.set(false, forKey: Self.wantedKey)
        }
        for key in [
            old, "enableStepReminders", "aggregateCalendarNotifications", "notificationFrequency", "nola.notifications.sent.v1",
            "nola.mac.notifications.agentCompletion", "nola.mac.notifications.pendingConversation", "nola.mac.delivered_core_notifications.v1",
        ] { memory.removeObject(forKey: key) }
        #if os(macOS)
        let files = [MacAppEnvironment.shared.supportRoot.appending(path: "Notifications")]
        #else
        let files = ["processed_events.json", "candidate_queue.json", "\(Bundle.main.bundleIdentifier ?? "Nola")/notification_store.json"]
            .map { URL.applicationSupportDirectory.appending(path: $0) }
        #endif
        Task.detached(priority: .utility) { for file in files { try? FileManager.default.removeItem(at: file) } }
    }

    /// The chat in front of the person needs no notice, and has answered the ones it had.
    fileprivate func show(_ chat: String?, in view: UUID) {
        guard shown[view] != chat else { return }
        shown[view] = chat
        if chat != nil { Task { await take() } }
    }

    private var chatInFront: String? {
        #if os(macOS)
        NSApp.isActive ? shown.values.first : nil
        #else
        UIApplication.shared.applicationState == .active ? shown.values.first : nil
        #endif
    }

    func take() async {
        // Two at once would show the same notice twice.
        if taking { again = true; return }
        taking = true
        defer { taking = false }
        repeat {
            again = false
            await takeOnce()
        } while again
    }

    private func takeOnce() async {
        let memory = UserDefaults.standard
        let showing = await center.deliveredNotifications().map(\.request.identifier)
        guard let news: News = try? await Self.ask("notifications_take", [
            "since_ms": (memory.object(forKey: Self.sinceKey) as? NSNumber)?.int64Value,
            "shown_conversation_id": chatInFront, "showing": showing, "locale": ComposerCommand.locale,
        ]) else { return }
        memory.set(NSNumber(value: news.until_ms), forKey: Self.sinceKey)
        unread = news.unread_count
        badge = news.badge
        if !news.withdrawn.isEmpty { center.removeDeliveredNotifications(withIdentifiers: news.withdrawn) }
        if !news.alerts.isEmpty, wanted == nil, !allowed, !blocked { await askPermission() }
        if isOn {
            for notice in news.alerts {
                let content = UNMutableNotificationContent()
                content.title = notice.title
                content.body = notice.body
                content.sound = notice.sound ? .default : nil
                if let chat = notice.conversation_id {
                    content.threadIdentifier = chat
                    content.userInfo = [Self.chatKey: chat]
                }
                try? await center.add(UNNotificationRequest(identifier: notice.id, content: content, trigger: nil))
            }
        }
        showBadge()
    }

    private func showBadge() {
        let count = isOn ? badge : 0
        #if os(macOS)
        NSApp.dockTile.badgeLabel = count > 0 ? count.formatted() : nil
        #else
        center.setBadgeCount(count)
        #endif
    }

    fileprivate func open(_ notice: String, chat: String?) {
        Task { let _: Done? = try? await Self.ask("notifications_mark_read", ["id": notice]) }
        guard let chat else { return }
        #if os(macOS)
        MacMainChatNavigationHandoff.openConversationInMainWorkspace(conversationID: chat)
        #else
        opened = chat
        #endif
    }

    func readAll() async {
        let _: Done? = try? await Self.ask("notifications_mark_read", ["all": true])
    }

    /// Forgets every notice, with the other data of the person.
    func clear() async throws {
        let _: Done = try await Self.ask("notifications_clear")
        center.removeAllDeliveredNotifications()
    }

    // MARK: - Settings

    func readPermission() async {
        let status = await center.notificationSettings().authorizationStatus
        blocked = status == .denied
        allowed = !blocked && status != .notDetermined
        showBadge()
    }

    func turn(_ on: Bool) async {
        wanted = on
        UserDefaults.standard.set(on, forKey: Self.wantedKey)
        if !on {
            center.removeAllDeliveredNotifications()
            showBadge()
        } else if blocked {
            openSystemSettings()
        } else if !allowed {
            await askPermission()
        } else {
            showBadge()
        }
    }

    private func askPermission() async {
        _ = try? await center.requestAuthorization(options: [.alert, .badge, .sound])
        await readPermission()
    }

    func openSystemSettings() {
        #if os(macOS)
        guard let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") else { return }
        NSWorkspace.shared.open(url)
        #else
        guard let url = URL(string: UIApplication.openNotificationSettingsURLString) else { return }
        UIApplication.shared.open(url)
        #endif
    }

    func readPreferences() async {
        if let saved: Saved = try? await Self.ask("notifications_preferences_get") { preferences = saved.preferences }
    }

    func setting(_ kind: AppleNoticeKind) -> Binding<Bool> {
        switch kind {
        case .needs: setting("tiers", "critical", \.tiers.critical, unknown: false)
        case .results: setting("tiers", "actionable", \.tiers.actionable, unknown: false)
        case .finished: setting("tiers", "digest", \.tiers.digest, unknown: false)
        }
    }
    var quiet: Binding<Bool> { setting("quiet_hours", "enabled", \.quiet_hours.enabled, unknown: false) }
    var quietFrom: Binding<Int> { setting("quiet_hours", "start_hour", \.quiet_hours.start_hour, unknown: 22) }
    var quietTo: Binding<Int> { setting("quiet_hours", "end_hour", \.quiet_hours.end_hour, unknown: 8) }

    /// The switch moves at once, and back when the change was not saved.
    private func setting<Value: Encodable & Sendable>(
        _ group: String, _ name: String, _ field: WritableKeyPath<AppleNoticePreferences, Value>, unknown: Value
    ) -> Binding<Value> {
        Binding(get: { self.preferences?[keyPath: field] ?? unknown }, set: { value in
            self.preferences?[keyPath: field] = value
            self.failed = false
            Task {
                do {
                    let saved: Saved = try await Self.ask("notifications_preferences_patch", ["patch": [group: [name: value]]])
                    self.preferences = saved.preferences
                } catch {
                    await self.readPreferences()
                    self.failed = true
                }
                await self.take()
            }
        })
    }

    /// The hours of a day, as the person writes them.
    static let hours: [(hour: Int, text: String)] = (0..<24).compactMap { hour in
        Calendar.current.date(bySettingHour: hour, minute: 0, second: 0, of: .now).map { (hour, $0.formatted(date: .omitted, time: .shortened)) }
    }

    private nonisolated static func ask<Answer: Decodable & Sendable>(_ command: String, _ fields: [String: (any Encodable & Sendable)?] = [:]) async throws -> Answer {
        try await Task.detached(priority: .utility) {
            let command = AppleDynamicRPCCommand(type: command, fields)
            #if os(macOS)
            return try MacApplicationPort.shared.executeCommand(command)
            #else
            return try IOSApplicationRuntime.requireShared().executeCommand(command)
            #endif
        }.value
    }
}

/// The system asks it on a thread of its own.
private nonisolated final class AppleNoticeListener: NSObject, UNUserNotificationCenterDelegate, Sendable {
    /// Core already left out what the person has in front.
    func userNotificationCenter(
        _ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) { completionHandler([.banner, .list, .sound]) }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        let request = response.notification.request
        let notice = request.identifier, chat = request.content.userInfo[AppleNotices.chatKey] as? String
        Task { @MainActor in AppleNotices.shared.open(notice, chat: chat) }
        completionHandler()
    }
}

private struct AppleShownChat: ViewModifier {
    let chat: String?
    @State private var view = UUID()

    func body(content: Content) -> some View {
        content
            .onChange(of: chat, initial: true) { _, chat in AppleNotices.shared.show(chat, in: view) }
            .onDisappear { AppleNotices.shared.show(nil, in: view) }
    }
}

extension View {
    /// Tells which chat this view has in front of the person, or none.
    func showsChat(_ chat: String?) -> some View { modifier(AppleShownChat(chat: chat)) }
}

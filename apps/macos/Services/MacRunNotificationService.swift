// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Delivers optional local notifications when a background agent run finishes.

import AppKit
import Foundation
import UserNotifications

extension Notification.Name {
    nonisolated static let nolaMacOpenConversation = Notification.Name("nola.mac.openConversation")
}

final class MacNotificationRouter: NSObject, UNUserNotificationCenterDelegate {
    static let shared = MacNotificationRouter()
    private static let pendingConversationKey = "nola.mac.notifications.pendingConversation"

    func consumePendingConversationID() -> String? {
        let defaults = UserDefaults.standard
        guard let value = defaults.string(forKey: Self.pendingConversationKey), !value.isEmpty else { return nil }
        defaults.removeObject(forKey: Self.pendingConversationKey)
        return value
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        willPresent notification: UNNotification,
        withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void
    ) {
        completionHandler([.banner, .list, .sound])
    }

    func userNotificationCenter(
        _ center: UNUserNotificationCenter,
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        defer { completionHandler() }
        let identifier = response.notification.request.identifier
        Task {
            await MacNotificationHistoryRepository.shared.markRead(identifier: identifier)
            if identifier.hasPrefix("core-notif-") {
                let coreID = String(identifier.dropFirst("core-notif-".count))
                _ = try? await Task.detached(priority: .utility) {
                    try MacApplicationPort.shared.markCoreNotificationRead(id: coreID)
                }.value
            }
        }
        guard let conversationID = response.notification.request.content.userInfo["conversation_id"] as? String,
              !conversationID.isEmpty else { return }
        UserDefaults.standard.set(conversationID, forKey: Self.pendingConversationKey)
        DispatchQueue.main.async {
            MacMainChatNavigationHandoff.pendingSessionID = conversationID
            if let mainChatWindow = MacMainChatNavigationHandoff.findExistingMainChatWindow() {
                if mainChatWindow.isMiniaturized { mainChatWindow.deminiaturize(nil) }
                mainChatWindow.makeKeyAndOrderFront(nil)
                NSApplication.shared.activate(ignoringOtherApps: true)
            } else if let delegate = NolaMacApplicationDelegate.shared {
                delegate.restoreToForeground(openMainWindowIfNeeded: true)
            } else {
                NSApplication.shared.activate(ignoringOtherApps: true)
            }
            NotificationCenter.default.post(
                name: .nolaMacOpenConversation,
                object: nil,
                userInfo: ["conversation_id": conversationID, "notification_id": identifier]
            )
        }
    }
}

nonisolated enum MacRunNotificationPreferenceKeys {
    static let notificationsEnabled = "enableNotifications"
    static let stepGuidance = "enableStepReminders"
    static let aggregateCalendar = "aggregateCalendarNotifications"
    static let frequency = "notificationFrequency"
    static let agentCompletion = "nola.mac.notifications.agentCompletion"

    static var areNotificationsEnabled: Bool {
        UserDefaults.standard.object(forKey: notificationsEnabled) as? Bool ?? true
    }
}

struct MacCoreNotificationItem: Decodable, Sendable {
    let id: String
    let kind: String
    let tier: String
    let title: String
    let body: String
    let conversationID: String?
    let isRead: Bool
    let osAlerted: Bool
    let createdAtMs: Int64
    let updatedAtMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id, kind, tier, title, body
        case conversationID = "conversation_id"
        case isRead = "is_read"
        case osAlerted = "os_alerted"
        case createdAtMs = "created_at_ms"
        case updatedAtMs = "updated_at_ms"
    }
}

actor MacRunNotificationService {
    static let shared = MacRunNotificationService()
    private static let deliveredCoreIDsKey = "nola.mac.delivered_core_notifications.v1"
    private var corePollerTask: Task<Void, Never>?

    nonisolated struct AgentCompletionNotification: Sendable, Equatable {
        let title: String
        let body: String
        let conversationID: String
        let playSound: Bool

        init(title: String, body: String, conversationID: String, playSound: Bool = false) {
            self.title = title
            self.body = body
            self.conversationID = conversationID
            self.playSound = playSound
        }
    }

    /// 14-locale notification title table aligned with Rust Core `nola_modules::notifications`.
    private static func localizedStatusTitle(_ status: MacRunCompletionStatus) -> String {
        let lang = (Locale.preferredLanguages.first ?? "en").lowercased()
        let idx: Int
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") || lang.hasPrefix("zh-mo") {
            idx = 1
        } else if lang.hasPrefix("zh") {
            idx = 0
        } else if lang.hasPrefix("ja") {
            idx = 3
        } else if lang.hasPrefix("ko") {
            idx = 4
        } else if lang.hasPrefix("de") {
            idx = 5
        } else if lang.hasPrefix("es") {
            idx = 6
        } else if lang.hasPrefix("fr") {
            idx = 7
        } else if lang.hasPrefix("ru") {
            idx = 8
        } else if lang.hasPrefix("pt") {
            idx = 9
        } else if lang.hasPrefix("ar") {
            idx = 10
        } else if lang.hasPrefix("it") {
            idx = 11
        } else if lang.hasPrefix("hi") {
            idx = 12
        } else if lang.hasPrefix("id") || lang.hasPrefix("in") {
            idx = 13
        } else {
            idx = 2
        }
        let table: [String] = switch status {
        case .answered, .actionCompleted:
            ["后台任务已完成", "背景任務已完成", "Background task completed", "バックグラウンドタスクが完了しました", "백그라운드 작업이 완료되었습니다", "Hintergrundaufgabe abgeschlossen", "Tarea en segundo plano completada", "Tâche en arrière-plan terminée", "Фоновая задача завершена", "Tarefa em segundo plano concluída", "اكتملت المهمة في الخلفية", "Attività in background completata", "बैकग्राउंड कार्य पूरा हुआ", "Tugas latar belakang selesai"]
        case .delegationAccepted:
            ["任务已分派", "任務已指派", "Task delegated", "タスクが割り当てられました", "작업이 배정되었습니다", "Aufgabe zugewiesen", "Tarea delegada", "Tâche déléguée", "Задача назначена", "Tarefa delegada", "تم تفويض المهمة", "Attività delegata", "कार्य सौंपा गया", "Tugas didelegasikan"]
        case .incomplete:
            ["任务有未完成事项", "任務有未完成事項", "Task has unfinished work", "未完了の作業があります", "완료되지 않은 작업이 있습니다", "Aufgabe noch unvollständig", "Tarea incompleta", "Tâche incomplète", "Есть незавершённые задачи", "A tarefa tem trabalho inacabado", "تحتوي المهمة على عمل غير مكتمل", "L'attività ha lavoro incompiuto", "कार्य में अधूरा काम है", "Tugas memiliki pekerjaan yang belum selesai"]
        case .blocked:
            ["任务已阻塞，需要处理", "任務已阻塞，需要處理", "Task is blocked and needs attention", "タスクが停止しています（対応が必要）", "작업이 차단되어 확인이 필요합니다", "Aufgabe blockiert – Eingriff erforderlich", "Tarea bloqueada: requiere atención", "Tâche bloquée : action requise", "Задача заблокирована и требует внимания", "Tarefa bloqueada e precisa de atenção", "المهمة متوقفة وتحتاج إلى انتباه", "Attività bloccata e richiede attenzione", "कार्य अवरुद्ध है और ध्यान देने की आवश्यकता है", "Tugas terblokir dan memerlukan perhatian"]
        case .failed:
            ["后台任务执行失败", "背景任務執行失敗", "Background task failed", "バックグラウンドタスクが失敗しました", "백그라운드 작업이 실패했습니다", "Hintergrundaufgabe fehlgeschlagen", "Error en tarea en segundo plano", "Échec d’une tâche en arrière-plan", "Ошибка фоновой задачи", "Falha na tarefa em segundo plano", "فشلت المهمة في الخلفية", "Attività in background non riuscita", "बैकग्राउंड कार्य विफल रहा", "Tugas latar belakang gagal"]
        case .cancelled:
            ["已取消", "已取消", "Cancelled", "キャンセル済み", "취소됨", "Abgebrochen", "Cancelado", "Annulé", "Отменено", "Cancelado", "تم الإلغاء", "Annullato", "रद्द किया गया", "Dibatalkan"]
        }
        return table[idx]
    }

    private let completionNotificationsEnabled: @Sendable () -> Bool
    private let deliverAgentCompletion: @Sendable (AgentCompletionNotification) async -> Void

    init(
        completionNotificationsEnabled: @escaping @Sendable () -> Bool = {
            MacRunNotificationPreferenceKeys.areNotificationsEnabled
                && (UserDefaults.standard.object(forKey: MacRunNotificationPreferenceKeys.agentCompletion) as? Bool ?? true)
        },
        deliverAgentCompletion: @escaping @Sendable (AgentCompletionNotification) async -> Void = {
            await MacRunNotificationService.deliverSystemAgentCompletion($0)
        }
    ) {
        self.completionNotificationsEnabled = completionNotificationsEnabled
        self.deliverAgentCompletion = deliverAgentCompletion
    }

    func setNotificationsEnabled(_ enabled: Bool) async -> Bool {
        guard enabled else {
            UserDefaults.standard.set(false, forKey: MacRunNotificationPreferenceKeys.notificationsEnabled)
            return false
        }
        do {
            let granted = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
            UserDefaults.standard.set(granted, forKey: MacRunNotificationPreferenceKeys.notificationsEnabled)
            return granted
        } catch {
            UserDefaults.standard.set(false, forKey: MacRunNotificationPreferenceKeys.notificationsEnabled)
            return false
        }
    }

    func setAgentCompletionEnabled(_ enabled: Bool) async -> Bool {
        guard enabled else {
            UserDefaults.standard.set(false, forKey: MacRunNotificationPreferenceKeys.agentCompletion)
            return false
        }
        guard MacRunNotificationPreferenceKeys.areNotificationsEnabled else { return false }
        do {
            let granted = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .badge, .sound])
            UserDefaults.standard.set(granted, forKey: MacRunNotificationPreferenceKeys.agentCompletion)
            return granted
        } catch {
            UserDefaults.standard.set(false, forKey: MacRunNotificationPreferenceKeys.agentCompletion)
            return false
        }
    }

    func notifyAgentCompletion(conversationTitle: String, conversationID: String, status: MacRunCompletionStatus) async {
        // Strict anti-spam allowlist: never fire OS alerts for cancellations or intermediate delegations.
        guard status != .cancelled, status != .delegationAccepted, completionNotificationsEnabled() else { return }
        // Foreground focus guard: suppress OS alert when the user is actively using Nola in front.
        let isForeground = await MainActor.run { NSApplication.shared.isActive }
        guard !isForeground else { return }
        let title = Self.localizedStatusTitle(status)
        let playSound = (status == .blocked)
        await deliverAgentCompletion(AgentCompletionNotification(
            title: title,
            body: conversationTitle,
            conversationID: conversationID,
            playSound: playSound
        ))
    }

    private static func deliverSystemAgentCompletion(_ notification: AgentCompletionNotification) async {
        let content = UNMutableNotificationContent()
        content.title = notification.title
        content.body = notification.body
        content.sound = notification.playSound ? .default : nil
        content.categoryIdentifier = "NOLA_AGENT_COMPLETION"
        content.userInfo = ["conversation_id": notification.conversationID]
        // Deterministic collapse_key per conversation prevents notification stacking spam.
        let collapseIdentifier = "agent-completion-\(notification.conversationID)"
        let request = UNNotificationRequest(
            identifier: collapseIdentifier,
            content: content,
            trigger: nil
        )
        await MacNotificationHistoryRepository.shared.record(MacNotificationInboxItem(
            identifier: request.identifier,
            title: content.title,
            body: content.body,
            date: .now,
            deliveryState: .history,
            conversationID: notification.conversationID,
            isRead: false
        ))
        let center = UNUserNotificationCenter.current()
        let settings = await center.notificationSettings()
        if settings.authorizationStatus == .notDetermined {
            _ = try? await center.requestAuthorization(options: [.alert, .badge, .sound])
        }
        try? await center.add(request)
    }

    func sendTestNotification(title: String, body: String) async -> Bool {
        let center = UNUserNotificationCenter.current()
        let settings = await center.notificationSettings()
        if settings.authorizationStatus == .notDetermined {
            let granted = (try? await center.requestAuthorization(options: [.alert, .badge, .sound])) ?? false
            guard granted else { return false }
        } else if settings.authorizationStatus == .denied {
            return false
        }
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        let request = UNNotificationRequest(
            identifier: "nola-test-notification-\(UUID().uuidString)",
            content: content,
            trigger: nil
        )
        do {
            try await center.add(request)
            return true
        } catch {
            return false
        }
    }

    func notifyAutomationCompletion(name: String, receipt: MacAutomationExecutionReceipt) async throws {
        let kind = receipt.terminal.result.value.kind
        let mappedStatus: MacRunCompletionStatus = switch kind {
        case .answered: .answered
        case .actionCompleted: .actionCompleted
        case .delegationAccepted: .delegationAccepted
        case .incomplete: .incomplete
        case .blocked: .blocked
        case .failed: .failed
        case .cancelled: .cancelled
        }
        let content = UNMutableNotificationContent()
        content.title = Self.localizedStatusTitle(mappedStatus)
        content.body = name
        content.sound = (mappedStatus == .blocked || mappedStatus == .failed || mappedStatus == .answered || mappedStatus == .actionCompleted) ? .default : nil
        content.categoryIdentifier = "NOLA_AUTOMATION_COMPLETION"
        content.userInfo = ["conversation_id": receipt.binding.conversationID]
        let request = UNNotificationRequest(
            identifier: receipt.notificationID,
            content: content,
            trigger: nil
        )
        try await MacNotificationHistoryRepository.shared.recordCommitted(MacNotificationInboxItem(
            identifier: request.identifier,
            title: content.title,
            body: content.body,
            date: .now,
            deliveryState: .history,
            conversationID: receipt.binding.conversationID,
            isRead: false
        ))
        // Deliver OS banner for completed, incomplete, blocked, or failed automations.
        let shouldAlert = (mappedStatus != .cancelled && mappedStatus != .delegationAccepted)
        if shouldAlert && MacRunNotificationPreferenceKeys.areNotificationsEnabled {
            let center = UNUserNotificationCenter.current()
        let settings = await center.notificationSettings()
        if settings.authorizationStatus == .notDetermined {
            _ = try? await center.requestAuthorization(options: [.alert, .badge, .sound])
        }
        try? await center.add(request)
        }
    }

    func startCoreNotificationPoller() {
        guard corePollerTask == nil else { return }
        corePollerTask = Task {
            while !Task.isCancelled {
                await pollAndDeliverCoreNotificationsOnce()
                try? await Task.sleep(for: .seconds(5))
            }
        }
    }

    private func pollAndDeliverCoreNotificationsOnce() async {
        guard MacRunNotificationPreferenceKeys.areNotificationsEnabled else { return }
        let locale = Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first
        let items: [MacCoreNotificationItem] = (try? await Task.detached(priority: .utility) {
            try MacApplicationPort.shared.listCoreNotifications(unreadOnly: true, locale: locale)
        }.value) ?? []
        guard !items.isEmpty else { return }

        var delivered = UserDefaults.standard.stringArray(forKey: Self.deliveredCoreIDsKey) ?? []
        var deliveredSet = Set(delivered)
        var deliveredAny = false
        let center = UNUserNotificationCenter.current()

        for item in items.reversed() {
            let deliveryKey = "\(item.id):\(item.updatedAtMs ?? item.createdAtMs)"
            guard !deliveredSet.contains(deliveryKey) && !deliveredSet.contains(item.id) else { continue }
            // Strictly honor Rust Core's anti-spam / quiet-hours / cooldown decision (`osAlerted`).
            guard item.osAlerted else { continue }

            deliveredSet.insert(deliveryKey)
            delivered.append(deliveryKey)
            deliveredAny = true

            let content = UNMutableNotificationContent()
            content.title = item.title
            content.body = item.body
            content.sound = .default
            content.categoryIdentifier = "NOLA_CORE_NOTIFICATION"
            if let cid = item.conversationID, !cid.isEmpty {
                content.userInfo = ["conversation_id": cid]
            }
            let request = UNNotificationRequest(
                identifier: "core-notif-\(item.id)",
                content: content,
                trigger: nil
            )
            await MacNotificationHistoryRepository.shared.record(MacNotificationInboxItem(
                identifier: request.identifier,
                title: content.title,
                body: content.body,
                date: Date(timeIntervalSince1970: Double(item.createdAtMs) / 1000.0),
                deliveryState: .history,
                conversationID: item.conversationID,
                isRead: false
            ))
            let settings = await center.notificationSettings()
            if settings.authorizationStatus == .notDetermined {
                _ = try? await center.requestAuthorization(options: [.alert, .badge, .sound])
            }
            try? await center.add(request)
        }

        if deliveredAny {
            if delivered.count > 200 {
                delivered = Array(delivered.suffix(200))
            }
            UserDefaults.standard.set(delivered, forKey: Self.deliveredCoreIDsKey)
            await MainActor.run {
                NotificationCenter.default.post(name: .nolaMacPersistentDataDidChange, object: nil)
            }
        }
    }
}

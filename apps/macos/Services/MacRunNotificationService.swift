// SPDX-License-Identifier: Apache-2.0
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
        didReceive response: UNNotificationResponse,
        withCompletionHandler completionHandler: @escaping () -> Void
    ) {
        defer { completionHandler() }
        guard let conversationID = response.notification.request.content.userInfo["conversation_id"] as? String,
              !conversationID.isEmpty else { return }
        UserDefaults.standard.set(conversationID, forKey: Self.pendingConversationKey)
        DispatchQueue.main.async {
            if let delegate = NolaMacApplicationDelegate.shared {
                delegate.restoreToForeground(openMainWindowIfNeeded: true)
            } else {
                NSApplication.shared.activate(ignoringOtherApps: true)
            }
            NotificationCenter.default.post(
                name: .nolaMacOpenConversation,
                object: nil,
                userInfo: ["conversation_id": conversationID]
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

actor MacRunNotificationService {
    static let shared = MacRunNotificationService()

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

    /// 9-locale notification title table aligned with Rust Core `nola_modules::notifications`.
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
        } else {
            idx = 2
        }
        let table: [String] = switch status {
        case .answered, .actionCompleted:
            ["后台任务已完成", "背景任務已完成", "Background task completed", "バックグラウンドタスクが完了しました", "백그라운드 작업이 완료되었습니다", "Hintergrundaufgabe abgeschlossen", "Tarea en segundo plano completada", "Tâche en arrière-plan terminée", "Фоновая задача завершена"]
        case .delegationAccepted:
            ["任务已分派", "任務已指派", "Task delegated", "タスクが割り当てられました", "작업이 배정되었습니다", "Aufgabe zugewiesen", "Tarea delegada", "Tâche déléguée", "Задача назначена"]
        case .incomplete:
            ["任务有未完成事项", "任務有未完成事項", "Task has unfinished work", "未完了の作業があります", "완료되지 않은 작업이 있습니다", "Aufgabe noch unvollständig", "Tarea incompleta", "Tâche incomplète", "Есть незавершённые задачи"]
        case .blocked:
            ["任务已阻塞，需要处理", "任務已阻塞，需要處理", "Task is blocked and needs attention", "タスクが停止しています（対応が必要）", "작업이 차단되어 확인이 필요합니다", "Aufgabe blockiert – Eingriff erforderlich", "Tarea bloqueada: requiere atención", "Tâche bloquée : action requise", "Задача заблокирована и требует внимания"]
        case .failed:
            ["后台任务执行失败", "背景任務執行失敗", "Background task failed", "バックグラウンドタスクが失敗しました", "백그라운드 작업이 실패했습니다", "Hintergrundaufgabe fehlgeschlagen", "Error en tarea en segundo plano", "Échec d’une tâche en arrière-plan", "Ошибка фоновой задачи"]
        case .cancelled:
            ["已取消", "已取消", "Cancelled", "キャンセル済み", "취소됨", "Abgebrochen", "Cancelado", "Annulé", "Отменено"]
        }
        return table[idx]
    }

    private let completionNotificationsEnabled: @Sendable () -> Bool
    private let deliverAgentCompletion: @Sendable (AgentCompletionNotification) async -> Void

    init(
        completionNotificationsEnabled: @escaping @Sendable () -> Bool = {
            MacRunNotificationPreferenceKeys.areNotificationsEnabled
                && UserDefaults.standard.bool(forKey: MacRunNotificationPreferenceKeys.agentCompletion)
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
        try? await UNUserNotificationCenter.current().add(request)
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
        content.sound = (mappedStatus == .blocked) ? .default : nil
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
        // ACK means committed local inbox delivery; only alert OS for actionable/critical outcomes.
        let shouldAlert = (mappedStatus == .blocked || mappedStatus == .failed)
        if shouldAlert && MacRunNotificationPreferenceKeys.areNotificationsEnabled {
            try? await UNUserNotificationCenter.current().add(request)
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements NotificationNames logic in the iOS service layer.
// - Interfaces:
//   - Notification
// - APIs:
//   - none
//
import Foundation

extension Notification.Name {
    static let nolaOpenChatTab = Notification.Name("nola.openChatTab")
    static let nolaConversationRewound = Notification.Name("nola.conversationRewound")
    static let nolaConversationRenamed = Notification.Name("nola.conversationRenamed")
    static let nolaModelConfigured = Notification.Name("nola.modelConfigured")
    static let nolaOpenModelTab = Notification.Name("nola.openModelTab")
    static let nolaOpenSettingsTab = Notification.Name("nola.openSettingsTab")
    /// Web sources were added, changed or removed.
    static let nolaCustomSourcesUpdated = Notification.Name("nola.custom_sources.updated")
    static let nolaScheduledActionRunsUpdated = Notification.Name("nola.scheduledActionRuns.updated")
}

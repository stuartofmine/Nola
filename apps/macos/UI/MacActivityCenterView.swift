// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents a native searchable history of agent and automation runs.

import AppKit
import SwiftUI

struct MacActivityCenterView: View {
    let navigationAction: (() -> Void)?
    let navigationLabel: String?
    let automationOnly: Bool
    @Environment(\.openWindow) private var openWindow
    @Environment(\.macActivityApplicationClient) private var activityClient
    @State private var actionErrorMessage: String?
    init(navigationAction: (() -> Void)? = nil, navigationLabel: String? = nil, automationOnly: Bool = false) {
        self.navigationAction = navigationAction
        self.navigationLabel = navigationLabel
        self.automationOnly = automationOnly
    }
    var body: some View {
        let client = activityClient
        let resolvedNavigationLabel = navigationLabel ?? (automationOnly ? String(localized: "Automations") : String(localized: "Back"))
        VStack(spacing: 0) {
            MacPageHeader("Activity", symbol: "waveform.path.ecg", navigationAction: navigationAction,
                navigationKind: .back, navigationLabel: LocalizedStringKey(resolvedNavigationLabel)) {
                EmptyView()
            } actions: {
                EmptyView()
            }
            if let actionErrorMessage {
                MacInlineNotice(
                    title: String(localized: "Activity Could Not Be Updated"),
                    message: actionErrorMessage,
                    kind: .failure,
                    dismiss: { self.actionErrorMessage = nil }
                )
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.vertical, MacDesignTokens.Spacing.sm)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
            NavigationStack {
                AppleActivityView(source: automationOnly ? "automation" : "all", load: { query in
                    try await Task.detached { try client.listActivity(query) }.value
                }, detail: { entry in
                    try await Task.detached { try client.activityDetail(entry) }.value
                }, openAutomations: {
                    if automationOnly, let navigationAction { navigationAction() }
                    else { MacMainChatNavigationHandoff.openSectionInMainWorkspace("automations", openWindow: openWindow) }
                }, openSource: { source in
                    MacMainChatNavigationHandoff.openConversationInMainWorkspace(
                        conversationID: source, openWindow: openWindow
                    )
                }, executeAction: { action, entry in
                    let payload: [String: Any]?
                    switch action.id {
                    case "merge_branch":
                        let wid = action.target_id ?? entry.work_id ?? ""
                        payload = wid.isEmpty ? nil : ["type": "orchestration_merge", "work_id": wid]
                    case "discard_branch":
                        let wid = action.target_id ?? entry.work_id ?? ""
                        payload = wid.isEmpty ? nil : ["type": "orchestration_discard", "work_id": wid]
                    case "mark_read":
                        let nid = action.target_id ?? entry.notification_id ?? ""
                        payload = nid.isEmpty ? nil : ["type": "notifications_mark_read", "id": nid]
                    default:
                        payload = nil
                    }
                    guard let payload else { return }
                    do {
                        let data = try JSONSerialization.data(withJSONObject: payload)
                        _ = try await Task.detached {
                            try client.executeRawCommand(data)
                        }.value
                        actionErrorMessage = nil
                    } catch {
                        actionErrorMessage = error.localizedDescription
                    }
                })
            }
        }
    }
}

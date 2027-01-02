// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// What may interrupt the person, and whether this Mac shows it.
struct MacNoticeSections: View {
    private let notices = AppleNotices.shared
    @Environment(\.locale) private var locale

    var body: some View {
        let words = AppleNoticeText(locale)
        Section {
            row(words("device"), notices.blocked
                ? macSettingsText("mac.settings.notifications.permission_denied_detail", "macOS is blocking delivery. Change the permission in System Settings to enable it.")
                : words("deviceHint"),
                isOn: Binding(get: { notices.isOn }, set: { on in Task { await notices.turn(on) } }))
                .accessibilityIdentifier("settings.notices.device")
            if notices.blocked {
                Button(macSettingsText("mac.notifications.permission.settings", "Open Settings")) { notices.openSystemSettings() }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
            }
        }
        Section(words("when")) {
            ForEach(AppleNoticeKind.allCases) { kind in
                row(words(kind.rawValue), words(kind.rawValue + "Hint"), isOn: notices.setting(kind))
                    .accessibilityIdentifier("settings.notices.\(kind.rawValue)")
            }
            Text(words("listHint")).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        .disabled(notices.preferences == nil)
        Section {
            row(words("quiet"), words("quietHint"), isOn: notices.quiet).accessibilityIdentifier("settings.notices.quiet")
            if notices.preferences?.quiet_hours.enabled == true {
                hour(words("quietFrom"), notices.quietFrom)
                hour(words("quietTo"), notices.quietTo)
            }
            if notices.failed { Text(words("failed")).font(.caption).foregroundStyle(MacDesignColor.danger) }
        }
        .disabled(notices.preferences == nil)
        .task {
            await notices.readPermission()
            await notices.readPreferences()
        }
        .onCoreChange([.notifications]) { Task { await notices.readPreferences() } }
    }

    private func row(_ title: String, _ hint: String, isOn: Binding<Bool>) -> some View {
        Toggle(isOn: isOn) {
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                Text(hint).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .toggleStyle(.macSwitch)
    }

    private func hour(_ title: String, _ selection: Binding<Int>) -> some View {
        Picker(title, selection: selection) {
            ForEach(AppleNotices.hours, id: \.hour) { Text(verbatim: $0.text).tag($0.hour) }
        }
    }
}

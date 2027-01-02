// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// What may interrupt the person, and whether this phone shows it.
struct IOSNoticeSettings: View {
    private let notices = AppleNotices.shared
    @Environment(\.locale) private var locale

    var body: some View {
        let words = AppleNoticeText(locale)
        NolaSettingsCard {
            row(words("device"), notices.blocked
                ? NSLocalizedString("settings.notifications.permission_denied", value: "Notifications are blocked by iOS. You can allow them later in Settings.", comment: "Notification permission denied guidance")
                : words("deviceHint"),
                isOn: Binding(get: { notices.isOn }, set: { on in Task { await notices.turn(on) } }))
                .accessibilityIdentifier("settings.notices.device")
            if notices.blocked {
                NolaDivider(leading: 14)
                Button { notices.openSystemSettings() } label: {
                    HStack(spacing: 12) {
                        Text(NSLocalizedString("permission.go_to_settings", value: "Open Settings", comment: "Open system settings")).font(.body.weight(.medium))
                        Spacer(minLength: 8)
                        Image(systemName: "arrow.up.right").font(.caption.weight(.semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
                    }
                    .foregroundStyle(DesignTokens.contentColor)
                    .padding(.horizontal, 14).frame(minHeight: 50).contentShape(Rectangle())
                }
                .buttonStyle(NolaPressableButtonStyle())
            }
        }
        .task {
            await notices.readPermission()
            await notices.readPreferences()
        }
        .onCoreChange([.notifications]) { Task { await notices.readPreferences() } }
        VStack(alignment: .leading, spacing: 10) {
            IOSHubSectionHeader(title: words("when"))
            NolaSettingsCard {
                ForEach(AppleNoticeKind.allCases) { kind in
                    if kind != AppleNoticeKind.allCases.first { NolaDivider(leading: 14) }
                    row(words(kind.rawValue), words(kind.rawValue + "Hint"), isOn: notices.setting(kind))
                        .accessibilityIdentifier("settings.notices.\(kind.rawValue)")
                }
            }
            hint(words("listHint"))
        }
        .disabled(notices.preferences == nil)
        NolaSettingsCard {
            row(words("quiet"), words("quietHint"), isOn: notices.quiet).accessibilityIdentifier("settings.notices.quiet")
            if notices.preferences?.quiet_hours.enabled == true {
                NolaDivider(leading: 14)
                hour(words("quietFrom"), notices.quietFrom)
                NolaDivider(leading: 14)
                hour(words("quietTo"), notices.quietTo)
            }
        }
        .disabled(notices.preferences == nil)
        if notices.failed { hint(words("failed")) }
    }

    private func row(_ title: String, _ hint: String, isOn: Binding<Bool>) -> some View {
        Toggle(isOn: isOn) {
            VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                Text(title).font(.body.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                Text(hint).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 14).padding(.vertical, 10).frame(minHeight: 58)
    }

    private func hour(_ title: String, _ selection: Binding<Int>) -> some View {
        HStack(spacing: 12) {
            Text(title).font(.body.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
            Spacer(minLength: 8)
            Picker(title, selection: selection) {
                ForEach(AppleNotices.hours, id: \.hour) { Text(verbatim: $0.text).tag($0.hour) }
            }
            .labelsHidden().tint(DesignTokens.secondaryContentColor)
        }
        .padding(.horizontal, 14).frame(minHeight: 50)
    }

    private func hint(_ text: String) -> some View {
        Text(text).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
            .fixedSize(horizontal: false, vertical: true).padding(.horizontal, 14)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
#if canImport(SwiftUI)
import SwiftUI
#endif

/// Loaded once per feature from the same translated resources as Android and Web.
nonisolated private struct AppleSharedText: Sendable {
    typealias Catalog = [String: [String: String]]
    static let botEditor = load("bot-editor")
    static let workerPairing = load("worker-pairing")
    static let relayPairing = load("relay-pairing")
    static let permissions = load("permissions")
    static let modelChoice = load("model-choice")
    static let answering = load("answering")
    static let notices = load("notices")
    static let skills = load("skills")

    private static func load(_ name: String) -> Catalog {
        guard let url = Bundle.main.url(forResource: name, withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let messages = try? JSONDecoder().decode(Catalog.self, from: data) else {
            assertionFailure("Missing \(name).json")
            return [:]
        }
        return messages
    }

    private let messages: [String: String]
    private let fallback: [String: String]

    init(_ locale: Locale, catalog: Catalog) {
        let language = locale.language.languageCode?.identifier ?? "en"
        let code: String
        switch language {
        case "zh": code = locale.language.script?.identifier == "Hant" ? "zh-Hant" : "zh-Hans"
        case "pt": code = "pt-BR"
        case "in": code = "id"
        default: code = language
        }
        fallback = catalog["en"] ?? [:]
        messages = catalog[code] ?? fallback
    }

    func value(_ key: String, _ values: [String: String]) -> String {
        var message = messages[key] ?? fallback[key] ?? key
        for (token, value) in values {
            message = message.replacingOccurrences(of: "{\(token)}", with: value)
        }
        return message
    }
}

nonisolated struct AppleBotText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.botEditor) }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String {
        text.value("botEditor." + name, values)
    }
}

nonisolated struct AppleWorkerText: Sendable {
    private let text: AppleSharedText
    private let locale: Locale
    init(_ locale: Locale) {
        self.locale = locale
        text = AppleSharedText(locale, catalog: AppleSharedText.workerPairing)
    }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String {
        let message = text.value("verifyRuntime." + name, values)
        let role: String
        switch name {
        case "pairGuideMac", "pairGuideWindows": role = "connections.worker.roleWorkerTitle"
        case "workerIntro": role = "connections.worker.roleHostTitle"
        default: return message
        }
        let relay = AppleRelayText(locale)
        let path = text.value("verifyRuntime.pairingPath", [
            "0": "Nola", "1": relay("connections.tabTitle"),
            "2": relay("connections.nav.workerPairing"), "3": relay(role)
        ])
        return message.replacingOccurrences(of: "{0}", with: path)
    }

    func taskTitle(_ assignment: AppleTaskAssignment?, check: Int?) -> String? {
        assignment?.displayName ?? numberedCheck(check)
    }

    private func numberedCheck(_ check: Int?) -> String? {
        guard let check, (1...16).contains(check) else { return nil }
        return self("numberedCheck", ["number": String(check)])
    }

    func modelSourceLabel(_ source: String?) -> String? {
        guard let source, ["host", "delegated", "worker"].contains(source) else { return nil }
        return self(source + "Model")
    }

    func assignmentDetail(_ assignment: AppleTaskAssignment?, check: Int?, claimedBy: String?,
                          modelSource: String?, platform: String? = nil) -> String? {
        var parts: [String] = []
        switch assignment?.kind {
        case "bot": parts.append(self("assignmentBot"))
        case "role": parts.append(self("assignmentRole"))
        case "node_bot": parts.append(self("assignmentNodeBot"))
        default: break
        }
        if assignment?.displayName != nil, let number = numberedCheck(check) { parts.append(number) }
        if let platform, !platform.isEmpty { parts.append(platform) }
        let target = assignment?.targetNodeID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let claimed = claimedBy?.trimmingCharacters(in: .whitespacesAndNewlines)
        if let target, !target.isEmpty, target != claimed {
            parts.append(self("assignmentTarget") + " " + target)
        }
        if let claimed, !claimed.isEmpty {
            parts.append(self("assignmentClaimed") + " " + claimed)
        }
        if let source = modelSourceLabel(modelSource) { parts.append(source) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

nonisolated struct ApplePermissionText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.permissions) }
    func callAsFunction(_ name: String) -> String { text.value("securityPolicy." + name, [:]) }
}

/// The list beside the message field and the switches of models.
nonisolated struct AppleModelChoiceText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.modelChoice) }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String { text.value("modelChoice." + name, values) }
}

/// How Nola answers the person.
nonisolated struct AppleAnsweringText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.answering) }
    func callAsFunction(_ name: String) -> String { text.value("answering." + name, [:]) }
}

/// What may interrupt the person.
nonisolated struct AppleNoticeText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.notices) }
    func callAsFunction(_ name: String) -> String { text.value("notice." + name, [:]) }
}

/// Giving a built-in Skill its text back, and bringing removed ones back.
nonisolated struct AppleSkillWords: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.skills) }
    func callAsFunction(_ name: String) -> String { text.value("skills." + name, [:]) }
}

nonisolated struct AppleContinuityText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.relayPairing) }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String {
        text.value("continuity." + name, values)
    }
}

nonisolated struct AppleRelayText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.relayPairing) }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String {
        if name.contains(".") {
            return text.value(name, values)
        }
        return text.value("relay." + name, values)
    }
}

#if canImport(SwiftUI)
struct AppleTaskAssignmentLabel: View {
    let detail: String?

    var body: some View {
        if let detail {
            Text(verbatim: detail)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.leading)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// The conversation owns one reconnect surface. Retrying checks the host
/// and reads existing state. It never repeats the previous user action.
struct AppleHostConnectionNotice: View {
    var reason: String? = nil
    var checking: Bool
    let retry: () -> Void
    let settings: () -> Void
    @Environment(\.locale) private var locale

    var body: some View {
        let text = AppleRelayText(locale)
        HStack(spacing: 8) {
            Image(systemName: "wifi.exclamationmark").foregroundStyle(Color("NolaWarning")).accessibilityHidden(true)
            Text(reason ?? text("connections.host.offline")).font(.subheadline.weight(.medium))
                .foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Button(action: retry) {
                ZStack {
                    Text(text("connections.host.retry")).opacity(checking ? 0 : 1)
                    if checking { ProgressView().controlSize(.small) }
                }
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(Color.accentColor).frame(minHeight: targetSize)
                .contentShape(Rectangle())
            }
            .disabled(checking)
            .accessibilityLabel(text("connections.host.retry"))
            .accessibilityIdentifier("chat.host.reconnect")
            Button(action: settings) {
                Image(systemName: "gearshape").foregroundStyle(.primary)
                    .frame(width: targetSize, height: targetSize).contentShape(Rectangle())
            }
            .accessibilityLabel(text("connections.host.settings"))
            .help(text("connections.host.settings"))
        }
        .buttonStyle(.plain)
        .padding(.leading, 12).padding(.trailing, 4).padding(.vertical, 2)
        .background(Color("NolaWarning").opacity(0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.host.disconnected")
    }

    private var targetSize: CGFloat {
        #if os(macOS)
        30
        #else
        44
        #endif
    }
}

/// "now", "5 min. ago", "yesterday", "in 3 hr."; a date once it is a week away. Web and Android follow the same rule.
nonisolated func appleRelativeTime(_ date: Date, locale: Locale = .current) -> String {
    let seconds = date.timeIntervalSinceNow, age = abs(seconds)
    // The day alone is clear until it comes near again.
    if age > 300 * 86_400 { return date.formatted(.dateTime.year().month(.abbreviated).day().locale(locale)) }
    guard age < 7 * 86_400 else { return date.formatted(.dateTime.month(.abbreviated).day().locale(locale)) }
    let words = RelativeDateTimeFormatter()
    words.locale = locale
    words.unitsStyle = .abbreviated
    words.dateTimeStyle = .named
    let away: DateComponents
    if age < 60 { away = DateComponents(second: 0) }
    else if age < 3600 { away = DateComponents(minute: Int(seconds / 60)) }
    else if age < 86_400 { away = DateComponents(hour: Int(seconds / 3600)) }
    else {
        // "Yesterday" is a day of the calendar, not 24 hours.
        let today = Calendar.current.startOfDay(for: Date())
        away = Calendar.current.dateComponents([.day], from: today, to: Calendar.current.startOfDay(for: date))
    }
    return words.localizedString(from: away)
}

/// A relative time that keeps up with the clock while its page stays open.
struct AppleRelativeTime: View {
    let date: Date
    var sentence: (String) -> String = { $0 }
    @Environment(\.locale) private var locale

    var body: some View {
        TimelineView(.everyMinute) { _ in Text(verbatim: sentence(appleRelativeTime(date, locale: locale))) }
    }
}

/// An arrow that points at a closed part and turns down once it is open, whichever way the language reads.
private struct AppleTurnsDown: ViewModifier {
    let open: Bool
    @Environment(\.layoutDirection) private var direction

    func body(content: Content) -> some View {
        content.rotationEffect(.degrees(open ? (direction == .rightToLeft ? -90 : 90) : 0))
    }
}

extension View {
    func turnsDown(when open: Bool) -> some View { modifier(AppleTurnsDown(open: open)) }
}

/// Full-row clickable disclosure style shared across macOS and iOS (`AGENTS.md` §4).
/// Avoids macOS SwiftUI's default tiny-chevron-only hit target by wrapping the entire
/// label row + Spacer + chevron in a full-width Button with `.contentShape(Rectangle())`.
struct AppleFullRowDisclosureStyle: DisclosureGroupStyle {
    var isCard: Bool = false
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false

    func makeBody(configuration: Configuration) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button {
                withAnimation(.spring(response: 0.26, dampingFraction: 0.85)) {
                    configuration.isExpanded.toggle()
                }
            } label: {
                HStack(spacing: 8) {
                    configuration.label
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary)
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.down")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(isHovered ? 0.90 : 0.65) : (isHovered ? Color.primary : Color.secondary))
                        .rotationEffect(.degrees(configuration.isExpanded ? 180 : 0))
                        .animation(.spring(response: 0.26, dampingFraction: 0.82), value: configuration.isExpanded)
                        .accessibilityHidden(true)
                }
                .padding(.horizontal, isCard ? 12 : 4)
                .padding(.vertical, isCard ? 8 : 5)
                #if os(iOS)
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                #else
                .frame(maxWidth: .infinity, minHeight: 34, alignment: .leading)
                #endif
                .background {
                    if isCard || isHovered {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .fill(
                                colorScheme == .dark
                                    ? Color.white.opacity(isHovered ? 0.09 : 0.06)
                                    : Color.primary.opacity(isHovered ? 0.07 : 0.045)
                            )
                    }
                }
                .overlay {
                    if isCard {
                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                            .strokeBorder(
                                colorScheme == .dark ? Color.white.opacity(isHovered ? 0.16 : 0.11) : Color.primary.opacity(isHovered ? 0.15 : 0.10),
                                lineWidth: 1
                            )
                    }
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            #if os(macOS)
            .onHover { hovering in
                withAnimation(.easeOut(duration: 0.14)) { isHovered = hovering }
            }
            #endif

            if configuration.isExpanded {
                configuration.content
                    .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
        .animation(.spring(response: 0.26, dampingFraction: 0.86), value: configuration.isExpanded)
    }
}
#endif

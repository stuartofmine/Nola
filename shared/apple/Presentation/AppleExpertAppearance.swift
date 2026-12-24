// SPDX-License-Identifier: Apache-2.0
// Device-local Apple presentation contract. No execution or permission authority.
import SwiftUI
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

nonisolated enum AppleExpertBubbleColor: String, CaseIterable, Identifiable {
    case red, orange, yellow, green, teal, blue, purple, pink
    var id: String { rawValue }
    var localizationKey: String { "expert.color.\(rawValue)" }
    var lightHex: UInt32 {
        switch self {
        case .red: 0xF8F1F1
        case .orange: 0xF8F4EF
        case .yellow: 0xF7F6ED
        case .green: 0xF1F6F2
        case .teal: 0xEFF6F6
        case .blue: 0xF2F6F8
        case .purple: 0xF6F3F7
        case .pink: 0xF8F2F5
        }
    }
    var darkHex: UInt32 {
        switch self {
        case .red: 0x1C1313
        case .orange: 0x1C1712
        case .yellow: 0x1A190F
        case .green: 0x111A14
        case .teal: 0x101A1B
        case .blue: 0x11171B
        case .purple: 0x18141C
        case .pink: 0x1C1318
        }
    }
    func fill(_ scheme: ColorScheme) -> Color {
        let value = scheme == .dark ? darkHex : lightHex
        return Color(red: Double((value >> 16) & 255) / 255,
            green: Double((value >> 8) & 255) / 255, blue: Double(value & 255) / 255)
    }
    var lightAccentHex: UInt32 {
        switch self {
        case .red: 0xC94A4A
        case .orange: 0xC86D2D
        case .yellow: 0xA9831B
        case .green: 0x2F855A
        case .teal: 0x20808A
        case .blue: 0x2B6CB0
        case .purple: 0x7B52AB
        case .pink: 0xB84A7F
        }
    }
    var darkAccentHex: UInt32 {
        switch self {
        case .red: 0xF07B7B
        case .orange: 0xF29E5B
        case .yellow: 0xE5C158
        case .green: 0x5CC689
        case .teal: 0x52C0CC
        case .blue: 0x6AA8F0
        case .purple: 0xB692E8
        case .pink: 0xEC82B4
        }
    }
    func accent(_ scheme: ColorScheme) -> Color {
        let value = scheme == .dark ? darkAccentHex : lightAccentHex
        return Color(red: Double((value >> 16) & 255) / 255,
            green: Double((value >> 8) & 255) / 255, blue: Double(value & 255) / 255)
    }
    static func deterministic(for seed: String) -> AppleExpertBubbleColor {
        let cases = Self.allCases
        let hash = seed.utf8.reduce(5381) { (($0 << 5) &+ $0) &+ Int($1) }
        return cases[abs(hash) % cases.count]
    }
}

nonisolated enum AppleExpertAppearance {
    static let storageKey = "nola.experts.bubble-colors"
    static func colors(_ data: Data) -> [String: String] {
        (try? JSONDecoder().decode([String: String].self, from: data)) ?? [:]
    }
    static func selected(_ data: Data, agentID: String) -> AppleExpertBubbleColor {
        colors(data)[agentID].flatMap(AppleExpertBubbleColor.init(rawValue:)) ?? .blue
    }
    static func saving(_ color: AppleExpertBubbleColor, agentID: String, in data: Data) -> Data? {
        guard !agentID.isEmpty else { return nil }
        var values = colors(data)
        values[agentID] = color.rawValue
        return try? JSONEncoder().encode(values)
    }
}

/// Identity of the long-lived Bot bound to a conversation, used to replace the default
/// "Nola" assistant signature with the Bot's own avatar badge and display name.
nonisolated struct AppleBotReplyIdentity: Hashable, Sendable {
    let id: String
    let name: String
    let avatarColor: String?
    var avatarImage: String? = nil

    var initial: String {
        let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let first = trimmed.first else { return "B" }
        return String(first).uppercased()
    }

    var bubbleColor: AppleExpertBubbleColor {
        avatarColor.flatMap { AppleExpertBubbleColor(rawValue: $0.lowercased()) } ?? .teal
    }
}

private enum AppleBotAvatarImageCache {
    #if canImport(AppKit)
    nonisolated(unsafe) static let cache = NSCache<NSString, NSImage>()
    static func image(for dataURL: String?) -> NSImage? {
        guard let dataURL = dataURL?.trimmingCharacters(in: .whitespacesAndNewlines),
              dataURL.hasPrefix("data:image/"),
              let comma = dataURL.firstIndex(of: ",") else { return nil }
        let key = NSString(string: String(dataURL.prefix(64)) + ":\(dataURL.count)")
        if let cached = cache.object(forKey: key) { return cached }
        let b64 = String(dataURL[dataURL.index(after: comma)...])
        guard let data = Data(base64Encoded: b64, options: .ignoreUnknownCharacters),
              let img = NSImage(data: data) else { return nil }
        cache.setObject(img, forKey: key)
        return img
    }
    #elseif canImport(UIKit)
    nonisolated(unsafe) static let cache = NSCache<NSString, UIImage>()
    static func image(for dataURL: String?) -> UIImage? {
        guard let dataURL = dataURL?.trimmingCharacters(in: .whitespacesAndNewlines),
              dataURL.hasPrefix("data:image/"),
              let comma = dataURL.firstIndex(of: ",") else { return nil }
        let key = NSString(string: String(dataURL.prefix(64)) + ":\(dataURL.count)")
        if let cached = cache.object(forKey: key) { return cached }
        let b64 = String(dataURL[dataURL.index(after: comma)...])
        guard let data = Data(base64Encoded: b64, options: .ignoreUnknownCharacters),
              let img = UIImage(data: data) else { return nil }
        cache.setObject(img, forKey: key)
        return img
    }
    #endif
}

struct AppleBotAvatarBadge: View {
    let bot: AppleBotReplyIdentity
    var size: CGFloat = 21
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let accent = bot.bubbleColor.accent(colorScheme)
        ZStack {
            #if canImport(AppKit)
            if let nsImage = AppleBotAvatarImageCache.image(for: bot.avatarImage) {
                Image(nsImage: nsImage)
                    .resizable()
                    .scaledToFill()
                    .frame(width: size, height: size)
                    .clipShape(Circle())
            } else {
                fallbackBadge(accent: accent)
            }
            #elseif canImport(UIKit)
            if let uiImage = AppleBotAvatarImageCache.image(for: bot.avatarImage) {
                Image(uiImage: uiImage)
                    .resizable()
                    .scaledToFill()
                    .frame(width: size, height: size)
                    .clipShape(Circle())
            } else {
                fallbackBadge(accent: accent)
            }
            #else
            fallbackBadge(accent: accent)
            #endif
        }
        .frame(width: size, height: size)
        .overlay(
            Circle()
                .strokeBorder(Color.white.opacity(colorScheme == .dark ? 0.22 : 0.45), lineWidth: 0.75)
        )
        .accessibilityHidden(true)
    }

    @ViewBuilder
    private func fallbackBadge(accent: Color) -> some View {
        ZStack {
            Circle()
                .fill(
                    LinearGradient(
                        colors: [
                            accent.opacity(colorScheme == .dark ? 0.92 : 0.95),
                            accent.opacity(colorScheme == .dark ? 0.68 : 0.78)
                        ],
                        startPoint: .topLeading,
                        endPoint: .bottomTrailing
                    )
                )
            Text(verbatim: bot.initial)
                .font(.system(size: size * 0.54, weight: .bold, design: .rounded))
                .foregroundStyle(Color.white)
        }
    }
}

/// Default Nola replies use the prototype's compact signature above prose.
/// When a conversation belongs to a long-lived Bot, render the Bot's avatar and name instead of "Nola".
struct AppleConversationSignature: View {
    var botIdentity: AppleBotReplyIdentity? = nil

    var body: some View {
        HStack(spacing: 7) {
            if let bot = botIdentity {
                AppleBotAvatarBadge(bot: bot, size: 22)
                Text(verbatim: bot.name)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
            } else {
                Text(verbatim: "n")
                    .font(.system(size: 12.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.primary)
                    .frame(width: 21, height: 21)
                    .background(Color.primary.opacity(0.07), in: Circle())
                    .overlay(Circle().stroke(Color.primary.opacity(0.22), lineWidth: 0.75))
                    .accessibilityHidden(true)
                Text(verbatim: "Nola")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(.primary)
            }
        }
        .padding(.bottom, 4)
    }
}

/// Authoritative Apple-side reply attribution model mirroring Rust Core's `ReplyAttribution`.
nonisolated enum AppleReplyAttributionKind: String, Codable, Hashable, Sendable {
    case nola
    case expert
    case externalAgent = "external_agent"
    case expertViaExternal = "expert_via_external"

    init(from decoder: Decoder) throws {
        let raw = try decoder.singleValueContainer().decode(String.self)
        self = Self(rawValue: raw) ?? .nola
    }
}

nonisolated struct AppleReplyAttribution: Codable, Hashable, Sendable {
    var kind: AppleReplyAttributionKind = .nola
    var expertID: String? = nil
    var expertName: String? = nil
    var backendID: String? = nil
    var backendName: String? = nil
    var modelID: String? = nil

    enum CodingKeys: String, CodingKey {
        case kind
        case expertID = "expert_id"
        case expertName = "expert_name"
        case backendID = "backend_id"
        case backendName = "backend_name"
        case modelID = "model_id"
    }

    static func displayBackendName(_ backendID: String) -> String {
        switch backendID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "codex": return "Codex"
        case "antigravity", "agy": return "Antigravity"
        case "claude_code", "claude-code", "claude": return "Claude Code"
        case "opencode", "open_code", "open-code": return "OpenCode"
        case "dsh", "deepseek_harness", "deepseek-harness": return "DeepSeek Harness"
        case "nola", "": return "Nola"
        default: return backendID
        }
    }

    static func resolve(
        expertID: String? = nil,
        expertName: String? = nil,
        backendID: String? = nil,
        modelID: String? = nil
    ) -> AppleReplyAttribution {
        let expID = expertID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmptyAttribution
        let expName = expertName?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmptyAttribution
        let rawBackend = backendID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmptyAttribution
        let extID = rawBackend.flatMap { $0.lowercased() == "nola" ? nil : $0.lowercased() }
        let extName = extID.map(displayBackendName)
        let modID = modelID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmptyAttribution
        let hasExpert = expID != nil || expName != nil
        let hasExt = extID != nil
        let kind: AppleReplyAttributionKind
        switch (hasExpert, hasExt) {
        case (true, true): kind = .expertViaExternal
        case (true, false): kind = .expert
        case (false, true): kind = .externalAgent
        case (false, false): kind = .nola
        }
        return AppleReplyAttribution(
            kind: kind,
            expertID: expID,
            expertName: expName,
            backendID: extID,
            backendName: extName,
            modelID: modID
        )
    }

    var isDefaultNola: Bool { kind == .nola }
}

private extension String {
    nonisolated var nilIfEmptyAttribution: String? { isEmpty ? nil : self }
}

/// Shared macOS + iOS Liquid Glass Tinted Attribution Header for Expert & External Agent replies.
struct AppleReplyAttributionHeader: View {
    let attribution: AppleReplyAttribution
    var botIdentity: AppleBotReplyIdentity? = nil
    @Environment(\.colorScheme) private var colorScheme

    private var indigoAccent: Color {
        colorScheme == .dark
            ? Color(red: 0.506, green: 0.549, blue: 0.973) // #818CF8
            : Color(red: 0.310, green: 0.275, blue: 0.898) // #4F46E5
    }

    private var tealAccent: Color {
        colorScheme == .dark
            ? Color(red: 0.176, green: 0.831, blue: 0.749) // #2DD4BF
            : Color(red: 0.051, green: 0.580, blue: 0.533) // #0D9488
    }

    private var primaryAccent: Color {
        switch attribution.kind {
        case .expert, .expertViaExternal: indigoAccent
        case .externalAgent: tealAccent
        case .nola: .primary
        }
    }

    private var expertPillLabel: String {
        NSLocalizedString("reply.attribution.expert", value: "Expert", comment: "Expert reply badge")
    }

    private var externalPillLabel: String {
        NSLocalizedString("reply.attribution.external_agent", value: "External Agent", comment: "External agent reply badge")
    }

    var body: some View {
        if attribution.kind != .nola {
            HStack(spacing: 7) {
                if attribution.kind == .externalAgent {
                    if let bot = botIdentity {
                        AppleBotAvatarBadge(bot: bot, size: 22)
                        Text(verbatim: bot.name)
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                    } else {
                        Text(verbatim: "n")
                            .font(.system(size: 12.5, weight: .semibold, design: .rounded))
                            .foregroundStyle(.primary)
                            .frame(width: 21, height: 21)
                            .background(Color.primary.opacity(0.07), in: Circle())
                            .overlay(Circle().stroke(Color.primary.opacity(0.22), lineWidth: 0.75))
                            .accessibilityHidden(true)
                        Text(verbatim: "Nola")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(1)
                    }
                    externalAgentDotBadge(
                        name: attribution.backendName ?? attribution.backendID ?? externalPillLabel
                    )
                } else {
                    Image(systemName: "person.crop.circle.badge.checkmark")
                        .font(.system(size: 11.5, weight: .semibold))
                        .foregroundStyle(primaryAccent)
                        .frame(width: 22, height: 22)
                        .background(primaryAccent.opacity(colorScheme == .dark ? 0.18 : 0.11), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 6, style: .continuous)
                                .strokeBorder(
                                    LinearGradient(
                                        colors: [
                                            Color.white.opacity(colorScheme == .dark ? 0.30 : 0.75),
                                            primaryAccent.opacity(0.28)
                                        ],
                                        startPoint: .top,
                                        endPoint: .bottom
                                    ),
                                    lineWidth: 0.75
                                )
                        )

                    Text(primaryTitle)
                        .font(.system(size: 13.5, weight: .semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)

                    glassPill(text: expertPillLabel, accent: indigoAccent)

                    if attribution.kind == .expertViaExternal, let backend = attribution.backendName {
                        externalAgentDotBadge(name: backend)
                    }
                }
                if let modelID = attribution.modelID, !modelID.isEmpty {
                    Text(verbatim: modelID)
                        .font(.system(size: 11, weight: .medium, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            .padding(.bottom, 2)
        }
    }

    @ViewBuilder
    private func externalAgentDotBadge(name: String) -> some View {
        HStack(spacing: 4) {
            Text(verbatim: "●")
                .font(.system(size: 8.5, weight: .bold))
                .foregroundStyle(tealAccent)
            Text(verbatim: name)
                .font(.system(size: 11.5, weight: .semibold))
                .foregroundStyle(tealAccent)
                .lineLimit(1)
        }
        .padding(.horizontal, 7)
        .padding(.vertical, 2)
        .background(tealAccent.opacity(colorScheme == .dark ? 0.18 : 0.10), in: Capsule(style: .continuous))
        .overlay(
            Capsule(style: .continuous)
                .strokeBorder(
                    LinearGradient(
                        colors: [
                            Color.white.opacity(colorScheme == .dark ? 0.28 : 0.72),
                            tealAccent.opacity(0.26)
                        ],
                        startPoint: .top,
                        endPoint: .bottom
                    ),
                    lineWidth: 0.75
                )
        )
    }

    private var primaryTitle: String {
        switch attribution.kind {
        case .expert, .expertViaExternal:
            return attribution.expertName ?? attribution.expertID ?? expertPillLabel
        case .externalAgent:
            return attribution.backendName ?? attribution.backendID ?? externalPillLabel
        case .nola:
            return "Nola"
        }
    }

    @ViewBuilder
    private func glassPill(text: String, accent: Color) -> some View {
        Text(text)
            .font(.system(size: 10.5, weight: .semibold))
            .foregroundStyle(accent)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(accent.opacity(colorScheme == .dark ? 0.18 : 0.10), in: Capsule(style: .continuous))
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        LinearGradient(
                            colors: [
                                Color.white.opacity(colorScheme == .dark ? 0.28 : 0.72),
                                accent.opacity(0.26)
                            ],
                            startPoint: .top,
                            endPoint: .bottom
                        ),
                        lineWidth: 0.75
                    )
            )
    }
}

/// Adds the subtle 2.5pt vertical semantic accent bar on the left of Expert replies.
/// Pure external-agent replies keep normal assistant layout with only the `Nola ● Agent` header above.
struct AppleReplyAttributionAccentContainer<Content: View>: View {
    let attribution: AppleReplyAttribution?
    @ViewBuilder let content: () -> Content
    @Environment(\.colorScheme) private var colorScheme

    private var barStyle: AnyShapeStyle? {
        guard let attr = attribution else { return nil }
        let indigo = colorScheme == .dark
            ? Color(red: 0.506, green: 0.549, blue: 0.973)
            : Color(red: 0.310, green: 0.275, blue: 0.898)
        let teal = colorScheme == .dark
            ? Color(red: 0.176, green: 0.831, blue: 0.749)
            : Color(red: 0.051, green: 0.580, blue: 0.533)
        switch attr.kind {
        case .expert:
            return AnyShapeStyle(indigo.opacity(colorScheme == .dark ? 0.78 : 0.68))
        case .expertViaExternal:
            return AnyShapeStyle(
                LinearGradient(
                    colors: [indigo.opacity(0.80), teal.opacity(0.80)],
                    startPoint: .top,
                    endPoint: .bottom
                )
            )
        case .externalAgent, .nola:
            return nil
        }
    }

    var body: some View {
        if let barStyle {
            HStack(alignment: .top, spacing: 10) {
                Capsule(style: .continuous)
                    .fill(barStyle)
                    .frame(width: 2.5)
                    .padding(.vertical, 2)
                content()
            }
        } else {
            content()
        }
    }
}

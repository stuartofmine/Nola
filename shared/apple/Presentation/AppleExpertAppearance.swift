// SPDX-License-Identifier: AGPL-3.0-only
// Device-local Apple presentation contract. No execution or permission authority.
import SwiftUI
import ImageIO
import UniformTypeIdentifiers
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

/// UTF-8 comparison is normally a pointer/length check for an unchanged Swift string.
/// A reused id (including two hosts with the same Bot id) never authorizes a cache hit.
nonisolated struct AppleInlineImage: Equatable, Sendable {
    enum Kind: Sendable { case avatar, attachment }

    let kind: Kind
    let id: String
    let encoded: String

    private var cache: Storage { kind == .avatar ? Self.avatars : Self.attachments }
    private static let avatars = Storage()
    private static let attachments = Storage()
    private static let decoder = Decoder()

    nonisolated final class Loaded: Sendable {
        let source: AppleInlineImage
        let image: CGImage?

        init(source: AppleInlineImage, image: CGImage?) {
            self.source = source
            self.image = image
        }
    }

    // NSCache permits concurrent reads. The decoder actor serializes misses so
    // rows appearing together decode a shared avatar only once.
    private final class Storage: @unchecked Sendable {
        let values = NSCache<NSString, Loaded>()

        init() {
            values.countLimit = 64
            values.totalCostLimit = 12 * 1024 * 1024
        }
    }

    func cached() -> Loaded? {
        guard let hit = cache.values.object(forKey: id as NSString), hit.source == self else { return nil }
        return hit
    }

    func load() async -> Loaded? {
        if let hit = cached() { return hit }
        return await Self.decoder.decode(self)
    }

    private actor Decoder {
        func decode(_ source: AppleInlineImage) -> Loaded? {
            guard !Task.isCancelled else { return nil }
            if let hit = source.cached() { return hit }
            let image = source.decodeImage()
            guard !Task.isCancelled else { return nil }
            let result = Loaded(source: source, image: image)
            let bytes = image.map { $0.bytesPerRow * $0.height } ?? 0
            let cost = source.encoded.utf8.count + bytes
            if cost <= source.cache.values.totalCostLimit {
                source.cache.values.setObject(result, forKey: source.id as NSString, cost: cost)
            }
            return result
        }
    }

    private func decodeImage() -> CGImage? {
        let base64: String
        let size: Int
        switch kind {
        case .avatar:
            guard encoded.utf8.count <= 512 * 1024, encoded.hasPrefix("data:image/"),
                  let comma = encoded.firstIndex(of: ","), encoded[..<comma].hasSuffix(";base64") else { return nil }
            base64 = String(encoded[encoded.index(after: comma)...])
            size = 200
        case .attachment:
            base64 = encoded
            size = 96
        }
        guard let data = Data(base64Encoded: base64, options: .ignoreUnknownCharacters) else { return nil }
        return Self.thumbnail(data: data, maxPixels: size)
    }

    static func thumbnail(data: Data, maxPixels: Int) -> CGImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary)
        else { return nil }
        return thumbnail(source: source, maxPixels: maxPixels)
    }

    private static func thumbnail(source: CGImageSource, maxPixels: Int) -> CGImage? {
        let options = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: maxPixels
        ] as CFDictionary
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options)
    }

    #if os(macOS)
    static func avatarDataURL(file: URL) -> String? {
        guard file.isFileURL,
              let attributes = try? file.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]),
              attributes.isRegularFile == true, attributes.isSymbolicLink != true,
              let source = CGImageSourceCreateWithURL(file as CFURL, [kCGImageSourceShouldCache: false] as CFDictionary),
              let image = thumbnail(source: source, maxPixels: 1600) else { return nil }
        let side = 200
        guard let context = CGContext(
            data: nil, width: side, height: side, bitsPerComponent: 8, bytesPerRow: 0,
            space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else { return nil }
        let rect = CGRect(x: 0, y: 0, width: side, height: side)
        context.setFillColor(gray: 1, alpha: 1)
        context.fill(rect)
        context.interpolationQuality = .high
        let scale = CGFloat(side) / CGFloat(min(image.width, image.height))
        let width = CGFloat(image.width) * scale
        let height = CGFloat(image.height) * scale
        context.draw(image, in: CGRect(x: rect.midX - width / 2, y: rect.midY - height / 2, width: width, height: height))
        let data = NSMutableData()
        guard let result = context.makeImage(),
              let destination = CGImageDestinationCreateWithData(data, UTType.jpeg.identifier as CFString, 1, nil)
        else { return nil }
        CGImageDestinationAddImage(destination, result, [kCGImageDestinationLossyCompressionQuality: 0.84] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { return nil }
        return "data:image/jpeg;base64," + (data as Data).base64EncodedString()
    }
    #endif
}

struct AppleInlineThumbnail<Content: View, Placeholder: View>: View {
    let source: AppleInlineImage
    @ViewBuilder var content: (Image) -> Content
    @ViewBuilder var placeholder: () -> Placeholder
    @State private var loaded: AppleInlineImage.Loaded?

    var body: some View {
        let result = loaded?.source == source ? loaded : source.cached()
        Group {
            if let image = result?.image {
                content(Image(decorative: image, scale: 1, orientation: .up))
            } else {
                placeholder()
            }
        }
        .task(id: source) {
            guard loaded?.source != source else { return }
            let value = await source.load()
            if !Task.isCancelled { loaded = value }
        }
    }
}

struct AppleBotAvatarBadge: View {
    let bot: AppleBotReplyIdentity
    var size: CGFloat = 21
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let accent = bot.bubbleColor.accent(colorScheme)
        ZStack {
            if let data = bot.avatarImage, !data.isEmpty {
                AppleInlineThumbnail(source: .init(kind: .avatar, id: bot.id, encoded: data)) { image in
                    image.resizable()
                        .scaledToFill()
                        .frame(width: size, height: size)
                        .clipShape(Circle())
                } placeholder: {
                    fallbackBadge(accent: accent)
                }
            } else {
                fallbackBadge(accent: accent)
            }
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
        case "antigravity", "antigravity_cli", "antigravity-cli", "agy": return "Antigravity CLI"
        case "claude_code", "claude-code", "claude": return "Claude Code"
        case "opencode", "open_code", "open-code": return "OpenCode"
        case "dsh", "deepseek_harness", "deepseek-harness": return "DeepSeek Harness"
        case "cursor_agent", "cursor-agent", "cursor_cli", "cursor-cli", "cursor": return "Cursor Agent"
        case "kimi_code", "kimi-code", "kimi", "kimi_cli", "kimi-cli": return "Kimi Code"
        case "qwen_code", "qwen-code", "qwen": return "Qwen Code"
        case "copilot_cli", "copilot-cli", "github_copilot", "copilot": return "GitHub Copilot CLI"
        case "goose", "goose_cli", "goose-cli": return "Goose"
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

/// Read on expansion so sensitive Bot documents stay out of the ordinary transcript.
struct AppleBotContextDisclosure: View {
    let revision: String
    let load: @MainActor () async throws -> AppleBotContextResponse
    @State private var expanded = false
    @State private var result: AppleBotContextResponse?
    @State private var failed = false

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            if expanded {
                VStack(alignment: .leading, spacing: 8) {
                    if failed {
                        Label("bot_context_failed", systemImage: "exclamationmark.triangle")
                    } else if let result {
                        if let snapshot = result.context {
                            HStack {
                                Text("bot_context_tokens")
                                Text(verbatim: String(snapshot.estimated_tokens)).monospacedDigit()
                            }
                            Text(verbatim: "memory.md  \(snapshot.memory_tokens) / \(snapshot.memory_budget)")
                            if !snapshot.truncated.isEmpty {
                                Text("bot_context_trimmed") + Text(verbatim: " · " + snapshot.truncated.joined(separator: ", "))
                            }
                            if !snapshot.unreadable.isEmpty {
                                (Text("bot_context_failed") + Text(verbatim: " · " + snapshot.unreadable.joined(separator: ", ")))
                                    .foregroundStyle(.orange)
                            }
                            Text(verbatim: snapshot.text)
                                .font(.system(.caption, design: .monospaced))
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                        } else {
                            Text("bot_context_empty")
                        }
                    } else { ProgressView().controlSize(.small) }
                }
                .font(.caption)
                .frame(maxWidth: .infinity, alignment: .leading)
                .task(id: revision) {
                    failed = false
                    result = nil
                    do {
                        let value = try await load()
                        if !Task.isCancelled { result = value }
                    } catch {
                        if !Task.isCancelled { failed = true }
                    }
                }
            }
        } label: { Text("bot_context_title") }
        .disclosureGroupStyle(AppleFullRowDisclosureStyle())
        .onChange(of: expanded) { _, open in
            if !open { result = nil; failed = false }
        }
    }
}

nonisolated enum BotCapabilityKind: String, CodingKey, CaseIterable, Sendable {
    case mcp, data_sources, skills

    var title: LocalizedStringKey {
        switch self {
        case .mcp: "MCP"
        case .data_sources: "bot_caps_sources"
        case .skills: "bot_caps_skills"
        }
    }

    var icon: String {
        switch self {
        case .mcp: "cable.connector"
        case .data_sources: "cylinder.split.1x2"
        case .skills: "wand.and.stars"
        }
    }
}

nonisolated struct AppleBotCapabilities: Codable, Sendable, Equatable {
    private var selections: [BotCapabilityKind: [String]] = [:]

    init() {}

    subscript(kind: BotCapabilityKind) -> [String]? {
        get { selections[kind] }
        set { selections[kind] = newValue }
    }

    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: BotCapabilityKind.self)
        for kind in BotCapabilityKind.allCases {
            selections[kind] = try values.decodeIfPresent([String].self, forKey: kind)
        }
    }

    func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: BotCapabilityKind.self)
        for kind in BotCapabilityKind.allCases {
            // Explicit null resets a previous allowlist. Omission preserves it.
            try values.encode(selections[kind], forKey: kind)
        }
    }
}

nonisolated struct AppleBotCapabilityCatalog: Decodable, Sendable {
    struct Item: Identifiable, Decodable, Sendable {
        let id: String
        let name: String
        let available: Bool
        var summary: String? = nil

        var detail: String? {
            guard let summary, !summary.isEmpty, summary != name else { return nil }
            return summary
        }
    }
    let mcp: [Item]
    let data_sources: [Item]
    let skills: [Item]

    subscript(kind: BotCapabilityKind) -> [Item] {
        switch kind {
        case .mcp: mcp
        case .data_sources: data_sources
        case .skills: skills
        }
    }
}

struct AppleBotCapabilitiesEditor: View {
    @Binding var value: AppleBotCapabilities
    @State var expanded: BotCapabilityKind?
    let load: @MainActor () async throws -> AppleBotCapabilityCatalog
    @State private var catalog: AppleBotCapabilityCatalog?
    @State private var remembered = AppleBotCapabilities()
    @State private var custom: Set<BotCapabilityKind> = []
    @State private var query = ""
    @State private var failed = false
    @State private var retry = 0

    @Environment(\.colorScheme) private var colorScheme
    private var labelColor: Color { colorScheme == .dark ? .white.opacity(0.94) : .black.opacity(0.88) }
    private var detailColor: Color { colorScheme == .dark ? .white.opacity(0.72) : .black.opacity(0.63) }

    private enum Mode { case inherit, custom, off }

    private func mode(_ kind: BotCapabilityKind) -> Mode {
        guard let ids = value[kind] else { return .inherit }
        return ids.isEmpty && !custom.contains(kind) ? .off : .custom
    }

    private func choose(_ next: Mode, _ kind: BotCapabilityKind) {
        if mode(kind) == .custom { remembered[kind] = value[kind] }
        custom.remove(kind)
        switch next {
        case .inherit: value[kind] = nil
        case .off: value[kind] = []
        case .custom:
            custom.insert(kind)
            value[kind] = remembered[kind] ?? []
        }
        query = ""
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("bot_caps_title").font(.headline)
            ForEach(BotCapabilityKind.allCases, id: \.self) { kind in
                if kind != .mcp { Divider() }
                Button {
                    withAnimation(.easeInOut(duration: 0.18)) {
                        expanded = expanded == kind ? nil : kind
                        query = ""
                    }
                } label: {
                    HStack(spacing: 9) {
                        Image(systemName: kind.icon).foregroundStyle(Color.accentColor).frame(width: 22)
                        Text(kind.title).foregroundStyle(labelColor)
                        Spacer()
                        Group {
                            switch mode(kind) {
                            case .inherit: Text("bot_caps_inherit")
                            case .off: Text("bot_caps_off")
                            case .custom:
                                HStack(spacing: 4) {
                                    Text("bot_caps_custom")
                                    Text("· \(value[kind]?.count ?? 0)")
                                }
                            }
                        }.font(.callout).foregroundStyle(detailColor)
                        Image(systemName: "chevron.right").font(.caption.weight(.medium))
                            .rotationEffect(.degrees(expanded == kind ? 90 : 0)).foregroundStyle(detailColor)
                    }
                    .frame(minHeight: 36).contentShape(Rectangle())
                }.buttonStyle(.plain)
                if expanded == kind {
                    Picker(kind.title, selection: Binding(get: { mode(kind) }, set: { choose($0, kind) })) {
                        Text("bot_caps_inherit").tag(Mode.inherit)
                        Text("bot_caps_custom").tag(Mode.custom)
                        Text("bot_caps_off").tag(Mode.off)
                    }.labelsHidden().pickerStyle(.segmented)
                    if mode(kind) == .custom {
                        if let catalog {
                            choices(kind, catalog[kind])
                        } else if failed {
                            Button("bot_caps_retry") { retry += 1 }.buttonStyle(.borderless)
                        } else {
                            ProgressView().controlSize(.small).frame(maxWidth: .infinity)
                        }
                    }
                }
            }
            Text("bot_caps_hint").font(.footnote).foregroundStyle(detailColor).fixedSize(horizontal: false, vertical: true)
        }
        .task(id: expanded == nil ? nil : retry) {
            guard expanded != nil, catalog == nil else { return }
            failed = false
            do { catalog = try await load() }
            catch { if !Task.isCancelled { failed = true } }
        }
    }

    @ViewBuilder private func choices(_ kind: BotCapabilityKind, _ items: [AppleBotCapabilityCatalog.Item]) -> some View {
        let selected = Set(value[kind] ?? [])
        let missing = selected.subtracting(items.map(\.id)).sorted()
        let all = items + missing.map {
            AppleBotCapabilityCatalog.Item(id: $0, name: kind == .skills ? String(localized: "bot_caps_skills") : $0, available: false)
        }
        let visible = all.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query) || $0.id.localizedCaseInsensitiveContains(query) }
        if (kind == .skills && !all.isEmpty) || all.count > 5 || !query.isEmpty {
            TextField("bot_caps_search", text: $query).textFieldStyle(.roundedBorder)
        }
        if visible.isEmpty { Text("bot_caps_empty").font(.callout).foregroundStyle(detailColor) }
        else {
            ScrollView {
                LazyVStack(spacing: 0) {
                    ForEach(visible) { item in
                        let checked = selected.contains(item.id)
                        Button {
                            var ids = selected
                            if checked { ids.remove(item.id) } else { ids.insert(item.id) }
                            custom.insert(kind)
                            value[kind] = ids.sorted()
                        } label: {
                            HStack {
                                Image(systemName: checked ? "checkmark.square.fill" : "square")
                                    .foregroundStyle(checked ? Color.accentColor : Color.secondary)
                                VStack(alignment: .leading) {
                                    Text(item.name).lineLimit(1).foregroundStyle(labelColor)
                                    if let detail = item.detail {
                                        Text(detail).font(.caption).lineLimit(1).foregroundStyle(detailColor)
                                    }
                                }
                                Spacer()
                                if !item.available { Text("bot_caps_unavailable").font(.caption).foregroundStyle(detailColor) }
                            }.frame(minHeight: 40).contentShape(Rectangle())
                        }.buttonStyle(.plain).disabled(!item.available && !checked)
                            .opacity(item.available || checked ? 1 : 0.65)
                            .accessibilityAddTraits(checked ? .isSelected : [])
                            .help(kind == .skills ? [item.name, item.detail].compactMap { $0 }.joined(separator: "\n") : item.id)
                    }
                }
            }.frame(height: CGFloat(min(5, visible.count) * 40))
        }
        if selected.isEmpty { Text("bot_caps_none").font(.footnote).foregroundStyle(detailColor) }
    }
}

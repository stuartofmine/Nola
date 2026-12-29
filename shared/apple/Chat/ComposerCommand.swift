// SPDX-License-Identifier: AGPL-3.0-only
// Core-converged CLI-style slash commands shared by macOS and iOS composers.
import Foundation

nonisolated struct CoreSlashCommandResult: Decodable, Sendable {
    let ok: Bool
    let command: String?
    let kind: String
    let title: String?
    let output: String?
    let action: String?
    let argument: String?
    let prompt: String?
    let stateChanged: Bool?

    private enum CodingKeys: String, CodingKey {
        case ok, command, kind, title, output, action, argument, prompt
        case stateChanged = "state_changed"
    }
}

nonisolated extension ComposerCommandExtent {
    /// The same rule as `Extent::covers` in Core.
    func covers(_ argument: String) -> Bool {
        switch self {
        case .never: return false
        case .alone: return argument.isEmpty || argument == "list"
        case .always: return true
        }
    }
}

nonisolated extension ComposerCommand {
    private static let localeIndex: Int = {
        let preference = Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en"
        let language = Bundle.preferredLocalizations(from: locales, forPreferences: [preference]).first
        return locales.firstIndex(of: language ?? "en") ?? 0
    }()

    var usage: String? { metadata.usage.isEmpty ? nil : metadata.usage[Self.localeIndex] }
    var acceptsArgument: Bool { !metadata.usage.isEmpty }
    /// A menu writes these into the composer. The others run as soon as they are chosen.
    var needsArgument: Bool { metadata.usage.first?.hasPrefix("<") == true }
    var title: String { metadata.descriptions[Self.localeIndex] }

    static var invalidMessage: String { invalidCopy[localeIndex] }
    static var locale: String { locales[localeIndex] }
    struct GuidanceUnavailable: LocalizedError {
        var errorDescription: String? { ComposerCommand.guideClosedCopy[ComposerCommand.localeIndex] }
    }
    func validationError(running: Bool, hasConversation: Bool, argument: String = "") -> String? {
        if running && !metadata.duringReply.covers(argument) { return Self.busyCopy[Self.localeIndex] }
        if !hasConversation && metadata.requiresConversation { return Self.selectConversationCopy[Self.localeIndex] }
        return nil
    }

    func runsInCore(argument: String) -> Bool { !metadata.opensScreen.covers(argument) }

    private func answers(to name: String) -> Bool { rawValue == name || metadata.aliases.contains(name) }

    static func query(_ text: String) -> String? {
        guard text.first == "/", !text.dropFirst().contains(where: { $0.isWhitespace || $0 == "/" }) else { return nil }
        return String(text.dropFirst()).lowercased()
    }

    static func candidates(_ text: String, running: Bool = false, hasConversation: Bool = true) -> [Self] {
        guard let query = query(text) else { return [] }
        let available = allCases.filter { $0.validationError(running: running, hasConversation: hasConversation) == nil }
        if query.isEmpty { return available }
        func rank(_ command: Self) -> Int {
            if command.answers(to: query) { return 0 }
            if command.rawValue.hasPrefix(query) { return 1 }
            return command.metadata.aliases.contains(where: { $0.hasPrefix(query) }) ? 2 : 3
        }
        let ranked = available.map { (rank: rank($0), command: $0) }
        let named = (0...2).flatMap { rank in ranked.filter { $0.rank == rank }.map(\.command) }
        // What a command does is searched only when no name fits. One letter occurs in nearly every description.
        return named.isEmpty ? available.filter { $0.title.localizedCaseInsensitiveContains(query) } : named
    }

    static func parse(_ text: String) -> (command: Self?, argument: String)? {
        guard text.first == "/", !text.hasPrefix("//") else { return nil }
        let tail = text.dropFirst()
        let name = tail.prefix { !$0.isWhitespace }
        guard !name.contains("/") else { return nil }
        let token = name.lowercased()
        let command = allCases.first { $0.answers(to: token) }
        let argument = tail[name.endIndex...].trimmingCharacters(in: .whitespacesAndNewlines)
        return (command?.acceptsArgument == true || argument.isEmpty ? command : nil, argument)
    }
}

extension Notification.Name {
    static let nolaOpenWorkspace = Notification.Name("nola.openWorkspace")
    static let nolaSearchConversations = Notification.Name("nola.searchConversations")
}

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

nonisolated extension ComposerCommand {
    private static let localeIndex: Int = {
        let preference = Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en"
        let language = Bundle.preferredLocalizations(from: locales, forPreferences: [preference]).first
        return locales.firstIndex(of: language ?? "en") ?? 0
    }()

    var acceptsArgument: Bool { metadata.acceptsArgument }
    var title: String { metadata.descriptions[Self.localeIndex] }

    static var invalidMessage: String { invalidCopy[localeIndex] }
    static var locale: String { locales[localeIndex] }
    struct GuidanceUnavailable: LocalizedError {
        var errorDescription: String? { ComposerCommand.guideClosedCopy[ComposerCommand.localeIndex] }
    }
    func validationError(running: Bool, hasConversation: Bool) -> String? {
        if running && !metadata.allowMidRun { return Self.busyCopy[Self.localeIndex] }
        if !hasConversation && metadata.requiresConversation { return Self.selectConversationCopy[Self.localeIndex] }
        return nil
    }

    func runsInCore(argument: String) -> Bool {
        switch self {
        case .model, .plan: return !argument.isEmpty
        case .command, .search, .permissions, .goal, .experts, .resources, .stop: return false
        default: return true
        }
    }

    static func query(_ text: String) -> String? {
        guard text.first == "/", !text.dropFirst().contains(where: { $0.isWhitespace || $0 == "/" }) else { return nil }
        return String(text.dropFirst()).lowercased()
    }

    static func candidates(_ text: String, running: Bool = false, hasConversation: Bool = true) -> [Self] {
        guard let query = query(text) else { return [] }
        let available = allCases.filter { $0.validationError(running: running, hasConversation: hasConversation) == nil }
        if query.isEmpty { return available }
        let key = query == "commands" ? "command" : query
        let exact = available.filter { $0.rawValue == key }
        let prefixes = available.filter { $0.rawValue != key && $0.rawValue.hasPrefix(key) }
        let matches = available.filter { !$0.rawValue.hasPrefix(key) && $0.title.localizedCaseInsensitiveContains(query) }
        return exact + prefixes + matches
    }

    static func parse(_ text: String) -> (command: Self?, argument: String)? {
        guard text.first == "/", !text.hasPrefix("//") else { return nil }
        let tail = text.dropFirst()
        let name = tail.prefix { !$0.isWhitespace }
        guard !name.contains("/") else { return nil }
        let token = name.lowercased()
        let command = token == "commands" ? Self.command : Self(rawValue: token)
        let argument = tail[name.endIndex...].trimmingCharacters(in: .whitespacesAndNewlines)
        return (command?.acceptsArgument == true || argument.isEmpty ? command : nil, argument)
    }
}

extension Notification.Name {
    static let nolaOpenWorkspace = Notification.Name("nola.openWorkspace")
    static let nolaSearchConversations = Notification.Name("nola.searchConversations")
}

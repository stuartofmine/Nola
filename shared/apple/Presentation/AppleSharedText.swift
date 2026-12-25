// SPDX-License-Identifier: Apache-2.0
import Foundation

/// Loaded once per feature from the same nine-language resources as Android and Web.
nonisolated private struct AppleSharedText: Sendable {
    typealias Catalog = [String: [String: String]]
    static let botEditor = load("bot-editor")
    static let workerPairing = load("worker-pairing")
    static let relayPairing = load("relay-pairing")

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
        let code = language == "zh" ? (locale.language.script?.identifier == "Hant" ? "zh-Hant" : "zh-Hans") : language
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
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.workerPairing) }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String {
        text.value("verifyRuntime." + name, values)
    }
}

nonisolated struct AppleRelayText: Sendable {
    private let text: AppleSharedText
    init(_ locale: Locale) { text = AppleSharedText(locale, catalog: AppleSharedText.relayPairing) }
    func callAsFunction(_ name: String, _ values: [String: String] = [:]) -> String {
        text.value("relay." + name, values)
    }
}

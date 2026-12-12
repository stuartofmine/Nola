// SPDX-License-Identifier: Apache-2.0
import Foundation

nonisolated enum AppleToolDisplayName {
    private struct Catalog: Decodable {
        let aliases: [String: String]
        let labels: [String: [String: String]]
    }

    private static let catalog: Catalog? = {
        guard let url = Bundle.main.url(forResource: "tool-names", withExtension: "json"),
              let data = try? Data(contentsOf: url) else { return nil }
        return try? JSONDecoder().decode(Catalog.self, from: data)
    }()

    static func localized(_ id: String, title: String? = nil, language: String? = nil) -> String? {
        let key = id.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().replacingOccurrences(of: "-", with: "_")
        guard let catalog else { return nil }
        let canonical = catalog.aliases[key] ?? key
        guard let labels = catalog.labels[canonical] else { return nil }
        if let title = title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty, title != "Tool" {
            let titleKey = title.lowercased().replacingOccurrences(of: "-", with: "_").replacingOccurrences(of: " ", with: "_")
            guard (catalog.aliases[titleKey] ?? titleKey) == canonical || labels.values.contains(title) else { return nil }
        }
        let preferred = language ?? Bundle.main.preferredLocalizations.first ?? "en"
        return labels[preferred] ?? labels["en"]
    }

    /// Localizes structured English action prefixes produced by Rust Core's
    /// `format_tool_activity_title` (e.g. "Read foo.swift", "Open NeteaseMusic.app")
    /// into the active UI locale while preserving the concrete target.
    static func localizedActionTitle(_ rawTitle: String, capabilityID: String) -> String {
        if let exactCatalog = localized(capabilityID, title: rawTitle) {
            return exactCatalog
        }
        let trimmed = rawTitle.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return trimmed }

        let exactMap: [(String, String)] = [
            ("Capture screen", "tool.action.capture_screen"),
            ("Scroll screen", "tool.action.scroll_screen"),
            ("List workspace", "tool.action.list_workspace"),
            ("Wait background jobs", "tool.action.wait_jobs"),
            ("Wait background job", "tool.action.wait_jobs"),
            ("Check background job", "tool.action.check_job"),
            ("Stop background job", "tool.action.stop_job"),
            ("Send input to job", "tool.action.send_input"),
        ]
        for (en, key) in exactMap where trimmed == en {
            let val = NSLocalizedString(key, comment: "")
            return val != key ? val : trimmed
        }

        let prefixMap: [(String, String)] = [
            ("Find tools: ", "tool.action.find_tools"),
            ("Read ", "tool.action.read"),
            ("Write ", "tool.action.write"),
            ("Edit ", "tool.action.edit"),
            ("Delete ", "tool.action.delete"),
            ("Run ", "tool.action.run"),
            ("Open ", "tool.action.open"),
            ("Click ", "tool.action.click"),
            ("Find ", "tool.action.find"),
            ("Type ", "tool.action.type"),
            ("Press ", "tool.action.press"),
            ("Search ", "tool.action.search"),
            ("Fetch ", "tool.action.fetch"),
            ("Grep ", "tool.action.search"),
            ("Glob ", "tool.action.find"),
            ("List ", "tool.action.list"),
        ]
        for (prefix, key) in prefixMap where trimmed.hasPrefix(prefix) {
            let rest = String(trimmed.dropFirst(prefix.count))
            let verb = NSLocalizedString(key, comment: "")
            guard verb != key else { return trimmed }
            let sep = prefix.hasSuffix(": ") ? ": " : " "
            return "\(verb)\(sep)\(rest)"
        }
        return trimmed
    }
}

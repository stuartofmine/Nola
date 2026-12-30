// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Display-only translations for Core's v2 summaries. Raw commands, command
/// output, identifiers and recorded states never pass through this formatter.
nonisolated enum AppleToolSummary {
    private struct Entry: Decodable {
        let pattern: String
        let labels: [String: String]
    }

    private struct Rule: Sendable {
        let expression: NSRegularExpression
        let templates: [String: String]

        init(_ entry: Entry) throws {
            let regex = try NSRegularExpression(pattern: entry.pattern)
            expression = regex
            templates = entry.labels.mapValues { text in
                var format = NSRegularExpression.escapedTemplate(for: text)
                for index in 0..<regex.numberOfCaptureGroups {
                    let slot = String(index + 1)
                    format = format.replacingOccurrences(of: "{" + slot + "}", with: "$" + slot)
                }
                return format
            }
        }
    }

    private static let rules: [String: [Rule]] = {
        guard let url = Bundle.main.url(forResource: "tool-summaries", withExtension: "json"),
              let data = try? Data(contentsOf: url),
              let entries = try? JSONDecoder().decode([String: [Entry]].self, from: data)
        else { return [:] }
        return entries.mapValues { $0.compactMap { try? Rule($0) } }
    }()

    static func localized(_ summary: String, capabilityID: String, locale: Locale = .current) -> String {
        guard !summary.isEmpty, summary.utf16.prefix(4097).count <= 4096 else { return summary }
        let range = NSRange(summary.startIndex..., in: summary)
        let language = locale.language.languageCode?.identifier ?? "en"
        let code: String
        switch language {
        case "zh": code = locale.language.script?.identifier == "Hant" ? "zh-Hant" : "zh-Hans"
        case "pt": code = "pt-BR"
        case "in": code = "id"
        default: code = language
        }
        for key in [capabilityID, "*"] {
            guard let entries = rules[key] else { continue }
            for rule in entries {
                guard let match = rule.expression.firstMatch(in: summary, range: range), match.range == range,
                      let template = rule.templates[code] ?? rule.templates["en"] else { continue }
                // Expand the template once so a file name such as "{2}.txt"
                // or a diagnostic containing "$1" stays literal.
                return rule.expression.replacementString(for: match, in: summary, offset: 0, template: template)
            }
        }
        return summary
    }
}

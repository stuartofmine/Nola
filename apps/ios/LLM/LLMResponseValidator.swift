// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

public final class LLMResponseValidator {
    static func summary(_ text: String, input: ModelInput) throws -> ModelOutput {
        if input.userPrefs["purpose"] == "context_maintenance" {
            return ModelOutput(items: [], explain: text)
        }
        let decoder = JSONDecoder()
        if let output = try? decoder.decode(ModelOutput.self, from: Data(text.utf8)) {
            return output
        }
        guard let json = extractJSONSubstring(from: text),
              let output = try? decoder.decode(ModelOutput.self, from: Data(json.utf8)) else {
            throw NolaError.llm(.decoding)
        }
        return output
    }

    /// Try to extract a JSON substring from a possibly noisy LLM response.
    /// Strategy:
    /// 1. Look for a ```json ... ``` fenced block via regex.
    /// 2. Otherwise, find the first '{' and extract a balanced-brace substring (handles nested braces).
    public static func extractJSONSubstring(from response: String) -> String? {
        // 1. regex for ```json ... ```
        if let fenced = extractFencedJSON(response: response) {
            return fenced.trimmingCharacters(in: .whitespacesAndNewlines)
        }

        // 2. balanced braces extraction
        guard let brace = extractBalancedBraces(response: response) else {
            return nil
        }
        return brace.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private static func extractFencedJSON(response: String) -> String? {
        do {
            let pattern = "```json([\\s\\S]*?)```"
            let re = try NSRegularExpression(pattern: pattern, options: [.caseInsensitive])
            let ns = response as NSString
            if let m = re.firstMatch(in: response, options: [], range: NSRange(location: 0, length: ns.length)) {
                let range = m.range(at: 1)
                return ns.substring(with: range)
            }
        } catch {
            // ignore regex errors
        }
        return nil
    }

    private static func extractBalancedBraces(response: String) -> String? {
        // find first '{'
        guard let startIdx = response.firstIndex(of: "{") else { return nil }
        var depth = 0
        var idx = startIdx
        var endIdx: String.Index? = nil
        while idx < response.endIndex {
            let ch = response[idx]
            if ch == "{" {
                depth += 1
            } else if ch == "}" {
                depth -= 1
                if depth == 0 {
                    endIdx = idx
                    break
                }
            }
            idx = response.index(after: idx)
        }
        if let end = endIdx {
            return String(response[startIdx...end])
        }
        return nil
    }
}

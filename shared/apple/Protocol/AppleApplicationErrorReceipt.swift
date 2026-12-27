// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// A malformed error cannot prove that a pending command reached a terminal outcome.
nonisolated struct AppleApplicationErrorReceipt: Decodable {
    let code: String
    let message: String
    let recoverable: Bool
    private let schema_version: UInt8?
    private let category: String?
    private let retryable: Bool?
    private let recovery_action: String?
    private let user_message: String?

    static func validated(_ raw: Any?) -> Self? {
        guard let object = raw as? [String: Any],
              let data = try? JSONSerialization.data(withJSONObject: object),
              let value = try? JSONDecoder().decode(Self.self, from: data),
              value.code.range(of: "^[a-z][a-z0-9_]*$", options: .regularExpression) != nil,
              isText(value.message, multiline: true),
              object["details"] == nil || object["details"] is [String: Any] else { return nil }
        let extensions = Set(object.keys).subtracting(["code", "message", "recoverable", "details"])
        if !extensions.isEmpty {
            guard extensions == ["schema_version", "category", "retryable", "recovery_action", "user_message"],
                  value.schema_version == 1, value.retryable != nil,
                  isText(value.category), isText(value.recovery_action),
                  isText(value.user_message, multiline: true) else { return nil }
        }
        return value
    }

    private static func isText(_ value: String?, multiline: Bool = false) -> Bool {
        let forbidden = multiline ? CharacterSet.controlCharacters.subtracting(CharacterSet(charactersIn: "\r\n\t")) : .controlCharacters
        guard let value, !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return value.rangeOfCharacter(from: forbidden) == nil
    }
}

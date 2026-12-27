// SPDX-License-Identifier: AGPL-3.0-only
// Shared Apple adapter for the Rust Application command contract.
// Unknown commands retain mutation ordering. Names/prompt text never imply authority.
import Foundation

extension IOSApplicationRuntime {
    nonisolated static func isReadOnlyCommand(type: String, arguments: [String: Any]) -> Bool {
        AppleCommandContract.isObservation(type, arguments: arguments)
    }
}

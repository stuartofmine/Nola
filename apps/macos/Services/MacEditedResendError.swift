// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated enum MacEditedResendError: LocalizedError {
    case sourceUnavailable, admissionUnconfirmed
    var errorDescription: String? {
        switch self {
        case .sourceUnavailable: String(localized: "The original message and sending snapshot could not be verified.")
        case .admissionUnconfirmed: String(localized: "Resend admission is not confirmed. The prepared operation was retained; retry checks it before sending.")
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Another turn runs in this chat. The page then shows that turn with its Stop button.
struct IOSLocalRunAdmissionError: LocalizedError {
    var errorDescription: String? { String(localized: "chat.run.unresolved") }
}

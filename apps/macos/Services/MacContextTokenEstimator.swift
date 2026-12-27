// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides a deterministic, multilingual context token estimate for the macOS chat UI.

import Foundation

nonisolated enum MacContextTokenEstimator {
    static func estimate(
        messages: [MacChatMessage],
        draft: String,
        promptTemplate: String,
        userPreferences: String
    ) -> Int {
        estimateComponents(
            messageTexts: messages.map(\.text),
            draft: draft,
            promptTemplate: promptTemplate,
            userPreferences: userPreferences
        )
    }

    static func estimateComponents(
        messageTexts: [String],
        draft: String = "",
        promptTemplate: String = "",
        userPreferences: String = ""
    ) -> Int {
        var total = 3
        for text in messageTexts {
            total += 4 + estimateText(text)
        }

        if !promptTemplate.isEmpty {
            total += estimateText(promptTemplate)
        }
        if !userPreferences.isEmpty {
            total += estimateText(userPreferences)
        }

        let pendingDraft = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        if !pendingDraft.isEmpty {
            total += 4 + estimateText(pendingDraft)
        }
        return total
    }

    static func estimateText(_ text: String) -> Int {
        guard !text.isEmpty else { return 0 }
        if let coreEstimate = appleCoreEstimateTokens(text) {
            return coreEstimate
        }
        return max(1, (text.utf8.count + 3) / 4)
    }
}

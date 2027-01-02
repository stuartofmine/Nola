// SPDX-License-Identifier: AGPL-3.0-only
// Stable projection identity shared by iOS chat UI and canonical Runs.

import Foundation

nonisolated enum IOSCanonicalMessageIdentityError: LocalizedError, Equatable {
    case visibleAssistantMismatch(expected: UUID, actual: UUID)

    var errorDescription: String? {
        switch self {
        case .visibleAssistantMismatch(let expected, let actual):
            return "Assistant message identity mismatch: expected \(expected), received \(actual)."
        }
    }
}

nonisolated struct IOSCanonicalAgentTurnIdentity: Equatable, Sendable {
    let submissionID: String
    let userMessageID: String
    let assistantMessageID: String
    let visibleUserMessageID: UUID
    let visibleAssistantMessageID: UUID

    init(queuedSubmissionID: String, userMessageID: String) {
        submissionID = queuedSubmissionID
        self.userMessageID = userMessageID
        assistantMessageID = "\(queuedSubmissionID):assistant"
        visibleUserMessageID = IOSCanonicalMessageIdentity.stableUUID(for: userMessageID)
        visibleAssistantMessageID = IOSCanonicalMessageIdentity.stableUUID(for: assistantMessageID)
    }

    init(automation: AppleAutomationExecutionIdentity) {
        submissionID = automation.submissionID
        userMessageID = automation.userMessageID
        assistantMessageID = automation.assistantMessageID
        visibleUserMessageID = IOSCanonicalMessageIdentity.stableUUID(for: automation.userMessageID)
        visibleAssistantMessageID = IOSCanonicalMessageIdentity.stableUUID(for: automation.assistantMessageID)
    }

    init(userMessageID: UUID) {
        let submissionID = userMessageID.uuidString.lowercased()
        let assistantMessageID = "\(submissionID):assistant"
        let expectedVisibleAssistantID = IOSCanonicalMessageIdentity.stableUUID(
            for: assistantMessageID
        )
        self.submissionID = submissionID
        self.userMessageID = userMessageID.uuidString.lowercased()
        self.assistantMessageID = assistantMessageID
        self.visibleUserMessageID = userMessageID
        self.visibleAssistantMessageID = expectedVisibleAssistantID
    }

    init(
        userMessageID: UUID,
        validatingVisibleAssistantMessageID visibleAssistantMessageID: UUID
    ) throws {
        let identity = Self(userMessageID: userMessageID)
        if visibleAssistantMessageID != identity.visibleAssistantMessageID {
            throw IOSCanonicalMessageIdentityError.visibleAssistantMismatch(
                expected: identity.visibleAssistantMessageID,
                actual: visibleAssistantMessageID
            )
        }
        self = identity
    }
}

typealias IOSCanonicalMessageIdentity = AppleCanonicalMessageIdentity

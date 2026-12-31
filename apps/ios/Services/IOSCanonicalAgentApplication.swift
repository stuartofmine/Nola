// SPDX-License-Identifier: AGPL-3.0-only
// Typed iOS adapter for canonical Application data types and background Memory Worker execution.

import Foundation

nonisolated enum DeviceAgentCoordinatorError: LocalizedError, Sendable {
    case alreadyRunning
    case invalidTransition
    case missingTransition
    case cancellationOutcomeUnconfirmed

    var errorDescription: String? {
        switch self {
        case .alreadyRunning:
            return "A device agent turn is already running."
        case .invalidTransition:
            return "The conversation state changed unexpectedly."
        case .missingTransition:
            return "The agent turn did not reach a committed state."
        case .cancellationOutcomeUnconfirmed:
            return "Cancellation has not yet been confirmed."
        }
    }
}

nonisolated protocol IOSAgentApplicationCommandStore: Sendable {
    func executeAgentCommand(_ command: AgentCoreJSONValue) throws -> AgentCoreJSONValue
}

extension IOSApplicationRuntime: IOSAgentApplicationCommandStore {}

/// A turn that runs on this iPhone, by what is needed to show it and to stop it.
nonisolated struct IOSLocalRun: Decodable, Equatable, Sendable {
    let run_id, assistant_message_id: String
}

nonisolated struct IOSQueuedUserAdmission: Sendable {
    let commandID: String
    let leaseOwner: String
    let deliveryAttempt: Int64
}

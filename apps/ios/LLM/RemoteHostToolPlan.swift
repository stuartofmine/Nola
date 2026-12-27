// SPDX-License-Identifier: AGPL-3.0-only
// Authenticated execution Host catalog reference, frozen before request hashing.
import Foundation

typealias IOSRemoteHostToolPlan = AppleRemoteHostToolPlan<AgentCoreJSONValue>

extension AppleRemoteHostToolPlan {
    nonisolated func validatedReference(hostID: String, clientID: String, sessionID: String) throws -> [String: Any] {
        try validate(
            hostID: hostID,
            clientID: clientID,
            sessionID: sessionID,
            invalidPlan: IOSApplicationRuntimeError.rejected("Invalid execution Host tool plan"),
            invalidSchema: IOSApplicationRuntimeError.rejected("Invalid execution Host tool schema")
        )
        return referenceObject
    }
}

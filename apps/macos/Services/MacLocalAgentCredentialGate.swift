// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated struct MacSiwcProfileSelection: Equatable, Sendable {
    let profileID: String
    let revision: Int64
}

nonisolated enum MacLocalCredentialError: LocalizedError {
    case unavailable, authorizationChanged

    var errorDescription: String? {
        switch self {
        case .unavailable: String(localized: "The original model credential is unavailable or its authorization has changed.", table: "Chat")
        case .authorizationChanged: String(localized: "The original Run workspace or permission authorization has changed.", table: "Chat")
        }
    }
}

/// Called right before the process starts. A model that was removed, switched off
/// or given another key since the message was written is never used.
nonisolated enum MacLocalAgentCredentialGate {
    static func check(_ request: MacLocalAgentRunRequest, localEndpoint: MacMLXOpenAIService.Endpoint?,
                      store: MacAppleChatConfigurationStore) throws {
        guard MacExecutionBackendPolicy.requiresNolaModel(request.executionBackend) else { return }
        if request.wireProtocol == .siwcResponses {
            guard let selection = request.siwcProfile, selection.profileID == request.modelProfileID,
                  request.apiKey?.isEmpty != false, localEndpoint == nil else { throw MacLocalCredentialError.unavailable }
            return try store.validateSiwcProfile(selection)
        }
        if let localEndpoint {
            return try MacMLXOpenAIService.shared.validate(localEndpoint, applicationPort: request.applicationPort)
        }
        guard let profileID = request.modelProfileID else { return }
        guard let current = try store.loadThrowing(model: profileID),
              current.baseURL.absoluteString == request.endpoint, current.model == request.modelID,
              current.apiKey == (request.apiKey ?? ""),
              current.wireProtocol == (request.wireProtocol ?? .chatCompletions) else { throw MacLocalCredentialError.unavailable }
    }
}

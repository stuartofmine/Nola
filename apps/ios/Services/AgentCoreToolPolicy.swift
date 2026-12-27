// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

nonisolated public struct AgentCorePreparedToolPlan: Equatable, Sendable {
    public let output: AgentCoreToolPolicyOutput
    public let expectedIdentity: AgentCoreExpectedIdentity
    public let authorizationSnapshot: [String: String]
    public let isForeground: Bool
    public let scopedGrants: [AgentCoreScopedGrant]
    public let resultEgressGrants: [AgentCoreResultEgressGrant]
    /// Original admission input, never reconstructed from enabledTools.
    public let originalIntent: AgentCoreToolPolicyInput?

    public init(output: AgentCoreToolPolicyOutput, expectedIdentity: AgentCoreExpectedIdentity,
                authorizationSnapshot: [String: String], isForeground: Bool,
                scopedGrants: [AgentCoreScopedGrant], resultEgressGrants: [AgentCoreResultEgressGrant],
                originalIntent: AgentCoreToolPolicyInput? = nil) {
        self.output = output
        self.expectedIdentity = expectedIdentity
        self.authorizationSnapshot = authorizationSnapshot
        self.isForeground = isForeground
        self.scopedGrants = scopedGrants
        self.resultEgressGrants = resultEgressGrants
        self.originalIntent = originalIntent
    }

    public var schemas: [AgentCoreJSONValue] { output.enabledTools.map(\.schema) }

    public func resolvedTool(
        id: String,
        route: String,
        hostId: String?,
        clientId: String?,
        sessionId: String?,
        nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)
    ) -> AgentCoreResolvedTool? {
        guard nowMs < output.manifestValidUntilMs,
              expectedIdentity.hostId == hostId,
              expectedIdentity.clientId == clientId,
              expectedIdentity.sessionId == sessionId,
              let tool = output.enabledTools.first(where: { $0.toolId == id && $0.enabled }),
              tool.route == route,
              tool.authorization != "denied",
              tool.authorization != "unavailable" else {
            return nil
        }
        if tool.requiresResultEgress {
            guard let hostId,
                  let clientId,
                  let sessionId,
                  resultEgressGrants.contains(where: {
                      $0.toolId == tool.toolId
                          && $0.route == tool.route
                          && $0.hostId == hostId
                          && $0.clientId == clientId
                          && $0.sessionId == sessionId
                          && $0.expiresAtMs > nowMs
                  }) else {
                return nil
            }
        }
        return tool
    }
}

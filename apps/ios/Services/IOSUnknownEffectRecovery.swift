// SPDX-License-Identifier: AGPL-3.0-only
// User-only A08 commands. These fences never enter model context or diagnostics.
import Foundation

typealias IOSUnknownEffectRecoveryTarget = AppleUnknownEffectRecoveryTarget
typealias IOSUnknownEffectRecoveryInspection = AppleUnknownEffectRecoveryInspection
typealias IOSUnknownEffectRecoveryDecision = AppleUnknownEffectRecoveryDecision
typealias IOSUnknownEffectRecoveryReply = AppleUnknownEffectRecoveryReply

extension AppleUnknownEffectRecoveryInspection {
    func confirmed(choice: IOSUnknownEffectRecoveryDecision.Choice.Kind, reason: String,
                   target: IOSUnknownEffectRecoveryTarget? = nil,
                   resolutionID: String = UUID().uuidString.lowercased(),
                   nowMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)) throws -> IOSUnknownEffectRecoveryDecision {
        let selected: [IOSUnknownEffectRecoveryTarget]
        switch choice {
        case .authorizeRiskRetry:
            guard retry_allowed, let target, targets.contains(target) else { throw IOSApplicationRuntimeError.invalidResponse }
            selected = [target]
        case .keepUnknownBlocked:
            guard independent_pending_effects == 0, target == nil else { throw IOSApplicationRuntimeError.invalidResponse }
            selected = targets
        }
        let decision = IOSUnknownEffectRecoveryDecision(conversation_id: conversation_id, run_id: run_id,
            invocation_config_digest: invocation_config_digest, resolution_id: resolutionID,
            targets: selected, choice: .init(kind: choice, reason: reason), resolved_at_ms: nowMs)
        try decision.validate()
        return decision
    }
}

extension AppleUnknownEffectRecoveryDecision {
    nonisolated func validate() throws {
        guard isValid() else { throw IOSApplicationRuntimeError.invalidResponse }
    }
}

extension AppleUnknownEffectRecoveryReply {
    nonisolated func validate(for decision: IOSUnknownEffectRecoveryDecision) throws {
        guard isValid(for: decision) else { throw IOSApplicationRuntimeError.invalidResponse }
    }
}

/// An in-memory view of the existing Application pending envelope, not a journal.
nonisolated struct IOSPendingUnknownEffectRecovery: Equatable, Sendable {
    let requestID: String
    let decision: IOSUnknownEffectRecoveryDecision
}

/// UI-safe projection: no lease tokens, worker fences, or mutable command payload.
nonisolated struct IOSUnknownEffectRecoveryPresentation: Equatable, Sendable {
    enum Phase: Equatable, Sendable { case inspected, outcomePending, retryAuthorized, blocked, rejected }
    let conversationID: UUID
    let inspectionID: UUID
    let runID: String
    let assistantMessageID: String
    let attemptIDs: [String]
    let canRetry: Bool
    let canKeepBlocked: Bool
    let phase: Phase

    func acceptsConfirmation(_ captured: Self) -> Bool {
        phase == .inspected && self == captured
    }
}

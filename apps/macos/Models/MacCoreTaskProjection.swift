// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Mirrors Core TaskHandle projections and reduces authoritative task updates for macOS UI.

import Foundation

nonisolated struct MacCoreTaskUIModel: Hashable, Sendable {
    let task: AgentCoreTaskHandle
    var progress: Double? { task.progress.map { min(1, max(0, $0)) } }
    var isActive: Bool { task.state.isActive }
    var canCancel: Bool { task.state.isActive && !task.cancelRequested }
    var canResume: Bool { task.state == .waiting || task.state == .suspended }
    var terminalResult: MacRunResult? { task.sealedResult }
    var outcomeLabel: String? {
        guard let result = terminalResult else { return nil }
        switch result.value.kind {
        case .answered: return String(localized: "Answered")
        case .actionCompleted: return String(localized: "Completed")
        case .delegationAccepted: return String(localized: "Delegated")
        case .incomplete: return String(localized: "Incomplete")
        case .blocked: return String(localized: "Blocked")
        case .cancelled: return String(localized: "Cancelled")
        case .failed: return String(localized: "Failed")
        }
    }
    var outcomeDetails: [String] {
        guard let result = terminalResult, case .object(let fields) = result.value.payload else { return [] }
        var details: [String] = []
        if case .object(let reason)? = fields["reason"] {
            if case .string(let detail)? = reason["detail"], !detail.isEmpty { details.append(detail) }
            else if case .string(let code)? = reason["code"] { details.append(code) }
        }
        if case .string(let condition)? = fields["resolution_condition"], !condition.isEmpty { details.append(condition) }
        for key in ["remaining_requirement_refs", "obligation_refs", "unknown_effect_refs"] {
            if case .array(let refs)? = fields[key] {
                details.append(contentsOf: refs.compactMap { if case .string(let text) = $0 { return text }; return nil })
            }
        }
        if result.value.kind == .failed {
            if let error = task.durability?.lastError, !error.isEmpty { details.append(error) }
            if case .string(let errorRef)? = fields["error_ref"] { details.append(errorRef) }
        }
        return details
    }
    var detail: String {
        if let first = outcomeDetails.first { return first }
        let step = task.currentStep?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if !step.isEmpty { return step }
        return task.durability?.lastError?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
    }
}

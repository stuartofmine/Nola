// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

enum IOSLocalRunAdmissionError: LocalizedError {
    case activeRun
    case blocked(conversation: UUID, run: String)
    var errorDescription: String? {
        NSLocalizedString("chat.run.unresolved", value: "The previous task has not finished or its stop has not been confirmed. Resume or reconcile that task before sending again. Your draft has been kept.", comment: "Active Core Run blocks a new submission")
    }
}

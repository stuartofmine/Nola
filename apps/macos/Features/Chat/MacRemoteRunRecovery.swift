// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Stable identity used while recovering a remote run.

import Foundation

struct MacRemoteRunRecovery: Equatable {
    let conversationID: String
    let expectedRunID: String?
    let assistantMessageID: UUID
    let generationID: UInt64
}

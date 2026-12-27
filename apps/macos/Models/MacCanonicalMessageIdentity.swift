// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Maps canonical Application message identifiers to stable SwiftUI identities.

import Foundation

/// UI identity is a projection of the canonical Application identity. It is not a
/// second message identifier and must never be persisted back into Core.
typealias MacCanonicalMessageIdentity = AppleCanonicalMessageIdentity

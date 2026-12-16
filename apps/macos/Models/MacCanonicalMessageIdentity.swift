// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Maps canonical Application message identifiers to stable SwiftUI identities.

import Foundation

/// UI identity is a projection of the canonical Application identity. It is not a
/// second message identifier and must never be persisted back into Core.
typealias MacCanonicalMessageIdentity = AppleCanonicalMessageIdentity

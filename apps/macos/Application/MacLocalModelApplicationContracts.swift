// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Defines the typed macOS Application boundary for local model profile configuration.

import Foundation

typealias MacCanonicalModelProfile = AppleCanonicalModelProfile

/// Application use cases needed to select a local model and edit its parameters.
nonisolated protocol MacLocalModelApplicationClient: Sendable {
    func upsertModelProfile(_ input: MacCanonicalModelProfile) throws
    func configureModelParameters(
        _ input: MacCanonicalModelProfile,
        expectedRevision: UInt64
    ) throws -> UInt64
    func modelProfile(_ id: String) throws -> MacCanonicalModelProfile?
    func listModelProfiles() throws -> [MacCanonicalModelProfile]
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Defines the typed macOS Application boundary for the canonical Skill catalog.

import Foundation

nonisolated struct MacCanonicalSkillInput: Codable, Sendable {
    let id: String
    let source: AppleCanonicalSkillSourceKind
    let version: String
    let displayName: String
    let summary: String
    let category: String
    let instructionsRef: String
    let instructionsText: String
    let requiredTools: [AgentCoreSkillToolReference]
    let defaultMode: AgentCoreSkillExecutionMode?
    let enabled: Bool
    let createdAtMs: Int64
    let updatedAtMs: Int64
    var localized: [String: [String: String]]? = nil
}

/// Typed Application use cases required to project and edit the built-in Skill catalog.
/// Implementations preserve the canonical revision checks and wire schema.
nonisolated protocol MacSkillCatalogApplicationClient: Sendable {
    func synchronizeBuiltInSkills(
        _ inputs: [MacCanonicalSkillInput]
    ) throws -> [AppleCanonicalSkillEditor]
    func skillEditor(_ id: String) throws -> AppleCanonicalSkillEditor?
    func setSkillEnabled(
        _ expected: AppleCanonicalSkillEditor,
        enabled: Bool,
        updatedAtMs: Int64
    ) throws -> AppleCanonicalSkillEditor
    func listSkills() throws -> [AppleCanonicalSkill]
    func restoreBuiltInSkills(
        _ expected: [AppleCanonicalSkillEditor],
        visibilityRevision: Int64?,
        updatedAtMs: Int64
    ) throws -> [AppleCanonicalSkillEditor]
    func removeBuiltInSkill(
        _ expected: AppleCanonicalSkillEditor,
        visibilityRevision: Int64?,
        updatedAtMs: Int64
    ) throws -> AppleCanonicalSkillEditor
    func productSetting(key: String) throws -> MacCanonicalProductSetting?
}

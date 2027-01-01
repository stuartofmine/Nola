// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Defines the typed macOS Application boundary for Data Source lifecycle and usage.

import Foundation

nonisolated struct MacConversationSourceSelection: Decodable, Sendable {
    let sourceID: String
    let enabled: Bool
    let canSelect: Bool
    let localOverride: MacCanonicalDataSourceOverride?

    enum CodingKeys: String, CodingKey {
        case sourceID = "source_id", enabled, canSelect = "can_select"
        case localOverride = "local_override"
    }
}

/// Canonical Data Source use cases consumed by the macOS registry.
/// Revisions, validation tokens, timestamps, and query limits stay explicit at
/// this boundary so callers cannot silently weaken Application CAS semantics.
nonisolated protocol MacDataSourceApplicationClient: Sendable {
    func createDataSourceDraft(
        _ input: MacCanonicalDataSourceDraft
    ) throws -> MacCanonicalDataSource
    func updateDataSourceConfiguration(
        id: String,
        expectedRevision: Int64,
        input: MacCanonicalDataSourceConfigurationUpdate
    ) throws -> MacCanonicalDataSource
    func probeDataSource(id: String, expectedRevision: Int64) throws -> MacCanonicalDataSource
    func requestDataSourceValidation(
        id: String,
        expectedRevision: Int64,
        requestedAtMs: Int64
    ) throws -> MacCanonicalDataSource
    func recordDataSourceValidationSuccess(
        id: String,
        validationToken: String,
        contract: MacDataSourceContract,
        recordedAtMs: Int64
    ) throws -> MacCanonicalDataSource
    func recordDataSourceValidationFailure(
        id: String,
        validationToken: String,
        code: String,
        diagnostic: String,
        recordedAtMs: Int64
    ) throws -> MacCanonicalDataSource
    func dataSource(id: String) throws -> MacCanonicalDataSource?
    /// Core decides what `model` may read. Without one it takes the model of the conversation.
    func resolveDataSources(conversationID: String?, model: String?) throws -> [MacConversationSourceSelection]
    func listDataSources() throws -> [MacCanonicalDataSource]
    func listDataSourcePresets() throws -> [AppleConnectorPreset]
    func deleteDataSource(
        _ id: String,
        expectedRevision: Int64,
        deletedAtMs: Int64
    ) throws -> Bool
    func setDataSourceOverride(
        conversationID: String,
        sourceID: String,
        value: MacCanonicalDataSourceOverride,
        model: String?,
        updatedAtMs: Int64
    ) throws -> Bool
    func dataSourceOverride(
        conversationID: String,
        sourceID: String
    ) throws -> MacCanonicalDataSourceOverride
    func recordDataSourceUse(sourceID: String, title: String, conversationID: String?, model: String?) throws -> Bool
    func listDataSourceUsage(limit: Int) throws -> [AppleDataSourceUse]
}

extension MacApplicationPort: MacDataSourceApplicationClient {}

/// Composition belongs beside the concrete adapter. Registry logic only sees
/// the bounded-context client returned here.
nonisolated enum MacDataSourceApplicationComposition {
    static let sharedClient: any MacDataSourceApplicationClient = MacApplicationPort.shared

    static func client(databaseURL: URL) -> (any MacDataSourceApplicationClient)? {
        try? MacApplicationPort(databaseURL: databaseURL)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Persists macOS data-source policies, validated reader contracts, conversation overrides, and provenance.

import Foundation
import Observation
import Security

nonisolated enum MacDataSourceAccessPolicy: String, CaseIterable, Codable, Identifiable, Sendable {
    case defaultEnabled, conversationOptIn, askWhenRelevant, blocked
    var id: String { rawValue }
    var title: String {
        switch self {
        case .defaultEnabled: String(localized: "Every Conversation")
        case .conversationOptIn: String(localized: "Per Conversation")
        case .askWhenRelevant: String(localized: "Ask When Relevant")
        case .blocked: String(localized: "Blocked")
        }
    }
}

nonisolated enum MacDataSourceValidationState: String, Codable, Sendable {
    case verified, verifiedEmpty, failed
    var title: String {
        switch self {
        case .verified: String(localized: "Verified")
        case .verifiedEmpty: String(localized: "Verified · No matching records")
        case .failed: String(localized: "Validation failed")
        }
    }
}

nonisolated enum MacDataSourceReadMethod: String, Codable, Hashable, Sendable {
    case httpGet, localFileRead, directoryList
    case platformAPI = "platformApi"
    case databaseQuery, mcpTool, hostTool, custom
}

nonisolated struct MacDataSourceReadRecipe: Codable, Hashable, Sendable {
    var method: MacDataSourceReadMethod
    var operationID: String
    var configurationKeys: [String]
    var outputSchemaJSON: String

    var isUsable: Bool {
        guard !operationID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              Set(configurationKeys).count == configurationKeys.count,
              !configurationKeys.contains(where: { $0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }),
              let data = outputSchemaJSON.data(using: .utf8),
              let schema = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              schema["type"] as? String != nil else { return false }
        return true
    }

    private enum CodingKeys: String, CodingKey {
        case method, configurationKeys, outputSchema
        case operationID = "operationId"
    }

    init(method: MacDataSourceReadMethod, operationID: String, configurationKeys: [String], outputSchemaJSON: String) {
        self.method = method
        self.operationID = operationID
        self.configurationKeys = configurationKeys
        self.outputSchemaJSON = outputSchemaJSON
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        method = try c.decode(MacDataSourceReadMethod.self, forKey: .method)
        operationID = try c.decode(String.self, forKey: .operationID)
        configurationKeys = try c.decode([String].self, forKey: .configurationKeys)
        let data = try AppleJSONCodec.encoder.encode(try c.decode(MacCanonicalJSONValue.self, forKey: .outputSchema))
        guard let value = String(data: data, encoding: .utf8) else {
            throw DecodingError.dataCorruptedError(forKey: .outputSchema, in: c, debugDescription: "Data-source output schema is not UTF-8 JSON")
        }
        outputSchemaJSON = value
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(method, forKey: .method)
        try c.encode(operationID, forKey: .operationID)
        try c.encode(configurationKeys, forKey: .configurationKeys)
        guard let data = outputSchemaJSON.data(using: .utf8) else {
            throw EncodingError.invalidValue(outputSchemaJSON, .init(codingPath: encoder.codingPath, debugDescription: "Invalid UTF-8 output schema"))
        }
        try c.encode(try AppleJSONCodec.decoder.decode(MacCanonicalJSONValue.self, from: data), forKey: .outputSchema)
    }
}

nonisolated struct MacDataSourceContract: Identifiable, Codable, Hashable, Sendable {
    var sourceID, connectorID: String
    var connectorVersion: Int
    var readerDescription: String
    var readRecipe: MacDataSourceReadRecipe?
    var schemaFields: [String]
    var redactedSample: String
    var recordCount, maximumAgeMinutes: Int
    var validationState: MacDataSourceValidationState
    var validatedAt: Date
    var observedAt: Date?
    var errorMessage: String?

    var id: String { sourceID }
    var isUsable: Bool { coreUsable }

    private enum CodingKeys: String, CodingKey {
        case sourceID = "sourceId", connectorID = "connectorId"
        case connectorVersion, readerDescription, readRecipe, schemaFields, redactedSample
        case recordCount, maximumAgeMinutes, validationState, validatedAt, observedAt, errorMessage
    }
}

extension MacDataSourceReadRecipe: AppleSourceRecipe { var coreMethod: String { method.rawValue } }
extension MacDataSourceContract: AppleSourceContract {
    var coreSourceID: String { sourceID }
    var coreValidationState: String { validationState.rawValue }
}

struct MacDataSourceUsageRecord: Identifiable, Codable, Hashable, Sendable {
    var id: UUID
    var sourceID, sourceTitle, consumer, purpose: String
    var conversationID: String?
    var usedAt: Date
    var disclosedToCloud: Bool
}

struct MacDataSourceAccessRecord: Codable, Hashable, Sendable {
    var ownerID: String
    var revision: UInt64
}

struct MacCanonicalDataSourceMetadata: Codable, Sendable {
    var version: Int = 1
    var accessRecord: MacDataSourceAccessRecord?
    var webSource: MacWebSource?
}

@MainActor
@Observable
final class MacDataSourceRegistry {
    static let shared = MacDataSourceRegistry()

    private(set) var contracts: [String: MacDataSourceContract] = [:]
    private(set) var policies: [String: MacDataSourceAccessPolicy] = [:]
    private(set) var usageRecords: [MacDataSourceUsageRecord] = []
    private(set) var accessRecords: [String: MacDataSourceAccessRecord] = [:]
    private(set) var canonicalSources: [MacCanonicalDataSource] = []
    private(set) var persistenceError: String?
    private(set) var overrideDisplayRevision: UInt64 = 0

    var customCanonicalSources: [MacCanonicalDataSource] {
        canonicalSources.filter {
            $0.kind != .platform && $0.kind != .web && !$0.id.hasPrefix("platform:") && !$0.id.hasPrefix("web:")
        }
    }

    private let dataSourceClient: (any MacDataSourceApplicationClient)?

    init(storeURL: URL? = nil, applicationPort: (any MacDataSourceApplicationClient)? = nil) {
        if let storeURL {
            let dbURL = storeURL.deletingLastPathComponent().appendingPathComponent(MacAppEnvironment.canonicalStoreFileName)
            self.dataSourceClient = applicationPort ?? MacDataSourceApplicationComposition.client(databaseURL: dbURL)
        } else {
            self.dataSourceClient = applicationPort ?? MacDataSourceApplicationComposition.sharedClient
        }
        loadCanonical()
    }

    static func platformSourceID(_ rawKind: String) -> String { "platform:\(rawKind)" }
    static func webSourceID(_ id: UUID) -> String { "web:\(id.uuidString.lowercased())" }

    func policy(for sourceID: String, fallback: MacDataSourceAccessPolicy = .conversationOptIn) -> MacDataSourceAccessPolicy {
        policies[sourceID] ?? fallback
    }

    func setPolicy(_ policy: MacDataSourceAccessPolicy, for sourceID: String) {
        let previous = policies[sourceID]
        policies[sourceID] = policy
        persistSourceSafely(sourceID, policyOverride: policy)
        if persistenceError != nil { policies[sourceID] = previous }
    }

    func conversationOverride(sourceID: String, conversationID: String) -> Bool? {
        guard let persisted = try? dataSourceClient?.dataSourceOverride(conversationID: conversationID, sourceID: sourceID) else { return nil }
        switch persisted {
        case .inherit: return nil
        case .enabled: return true
        case .disabled: return false
        }
    }

    func setConversationOverride(_ enabled: Bool?, sourceID: String, conversationID: String) {
        defer { overrideDisplayRevision &+= 1 }
        do {
            guard let dataSourceClient, try dataSourceClient.setDataSourceOverride(
                conversationID: conversationID, sourceID: sourceID,
                value: enabled == true ? .enabled : (enabled == false ? .disabled : .inherit),
                updatedAtMs: Self.timestamp(.now)
            ) else { throw MacApplicationPortError.serviceUnavailable }
            persistenceError = nil
        } catch { persistenceError = error.localizedDescription }
    }

    func isEnabled(sourceID: String, conversationID: String?) -> Bool {
        enabledSourceIDs(conversationID: conversationID, disclosesToCloud: true).contains(sourceID)
    }

    func enabledSourceIDs(conversationID: String?, disclosesToCloud: Bool) -> Set<String> {
        do {
            guard let dataSourceClient else { throw MacApplicationPortError.serviceUnavailable }
            return Set(try dataSourceClient.resolveDataSources(conversationID: conversationID, disclosesToCloud: disclosesToCloud).filter(\.enabled).map(\.sourceID))
        } catch {
            persistenceError = error.localizedDescription
            return []
        }
    }

    func displayedSelections(conversationID: String?, disclosesToCloud: Bool) async throws -> [String: MacConversationSourceSelection] {
        let client = dataSourceClient
        return try await MacConversationReadTask.run {
            guard let client else { throw MacApplicationPortError.serviceUnavailable }
            return Dictionary(try client.resolveDataSources(conversationID: conversationID, disclosesToCloud: disclosesToCloud).map { ($0.sourceID, $0) }, uniquingKeysWith: { first, _ in first })
        }
    }

    func loadOverridesForDisplay(conversationID: String?, sourceIDs: [String]) async throws -> [String: Bool] {
        guard let conversationID else { return [:] }
        let client = dataSourceClient
        return try await MacConversationReadTask.run {
            guard let client else { throw MacApplicationPortError.serviceUnavailable }
            var result: [String: Bool] = [:]
            for id in Set(sourceIDs) {
                try Task.checkCancellation()
                switch try client.dataSourceOverride(conversationID: conversationID, sourceID: id) {
                case .inherit: break
                case .enabled: result[id] = true
                case .disabled: result[id] = false
                }
            }
            return result
        }
    }

    func contract(for sourceID: String) -> MacDataSourceContract? { contracts[sourceID] }

    @discardableResult
    func ensureOwnedResource(_ sourceID: String, persist: Bool = true) -> MacDataSourceAccessRecord {
        if let existing = accessRecords[sourceID] { return existing }
        let record = MacDataSourceAccessRecord(ownerID: AgentCoreResourceAccess.localPrincipal().id, revision: 1)
        accessRecords[sourceID] = record
        if persist { persistSourceSafely(sourceID) }
        return record
    }

    func canAccess(_ sourceID: String, permission: AgentCoreResourcePermission) -> Bool {
        guard let source = try? dataSourceClient?.dataSource(id: sourceID) else { return false }
        let record = metadata(from: source)?.accessRecord
        return AgentCoreResourceAccess.evaluate(
            resourceID: sourceID, kind: .dataSource,
            ownerID: record?.ownerID, revision: record?.revision ?? 1, permission: permission
        )?.allowed == true
    }

    @discardableResult
    func recordEdit(_ sourceID: String) -> Bool {
        guard canAccess(sourceID, permission: .editContent),
              let source = try? dataSourceClient?.dataSource(id: sourceID) else { return false }
        var record = metadata(from: source)?.accessRecord ?? MacDataSourceAccessRecord(ownerID: AgentCoreResourceAccess.localPrincipal().id, revision: 1)
        record.revision = record.revision == UInt64.max ? UInt64.max : max(1, record.revision) + 1
        accessRecords[sourceID] = record
        persistSourceSafely(sourceID)
        return true
    }

    func recordValidation(
        sourceID: String, connectorID: String, readerDescription: String,
        schemaFields: [String], redactedSample: String, recordCount: Int,
        maximumAgeMinutes: Int, observedAt: Date?,
        defaultPolicy: MacDataSourceAccessPolicy = .conversationOptIn
    ) {
        let clampedCount = max(0, recordCount), clampedMaxAge = max(1, maximumAgeMinutes)
        let targetState: MacDataSourceValidationState = clampedCount == 0 ? .verifiedEmpty : .verified
        if let existing = contracts[sourceID], accessRecords[sourceID] != nil, policies[sourceID] != nil,
           existing.connectorID == connectorID, existing.readerDescription == readerDescription,
           existing.schemaFields == schemaFields, existing.redactedSample == redactedSample,
           existing.recordCount == clampedCount, existing.maximumAgeMinutes == clampedMaxAge,
           existing.validationState == targetState, existing.errorMessage == nil {
            let freshnessWindow = Double(max(60, min(clampedMaxAge * 30, 300)))
            let validatedRecently = Date().timeIntervalSince(existing.validatedAt) < freshnessWindow
            let observedUnchanged: Bool = switch (existing.observedAt, observedAt) {
            case (nil, nil): true
            case let (lhs?, rhs?): abs(rhs.timeIntervalSince(lhs)) < freshnessWindow
            default: false
            }
            if validatedRecently && observedUnchanged { return }
        }
        ensureOwnedResource(sourceID, persist: false)
        let method: MacDataSourceReadMethod = connectorID == "mac.web.http" ? .httpGet : .platformAPI
        contracts[sourceID] = MacDataSourceContract(
            sourceID: sourceID, connectorID: connectorID, connectorVersion: 1,
            readerDescription: readerDescription,
            readRecipe: MacDataSourceReadRecipe(
                method: method, operationID: "\(connectorID).read",
                configurationKeys: method == .httpGet ? ["url", "maximumBytes"] : ["sourceID"],
                outputSchemaJSON: Self.outputSchemaJSON(schemaFields: schemaFields)
            ),
            schemaFields: schemaFields, redactedSample: redactedSample,
            recordCount: clampedCount, maximumAgeMinutes: clampedMaxAge,
            validationState: targetState, validatedAt: .now, observedAt: observedAt, errorMessage: nil
        )
        if policies[sourceID] == nil { policies[sourceID] = defaultPolicy }
        persistSourceSafely(sourceID)
    }

    func recordValidationFailure(
        sourceID: String, connectorID: String, readerDescription: String,
        error: String, defaultPolicy: MacDataSourceAccessPolicy = .conversationOptIn
    ) {
        if let existing = contracts[sourceID], accessRecords[sourceID] != nil, policies[sourceID] != nil,
           existing.connectorID == connectorID, existing.readerDescription == readerDescription,
           existing.validationState == .failed, existing.errorMessage == error,
           Date().timeIntervalSince(existing.validatedAt) < 300 { return }
        ensureOwnedResource(sourceID, persist: false)
        let prev = contracts[sourceID]
        contracts[sourceID] = MacDataSourceContract(
            sourceID: sourceID, connectorID: connectorID, connectorVersion: prev?.connectorVersion ?? 1,
            readerDescription: readerDescription, readRecipe: prev?.readRecipe,
            schemaFields: prev?.schemaFields ?? [], redactedSample: prev?.redactedSample ?? "",
            recordCount: prev?.recordCount ?? 0, maximumAgeMinutes: prev?.maximumAgeMinutes ?? 60,
            validationState: .failed, validatedAt: .now, observedAt: prev?.observedAt, errorMessage: error
        )
        if policies[sourceID] == nil { policies[sourceID] = defaultPolicy }
        persistSourceSafely(sourceID)
    }

    @discardableResult
    func removeSource(_ sourceID: String) -> Bool {
        guard canAccess(sourceID, permission: .delete) else { return false }
        defer { overrideDisplayRevision &+= 1 }
        contracts[sourceID] = nil
        policies[sourceID] = nil
        usageRecords.removeAll { $0.sourceID == sourceID }
        accessRecords[sourceID] = nil
        do {
            guard let existing = try dataSourceClient?.dataSource(id: sourceID) else {
                persistenceError = nil; return true
            }
            _ = try dataSourceClient?.deleteDataSource(sourceID, expectedRevision: existing.revision, deletedAtMs: Self.timestamp(.now))
            persistenceError = nil
            canonicalSources.removeAll { $0.id == sourceID }
            Self.deleteKeychainSecret(account: Self.secretReference(for: sourceID))
            return true
        } catch {
            persistenceError = error.localizedDescription
            return false
        }
    }

    private static func outputSchemaJSON(schemaFields: [String]) -> String {
        let properties = Dictionary(schemaFields.sorted().map { ($0, ["type": "string"]) }, uniquingKeysWith: { first, _ in first })
        let schema: [String: Any] = ["type": "array", "items": ["type": "object", "properties": properties]]
        guard let data = try? JSONSerialization.data(withJSONObject: schema, options: [.sortedKeys]),
              let value = String(data: data, encoding: .utf8) else {
            return "{\"type\":\"array\",\"items\":{\"type\":\"object\"}}"
        }
        return value
    }

    func recordUsage(
        sourceID: String, sourceTitle: String, consumer: String,
        purpose: String, conversationID: String?, disclosedToCloud: Bool
    ) {
        if let latest = usageRecords.first, latest.sourceID == sourceID, latest.consumer == consumer,
           latest.purpose == purpose, latest.conversationID == conversationID,
           Date().timeIntervalSince(latest.usedAt) < 30 { return }
        usageRecords.insert(MacDataSourceUsageRecord(
            id: UUID(), sourceID: sourceID, sourceTitle: sourceTitle, consumer: consumer,
            purpose: purpose, conversationID: conversationID, usedAt: .now, disclosedToCloud: disclosedToCloud
        ), at: 0)
        usageRecords = Array(usageRecords.prefix(500))
        guard let latest = usageRecords.first else { return }
        do {
            _ = try dataSourceClient?.appendDataSourceUsage(latest.canonicalInput)
            persistenceError = nil
        } catch { persistenceError = error.localizedDescription }
    }

    private func persistSourceSafely(_ sourceID: String, policyOverride: MacDataSourceAccessPolicy? = nil) {
        do {
            try persistSource(sourceID, policyOverride: policyOverride)
            overrideDisplayRevision &+= 1
            persistenceError = nil
        } catch { persistenceError = error.localizedDescription }
    }

    func canonicalWebSources() -> [MacWebSource] {
        ((try? dataSourceClient?.listDataSources()) ?? []).compactMap {
            $0.kind == .web ? metadata(from: $0)?.webSource : nil
        }
    }

    func replaceWebSources(_ sources: [MacWebSource]) { try? replaceWebSourcesThrowing(sources) }

    func replaceWebSourcesThrowing(_ sources: [MacWebSource]) throws {
        do {
            let existing = try dataSourceClient?.listDataSources() ?? []
            let desiredIDs = Set(sources.map(\.dataSourceID))
            for record in existing where record.kind == .web && !desiredIDs.contains(record.id) {
                _ = try dataSourceClient?.deleteDataSource(record.id, expectedRevision: record.revision, deletedAtMs: Self.timestamp(.now))
            }
            for source in sources { try persistWebSource(source) }
            overrideDisplayRevision &+= 1
            persistenceError = nil
        } catch {
            persistenceError = error.localizedDescription
            throw error
        }
    }

    func reloadCanonicalSources() { loadCanonical() }

    @discardableResult
    func upsertCanonicalSource(
        id: String? = nil, name: String, kind: MacCanonicalDataSourceKind, location: String,
        policy: MacDataSourceAccessPolicy = .conversationOptIn, maximumAgeMinutes: Int = 60,
        imapUsername: String? = nil, imapMailbox: String? = nil, imapPassword: String? = nil
    ) -> MacCanonicalDataSource? {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedLocation = location.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty, !trimmedLocation.isEmpty else { return nil }
        let sourceID = id ?? "ds:\(UUID().uuidString.lowercased())"
        ensureOwnedResource(sourceID, persist: false)
        policies[sourceID] = policy
        do {
            guard let dataSourceClient else { throw MacApplicationPortError.serviceUnavailable }
            let existing = try dataSourceClient.dataSource(id: sourceID)
            var envelope = existing.flatMap(metadata(from:)) ?? MacCanonicalDataSourceMetadata()
            envelope.accessRecord = accessRecords[sourceID] ?? envelope.accessRecord
            var parameters: [String: MacCanonicalJSONValue] = ["metadataJSON": .string(try Self.encodeString(envelope))]
            var secretReferences: [String] = []
            if kind == .imap {
                let username = imapUsername?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let mailbox = imapMailbox?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let password = imapPassword?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                if !username.isEmpty { parameters["username"] = .string(username) }
                parameters["mailbox"] = .string(mailbox.isEmpty ? "INBOX" : mailbox)
                let secretRef = Self.secretReference(for: sourceID)
                if !password.isEmpty {
                    Self.saveKeychainSecret(password, account: secretRef)
                    parameters["hasSecret"] = .bool(true)
                    secretReferences = [secretRef]
                } else if Self.hasStoredSecret(in: existing) {
                    parameters["hasSecret"] = .bool(true)
                    let existingRefs = existing?.configuration.secretReferences ?? []
                    secretReferences = existingRefs.isEmpty ? [secretRef] : existingRefs
                }
            }
            let saved = try saveCanonicalDataSource(
                id: sourceID, name: trimmedName, kind: kind,
                configuration: MacCanonicalDataSourceConfiguration(
                    connectorID: Self.defaultConnectorID(for: kind), locationKind: Self.locationKind(for: kind),
                    location: trimmedLocation, parameters: parameters, secretReferences: secretReferences
                ),
                policy: policy,
                authorization: MacCanonicalDataSourceAuthorization(state: .notRequired, capability: nil, observedAtMs: Self.timestamp(.now)),
                maximumAgeMinutes: maximumAgeMinutes, existing: existing
            )
            overrideDisplayRevision &+= 1
            persistenceError = nil
            return saved
        } catch {
            persistenceError = error.localizedDescription
            return nil
        }
    }

    private func loadCanonical() {
        guard let dataSourceClient else { return }
        do {
            let records = try dataSourceClient.listDataSources()
            canonicalSources = records
            for record in records {
                if let contract = record.validation.contract { contracts[record.id] = contract }
                policies[record.id] = MacDataSourceAccessPolicy(rawValue: record.accessPolicy)
                if let access = metadata(from: record)?.accessRecord { accessRecords[record.id] = access }
            }
            usageRecords = try dataSourceClient.listDataSourceUsage(limit: 500).compactMap(\.macRecord)
            persistenceError = nil
        } catch { persistenceError = error.localizedDescription }
    }

    private func persistSource(_ sourceID: String, policyOverride: MacDataSourceAccessPolicy? = nil) throws {
        guard let dataSourceClient else { throw MacApplicationPortError.serviceUnavailable }
        let existing = try dataSourceClient.dataSource(id: sourceID)
        var envelope = existing.flatMap(metadata(from:)) ?? MacCanonicalDataSourceMetadata()
        envelope.accessRecord = accessRecords[sourceID]
        let kind = Self.canonicalSourceKind(sourceID: sourceID, existingKind: existing?.kind)
        try persistDefinition(
            id: sourceID, name: existing?.name ?? sourceID, kind: kind,
            location: existing?.configuration.location ?? sourceID, locationKind: Self.locationKind(for: kind),
            connectorID: contracts[sourceID]?.connectorID ?? existing?.configuration.connectorID ?? "mac.platform",
            policy: policyOverride ?? existing.map { MacDataSourceAccessPolicy(rawValue: $0.accessPolicy) ?? .blocked } ?? policies[sourceID] ?? .conversationOptIn,
            contract: contracts[sourceID], metadata: envelope, existing: existing
        )
    }

    private func persistWebSource(_ source: MacWebSource) throws {
        guard let dataSourceClient else { throw MacApplicationPortError.serviceUnavailable }
        let existing = try dataSourceClient.dataSource(id: source.dataSourceID)
        var envelope = existing.flatMap(metadata(from:)) ?? MacCanonicalDataSourceMetadata()
        envelope.webSource = source
        envelope.accessRecord = accessRecords[source.dataSourceID] ?? envelope.accessRecord
        try persistDefinition(
            id: source.dataSourceID, name: source.name, kind: .web, location: source.url,
            locationKind: .httpURL, connectorID: "mac.web.http",
            policy: existing.map { MacDataSourceAccessPolicy(rawValue: $0.accessPolicy) ?? .blocked }
                ?? policies[source.dataSourceID] ?? (source.isEnabled ? .defaultEnabled : .conversationOptIn),
            contract: contracts[source.dataSourceID] ?? existing?.validation.contract,
            metadata: envelope, existing: existing
        )
    }

    private func metadata(from record: MacCanonicalDataSource) -> MacCanonicalDataSourceMetadata? {
        guard case .string(let metadataJSON)? = record.configuration.parameters["metadataJSON"],
              let data = metadataJSON.data(using: .utf8) else { return nil }
        return try? AppleJSONCodec.iso8601Decoder.decode(MacCanonicalDataSourceMetadata.self, from: data)
    }

    private func saveCanonicalDataSource(
        id: String, name: String, kind: MacCanonicalDataSourceKind,
        configuration: MacCanonicalDataSourceConfiguration, policy: MacDataSourceAccessPolicy,
        authorization: MacCanonicalDataSourceAuthorization, maximumAgeMinutes: Int,
        existing: MacCanonicalDataSource?
    ) throws -> MacCanonicalDataSource {
        guard let dataSourceClient else { throw MacApplicationPortError.serviceUnavailable }
        let now = Self.timestamp(.now), privacyScope = (kind.isRemoteURL || kind == .imap) ? "cloud_reference" : "local"
        let freshness = MacCanonicalDataSourceFreshnessPolicy(maximumAgeMinutes: UInt64(max(1, maximumAgeMinutes)), allowStaleFallback: false)
        let saved = if let existing {
            try dataSourceClient.updateDataSourceConfiguration(
                id: id, expectedRevision: existing.revision,
                input: MacCanonicalDataSourceConfigurationUpdate(
                    name: name, kind: kind, configuration: configuration, accessPolicy: policy.rawValue,
                    authorization: authorization, freshnessPolicy: freshness, capabilities: ["read", "context"], privacy: privacyScope, updatedAtMs: now
                )
            )
        } else {
            try dataSourceClient.createDataSourceDraft(MacCanonicalDataSourceDraft(
                id: id, name: name, kind: kind, configuration: configuration, accessPolicy: policy.rawValue,
                authorization: authorization, freshnessPolicy: freshness, capabilities: ["read", "context"], privacy: privacyScope, createdAtMs: now, updatedAtMs: now
            ))
        }
        if let index = canonicalSources.firstIndex(where: { $0.id == saved.id }) { canonicalSources[index] = saved }
        else { canonicalSources.append(saved) }
        return saved
    }

    private func persistDefinition(
        id: String, name: String, kind: MacCanonicalDataSourceKind, location: String,
        locationKind: MacCanonicalDataSourceLocationKind, connectorID: String,
        policy: MacDataSourceAccessPolicy, contract: MacDataSourceContract?,
        metadata: MacCanonicalDataSourceMetadata, existing: MacCanonicalDataSource?
    ) throws {
        guard let dataSourceClient else { throw MacApplicationPortError.serviceUnavailable }
        let now = Self.timestamp(.now)
        var parameters = existing?.configuration.parameters ?? [:]
        parameters["metadataJSON"] = .string(try Self.encodeString(metadata))
        let staged = try saveCanonicalDataSource(
            id: id, name: name, kind: kind,
            configuration: MacCanonicalDataSourceConfiguration(
                connectorID: connectorID, locationKind: locationKind, location: location,
                parameters: parameters, secretReferences: existing?.configuration.secretReferences ?? []
            ),
            policy: policy,
            authorization: MacCanonicalDataSourceAuthorization(
                state: kind == .platform ? (contract == nil ? .notDetermined : .authorized) : .notRequired,
                capability: kind == .platform ? id : nil, observedAtMs: now
            ),
            maximumAgeMinutes: contract?.maximumAgeMinutes ?? 60, existing: existing
        )
        guard let contract else { return }
        let pending = try dataSourceClient.requestDataSourceValidation(id: id, expectedRevision: staged.revision, requestedAtMs: now)
        guard let validationToken = pending.validation.validationToken else { throw MacApplicationPortError.invalidResponse }
        let validated = contract.validationState == .failed
            ? try dataSourceClient.recordDataSourceValidationFailure(
                id: id, validationToken: validationToken, code: "host_validation_failed",
                diagnostic: contract.errorMessage ?? String(localized: "Validation failed"), recordedAtMs: now
            )
            : try dataSourceClient.recordDataSourceValidationSuccess(id: id, validationToken: validationToken, contract: contract, recordedAtMs: now)
        if validated.lifecycle == .ready {
            _ = try dataSourceClient.setDataSourceDefaultEnabled(id: id, expectedRevision: validated.revision, enabled: policy != .blocked, updatedAtMs: now)
        }
    }

    private static func encodeString<Value: Encodable>(_ value: Value) throws -> String {
        guard let str = String(data: try AppleJSONCodec.iso8601Encoder.encode(value), encoding: .utf8) else {
            throw MacApplicationPortError.invalidResponse
        }
        return str
    }

    private static func canonicalSourceKind(sourceID: String, existingKind: MacCanonicalDataSourceKind?) -> MacCanonicalDataSourceKind {
        if sourceID.hasPrefix("platform:") { return .platform }
        if let existingKind {
            switch existingKind {
            case .http, .localFile, .localFolder, .directory, .web, .rss, .sqlite, .git, .imap, .database: return existingKind
            default: break
            }
        }
        return .localFile
    }

    private static func defaultConnectorID(for kind: MacCanonicalDataSourceKind) -> String {
        switch kind {
        case .localFile: "local_file"
        case .localFolder, .directory: "local_folder"
        case .http, .web: "http"
        case .platform: "mac.platform"
        case .rss, .sqlite, .git, .imap, .database, .mcp, .custom: kind.rawValue
        }
    }

    private static func locationKind(for kind: MacCanonicalDataSourceKind) -> MacCanonicalDataSourceLocationKind {
        switch kind {
        case .http, .web, .rss: .httpURL
        case .localFile, .localFolder, .directory, .sqlite, .git: .localPath
        case .platform: .platformResource
        case .database: .databaseReference
        case .mcp: .mcpCapability
        case .imap, .custom: .opaqueReference
        }
    }

    private static func timestamp(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1_000) }
    private static let keychainService = "com.nola.mac.data-source"
    private static func secretReference(for sourceID: String) -> String { "data_source_secret:\(sourceID)" }

    private static func hasStoredSecret(in existing: MacCanonicalDataSource?) -> Bool {
        guard let existing else { return false }
        if case .bool(true)? = existing.configuration.parameters["hasSecret"] { return true }
        return !existing.configuration.secretReferences.isEmpty
    }

    private static func saveKeychainSecret(_ secret: String, account: String) {
        guard !MacProcessRuntimePolicy.isRunningTests else { return }
        deleteKeychainSecret(account: account)
        guard let data = secret.data(using: .utf8), !data.isEmpty else { return }
        _ = SecItemAdd([
            kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: keychainService,
            kSecAttrAccount as String: account, kSecValueData as String: data,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        ] as CFDictionary, nil)
    }

    private static func deleteKeychainSecret(account: String) {
        guard !MacProcessRuntimePolicy.isRunningTests else { return }
        _ = SecItemDelete([
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: keychainService, kSecAttrAccount as String: account
        ] as CFDictionary)
    }
}

private extension MacDataSourceUsageRecord {
    var canonicalInput: MacCanonicalDataSourceUsageInput {
        MacCanonicalDataSourceUsageInput(
            id: id.uuidString, sourceID: sourceID, sourceTitle: sourceTitle, consumer: consumer,
            purpose: purpose, conversationID: conversationID, disclosedToCloud: disclosedToCloud,
            metadata: [:], usedAtMs: Int64(usedAt.timeIntervalSince1970 * 1_000)
        )
    }
}

private extension MacCanonicalDataSourceUsageInput {
    var macRecord: MacDataSourceUsageRecord? {
        guard let id = UUID(uuidString: id) else { return nil }
        return MacDataSourceUsageRecord(
            id: id, sourceID: sourceID, sourceTitle: sourceTitle, consumer: consumer,
            purpose: purpose, conversationID: conversationID,
            usedAt: Date(timeIntervalSince1970: Double(usedAtMs) / 1_000), disclosedToCloud: disclosedToCloud
        )
    }
}

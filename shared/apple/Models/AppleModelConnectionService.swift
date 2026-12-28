// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

// MARK: - Shared Model Connection & Account Snapshots

nonisolated struct AppleModelProviderPreset: Decodable, Identifiable, Sendable {
    let id: String
    let title: String
    let endpoint: String
    let wire: String
    let requiresAPIKey: Bool
    let suggestedModels: [String]

    private enum CodingKeys: String, CodingKey {
        case id, title, endpoint, wire
        case requiresAPIKey = "requires_api_key"
        case suggestedModels = "suggested_models"
    }

    var isCustom: Bool { id == "custom" }
    var defaultName: String { isCustom ? "" : title }
}

nonisolated struct AppleModelConnectionSnapshot: Codable, Identifiable, Equatable, Sendable {
    let revision: Int64
    var document: Document
    var id: String { document.connection.id }
    struct Document: Codable, Equatable, Sendable {
        let format_version: Int
        var connection: Connection
        var catalog: Catalog?
        var capability_assessments: [CapabilityAssessment]? = nil
        init(format_version: Int, connection: Connection, catalog: Catalog? = nil, capability_assessments: [CapabilityAssessment]? = nil) {
            self.format_version = format_version; self.connection = connection
            self.catalog = catalog; self.capability_assessments = capability_assessments
        }
    }
    struct CapabilityAssessment: Codable, Equatable, Sendable {
        let model_id: String; let `protocol`: String
        let evidence: Evidence?; let user_override: AppleCoreJSONValue?
        struct Evidence: Codable, Equatable, Sendable {
            let text_generation: Bool; let account_revision: Int64?
            let credential_binding: String; let observed_at_ms: Int64
        }
    }
    struct Connection: Codable, Equatable, Sendable {
        let id: String; var display_name: String; var base_url: String; var protocols: [String]
        var account_id: String?; var credential_configured: Bool? = nil
        var hasBoundCredential: Bool { account_id != nil || credential_configured == true }
        let source: String; let source_id: String?; var enabled: Bool
        init(id: String, display_name: String, base_url: String, protocols: [String], account_id: String?,
             credential_configured: Bool? = nil, source: String, source_id: String?, enabled: Bool) {
            self.id = id; self.display_name = display_name; self.base_url = base_url; self.protocols = protocols
            self.account_id = account_id; self.credential_configured = credential_configured
            self.source = source; self.source_id = source_id; self.enabled = enabled
        }
        private enum Keys: String, CodingKey {
            case id, display_name, base_url, endpoint, protocols, `protocol`, account_id, credential_configured, source, source_id, enabled
        }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: Keys.self)
            let id = try c.decode(String.self, forKey: .id)
            guard let baseURL = try c.decodeIfPresent(String.self, forKey: .base_url) ?? c.decodeIfPresent(String.self, forKey: .endpoint) else {
                throw DecodingError.keyNotFound(Keys.base_url, .init(codingPath: decoder.codingPath, debugDescription: "Missing base_url or endpoint on model connection record."))
            }
            let protocols: [String]
            if let explicit = try c.decodeIfPresent([String].self, forKey: .protocols) { protocols = explicit }
            else if let single = try c.decodeIfPresent(String.self, forKey: .protocol), !single.isEmpty { protocols = [single] }
            else { protocols = ["chat_completions"] }
            self.id = id
            self.display_name = try c.decodeIfPresent(String.self, forKey: .display_name) ?? id
            self.base_url = baseURL; self.protocols = protocols
            self.account_id = try c.decodeIfPresent(String.self, forKey: .account_id)
            self.credential_configured = try c.decodeIfPresent(Bool.self, forKey: .credential_configured)
            self.source = try c.decodeIfPresent(String.self, forKey: .source) ?? "manual"
            self.source_id = try c.decodeIfPresent(String.self, forKey: .source_id)
            self.enabled = try c.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        }
        func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: Keys.self)
            try c.encode(id, forKey: .id); try c.encode(display_name, forKey: .display_name)
            try c.encode(base_url, forKey: .base_url); try c.encode(protocols, forKey: .protocols)
            try c.encode(account_id, forKey: .account_id); try c.encodeIfPresent(credential_configured, forKey: .credential_configured)
            try c.encode(source, forKey: .source); try c.encode(source_id, forKey: .source_id); try c.encode(enabled, forKey: .enabled)
        }
    }
    struct Catalog: Codable, Equatable, Sendable { let observed_at_ms: Int64; let source: String; let models: [Model] }
    struct Model: Codable, Identifiable, Equatable, Sendable {
        let model_id: String; let display_name: String; let `protocol`: String
        let context_window: UInt64?; let output_limit: UInt64?
        let modalities: [String]; let reasoning_levels: [String]
        var summary_supported: Bool? = nil; let execution_capabilities: AppleCoreJSONValue?
        var id: String { `protocol` + ":" + model_id }
    }
    init(revision: Int64, document: Document) { self.revision = revision; self.document = document }
    private enum EnvelopeKeys: String, CodingKey { case revision, document, connection, catalog, capability_assessments, format_version }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: EnvelopeKeys.self)
        self.revision = try c.decodeIfPresent(Int64.self, forKey: .revision) ?? 1
        if let document = try c.decodeIfPresent(Document.self, forKey: .document) { self.document = document; return }
        if let connection = try c.decodeIfPresent(Connection.self, forKey: .connection) {
            self.document = Document(
                format_version: try c.decodeIfPresent(Int.self, forKey: .format_version) ?? 1,
                connection: connection,
                catalog: try c.decodeIfPresent(Catalog.self, forKey: .catalog),
                capability_assessments: try c.decodeIfPresent([CapabilityAssessment].self, forKey: .capability_assessments)
            )
            return
        }
        self.document = Document(format_version: 1, connection: try Connection(from: decoder), catalog: try c.decodeIfPresent(Catalog.self, forKey: .catalog))
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: EnvelopeKeys.self)
        try c.encode(revision, forKey: .revision); try c.encode(document, forKey: .document)
    }
}

nonisolated struct AppleModelAccountSnapshot: Codable, Identifiable, Equatable, Sendable {
    let revision: Int64
    let account: Account
    var id: String { account.id }
    struct Account: Codable, Equatable, Sendable {
        let id: String; let display_name: String; let source: String; let credential_ref: String?; let state: String
    }
    init(revision: Int64, account: Account) { self.revision = revision; self.account = account }
    private enum EnvelopeKeys: String, CodingKey { case revision, account }
    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: EnvelopeKeys.self)
        self.revision = try c.decodeIfPresent(Int64.self, forKey: .revision) ?? 1
        self.account = try c.decodeIfPresent(Account.self, forKey: .account) ?? Account(from: decoder)
    }
    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: EnvelopeKeys.self)
        try c.encode(revision, forKey: .revision); try c.encode(account, forKey: .account)
    }
}

#if os(macOS)
typealias MacModelConnectionSnapshot = AppleModelConnectionSnapshot
typealias MacModelAccountSnapshot = AppleModelAccountSnapshot
typealias MacModelConnectionService = AppleModelConnectionService
#elseif os(iOS)
typealias IOSModelConnectionSnapshot = AppleModelConnectionSnapshot
typealias IOSModelAccountSnapshot = AppleModelAccountSnapshot
typealias IOSModelConnectionService = AppleModelConnectionService

nonisolated enum IOSModelConnectionInputError: LocalizedError, Equatable {
    case invalidEndpoint, missingModelID
    var errorDescription: String? {
        self == .missingModelID
            ? NSLocalizedString("model.setup.model_required", value: "Enter the model ID supplied by your service.", comment: "Missing model ID")
            : NSLocalizedString("model.connections.invalid_endpoint", value: "Enter an HTTP or HTTPS API address without a username, password, query, or fragment.", comment: "Invalid API endpoint")
    }
}
#endif

// MARK: - Unified Model Connection Service

nonisolated final class AppleModelConnectionService: Sendable {
    #if os(macOS)
    let application: MacApplicationPort
    init(application: MacApplicationPort) { self.application = application }
    #elseif os(iOS)
    let application: IOSApplicationRuntime
    let credentials: IOSCloudCredentialOwner
    init(application: IOSApplicationRuntime, credentials: IOSCloudCredentialOwner = .shared) {
        self.application = application; self.credentials = credentials
    }
    #endif
    fileprivate var now: AppleCoreJSONValue { .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)) }
    static func isValidEndpoint(_ endpoint: String) -> Bool {
        guard let url = URLComponents(string: endpoint), let scheme = url.scheme?.lowercased(),
              ["https", "http"].contains(scheme), let host = url.host, !host.isEmpty,
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil else { return false }
        return true
    }
    fileprivate static func toJSONValue<T: Encodable>(_ value: T) throws -> AppleCoreJSONValue {
        try AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: AppleJSONCodec.encoder.encode(value))
    }
    fileprivate func executeModelEnvelope(_ command: [String: AppleCoreJSONValue]) throws -> AppleCoreJSONValue {
        let envelope = AppleCoreJSONValue.object(["type": .string("model"), "command": .object(command)])
        #if os(macOS)
        return try application.executeAgentRoomEnvelope(envelope)
        #elseif os(iOS)
        return try application.executeAgentCommand(envelope)
        #endif
    }
    fileprivate func rejectedError(_ message: String) -> Error {
        #if os(macOS)
        return MacApplicationPortError.rejected(message)
        #elseif os(iOS)
        return IOSApplicationRuntimeError.rejected(message)
        #endif
    }
    fileprivate func notifyConfigurationDidChange() {
        #if os(macOS)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
        #endif
    }
    func command<T: Decodable>(_ command: [String: AppleCoreJSONValue]) throws -> T {
        let value = try executeModelEnvelope(command)
        return try AppleJSONCodec.decoder.decode(T.self, from: AppleJSONCodec.encoder.encode(value))
    }
    private func listRecords<T: Decodable>(commandType: String, envelopeKey: String, isRecord: (AppleCoreJSONValue) -> Bool) throws -> [T] {
        let value = try executeModelEnvelope(["type": .string(commandType)])
        if case .object(let envelope) = value,
           case .array(let items) = envelope[envelopeKey] ?? envelope["items"] ?? .array([]) {
            return items.compactMap { item -> T? in
                guard isRecord(item), let data = try? AppleJSONCodec.encoder.encode(item) else { return nil }
                return try? AppleJSONCodec.decoder.decode(T.self, from: data)
            }
        }
        return try AppleJSONCodec.decoder.decode([T].self, from: AppleJSONCodec.encoder.encode(value))
    }
    func providerPresets() async throws -> [AppleModelProviderPreset] {
        struct Catalog: Decodable {
            let presets: [AppleModelProviderPreset]
        }
        return try await Task.detached(priority: .userInitiated) { [application] in
            let catalog: Catalog = try application.executeCommand(AppleTypedCommand(type: "model_provider_presets"))
            let presets = catalog.presets
            guard Set(presets.map(\.id)).count == presets.count, presets.contains(where: \.isCustom),
                  presets.allSatisfy({ !$0.id.isEmpty && ($0.isCustom ? $0.endpoint.isEmpty : Self.isValidEndpoint($0.endpoint)) }) else {
                #if os(macOS)
                throw MacApplicationPortError.invalidResponse
                #else
                throw IOSApplicationRuntimeError.invalidResponse
                #endif
            }
            return presets
        }.value
    }

    func connections() throws -> [AppleModelConnectionSnapshot] {
        try listRecords(commandType: "list_connections", envelopeKey: "connections") { value in
            guard case .object(let d) = value else { return false }
            return d["document"] != nil || d["connection"] != nil || d["base_url"] != nil || d["endpoint"] != nil || d["protocols"] != nil
        }
    }
    func accounts() throws -> [AppleModelAccountSnapshot] {
        try listRecords(commandType: "list_accounts", envelopeKey: "accounts") { value in
            guard case .object(let d) = value else { return false }
            if d["account"] != nil { return true }
            if d["base_url"] != nil || d["endpoint"] != nil || d["protocols"] != nil || d["document"] != nil { return false }
            return d["state"] != nil || d["credential_ref"] != nil || d["account_id"] != nil
        }
    }
    func enabledModels(connectionID: String) throws -> Set<String> { try enabledModelsByConnection()[connectionID] ?? [] }
    func enabledModelsByConnection() throws -> [String: Set<String>] {
        var result: [String: Set<String>] = [:]
        for profile in try application.listModelProfiles() {
            guard profile.enabled, profile.deletedAtMs == nil,
                  let source = try JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any],
                  let connectionID = source["connectionID"] as? String, let catalogKey = source["catalogKey"] as? String else { continue }
            result[connectionID, default: []].insert(catalogKey)
        }
        return result
    }
    struct InventorySnapshot: Sendable {
        let connections: [AppleModelConnectionSnapshot]
        let accounts: [AppleModelAccountSnapshot]
        let enabledByConnection: [String: Set<String>]
    }
    func loadInventory() throws -> InventorySnapshot {
        let currentConnections = try connections(), currentAccounts = try accounts(), enabledMap = try enabledModelsByConnection()
        return InventorySnapshot(
            connections: currentConnections, accounts: currentAccounts,
            enabledByConnection: Dictionary(uniqueKeysWithValues: currentConnections.map { ($0.id, enabledMap[$0.id] ?? []) })
        )
    }
    func credential(connectionID: String, endpoint: String, wireProtocol: String) throws -> (reference: String, secret: String) {
        #if os(macOS)
        guard wireProtocol != "siwc_responses" else {
            throw rejectedError("ChatGPT authorization is resolved only by the local Host, never as an API key")
        }
        #endif
        let snapshot: AppleModelConnectionSnapshot? = try command(["type": .string("get_connection"), "id": .string(connectionID)])
        guard let connection = snapshot?.document.connection, connection.enabled,
              connection.base_url == endpoint, connection.protocols.contains(wireProtocol) else {
            throw rejectedError("Model connection no longer matches its execution route")
        }
        guard let accountID = connection.account_id else { return ("", "") }
        let account: AppleModelAccountSnapshot? = try command(["type": .string("get_account"), "id": .string(accountID)])
        guard let account, account.account.state == "ready", let reference = account.account.credential_ref else {
            throw rejectedError("Model account is unavailable or needs reconnection")
        }
        #if os(macOS)
        let secret = try MacAppleChatConfigurationStore(applicationPort: application).resolveAccountSecret(
            reference, connectionID: connectionID, endpoint: endpoint, wireProtocol: wireProtocol)
        #elseif os(iOS)
        let secret = try credentials.resolveAccountSecret(reference, connectionID: connectionID, endpoint: endpoint, wireProtocol: wireProtocol)
        #endif
        return (reference, secret)
    }
    func disconnect(_ snapshot: AppleModelConnectionSnapshot) throws -> AppleModelConnectionSnapshot { try setConnectionEnabled(snapshot, enabled: false) }
    func reconnect(_ snapshot: AppleModelConnectionSnapshot) throws -> AppleModelConnectionSnapshot { try setConnectionEnabled(snapshot, enabled: true) }
    private func setConnectionEnabled(_ snapshot: AppleModelConnectionSnapshot, enabled: Bool) throws -> AppleModelConnectionSnapshot {
        var document = snapshot.document; document.connection.enabled = enabled
        let updated: AppleModelConnectionSnapshot = try command([
            "type": .string("save_connection"), "input": try Self.toJSONValue(document.connection),
            "expected_revision": .signedInteger(snapshot.revision), "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
        return updated
    }
    private func account(_ id: String) throws -> AppleModelAccountSnapshot? {
        try command(["type": .string("get_account"), "id": .string(id)])
    }

    private func removeLocalReference(_ reference: String) {
        guard reference.hasPrefix("account:") else { return }
        #if os(macOS)
        MacAppleChatConfigurationStore(applicationPort: application).deleteAccountSecret(reference)
        #else
        credentials.delete(reference)
        #endif
    }

    /// The device owns key material. Core owns the account, connection, enabled
    /// models and revisions, and commits their projections in one transaction.
    private func publishConnection(
        _ connection: AppleModelConnectionSnapshot.Connection, expectedRevision: Int64,
        secret: String? = nil, clearSecret: Bool = false,
        options: [String: AppleCoreJSONValue] = [:]
    ) throws -> AppleModelConnectionSnapshot {
        var input = connection
        var request = options
        request["type"] = .string(options["models"] == nil ? "save_connection" : "import_connection")
        request["expected_revision"] = .signedInteger(expectedRevision)
        request["updated_at_ms"] = now
        let prior = try connection.account_id.flatMap { try account($0) }
        let oldReference = prior?.account.credential_ref
        var stagedReference: String?
        if let secret, !secret.isEmpty, !clearSecret {
            #if os(macOS)
            let owner = MacAppleChatConfigurationStore(applicationPort: application)
            #else
            let owner = credentials
            #endif
            stagedReference = try owner.storeAccountSecret(
                secret, connectionID: connection.id, endpoint: connection.base_url, protocols: connection.protocols
            )
            input.account_id = prior?.id ?? UUID().uuidString.lowercased()
            #if os(macOS)
            // Mirror manual provider secrets into Core's encrypted vault so `nola server`
            // (mobile handoff, Web, CLI, and automations) can authenticate without Keychain IPC.
            request["api_key"] = .string(secret)
            #endif
        }
        if clearSecret {
            input.account_id = nil
            request["clear_api_key"] = .bool(true)
        }
        let accountID = prior?.id ?? input.account_id
        let rename = prior.map { $0.account.display_name != connection.display_name } ?? false
        if let accountID, clearSecret || stagedReference != nil || rename {
            let reference = clearSecret ? nil : (stagedReference ?? oldReference)
            let state = clearSecret ? "disconnected" : (stagedReference != nil ? "ready" : prior?.account.state ?? "ready")
            request["expected_account_revision"] = .signedInteger(prior?.revision ?? 0)
            request["account"] = .object([
                "id": .string(accountID), "display_name": .string(connection.display_name),
                "source": .string(prior?.account.source ?? connection.source),
                "credential_ref": reference.map(AppleCoreJSONValue.string) ?? .null, "state": .string(state),
            ])
        }

        let saved: AppleModelConnectionSnapshot
        do {
            request["input"] = try Self.toJSONValue(input)
            saved = try command(request)
        } catch {
            // A lost response can also mean the transaction succeeded. Only
            // reclaim a staged key after confirming it was not published.
            if let stagedReference, let accountID {
                do {
                    if try account(accountID)?.account.credential_ref != stagedReference {
                        removeLocalReference(stagedReference)
                    }
                } catch {
                    // Keep a potentially live reference if the read also failed.
                }
            }
            throw error
        }
        if (clearSecret || stagedReference != nil), let oldReference, oldReference != stagedReference,
           let accountID, let latest = try? account(accountID), latest.account.credential_ref != oldReference {
            removeLocalReference(oldReference)
        }
        notifyConfigurationDidChange()
        return saved
    }

    #if os(macOS)
    /// Idempotently mirrors existing macOS Keychain manual API keys into Core's encrypted vault
    /// before launching `nola server`, so mobile/Web/remote handoff can authenticate with every
    /// provider configured on this Mac without bumping account revisions.
    func syncManualKeychainSecretsToCoreVault() {
        guard let snapshots = try? connections() else { return }
        let store = MacAppleChatConfigurationStore(applicationPort: application)
        for snapshot in snapshots {
            let conn = snapshot.document.connection
            guard conn.enabled, let accountID = conn.account_id, !accountID.isEmpty,
                  let wire = conn.protocols.first, wire != "siwc_responses" else { continue }
            guard let acct = try? account(accountID),
                  acct.account.state == "ready",
                  let ref = acct.account.credential_ref, ref.hasPrefix("account:"),
                  let secret = try? store.resolveAccountSecret(
                      ref, connectionID: conn.id, endpoint: conn.base_url, wireProtocol: wire
                  ), !secret.isEmpty else { continue }
            let _: AppleCoreJSONValue? = try? command([
                "type": .string("save_account"),
                "mirror_secret_only": .bool(true),
                "expected_revision": .signedInteger(acct.revision),
                "input": .object([
                    "id": .string(accountID),
                    "api_key": .string(secret),
                ]),
            ])
        }
    }
    #endif

    @discardableResult
    fileprivate func saveAccount(id: String, displayName: String, source: String, credentialRef: String?, state: String, expectedRevision: Int64?) throws -> AppleModelAccountSnapshot {
        try command([
            "type": .string("save_account"),
            "input": .object(["id": .string(id), "display_name": .string(displayName), "source": .string(source),
                              "credential_ref": credentialRef.map(AppleCoreJSONValue.string) ?? .null, "state": .string(state)]),
            "expected_revision": expectedRevision.map(AppleCoreJSONValue.signedInteger) ?? .null, "updated_at_ms": now,
        ])
    }
    func enable(_ snapshot: AppleModelConnectionSnapshot, modelIDs: Set<String>) throws {
        let _: AppleCoreJSONValue = try command([
            "type": .string("configure_connection_models"), "connection_id": .string(snapshot.id),
            "expected_revision": .signedInteger(snapshot.revision),
            "enabled_model_ids": .array(modelIDs.sorted().map(AppleCoreJSONValue.string)),
            "selected_model_id": .null, "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
    }
    func discover(_ snapshot: AppleModelConnectionSnapshot) async throws -> AppleModelConnectionSnapshot {
        try Task.checkCancellation()
        let connection = snapshot.document.connection
        guard let wire = connection.protocols.first else { throw rejectedError("Invalid model discovery route") }
        do {
            #if os(macOS)
            let cred = try await Task.detached(priority: .userInitiated) { [self] in
                try self.credential(connectionID: connection.id, endpoint: connection.base_url, wireProtocol: wire)
            }.value
            #else
            let cred = try credential(connectionID: connection.id, endpoint: connection.base_url, wireProtocol: wire)
            #endif
            let models = try await AppleModelCatalogDiscovery.discover(endpoint: connection.base_url, wireProtocol: wire, secret: cred.secret)
            let entries: [AppleCoreJSONValue] = try models.map {
                try AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: $0.catalogData(wireProtocol: wire))
            }
            try Task.checkCancellation()
            let refreshCmd: [String: AppleCoreJSONValue] = [
                "type": .string("refresh_connection_catalog"), "connection_id": .string(connection.id),
                "expected_revision": .signedInteger(snapshot.revision), "models": .array(entries), "observed_at_ms": now,
            ]
            #if os(macOS)
            let updated: AppleModelConnectionSnapshot = try await Task.detached(priority: .userInitiated) { [self] in try self.command(refreshCmd) }.value
            #else
            let updated: AppleModelConnectionSnapshot = try command(refreshCmd)
            #endif
            notifyConfigurationDidChange()
            return updated
        } catch is CancellationError { throw CancellationError() }
        catch {
            #if os(macOS)
            let nsErr = error as NSError
            Logger.shared.log(.error, "MacModelConnectionService", "Model catalog discovery failed", metadata: [
                "connectionID": connection.id, "host": URL(string: connection.base_url)?.host ?? "unknown",
                "protocol": wire, "errorDomain": nsErr.domain, "errorCode": String(nsErr.code), "error": error.localizedDescription,
            ])
            #endif
            throw error
        }
    }
}

// MARK: - macOS-Specific Connection Operations

#if os(macOS)
nonisolated extension AppleModelConnectionService {
    func makeImportBridge() throws -> MacModelImportBridge { try MacModelImportBridge(application: application) }
    func addManualModel(_ snapshot: AppleModelConnectionSnapshot, modelID: String) throws -> AppleModelConnectionSnapshot {
        let trimmed = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            throw rejectedError(String(localized: "model.setup.invalid_connection"))
        }
        let wire = snapshot.document.connection.protocols.first ?? "chat_completions"
        var entries: [AppleCoreJSONValue] = []
        var alreadyPresent = false
        for existing in snapshot.document.catalog?.models ?? [] {
            if existing.model_id.caseInsensitiveCompare(trimmed) == .orderedSame && existing.protocol == wire {
                alreadyPresent = true
            }
            if let data = try? AppleJSONCodec.encoder.encode(existing),
               let val = try? AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: data) {
                entries.append(val)
            }
        }
        if !alreadyPresent {
            entries.append(.object([
                "model_id": .string(trimmed),
                "display_name": .string(trimmed),
                "protocol": .string(wire),
            ]))
        }
        let updated: AppleModelConnectionSnapshot = try command([
            "type": .string("refresh_connection_catalog"),
            "connection_id": .string(snapshot.id),
            "expected_revision": .signedInteger(snapshot.revision),
            "models": .array(entries),
            "observed_at_ms": now,
        ])
        notifyConfigurationDidChange()
        return updated
    }
    func setCapabilityOverride(_ snapshot: AppleModelConnectionSnapshot, model: AppleModelConnectionSnapshot.Model, capabilities: AppleCoreJSONValue?) throws -> AppleModelConnectionSnapshot {
        let updated: AppleModelConnectionSnapshot = try command([
            "type": .string("set_connection_capability_override"), "connection_id": .string(snapshot.id),
            "expected_revision": .signedInteger(snapshot.revision), "model_id": .string(model.model_id),
            "protocol": .string(model.protocol), "capabilities": capabilities ?? .null, "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
        return updated
    }
    func create(name: String, endpoint: String, wireProtocol: String, secret: String) throws -> AppleModelConnectionSnapshot {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let address = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidEndpoint(address), !trimmedName.isEmpty else {
            throw rejectedError(String(localized: "model.setup.invalid_connection"))
        }
        let connection = AppleModelConnectionSnapshot.Connection(
            id: UUID().uuidString.lowercased(), display_name: trimmedName, base_url: address,
            protocols: [wireProtocol], account_id: nil, source: "manual", source_id: nil, enabled: true
        )
        return try publishConnection(connection, expectedRevision: 0, secret: secret)
    }

    func update(_ snapshot: AppleModelConnectionSnapshot, name: String, endpoint: String, wireProtocol: String,
                secret: String? = nil, clearSecret: Bool = false) throws -> AppleModelConnectionSnapshot {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedEndpoint = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidEndpoint(trimmedEndpoint), !trimmedName.isEmpty else {
            throw rejectedError(String(localized: "model.setup.invalid_connection"))
        }
        var connection = snapshot.document.connection
        let routeChanged = trimmedEndpoint != connection.base_url || connection.protocols.first != wireProtocol
        if routeChanged && connection.hasBoundCredential && !clearSecret && (secret?.isEmpty ?? true) {
            throw rejectedError(String(localized: "model.setup.replace_secret"))
        }
        connection.display_name = trimmedName
        connection.base_url = trimmedEndpoint
        if routeChanged { connection.protocols = [wireProtocol] }
        return try publishConnection(
            connection, expectedRevision: snapshot.revision, secret: secret, clearSecret: clearSecret,
            options: ["clear_catalog": .bool(routeChanged)]
        )
    }

    func delete(_ snapshot: AppleModelConnectionSnapshot, deleteAccount: Bool = true) throws {
        struct DeleteResult: Decodable { let ok: Bool?; let deleted: Bool?; let deleted_account_id: String? }
        let credentialStore = MacAppleChatConfigurationStore(applicationPort: application)
        var credentialRefToDelete: String?
        if deleteAccount, let accountID = snapshot.document.connection.account_id,
           let acct: AppleModelAccountSnapshot = try? command(["type": .string("get_account"), "id": .string(accountID)]),
           let ref = acct.account.credential_ref, !ref.isEmpty {
            credentialRefToDelete = ref
        }
        let result: DeleteResult = try command([
            "type": .string("delete_connection"), "id": .string(snapshot.id),
            "delete_account": .bool(deleteAccount), "deleted_at_ms": now,
        ])
        if result.deleted_account_id != nil, let ref = credentialRefToDelete { credentialStore.deleteAccountSecret(ref) }
        notifyConfigurationDidChange()
    }
    func clearAllConnectionsAndAccounts() async throws {
        for connection in try connections() {
            try enable(connection, modelIDs: [])
            if let latest: AppleModelConnectionSnapshot = try command(["type": .string("get_connection"), "id": .string(connection.id)]),
               latest.document.connection.enabled { _ = try disconnect(latest) }
        }
        for account in try accounts() {
            if account.account.source == "nola_chatgpt" {
                if let bridge = try? MacSiwcAccountBridge(application: application) {
                    defer { bridge.close() }
                    if let status = try? await bridge.manage("account_status", account: account, sessionRevision: nil),
                       let session = status.session, session.signed_in {
                        _ = try? await bridge.manage("sign_out", account: status.account, sessionRevision: session.session_revision, acknowledgeSignOut: true)
                    }
                }
                if let latest: AppleModelAccountSnapshot = try command(["type": .string("get_account"), "id": .string(account.id)]),
                   latest.account.state != "disconnected" || latest.account.credential_ref != nil {
                    try saveAccount(id: latest.account.id, displayName: latest.account.display_name, source: latest.account.source, credentialRef: nil, state: "disconnected", expectedRevision: latest.revision)
                }
            } else {
                if account.account.state != "disconnected" || account.account.credential_ref != nil {
                    try saveAccount(id: account.account.id, displayName: account.account.display_name, source: account.account.source, credentialRef: nil, state: "disconnected", expectedRevision: account.revision)
                    if let reference = account.account.credential_ref { removeLocalReference(reference) }
                }
            }
        }
        notifyConfigurationDidChange()
    }
}
#endif

// MARK: - iOS-Specific Connection Operations

#if os(iOS)
/// A revision-bound view of a device-managed provider. The editor never
/// needs the secret or its storage reference.
nonisolated struct IOSManualModelProvider: Identifiable, Equatable, Sendable {
    let connection: AppleModelConnectionSnapshot.Connection
    let revision: Int64
    let accountRevision: Int64?
    var id: String { connection.id }
}

nonisolated extension AppleModelConnectionService {
    func manualProviders() throws -> [IOSManualModelProvider] {
        let records = try connections()
        let accounts = try records.contains { $0.document.connection.account_id != nil } ? self.accounts() : []
        let owners = Dictionary(grouping: records.compactMap { $0.document.connection.account_id }, by: { $0 })
        return records.compactMap { record in
            let connection = record.document.connection
            guard connection.source == "manual", connection.source_id == nil, !connection.protocols.isEmpty,
                  connection.protocols.allSatisfy({ ModelWireProtocol(rawValue: $0) != nil }) else { return nil }
            var accountRevision: Int64?
            if let id = connection.account_id {
                guard owners[id]?.count == 1, let account = accounts.first(where: { $0.id == id }),
                      account.account.source == "manual", account.account.credential_ref?.hasPrefix("account:") == true
                else { return nil }
                accountRevision = account.revision
            } else if connection.hasBoundCredential { return nil }
            return IOSManualModelProvider(connection: connection, revision: record.revision, accountRevision: accountRevision)
        }
    }

    private func validateManualProvider(_ original: IOSManualModelProvider) throws {
        guard try manualProviders().contains(original) else {
            throw rejectedError(String(localized: "model.connections.changed"))
        }
    }

    func updateManualProvider(_ original: IOSManualModelProvider, name: String, endpoint: String,
                              secret: String, clearSecret: Bool) throws {
        let address = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidEndpoint(address) else { throw IOSModelConnectionInputError.invalidEndpoint }
        guard !label.isEmpty, !clearSecret || secret.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        var connection = original.connection
        guard address == connection.base_url || !connection.hasBoundCredential || clearSecret || !secret.isEmpty else {
            throw rejectedError(String(localized: "model.setup.replace_secret"))
        }
        try validateManualProvider(original)
        connection.display_name = label
        connection.base_url = address
        // save_connection refreshes every enabled profile on this route in
        // one transaction, without importing a catalog or changing model IDs.
        _ = try publishConnection(connection, expectedRevision: original.revision,
                                  secret: secret.isEmpty ? nil : secret, clearSecret: clearSecret)
    }

    func deleteManualProvider(_ original: IOSManualModelProvider) throws {
        struct Receipt: Decodable { let deleted: Bool; let deleted_account_id: String? }
        try validateManualProvider(original)
        let previous = try original.connection.account_id.flatMap { try account($0) }
        guard previous?.revision == original.accountRevision else {
            throw rejectedError(String(localized: "model.connections.changed"))
        }
        let result: Receipt = try command([
            "type": .string("delete_connection"), "id": .string(original.id),
            "expected_revision": .signedInteger(original.revision),
            "delete_account": .bool(true), "deleted_at_ms": now
        ])
        guard result.deleted else { throw IOSApplicationRuntimeError.invalidResponse }
        if let previous, result.deleted_account_id == previous.id,
           let reference = previous.account.credential_ref {
            removeLocalReference(reference)
        }
    }

    func create(name: String, endpoint: String, wireProtocol: String, secret: String, modelID: String, discoveredModel: AppleModelCatalogDiscovery.Model? = nil) throws -> AppleModelConnectionSnapshot {
        let endpoint = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        let modelID = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard Self.isValidEndpoint(endpoint) else { throw IOSModelConnectionInputError.invalidEndpoint }
        guard !modelID.isEmpty else { throw IOSModelConnectionInputError.missingModelID }
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let displayName = trimmedName.isEmpty ? "\(endpoint) · \(wireProtocol)" : trimmedName
        let previous = try connections().first {
            $0.document.connection.source == "manual" &&
            $0.document.connection.display_name.caseInsensitiveCompare(displayName) == .orderedSame &&
            $0.document.connection.base_url == endpoint && $0.document.connection.protocols == [wireProtocol]
        }
        let id = previous?.id ?? UUID().uuidString.lowercased()
        var entries: [AppleCoreJSONValue] = try (previous?.document.catalog?.models ?? []).map { try Self.toJSONValue($0) }
        if let observed = discoveredModel, observed.id == modelID {
            let entry = try AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: observed.catalogData(wireProtocol: wireProtocol))
            if let index = previous?.document.catalog?.models.firstIndex(where: { $0.model_id == modelID && $0.protocol == wireProtocol }) { entries[index] = entry }
            else { entries.append(entry) }
        } else if !(previous?.document.catalog?.models ?? []).contains(where: { $0.model_id == modelID && $0.protocol == wireProtocol }) {
            let manual = AppleModelCatalogDiscovery.Model(id: modelID, displayName: modelID)
            entries.append(try AppleJSONCodec.decoder.decode(AppleCoreJSONValue.self, from: manual.catalogData(wireProtocol: wireProtocol)))
        }
        let connection = AppleModelConnectionSnapshot.Connection(
            id: id, display_name: displayName, base_url: endpoint, protocols: [wireProtocol],
            account_id: previous?.document.connection.account_id, source: "manual", source_id: nil, enabled: true
        )
        return try publishConnection(
            connection, expectedRevision: previous?.revision ?? 0, secret: secret,
            options: ["models": .array(entries), "enable_models": .bool(true)]
        )
    }
    func availableModels(for model: ModelInfo) async throws -> [AppleModelCatalogDiscovery.Model] {
        guard let stored = try application.modelProfile(id: model.id), stored.enabled, stored.deletedAtMs == nil,
              let current = ModelSelectionManager.modelInfo(from: stored),
              let endpoint = current.baseURL, endpoint == model.baseURL,
              let wire = current.wireProtocol, wire == model.wireProtocol,
              let source = try JSONSerialization.jsonObject(with: Data(stored.sourceJSON.utf8)) as? [String: Any],
              source["sourceKind"] as? String != "nola_chatgpt" else { throw IOSCloudCredentialError.invalidReference }
        let secret = if let id = source["connectionID"] as? String {
            try credential(connectionID: id, endpoint: endpoint, wireProtocol: wire.rawValue).secret
        } else { try credentials.resolve(model: current) ?? "" }
        return try await AppleModelCatalogDiscovery.discover(endpoint: endpoint, wireProtocol: wire.rawValue, secret: secret)
    }
    func configureProtocol(for model: ModelInfo, wireProtocol: ModelWireProtocol, choice: AppleModelCatalogDiscovery.Model? = nil) throws -> ModelInfo {
        let supported: Set<ModelWireProtocol> = [.responses, .chatCompletions, .anthropic, .gemini]
        guard !model.isLocal, !model.isWebBackend, supported.contains(wireProtocol),
              let stored = try application.modelProfile(id: model.id), stored.enabled, stored.deletedAtMs == nil,
              let current = ModelSelectionManager.modelInfo(from: stored),
              current.baseURL == model.baseURL, current.wireProtocol == model.wireProtocol,
              current.effectiveUpstreamModelId == model.effectiveUpstreamModelId,
              let endpoint = current.baseURL, let originalWire = current.wireProtocol, supported.contains(originalWire),
              let source = try JSONSerialization.jsonObject(with: Data(stored.sourceJSON.utf8)) as? [String: Any],
              source["sourceKind"] as? String != "nola_chatgpt" else { throw IOSCloudCredentialError.invalidReference }
        let requestedID = choice?.id ?? current.effectiveUpstreamModelId
        if originalWire == wireProtocol && requestedID == current.effectiveUpstreamModelId { return current }
        var name = ""
        let secret: String
        if let connectionID = source["connectionID"] as? String {
            secret = try credential(connectionID: connectionID, endpoint: endpoint, wireProtocol: originalWire.rawValue).secret
            if originalWire == wireProtocol {
                guard let saved = try connections().first(where: { $0.id == connectionID }),
                      saved.document.connection.source == "manual", saved.document.connection.base_url == endpoint,
                      saved.document.connection.protocols == [originalWire.rawValue] else { throw IOSCloudCredentialError.invalidReference }
                name = saved.document.connection.display_name
            }
        } else { secret = try credentials.resolve(model: current) ?? "" }
        let connection = try create(name: name, endpoint: endpoint, wireProtocol: wireProtocol.rawValue, secret: secret, modelID: requestedID, discoveredModel: choice)
        guard let profile = try application.listModelProfiles().first(where: { candidate in
            guard candidate.enabled, candidate.deletedAtMs == nil, candidate.modelName == requestedID,
                  let source = try? JSONSerialization.jsonObject(with: Data(candidate.sourceJSON.utf8)) as? [String: Any] else { return false }
            return source["connectionID"] as? String == connection.id && source["wireProtocol"] as? String == wireProtocol.rawValue
        }), let configured = ModelSelectionManager.modelInfo(from: profile) else { throw IOSApplicationRuntimeError.invalidResponse }
        return configured
    }
    func discover(endpoint: String, wireProtocol: String, secret: String, name: String) async throws -> [AppleModelCatalogDiscovery.Model] {
        var key = secret
        let trimmedEndpoint = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        let host = URLComponents(string: trimmedEndpoint)?.host ?? ""
        let label = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let defaultDisplayName = "\(trimmedEndpoint) · \(wireProtocol)"
        if key.isEmpty, let connection = try connections().first(where: {
            $0.document.connection.enabled && $0.document.connection.source == "manual" &&
            $0.document.connection.base_url == trimmedEndpoint && $0.document.connection.protocols == [wireProtocol] &&
            (label.isEmpty
                ? ($0.document.connection.display_name.caseInsensitiveCompare(defaultDisplayName) == .orderedSame
                    || (!host.isEmpty && $0.document.connection.display_name.caseInsensitiveCompare(host) == .orderedSame))
                : $0.document.connection.display_name.caseInsensitiveCompare(label) == .orderedSame)
        }) {
            key = try credential(connectionID: connection.id, endpoint: trimmedEndpoint, wireProtocol: wireProtocol).secret
        }
        return try await AppleModelCatalogDiscovery.discover(endpoint: trimmedEndpoint, wireProtocol: wireProtocol, secret: key)
    }
}
#endif

// SPDX-License-Identifier: Apache-2.0
import Foundation

// MARK: - Shared Model Connection & Account Snapshots

nonisolated struct AppleModelConnectionSnapshot: Codable, Identifiable, Equatable, Sendable {
    let revision: Int64
    var document: Document
    var id: String { document.connection.id }

    struct Document: Codable, Equatable, Sendable {
        let format_version: Int
        var connection: Connection
        var catalog: Catalog?
        var capability_assessments: [CapabilityAssessment]? = nil

        init(
            format_version: Int,
            connection: Connection,
            catalog: Catalog? = nil,
            capability_assessments: [CapabilityAssessment]? = nil
        ) {
            self.format_version = format_version
            self.connection = connection
            self.catalog = catalog
            self.capability_assessments = capability_assessments
        }
    }

    struct CapabilityAssessment: Codable, Equatable, Sendable {
        let model_id: String
        let `protocol`: String
        let evidence: Evidence?
        let user_override: AppleCoreJSONValue?

        struct Evidence: Codable, Equatable, Sendable {
            let text_generation: Bool
            let account_revision: Int64?
            let credential_binding: String
            let observed_at_ms: Int64
        }
    }

    struct Connection: Codable, Equatable, Sendable {
        let id: String
        var display_name: String
        var base_url: String
        var protocols: [String]
        var account_id: String?
        var credential_configured: Bool? = nil
        let source: String
        let source_id: String?
        var enabled: Bool

        init(
            id: String,
            display_name: String,
            base_url: String,
            protocols: [String],
            account_id: String?,
            credential_configured: Bool? = nil,
            source: String,
            source_id: String?,
            enabled: Bool
        ) {
            self.id = id
            self.display_name = display_name
            self.base_url = base_url
            self.protocols = protocols
            self.account_id = account_id
            self.credential_configured = credential_configured
            self.source = source
            self.source_id = source_id
            self.enabled = enabled
        }

        private enum Keys: String, CodingKey {
            case id
            case display_name
            case base_url
            case endpoint
            case protocols
            case `protocol`
            case account_id
            case credential_configured
            case source
            case source_id
            case enabled
        }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: Keys.self)
            let id = try container.decode(String.self, forKey: .id)
            guard let baseURL = try container.decodeIfPresent(String.self, forKey: .base_url)
                ?? container.decodeIfPresent(String.self, forKey: .endpoint) else {
                throw DecodingError.keyNotFound(
                    Keys.base_url,
                    DecodingError.Context(
                        codingPath: decoder.codingPath,
                        debugDescription: "Missing base_url or endpoint on model connection record."
                    )
                )
            }
            let protocols: [String]
            if let explicit = try container.decodeIfPresent([String].self, forKey: .protocols) {
                protocols = explicit
            } else if let single = try container.decodeIfPresent(String.self, forKey: .protocol), !single.isEmpty {
                protocols = [single]
            } else {
                protocols = ["chat_completions"]
            }
            self.id = id
            self.display_name = try container.decodeIfPresent(String.self, forKey: .display_name) ?? id
            self.base_url = baseURL
            self.protocols = protocols
            self.account_id = try container.decodeIfPresent(String.self, forKey: .account_id)
            self.credential_configured = try container.decodeIfPresent(Bool.self, forKey: .credential_configured)
            self.source = try container.decodeIfPresent(String.self, forKey: .source) ?? "manual"
            self.source_id = try container.decodeIfPresent(String.self, forKey: .source_id)
            self.enabled = try container.decodeIfPresent(Bool.self, forKey: .enabled) ?? true
        }

        func encode(to encoder: Encoder) throws {
            var container = encoder.container(keyedBy: Keys.self)
            try container.encode(id, forKey: .id)
            try container.encode(display_name, forKey: .display_name)
            try container.encode(base_url, forKey: .base_url)
            try container.encode(protocols, forKey: .protocols)
            try container.encode(account_id, forKey: .account_id)
            try container.encodeIfPresent(credential_configured, forKey: .credential_configured)
            try container.encode(source, forKey: .source)
            try container.encode(source_id, forKey: .source_id)
            try container.encode(enabled, forKey: .enabled)
        }
    }

    struct Catalog: Codable, Equatable, Sendable {
        let observed_at_ms: Int64
        let source: String
        let models: [Model]
    }

    struct Model: Codable, Identifiable, Equatable, Sendable {
        let model_id: String
        let display_name: String
        let `protocol`: String
        let context_window: UInt64?
        let output_limit: UInt64?
        let modalities: [String]
        let reasoning_levels: [String]
        var summary_supported: Bool? = nil
        let execution_capabilities: AppleCoreJSONValue?
        var id: String { `protocol` + ":" + model_id }
    }

    init(revision: Int64, document: Document) {
        self.revision = revision
        self.document = document
    }

    private enum EnvelopeKeys: String, CodingKey {
        case revision
        case document
        case connection
        case catalog
        case capability_assessments
        case format_version
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: EnvelopeKeys.self)
        let revision = try container.decodeIfPresent(Int64.self, forKey: .revision) ?? 1
        if let document = try container.decodeIfPresent(Document.self, forKey: .document) {
            self.revision = revision
            self.document = document
            return
        }
        if let connection = try container.decodeIfPresent(Connection.self, forKey: .connection) {
            let formatVersion = try container.decodeIfPresent(Int.self, forKey: .format_version) ?? 1
            let catalog = try container.decodeIfPresent(Catalog.self, forKey: .catalog)
            let assessments = try container.decodeIfPresent([CapabilityAssessment].self, forKey: .capability_assessments)
            self.revision = revision
            self.document = Document(
                format_version: formatVersion,
                connection: connection,
                catalog: catalog,
                capability_assessments: assessments
            )
            return
        }
        let connection = try Connection(from: decoder)
        let catalog = try container.decodeIfPresent(Catalog.self, forKey: .catalog)
        self.revision = revision
        self.document = Document(
            format_version: 1,
            connection: connection,
            catalog: catalog,
            capability_assessments: nil
        )
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: EnvelopeKeys.self)
        try container.encode(revision, forKey: .revision)
        try container.encode(document, forKey: .document)
    }
}

nonisolated struct AppleModelAccountSnapshot: Codable, Identifiable, Equatable, Sendable {
    let revision: Int64
    let account: Account
    var id: String { account.id }

    struct Account: Codable, Equatable, Sendable {
        let id: String
        let display_name: String
        let source: String
        let credential_ref: String?
        let state: String
    }

    init(revision: Int64, account: Account) {
        self.revision = revision
        self.account = account
    }

    private enum EnvelopeKeys: String, CodingKey {
        case revision
        case account
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: EnvelopeKeys.self)
        let revision = try container.decodeIfPresent(Int64.self, forKey: .revision) ?? 1
        if let account = try container.decodeIfPresent(Account.self, forKey: .account) {
            self.revision = revision
            self.account = account
            return
        }
        self.revision = revision
        self.account = try Account(from: decoder)
    }

    func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: EnvelopeKeys.self)
        try container.encode(revision, forKey: .revision)
        try container.encode(account, forKey: .account)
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
    case invalidEndpoint
    case missingModelID
    var errorDescription: String? {
        if self == .missingModelID {
            return NSLocalizedString("model.setup.model_required", value: "Enter the model ID supplied by your service.", comment: "Missing model ID")
        }
        return NSLocalizedString("model.connections.invalid_endpoint", value: "Enter an HTTP or HTTPS API address without a username, password, query, or fragment.", comment: "Invalid API endpoint")
    }
}
#endif

// MARK: - Unified Model Connection Service

nonisolated final class AppleModelConnectionService: Sendable {
    #if os(macOS)
    let application: MacApplicationPort
    init(application: MacApplicationPort) {
        self.application = application
    }
    #elseif os(iOS)
    let application: IOSApplicationRuntime
    let credentials: IOSCloudCredentialOwner
    init(application: IOSApplicationRuntime, credentials: IOSCloudCredentialOwner = .shared) {
        self.application = application
        self.credentials = credentials
    }
    #endif

    fileprivate var now: AppleCoreJSONValue {
        .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))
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
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(value))
    }

    private func listRecords<T: Decodable>(
        commandType: String,
        envelopeKey: String,
        isRecord: (AppleCoreJSONValue) -> Bool
    ) throws -> [T] {
        let value = try executeModelEnvelope(["type": .string(commandType)])
        let decoder = JSONDecoder(), encoder = JSONEncoder()
        if case .array = value {
            return try decoder.decode([T].self, from: encoder.encode(value))
        }
        if case .object(let envelope) = value,
           case .array(let items) = envelope[envelopeKey] ?? envelope["items"] ?? .array([]) {
            return items.compactMap { item -> T? in
                guard isRecord(item), let data = try? encoder.encode(item) else { return nil }
                return try? decoder.decode(T.self, from: data)
            }
        }
        return try decoder.decode([T].self, from: encoder.encode(value))
    }

    func connections() throws -> [AppleModelConnectionSnapshot] {
        try listRecords(commandType: "list_connections", envelopeKey: "connections", isRecord: Self.isConnectionRecord)
    }

    func accounts() throws -> [AppleModelAccountSnapshot] {
        try listRecords(commandType: "list_accounts", envelopeKey: "accounts", isRecord: Self.isAccountRecord)
    }

    private static func isConnectionRecord(_ value: AppleCoreJSONValue) -> Bool {
        guard case .object(let dict) = value else { return false }
        if dict["document"] != nil || dict["connection"] != nil { return true }
        return dict["base_url"] != nil || dict["endpoint"] != nil || dict["protocols"] != nil
    }

    private static func isAccountRecord(_ value: AppleCoreJSONValue) -> Bool {
        guard case .object(let dict) = value else { return false }
        if dict["account"] != nil { return true }
        if dict["base_url"] != nil || dict["endpoint"] != nil || dict["protocols"] != nil || dict["document"] != nil {
            return false
        }
        return dict["state"] != nil || dict["credential_ref"] != nil || dict["account_id"] != nil
    }

    func enabledModels(connectionID: String) throws -> Set<String> {
        try enabledModelsByConnection()[connectionID] ?? []
    }

    func enabledModelsByConnection() throws -> [String: Set<String>] {
        var result: [String: Set<String>] = [:]
        for profile in try application.listModelProfiles() {
            guard profile.enabled, profile.deletedAtMs == nil,
                  let source = try JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any],
                  let connectionID = source["connectionID"] as? String,
                  let catalogKey = source["catalogKey"] as? String else { continue }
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
        let currentConnections = try connections()
        let currentAccounts = try accounts()
        let enabledMap = try enabledModelsByConnection()
        let normalizedEnabled = Dictionary(uniqueKeysWithValues: currentConnections.map {
            ($0.id, enabledMap[$0.id] ?? [])
        })
        return InventorySnapshot(
            connections: currentConnections,
            accounts: currentAccounts,
            enabledByConnection: normalizedEnabled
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
            reference,
            connectionID: connectionID,
            endpoint: endpoint,
            wireProtocol: wireProtocol
        )
        #elseif os(iOS)
        let secret = try credentials.resolveAccountSecret(
            reference,
            connectionID: connectionID,
            endpoint: endpoint,
            wireProtocol: wireProtocol
        )
        #endif
        return (reference, secret)
    }

    func disconnect(_ snapshot: AppleModelConnectionSnapshot) throws -> AppleModelConnectionSnapshot {
        try setConnectionEnabled(snapshot, enabled: false)
    }

    func reconnect(_ snapshot: AppleModelConnectionSnapshot) throws -> AppleModelConnectionSnapshot {
        try setConnectionEnabled(snapshot, enabled: true)
    }

    private func setConnectionEnabled(_ snapshot: AppleModelConnectionSnapshot, enabled: Bool) throws -> AppleModelConnectionSnapshot {
        var document = snapshot.document
        document.connection.enabled = enabled
        let input = try JSONDecoder().decode(AppleCoreJSONValue.self, from: JSONEncoder().encode(document.connection))
        let updated: AppleModelConnectionSnapshot = try command([
            "type": .string("save_connection"),
            "input": input,
            "expected_revision": .signedInteger(snapshot.revision),
            "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
        return updated
    }

    @discardableResult
    fileprivate func saveAccount(
        id: String,
        displayName: String,
        source: String,
        credentialRef: String?,
        state: String,
        expectedRevision: Int64?
    ) throws -> AppleModelAccountSnapshot {
        try command([
            "type": .string("save_account"),
            "input": .object([
                "id": .string(id),
                "display_name": .string(displayName),
                "source": .string(source),
                "credential_ref": credentialRef.map { .string($0) } ?? .null,
                "state": .string(state),
            ]),
            "expected_revision": expectedRevision.map { .signedInteger($0) } ?? .null,
            "updated_at_ms": now,
        ])
    }

    func enable(_ snapshot: AppleModelConnectionSnapshot, modelIDs: Set<String>) throws {
        let _: AppleCoreJSONValue = try command([
            "type": .string("configure_connection_models"),
            "connection_id": .string(snapshot.id),
            "expected_revision": .signedInteger(snapshot.revision),
            "enabled_model_ids": .array(modelIDs.sorted().map { .string($0) }),
            "selected_model_id": .null,
            "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
    }

    func discover(_ snapshot: AppleModelConnectionSnapshot) async throws -> AppleModelConnectionSnapshot {
        try Task.checkCancellation()
        let connection = snapshot.document.connection
        guard let wire = connection.protocols.first else {
            throw rejectedError("Invalid model discovery route")
        }
        do {
            #if os(macOS)
            let cred = try await Task.detached(priority: .userInitiated) { [self] in
                try self.credential(connectionID: connection.id, endpoint: connection.base_url, wireProtocol: wire)
            }.value
            #else
            let cred = try credential(connectionID: connection.id, endpoint: connection.base_url, wireProtocol: wire)
            #endif
            let models = try await AppleModelCatalogDiscovery.discover(
                endpoint: connection.base_url,
                wireProtocol: wire,
                secret: cred.secret
            )
            let entries: [AppleCoreJSONValue] = try models.map {
                try JSONDecoder().decode(AppleCoreJSONValue.self, from: $0.catalogData(wireProtocol: wire))
            }
            try Task.checkCancellation()
            #if os(macOS)
            let updated: AppleModelConnectionSnapshot = try await Task.detached(priority: .userInitiated) { [self] in
                try self.command([
                    "type": .string("refresh_connection_catalog"),
                    "connection_id": .string(connection.id),
                    "expected_revision": .signedInteger(snapshot.revision),
                    "models": .array(entries),
                    "observed_at_ms": self.now,
                ])
            }.value
            #else
            let updated: AppleModelConnectionSnapshot = try command([
                "type": .string("refresh_connection_catalog"),
                "connection_id": .string(connection.id),
                "expected_revision": .signedInteger(snapshot.revision),
                "models": .array(entries),
                "observed_at_ms": now,
            ])
            #endif
            notifyConfigurationDidChange()
            return updated
        } catch is CancellationError {
            throw CancellationError()
        } catch {
            #if os(macOS)
            let nsErr = error as NSError
            let host = URL(string: connection.base_url)?.host ?? "unknown"
            await Logger.shared.log(
                .error,
                "MacModelConnectionService",
                "Model catalog discovery failed",
                metadata: [
                    "connectionID": connection.id,
                    "host": host,
                    "protocol": wire,
                    "errorDomain": nsErr.domain,
                    "errorCode": String(nsErr.code),
                    "error": error.localizedDescription,
                ]
            )
            #endif
            throw error
        }
    }
}

// MARK: - macOS-Specific Connection Operations

#if os(macOS)
nonisolated extension AppleModelConnectionService {
    func makeImportBridge() throws -> MacModelImportBridge {
        try MacModelImportBridge(application: application)
    }

    func setCapabilityOverride(
        _ snapshot: AppleModelConnectionSnapshot,
        model: AppleModelConnectionSnapshot.Model,
        capabilities: AppleCoreJSONValue?
    ) throws -> AppleModelConnectionSnapshot {
        let updated: AppleModelConnectionSnapshot = try command([
            "type": .string("set_connection_capability_override"),
            "connection_id": .string(snapshot.id),
            "expected_revision": .signedInteger(snapshot.revision),
            "model_id": .string(model.model_id),
            "protocol": .string(model.protocol),
            "capabilities": capabilities ?? .null,
            "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
        return updated
    }

    func create(name: String, endpoint: String, wireProtocol: String, secret: String) throws -> AppleModelConnectionSnapshot {
        guard let url = URLComponents(string: endpoint), let scheme = url.scheme, ["https", "http"].contains(scheme),
              url.host != nil, url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw MacApplicationPortError.rejected("Enter a name and an HTTP(S) endpoint without credentials or query")
        }
        let id = UUID().uuidString.lowercased()
        var accountID: String?
        if !secret.isEmpty {
            let reference = try MacAppleChatConfigurationStore(applicationPort: application).storeAccountSecret(
                secret,
                connectionID: id,
                endpoint: endpoint,
                protocols: [wireProtocol]
            )
            let account = UUID().uuidString.lowercased()
            try saveAccount(id: account, displayName: name, source: "manual", credentialRef: reference, state: "ready", expectedRevision: nil)
            accountID = account
        }
        let created: AppleModelConnectionSnapshot = try command([
            "type": .string("save_connection"),
            "input": .object([
                "id": .string(id),
                "display_name": .string(name),
                "base_url": .string(endpoint),
                "protocols": .array([.string(wireProtocol)]),
                "account_id": accountID.map { .string($0) } ?? .null,
                "source": .string("manual"),
                "source_id": .null,
                "enabled": .bool(true),
            ]),
            "expected_revision": .null,
            "updated_at_ms": now,
        ])
        notifyConfigurationDidChange()
        return created
    }

    func update(
        _ snapshot: AppleModelConnectionSnapshot,
        name: String,
        endpoint: String,
        wireProtocol: String,
        secret: String? = nil,
        clearSecret: Bool = false
    ) throws -> AppleModelConnectionSnapshot {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedEndpoint = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URLComponents(string: trimmedEndpoint),
              let scheme = url.scheme?.lowercased(), ["https", "http"].contains(scheme),
              url.host != nil, url.user == nil, url.password == nil, url.query == nil, url.fragment == nil,
              !trimmedName.isEmpty else {
            throw MacApplicationPortError.rejected("Enter a name and an HTTP(S) endpoint without credentials or query")
        }
        let old = snapshot.document.connection
        let routeChanged = (trimmedEndpoint != old.base_url) || (old.protocols != [wireProtocol])
        let credentialStore = MacAppleChatConfigurationStore(applicationPort: application)
        var nextAccountID = old.account_id
        var oldRefToDelete: String?

        let existingAccount: AppleModelAccountSnapshot?
        if let accountID = old.account_id {
            existingAccount = try command(["type": .string("get_account"), "id": .string(accountID)])
        } else {
            existingAccount = nil
        }

        if clearSecret {
            if let oldRef = existingAccount?.account.credential_ref, !oldRef.isEmpty {
                oldRefToDelete = oldRef
            }
            if let existingAccount {
                try saveAccount(id: existingAccount.account.id, displayName: trimmedName, source: existingAccount.account.source, credentialRef: nil, state: "disconnected", expectedRevision: existingAccount.revision)
            }
            nextAccountID = nil
        } else if let newSecret = secret, !newSecret.isEmpty {
            let newReference = try credentialStore.storeAccountSecret(newSecret, connectionID: old.id, endpoint: trimmedEndpoint, protocols: [wireProtocol])
            if let existingAccount {
                if let oldRef = existingAccount.account.credential_ref, !oldRef.isEmpty, oldRef != newReference {
                    oldRefToDelete = oldRef
                }
                try saveAccount(id: existingAccount.account.id, displayName: trimmedName, source: existingAccount.account.source, credentialRef: newReference, state: "ready", expectedRevision: existingAccount.revision)
                nextAccountID = existingAccount.account.id
            } else {
                let accountID = UUID().uuidString.lowercased()
                try saveAccount(id: accountID, displayName: trimmedName, source: old.source, credentialRef: newReference, state: "ready", expectedRevision: nil)
                nextAccountID = accountID
            }
        } else if routeChanged, let existingAccount,
                  let oldRef = existingAccount.account.credential_ref, !oldRef.isEmpty,
                  let oldWire = old.protocols.first {
            let existingSecret = try credentialStore.resolveAccountSecret(oldRef, connectionID: old.id, endpoint: old.base_url, wireProtocol: oldWire)
            let reboundRef = try credentialStore.storeAccountSecret(existingSecret, connectionID: old.id, endpoint: trimmedEndpoint, protocols: [wireProtocol])
            oldRefToDelete = oldRef
            try saveAccount(id: existingAccount.account.id, displayName: trimmedName, source: existingAccount.account.source, credentialRef: reboundRef, state: "ready", expectedRevision: existingAccount.revision)
        } else if let existingAccount, trimmedName != existingAccount.account.display_name {
            try saveAccount(id: existingAccount.account.id, displayName: trimmedName, source: existingAccount.account.source, credentialRef: existingAccount.account.credential_ref, state: existingAccount.account.state, expectedRevision: existingAccount.revision)
        }

        var updatedConnection = old
        updatedConnection.display_name = trimmedName
        updatedConnection.base_url = trimmedEndpoint
        updatedConnection.protocols = [wireProtocol]
        updatedConnection.account_id = nextAccountID
        let input = try JSONDecoder().decode(AppleCoreJSONValue.self, from: JSONEncoder().encode(updatedConnection))
        let updated: AppleModelConnectionSnapshot = try command([
            "type": .string("save_connection"),
            "input": input,
            "clear_catalog": .bool(routeChanged),
            "expected_revision": .signedInteger(snapshot.revision),
            "updated_at_ms": now,
        ])
        if let oldRefToDelete {
            credentialStore.deleteAccountSecret(oldRefToDelete)
        }
        if routeChanged {
            try enable(updated, modelIDs: [])
        }
        notifyConfigurationDidChange()
        return updated
    }

    func delete(_ snapshot: AppleModelConnectionSnapshot, deleteAccount: Bool = true) throws {
        struct DeleteResult: Decodable {
            let ok: Bool?
            let deleted: Bool?
            let deleted_account_id: String?
        }
        let credentialStore = MacAppleChatConfigurationStore(applicationPort: application)
        var credentialRefToDelete: String?
        if deleteAccount, let accountID = snapshot.document.connection.account_id {
            if let acct: AppleModelAccountSnapshot = try? command(["type": .string("get_account"), "id": .string(accountID)]),
               let ref = acct.account.credential_ref, !ref.isEmpty {
                credentialRefToDelete = ref
            }
        }
        let result: DeleteResult = try command([
            "type": .string("delete_connection"),
            "id": .string(snapshot.id),
            "delete_account": .bool(deleteAccount),
            "deleted_at_ms": now,
        ])
        if result.deleted_account_id != nil, let ref = credentialRefToDelete {
            credentialStore.deleteAccountSecret(ref)
        }
        notifyConfigurationDidChange()
    }

    func clearAllConnectionsAndAccounts() async throws {
        let credentialStore = MacAppleChatConfigurationStore(applicationPort: application)
        let currentConnections = try connections()
        for connection in currentConnections {
            try enable(connection, modelIDs: [])
            let latest: AppleModelConnectionSnapshot? = try command([
                "type": .string("get_connection"),
                "id": .string(connection.id),
            ])
            if let latest, latest.document.connection.enabled {
                _ = try disconnect(latest)
            }
        }
        let currentAccounts = try accounts()
        for account in currentAccounts {
            if account.account.source == "nola_chatgpt" {
                if let bridge = try? MacSiwcAccountBridge(application: application) {
                    defer { bridge.close() }
                    if let status = try? await bridge.manage("account_status", account: account, sessionRevision: nil),
                       let session = status.session, session.signed_in {
                        _ = try? await bridge.manage(
                            "sign_out",
                            account: status.account,
                            sessionRevision: session.session_revision,
                            acknowledgeSignOut: true
                        )
                    }
                }
                let latest: AppleModelAccountSnapshot? = try command([
                    "type": .string("get_account"),
                    "id": .string(account.id),
                ])
                if let latest,
                   latest.account.state != "disconnected" || latest.account.credential_ref != nil {
                    try saveAccount(id: latest.account.id, displayName: latest.account.display_name, source: latest.account.source, credentialRef: nil, state: "disconnected", expectedRevision: latest.revision)
                }
            } else {
                if let reference = account.account.credential_ref, !reference.isEmpty {
                    credentialStore.deleteAccountSecret(reference)
                }
                if account.account.state != "disconnected" || account.account.credential_ref != nil {
                    try saveAccount(id: account.account.id, displayName: account.account.display_name, source: account.account.source, credentialRef: nil, state: "disconnected", expectedRevision: account.revision)
                }
            }
        }
        notifyConfigurationDidChange()
    }
}
#endif

// MARK: - iOS-Specific Connection Operations

#if os(iOS)
nonisolated extension AppleModelConnectionService {
    func create(
        name: String,
        endpoint: String,
        wireProtocol: String,
        secret: String,
        modelID: String,
        discoveredModel: AppleModelCatalogDiscovery.Model? = nil
    ) throws -> AppleModelConnectionSnapshot {
        let endpoint = endpoint.trimmingCharacters(in: .whitespacesAndNewlines)
        let modelID = modelID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = URLComponents(string: endpoint), let scheme = url.scheme, ["https", "http"].contains(scheme),
              let host = url.host, !host.isEmpty, url.user == nil, url.password == nil, url.query == nil, url.fragment == nil else {
            throw IOSModelConnectionInputError.invalidEndpoint
        }
        guard !modelID.isEmpty else { throw IOSModelConnectionInputError.missingModelID }
        let displayName = name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "\(endpoint) · \(wireProtocol)" : name.trimmingCharacters(in: .whitespacesAndNewlines)
        let previous = try connections().first {
            $0.document.connection.source == "manual" &&
            $0.document.connection.display_name.caseInsensitiveCompare(displayName) == .orderedSame &&
            $0.document.connection.base_url == endpoint && $0.document.connection.protocols == [wireProtocol]
        }
        let id = previous?.id ?? UUID().uuidString.lowercased()
        var accountID = previous?.document.connection.account_id
        var account: AppleCoreJSONValue = .null
        let sameCredential: Bool
        if let previous, previous.document.connection.enabled {
            if secret.isEmpty {
                sameCredential = try credential(connectionID: previous.id, endpoint: endpoint, wireProtocol: wireProtocol).secret == secret
            } else {
                sameCredential = (try? credential(connectionID: previous.id, endpoint: endpoint, wireProtocol: wireProtocol).secret) == secret
            }
        } else {
            sameCredential = false
        }
        if !secret.isEmpty && !sameCredential {
            let reference = try credentials.storeAccountSecret(
                secret,
                connectionID: id,
                endpoint: endpoint,
                protocols: [wireProtocol]
            )
            let accountIdentity = UUID().uuidString.lowercased()
            accountID = accountIdentity
            account = .object([
                "id": .string(accountIdentity),
                "display_name": .string(displayName),
                "source": .string("manual"),
                "credential_ref": .string(reference),
                "state": .string("ready"),
            ])
        }
        var entries: [AppleCoreJSONValue] = try (previous?.document.catalog?.models ?? []).map {
            try JSONDecoder().decode(AppleCoreJSONValue.self, from: JSONEncoder().encode($0))
        }
        if let observed = discoveredModel, observed.id == modelID {
            let entry = try JSONDecoder().decode(AppleCoreJSONValue.self, from: observed.catalogData(wireProtocol: wireProtocol))
            if let index = previous?.document.catalog?.models.firstIndex(where: { $0.model_id == modelID && $0.protocol == wireProtocol }) {
                entries[index] = entry
            } else {
                entries.append(entry)
            }
        } else if !(previous?.document.catalog?.models ?? []).contains(where: { $0.model_id == modelID && $0.protocol == wireProtocol }) {
            let manual = AppleModelCatalogDiscovery.Model(id: modelID, displayName: modelID)
            entries.append(try JSONDecoder().decode(AppleCoreJSONValue.self, from: manual.catalogData(wireProtocol: wireProtocol)))
        }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let snapshot: AppleModelConnectionSnapshot = try command([
            "type": .string("import_connection"),
            "input": .object([
                "id": .string(id),
                "display_name": .string(displayName),
                "base_url": .string(endpoint),
                "protocols": .array([.string(wireProtocol)]),
                "account_id": accountID.map { .string($0) } ?? .null,
                "source": .string("manual"),
                "source_id": .null,
                "enabled": .bool(true),
            ]),
            "expected_revision": previous.map { .signedInteger($0.revision) } ?? .null,
            "account": account,
            "expected_account_revision": .null,
            "models": .array(entries),
            "enable_models": .bool(true),
            "updated_at_ms": .signedInteger(nowMs),
        ])
        if case .object = account, let accountID {
            let existingAccount: AppleModelAccountSnapshot? = try? command(["type": .string("get_account"), "id": .string(accountID)])
            if existingAccount == nil {
                let _: AppleCoreJSONValue = try command([
                    "type": .string("save_account"),
                    "input": account,
                    "expected_revision": .null,
                    "updated_at_ms": .signedInteger(nowMs),
                ])
            }
        }
        let hasProfile = (try? application.listModelProfiles().contains(where: { profile in
            guard profile.enabled, profile.deletedAtMs == nil,
                  let source = try? JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any] else { return false }
            return source["connectionID"] as? String == snapshot.id
                && profile.modelName == modelID
                && source["wireProtocol"] as? String == wireProtocol
        })) ?? false
        if !hasProfile {
            var sourceObject: [String: Any] = [
                "baseURL": endpoint,
                "wireProtocol": wireProtocol,
                "connectionID": snapshot.id,
                "catalogKey": "\(wireProtocol):\(modelID)",
                "capabilities": ["chat"],
            ]
            if let discovered = discoveredModel, discovered.id == modelID,
               let catalogBytes = try? discovered.catalogData(wireProtocol: wireProtocol),
               let catalogObj = try? JSONSerialization.jsonObject(with: catalogBytes) as? [String: Any],
               let caps = catalogObj["execution_capabilities"], !(caps is NSNull) {
                sourceObject["executionCapabilities"] = caps
            }
            let sourceData = try JSONSerialization.data(withJSONObject: sourceObject, options: [.sortedKeys])
            let sourceJSON = String(decoding: sourceData, as: UTF8.self)
            let defaultParams = (try? JSONEncoder().encode(ModelParameters.defaults(isLocal: false)))
                .map { String(decoding: $0, as: UTF8.self) } ?? "{}"
            let providerName = wireProtocol == "anthropic"
                ? "anthropic"
                : (wireProtocol == "gemini" ? "gemini" : "openai")
            let profileDisplayName = (discoveredModel?.id == modelID ? discoveredModel?.displayName : nil) ?? modelID
            let profileID = "conn:\(snapshot.id):\(wireProtocol):\(modelID)"
            try application.upsertModelProfile(IOSCanonicalModelProfile(
                id: profileID,
                displayName: profileDisplayName,
                provider: providerName,
                modelName: modelID,
                runtime: "remote",
                sourceJSON: sourceJSON,
                parametersJSON: defaultParams,
                selected: false,
                enabled: true,
                revision: 1,
                createdAtMs: nowMs,
                updatedAtMs: nowMs,
                deletedAtMs: nil
            ))
        }
        return snapshot
    }

    func availableModels(for model: ModelInfo) async throws -> [AppleModelCatalogDiscovery.Model] {
        guard let stored = try application.modelProfile(id: model.id), stored.enabled, stored.deletedAtMs == nil,
              let current = ModelSelectionManager.modelInfo(from: stored),
              let endpoint = current.baseURL, endpoint == model.baseURL,
              let wire = current.wireProtocol, wire == model.wireProtocol,
              let source = try JSONSerialization.jsonObject(with: Data(stored.sourceJSON.utf8)) as? [String: Any],
              source["sourceKind"] as? String != "nola_chatgpt" else {
            throw IOSCloudCredentialError.invalidReference
        }
        let secret: String
        if let id = source["connectionID"] as? String {
            secret = try credential(connectionID: id, endpoint: endpoint, wireProtocol: wire.rawValue).secret
        } else {
            secret = try credentials.resolve(model: current) ?? ""
        }
        return try await AppleModelCatalogDiscovery.discover(endpoint: endpoint, wireProtocol: wire.rawValue, secret: secret)
    }

    func configureProtocol(for model: ModelInfo, wireProtocol: ModelWireProtocol, choice: AppleModelCatalogDiscovery.Model? = nil) throws -> ModelInfo {
        guard !model.isLocal, !model.isWebBackend,
              wireProtocol == .responses || wireProtocol == .chatCompletions || wireProtocol == .anthropic || wireProtocol == .gemini,
              let stored = try application.modelProfile(id: model.id), stored.enabled, stored.deletedAtMs == nil,
              let current = ModelSelectionManager.modelInfo(from: stored),
              current.baseURL == model.baseURL, current.wireProtocol == model.wireProtocol,
              current.effectiveUpstreamModelId == model.effectiveUpstreamModelId,
              let endpoint = current.baseURL, let originalWire = current.wireProtocol,
              originalWire == .responses || originalWire == .chatCompletions || originalWire == .anthropic || originalWire == .gemini,
              let source = try JSONSerialization.jsonObject(with: Data(stored.sourceJSON.utf8)) as? [String: Any],
              source["sourceKind"] as? String != "nola_chatgpt" else {
            throw IOSCloudCredentialError.invalidReference
        }
        let requestedID = choice?.id ?? current.effectiveUpstreamModelId
        if originalWire == wireProtocol && requestedID == current.effectiveUpstreamModelId { return current }
        var name = ""
        let secret: String
        if let connectionID = source["connectionID"] as? String {
            secret = try credential(connectionID: connectionID, endpoint: endpoint, wireProtocol: originalWire.rawValue).secret
            if originalWire == wireProtocol {
                guard let saved = try connections().first(where: { $0.id == connectionID }),
                      saved.document.connection.source == "manual",
                      saved.document.connection.base_url == endpoint,
                      saved.document.connection.protocols == [originalWire.rawValue] else {
                    throw IOSCloudCredentialError.invalidReference
                }
                name = saved.document.connection.display_name
            }
        } else {
            secret = try credentials.resolve(model: current) ?? ""
        }
        let connection = try create(
            name: name,
            endpoint: endpoint,
            wireProtocol: wireProtocol.rawValue,
            secret: secret,
            modelID: requestedID,
            discoveredModel: choice
        )
        guard let profile = try application.listModelProfiles().first(where: { candidate in
            guard candidate.enabled, candidate.deletedAtMs == nil,
                  candidate.modelName == requestedID,
                  let source = try? JSONSerialization.jsonObject(with: Data(candidate.sourceJSON.utf8)) as? [String: Any] else { return false }
            return source["connectionID"] as? String == connection.id && source["wireProtocol"] as? String == wireProtocol.rawValue
        }), let configured = ModelSelectionManager.modelInfo(from: profile) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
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

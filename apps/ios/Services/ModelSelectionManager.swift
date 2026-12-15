// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ModelSelectionManager logic in the iOS service layer.
// - Interfaces:
//   - ModelInfo
//   - ModelSelectionManager
// - APIs:
//   - none
//
//
//  ModelSelectionManager.swift
//  Nola
//
//  Model selection and persistence management.
//

import Foundation

nonisolated enum RemoteModelEndpointURL {
    static func isValid(_ value: String) -> Bool {
        if let coreValid = appleCoreValidateRemoteEndpointURL(value) {
            return coreValid
        }
        guard let components = URLComponents(string: value.trimmingCharacters(in: .whitespacesAndNewlines)),
              let scheme = components.scheme?.lowercased(),
              ["http", "https"].contains(scheme),
              let host = components.host, !host.isEmpty,
              components.user == nil,
              components.password == nil,
              components.fragment == nil else { return false }
        return true
    }
}

nonisolated public struct ModelInfo: Codable, Identifiable, Hashable {
    public let id: String
    public let name: String
    public let source: String
    public let isLocal: Bool
    public let baseURL: String?
    public let apiKey: String?
    public let tlsCertificateSHA256: String?
    public let upstreamModelId: String?
    public let wireProtocol: ModelWireProtocol?
    public let executionCapabilities: ModelExecutionCapabilities?
    public let cloudCredential: IOSCloudCredentialBinding?

    public var isChatGPTPlan: Bool {
        id.hasPrefix("chatgpt-plan:") || (baseURL?.hasPrefix("chatgpt-plan:") == true)
    }

    public init(
        id: String,
        name: String,
        source: String,
        isLocal: Bool,
        baseURL: String? = nil,
        apiKey: String? = nil,
        upstreamModelId: String? = nil,
        wireProtocol: ModelWireProtocol? = nil,
        tlsCertificateSHA256: String? = nil,
        executionCapabilities: ModelExecutionCapabilities? = nil,
        cloudCredential: IOSCloudCredentialBinding? = nil
    ) {
        self.id = id
        self.name = name
        self.source = source
        self.isLocal = isLocal
        self.baseURL = baseURL
        self.apiKey = apiKey
        self.tlsCertificateSHA256 = tlsCertificateSHA256
        self.upstreamModelId = upstreamModelId
        self.wireProtocol = wireProtocol
        self.executionCapabilities = executionCapabilities
        self.cloudCredential = cloudCredential
    }

    public var effectiveUpstreamModelId: String {
        if let s = upstreamModelId?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty {
            return s
        }
        return id
    }

    public var resolvedAPIKey: String? {
        isWebBackend ? pairedHostConnection?.token : apiKey
    }

    var pairedHostConnection: (baseURL: URL, token: String, hostID: String)? {
        guard isWebBackend, let baseURL, let url = URL(string: baseURL),
              MobileHostTransportPolicy.allows(url),
              let hostID = ModelSelectionManager.pairedWebHostIdentity(for: url),
              let token = ModelSelectionManager.webHostToken(for: baseURL), !token.isEmpty else { return nil }
        return (url, token, hostID)
    }

    public var redactedForPersistence: ModelInfo {
        guard !isLocal, apiKey != nil else { return self }
        return ModelInfo(
            id: id,
            name: name,
            source: source,
            isLocal: isLocal,
            baseURL: baseURL,
            apiKey: nil,
            upstreamModelId: upstreamModelId,
            wireProtocol: wireProtocol,
            tlsCertificateSHA256: tlsCertificateSHA256,
            executionCapabilities: executionCapabilities,
            cloudCredential: cloudCredential
        )
    }

    func withCloudCredential(_ binding: IOSCloudCredentialBinding?, apiKey: String?) -> ModelInfo {
        ModelInfo(id: id, name: name, source: source, isLocal: isLocal, baseURL: baseURL,
            apiKey: apiKey, upstreamModelId: upstreamModelId, wireProtocol: wireProtocol,
            tlsCertificateSHA256: tlsCertificateSHA256, executionCapabilities: executionCapabilities,
            cloudCredential: binding)
    }
}

nonisolated struct IOSResolvedCloudRunProfile {
    let model: ModelInfo
    let profileID: String
    let revision: Int64
    let parametersJSON: String
    var reasoningSummarySupported: Bool? = nil
    var reasoningSelection: AgentCoreJSONValue? = nil
    var reasoningTier: String = "balanced"
}

enum WebHostPairingFailure: Error {
    case unsupportedPermissionProtocol
    case identityChanged
    case secureStorageFailed
    case identityStorageFailed
    case rollbackFailed
}

public final class ModelSelectionManager {
    nonisolated public static let webBackendIdPrefix = "web-backend:"
    public static var webBackendSource: String {
        NSLocalizedString("chat.model.web_backend", value: "Web backend", comment: "Web host model source")
    }

    nonisolated struct WebHostKeychainBacking: Sendable {
        let save: @Sendable (String, String, Data) -> Bool
        let read: @Sendable (String, String) -> Data?
        let delete: @Sendable (String, String) -> Bool

        static let live = WebHostKeychainBacking(
            save: { KeychainService.save(service: $0, account: $1, value: $2) },
            read: { KeychainService.read(service: $0, account: $1) },
            delete: { KeychainService.delete(service: $0, account: $1) }
        )
    }

    nonisolated private static let pairedWebHostIdentityService = "com.nola.web-host.identity"
    nonisolated private static let webHostTokenService = "nola.web-host.token"
    nonisolated private static let sessionCredentialLock = NSLock()
    nonisolated(unsafe) private static var sessionWebHostTokens: [String: String] = [:]
    nonisolated(unsafe) private static var sessionWebHostIdentities: [String: String] = [:]
    nonisolated(unsafe) private static var keychainBacking: WebHostKeychainBacking = .live

    nonisolated private static var activeKeychain: WebHostKeychainBacking {
        sessionCredentialLock.lock()
        defer { sessionCredentialLock.unlock() }
        return keychainBacking
    }

    #if DEBUG
    nonisolated static func installKeychainBackingForTesting(_ backing: WebHostKeychainBacking) {
        sessionCredentialLock.lock()
        keychainBacking = backing
        sessionCredentialLock.unlock()
    }

    nonisolated static func resetKeychainBackingForTesting() {
        sessionCredentialLock.lock()
        keychainBacking = .live
        sessionCredentialLock.unlock()
    }
    #endif

    public static func webBackendModel(
        baseURL: String? = nil,
        token: String? = nil,
        pinnedCertificateSHA256: String? = nil
    ) -> ModelInfo {
        if let baseURL {
            resetHybridCapabilitiesIfHostChanged(baseURL)
        }
        let tokenStored = baseURL.flatMap { url in
            token.map { saveWebHostToken($0, for: url) }
        } ?? false
        return ModelInfo(
            id: "\(webBackendIdPrefix)local-host",
            name: NSLocalizedString("chat.model.web_backend", value: "Web backend", comment: "Web host model name"),
            source: webBackendSource,
            isLocal: false,
            baseURL: baseURL,
            apiKey: tokenStored ? nil : token,
            upstreamModelId: "web-host",
            tlsCertificateSHA256: pinnedCertificateSHA256
        )
    }

    nonisolated public static func getAvailableModels() -> [ModelInfo] {
        guard let store = IOSApplicationRuntime.shared else { return [] }
        do {
            return try availableModels(using: store)
        } catch {
            Logger.shared.log(.error, "ModelSelectionManager", "Failed to read canonical model catalog",
                              metadata: ["error": error.localizedDescription])
            return []
        }
    }

    nonisolated public static func getLastSelectedModel() -> ModelInfo? {
        guard let store = IOSApplicationRuntime.shared else { return nil }
        do {
            return try lastSelectedModel(using: store)
        } catch {
            Logger.shared.log(.error, "ModelSelectionManager", "Failed to read canonical model selection",
                              metadata: ["error": error.localizedDescription])
            return nil
        }
    }

    public static func resolvedCloudModelForRun(_ selected: ModelInfo) throws -> ModelInfo {
        try resolvedCloudProfileForRun(selected).model
    }

    static func resolvedCloudProfileForRun(_ selected: ModelInfo) throws -> IOSResolvedCloudRunProfile {
        try resolvedCloudProfileForRun(selected, parameters: nil)
    }

    static func resolvedCloudProfileForRun(_ selected: ModelInfo, parameters: ModelParameters?) throws -> IOSResolvedCloudRunProfile {
        guard let store = IOSApplicationRuntime.shared else { throw IOSCloudCredentialError.unavailable }
        return try resolvedCloudProfileForRun(selected, using: store, parameters: parameters)
    }

    static func resolvedCloudModelForRun(_ selected: ModelInfo, using store: IOSApplicationRuntime) throws -> ModelInfo {
        try resolvedCloudProfileForRun(selected, using: store).model
    }

    static func resolvedCloudProfileForRun(_ selected: ModelInfo, using store: IOSApplicationRuntime,
        credentials: IOSCloudCredentialOwner = .shared, parameters: ModelParameters? = nil) throws -> IOSResolvedCloudRunProfile {
        guard let profile = try store.modelProfile(id: selected.id),
              profile.enabled, profile.deletedAtMs == nil,
              profile.runtime == "remote",
              let current = modelInfo(from: profile),
              !current.isLocal, !current.isWebBackend,
              current.id == profile.id, current.source == profile.provider,
              current.effectiveUpstreamModelId == profile.modelName else {
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 3,
                          userInfo: [NSLocalizedDescriptionKey: "The selected cloud model profile is no longer available."])
        }
        // Core owns tier→wire selection and capability validation for all Hosts.
        var request: [String: AgentCoreJSONValue] = [:]
        if let parameters {
            request["max_output_tokens"] = .signedInteger(Int64(parameters.maxOutputTokens))
            let reasoningControl: String? = {
                guard let source = try? JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any],
                      let reasoning = source["reasoning"] as? [String: Any] else { return nil }
                return reasoning["control"] as? String
            }()
            if let preference = parameters.reasoningPreference {
                if preference == "automatic" {
                    request["reasoning_selection"] = .null
                } else if reasoningControl == "budget", let tokens = Int64(preference) {
                    request["reasoning_selection"] = .object(["kind": .string("budget"), "tokens": .signedInteger(tokens)])
                } else {
                    request["reasoning_selection"] = .object(["kind": .string("effort"), "value": .string(preference)])
                }
            } else if let tier = parameters.reasoningTier { request["reasoning_tier"] = .string(tier) }
        }
        let resolution = try store.executeAgentCommand(.object(["type":.string("resolve_remote_model_profile"),
            "profile_id":.string(profile.id),"expected_revision":.signedInteger(profile.revision),"request":.object(request)]))
        let runtime = resolution.objectFields?["resolved"]?.objectFields?["runtime"]?.objectFields
        let selection = runtime?["reasoning_selection"] ?? .null
        let key: String?
        var binding = current.cloudCredential
        do {
            if let source = try JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any],
               let connectionID = source["connectionID"] as? String {
                guard let endpoint = current.baseURL, let wire = current.wireProtocol else {
                    throw IOSCloudCredentialError.unavailable
                }
                let credential = try IOSModelConnectionService(application: store, credentials: credentials).credential(
                    connectionID: connectionID, endpoint: endpoint, wireProtocol: wire.rawValue)
                key = credential.secret
                // Only the validated connection can establish anonymous admission.
                // A profile's missing binding or a missing account secret cannot.
                if credential.reference.isEmpty { binding = .anonymous }
            } else {
                key = try credentials.resolve(model: current)
            }
        } catch {
            throw IOSCloudRunCredentialResolutionError(underlyingError: error)
        }
        let summary = resolution.objectFields?["resolved"]?.objectFields?["runtime"]?
            .objectFields?["model_capabilities"]?.objectFields?["reasoning_summary_supported"] ?? .null
        let summarySupported = try JSONDecoder().decode(Bool?.self, from: JSONEncoder().encode(summary))
        return IOSResolvedCloudRunProfile(model: current.withCloudCredential(binding, apiKey: key),
            profileID: profile.id, revision: profile.revision, parametersJSON: profile.parametersJSON,
            reasoningSummarySupported: summarySupported, reasoningSelection: selection == .null ? nil : selection,
            reasoningTier: runtime?["reasoning_tier"]?.stringScalar ?? "balanced")
    }

    nonisolated static func availableModels(using store: IOSApplicationRuntime) throws -> [ModelInfo] {
        let stored = try store.listModelProfiles().filter { $0.enabled && $0.deletedAtMs == nil }.compactMap(modelInfo(from:))
        // Catalog suggestions are not configured profiles. A query must not
        // turn them into durable models or choose one on the user's behalf.
        return stored
    }

    nonisolated static func lastSelectedModel(using store: IOSApplicationRuntime) throws -> ModelInfo? {
        guard let setting = try store.productSetting(key: "chat.default_model") else { return nil }
        try store.validateDefaultChatModel(valueJSON: setting.valueJSON)
        struct Configuration: Decodable {
            struct Selection: Decodable { let kind: String; let profile_id: String? }
            let selection: Selection
        }
        let selection = try JSONDecoder().decode(Configuration.self, from: Data(setting.valueJSON.utf8)).selection
        if selection.kind == "automatic" { return nil }
        guard let id = selection.profile_id, let profile = try store.modelProfile(id: id),
              profile.enabled, profile.deletedAtMs == nil, let model = modelInfo(from: profile) else {
            throw IOSApplicationRuntimeError.rejected("The selected default chat model is unavailable.")
        }
        return model
    }

    public static func saveSelectedModel(_ model: ModelInfo) {
        guard let store = IOSApplicationRuntime.shared else { return }
        let secured = persistWebHostTokens(in: [model])[0]
        do {
            try commitSelectedModel(secured, using: store)
        } catch {
            Logger.shared.log(
                .error,
                "ModelSelectionManager",
                "Failed to commit canonical model selection",
                metadata: ["modelId": secured.id, "error": error.localizedDescription]
            )
            return
        }
        if secured.isWebBackend, let baseURL = secured.baseURL {
            resetHybridCapabilitiesIfHostChanged(baseURL)
        }
    }

    public static func clearSelectedModel() {
        guard let store = IOSApplicationRuntime.shared else { return }
        _ = try? store.deleteProductSetting(key: "chat.default_model")
    }

    public static func clearAllWebHostCredentials() {
        _ = KeychainService.deleteAll(service: pairedWebHostIdentityService)
        _ = KeychainService.deleteAll(service: webHostTokenService)
        sessionCredentialLock.lock()
        sessionWebHostIdentities.removeAll()
        sessionWebHostTokens.removeAll()
        sessionCredentialLock.unlock()
    }

    static func commitSelectedModel(_ model: ModelInfo, using store: IOSApplicationRuntime) throws {
        let defaultSnapshot = try store.productSetting(key: "chat.default_model")
        let existing = try store.modelProfile(id: model.id)
        guard existing == nil || (existing?.enabled == true && existing?.deletedAtMs == nil) else {
            throw IOSApplicationRuntimeError.rejected("The selected default chat model is unavailable.")
        }
        let managedConnection = existing.flatMap { try? JSONSerialization.jsonObject(with: Data($0.sourceJSON.utf8)) as? [String: Any] }?["connectionID"] as? String
        if managedConnection != nil {
            _ = try resolvedCloudProfileForRun(model, using: store)
        } else if !model.isLocal, !model.isWebBackend, !model.isChatGPTPlan {
            _ = try publishCloudModel(model, existing: existing, selected: existing?.selected ?? false, using: store)
        } else {
            guard let expected = UInt64(exactly: existing?.revision ?? 0) else {
                throw IOSApplicationRuntimeError.rejected("Invalid model profile revision.")
            }
            _ = try store.upsertModelProfileCAS(canonicalProfile(for: model,
                selected: existing?.selected ?? false, existing: existing), expectedRevision: expected)
        }
        // Profile publication (including secure credentials) must succeed first.
        // Scope-local selected flags are not the global chat preference.
        let data = try JSONSerialization.data(withJSONObject: ["version": 1,
            "selection": ["kind": "profile", "profile_id": model.id]])
        _ = try store.putProductSettingChecked(key: "chat.default_model",
            valueJSON: String(decoding: data, as: UTF8.self), expectedRevision: defaultSnapshot?.revision,
            updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }

    public static func saveAddedModels(_ models: [ModelInfo]) {
        guard let store = IOSApplicationRuntime.shared else { return }
        for model in persistWebHostTokens(in: models) {
            if !model.isLocal, !model.isWebBackend, !model.isChatGPTPlan {
                do {
                    let existing = try store.modelProfile(id: model.id)
                    _ = try publishCloudModel(model, existing: existing, selected: existing?.selected ?? false, using: store)
                } catch { Logger.shared.log(.error, "ModelSelectionManager", "Cloud model publication failed", metadata: ["error": error.localizedDescription]) }
                continue
            }
            let existing = try? store.modelProfile(id: model.id)
            try? store.upsertModelProfile(canonicalProfile(
                for: model,
                selected: (existing ?? nil)?.selected ?? false,
                existing: existing ?? nil
            ))
        }
    }

    public static func loadAddedModels() -> [ModelInfo]? {
        let models = getAvailableModels()
        return models.isEmpty ? nil : models
    }

    public static func addModel(_ model: ModelInfo) {
        saveAddedModels([model])
    }

    public static func addConfiguredCloudModel(_ model: ModelInfo) throws {
        guard !model.isLocal, !model.isWebBackend,
              let store = IOSApplicationRuntime.shared else {
            throw NSError(domain: "Nola.ModelConfiguration", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "Cloud model storage is unavailable."])
        }
        let existing = try store.modelProfile(id: model.id)
        _ = try publishCloudModel(model, existing: existing, selected: existing?.selected ?? false, using: store)
    }

    @discardableResult
    static func publishCloudModel(_ model: ModelInfo, existing: IOSCanonicalModelProfile?, selected: Bool,
        using store: IOSApplicationRuntime, credentials: IOSCloudCredentialOwner = .shared) throws -> UInt64 {
        guard !model.isLocal, !model.isWebBackend,
              existing == nil || (existing?.id == model.id && existing?.deletedAtMs == nil &&
                existing?.runtime == "remote" && existing?.provider == model.source) else {
            throw IOSCloudCredentialError.invalidReference
        }
        func commit(_ secured: ModelInfo) throws -> UInt64 {
            guard let expected = UInt64(exactly: existing?.revision ?? 0) else {
                throw IOSCloudCredentialError.invalidReference
            }
            return try store.upsertModelProfileCAS(canonicalProfile(for: secured, selected: selected, existing: existing),
                expectedRevision: expected)
        }
        if model.apiKey == nil, model.cloudCredential != nil {
            _ = try credentials.resolve(model: model)
            return try commit(model.redactedForPersistence)
        }
        guard let secret = model.apiKey else { throw IOSCloudCredentialError.invalidReference }
        let (_, revision) = try credentials.publish(model: model, secret: secret) { binding in
            do {
                let revision = try commit(model.withCloudCredential(binding, apiKey: nil))
                guard let exact = Int64(exactly: revision) else { return .unconfirmed }
                return .committed(revision: exact)
            } catch IOSApplicationRuntimeError.revisionConflict { return .rejected }
              catch IOSApplicationRuntimeError.rejected { return .rejected }
        }
        return UInt64(revision)
    }

    /// Update only one configured cloud model; the Application keeps its
    /// parameter record and selected identity in the same profile mutation.
    public static func updateExecutionCapabilities(
        for model: ModelInfo,
        to capabilities: ModelExecutionCapabilities
    ) throws -> ModelInfo {
        guard let store = IOSApplicationRuntime.shared else {
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "The configured cloud model is no longer available."])
        }
        return try updateExecutionCapabilities(for: model, to: capabilities, using: store)
    }

    static func updateExecutionCapabilities(
        for model: ModelInfo,
        to capabilities: ModelExecutionCapabilities,
        using store: IOSApplicationRuntime
    ) throws -> ModelInfo {
        guard let existing = try store.modelProfile(id: model.id),
              existing.runtime == "remote", !model.isLocal, !model.isWebBackend,
              let current = modelInfo(from: existing) else {
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 1,
                          userInfo: [NSLocalizedDescriptionKey: "The configured cloud model is no longer available."])
        }
        guard !capabilities.samplingRequiresNoReasoning else {
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 2,
                          userInfo: [NSLocalizedDescriptionKey: "Direct Chat Completions cannot configure conditional sampling."])
        }
        let source = try JSONSerialization.jsonObject(with: Data(existing.sourceJSON.utf8)) as? [String: Any]
        if let connectionID = source?["connectionID"] as? String {
            let service = IOSModelConnectionService(application: store)
            guard let connection = try service.connections().first(where: { $0.id == connectionID }),
                  let wireProtocol = current.wireProtocol else { throw IOSCloudCredentialError.invalidReference }
            let value = try JSONDecoder().decode(AgentCoreJSONValue.self,
                from: JSONEncoder().encode(capabilities))
            let _: IOSModelConnectionSnapshot = try service.command([
                "type": .string("set_connection_capability_override"),
                "connection_id": .string(connectionID), "expected_revision": .signedInteger(connection.revision),
                "model_id": .string(current.effectiveUpstreamModelId), "protocol": .string(wireProtocol.rawValue),
                "capabilities": value, "updated_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)),
            ])
            guard let profile = try store.modelProfile(id: model.id),
                  let updated = modelInfo(from: profile) else { throw IOSApplicationRuntimeError.invalidResponse }
            return updated
        }
        let updated = ModelInfo(
            id: current.id, name: current.name, source: current.source, isLocal: false,
            baseURL: current.baseURL, apiKey: current.apiKey,
            upstreamModelId: current.upstreamModelId,
            wireProtocol: current.wireProtocol,
            tlsCertificateSHA256: current.tlsCertificateSHA256,
            executionCapabilities: capabilities,
            cloudCredential: current.cloudCredential
        )
        _ = try publishCloudModel(updated, existing: existing, selected: existing.selected, using: store)
        return updated
    }

    nonisolated public static func clearSessionCredentials() {
        sessionCredentialLock.lock()
        sessionWebHostTokens.removeAll()
        sessionWebHostIdentities.removeAll()
        sessionCredentialLock.unlock()
    }

    public static func removeModel(_ model: ModelInfo) {
        guard let store = IOSApplicationRuntime.shared else { return }
        _ = try? store.deleteModelProfile(id: model.id)
        if model.isWebBackend, let baseURL = model.baseURL, let url = URL(string: baseURL) {
            forgetWebHostIdentity(for: url)
        }
    }


    public static func hasAvailableModels() -> Bool {
        !getAvailableModels().isEmpty
    }

    public static func firstWebBackendModel() -> ModelInfo? {
        getAvailableModels().first { $0.isWebBackend }
    }

    nonisolated public static func pairedWebHostIdentity(for baseURL: URL) -> String? {
        let account = webHostIdentityKey(baseURL)
        sessionCredentialLock.lock()
        let sessionIdentity = sessionWebHostIdentities[account]
        sessionCredentialLock.unlock()
        if let sessionIdentity { return sessionIdentity }
        guard let data = activeKeychain.read(
            pairedWebHostIdentityService,
            account
        ) else { return nil }
        let identity = String(data: data, encoding: .utf8)?
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .nilIfEmpty
        if let identity {
            sessionCredentialLock.lock()
            sessionWebHostIdentities[account] = identity
            sessionCredentialLock.unlock()
        }
        return identity
    }

    public static func hasPairedWebHost(for model: ModelInfo) -> Bool {
        guard model.isWebBackend,
              let baseURLText = model.baseURL?.trimmingCharacters(in: .whitespacesAndNewlines),
              let baseURL = URL(string: baseURLText) else {
            return false
        }
        return pairedWebHostIdentity(for: baseURL) != nil
    }

    @discardableResult
    public static func trustWebHostIdentity(_ hostId: String, for baseURL: URL) -> Bool {
        let normalized = hostId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard (16...128).contains(normalized.count),
              normalized.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }) else {
            return false
        }
        let key = webHostIdentityKey(baseURL)
        if let existing = pairedWebHostIdentity(for: baseURL), !existing.isEmpty {
            return existing == normalized
        }
        let saved = activeKeychain.save(
            pairedWebHostIdentityService,
            key,
            Data(normalized.utf8)
        )
        if saved {
            sessionCredentialLock.lock()
            sessionWebHostIdentities[key] = normalized
            sessionCredentialLock.unlock()
        }
        return saved
    }

    static func saveVerifiedHostPairing(
        _ identity: String, token: String, for url: URL,
        storeToken: (String, String) -> Bool = ModelSelectionManager.saveWebHostToken(_:for:)
    ) throws {
        let existing = pairedWebHostIdentity(for: url)
        if let existing, existing != identity { throw WebHostPairingFailure.identityChanged }
        guard existing != nil || trustWebHostIdentity(identity, for: url) else {
            throw WebHostPairingFailure.identityStorageFailed
        }
        guard storeToken(token, url.absoluteString) else {
            // A refused credential write leaves the old token intact. Only
            // remove a pin created by this attempt; existing pins stay trusted.
            if existing == nil, !removeWebHostIdentity(for: url) { throw WebHostPairingFailure.rollbackFailed }
            throw WebHostPairingFailure.secureStorageFailed
        }
    }

    @discardableResult
    public static func forgetWebHostIdentity(for baseURL: URL) -> Bool {
        guard deleteWebHostToken(for: baseURL.absoluteString) else { return false }
        return removeWebHostIdentity(for: baseURL)
    }

    private static func removeWebHostIdentity(for baseURL: URL) -> Bool {
        let key = webHostIdentityKey(baseURL)
        guard activeKeychain.delete(pairedWebHostIdentityService, key) else { return false }
        sessionCredentialLock.lock()
        sessionWebHostIdentities.removeValue(forKey: key)
        sessionCredentialLock.unlock()
        return true
    }

    #if DEBUG
    @discardableResult
    public static func installEphemeralWebHostCredential(
        token: String,
        identity hostID: String,
        for baseURL: URL
    ) -> Bool {
        let normalizedToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedIdentity = hostID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalizedToken.isEmpty,
              (16...128).contains(normalizedIdentity.count),
              normalizedIdentity.allSatisfy({ $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }) else {
            return false
        }
        let account = webHostIdentityKey(baseURL)
        sessionCredentialLock.lock()
        sessionWebHostTokens[account] = normalizedToken
        sessionWebHostIdentities[account] = normalizedIdentity
        sessionCredentialLock.unlock()
        return true
    }
    #endif

    nonisolated private static func webHostIdentityKey(_ baseURL: URL) -> String {
        var value = baseURL.absoluteString
        if var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false) {
            let normalizedScheme = components.scheme?.lowercased()
            let normalizedHost = components.host?.lowercased()
            components.scheme = normalizedScheme
            components.host = normalizedHost
            value = components.url?.absoluteString ?? value
        }
        while value.last == "/" { value.removeLast() }
        return value
    }

    nonisolated public static func webHostToken(for baseURL: String) -> String? {
        let account = normalizedWebHostURL(baseURL)
        sessionCredentialLock.lock()
        let sessionToken = sessionWebHostTokens[account]
        sessionCredentialLock.unlock()
        if let sessionToken { return sessionToken }
        if let data = activeKeychain.read(webHostTokenService, account),
           let token = String(data: data, encoding: .utf8),
           !token.isEmpty {
            sessionCredentialLock.lock()
            sessionWebHostTokens[account] = token
            sessionCredentialLock.unlock()
            return token
        }
        return nil
    }

    @discardableResult
    nonisolated public static func saveWebHostToken(_ token: String, for baseURL: String) -> Bool {
        let token = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !token.isEmpty else { return false }
        let account = normalizedWebHostURL(baseURL)
        let saved = activeKeychain.save(
            webHostTokenService,
            account,
            Data(token.utf8)
        )
        if saved {
            sessionCredentialLock.lock()
            sessionWebHostTokens[account] = token
            sessionCredentialLock.unlock()
        }
        return saved
    }

    @discardableResult
    public static func deleteWebHostToken(for baseURL: String) -> Bool {
        if let url = URL(string: baseURL) { NolaTailcatTransport.unregister(baseURL: url) }
        let account = normalizedWebHostURL(baseURL)
        sessionCredentialLock.lock()
        sessionWebHostTokens.removeValue(forKey: account)
        sessionCredentialLock.unlock()
        return activeKeychain.delete(webHostTokenService, account)
    }

    nonisolated static func normalizedWebHostURL(_ raw: String) -> String {
        guard let url = URL(string: raw) else {
            return raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        }
        return webHostIdentityKey(url)
    }

    private static func resetHybridCapabilitiesIfHostChanged(_ baseURL: String) {
        do {
            try IOSHybridCapabilitySettings.bindHost(baseURL)
        } catch {
            Logger.shared.log(
                .error,
                "ModelSelectionManager",
                "Failed to bind canonical hybrid capability settings",
                metadata: ["error": error.localizedDescription]
            )
        }
    }

nonisolated static func modelInfo(from profile: IOSCanonicalModelProfile) -> ModelInfo? {
    guard profile.enabled, profile.deletedAtMs == nil,
          ["remote", "mlx", "agent-host"].contains(profile.runtime),
          let data = profile.sourceJSON.data(using: .utf8),
          let source = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
    func decode<T: Decodable>(_ key: String, as type: T.Type) -> T? {
        guard let value = source[key], let bytes = try? JSONSerialization.data(withJSONObject: value) else { return nil }
        return try? JSONDecoder().decode(type, from: bytes)
    }
    return ModelInfo(id: profile.id, name: profile.displayName, source: profile.provider,
        isLocal: profile.runtime == "mlx", baseURL: source["baseURL"] as? String,
        upstreamModelId: profile.modelName,
        wireProtocol: (source["wireProtocol"] as? String).flatMap(ModelWireProtocol.init(rawValue:)),
        tlsCertificateSHA256: source["tlsCertificateSHA256"] as? String,
        executionCapabilities: decode("executionCapabilities", as: ModelExecutionCapabilities.self),
        cloudCredential: decode("cloudCredential", as: IOSCloudCredentialBinding.self))
}

private static func canonicalProfile(
    for model: ModelInfo,
    selected: Bool,
    existing: IOSCanonicalModelProfile?
) -> IOSCanonicalModelProfile {
    let now = Int64(Date().timeIntervalSince1970 * 1_000)
    let sourceData = try? JSONEncoder().encode(model.redactedForPersistence)
    var source = existing.flatMap { $0.sourceJSON.data(using: .utf8) }
        .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
    for key in ["id", "name", "source", "isLocal", "baseURL", "apiKey", "tlsCertificateSHA256",
                "upstreamModelId", "wireProtocol", "executionCapabilities", "cloudCredential"] {
        source.removeValue(forKey: key)
    }
    if let sourceData, let fields = try? JSONSerialization.jsonObject(with: sourceData) as? [String: Any] {
        source.merge(fields) { _, new in new }
    }
    // This publication API explicitly creates a chat profile. Record that
    // declaration for Core admission; never infer tools, vision or reasoning.
    // Preserve an existing explicit capability set, including a chat denial.
    if !model.isLocal, !model.isWebBackend, source["capabilities"] == nil {
        source["capabilities"] = ["chat"]
    }
    let sourceJSON = (try? JSONSerialization.data(withJSONObject: source, options: [.sortedKeys]))
        .flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    let parameterData = try? JSONEncoder().encode(ModelParameters.defaults(isLocal: model.isLocal))
    let defaultParameters = parameterData.flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    return IOSCanonicalModelProfile(
        id: model.id,
        displayName: model.name,
        provider: model.source,
        modelName: model.effectiveUpstreamModelId,
        runtime: model.isLocal ? "mlx" : (model.isWebBackend ? "agent-host" : "remote"),
        sourceJSON: sourceJSON,
        parametersJSON: existing?.parametersJSON ?? defaultParameters,
        selected: selected,
        enabled: existing?.enabled ?? true,
        revision: existing?.revision ?? 0,
        createdAtMs: existing?.createdAtMs ?? now,
        updatedAtMs: now,
        deletedAtMs: existing?.deletedAtMs
    )
}

    private static func persistWebHostTokens(in models: [ModelInfo]) -> [ModelInfo] {
        models.map { model in
            guard model.isWebBackend else { return model }
            if model.isWebBackend,
               let baseURL = model.baseURL,
               let token = model.apiKey,
               !saveWebHostToken(token, for: baseURL) {
                Logger.shared.log(
                    .error,
                    "security",
                    "Web Host token could not be saved to Keychain",
                    metadata: ["modelId": model.id]
                )
                return model
            }
            return model.redactedForPersistence
        }
    }

}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }
}

nonisolated public extension ModelInfo {
    var isWebBackend: Bool {
        id.hasPrefix(ModelSelectionManager.webBackendIdPrefix)
    }
}

/// Marks credential admission separately from profile validation without logging secret-bearing errors.
nonisolated struct IOSCloudRunCredentialResolutionError: Error {
    let underlyingError: Error
}

/// Persisted metadata for a paired Nola Host in the iOS Multi-Host Roster.
/// Credentials (access tokens and pinned Host identities) remain in per-host Keychain entries
/// managed by `ModelSelectionManager`.
nonisolated public struct IOSPairedHostProfile: Codable, Identifiable, Equatable, Sendable {
    public let id: String
    public let hostID: String
    public var displayName: String
    public var baseURLString: String
    public var tlsCertificateSHA256: String?
    public var lastConnectedAt: Date
    public var lastWorkspaceRoot: String?
    public var lastModelNames: [String]
    public var lastLatencyMs: Int?
    public var isReachable: Bool?
    public var lastTransport: String?

    public init(
        id: String = UUID().uuidString,
        hostID: String,
        displayName: String,
        baseURLString: String,
        tlsCertificateSHA256: String? = nil,
        lastConnectedAt: Date = Date(),
        lastWorkspaceRoot: String? = nil,
        lastModelNames: [String] = [],
        lastLatencyMs: Int? = nil,
        isReachable: Bool? = nil,
        lastTransport: String? = nil
    ) {
        self.id = id
        self.hostID = hostID
        self.displayName = displayName
        self.baseURLString = baseURLString
        self.tlsCertificateSHA256 = tlsCertificateSHA256
        self.lastConnectedAt = lastConnectedAt
        self.lastWorkspaceRoot = lastWorkspaceRoot
        self.lastModelNames = lastModelNames
        self.lastLatencyMs = lastLatencyMs
        self.isReachable = isReachable
        self.lastTransport = lastTransport
    }

    public var baseURL: URL? {
        URL(string: baseURLString)
    }
}

/// Multi-Host Roster store backed by `UserDefaults` + per-host Keychain tokens.
/// Pairing a new Host appends to the roster instead of overwriting previous Hosts,
/// and any existing single paired Host is migrated smoothly on first read.
public final class IOSPairedHostRoster {
    nonisolated private static let profilesKey = "com.nola.ios.paired_host_roster.profiles.v1"
    nonisolated private static let activeHostIDKey = "com.nola.ios.paired_host_roster.active_id.v1"
    nonisolated private static let migratedKey = "com.nola.ios.paired_host_roster.migrated.v1"
    nonisolated private static let lock = NSLock()

    nonisolated private static func normalizedURL(_ raw: String) -> String {
        ModelSelectionManager.normalizedWebHostURL(raw)
    }

    nonisolated private static func defaultDisplayName(for baseURLString: String) -> String {
        if let url = URL(string: baseURLString), let host = url.host, !host.isEmpty {
            if let port = url.port {
                return "\(host):\(port)"
            }
            return host
        }
        return baseURLString
    }

    nonisolated private static func readProfilesLocked(from userDefaults: UserDefaults) -> [IOSPairedHostProfile] {
        guard let data = userDefaults.data(forKey: profilesKey),
              let decoded = try? JSONDecoder().decode([IOSPairedHostProfile].self, from: data) else {
            return []
        }
        return decoded
    }

    nonisolated private static func writeProfilesLocked(_ profiles: [IOSPairedHostProfile], to userDefaults: UserDefaults) {
        if let data = try? JSONEncoder().encode(profiles) {
            userDefaults.set(data, forKey: profilesKey)
        }
    }

    nonisolated private static func migrateLegacySingleHostLocked(userDefaults: UserDefaults) {
        guard !userDefaults.bool(forKey: migratedKey) else { return }
        userDefaults.set(true, forKey: migratedKey)
        var existing = readProfilesLocked(from: userDefaults)
        guard existing.isEmpty else { return }
        if let legacyModel = ModelSelectionManager.getAvailableModels().first(where: { $0.isWebBackend }),
           let connection = legacyModel.pairedHostConnection {
            let profile = IOSPairedHostProfile(
                id: connection.hostID,
                hostID: connection.hostID,
                displayName: defaultDisplayName(for: connection.baseURL.absoluteString),
                baseURLString: connection.baseURL.absoluteString,
                tlsCertificateSHA256: legacyModel.tlsCertificateSHA256,
                lastConnectedAt: Date(),
                lastWorkspaceRoot: nil,
                lastModelNames: []
            )
            existing.append(profile)
            writeProfilesLocked(existing, to: userDefaults)
            userDefaults.set(profile.id, forKey: activeHostIDKey)
        }
    }

    nonisolated static func clearAll(userDefaults: UserDefaults = .standard) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        userDefaults.removeObject(forKey: profilesKey)
        userDefaults.removeObject(forKey: activeHostIDKey)
        // Never repopulate a cleared roster from a stale model during teardown.
        userDefaults.set(true, forKey: migratedKey)
        return userDefaults.object(forKey: profilesKey) == nil
            && userDefaults.object(forKey: activeHostIDKey) == nil
            && userDefaults.bool(forKey: migratedKey)
    }

    nonisolated public static func loadProfiles(userDefaults: UserDefaults = .standard) -> [IOSPairedHostProfile] {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        let profiles = readProfilesLocked(from: userDefaults)
        let activeID = userDefaults.string(forKey: activeHostIDKey)
        return profiles.sorted { lhs, rhs in
            if lhs.id == activeID && rhs.id != activeID { return true }
            if rhs.id == activeID && lhs.id != activeID { return false }
            return lhs.lastConnectedAt > rhs.lastConnectedAt
        }
    }

    nonisolated public static func activeHostID(userDefaults: UserDefaults = .standard) -> String? {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        return userDefaults.string(forKey: activeHostIDKey)
    }

    nonisolated public static func activeProfile(userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        let profiles = readProfilesLocked(from: userDefaults)
        if let activeID = userDefaults.string(forKey: activeHostIDKey),
           let match = profiles.first(where: { $0.id == activeID }) {
            return match
        }
        return profiles.first
    }

    nonisolated public static func profile(forBaseURL baseURL: String, userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        let target = normalizedURL(baseURL)
        return loadProfiles(userDefaults: userDefaults).first {
            normalizedURL($0.baseURLString) == target
        }
    }

    @discardableResult
    nonisolated public static func upsertHost(
        hostID: String,
        displayName: String? = nil,
        baseURLString: String,
        tlsCertificateSHA256: String? = nil,
        lastWorkspaceRoot: String? = nil,
        lastModelNames: [String]? = nil,
        makeActive: Bool = true,
        userDefaults: UserDefaults = .standard
    ) -> IOSPairedHostProfile {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        var profiles = readProfilesLocked(from: userDefaults)
        let normalizedTarget = normalizedURL(baseURLString)
        let trimmedName = displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let now = Date()

        let result: IOSPairedHostProfile
        if let index = profiles.firstIndex(where: { $0.hostID == hostID || normalizedURL($0.baseURLString) == normalizedTarget }) {
            var updated = profiles[index]
            updated.baseURLString = baseURLString
            if let tlsCertificateSHA256 {
                updated.tlsCertificateSHA256 = tlsCertificateSHA256
            }
            if let trimmedName, !trimmedName.isEmpty,
               (updated.displayName.isEmpty || updated.displayName == defaultDisplayName(for: updated.baseURLString)) {
                updated.displayName = trimmedName
            }
            if let lastWorkspaceRoot, !lastWorkspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                updated.lastWorkspaceRoot = lastWorkspaceRoot
            }
            if let lastModelNames, !lastModelNames.isEmpty {
                updated.lastModelNames = lastModelNames
            }
            updated.lastConnectedAt = now
            profiles[index] = updated
            result = updated
        } else {
            let resolvedName = (trimmedName?.isEmpty == false)
                ? trimmedName!
                : defaultDisplayName(for: baseURLString)
            let created = IOSPairedHostProfile(
                id: hostID,
                hostID: hostID,
                displayName: resolvedName,
                baseURLString: baseURLString,
                tlsCertificateSHA256: tlsCertificateSHA256,
                lastConnectedAt: now,
                lastWorkspaceRoot: lastWorkspaceRoot,
                lastModelNames: lastModelNames ?? []
            )
            profiles.append(created)
            result = created
        }

        writeProfilesLocked(profiles, to: userDefaults)
        if makeActive || userDefaults.string(forKey: activeHostIDKey) == nil {
            userDefaults.set(result.id, forKey: activeHostIDKey)
        }
        return result
    }

    @discardableResult
    nonisolated public static func setActiveHost(id: String, userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        var profiles = readProfilesLocked(from: userDefaults)
        guard let index = profiles.firstIndex(where: { $0.id == id }) else { return nil }
        profiles[index].lastConnectedAt = Date()
        let selected = profiles[index]
        writeProfilesLocked(profiles, to: userDefaults)
        userDefaults.set(selected.id, forKey: activeHostIDKey)
        return selected
    }

    nonisolated public static func renameHost(id: String, displayName: String, userDefaults: UserDefaults = .standard) {
        let trimmed = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        var profiles = readProfilesLocked(from: userDefaults)
        guard let index = profiles.firstIndex(where: { $0.id == id }) else { return }
        profiles[index].displayName = trimmed
        writeProfilesLocked(profiles, to: userDefaults)
    }

    nonisolated public static func updateMetadata(
        hostID: String,
        baseURLString: String,
        hostDisplayName: String? = nil,
        workspaceRoot: String? = nil,
        modelNames: [String]? = nil,
        latencyMs: Int? = nil,
        isReachable: Bool? = nil,
        transport: String? = nil,
        userDefaults: UserDefaults = .standard
    ) {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        var profiles = readProfilesLocked(from: userDefaults)
        let normalizedTarget = normalizedURL(baseURLString)
        guard let index = profiles.firstIndex(where: { $0.hostID == hostID || normalizedURL($0.baseURLString) == normalizedTarget }) else {
            return
        }
        var updated = profiles[index]
        if let hostDisplayName = hostDisplayName?.trimmingCharacters(in: .whitespacesAndNewlines),
           !hostDisplayName.isEmpty,
           (updated.displayName.isEmpty || updated.displayName == defaultDisplayName(for: updated.baseURLString)) {
            updated.displayName = hostDisplayName
        }
        if let workspaceRoot = workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines),
           !workspaceRoot.isEmpty {
            updated.lastWorkspaceRoot = workspaceRoot
        }
        if let modelNames, !modelNames.isEmpty {
            updated.lastModelNames = modelNames
        }
        if let latencyMs {
            updated.lastLatencyMs = latencyMs
        }
        if let isReachable {
            updated.isReachable = isReachable
            if isReachable {
                updated.lastConnectedAt = Date()
            } else {
                updated.lastLatencyMs = nil
            }
        }
        if let transport, !transport.isEmpty {
            updated.lastTransport = transport
        }
        profiles[index] = updated
        writeProfilesLocked(profiles, to: userDefaults)
    }

    nonisolated public static func updateProbeResult(
        id: String,
        latencyMs: Int?,
        isReachable: Bool,
        transport: String?,
        userDefaults: UserDefaults = .standard
    ) {
        lock.lock()
        defer { lock.unlock() }
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        var profiles = readProfilesLocked(from: userDefaults)
        guard let index = profiles.firstIndex(where: { $0.id == id }) else { return }
        var updated = profiles[index]
        updated.isReachable = isReachable
        updated.lastLatencyMs = isReachable ? latencyMs : nil
        if let transport, !transport.isEmpty {
            updated.lastTransport = transport
        }
        if isReachable {
            updated.lastConnectedAt = Date()
        }
        profiles[index] = updated
        writeProfilesLocked(profiles, to: userDefaults)
    }

    nonisolated public static func transportLabel(for url: URL) -> String {
        if case .tailcat = NolaTailcatTransport.currentTransportMode(for: url) {
            return "Tailcat"
        }
        if let host = url.host?.lowercased(), isLanHost(host) {
            return "LAN"
        }
        return "Direct"
    }

    nonisolated private static func isLanHost(_ rawHost: String) -> Bool {
        let host = rawHost.trimmingCharacters(in: CharacterSet(charactersIn: "[]")).lowercased()
        if host.hasSuffix(".local") || host == "localhost" || host == "::1" {
            return true
        }
        if host.hasPrefix("fe80:") || host.hasPrefix("fc") || host.hasPrefix("fd") {
            return true
        }
        let octets = host.split(separator: ".").compactMap { Int($0) }
        if octets.count == 4 {
            let a = octets[0], b = octets[1]
            if a == 10 || a == 127 { return true }
            if a == 192 && b == 168 { return true }
            if a == 172 && (16...31).contains(b) { return true }
            if a == 169 && b == 254 { return true }
        }
        return false
    }

    nonisolated public static func abbreviateWorkspacePath(_ rawPath: String) -> String {
        let trimmed = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return trimmed }
        for prefix in ["/Users/", "/home/"] {
            if trimmed.hasPrefix(prefix) {
                let remainder = trimmed.dropFirst(prefix.count)
                if let slashIndex = remainder.firstIndex(of: "/") {
                    let rest = remainder[slashIndex...]
                    return "~\(rest)"
                }
                return "~"
            }
        }
        return trimmed
    }

    @discardableResult
    public static func removeHost(
        id: String,
        forgetCredentials: Bool = true,
        userDefaults: UserDefaults = .standard
    ) -> IOSPairedHostProfile? {
        lock.lock()
        migrateLegacySingleHostLocked(userDefaults: userDefaults)
        var profiles = readProfilesLocked(from: userDefaults)
        guard let index = profiles.firstIndex(where: { $0.id == id }) else {
            lock.unlock()
            return nil
        }
        let removed = profiles.remove(at: index)
        writeProfilesLocked(profiles, to: userDefaults)
        if userDefaults.string(forKey: activeHostIDKey) == removed.id {
            if let next = profiles.sorted(by: { $0.lastConnectedAt > $1.lastConnectedAt }).first {
                userDefaults.set(next.id, forKey: activeHostIDKey)
            } else {
                userDefaults.removeObject(forKey: activeHostIDKey)
            }
        }
        lock.unlock()

        if forgetCredentials, let url = URL(string: removed.baseURLString) {
            _ = ModelSelectionManager.forgetWebHostIdentity(for: url)
            NolaTailcatTransport.unregister(baseURL: url)
            NolaTailcatTransport.unregisterTransient(origin: url)
        }
        return removed
    }

    public static func removeHost(forBaseURL baseURL: URL, forgetCredentials: Bool = false, userDefaults: UserDefaults = .standard) {
        if let match = profile(forBaseURL: baseURL.absoluteString, userDefaults: userDefaults) {
            _ = removeHost(id: match.id, forgetCredentials: forgetCredentials, userDefaults: userDefaults)
        }
    }

    nonisolated public static func token(for profile: IOSPairedHostProfile) -> String? {
        ModelSelectionManager.webHostToken(for: profile.baseURLString)
    }

    nonisolated public static func hasCredentials(for profile: IOSPairedHostProfile) -> Bool {
        guard let url = profile.baseURL,
              ModelSelectionManager.pairedWebHostIdentity(for: url) != nil,
              let token = ModelSelectionManager.webHostToken(for: profile.baseURLString),
              !token.isEmpty else {
            return false
        }
        return true
    }
}

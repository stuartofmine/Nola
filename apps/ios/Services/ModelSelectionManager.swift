// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated enum RemoteModelEndpointURL {
    static func isValid(_ value: String) -> Bool {
        if let coreValid = appleCoreValidateRemoteEndpointURL(value) { return coreValid }
        guard let components = URLComponents(string: value.trimmingCharacters(in: .whitespacesAndNewlines)),
              let scheme = components.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = components.host, !host.isEmpty,
              components.user == nil, components.password == nil, components.fragment == nil else { return false }
        return true
    }
}

nonisolated public struct ModelInfo: Codable, Identifiable, Hashable, Sendable {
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
        id: String, name: String, source: String, isLocal: Bool,
        baseURL: String? = nil, apiKey: String? = nil, upstreamModelId: String? = nil,
        wireProtocol: ModelWireProtocol? = nil, tlsCertificateSHA256: String? = nil,
        executionCapabilities: ModelExecutionCapabilities? = nil, cloudCredential: IOSCloudCredentialBinding? = nil
    ) {
        self.id = id; self.name = name; self.source = source; self.isLocal = isLocal
        self.baseURL = baseURL; self.apiKey = apiKey; self.tlsCertificateSHA256 = tlsCertificateSHA256
        self.upstreamModelId = upstreamModelId; self.wireProtocol = wireProtocol
        self.executionCapabilities = executionCapabilities; self.cloudCredential = cloudCredential
    }

    public var effectiveUpstreamModelId: String {
        if let s = upstreamModelId?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty { return s }
        return id
    }

    public var resolvedAPIKey: String? { isWebBackend ? pairedHostConnection?.token : apiKey }

    var pairedHostConnection: (baseURL: URL, token: String, hostID: String)? {
        guard isWebBackend, let baseURL, let url = URL(string: baseURL), MobileHostTransportPolicy.allows(url),
              let hostID = ModelSelectionManager.pairedWebHostIdentity(for: url),
              let token = ModelSelectionManager.webHostToken(for: baseURL), !token.isEmpty else { return nil }
        return (url, token, hostID)
    }

    public var redactedForPersistence: ModelInfo {
        guard !isLocal, apiKey != nil else { return self }
        return withCloudCredential(cloudCredential, apiKey: nil)
    }

    func withCloudCredential(_ binding: IOSCloudCredentialBinding?, apiKey: String?) -> ModelInfo {
        ModelInfo(id: id, name: name, source: source, isLocal: isLocal, baseURL: baseURL, apiKey: apiKey,
                  upstreamModelId: upstreamModelId, wireProtocol: wireProtocol, tlsCertificateSHA256: tlsCertificateSHA256,
                  executionCapabilities: executionCapabilities, cloudCredential: binding)
    }
}

nonisolated struct IOSChatGPTPlanModel: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String

    var modelInfo: ModelInfo? {
        let parts = id.split(separator: "/", omittingEmptySubsequences: false)
        guard parts.count == 2, parts[0].hasPrefix("chatgpt-plan:"), !parts[1].isEmpty else { return nil }
        return ModelInfo(id: id, name: name, source: "ChatGPT", isLocal: false, baseURL: String(parts[0]),
                         upstreamModelId: id, wireProtocol: .responses)
    }
}

/// Public execution facts only. The account token stays in the Core vault.
nonisolated struct IOSChatGPTPlanRoute: Sendable {
    let application: IOSApplicationRuntime
    let account: String
    let endpoint: String
    let wireProtocol: String
    let model: String
    let capabilities: ModelExecutionCapabilities

    init(selection: ModelInfo, resolved: AgentCoreJSONValue?, using application: IOSApplicationRuntime) throws {
        let fields = resolved?.objectFields
        guard let account = selection.baseURL, account.hasPrefix("chatgpt-plan:"),
              selection.wireProtocol == .responses, selection.cloudCredential == nil,
              selection.apiKey == nil, selection.effectiveUpstreamModelId == selection.id,
              let model = fields?["model"]?.stringScalar, selection.id == "\(account)/\(model)",
              let endpoint = fields?["endpoint"]?.stringScalar, URL(string: endpoint)?.scheme == "https",
              let wire = fields?["wire_protocol"]?.stringScalar, ["siwc_responses", "responses"].contains(wire),
              let capabilities = fields?["runtime"]?.objectFields?["model_capabilities"],
              let decoded = try? AppleJSONCodec.decoder.decode(ModelExecutionCapabilities.self,
                  from: AppleJSONCodec.encoder.encode(capabilities)) else { throw IOSChatGPTPlanError.unavailable }
        self.application = application
        self.account = account
        self.endpoint = endpoint
        self.wireProtocol = wire
        self.model = model
        self.capabilities = decoded
    }
}

nonisolated enum IOSChatGPTPlanError: LocalizedError, Equatable {
    case unavailable, expired, failed

    init(coreCode: String) {
        switch coreCode.split(separator: " ").last {
        case "chatgpt_plan_reauthorization_required", "invalid_token_response": self = .expired
        case "chatgpt_model_unavailable": self = .unavailable
        default: self = .failed
        }
    }

    var errorDescription: String? {
        switch self {
        case .unavailable: NSLocalizedString("model.chatgpt.unavailable", comment: "Saved ChatGPT model unavailable")
        case .expired: NSLocalizedString("model.chatgpt.expired", comment: "ChatGPT sign-in required")
        case .failed: NSLocalizedString("model.chatgpt.failed", comment: "ChatGPT account request failed")
        }
    }
}

nonisolated struct IOSResolvedCloudRunProfile {
    let application: IOSApplicationRuntime
    let model: ModelInfo
    let profileID: String
    let revision: Int64
    let parametersJSON: String
    var reasoningSummarySupported: Bool? = nil
    var reasoningSelection: AgentCoreJSONValue? = nil
    var reasoningTier: String = "balanced"
    var chatGPTPlan: IOSChatGPTPlanRoute? = nil
}

enum WebHostPairingFailure: Error {
    case unsupportedPermissionProtocol, identityChanged, secureStorageFailed, identityStorageFailed, rollbackFailed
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

    // An interrupted simulator scenario may have left a paired computer in
    // Preferences and Keychain. Use the same isolation boundary as its Core
    // database, including across relaunches within that scenario.
    nonisolated fileprivate static let pairingStorageSuffix: String = {
        #if DEBUG && targetEnvironment(simulator)
        let process = ProcessInfo.processInfo
        if process.arguments.contains("-ui-testing"),
           let run = process.environment["NOLA_UI_TEST_RUN_ID"], !run.isEmpty, run.utf8.count <= 100 {
            return ".uitest." + run
        }
        #endif
        return ""
    }()
    nonisolated static let pairedWebHostIdentityService = "com.nola.web-host.identity" + pairingStorageSuffix
    nonisolated static let webHostTokenService = "nola.web-host.token" + pairingStorageSuffix
    nonisolated private static let sessionCredentialLock = NSLock()
    nonisolated(unsafe) private static var sessionWebHostTokens: [String: String] = [:]
    nonisolated(unsafe) private static var sessionWebHostIdentities: [String: String] = [:]
    nonisolated(unsafe) private static var credentialRevision: UInt64 = 0
    nonisolated static let webHostCredentialsChanged = Notification.Name("nola.web-host.credentials.changed")

    /// A slow Keychain read must not refill the cache after unpairing or token rotation.
    nonisolated private static func updateCredentials(for account: String? = nil, _ update: () -> Void) {
        sessionCredentialLock.withLock {
            update()
            credentialRevision &+= 1
        }
        NotificationCenter.default.post(name: webHostCredentialsChanged, object: account)
    }

    nonisolated private static func cachedCredential(for account: String, identity: Bool) -> String? {
        let (cached, revision) = sessionCredentialLock.withLock {
            (identity ? sessionWebHostIdentities[account] : sessionWebHostTokens[account], credentialRevision)
        }
        if let cached { return cached }
        let service = identity ? pairedWebHostIdentityService : webHostTokenService
        guard let data = activeKeychain.read(service, account),
              let value = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines),
              !value.isEmpty else { return nil }
        return sessionCredentialLock.withLock {
            if revision == credentialRevision {
                if identity { sessionWebHostIdentities[account] = value }
                else { sessionWebHostTokens[account] = value }
            }
            return identity ? sessionWebHostIdentities[account] : sessionWebHostTokens[account]
        }
    }

    nonisolated(unsafe) private static var keychainBacking: WebHostKeychainBacking = .live

    nonisolated private static var activeKeychain: WebHostKeychainBacking {
        sessionCredentialLock.withLock { keychainBacking }
    }

    #if DEBUG
    nonisolated static func installKeychainBackingForTesting(_ backing: WebHostKeychainBacking) {
        sessionCredentialLock.withLock { keychainBacking = backing }
    }
    nonisolated static func resetKeychainBackingForTesting() {
        sessionCredentialLock.withLock { keychainBacking = .live }
    }
    #endif

    public static func webBackendModel(baseURL: String? = nil, token: String? = nil, pinnedCertificateSHA256: String? = nil) -> ModelInfo {
        if let baseURL { resetHybridCapabilitiesIfHostChanged(baseURL) }
        let tokenStored = baseURL.flatMap { url in token.map { saveWebHostToken($0, for: url) } } ?? false
        let hostDisplay = baseURL
            .flatMap { IOSPairedHostRoster.profile(forBaseURL: $0)?.computerName }
            .flatMap { let t = $0.trimmingCharacters(in: .whitespacesAndNewlines); return t.isEmpty ? nil : t }
            ?? NSLocalizedString("chat.model.web_backend", value: "Web backend", comment: "Web host model name")
        return ModelInfo(
            id: "\(webBackendIdPrefix)local-host",
            name: hostDisplay,
            source: webBackendSource, isLocal: false, baseURL: baseURL, apiKey: tokenStored ? nil : token,
            upstreamModelId: "web-host", tlsCertificateSHA256: pinnedCertificateSHA256
        )
    }

    nonisolated public static func getAvailableModels() -> [ModelInfo] {
        guard let store = IOSApplicationRuntime.shared else { return [] }
        do { return try availableModels(using: store) }
        catch {
            Logger.shared.log(.error, "ModelSelectionManager", "Failed to read canonical model catalog", metadata: ["error": error.localizedDescription])
            return []
        }
    }

    nonisolated public static func getLastSelectedModel() -> ModelInfo? {
        guard let store = IOSApplicationRuntime.shared else { return nil }
        do { return try lastSelectedModel(using: store) }
        catch {
            Logger.shared.log(.error, "ModelSelectionManager", "Failed to read canonical model selection", metadata: ["error": error.localizedDescription])
            return nil
        }
    }

    nonisolated public static func preferredNewChatModel(from catalog: [ModelInfo]? = nil) -> ModelInfo? {
        guard let store = IOSApplicationRuntime.shared else { return nil }
        return try? defaultChatModel(using: store, candidates: catalog)
    }

    nonisolated public static func preferredOnDeviceModel(from catalog: [ModelInfo]? = nil) -> ModelInfo? {
        guard let store = IOSApplicationRuntime.shared else { return nil }
        return try? initialBotModel(nil, from: catalog ?? availableModels(using: store), using: store)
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

    static func resolvedCloudProfileForRun(
        _ selected: ModelInfo, using store: IOSApplicationRuntime,
        credentials: IOSCloudCredentialOwner = .shared, parameters: ModelParameters? = nil
    ) throws -> IOSResolvedCloudRunProfile {
        guard let profile = try store.modelProfile(id: selected.id),
              profile.enabled, profile.deletedAtMs == nil, profile.runtime == "remote",
              let current = modelInfo(from: profile), !current.isLocal, !current.isWebBackend,
              current.id == profile.id, current.source == profile.provider,
              current.effectiveUpstreamModelId == profile.modelName else {
            if selected.isChatGPTPlan { throw IOSChatGPTPlanError.unavailable }
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 3, userInfo: [NSLocalizedDescriptionKey: String(localized: "chat.model.unavailable_notice")])
        }
        var request: [String: AgentCoreJSONValue] = [:]
        if let parameters {
            request["max_output_tokens"] = .signedInteger(Int64(parameters.maxOutputTokens))
            let reasoningControl = ((try? JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any])?["reasoning"] as? [String: Any])?["control"] as? String
            if let preference = parameters.reasoningPreference {
                if preference == "automatic" {
                    request["reasoning_selection"] = .null
                } else if reasoningControl == "budget", let tokens = Int64(preference) {
                    request["reasoning_selection"] = .object(["kind": .string("budget"), "tokens": .signedInteger(tokens)])
                } else {
                    request["reasoning_selection"] = .object(["kind": .string("effort"), "value": .string(preference)])
                }
            } else if let tier = parameters.reasoningTier {
                request["reasoning_tier"] = .string(tier)
            }
        }
        let resolved: AgentCoreJSONValue?
        do {
            resolved = try store.executeAgentCommand(.object([
                "type": .string("resolve_remote_model_profile"), "profile_id": .string(profile.id),
                "expected_revision": .signedInteger(profile.revision), "request": .object(request)
            ])).objectFields?["resolved"]
        } catch IOSApplicationRuntimeError.rejected(let reason) where current.isChatGPTPlan && reason.contains("chatgpt_model_unavailable") {
            throw IOSChatGPTPlanError.unavailable
        }
        let runtime = resolved?.objectFields?["runtime"]?.objectFields
        let selection = runtime?["reasoning_selection"] ?? .null
        let plan = current.isChatGPTPlan ? try IOSChatGPTPlanRoute(selection: current, resolved: resolved, using: store) : nil
        let key: String?
        var binding = current.cloudCredential
        do {
            if plan != nil {
                key = nil
            } else if let source = try JSONSerialization.jsonObject(with: Data(profile.sourceJSON.utf8)) as? [String: Any],
               let connectionID = source["connectionID"] as? String {
                guard let endpoint = current.baseURL, let wire = current.wireProtocol else { throw IOSCloudCredentialError.unavailable }
                let credential = try IOSModelConnectionService(application: store, credentials: credentials).credential(
                    connectionID: connectionID, endpoint: endpoint, wireProtocol: wire.rawValue)
                key = credential.secret
                if credential.reference.isEmpty { binding = .anonymous }
            } else {
                key = try credentials.resolve(model: current)
            }
        } catch {
            throw IOSCloudRunCredentialResolutionError(underlyingError: error)
        }
        let summary = runtime?["model_capabilities"]?.objectFields?["reasoning_summary_supported"] ?? .null
        let summarySupported = try AppleJSONCodec.decoder.decode(Bool?.self, from: AppleJSONCodec.encoder.encode(summary))
        return IOSResolvedCloudRunProfile(
            application: store, model: current.withCloudCredential(binding, apiKey: key),
            profileID: profile.id, revision: profile.revision, parametersJSON: profile.parametersJSON,
            reasoningSummarySupported: summarySupported, reasoningSelection: selection == .null ? nil : selection,
            reasoningTier: runtime?["reasoning_tier"]?.stringScalar ?? "balanced", chatGPTPlan: plan
        )
    }

    nonisolated static func availableModels(using store: IOSApplicationRuntime) throws -> [ModelInfo] {
        try store.listModelProfiles().compactMap(modelInfo(from:))
    }

    /// A Bot model is only an initial preference. A paired host runs its own
    /// catalog, even if a local model happens to have the same display name.
    nonisolated static func initialBotModel(_ override: String?, from catalog: [ModelInfo], using runtime: IOSApplicationRuntime) -> ModelInfo? {
        let direct = catalog.filter { !$0.isWebBackend }
        guard let override, !override.isEmpty else {
            return try? defaultChatModel(using: runtime, candidates: direct)
        }
        if let exact = direct.first(where: { $0.id == override }) { return exact }
        if let keyed = direct.first(where: { IOSConversationGenerationOverride.modelKey(for: $0) == override }) { return keyed }
        let named = direct.filter { $0.name == override }
        return named.count == 1 ? named.first : nil
    }

    nonisolated static func lastSelectedModel(using store: IOSApplicationRuntime) throws -> ModelInfo? {
        try defaultChatModel(using: store, includeAutomatic: false)
    }

    /// For conversations without an explicit selection. An empty candidate list stays empty.
    nonisolated static func defaultChatModel(
        using store: IOSApplicationRuntime, candidates: [ModelInfo]? = nil, includeAutomatic: Bool = true
    ) throws -> ModelInfo? {
        let value = try store.productSetting(key: "chat.default_model")?.valueJSON
        if !includeAutomatic, value == nil { return nil }
        let models = try candidates ?? availableModels(using: store)
        guard let selection = try store.resolveChatModel(defaultValueJSON: value, candidates: models.map(\.id)),
              includeAutomatic || !selection.automatic else { return nil }
        guard let model = models.first(where: { $0.id == selection.profileID }) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return model
    }

    public static func saveSelectedModel(_ model: ModelInfo) {
        guard let store = IOSApplicationRuntime.shared else { return }
        saveSelectedModel(model, using: store)
    }

    static func saveSelectedModel(_ model: ModelInfo, using store: IOSApplicationRuntime) {
        let secured = persistWebHostTokens(in: [model])[0]
        do { try commitSelectedModel(secured, using: store) }
        catch {
            Logger.shared.log(.error, "ModelSelectionManager", "Failed to commit canonical model selection", metadata: ["modelId": secured.id, "error": error.localizedDescription])
            return
        }
        if secured.isWebBackend, let baseURL = secured.baseURL { resetHybridCapabilitiesIfHostChanged(baseURL) }
    }

    public static func clearSelectedModel() {
        _ = try? IOSApplicationRuntime.shared?.deleteProductSetting(key: "chat.default_model")
    }

    @discardableResult
    public static func clearAllWebHostCredentials() -> Bool {
        let identities = KeychainService.deleteAll(service: pairedWebHostIdentityService)
        let tokens = KeychainService.deleteAll(service: webHostTokenService)
        let invitations = NolaRelayClientTransport.clearAllPairings()
        clearSessionCredentials()
        return identities && tokens && invitations
    }

    static func commitSelectedModel(_ model: ModelInfo, using store: IOSApplicationRuntime) throws {
        let defaultSnapshot = try store.productSetting(key: "chat.default_model")
        let existing = try store.modelProfile(id: model.id)
        guard existing == nil || (existing?.enabled == true && existing?.deletedAtMs == nil) else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "chat.model.unavailable_notice"))
        }
        let managedConnection = existing.flatMap { try? JSONSerialization.jsonObject(with: Data($0.sourceJSON.utf8)) as? [String: Any] }?["connectionID"] as? String
        if model.isChatGPTPlan {
            if existing == nil {
                let status = try store.chatgptPlanStatus()
                guard status.state == "connected",
                      let current = status.models?.first(where: { $0.id == model.id })?.modelInfo else {
                    throw IOSChatGPTPlanError.unavailable
                }
                _ = try store.upsertModelProfileCAS(canonicalProfile(for: current, selected: false, existing: nil), expectedRevision: 0)
            }
            // Re-selecting must not replace a saved account profile, reset its
            // parameters, or make an obsolete account the default.
            _ = try resolvedCloudProfileForRun(model, using: store)
        } else if managedConnection != nil {
            _ = try resolvedCloudProfileForRun(model, using: store)
        } else if !model.isLocal, !model.isWebBackend {
            _ = try publishCloudModel(model, existing: existing, selected: existing?.selected ?? false, using: store)
        } else {
            guard let expected = UInt64(exactly: existing?.revision ?? 0) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            _ = try store.upsertModelProfileCAS(canonicalProfile(for: model, selected: existing?.selected ?? false, existing: existing), expectedRevision: expected)
        }
        let data = try JSONSerialization.data(withJSONObject: ["version": 1, "selection": ["kind": "profile", "profile_id": model.id]])
        _ = try store.putProductSettingChecked(
            key: "chat.default_model", valueJSON: String(decoding: data, as: UTF8.self),
            expectedRevision: defaultSnapshot?.revision, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
        )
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
            let existing = (try? store.modelProfile(id: model.id)) ?? nil
            try? store.upsertModelProfile(canonicalProfile(for: model, selected: existing?.selected ?? false, existing: existing))
        }
    }

    public static func loadAddedModels() -> [ModelInfo]? {
        let models = getAvailableModels()
        return models.isEmpty ? nil : models
    }

    public static func addModel(_ model: ModelInfo) { saveAddedModels([model]) }

    public static func addConfiguredCloudModel(_ model: ModelInfo) throws {
        guard !model.isLocal, !model.isWebBackend, let store = IOSApplicationRuntime.shared else {
            throw NSError(domain: "Nola.ModelConfiguration", code: 1, userInfo: [NSLocalizedDescriptionKey: String(localized: "runtime.error.application_unavailable")])
        }
        let existing = try store.modelProfile(id: model.id)
        _ = try publishCloudModel(model, existing: existing, selected: existing?.selected ?? false, using: store)
    }

    @discardableResult
    static func publishCloudModel(
        _ model: ModelInfo, existing: IOSCanonicalModelProfile?, selected: Bool,
        using store: IOSApplicationRuntime, credentials: IOSCloudCredentialOwner = .shared
    ) throws -> UInt64 {
        guard !model.isLocal, !model.isWebBackend,
              existing == nil || (existing?.id == model.id && existing?.deletedAtMs == nil && existing?.runtime == "remote" && existing?.provider == model.source) else {
            throw IOSCloudCredentialError.invalidReference
        }
        func commit(_ secured: ModelInfo) throws -> UInt64 {
            guard let expected = UInt64(exactly: existing?.revision ?? 0) else { throw IOSCloudCredentialError.invalidReference }
            return try store.upsertModelProfileCAS(canonicalProfile(for: secured, selected: selected, existing: existing), expectedRevision: expected)
        }
        if model.apiKey == nil, model.cloudCredential != nil {
            _ = try credentials.resolve(model: model)
            return try commit(model.redactedForPersistence)
        }
        guard let secret = model.apiKey else { throw IOSCloudCredentialError.invalidReference }
        let (_, revision) = try credentials.publish(model: model, secret: secret) { binding in
            do {
                let revision = try commit(model.withCloudCredential(binding, apiKey: nil))
                return Int64(exactly: revision).map { .committed(revision: $0) } ?? .unconfirmed
            } catch IOSApplicationRuntimeError.revisionConflict { return .rejected }
              catch IOSApplicationRuntimeError.rejected { return .rejected }
        }
        return UInt64(revision)
    }

    public static func updateExecutionCapabilities(for model: ModelInfo, to capabilities: ModelExecutionCapabilities) throws -> ModelInfo {
        guard let store = IOSApplicationRuntime.shared else {
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 1, userInfo: [NSLocalizedDescriptionKey: String(localized: "runtime.error.application_unavailable")])
        }
        return try updateExecutionCapabilities(for: model, to: capabilities, using: store)
    }

    static func updateExecutionCapabilities(for model: ModelInfo, to capabilities: ModelExecutionCapabilities, using store: IOSApplicationRuntime) throws -> ModelInfo {
        guard let existing = try store.modelProfile(id: model.id), existing.runtime == "remote", !model.isLocal, !model.isWebBackend,
              let current = modelInfo(from: existing) else {
            throw NSError(domain: "Nola.ModelExecutionCapabilities", code: 1, userInfo: [NSLocalizedDescriptionKey: String(localized: "experts.savedModelUnavailable")])
        }
        var capabilities = capabilities
        if !capabilities.samplingParameters || !capabilities.reasoning { capabilities.samplingRequiresNoReasoning = false }
        let source = try JSONSerialization.jsonObject(with: Data(existing.sourceJSON.utf8)) as? [String: Any]
        if let connectionID = source?["connectionID"] as? String {
            let service = IOSModelConnectionService(application: store)
            guard let connection = try service.connections().first(where: { $0.id == connectionID }),
                  let wireProtocol = current.wireProtocol else { throw IOSCloudCredentialError.invalidReference }
            let value = try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: AppleJSONCodec.encoder.encode(capabilities))
            let _: IOSModelConnectionSnapshot = try service.command([
                "type": .string("set_connection_capability_override"), "connection_id": .string(connectionID),
                "expected_revision": .signedInteger(connection.revision), "model_id": .string(current.effectiveUpstreamModelId),
                "protocol": .string(wireProtocol.rawValue), "capabilities": value,
                "updated_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))
            ])
            guard let profile = try store.modelProfile(id: model.id), let updated = modelInfo(from: profile) else { throw IOSApplicationRuntimeError.invalidResponse }
            return updated
        }
        let updated = ModelInfo(
            id: current.id, name: current.name, source: current.source, isLocal: false, baseURL: current.baseURL,
            apiKey: current.apiKey, upstreamModelId: current.upstreamModelId, wireProtocol: current.wireProtocol,
            tlsCertificateSHA256: current.tlsCertificateSHA256, executionCapabilities: capabilities, cloudCredential: current.cloudCredential
        )
        _ = try publishCloudModel(updated, existing: existing, selected: existing.selected, using: store)
        return updated
    }

    nonisolated public static func clearSessionCredentials() {
        updateCredentials {
            sessionWebHostTokens.removeAll()
            sessionWebHostIdentities.removeAll()
        }
    }

    public static func removeModel(_ model: ModelInfo) {
        guard let store = IOSApplicationRuntime.shared else { return }
        _ = try? store.deleteModelProfile(id: model.id)
        if model.isWebBackend, let baseURL = model.baseURL, let url = URL(string: baseURL) { forgetWebHostIdentity(for: url) }
    }

    /// A host profile can be reused when switching computers. Only remove the
    /// selection and profile if Core still points at the forgotten endpoint.
    static func forgetPairedComputer(_ target: IOSHostPairingTarget) -> Bool {
        let url = target.url
        guard IOSPairedHostRoster.forgetPairing(for: url, expectedHostID: target.hostID) else { return false }
        return removeForgottenComputerProfile(at: url)
    }

    static func removeForgottenComputerProfile(at url: URL) -> Bool {
        guard let store = IOSApplicationRuntime.shared else { return true }
        do {
            let origin = normalizedWebHostURL(url.absoluteString)
            let matching = try availableModels(using: store).filter { model in
                model.isWebBackend && model.baseURL.map(normalizedWebHostURL) == origin
            }
            guard !matching.isEmpty else { return true }
            // Core clears a matching default in the same transaction as the
            // profile removal. Never clear a newer choice from another window.
            for model in matching { try store.deleteModelProfile(id: model.id) }
            return true
        } catch {
            Logger.shared.log(.error, "ModelSelectionManager", "Could not remove the forgotten computer from the model catalog")
            return false
        }
    }

    public static func hasAvailableModels() -> Bool { !getAvailableModels().isEmpty }
    public static func firstWebBackendModel() -> ModelInfo? { getAvailableModels().first { $0.isWebBackend } }

    nonisolated public static func pairedWebHostIdentity(for baseURL: URL) -> String? {
        let account = webHostIdentityKey(baseURL)
        return cachedCredential(for: account, identity: true)
    }

    public static func hasPairedWebHost(for model: ModelInfo) -> Bool {
        guard model.isWebBackend, let baseURL = model.baseURL?.trimmingCharacters(in: .whitespacesAndNewlines), let url = URL(string: baseURL) else { return false }
        return pairedWebHostIdentity(for: url) != nil
    }

    nonisolated private static func isValidHostIdentity(_ value: String) -> Bool {
        (16...128).contains(value.count) && value.allSatisfy { $0.isLetter || $0.isNumber || $0 == "-" || $0 == "_" }
    }

    @discardableResult
    public static func trustWebHostIdentity(_ hostId: String, for baseURL: URL) -> Bool {
        let normalized = hostId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard isValidHostIdentity(normalized) else { return false }
        let key = webHostIdentityKey(baseURL)
        if let existing = pairedWebHostIdentity(for: baseURL), !existing.isEmpty { return existing == normalized }
        let saved = activeKeychain.save(pairedWebHostIdentityService, key, Data(normalized.utf8))
        if saved { updateCredentials(for: key) { sessionWebHostIdentities[key] = normalized } }
        return saved
    }

    private struct SavedHostAccess {
        let url: URL
        let identity: String?
        let token: String?
        let invitation: String?

        init(_ url: URL) {
            self.url = url
            identity = ModelSelectionManager.pairedWebHostIdentity(for: url)
            token = ModelSelectionManager.webHostToken(for: url.absoluteString)
            invitation = NolaRelayClientTransport.loadPairingURL(for: url)
        }

        func restore() -> Bool {
            let identityOK = identity.map { ModelSelectionManager.trustWebHostIdentity($0, for: url) }
                ?? ModelSelectionManager.removeWebHostIdentity(for: url)
            let tokenOK = token.map { ModelSelectionManager.saveWebHostToken($0, for: url.absoluteString) }
                ?? ModelSelectionManager.deleteWebHostToken(for: url.absoluteString)
            let invitationOK = !AppleHostConnectionSetup.isRelayLogicalOrigin(url) ||
                (invitation.map { NolaRelayClientTransport.savePairingURL($0, for: url) }
                 ?? NolaRelayClientTransport.deletePairingURL(for: url))
            return identityOK && tokenOK && invitationOK
        }
    }

    /// The roster has one route per computer. Commit the newly verified route
    /// before replacing the previous one, keeping old conversations bound to
    /// their original URL. This runs synchronously on the main actor.
    static func saveVerifiedHostPairing(_ identity: String, token: String, for url: URL, invitation: String? = nil) throws {
        let previous = IOSPairedHostRoster.loadProfiles().first { $0.hostID == identity }?.baseURL
        let displaced = previous.flatMap { prior -> SavedHostAccess? in
            guard webHostIdentityKey(prior) != webHostIdentityKey(url) else { return nil }
            return SavedHostAccess(prior)
        }
        let target = SavedHostAccess(url)
        if let stored = target.identity, stored != identity { throw WebHostPairingFailure.identityChanged }
        if let stored = displaced?.identity, stored != identity { throw WebHostPairingFailure.identityChanged }
        guard target.identity != nil || trustWebHostIdentity(identity, for: url) else {
            throw WebHostPairingFailure.identityStorageFailed
        }
        if let invitation, !NolaRelayClientTransport.savePairingURL(invitation, for: url) {
            if target.identity == nil, !removeWebHostIdentity(for: url) { throw WebHostPairingFailure.rollbackFailed }
            throw WebHostPairingFailure.secureStorageFailed
        }
        guard saveWebHostToken(token, for: url.absoluteString) else {
            guard target.restore() else { throw WebHostPairingFailure.rollbackFailed }
            throw WebHostPairingFailure.secureStorageFailed
        }
        if let displaced, !forgetWebHostIdentity(for: displaced.url) {
            let restoredOld = displaced.restore()
            let restoredTarget = target.restore()
            guard restoredOld && restoredTarget else { throw WebHostPairingFailure.rollbackFailed }
            throw WebHostPairingFailure.secureStorageFailed
        }
    }

    @discardableResult
    public static func forgetWebHostIdentity(for baseURL: URL) -> Bool {
        // Re-pairing the same computer must not reactivate a previous data grant.
        if IOSApplicationRuntime.shared != nil {
            do {
                var settings = try IOSHybridCapabilitySettings.load()
                if settings.boundHostURL == normalizedWebHostURL(baseURL.absoluteString), settings.dataSourcesHostID != nil {
                    settings.dataSourcesHostID = nil
                    try settings.save()
                }
            } catch { return false }
        }
        if AppleHostConnectionSetup.isRelayLogicalOrigin(baseURL),
           !NolaRelayClientTransport.forget(logicalOrigin: baseURL) { return false }
        guard deleteWebHostToken(for: baseURL.absoluteString), removeWebHostIdentity(for: baseURL) else { return false }
        NolaTailcatTransport.unregisterTransient(origin: baseURL)
        return true
    }

    private static func removeWebHostIdentity(for baseURL: URL) -> Bool {
        let key = webHostIdentityKey(baseURL)
        guard activeKeychain.delete(pairedWebHostIdentityService, key) else { return false }
        updateCredentials(for: key) { sessionWebHostIdentities.removeValue(forKey: key) }
        return true
    }

    #if DEBUG
    @discardableResult
    public static func installEphemeralWebHostCredential(token: String, identity hostID: String, for baseURL: URL) -> Bool {
        let normalizedToken = token.trimmingCharacters(in: .whitespacesAndNewlines)
        let normalizedIdentity = hostID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalizedToken.isEmpty, isValidHostIdentity(normalizedIdentity) else { return false }
        let account = webHostIdentityKey(baseURL)
        updateCredentials(for: account) {
            sessionWebHostTokens[account] = normalizedToken
            sessionWebHostIdentities[account] = normalizedIdentity
        }
        return true
    }
    #endif

    nonisolated private static func webHostIdentityKey(_ baseURL: URL) -> String {
        var value = baseURL.absoluteString
        if var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false) {
            components.scheme = components.scheme?.lowercased()
            components.host = components.host?.lowercased()
            value = components.url?.absoluteString ?? value
        }
        while value.last == "/" { value.removeLast() }
        return value
    }

    nonisolated public static func webHostToken(for baseURL: String) -> String? {
        let account = normalizedWebHostURL(baseURL)
        return cachedCredential(for: account, identity: false)
    }

    @discardableResult
    nonisolated public static func saveWebHostToken(_ token: String, for baseURL: String) -> Bool {
        let token = token.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !token.isEmpty else { return false }
        let account = normalizedWebHostURL(baseURL)
        let saved = activeKeychain.save(webHostTokenService, account, Data(token.utf8))
        if saved, sessionCredentialLock.withLock({ sessionWebHostTokens[account] != token }) {
            updateCredentials(for: account) { sessionWebHostTokens[account] = token }
        }
        return saved
    }

    @discardableResult
    public static func deleteWebHostToken(for baseURL: String) -> Bool {
        if let url = URL(string: baseURL) { NolaTailcatTransport.unregister(baseURL: url) }
        let account = normalizedWebHostURL(baseURL)
        let removed = activeKeychain.delete(webHostTokenService, account)
        updateCredentials(for: account) { sessionWebHostTokens.removeValue(forKey: account) }
        return removed
    }

    nonisolated static func normalizedWebHostURL(_ raw: String) -> String {
        guard let url = URL(string: raw) else { return raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
        return webHostIdentityKey(url)
    }

    private static func resetHybridCapabilitiesIfHostChanged(_ baseURL: String) {
        do { try IOSHybridCapabilitySettings.bindHost(baseURL) }
        catch { Logger.shared.log(.error, "ModelSelectionManager", "Failed to bind canonical hybrid capability settings", metadata: ["error": error.localizedDescription]) }
    }

    nonisolated static func modelInfo(from profile: IOSCanonicalModelProfile) -> ModelInfo? {
        profile.enabled ? storedModelInfo(from: profile) : nil
    }

    /// Also a model that is turned off. Only the page with the switches shows those.
    nonisolated static func storedModelInfo(from profile: IOSCanonicalModelProfile) -> ModelInfo? {
        guard profile.deletedAtMs == nil,
              ["remote", "mlx", "agent-host"].contains(profile.runtime),
              let data = profile.sourceJSON.data(using: .utf8),
              let source = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        func decode<T: Decodable>(_ key: String, as type: T.Type) -> T? {
            guard let value = source[key], let bytes = try? JSONSerialization.data(withJSONObject: value) else { return nil }
            return try? AppleJSONCodec.decoder.decode(type, from: bytes)
        }
        return ModelInfo(
            id: profile.id, name: profile.displayName, source: profile.provider,
            isLocal: profile.runtime == "mlx", baseURL: source["baseURL"] as? String,
            upstreamModelId: profile.modelName,
            wireProtocol: (source["wireProtocol"] as? String).flatMap(ModelWireProtocol.init(rawValue:)),
            tlsCertificateSHA256: source["tlsCertificateSHA256"] as? String,
            executionCapabilities: decode("executionCapabilities", as: ModelExecutionCapabilities.self),
            cloudCredential: decode("cloudCredential", as: IOSCloudCredentialBinding.self)
        )
    }

    private static func canonicalProfile(for model: ModelInfo, selected: Bool, existing: IOSCanonicalModelProfile?) -> IOSCanonicalModelProfile {
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        var source = existing.flatMap { $0.sourceJSON.data(using: .utf8) }
            .flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] } ?? [:]
        for key in ["id", "name", "source", "isLocal", "baseURL", "apiKey", "tlsCertificateSHA256", "upstreamModelId", "wireProtocol", "executionCapabilities", "cloudCredential"] {
            source.removeValue(forKey: key)
        }
        if let sourceData = try? AppleJSONCodec.encoder.encode(model.redactedForPersistence),
           let fields = try? JSONSerialization.jsonObject(with: sourceData) as? [String: Any] {
            source.merge(fields) { _, new in new }
        }
        if !model.isLocal, !model.isWebBackend, source["capabilities"] == nil { source["capabilities"] = ["chat"] }
        let sourceJSON = (try? JSONSerialization.data(withJSONObject: source, options: [.sortedKeys])).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        let defaultParameters = (try? AppleJSONCodec.encoder.encode(ModelParameters.defaults(isLocal: model.isLocal))).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
        return IOSCanonicalModelProfile(
            id: model.id, displayName: model.name, provider: model.source, modelName: model.effectiveUpstreamModelId,
            runtime: model.isLocal ? "mlx" : (model.isWebBackend ? "agent-host" : "remote"),
            sourceJSON: sourceJSON, parametersJSON: existing?.parametersJSON ?? defaultParameters,
            selected: selected, enabled: existing?.enabled ?? true, revision: existing?.revision ?? 0,
            createdAtMs: existing?.createdAtMs ?? now, updatedAtMs: now, deletedAtMs: existing?.deletedAtMs
        )
    }

    private static func persistWebHostTokens(in models: [ModelInfo]) -> [ModelInfo] {
        models.map { model in
            guard model.isWebBackend else { return model }
            if let baseURL = model.baseURL, let token = model.apiKey, !saveWebHostToken(token, for: baseURL) {
                Logger.shared.log(.error, "security", "Web Host token could not be saved to Keychain", metadata: ["modelId": model.id])
                return model
            }
            return model.redactedForPersistence
        }
    }
}

nonisolated public extension ModelInfo {
    var isWebBackend: Bool { id.hasPrefix(ModelSelectionManager.webBackendIdPrefix) }
}

nonisolated struct IOSCloudRunCredentialResolutionError: LocalizedError {
    let underlyingError: Error

    var errorDescription: String? {
        ((underlyingError as? IOSCloudCredentialError) ?? .unavailable).errorDescription
    }
}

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
        id: String = UUID().uuidString, hostID: String, displayName: String, baseURLString: String,
        tlsCertificateSHA256: String? = nil, lastConnectedAt: Date = Date(), lastWorkspaceRoot: String? = nil,
        lastModelNames: [String] = [], lastLatencyMs: Int? = nil, isReachable: Bool? = nil, lastTransport: String? = nil
    ) {
        self.id = id; self.hostID = hostID; self.displayName = displayName; self.baseURLString = baseURLString
        self.tlsCertificateSHA256 = tlsCertificateSHA256; self.lastConnectedAt = lastConnectedAt
        self.lastWorkspaceRoot = lastWorkspaceRoot; self.lastModelNames = lastModelNames
        self.lastLatencyMs = lastLatencyMs; self.isReachable = isReachable; self.lastTransport = lastTransport
    }

    public var baseURL: URL? { URL(string: baseURLString) }

    /// Connections without a saved nickname still need a recognizable name
    /// in the directory, workspace picker and connection overview.
    static func computerName(for url: URL, reported: String?) -> String {
        let relay = AppleHostConnectionSetup.isRelayLogicalOrigin(url)
        if let name = reported?.trimmingCharacters(in: .whitespacesAndNewlines),
           !name.isEmpty, !relay || (name != url.host && name != url.absoluteString) {
            return name
        }
        guard !relay, let host = url.host, !host.isEmpty else {
            return String(localized: "chat.host_pairing.identity")
        }
        return url.port.map { "\(host):\($0)" } ?? host
    }

    var computerName: String {
        guard let baseURL else { return displayName }
        return Self.computerName(for: baseURL, reported: displayName)
    }
}

public final class IOSPairedHostRoster {
    nonisolated private static let profilesKey = "com.nola.ios.paired_host_roster.profiles.v1" + ModelSelectionManager.pairingStorageSuffix
    nonisolated private static let activeHostIDKey = "com.nola.ios.paired_host_roster.active_id.v1" + ModelSelectionManager.pairingStorageSuffix
    nonisolated private static let migratedKey = "com.nola.ios.paired_host_roster.migrated.v1" + ModelSelectionManager.pairingStorageSuffix
    nonisolated private static let lock = NSLock()

    nonisolated private static func normalizedURL(_ raw: String) -> String { ModelSelectionManager.normalizedWebHostURL(raw) }

    nonisolated private static func defaultDisplayName(for baseURLString: String) -> String {
        guard let url = URL(string: baseURLString), let host = url.host, !host.isEmpty else { return baseURLString }
        return url.port.map { "\(host):\($0)" } ?? host
    }

    nonisolated private static func readProfilesLocked(from userDefaults: UserDefaults) -> [IOSPairedHostProfile] {
        guard let data = userDefaults.data(forKey: profilesKey),
              let decoded = try? AppleJSONCodec.decoder.decode([IOSPairedHostProfile].self, from: data) else { return [] }
        return decoded
    }

    nonisolated private static func writeProfilesLocked(_ profiles: [IOSPairedHostProfile], to userDefaults: UserDefaults) {
        if let data = try? AppleJSONCodec.encoder.encode(profiles) { userDefaults.set(data, forKey: profilesKey) }
    }

    nonisolated private static func migrateLegacySingleHostLocked(userDefaults: UserDefaults) {
        guard !userDefaults.bool(forKey: migratedKey) else { return }
        userDefaults.set(true, forKey: migratedKey)
        var existing = readProfilesLocked(from: userDefaults)
        guard existing.isEmpty,
              let legacyModel = ModelSelectionManager.getAvailableModels().first(where: { $0.isWebBackend }),
              let connection = legacyModel.pairedHostConnection else { return }
        let profile = IOSPairedHostProfile(
            id: connection.hostID, hostID: connection.hostID,
            displayName: defaultDisplayName(for: connection.baseURL.absoluteString),
            baseURLString: connection.baseURL.absoluteString, tlsCertificateSHA256: legacyModel.tlsCertificateSHA256
        )
        existing.append(profile)
        writeProfilesLocked(existing, to: userDefaults)
        userDefaults.set(profile.id, forKey: activeHostIDKey)
    }

    nonisolated private static func withProfiles<T>(userDefaults: UserDefaults, _ body: (inout [IOSPairedHostProfile]) -> T) -> T {
        lock.withLock {
            migrateLegacySingleHostLocked(userDefaults: userDefaults)
            var profiles = readProfilesLocked(from: userDefaults)
            return body(&profiles)
        }
    }

    nonisolated static func clearAll(userDefaults: UserDefaults = .standard) -> Bool {
        lock.withLock {
            userDefaults.removeObject(forKey: profilesKey)
            userDefaults.removeObject(forKey: activeHostIDKey)
            userDefaults.set(true, forKey: migratedKey)
            return userDefaults.object(forKey: profilesKey) == nil && userDefaults.object(forKey: activeHostIDKey) == nil && userDefaults.bool(forKey: migratedKey)
        }
    }

    nonisolated public static func loadProfiles(userDefaults: UserDefaults = .standard) -> [IOSPairedHostProfile] {
        withProfiles(userDefaults: userDefaults) { profiles in
            let activeID = userDefaults.string(forKey: activeHostIDKey)
            return profiles.sorted { lhs, rhs in
                if lhs.id == activeID && rhs.id != activeID { return true }
                if rhs.id == activeID && lhs.id != activeID { return false }
                return lhs.lastConnectedAt > rhs.lastConnectedAt
            }
        }
    }

    nonisolated public static func activeHostID(userDefaults: UserDefaults = .standard) -> String? {
        lock.withLock {
            migrateLegacySingleHostLocked(userDefaults: userDefaults)
            return userDefaults.string(forKey: activeHostIDKey)
        }
    }

    nonisolated public static func activeProfile(userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        withProfiles(userDefaults: userDefaults) { profiles in
            if let activeID = userDefaults.string(forKey: activeHostIDKey),
               let match = profiles.first(where: { $0.id == activeID }) { return match }
            return profiles.first
        }
    }

    nonisolated public static func profile(forBaseURL baseURL: String, userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        let target = normalizedURL(baseURL)
        return loadProfiles(userDefaults: userDefaults).first { normalizedURL($0.baseURLString) == target }
    }

    @discardableResult
    nonisolated public static func upsertHost(
        hostID: String, displayName: String? = nil, baseURLString: String, tlsCertificateSHA256: String? = nil,
        lastWorkspaceRoot: String? = nil, lastModelNames: [String]? = nil, makeActive: Bool = true,
        userDefaults: UserDefaults = .standard
    ) -> IOSPairedHostProfile {
        withProfiles(userDefaults: userDefaults) { profiles in
            let normalizedTarget = normalizedURL(baseURLString)
            let trimmedName = displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
            let now = Date()
            let result: IOSPairedHostProfile
            if let index = profiles.firstIndex(where: { $0.hostID == hostID || normalizedURL($0.baseURLString) == normalizedTarget }) {
                var updated = profiles[index]
                let usesDefaultName = updated.displayName.isEmpty || updated.displayName == defaultDisplayName(for: updated.baseURLString)
                if normalizedURL(updated.baseURLString) != normalizedTarget {
                    updated.tlsCertificateSHA256 = nil
                    updated.lastTransport = nil
                    updated.lastLatencyMs = nil
                    updated.isReachable = nil
                }
                updated.baseURLString = baseURLString
                if let tlsCertificateSHA256 { updated.tlsCertificateSHA256 = tlsCertificateSHA256 }
                if usesDefaultName {
                    updated.displayName = trimmedName.flatMap { $0.isEmpty ? nil : $0 } ?? defaultDisplayName(for: baseURLString)
                }
                if let lastWorkspaceRoot, !lastWorkspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { updated.lastWorkspaceRoot = lastWorkspaceRoot }
                if let lastModelNames, !lastModelNames.isEmpty { updated.lastModelNames = lastModelNames }
                updated.lastConnectedAt = now
                profiles[index] = updated
                result = updated
            } else {
                let resolvedName = (trimmedName?.isEmpty == false) ? trimmedName! : defaultDisplayName(for: baseURLString)
                let created = IOSPairedHostProfile(
                    id: hostID, hostID: hostID, displayName: resolvedName, baseURLString: baseURLString,
                    tlsCertificateSHA256: tlsCertificateSHA256, lastConnectedAt: now,
                    lastWorkspaceRoot: lastWorkspaceRoot, lastModelNames: lastModelNames ?? []
                )
                profiles.append(created)
                result = created
            }
            writeProfilesLocked(profiles, to: userDefaults)
            if makeActive || userDefaults.string(forKey: activeHostIDKey) == nil { userDefaults.set(result.id, forKey: activeHostIDKey) }
            return result
        }
    }

    @discardableResult
    nonisolated public static func setActiveHost(id: String, userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        withProfiles(userDefaults: userDefaults) { profiles in
            guard let index = profiles.firstIndex(where: { $0.id == id }) else { return nil }
            profiles[index].lastConnectedAt = Date()
            let selected = profiles[index]
            writeProfilesLocked(profiles, to: userDefaults)
            userDefaults.set(selected.id, forKey: activeHostIDKey)
            return selected
        }
    }

    nonisolated public static func renameHost(id: String, displayName: String, userDefaults: UserDefaults = .standard) {
        let trimmed = displayName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        withProfiles(userDefaults: userDefaults) { profiles in
            guard let index = profiles.firstIndex(where: { $0.id == id }) else { return }
            profiles[index].displayName = trimmed
            writeProfilesLocked(profiles, to: userDefaults)
        }
    }

    nonisolated public static func updateMetadata(
        hostID: String, baseURLString: String, hostDisplayName: String? = nil, workspaceRoot: String? = nil,
        modelNames: [String]? = nil, latencyMs: Int? = nil, isReachable: Bool? = nil, transport: String? = nil,
        userDefaults: UserDefaults = .standard
    ) {
        withProfiles(userDefaults: userDefaults) { profiles in
            let normalizedTarget = normalizedURL(baseURLString)
            // An in-flight probe may finish after this computer changed routes.
            guard let index = profiles.firstIndex(where: { $0.hostID == hostID && normalizedURL($0.baseURLString) == normalizedTarget }) else { return }
            var updated = profiles[index]
            if let hostDisplayName = hostDisplayName?.trimmingCharacters(in: .whitespacesAndNewlines), !hostDisplayName.isEmpty,
               updated.displayName.isEmpty || updated.displayName == defaultDisplayName(for: updated.baseURLString) { updated.displayName = hostDisplayName }
            if let workspaceRoot = workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines), !workspaceRoot.isEmpty { updated.lastWorkspaceRoot = workspaceRoot }
            if let modelNames, !modelNames.isEmpty { updated.lastModelNames = modelNames }
            if let latencyMs { updated.lastLatencyMs = latencyMs }
            if let isReachable {
                updated.isReachable = isReachable
                if isReachable { updated.lastConnectedAt = Date() } else { updated.lastLatencyMs = nil }
            }
            if let transport, !transport.isEmpty { updated.lastTransport = transport }
            profiles[index] = updated
            writeProfilesLocked(profiles, to: userDefaults)
        }
    }

    nonisolated public static func updateProbeResult(id: String, latencyMs: Int?, isReachable: Bool, transport: String?, userDefaults: UserDefaults = .standard) {
        withProfiles(userDefaults: userDefaults) { profiles in
            guard let index = profiles.firstIndex(where: { $0.id == id }) else { return }
            var updated = profiles[index]
            updated.isReachable = isReachable
            updated.lastLatencyMs = isReachable ? latencyMs : nil
            if let transport, !transport.isEmpty { updated.lastTransport = transport }
            if isReachable { updated.lastConnectedAt = Date() }
            profiles[index] = updated
            writeProfilesLocked(profiles, to: userDefaults)
        }
    }

    nonisolated public static func transportLabel(for url: URL) -> String {
        if AppleHostConnectionSetup.isRelayLogicalOrigin(url) { return "Relay E2EE" }
        if case .tailcat = NolaTailcatTransport.currentTransportMode(for: url) { return "Tailcat" }
        if let host = url.host?.lowercased(), isLanHost(host) { return "LAN" }
        return "Direct"
    }

    nonisolated private static func isLanHost(_ rawHost: String) -> Bool {
        let host = rawHost.trimmingCharacters(in: CharacterSet(charactersIn: "[]")).lowercased()
        if host.hasSuffix(".local") || host.hasSuffix(".ts.net") || host == "localhost" || host == "::1" || host.hasPrefix("fe80:") || host.hasPrefix("fc") || host.hasPrefix("fd") { return true }
        let octets = host.split(separator: ".").compactMap { Int($0) }
        guard octets.count == 4 else { return false }
        let a = octets[0], b = octets[1]
        return a == 10 || a == 127 || (a == 100 && (64...127).contains(b)) || (a == 192 && b == 168) || (a == 172 && (16...31).contains(b)) || (a == 169 && b == 254)
    }

    nonisolated public static func abbreviateWorkspacePath(_ rawPath: String) -> String {
        let trimmed = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
        for prefix in ["/Users/", "/home/"] where trimmed.hasPrefix(prefix) {
            let remainder = trimmed.dropFirst(prefix.count)
            return remainder.firstIndex(of: "/").map { "~\(remainder[$0...])" } ?? "~"
        }
        return trimmed
    }

    /// Verify the pairing that was visible when the user confirmed. Never
    /// remove a different computer subsequently selected at the same address.
    static func forgetPairing(for url: URL, expectedHostID: String? = nil, userDefaults: UserDefaults = .standard) -> Bool {
        if let expectedHostID, ModelSelectionManager.pairedWebHostIdentity(for: url) != expectedHostID {
            return false
        }
        if let profile = profile(forBaseURL: url.absoluteString, userDefaults: userDefaults) {
            guard expectedHostID == nil || profile.hostID == expectedHostID else { return false }
            return removeHost(id: profile.id, expected: profile, userDefaults: userDefaults) != nil
        }
        return ModelSelectionManager.forgetWebHostIdentity(for: url)
    }

    @discardableResult
    public static func removeHost(id: String, forgetCredentials: Bool = true, userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        removeHost(id: id, expected: nil, forgetCredentials: forgetCredentials, userDefaults: userDefaults)
    }

    static func removeHost(id: String, expected: IOSPairedHostProfile?, forgetCredentials: Bool = true, userDefaults: UserDefaults = .standard) -> IOSPairedHostProfile? {
        withProfiles(userDefaults: userDefaults) { profiles in
            guard let index = profiles.firstIndex(where: { $0.id == id }) else { return nil }
            let current = profiles[index]
            if let expected, current.hostID != expected.hostID || current.baseURLString != expected.baseURLString { return nil }
            if forgetCredentials, let url = current.baseURL,
               !ModelSelectionManager.forgetWebHostIdentity(for: url) { return nil }
            let item = profiles.remove(at: index)
            writeProfilesLocked(profiles, to: userDefaults)
            if userDefaults.string(forKey: activeHostIDKey) == item.id {
                if let next = profiles.sorted(by: { $0.lastConnectedAt > $1.lastConnectedAt }).first {
                    userDefaults.set(next.id, forKey: activeHostIDKey)
                } else {
                    userDefaults.removeObject(forKey: activeHostIDKey)
                }
            }
            return item
        }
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
        guard let url = profile.baseURL, ModelSelectionManager.pairedWebHostIdentity(for: url) != nil,
              let token = ModelSelectionManager.webHostToken(for: profile.baseURLString), !token.isEmpty else { return false }
        return true
    }
}

nonisolated struct IOSHostPairingTarget: Sendable {
    let url: URL
    let hostID: String
}

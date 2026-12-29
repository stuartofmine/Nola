// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Connects the macOS client to the existing encrypted Nola mobile host stream.

import CryptoKit
import Foundation
import OSLog
import Security

typealias MacRemoteHostToolPlan = AppleRemoteHostToolPlan<MacCanonicalJSONValue>
private extension String { nonisolated var nilIfEmpty: String? { isEmpty ? nil : self } }

extension AppleRemoteHostToolPlan {
    nonisolated func validate(hostID: String, clientID: String, sessionID: String) throws {
        try validate(hostID: hostID, clientID: clientID, sessionID: sessionID, invalidPlan: MacRemoteHostError.invalidResponse, invalidSchema: MacRemoteHostError.invalidResponse)
    }
}

nonisolated enum MacRemoteContextPayload {
    static func encode(_ components: [MacCoreContextComponent]) throws -> [[String: Any]] {
        try components.filter { $0.kind != "main_expert_selection" }.map { component in
            guard let object = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(component)) as? [String: Any] else { throw MacRemoteHostError.invalidResponse }
            return object
        }
    }
    static func selectionEpoch(_ components: [MacCoreContextComponent]) throws -> String? {
        guard let component = components.first(where: { $0.kind == "main_expert_selection" }) else { return nil }
        let value = try AppleJSONCodec.decoder.decode(AppleMainExpertSelectionContext.self, from: AppleJSONCodec.encoder.encode(component.content))
        try value.validate(); return value.expectedSourceStoreEpoch
    }
    static func mentions(_ components: [MacCoreContextComponent]) throws -> [String: Any]? {
        guard let component = components.first(where: { $0.kind == "main_expert_selection" }) else { return nil }
        let selection = try AppleJSONCodec.decoder.decode(AppleMainExpertSelectionContext.self, from: AppleJSONCodec.encoder.encode(component.content))
        guard let mentions = selection.expertMentions else { return nil }
        return try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(mentions)) as? [String: Any]
    }
    static func selectedExperts(_ components: [MacCoreContextComponent]) throws -> [[String: Any]]? {
        let selections = components.filter { $0.kind == "main_expert_selection" }
        guard selections.count <= 1 else { throw MacRemoteHostError.invalidResponse }
        guard let component = selections.first else { return nil }
        guard component.id == "nola.main-expert-selection", component.source == nil else { throw MacRemoteHostError.invalidResponse }
        let data = try AppleJSONCodec.encoder.encode(component.content)
        try AppleJSONCodec.decoder.decode(AppleMainExpertSelectionContext.self, from: data).validate()
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let entries = object["selected_experts"] as? [[String: Any]] else { throw MacRemoteHostError.invalidResponse }
        return entries
    }
}

nonisolated struct MacRemoteModelProfile: Hashable, Sendable {
    let hostID, profileID, displayName, modelName: String
    let revision: UInt64
}

nonisolated struct MacRemoteModelCatalogSnapshot: Equatable, Sendable {
    let hostID: String
    let profiles: [MacRemoteModelProfile]
    let defaultResolution: MacChatModelResolution
    let defaultRevision: Int64?
}

nonisolated enum MacRemoteModelCatalog {
    static func decodeSnapshot(settings: [String: Any], expectedHostID: String?) throws -> MacRemoteModelCatalogSnapshot {
        let profiles = try decode(settings: settings, expectedHostID: expectedHostID)
        guard let hostID = (settings["host_identity"] as? [String: Any])?["id"] as? String,
              let resolution = settings["default_chat_model_resolution"] as? [String: Any] else { throw MacRemoteHostError.invalidResponse }
        let decoded = try AppleJSONCodec.decoder.decode(MacChatModelResolution.self, from: JSONSerialization.data(withJSONObject: resolution))
        if case let .resolved(profileID, origin) = decoded {
            guard origin != .conversation, profiles.contains(where: { $0.profileID == profileID }) else { throw MacRemoteHostError.invalidResponse }
        }
        let revision: Int64?
        if let value = settings["default_chat_model_revision"], !(value is NSNull) {
            guard let number = value as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(), number.int64Value > 0,
                  number.doubleValue == Double(number.int64Value) else { throw MacRemoteHostError.invalidResponse }
            revision = number.int64Value
        } else { revision = nil }
        return .init(hostID: hostID, profiles: profiles, defaultResolution: decoded, defaultRevision: revision)
    }

    static func decode(settings: [String: Any], expectedHostID: String?) throws -> [MacRemoteModelProfile] {
        do {
            return try AppleRemoteHostModelCatalog.profiles(settings: settings, expectedHostID: expectedHostID).map {
                MacRemoteModelProfile(hostID: $0.hostID, profileID: $0.profileID, displayName: $0.displayName, modelName: $0.modelName, revision: $0.revision)
            }
        } catch { throw MacRemoteHostError.invalidResponse }
    }
}

private nonisolated struct MacRemoteGenerationOverrides: Encodable, Sendable {
    struct Options: Encodable, Sendable {
        let topK: Int?; let presencePenalty, frequencyPenalty, repetitionPenalty: Double?
        let seed: MacSeedOverride?; let stop: [String]?
        var isEmpty: Bool { topK == nil && presencePenalty == nil && frequencyPenalty == nil && repetitionPenalty == nil && seed == nil && stop == nil }
        enum CodingKeys: String, CodingKey {
            case seed, stop, topK = "top_k", presencePenalty = "presence_penalty", frequencyPenalty = "frequency_penalty", repetitionPenalty = "repetition_penalty"
        }
        func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encodeIfPresent(topK, forKey: .topK); try c.encodeIfPresent(presencePenalty, forKey: .presencePenalty)
            try c.encodeIfPresent(frequencyPenalty, forKey: .frequencyPenalty); try c.encodeIfPresent(repetitionPenalty, forKey: .repetitionPenalty)
            try c.encodeIfPresent(stop, forKey: .stop)
            switch seed { case .none: break; case .clear: try c.encodeNil(forKey: .seed); case .value(let v): try c.encode(v, forKey: .seed) }
        }
    }
    let temperature, topP: Double?; let maxOutputTokens, maxContextTokens: Int?
    let samplingOverride: Bool?; let generationOptions: Options?
    init(_ value: MacConversationModelOverride?) {
        temperature = value?.temperature; topP = value?.topP
        maxOutputTokens = value?.maxOutputTokens; maxContextTokens = value?.maxContextLength
        samplingOverride = temperature != nil || topP != nil ? true : nil
        let options = Options(topK: value?.topK, presencePenalty: value?.presencePenalty, frequencyPenalty: value?.frequencyPenalty,
                              repetitionPenalty: value?.repetitionPenalty, seed: value?.seed,
                              stop: value?.stopSequences.map { $0.components(separatedBy: .newlines).filter { !$0.isEmpty } })
        generationOptions = options.isEmpty ? nil : options
    }
    enum CodingKeys: String, CodingKey {
        case temperature, topP = "top_p", maxOutputTokens = "max_output_tokens", maxContextTokens = "max_context_tokens"
        case samplingOverride = "sampling_override", generationOptions = "generation_options"
    }
}

nonisolated struct MacRemoteDefaultModelExpectation: Equatable, Sendable { let revision: Int64?; let profileID: String }

nonisolated struct MacRemoteModelIntent: Sendable {
    let hostID, profileID, tier: String
    let expectedRevision: UInt64
    let expectedDefault: MacRemoteDefaultModelExpectation?
    private let overrides: MacRemoteGenerationOverrides

    init(profile: MacRemoteModelProfile, tier: String, overrides: MacConversationModelOverride? = nil, expectedDefault: MacRemoteDefaultModelExpectation? = nil) throws {
        guard overrides?.wireProtocol == nil else {
            throw MacRemoteHostError.http(400, "The connected Host owns its model protocol. Remove the session protocol override before sending.")
        }
        guard ["concise", "balanced", "detailed"].contains(tier), expectedDefault == nil || expectedDefault?.profileID == profile.profileID else {
            throw MacRemoteHostError.invalidResponse
        }
        hostID = profile.hostID; profileID = profile.profileID; expectedRevision = profile.revision
        self.tier = tier; self.expectedDefault = expectedDefault; self.overrides = MacRemoteGenerationOverrides(overrides)
    }

    func payload() throws -> [String: Any] {
        ["profile_id": profileID, "expected_revision": expectedRevision, "tier": tier, "overrides": try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(overrides))]
    }
}

nonisolated enum MacRemoteModelPayload {
    static func apply(to payload: inout [String: Any], intent: MacRemoteModelIntent?, settings: [String: Any], expectedHostID: String?, executionBackend: String, modelID: String, modelProviderID: String?) throws {
        if executionBackend == "nola" {
            guard let intent else { throw MacRemoteHostError.http(400, "Select a model from the connected Host's model catalog before sending.") }
            let catalog = try MacRemoteModelCatalog.decode(settings: settings, expectedHostID: expectedHostID)
            guard let current = catalog.first(where: { $0.hostID == intent.hostID && $0.profileID == intent.profileID }), current.revision == intent.expectedRevision else {
                throw MacRemoteHostError.http(409, "The connected Host's model profile changed or was removed. Refresh the model catalog and select it again.")
            }
            if let expectedDefault = intent.expectedDefault {
                let snapshot = try MacRemoteModelCatalog.decodeSnapshot(settings: settings, expectedHostID: intent.hostID)
                guard snapshot.defaultRevision == expectedDefault.revision, snapshot.defaultResolution.profileID == expectedDefault.profileID else {
                    throw MacRemoteHostError.http(409, "The connected Host's default chat model changed or is unavailable. Refresh the model catalog before sending.")
                }
            }
            payload["expected_host_id"] = intent.hostID; payload["model_intent"] = try intent.payload()
        } else {
            guard intent == nil else { throw MacRemoteHostError.http(400, "Nola model intent cannot be sent to an external execution backend.") }
            if !modelID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                payload["execution_model"] = modelID
                if let modelProviderID, !modelProviderID.isEmpty { payload["execution_model_provider"] = modelProviderID }
            }
        }
    }
}

nonisolated struct MacRemoteResumeRequest {
    let conversationID, expectedRunID, expectedHostID, clientID: String
    func payload() throws -> [String: Any] {
        guard [conversationID, expectedRunID, expectedHostID, clientID].allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else { throw MacRemoteHostError.invalidResponse }
        return ["conversation_id": conversationID, "expected_run_id": expectedRunID, "expected_host_id": expectedHostID, "client_id": clientID]
    }
}

nonisolated struct MacRemoteHostConfiguration: Sendable {
    let baseURL: URL; let token: String; let expectedHostID: String?
    init(baseURL: URL, token: String, expectedHostID: String? = nil) {
        self.baseURL = baseURL; self.token = token
        let normalized = expectedHostID?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.expectedHostID = normalized.isEmpty ? nil : normalized
        NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: self.expectedHostID)
    }
}

nonisolated enum MacSavedHostReachability: String, Codable, Equatable, Sendable { case unknown, online, offline }

nonisolated struct MacSavedHostProbeResult: Equatable, Sendable {
    let hostID, transportLabel: String
    let reachability: MacSavedHostReachability
    let latencyMs, modelCount: Int?
    let workspaceRoot, defaultModelName: String?
}

nonisolated struct MacHostWorkspaceSettings: Decodable, Equatable, Sendable {
    private struct Identity: Decodable { let id: String }
    private enum CodingKeys: String, CodingKey {
        case host = "host_identity"
        case root = "default_workspace_dir"
        case shared = "shared_root_dirs"
        case scratch = "is_scratch_workspace"
        case configured = "allowed_dirs"
    }

    let hostID: String
    let defaultWorkspaceDir: String?
    let sharedRootDirs: [String]

    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        hostID = try fields.decode(Identity.self, forKey: .host).id
        let root = try fields.decode(String.self, forKey: .root)
        let scratch = try fields.decode(Bool.self, forKey: .scratch)
        defaultWorkspaceDir = scratch || root.isEmpty ? nil : root
        // Core includes the effective default in the accessible roots even when it
        // wasn't added as a separate share. Never send that implicit entry back.
        let configured = try fields.decode([String].self, forKey: .configured)
        let explicitRoot = !scratch && configured.contains(root)
        var seen = Set<String>()
        sharedRootDirs = try fields.decode([String].self, forKey: .shared).filter {
            ($0 != root || explicitRoot) && seen.insert($0).inserted
        }
    }
}

nonisolated enum MacHostWorkspaceChange: Sendable {
    case defaultDirectory(String?)
    case sharedDirectories([String])

    var fields: [String: Any] {
        switch self {
        case .defaultDirectory(let path): ["default_workspace_dir": path.map { $0 as Any } ?? NSNull()]
        case .sharedDirectories(let paths): ["shared_root_dirs": paths]
        }
    }
}

nonisolated struct MacRemoteHostConnectionReport: Equatable, Sendable {
    let hostID, displayName, origin, transportLabel: String
    let checkedAt: Date
    let messagingWorkerEnabled, isScratchWorkspace: Bool
    let messagingChannelCount, messagingConnectedCount, modelCount: Int
    let messagingManagementURL: URL?
    let workspaceRoot, defaultWorkspaceDir: String?
    let sharedRootDirs, recentWorkspaces: [String]
    let latencyMs: Int?

    init(
        hostID: String, displayName: String, origin: String, checkedAt: Date, messagingWorkerEnabled: Bool,
        messagingChannelCount: Int, messagingConnectedCount: Int, messagingManagementURL: URL?,
        workspaceRoot: String? = nil, defaultWorkspaceDir: String? = nil, sharedRootDirs: [String] = [],
        isScratchWorkspace: Bool = false, recentWorkspaces: [String] = [], modelCount: Int = 0,
        latencyMs: Int? = nil, transportLabel: String = "LAN"
    ) {
        self.hostID = hostID; self.displayName = displayName; self.origin = origin; self.checkedAt = checkedAt
        self.messagingWorkerEnabled = messagingWorkerEnabled; self.messagingChannelCount = messagingChannelCount
        self.messagingConnectedCount = messagingConnectedCount; self.messagingManagementURL = messagingManagementURL
        self.workspaceRoot = workspaceRoot; self.defaultWorkspaceDir = defaultWorkspaceDir
        self.sharedRootDirs = sharedRootDirs; self.isScratchWorkspace = isScratchWorkspace
        self.recentWorkspaces = recentWorkspaces; self.modelCount = modelCount; self.latencyMs = latencyMs; self.transportLabel = transportLabel
    }
}

nonisolated struct MacSavedRemoteHost: Identifiable, Codable, Equatable, Sendable {
    let id: String
    var hostID: String?
    var displayName: String
    var baseURLString: String
    var tlsCertificateSHA256: String?
    var lastConnectedAt: Date?
    var lastWorkspaceRoot: String?
    var lastModelCount: Int?
    var lastLatencyMs: Int?
    var lastTransportLabel: String?

    var transportLabel: String {
        if let stored = lastTransportLabel?.trimmingCharacters(in: .whitespacesAndNewlines), !stored.isEmpty {
            return stored
        }
        return Self.inferTransportLabel(for: URL(string: baseURLString))
    }

    static func inferTransportLabel(for url: URL?) -> String {
        guard let rawHost = url?.host?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(),
              !rawHost.isEmpty else { return "Direct" }
        let host = rawHost.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if host.hasSuffix(".ts.net") || host.contains("tailcat") || AppleRemoteHostURL.isTailcatCGNAT(host) { return "Tailcat" }
        if AppleRemoteHostURL.isLoopbackHost(host) || host.hasSuffix(".local") || AppleRemoteHostURL.isPrivateLANIPv4(host) || host.hasPrefix("169.254.") { return "LAN" }
        return "Direct"
    }

    init(
        id: String = UUID().uuidString.lowercased(),
        hostID: String? = nil,
        displayName: String,
        baseURLString: String,
        tlsCertificateSHA256: String? = nil,
        lastConnectedAt: Date? = nil,
        lastWorkspaceRoot: String? = nil,
        lastModelCount: Int? = nil,
        lastLatencyMs: Int? = nil,
        lastTransportLabel: String? = nil
    ) {
        self.id = id
        self.hostID = hostID
        self.displayName = displayName
        self.baseURLString = baseURLString
        self.tlsCertificateSHA256 = tlsCertificateSHA256
        self.lastConnectedAt = lastConnectedAt
        self.lastWorkspaceRoot = lastWorkspaceRoot
        self.lastModelCount = lastModelCount
        self.lastLatencyMs = lastLatencyMs
        self.lastTransportLabel = lastTransportLabel
    }
}

typealias MacRemoteWorkspaceDirectoryEntry = AppleRemoteWorkspaceDirectoryEntry
typealias MacRemoteWorkspaceDirectoryListing = AppleRemoteWorkspaceDirectoryListing

nonisolated func macRemoteHostControlPlaneURL(baseURL: URL, path: String) -> URL? {
    AppleRemoteHostURL.controlPlaneURL(baseURL: baseURL, path: path)
}

nonisolated enum MacRemoteHostConnectionState: Equatable, Sendable {
    case notConfigured
    case unverified
    case checking
    case connected(MacRemoteHostConnectionReport)
    case failed(String)

    static var initial: Self {
        MacRemoteHostConfigurationStore.shared.load() == nil ? .notConfigured : .unverified
    }

    var isConfigured: Bool {
        if case .notConfigured = self { return false }
        return true
    }
}

nonisolated struct MacPermissionInstruction: Codable, Hashable, Sendable {
    let permissionRequestID: String
    let instruction: String

    enum CodingKeys: String, CodingKey {
        case permissionRequestID = "permission_request_id"
        case instruction
    }

    static func decode(_ value: Any?) -> [Self]? {
        guard let value else { return [] }
        guard let records = value as? [[String: Any]],
              records.allSatisfy({ Set($0.keys) == ["permission_request_id", "instruction"] }),
              let data = try? JSONSerialization.data(withJSONObject: records),
              let decoded = try? AppleJSONCodec.decoder.decode([Self].self, from: data),
              decoded.allSatisfy({ !$0.permissionRequestID.isEmpty && !$0.instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else { return nil }
        return decoded
    }
}

/// Current Core descriptor captured with the exact permission challenge. A Run's
/// initial catalog is not the complete set after an approved MCP activation.
nonisolated struct MacRemotePermissionToolEvidence: Hashable, Sendable {
    let catalogRevision: UInt64
    let toolID: String
    let schemaData: Data

    static func decode(_ value: Any?, toolName: String) -> Self? {
        typealias Wire = MacRemoteHostToolPlan.PermissionEvidence
        guard let value, JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value),
              let wire = try? AppleJSONCodec.decoder.decode(Wire.self, from: data),
              wire.tool.tool_id == toolName, !toolName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              toolName.utf8.count <= 512,
              !toolName.unicodeScalars.contains(where: { $0.value <= 0x1f || (0x7f...0x9f).contains($0.value) }),
              wire.tool.route == "agent_host", let schema = try? AppleJSONCodec.encoder.encode(wire.tool.schema),
              let object = try? JSONSerialization.jsonObject(with: schema) as? [String: Any],
              object["type"] as? String == "function", let function = object["function"] as? [String: Any],
              function["name"] as? String == toolName, function["parameters"] is [String: Any],
              let canonical = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]) else { return nil }
        return Self(catalogRevision: wire.catalog_revision, toolID: toolName, schemaData: canonical)
    }
}

nonisolated struct MacRemotePermissionRequest: Identifiable, Hashable, Sendable {
    struct PresentationIdentity: Hashable, Sendable {
        let hostID, clientID, sessionID, requestID, nonce: String
        let callID: String?
    }

    var presentationIdentity: PresentationIdentity {
        PresentationIdentity(hostID: hostID, clientID: clientID, sessionID: sessionID, requestID: id, nonce: nonce, callID: callID)
    }
    var isDelegatedSubagentRequest: Bool {
        !(taskID ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !(subagentName ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    var canApprove: Bool { safeReviewText?.isEmpty != true }

    static let supportedProtocolVersion = 1
    let id, nonce, hostID, clientID, sessionID, toolName, arguments, reason, message: String
    let allowConversation, allowsIntervention: Bool
    let safeReviewText, callID, policyDigest, manifestDigest, taskID, subagentName, suggestedPrefix: String?
    /// Several lines written by Core for people, such as the tasks handed to other agents.
    let summary: String?
    let protocolVersion: Int?
    let expiresAt, manifestValidUntilMs: Int64?
    let permissionInstructions: [MacPermissionInstruction]
    let toolCatalogEvidence: MacRemotePermissionToolEvidence?
    let mcpDescriptorData: Data?

    init(
        id: String, allowConversation: Bool, protocolVersion: Int?, nonce: String, hostID: String, clientID: String,
        sessionID: String, toolName: String, arguments: String, permissionInstructions: [MacPermissionInstruction] = [],
        supportsIntervention: Bool? = nil, callID: String? = nil, reason: String, message: String, expiresAt: Int64?,
        policyDigest: String? = nil, manifestDigest: String? = nil, manifestValidUntilMs: Int64? = nil,
        toolCatalogEvidence: MacRemotePermissionToolEvidence? = nil, safeReviewText: String? = nil,
        mcpDescriptorData: Data? = nil, taskID: String? = nil, subagentName: String? = nil, suggestedPrefix: String? = nil,
        targetPreview: String? = nil
    ) {
        self.id = id; self.allowConversation = allowConversation; self.safeReviewText = safeReviewText
        self.protocolVersion = protocolVersion; self.nonce = nonce; self.hostID = hostID; self.clientID = clientID
        self.sessionID = sessionID; self.toolName = toolName; self.arguments = arguments
        self.permissionInstructions = permissionInstructions; self.allowsIntervention = !nonce.hasPrefix("v2-") && supportsIntervention == true
        self.callID = callID; self.reason = reason; self.message = message; self.expiresAt = expiresAt
        self.policyDigest = policyDigest; self.manifestDigest = manifestDigest; self.manifestValidUntilMs = manifestValidUntilMs
        self.toolCatalogEvidence = toolCatalogEvidence; self.mcpDescriptorData = mcpDescriptorData
        self.taskID = taskID; self.subagentName = subagentName; self.suggestedPrefix = suggestedPrefix
        summary = ApplePermissionSummary.lines(targetPreview, tool: toolName)
    }

    func decision(allow: Bool, scope: MacPermissionGrantScope = .once) -> MacRemotePermissionDecision {
        MacRemotePermissionDecision(protocolVersion: protocolVersion, nonce: nonce, requestID: id, hostID: hostID, clientID: clientID,
                                    sessionID: sessionID, toolName: toolName, policyDigest: policyDigest, manifestDigest: manifestDigest,
                                    resolution: .authorization(allow: allow, scope: scope))
    }

    func instructionDecision(_ instruction: String) throws -> MacRemotePermissionDecision {
        guard allowsIntervention else { throw MacPermissionInstructionError.unsupported }
        let text = instruction.trimmingCharacters(in: .whitespacesAndNewlines)
        let total = permissionInstructions.reduce(id.utf8.count + text.utf8.count) { $0 + $1.permissionRequestID.utf8.count + $1.instruction.utf8.count }
        guard !text.isEmpty, text.utf8.count <= 4096, permissionInstructions.count < 16, total <= 16384 else {
            throw MacPermissionInstructionError.invalidInstruction
        }
        return MacRemotePermissionDecision(protocolVersion: protocolVersion, nonce: nonce, requestID: id, hostID: hostID, clientID: clientID,
                                           sessionID: sessionID, toolName: toolName, policyDigest: policyDigest, manifestDigest: manifestDigest,
                                           resolution: .provideInstruction(text))
    }
}

nonisolated enum MacPermissionResolution: Sendable {
    case authorization(allow: Bool, scope: MacPermissionGrantScope)
    case provideInstruction(String)

    var isAllowed: Bool { if case .authorization(allow: true, scope: _) = self { return true }; return false }

    var payload: [String: Any] {
        switch self {
        case .authorization(let allow, let scope):
            let decision = !allow ? "deny" : (scope == .once ? "allow_once" : (scope == .conversation ? "allow_conversation" : "allow_always"))
            return ["type": "authorization", "decision": decision]
        case .provideInstruction(let instruction):
            return ["type": "intervention", "intervention": ["type": "provide_instruction", "instruction": instruction]]
        }
    }
}

nonisolated enum MacPermissionInstructionError: LocalizedError {
    case invalidInstruction, noPendingRequest, unsupported
    var errorDescription: String? {
        switch self {
        case .invalidInstruction: String(localized: "Enter guidance within the remaining permission guidance limit.", table: "Chat")
        case .noPendingRequest: String(localized: "The permission request is no longer pending.")
        case .unsupported: String(localized: "This host does not support permission guidance.", table: "Chat")
        }
    }
}

nonisolated struct MacRemoteTaskProjectionEvent: Sendable {
    let conversationID: String; let cursor: Int64
    let projection: AgentCoreTaskProjection?; var items: [AppleHostTaskListItem]? = nil

    static func decode(_ object: [String: Any], expectedConversationID: String) throws -> Self? {
        guard let type = object["type"] as? String, ["task_projection", "conversation_removed", "task_stream_checkpoint"].contains(type) else { return nil }
        guard let owner = object["conversationId"] as? String ?? object["conversation_id"] as? String,
              owner == expectedConversationID, object["conversation_id"].map({ $0 as? String == owner }) != false,
              let rawCursor = object["cursor"] else { throw MacRemoteHostError.invalidResponse }
        let cursor = try AppleJSONCodec.decoder.decode(Int64.self, from: JSONSerialization.data(withJSONObject: rawCursor, options: .fragmentsAllowed))
        guard cursor >= 0 else { throw MacRemoteHostError.invalidResponse }
        if type == "conversation_removed" { throw MacRemoteHostError.http(404, "") }
        guard let payload = object["taskProjection"] as? [String: Any] else { return Self(conversationID: owner, cursor: cursor, projection: nil) }
        if let items = try AppleHostTaskListItem.decode(payload, conversationID: owner) { return Self(conversationID: owner, cursor: cursor, projection: nil, items: items) }
        let projection = try AppleJSONCodec.decoder.decode(AgentCoreTaskProjection.self, from: JSONSerialization.data(withJSONObject: payload))
        let owners = Set(projection.tasks.values.map(\.ownerSessionId))
        guard owners.count <= 1, Set(projection.order) == Set(projection.tasks.keys),
              projection.order.count == projection.tasks.count, projection.tasks.allSatisfy({ $0.key == $0.value.id }),
              payload["session_id"].map({ ($0 as? String).map { owners.isEmpty || owners.contains($0) } ?? false }) != false else { throw MacRemoteHostError.invalidResponse }
        return Self(conversationID: owner, cursor: cursor, projection: projection)
    }
}

nonisolated enum MacPermissionGrantScope: String, Sendable {
    case once, conversation, always
    var wireScope: String { switch self { case .once: "once"; case .conversation: "session"; case .always: "always" } }
}

nonisolated enum MacPermissionMode: String, CaseIterable, Identifiable, Codable, Sendable {
    case workspaceAuto = "workspace_auto", cautious, allowAll = "allow_all"
    var id: String { rawValue }
    var permissionProfile: String { rawValue }
    var networkPolicy: String { self == .allowAll ? "allow" : "ask" }
    var autoApprovesReversibleWork: Bool { true }
    var title: String {
        switch self {
        case .workspaceAuto: String(localized: "Workspace Auto", table: "Permissions")
        case .cautious: String(localized: "Cautious", table: "Permissions")
        case .allowAll: String(localized: "Allow All")
        }
    }
    var detail: String {
        switch self {
        case .workspaceAuto: String(localized: "Auto-allow inside workspace sandbox; ask for sensitive paths, destructive commands, or actions outside the workspace.", table: "Permissions")
        case .cautious: String(localized: "Confirm deletion, overwrites, sensitive data access, outgoing content, and new connections. Ordinary reads and new files proceed.", table: "Permissions")
        case .allowAll: String(localized: "No Nola approval prompts in this conversation. System permissions still apply.", table: "Permissions")
        }
    }
    private var rank: Int { switch self { case .cautious: 0; case .workspaceAuto: 1; case .allowAll: 2 } }
    func permitsResuming(frozen: Self) -> Bool { rank >= frozen.rank }
    static func configured(_ value: String?) throws -> Self {
        guard let value else { return .workspaceAuto }
        guard let mode = Self(rawValue: value) else {
            throw DecodingError.dataCorrupted(.init(codingPath: [], debugDescription: "Permission mode must be workspace_auto, cautious, or allow_all."))
        }
        return mode
    }
}

nonisolated struct MacRemotePermissionDecision: Sendable {
    let protocolVersion: Int?
    let nonce, requestID, hostID, clientID, sessionID, toolName: String
    let policyDigest, manifestDigest: String?
    let resolution: MacPermissionResolution

    var payload: [String: Any] {
        var value: [String: Any] = ["nonce": nonce, "request_id": requestID, "host_id": hostID, "client_id": clientID,
                                    "session_id": sessionID, "tool_name": toolName, "resolution": resolution.payload]
        if let protocolVersion { value["protocol_version"] = protocolVersion }
        return value
    }
}

enum MacRemoteHostError: LocalizedError {
    case notConfigured, invalidResponse, invalidEnvelope, transportInterrupted
    case http(Int, String)

    var errorDescription: String? {
        switch self {
        case .notConfigured: return String(localized: "Configure a connected host in Settings before using this execution location.")
        case .invalidResponse: return String(localized: "The connected host returned an invalid response.")
        case .invalidEnvelope: return String(localized: "The connected host returned an invalid encrypted event.")
        case .transportInterrupted: return String(localized: "The Nola Server stream ended before the run reached a terminal state.")
        case .http(let status, let message):
            if let canonical = AppleCanonicalError.decodeFromErrorPayload(Data(message.utf8)),
               !canonical.userMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return canonical.userMessage }
            return message.isEmpty ? String(format: String(localized: "Connected host returned HTTP %d."), status) : message
        }
    }
}

nonisolated struct MacRemoteExecutionBackend: Identifiable, Hashable, Sendable, Codable {
    typealias Capabilities = AppleExecutionBackendCapabilities
    typealias Model = AppleExecutionBackendModel
    typealias UsageQuota = AppleExecutionBackendUsageQuota

    let id: String
    let displayName: String
    let availability: String
    let available: Bool?
    let version: String?
    let diagnostic: String?
    let installCommands: [String]
    let models: [Model]
    let defaultModelID: String?
    let defaultReasoningEffort: String?
    let capabilities: Capabilities?
    let usageQuota: UsageQuota?

    var isAvailable: Bool { availability == "available" || available == true }

    private enum CodingKeys: String, CodingKey {
        case id, displayName = "display_name", availability, available, version, diagnostic
        case installCommands = "install_commands", models, capabilities
        case defaultModelID = "default_model_id", defaultReasoningEffort = "default_reasoning_effort"
        case usageQuota = "usage_quota"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let id = try c.decode(String.self, forKey: .id)
        let available = try? c.decodeIfPresent(Bool.self, forKey: .available)
        let availability = (try? c.decodeIfPresent(String.self, forKey: .availability)) ?? (available == true ? "available" : "unavailable")
        self.init(
            id: id, displayName: (try? c.decodeIfPresent(String.self, forKey: .displayName)) ?? id,
            availability: availability, available: available,
            version: try? c.decodeIfPresent(String.self, forKey: .version),
            diagnostic: try? c.decodeIfPresent(String.self, forKey: .diagnostic),
            installCommands: AppleLossyDecoding.installCommands(c, .installCommands),
            models: AppleLossyDecoding.array(Model.self, from: c, forKey: .models),
            defaultModelID: try? c.decodeIfPresent(String.self, forKey: .defaultModelID),
            defaultReasoningEffort: try? c.decodeIfPresent(String.self, forKey: .defaultReasoningEffort),
            capabilities: try? c.decodeIfPresent(Capabilities.self, forKey: .capabilities),
            usageQuota: try? c.decodeIfPresent(UsageQuota.self, forKey: .usageQuota)
        )
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(displayName, forKey: .displayName)
        try c.encode(availability, forKey: .availability)
        try c.encodeIfPresent(available, forKey: .available)
        try c.encodeIfPresent(version, forKey: .version)
        try c.encodeIfPresent(diagnostic, forKey: .diagnostic)
        try c.encode(installCommands, forKey: .installCommands)
        try c.encode(models, forKey: .models)
        try c.encodeIfPresent(defaultModelID, forKey: .defaultModelID)
        try c.encodeIfPresent(defaultReasoningEffort, forKey: .defaultReasoningEffort)
        try c.encodeIfPresent(capabilities, forKey: .capabilities)
        try c.encodeIfPresent(usageQuota, forKey: .usageQuota)
    }

    init(
        id: String, displayName: String, availability: String, available: Bool? = nil,
        version: String?, diagnostic: String?, installCommands: [String] = [], models: [Model] = [],
        defaultModelID: String? = nil, defaultReasoningEffort: String? = nil,
        capabilities: Capabilities? = nil, usageQuota: UsageQuota? = nil
    ) {
        self.id = id; self.displayName = displayName; self.availability = availability; self.available = available
        self.version = version; self.diagnostic = diagnostic; self.installCommands = installCommands; self.models = models
        self.defaultModelID = defaultModelID; self.defaultReasoningEffort = defaultReasoningEffort
        self.capabilities = capabilities; self.usageQuota = usageQuota
    }

    func withUsageQuota(_ usageQuota: UsageQuota?) -> MacRemoteExecutionBackend {
        MacRemoteExecutionBackend(
            id: id,
            displayName: displayName,
            availability: availability,
            available: available,
            version: version,
            diagnostic: diagnostic,
            installCommands: installCommands,
            models: models,
            defaultModelID: defaultModelID,
            defaultReasoningEffort: defaultReasoningEffort,
            capabilities: capabilities,
            usageQuota: usageQuota
        )
    }
}

extension AppleExecutionBackendUsageQuota: Encodable {
    private enum EncodingKeys: String, CodingKey {
        case available, source, allowed, unlimited, summary, error
        case planType = "plan_type", limitReached = "limit_reached", usedPercent = "used_percent"
        case remainingPercent = "remaining_percent", windowSeconds = "window_seconds"
        case resetAfterSeconds = "reset_after_seconds", hasCredits = "has_credits", creditsBalance = "credits_balance"
    }

    public nonisolated func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: EncodingKeys.self)
        try c.encode(available, forKey: .available)
        try c.encodeIfPresent(source, forKey: .source)
        try c.encodeIfPresent(planType, forKey: .planType)
        try c.encodeIfPresent(allowed, forKey: .allowed)
        try c.encodeIfPresent(limitReached, forKey: .limitReached)
        try c.encodeIfPresent(usedPercent, forKey: .usedPercent)
        try c.encodeIfPresent(remainingPercent, forKey: .remainingPercent)
        try c.encodeIfPresent(windowSeconds, forKey: .windowSeconds)
        try c.encodeIfPresent(resetAfterSeconds, forKey: .resetAfterSeconds)
        try c.encodeIfPresent(hasCredits, forKey: .hasCredits)
        try c.encodeIfPresent(unlimited, forKey: .unlimited)
        try c.encodeIfPresent(creditsBalance, forKey: .creditsBalance)
        try c.encodeIfPresent(summary, forKey: .summary)
        try c.encodeIfPresent(error, forKey: .error)
    }
}

extension AppleExecutionBackendCapabilities: Encodable {
    private enum EncodingKeys: String, CodingKey {
        case streamsText = "streams_text", streamsReasoning = "streams_reasoning", streamsTools = "streams_tools"
        case supportsResume = "supports_resume", supportsCancel = "supports_cancel", supportsPermissionBridge = "supports_permission_bridge"
    }

    public nonisolated func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: EncodingKeys.self)
        try c.encode(streamsText, forKey: .streamsText)
        try c.encode(streamsReasoning, forKey: .streamsReasoning)
        try c.encode(streamsTools, forKey: .streamsTools)
        try c.encode(supportsResume, forKey: .supportsResume)
        try c.encode(supportsCancel, forKey: .supportsCancel)
        try c.encode(supportsPermissionBridge, forKey: .supportsPermissionBridge)
    }
}

extension AppleExecutionBackendModel: Encodable {
    private enum EncodingKeys: String, CodingKey {
        case id, displayName = "display_name", providerID = "provider_id"
        case reasoningEfforts = "reasoning_efforts", defaultReasoningEffort = "default_reasoning_effort", contextWindow = "context_window"
    }

    public nonisolated func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: EncodingKeys.self)
        try c.encode(id, forKey: .id)
        try c.encode(displayName, forKey: .displayName)
        try c.encodeIfPresent(providerID, forKey: .providerID)
        try c.encode(reasoningEfforts, forKey: .reasoningEfforts)
        try c.encodeIfPresent(defaultReasoningEffort, forKey: .defaultReasoningEffort)
        try c.encodeIfPresent(contextWindow, forKey: .contextWindow)
    }
}

nonisolated func macRemoteHostUserFacingError(_ error: Error) -> String {
    if let tailcatMessage = NolaTailcatTransport.userFacingErrorMessage(for: error) {
        return tailcatMessage
    }
    if let urlError = error as? URLError {
        switch urlError.code {
        case .timedOut:
            return String(localized: "mac.host.error.timeout")
        case .cannotFindHost, .cannotConnectToHost, .networkConnectionLost,
             .notConnectedToInternet, .dnsLookupFailed, .secureConnectionFailed:
            return String(localized: "mac.host.error.unreachable")
        default:
            break
        }
    }
    if case MacRemoteHostError.http(let status, _) = error {
        if status == 401 || status == 403 {
            return String(localized: "mac.host.error.unauthorized")
        }
        return String(
            format: String(localized: "mac.host.error.http"),
            locale: .current,
            status
        )
    }
    return error.localizedDescription
}

nonisolated final class MacRemoteHostConfigurationStore: @unchecked Sendable {
    static let shared = MacRemoteHostConfigurationStore()
    private static let logger = os.Logger(subsystem: "com.gaojc.Nola.mac", category: "MacRemoteHostConfigurationStore")

    private let keychainService = "com.gaojc.Nola.mac.connected-host"
    private let legacyKeychainAccount = "access-token"
    private let savedHostsKey = "nola.mac.remoteHosts.v1"
    private let activeHostIDKey = "nola.mac.remoteHosts.activeID.v1"

    fileprivate let applicationPort: MacApplicationPort
    private let userDefaults: UserDefaults
    private let usesEphemeralCredentials: Bool
    private let syncsWithApplicationPort: Bool
    private let testCredentialLock = NSLock()
    private let configurationLock = NSRecursiveLock()
    private var testTokens: [String: String] = [:]

    init(
        applicationPort: MacApplicationPort = MacApplicationPort.shared,
        userDefaults: UserDefaults = .standard,
        usesEphemeralCredentials: Bool = MacProcessRuntimePolicy.usesEphemeralCredentials,
        syncsWithApplicationPort: Bool? = nil
    ) {
        self.applicationPort = applicationPort
        self.userDefaults = userDefaults
        self.usesEphemeralCredentials = usesEphemeralCredentials
        self.syncsWithApplicationPort = syncsWithApplicationPort ?? (userDefaults === UserDefaults.standard)
    }

    var isConfigured: Bool {
        configurationLock.withLock {
            guard let host = activeSavedHostLocked(), let scheme = URL(string: host.baseURLString)?.scheme?.lowercased() else { return false }
            return scheme == "http" || scheme == "https"
        }
    }

    func load() -> MacRemoteHostConfiguration? {
        configurationLock.withLock { activeSavedHostLocked().flatMap(configurationLocked(for:)) }
    }

    func configuration(for id: String) -> MacRemoteHostConfiguration? {
        configurationLock.withLock { decodeSavedHostsLocked().first(where: { $0.id == id }).flatMap(configurationLocked(for:)) }
    }

    func configuration(sourceHostID: String) -> MacRemoteHostConfiguration? {
        configurationLock.withLock {
            decodeSavedHostsLocked().first(where: { $0.hostID == sourceHostID }).flatMap(configurationLocked(for:))
        }
    }

    func listSavedHosts() -> [MacSavedRemoteHost] { configurationLock.withLock { decodeSavedHostsLocked() } }

    func activeHostID() -> String? {
        configurationLock.withLock {
            guard let id = userDefaults.string(forKey: activeHostIDKey), decodeSavedHostsLocked().contains(where: { $0.id == id }) else { return nil }
            return id
        }
    }

    @discardableResult
    func upsertHost(_ configuration: MacRemoteHostConfiguration, displayName: String? = nil, tlsCertificateSHA256: String? = nil, makeActive: Bool = true) throws -> MacSavedRemoteHost {
        try configurationLock.withLock {
            let normalizedURL = configuration.baseURL.absoluteString.trimmingCharacters(in: .whitespacesAndNewlines)
            let normalizedToken = configuration.token.trimmingCharacters(in: .whitespacesAndNewlines)
            let effectiveHostID = configuration.expectedHostID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
            let trimmedName = displayName?.trimmingCharacters(in: .whitespacesAndNewlines)
            let previousActive = activeSavedHostLocked()

            var hosts = decodeSavedHostsLocked()
            let existingIndex = hosts.firstIndex { existing in
                if let effectiveHostID, existing.hostID == effectiveHostID { return true }
                return AppleHostConnectionSetup.endpoint(existing.baseURLString).map { AppleHostConnectionSetup.sameEndpoint($0, configuration.baseURL) } ?? false
            }

            let replaced = existingIndex.map { hosts[$0] }
            let targetHost: MacSavedRemoteHost
            if let idx = existingIndex {
                var updated = hosts[idx]
                if let effectiveHostID { updated.hostID = effectiveHostID }
                if let trimmedName, !trimmedName.isEmpty { updated.displayName = trimmedName }
                updated.baseURLString = normalizedURL
                if let tlsCertificateSHA256 { updated.tlsCertificateSHA256 = tlsCertificateSHA256 }
                updated.lastConnectedAt = Date()
                hosts[idx] = updated; targetHost = updated
            } else {
                let created = MacSavedRemoteHost(
                    id: UUID().uuidString.lowercased(), hostID: effectiveHostID,
                    displayName: (trimmedName?.isEmpty == false) ? trimmedName! : (configuration.baseURL.host ?? normalizedURL),
                    baseURLString: normalizedURL, tlsCertificateSHA256: tlsCertificateSHA256, lastConnectedAt: Date()
                )
                hosts.append(created); targetHost = created
            }

            let encoded = try AppleJSONCodec.encoder.encode(hosts)
            let shouldActivate = makeActive || previousActive == nil || previousActive?.id == targetHost.id
            try commitCredentialLocked(normalizedToken, account: tokenKey(for: targetHost.id)) {
                if shouldActivate, syncsWithApplicationPort {
                    try syncLegacyConfigurationLocked(host: targetHost, token: normalizedToken, replacing: previousActive)
                }
            }
            // Publish the new endpoint only after both credentials and Core have committed.
            userDefaults.set(encoded, forKey: savedHostsKey)
            if shouldActivate { userDefaults.set(targetHost.id, forKey: activeHostIDKey) }
            // Inactive hosts also register a transport when the roster probes them.
            unregisterTransportLocked(replaced, unlessUsing: configuration.baseURL)
            if shouldActivate, previousActive?.id != replaced?.id {
                unregisterTransportLocked(previousActive, unlessUsing: configuration.baseURL)
            }
            NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            return targetHost
        }
    }

    @discardableResult
    func selectActiveHost(id: String) -> Bool {
        configurationLock.withLock {
            guard let selected = decodeSavedHostsLocked().first(where: { $0.id == id }),
                  let url = AppleHostConnectionSetup.endpoint(selected.baseURLString),
                  let token = loadTokenForHostLocked(selected) else { return false }
            let previousActive = activeSavedHostLocked()
            if syncsWithApplicationPort {
                do { try syncLegacyConfigurationLocked(host: selected, token: token, replacing: previousActive) }
                catch { return false }
            }
            userDefaults.set(selected.id, forKey: activeHostIDKey)
            unregisterTransportLocked(previousActive, unlessUsing: url)
            NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            return true
        }
    }

    @discardableResult
    func renameHost(id: String, name: String) -> Bool {
        configurationLock.withLock {
            let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
            var hosts = decodeSavedHostsLocked()
            guard !trimmed.isEmpty, let index = hosts.firstIndex(where: { $0.id == id }) else { return false }
            hosts[index].displayName = trimmed
            guard (try? encodeSavedHostsLocked(hosts)) != nil else { return false }
            NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            return true
        }
    }

    @discardableResult
    func removeHost(id: String) -> Bool {
        configurationLock.withLock {
            var hosts = decodeSavedHostsLocked()
            guard let index = hosts.firstIndex(where: { $0.id == id }) else { return false }
            let removed = hosts.remove(at: index)
            let wasActive = userDefaults.string(forKey: activeHostIDKey) == id
            do {
                let encoded = try AppleJSONCodec.encoder.encode(hosts)
                try commitCredentialLocked("", account: tokenKey(for: removed.id)) {
                    guard wasActive, syncsWithApplicationPort else { return }
                    if let next = hosts.first {
                        let token = try loadToken(account: tokenKey(for: next.id)) ?? ""
                        try syncLegacyConfigurationLocked(host: next, token: token)
                    } else {
                        try clearLegacyConfigurationLocked()
                    }
                }
                userDefaults.set(encoded, forKey: savedHostsKey)
                if wasActive { userDefaults.set(hosts.first?.id, forKey: activeHostIDKey) }
            } catch {
                Self.logger.error("Failed to remove saved host: \(error.localizedDescription, privacy: .private)")
                return false
            }
            if let removedURL = URL(string: removed.baseURLString) { NolaTailcatTransport.unregister(baseURL: removedURL) }
            NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            return true
        }
    }

    func updateHostMetadata(id: String, workspaceRoot: String?, modelCount: Int?, latencyMs: Int? = nil, transportLabel: String? = nil) {
        configurationLock.withLock {
            var hosts = decodeSavedHostsLocked()
            guard let index = hosts.firstIndex(where: { $0.id == id }) else { return }
            if let workspaceRoot { hosts[index].lastWorkspaceRoot = workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty }
            if let modelCount { hosts[index].lastModelCount = modelCount }
            if let latencyMs { hosts[index].lastLatencyMs = latencyMs }
            if let label = transportLabel?.trimmingCharacters(in: .whitespacesAndNewlines), !label.isEmpty { hosts[index].lastTransportLabel = label }
            hosts[index].lastConnectedAt = Date()
            _ = try? encodeSavedHostsLocked(hosts)
        }
    }

    func configurationForDraft(url: URL, enteredToken: String, importedIdentity: String? = nil) throws -> MacRemoteHostConfiguration? {
        try configurationLock.withLock {
            let entered = enteredToken.trimmingCharacters(in: .whitespacesAndNewlines)
            guard AppleHostConnectionSetup.endpoint(url.absoluteString) != nil else { return nil }
            let matchingSavedHost = decodeSavedHostsLocked().first { host in
                AppleHostConnectionSetup.endpoint(host.baseURLString).map { AppleHostConnectionSetup.sameEndpoint(url, $0) } ?? false
            }
            let savedIdentity = matchingSavedHost?.hostID
            if let savedIdentity, !savedIdentity.isEmpty, let importedIdentity, savedIdentity != importedIdentity {
                throw MacCoreToolPolicyError.invalidManifest(String(localized: "The Nola Server identity changed. Remove it and pair again before continuing.", table: "ServerCenter"))
            }
            let token: String
            if entered.isEmpty {
                guard let matched = matchingSavedHost, let saved = loadTokenForHostLocked(matched), !saved.isEmpty else { return nil }
                token = saved
            } else { token = entered }
            return MacRemoteHostConfiguration(baseURL: url, token: token, expectedHostID: importedIdentity ?? savedIdentity)
        }
    }

    func displayValues() -> (url: String, token: String, hostID: String) {
        configurationLock.withLock {
            guard let host = activeSavedHostLocked() else { return ("", "", "") }
            return (host.baseURLString, loadTokenForHostLocked(host) ?? "", host.hostID ?? "")
        }
    }

    func save(url: String, token: String, hostID: String? = nil) throws {
        try configurationLock.withLock {
            let normalized = url.trimmingCharacters(in: .whitespacesAndNewlines)
            if normalized.isEmpty {
                if let active = activeSavedHostLocked() {
                    guard removeHost(id: active.id) else { throw ConfigurationError.secureStorageFailed }
                } else if syncsWithApplicationPort {
                    try clearLegacyConfigurationLocked()
                    NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
                }
                return
            }
            guard let parsedURL = URL(string: normalized) else { throw ConfigurationError.invalidEncodedState }
            _ = try upsertHost(MacRemoteHostConfiguration(baseURL: parsedURL, token: token.trimmingCharacters(in: .whitespacesAndNewlines), expectedHostID: hostID?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty), makeActive: true)
        }
    }

    func clientID() throws -> String {
        try configurationLock.withLock {
            let existing = try storedConfiguration()
            if let id = existing?.clientID, !id.isEmpty { return id }
            let generated = UUID().uuidString.lowercased()
            try put(Configuration(schemaVersion: 1, url: existing?.url ?? "", hostID: existing?.hostID, clientID: generated), in: applicationPort)
            return generated
        }
    }

    private func tokenKey(for id: String) -> String { "access-token-\(id)" }
    private func decodeSavedHostsLocked() -> [MacSavedRemoteHost] {
        userDefaults.data(forKey: savedHostsKey).flatMap { try? AppleJSONCodec.decoder.decode([MacSavedRemoteHost].self, from: $0) } ?? []
    }
    private func encodeSavedHostsLocked(_ hosts: [MacSavedRemoteHost]) throws { userDefaults.set(try AppleJSONCodec.encoder.encode(hosts), forKey: savedHostsKey) }
    private func activeSavedHostLocked() -> MacSavedRemoteHost? {
        userDefaults.string(forKey: activeHostIDKey).flatMap { id in decodeSavedHostsLocked().first(where: { $0.id == id }) }
    }
    private func unregisterTransportLocked(_ previous: MacSavedRemoteHost?, unlessUsing endpoint: URL) {
        guard let previous, let url = URL(string: previous.baseURLString),
              let origin = NolaTailcatTransport.origin(url),
              origin.absoluteString != NolaTailcatTransport.origin(endpoint)?.absoluteString else { return }
        NolaTailcatTransport.unregister(baseURL: origin)
    }
    private func loadTokenForHostLocked(_ host: MacSavedRemoteHost) -> String? {
        do {
            if let token = try loadToken(account: tokenKey(for: host.id)), !token.isEmpty { return token }
            // The shared account is a mirror of exactly one active endpoint, never a default credential.
            guard syncsWithApplicationPort, userDefaults.string(forKey: activeHostIDKey) == host.id,
                  let hostID = host.hostID, !hostID.isEmpty,
                  let stored = try storedConfiguration(), stored.hostID == hostID,
                  let savedURL = AppleHostConnectionSetup.endpoint(host.baseURLString),
                  let storedURL = AppleHostConnectionSetup.endpoint(stored.url),
                  AppleHostConnectionSetup.sameEndpoint(savedURL, storedURL),
                  let token = try loadToken(account: legacyKeychainAccount), !token.isEmpty else { return nil }
            return token
        } catch { return nil }
    }
    private func configurationLocked(for host: MacSavedRemoteHost) -> MacRemoteHostConfiguration? {
        guard let url = URL(string: host.baseURLString), let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let token = loadTokenForHostLocked(host), !token.isEmpty else { return nil }
        return MacRemoteHostConfiguration(baseURL: url, token: token, expectedHostID: host.hostID)
    }
    private func commitCredentialLocked(_ token: String, account: String, persist: () throws -> Void) throws {
        // A failed Keychain read must never be treated as an absent item during rollback.
        let previous = try loadToken(account: account) ?? ""
        guard previous != token else { return try persist() }
        try saveToken(token, account: account)
        do { try persist() }
        catch {
            try saveToken(previous, account: account)
            throw error
        }
    }
    private func syncLegacyConfigurationLocked(host: MacSavedRemoteHost, token: String, replacing previous: MacSavedRemoteHost? = nil) throws {
        let stored = try storedConfiguration()
        // An active host may have only the verified mirror left. Preserve that credential before switching.
        if let previous, previous.id != host.id, try loadToken(account: tokenKey(for: previous.id)) == nil,
           let oldToken = loadTokenForHostLocked(previous) {
            try saveToken(oldToken, account: tokenKey(for: previous.id))
        }
        try commitCredentialLocked(token, account: legacyKeychainAccount) {
            try put(Configuration(schemaVersion: 1, url: host.baseURLString, hostID: host.hostID, clientID: stored?.clientID), in: applicationPort)
        }
    }
    private func clearLegacyConfigurationLocked() throws {
        try commitCredentialLocked("", account: legacyKeychainAccount) {
            _ = try applicationPort.deleteProductSetting(key: MacProductSettingKeys.connectedHostConfiguration)
        }
    }
    private func storedConfiguration() throws -> Configuration? {
        guard let setting = try applicationPort.productSetting(key: MacProductSettingKeys.connectedHostConfiguration) else { return nil }
        guard let data = setting.valueJSON.data(using: .utf8),
              let value = try? AppleJSONCodec.decoder.decode(Configuration.self, from: data), value.schemaVersion == 1 else {
            throw ConfigurationError.invalidEncodedState
        }
        return value
    }
    private func put(_ configuration: Configuration, in store: MacApplicationPort) throws {
        guard let valueJSON = String(data: try AppleJSONCodec.encoder.encode(configuration), encoding: .utf8) else { throw ConfigurationError.invalidEncodedState }
        _ = try store.putProductSetting(key: MacProductSettingKeys.connectedHostConfiguration, valueJSON: valueJSON, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
    }

    private struct Configuration: Codable { let schemaVersion: Int; let url: String; let hostID, clientID: String? }
    private enum ConfigurationError: LocalizedError {
        case invalidEncodedState, secureStorageFailed
        var errorDescription: String? {
            self == .invalidEncodedState ? "The connected-host configuration could not be encoded." : String(localized: "mac.host.error.secure_storage")
        }
    }

    private func keychainBaseQuery(account: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: keychainService, kSecAttrAccount as String: account]
    }

    private func loadToken(account: String) throws -> String? {
        if usesEphemeralCredentials { return testCredentialLock.withLock { testTokens[account] } }
        var query = keychainBaseQuery(account: account)
        query[kSecReturnData as String] = true; query[kSecMatchLimit as String] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data else {
            Self.logger.error("Keychain loadToken failed for account \(account, privacy: .public) with OSStatus \(status)")
            throw ConfigurationError.secureStorageFailed
        }
        guard let token = String(data: data, encoding: .utf8) else { throw ConfigurationError.secureStorageFailed }
        return token
    }

    private func saveToken(_ token: String, account: String) throws {
        if usesEphemeralCredentials {
            testCredentialLock.withLock { if token.isEmpty { testTokens.removeValue(forKey: account) } else { testTokens[account] = token } }
            return
        }
        let base = keychainBaseQuery(account: account)
        if token.isEmpty {
            let status = SecItemDelete(base as CFDictionary)
            guard status == errSecSuccess || status == errSecItemNotFound else { throw ConfigurationError.secureStorageFailed }
            return
        }
        let updated = SecItemUpdate(base as CFDictionary, [kSecValueData as String: Data(token.utf8)] as CFDictionary)
        if updated == errSecSuccess { return }
        guard updated == errSecItemNotFound else { throw ConfigurationError.secureStorageFailed }
        var item = base
        item[kSecValueData as String] = Data(token.utf8); item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlock
        guard SecItemAdd(item as CFDictionary, nil) == errSecSuccess else { throw ConfigurationError.secureStorageFailed }
    }
}

protocol MacRemoteHostManaging: Sendable {
    func isConfigured() async -> Bool
    func testSavedConnection() async throws -> MacRemoteHostConnectionReport
    func requestWebManagementURL(target: String) async throws -> URL
    func fetchExtensions() async throws -> [MacExtensionItem]
    func fetchExecutionBackends() async throws -> [MacRemoteExecutionBackend]
    func fetchRemoteModelCatalog() async throws -> MacRemoteModelCatalogSnapshot
}

extension MacRemoteHostManaging {
    func requestWebManagementURL() async throws -> URL {
        try await requestWebManagementURL(target: "/settings#channels")
    }
}

typealias MacUIQueueHead = AppleUIQueueHead

nonisolated struct MacUIQueueState: Decodable, Sendable {
    let head: MacUIQueueHead?
    let dispatch: MacSourceSubmissionReceipt?
    private enum CodingKeys: String, CodingKey { case head, dispatch }
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        guard fields.contains(.head), fields.contains(.dispatch) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Queue state requires head and dispatch"))
        }
        head = try fields.decodeIfPresent(MacUIQueueHead.self, forKey: .head)
        dispatch = try fields.decodeIfPresent(MacSourceSubmissionReceipt.self, forKey: .dispatch)
    }
    func validate(hostID: String, clientID: String, conversationID: String) throws {
        guard let receipt = dispatch else { return }
        guard let head, receipt.protocol_version == 1,
              receipt.identity.source_host_id == hostID, receipt.identity.client_id == clientID,
              receipt.identity.conversation_id == conversationID, receipt.identity.submission_id == head.command_id,
              receipt.identity.user_message_id == head.user_message_id,
              !receipt.request_digest.isEmpty,
              [.prepared, .admitted, .rejected, .cancelled].contains(receipt.phase) else { throw MacRemoteHostError.invalidResponse }
    }
}

typealias MacRemoteConversationProgress = AppleInspectorProgress

protocol MacRemoteAgentRunning: MacRemoteHostManaging {
    func saveConversationSelection(conversationID: String, title: String, profile: MacRemoteModelProfile?,
        allowCreate: Bool, target: MacRemoteSubmissionTarget) async throws

    func conversationProgress(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> MacRemoteConversationProgress
    func goalControl(_ intent: AppleGoalControlIntent, target: MacRemoteSubmissionTarget) async throws -> AppleGoalControlResponse

    func previewUISurface(_ input: AppleUIPreviewInput<MacCanonicalJSONValue>, target: MacRemoteSubmissionTarget) async throws -> AppleUIPreviewResult<MacCanonicalJSONValue>
    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?, target: MacRemoteSubmissionTarget) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue>
    func queuedUIInput(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> MacUIQueueState
    func cancelQueuedUIInput(conversationID: String, commandID: String, requestDigest: String, target: MacRemoteSubmissionTarget) async throws
    func listUISurfaces(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> [AppleUISnapshot<MacCanonicalJSONValue>]
    func readUISurfaceRevision(_ reference: AppleUISurfaceReference, target: MacRemoteSubmissionTarget) async throws -> AppleUISnapshot<MacCanonicalJSONValue>?
    func submitUIInteraction(_ input: AppleUISubmission<MacCanonicalJSONValue>, target: MacRemoteSubmissionTarget) async -> AppleUISubmissionOutcome<MacCanonicalJSONValue>

    func prepareRoomRequest(snapshot: MacRoomRemoteRequestPreparation, modelIntent: MacRemoteModelIntent,
        modelID: String, modelProviderID: String?, memoryEnabled: Bool) async throws -> MacRemoteSubmissionIntent
    func runBoundRoomRequest(identity: MacRemoteSubmissionIdentity, digest: String,
        target: MacRemoteSubmissionTarget) async -> AsyncThrowingStream<MacLocalAgentEvent, Error>
    nonisolated func captureSubmissionTarget() throws -> MacRemoteSubmissionTarget
    nonisolated func captureSubmissionTarget(hostID: String) throws -> MacRemoteSubmissionTarget
    func expertJournalMarkdown(at cursor: MacAssistantJournalCursor, target: MacRemoteSubmissionTarget) async throws -> String?
    func expertRooms(command: MacCanonicalJSONValue, target: MacRemoteSubmissionTarget) async throws -> AppleExpertRoomHostResponse<MacCanonicalJSONValue>
    func permissionConfiguration(identity: MacRemoteSubmissionIdentity, target: MacRemoteSubmissionTarget,
                                 expectedRevision: Int64?, profile: MacPermissionMode?, minimumPolicyRevision: Int64?) async throws -> MacRemotePermissionConfiguration
    func refreshSubmission(conversationID: String, target: MacRemoteSubmissionTarget, cancel: Bool, expectedIdentity: MacRemoteSubmissionIdentity?) async throws -> MacRemoteSubmissionIntent?
    func observeRun(conversationID: String, expectedRunID: String?, assistantMessageID: String?,
                    target: MacRemoteSubmissionTarget) async throws -> MacRemoteRunObservationBatch
    func resume(conversationID: String, expectedRunID: String) async -> AsyncThrowingStream<MacLocalAgentEvent, Error>
    func run(
        conversationID: String, submissionID: String, userMessageID: String, assistantMessageID: String,
        prompt: String, contextComponents: [MacCoreContextComponent], modelID: String, modelProviderID: String?,
        modelIntent: MacRemoteModelIntent?, memoryEnabled: Bool, executionBackend: String,
        externalSessionID: String?, submission: MacRemoteSubmissionControl
    ) async -> AsyncThrowingStream<MacLocalAgentEvent, Error>
    func resolvePermission(request: MacRemotePermissionRequest, allow: Bool, scope: MacPermissionGrantScope) async throws
    func providePermissionInstruction(request: MacRemotePermissionRequest, instruction: String) async throws
    func v2RespondUserInput(conversationID: String, requestID: String, answer: String?) async throws
    func v2SubmitUiInteraction(conversationId: String, interactionData: Data) async throws -> Data
    func v2ListUiSurfaces(conversationId: String) async throws -> [String]
    func sendTaskGuidance(conversationID: String, parentRunID: String, taskID: String, message: String, target: MacRemoteSubmissionTarget) async throws -> AppleTaskGuidanceReceipt
    func requestTaskCancellation(conversationID: String, parentRunID: String, taskID: String, target: MacRemoteSubmissionTarget) async throws -> AppleTaskCancellationReceipt
    func cancelRun(identity: MacRemoteSubmissionIdentity) async throws
    func taskEvents(conversationID: String, afterCursor: Int64) async -> AsyncThrowingStream<MacRemoteTaskProjectionEvent, Error>
    func fetchConversationRuntimeSnapshot(conversationID: String) async throws -> AppleConversationRuntimeSnapshot
    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch) async throws -> AppleConversationRuntimeSnapshot
    func fetchExecutionBackendsUsage(backendID: String?, refresh: Bool) async throws -> [MacRemoteExecutionBackend]
}

extension MacRemoteAgentRunning {
    nonisolated func captureSubmissionTarget(hostID: String) throws -> MacRemoteSubmissionTarget {
        let target = try captureSubmissionTarget()
        guard target.configuration.expectedHostID == hostID else { throw MacRemoteHostError.notConfigured }
        return target
    }
    func fetchConversationRuntimeSnapshot(conversationID: String) async throws -> AppleConversationRuntimeSnapshot { throw MacRemoteHostError.invalidResponse }
    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch) async throws -> AppleConversationRuntimeSnapshot { throw MacRemoteHostError.invalidResponse }
    func fetchExecutionBackendsUsage(backendID: String? = nil, refresh: Bool = false) async throws -> [MacRemoteExecutionBackend] { throw MacRemoteHostError.invalidResponse }
    func expertJournalMarkdown(at cursor: MacAssistantJournalCursor, target: MacRemoteSubmissionTarget) async throws -> String? { throw MacRemoteHostError.invalidResponse }
    func expertRooms(command: MacCanonicalJSONValue, target: MacRemoteSubmissionTarget) async throws -> AppleExpertRoomHostResponse<MacCanonicalJSONValue> { throw MacRemoteHostError.invalidResponse }
    func saveConversationSelection(conversationID: String, title: String, profile: MacRemoteModelProfile?, allowCreate: Bool, target: MacRemoteSubmissionTarget) async throws { throw MacRemoteHostError.invalidResponse }
    func conversationProgress(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> MacRemoteConversationProgress { throw MacRemoteHostError.invalidResponse }
    func goalControl(_ intent: AppleGoalControlIntent, target: MacRemoteSubmissionTarget) async throws -> AppleGoalControlResponse { throw MacRemoteHostError.invalidResponse }
    func previewUISurface(_ input: AppleUIPreviewInput<MacCanonicalJSONValue>, target: MacRemoteSubmissionTarget) async throws -> AppleUIPreviewResult<MacCanonicalJSONValue> { throw MacRemoteHostError.invalidResponse }
    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?, target: MacRemoteSubmissionTarget) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue> { throw MacRemoteHostError.invalidResponse }
    func queuedUIInput(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> MacUIQueueState { throw MacRemoteHostError.invalidResponse }
    func cancelQueuedUIInput(conversationID: String, commandID: String, requestDigest: String, target: MacRemoteSubmissionTarget) async throws { throw MacRemoteHostError.invalidResponse }
    func listUISurfaces(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> [AppleUISnapshot<MacCanonicalJSONValue>] { throw MacRemoteHostError.invalidResponse }
    func readUISurfaceRevision(_ reference: AppleUISurfaceReference, target: MacRemoteSubmissionTarget) async throws -> AppleUISnapshot<MacCanonicalJSONValue>? { throw MacRemoteHostError.invalidResponse }
    func submitUIInteraction(_ input: AppleUISubmission<MacCanonicalJSONValue>, target: MacRemoteSubmissionTarget) async -> AppleUISubmissionOutcome<MacCanonicalJSONValue> { .rejected(String(localized: "This Host does not support form interactions.")) }
    func prepareRoomRequest(snapshot: MacRoomRemoteRequestPreparation, modelIntent: MacRemoteModelIntent, modelID: String, modelProviderID: String?, memoryEnabled: Bool) async throws -> MacRemoteSubmissionIntent { throw MacRemoteHostError.invalidResponse }
    func runBoundRoomRequest(identity: MacRemoteSubmissionIdentity, digest: String, target: MacRemoteSubmissionTarget) async -> AsyncThrowingStream<MacLocalAgentEvent, Error> { AsyncThrowingStream { $0.finish(throwing: MacRemoteHostError.invalidResponse) } }
    func refreshSubmission(conversationID: String, target: MacRemoteSubmissionTarget, cancel: Bool, expectedIdentity: MacRemoteSubmissionIdentity?) async throws -> MacRemoteSubmissionIntent? { throw MacRemoteHostError.invalidResponse }
    func observeRun(conversationID: String, expectedRunID: String?, assistantMessageID: String?, target: MacRemoteSubmissionTarget) async throws -> MacRemoteRunObservationBatch { throw MacRemoteHostError.invalidResponse }
    func resume(conversationID: String, expectedRunID: String) async -> AsyncThrowingStream<MacLocalAgentEvent, Error> { AsyncThrowingStream { $0.finish(throwing: MacRemoteHostError.invalidResponse) } }
    func providePermissionInstruction(request: MacRemotePermissionRequest, instruction: String) async throws { throw MacPermissionInstructionError.unsupported }
    func v2RespondUserInput(conversationID: String, requestID: String, answer: String?) async throws { throw MacRemoteHostError.invalidResponse }
    func v2SubmitUiInteraction(conversationId: String, interactionData: Data) async throws -> Data { throw MacRemoteHostError.invalidResponse }
    func v2ListUiSurfaces(conversationId: String) async throws -> [String] { [] }
}

actor MacRemoteHostService: MacRemoteAgentRunning {
    static let shared = MacRemoteHostService()

    private let configurationStore: MacRemoteHostConfigurationStore
    private let cryptoAAD = Data("nola-mobile-bridge-v1".utf8)
    private var activeToolPlans: [String: MacRemoteHostToolPlan] = [:]
    private struct ToolPlanOwner: Equatable {
        let runID: String
        let streamID = UUID()
    }
    private var activeToolPlanOwners: [String: ToolPlanOwner] = [:]
    private var runTargets: [String: MacRemoteSubmissionTarget] = [:]
    private var observedPermissions: [String: (request: MacRemotePermissionRequest, target: MacRemoteSubmissionTarget, runID: String, assistantID: String)] = [:]
    private var observedRunTargets: [String: (runID: String, target: MacRemoteSubmissionTarget)] = [:]

    private func configuration(for conversationID: String) -> MacRemoteHostConfiguration? {
        let pinned = runTargets[conversationID] ?? observedRunTargets[conversationID]?.target
        guard let owner = try? configurationStore.applicationPort.conversationSourceOwner(conversationID: conversationID)
        else { return nil }
        switch owner {
        case let .remote(hostID, epoch):
            if let pinned, pinned.configuration.expectedHostID == hostID,
               pinned.expectedSourceStoreEpoch.map({ $0 == epoch }) != false { return pinned.configuration }
            return configurationStore.configuration(sourceHostID: hostID)
        case .local:
            return pinned?.configuration ?? configurationStore.load()
        case .unavailable:
            return nil
        }
    }

    private func retireToolPlan(conversationID: String, owner: ToolPlanOwner?) {
        guard let owner, activeToolPlanOwners[conversationID] == owner else { return }
        activeToolPlans.removeValue(forKey: conversationID)
        activeToolPlanOwners.removeValue(forKey: conversationID)
    }

    private func terminalRetiresToolPlan(_ event: MacLocalAgentEvent, conversationID: String,
                                        owner: ToolPlanOwner?, hostID: String?) -> Bool {
        if event.assistantRunTerminalSealDigest != nil {
            guard let owner, event.canonicalRunID == owner.runID,
                  activeToolPlanOwners[conversationID] == owner,
                  hostID == configuration(for: conversationID)?.expectedHostID,
                  let terminal = try? configurationStore.applicationPort.canonicalRunTerminal(
                    conversationID: conversationID, runID: owner.runID),
                  terminal.conversationID == conversationID, terminal.runID == owner.runID else { return false }
            retireToolPlan(conversationID: conversationID, owner: owner)
            return true
        }
        return false
    }

    init(configurationStore: MacRemoteHostConfigurationStore = .shared) {
        self.configurationStore = configurationStore
    }

    nonisolated func captureSubmissionTarget() throws -> MacRemoteSubmissionTarget {
        guard let configuration = configurationStore.load() else { throw MacRemoteHostError.notConfigured }
        return MacRemoteSubmissionTarget(configuration: configuration, clientID: try configurationStore.clientID())
    }

    nonisolated func captureSubmissionTarget(hostID: String) throws -> MacRemoteSubmissionTarget {
        guard let configuration = configurationStore.configuration(sourceHostID: hostID),
              configuration.expectedHostID == hostID else { throw MacRemoteHostError.notConfigured }
        return MacRemoteSubmissionTarget(configuration: configuration, clientID: try configurationStore.clientID())
    }

    private func requireConfiguration(_ override: MacRemoteHostConfiguration? = nil) throws -> MacRemoteHostConfiguration {
        guard let config = override ?? configurationStore.load() else { throw MacRemoteHostError.notConfigured }
        return config
    }

    private func requireConversationConfiguration(_ conversationID: String) throws -> MacRemoteHostConfiguration {
        guard let config = configuration(for: conversationID) else { throw MacRemoteHostError.notConfigured }
        return config
    }

    private func requireHostID(_ target: MacRemoteSubmissionTarget) throws -> String {
        guard let host = target.configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        return host
    }

    private func requireHostAndEpoch(_ target: MacRemoteSubmissionTarget) throws -> (host: String, epoch: String) {
        guard let host = target.configuration.expectedHostID, let epoch = target.expectedSourceStoreEpoch, !epoch.isEmpty else {
            throw MacRemoteHostError.invalidResponse
        }
        return (host, epoch)
    }

    private func openEventStream(for request: URLRequest) async throws -> AppleHTTPBodyStream {
        let (stream, response) = try await AppleHTTPBodyStream.open(request, session: NolaTailcatTransport.session)
        guard (200...299).contains(response.statusCode) else {
            defer { stream.cancel() }
            let body = try await stream.prefix(upTo: 4_096)
            throw MacRemoteHostError.http(response.statusCode, String(String(decoding: body, as: UTF8.self).prefix(1_000)))
        }
        return stream
    }

    func isConfigured() async -> Bool { configurationStore.isConfigured }

    func testSavedConnection() async throws -> MacRemoteHostConnectionReport {
        try await testConnection(configuration: try requireConfiguration())
    }

    func requestWebManagementURL(target: String = "/settings#channels") async throws -> URL {
        let configuration = try requireConfiguration()
        return target == "/capabilities?tab=plugins"
            ? try await requestVerifiedManagementURL(target: target, configuration: configuration)
            : try await requestWebManagementURL(target: target, configuration: configuration)
    }

    /// Model management is a separate Host owner, never the native Mac account store.
    /// Capture pairing once so a settings change during identity verification cannot retarget it.
    func requestModelManagementURL(configuration: MacRemoteHostConfiguration) async throws -> URL {
        try await requestVerifiedManagementURL(target: "/models?tab=api", configuration: configuration)
    }

    private func requestVerifiedManagementURL(target: String, configuration: MacRemoteHostConfiguration) async throws -> URL {
        guard configuration.expectedHostID != nil else { throw MacRemoteHostError.notConfigured }
        _ = try await testConnection(configuration: configuration)
        try Task.checkCancellation()
        let url = try await requestWebManagementURL(target: target, configuration: configuration)
        try Task.checkCancellation()
        guard let current = configurationStore.load(),
              current.expectedHostID == configuration.expectedHostID,
              current.baseURL == configuration.baseURL,
              current.token == configuration.token else { throw MacRemoteHostError.notConfigured }
        return url
    }

    private func endpoint(for configuration: MacRemoteHostConfiguration, useMobilePrefix: Bool = true) -> AppleRemoteHostEndpoint {
        AppleRemoteHostEndpoint(baseURL: configuration.baseURL, token: configuration.token, clientName: "nola-macos", useMobilePrefix: useMobilePrefix)
    }

    private func mapClientError<T>(_ work: () async throws -> T) async throws -> T {
        do { return try await work() }
        catch let error as AppleRemoteHostClientError {
            switch error {
            case .http(let status, let message): throw MacRemoteHostError.http(status, message)
            case .invalidEnvelope: throw MacRemoteHostError.invalidEnvelope
            case .invalidURL, .invalidResponse, .budgetExceeded: throw MacRemoteHostError.invalidResponse
            }
        }
    }

    private func requestWebManagementURL(target: String, configuration: MacRemoteHostConfiguration) async throws -> URL {
        let url = try await mapClientError {
            try await AppleRemoteHostAPI.requestWebManagementURL(endpoint: endpoint(for: configuration), target: target, timeout: 45)
        }
        return try await NolaTailcatTransport.browserURL(for: url)
    }

    func testConnection(configuration: MacRemoteHostConfiguration) async throws -> MacRemoteHostConnectionReport {
        try await testConnection(configuration: configuration, timeoutInterval: 50)
    }

    func testConnection(configuration: MacRemoteHostConfiguration, timeoutInterval: TimeInterval) async throws -> MacRemoteHostConnectionReport {
        let clock = ContinuousClock()
        let startedAt = clock.now
        let settings = try await fetchSettingsObject(configuration: configuration, modelsOnly: true, timeoutInterval: timeoutInterval)
        let elapsed = startedAt.duration(to: clock.now)
        let latencyMs = max(1, Int(elapsed.components.seconds * 1_000) + Int(elapsed.components.attoseconds / 1_000_000_000_000_000))
        guard let identity = settings["host_identity"] as? [String: Any],
              let hostID = identity["id"] as? String, !hostID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw MacCoreToolPolicyError.invalidManifest(String(localized: "The connected host did not provide a stable host identity."))
        }
        if let expectedHostID = configuration.expectedHostID, expectedHostID != hostID {
            throw MacCoreToolPolicyError.invalidManifest(String(localized: "The Nola Server identity changed. Remove it and pair again before continuing.", table: "ServerCenter"))
        }
        let displayName = [identity["display_name"] as? String, identity["name"] as? String, hostID]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty }.first ?? hostID
        let messaging = settings["messaging"] as? [String: Any]
        let channels = messaging?["channels"] as? [[String: Any]] ?? []
        let managementURL = (messaging?["management_path"] as? String).flatMap { macRemoteHostControlPlaneURL(baseURL: configuration.baseURL, path: $0) }
        let workspaceRoot = ((settings["workspace_root"] as? String) ?? (settings["default_workspace_dir"] as? String))?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let defaultWorkspaceDir = (settings["default_workspace_dir"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty
        let sharedRootDirs = (settings["shared_root_dirs"] as? [String] ?? []).compactMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty }
        let recentWorkspaces = (settings["recent_workspaces"] as? [String] ?? []).compactMap { $0.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty }
        let modelCount = (try? MacRemoteModelCatalog.decode(settings: settings, expectedHostID: hostID).count) ?? (settings["model_profiles"] as? [[String: Any]])?.count ?? 0
        var transportLabel = MacSavedRemoteHost.inferTransportLabel(for: configuration.baseURL)
        if transportLabel == "Direct", (settings["tailcat_ingress_active"] as? Bool) == true { transportLabel = "Tailcat" }
        return MacRemoteHostConnectionReport(
            hostID: hostID, displayName: displayName, origin: configuration.baseURL.host ?? configuration.baseURL.absoluteString,
            checkedAt: .now, messagingWorkerEnabled: (messaging?["worker"] as? [String: Any])?["enabled"] as? Bool ?? false,
            messagingChannelCount: channels.count,
            messagingConnectedCount: channels.filter { ($0["enabled"] as? Bool ?? false) && ($0["state"] as? String) == "connected" }.count,
            messagingManagementURL: managementURL, workspaceRoot: workspaceRoot, defaultWorkspaceDir: defaultWorkspaceDir,
            sharedRootDirs: sharedRootDirs, isScratchWorkspace: settings["is_scratch_workspace"] as? Bool ?? false,
            recentWorkspaces: recentWorkspaces, modelCount: modelCount, latencyMs: latencyMs, transportLabel: transportLabel
        )
    }

    func probeSavedHost(id: String) async -> MacSavedHostProbeResult {
        guard let configuration = configurationStore.configuration(for: id) else {
            return MacSavedHostProbeResult(hostID: id, transportLabel: "Direct", reachability: .offline, latencyMs: nil, modelCount: nil, workspaceRoot: nil, defaultModelName: nil)
        }
        let fallbackTransport = MacSavedRemoteHost.inferTransportLabel(for: configuration.baseURL)
        do {
            let report = try await testConnection(configuration: configuration, timeoutInterval: 8)
            let defaultModelName = (try? await fetchRemoteModelCatalog(configuration: configuration)).flatMap { catalog in
                catalog.defaultResolution.profileID.flatMap { id in catalog.profiles.first(where: { $0.profileID == id })?.displayName }
            }
            configurationStore.updateHostMetadata(id: id, workspaceRoot: report.workspaceRoot, modelCount: report.modelCount, latencyMs: report.latencyMs, transportLabel: report.transportLabel)
            return MacSavedHostProbeResult(hostID: id, transportLabel: report.transportLabel, reachability: .online, latencyMs: report.latencyMs, modelCount: report.modelCount, workspaceRoot: report.workspaceRoot, defaultModelName: defaultModelName)
        } catch {
            return MacSavedHostProbeResult(hostID: id, transportLabel: fallbackTransport, reachability: .offline, latencyMs: nil, modelCount: nil, workspaceRoot: nil, defaultModelName: nil)
        }
    }

    func fetchExtensions() async throws -> [MacExtensionItem] {
        guard let configuration = configurationStore.load() else { throw MacRemoteHostError.notConfigured }
        let object = try await fetchSettingsObject(configuration: configuration, view: "capabilities", timeoutInterval: 15)
        var items: [MacExtensionItem] = []

        let managed = String(localized: "mac.extensions.context.managed_host")
        func appendItems(_ key: String, kind: MacExtensionItem.Kind) {
            guard let values = object[key] as? [[String: Any]] else { return }
            var occurrences: [String: Int] = [:]
            for (index, value) in values.enumerated() {
                let identifier = (value["id"] as? String) ?? (value["server_id"] as? String)
                let title = (value["display_name"] as? String) ?? (value["name"] as? String)
                    ?? (value["title"] as? String) ?? identifier ?? "\(kind.title) \(index + 1)"
                let detail = (value["description"] as? String) ?? (value["endpoint"] as? String)
                    ?? (value["url"] as? String) ?? managed
                let identity = identifier ?? title
                let occurrence = occurrences[identity, default: 0]
                occurrences[identity] = occurrence + 1
                let mcpSummary: MacMCPCapabilitySummary? = kind == .mcp ? MacMCPCapabilitySummary(
                    state: {
                        switch (value["availability"] as? String)?.lowercased() {
                        case "available": return .connected
                        case "authorization_required": return .authorizationRequired
                        case "unavailable": return .unavailable
                        default: return value["protocol_version"] == nil ? .configured : .connected
                        }
                    }(),
                    protocolVersion: value["protocol_version"] as? String,
                    tools: (value["tools"] as? [String: Any])?.keys.sorted() ?? [],
                    resources: (value["resources"] as? [String: Any])?.keys.sorted() ?? [],
                    resourceTemplates: (value["resource_templates"] as? [String: Any])?.keys.sorted() ?? [],
                    prompts: (value["prompts"] as? [String: Any])?.keys.sorted() ?? []
                ) : nil
                items.append(MacExtensionItem(
                    id: "host:\(kind.rawValue):\(identity):\(occurrence)",
                    kind: kind, source: .connectedHost, title: title, detail: detail, path: nil,
                    isEnabled: value["enabled"] as? Bool ?? true, mcpSummary: mcpSummary
                ))
            }
        }

        if object["skills"] is [[String: Any]] {
            appendItems("skills", kind: .skill)
        } else {
            appendItems("uploaded_skills", kind: .skill)
        }
        appendItems("uploaded_documents", kind: .document)
        appendItems("mcp_servers", kind: .mcp)

        for (key, title) in [("computer_use", String(localized: "Computer use")), ("native_browser", String(localized: "Browser"))] {
            guard let capability = object[key] as? [String: Any] else { continue }
            let enabled = (capability["connected"] as? Bool) ?? (capability["feature_enabled"] as? Bool) ?? false
            items.append(MacExtensionItem(id: "host:capability:\(key)", kind: .capability, source: .connectedHost, title: title, detail: managed, path: nil, isEnabled: enabled))
        }
        return items
    }

    func fetchExecutionBackends() async throws -> [MacRemoteExecutionBackend] {
        let object = try await fetchSettingsObject(configuration: try requireConfiguration())
        guard let values = object["execution_backends"] as? [[String: Any]] else { throw MacRemoteHostError.invalidResponse }
        return try AppleJSONCodec.decoder.decode([MacRemoteExecutionBackend].self, from: JSONSerialization.data(withJSONObject: values))
    }

    func fetchExecutionBackendsUsage(backendID: String? = nil, refresh: Bool = false) async throws -> [MacRemoteExecutionBackend] {
        try await fetchExecutionBackendsUsage(backendID: backendID, refresh: refresh, configuration: nil)
    }

    func fetchExecutionBackendsUsage(backendID: String? = nil, refresh: Bool = false, configuration: MacRemoteHostConfiguration?) async throws -> [MacRemoteExecutionBackend] {
        let ep = endpoint(for: try requireConfiguration(configuration))
        return try await mapClientError { try await AppleRemoteHostAPI.fetchExecutionBackendsUsage(endpoint: ep, backendID: backendID, refresh: refresh, timeout: 25) }
    }

    func fetchRemoteModelCatalog() async throws -> MacRemoteModelCatalogSnapshot {
        try await fetchRemoteModelCatalog(configuration: try requireConfiguration())
    }

    func fetchRemoteModelCatalog(configuration: MacRemoteHostConfiguration) async throws -> MacRemoteModelCatalogSnapshot {
        try MacRemoteModelCatalog.decodeSnapshot(settings: await fetchSettingsObject(configuration: configuration, modelsOnly: true), expectedHostID: configuration.expectedHostID)
    }

    func fetchRemoteWorkspaceDirectories(path: String? = nil) async throws -> MacRemoteWorkspaceDirectoryListing {
        try await fetchRemoteWorkspaceDirectories(path: path, configuration: try requireConfiguration())
    }

    func fetchRemoteWorkspaceDirectories(path: String? = nil, configuration: MacRemoteHostConfiguration) async throws -> MacRemoteWorkspaceDirectoryListing {
        try await mapClientError { try await AppleRemoteHostAPI.fetchWorkspaceDirectories(endpoint: endpoint(for: configuration), path: path, timeout: 30) }
    }

    func updateRemoteConversationWorkspace(conversationId: String, workspaceRoot: String) async throws -> (workspaceRoot: String, isScratch: Bool) {
        try await updateRemoteConversationWorkspace(conversationId: conversationId, workspaceRoot: workspaceRoot, configuration: try requireConversationConfiguration(conversationId))
    }

    func updateRemoteConversationWorkspace(conversationId: String, workspaceRoot: String, configuration: MacRemoteHostConfiguration) async throws -> (workspaceRoot: String, isScratch: Bool) {
        try await mapClientError {
            try await AppleRemoteHostAPI.updateConversationWorkspace(endpoint: endpoint(for: configuration), conversationID: conversationId, workspaceRoot: workspaceRoot, expectedHostID: configuration.expectedHostID, requireResolvedNonEmpty: true, timeout: 30)
        }
    }

    func fetchConversationRuntimeSnapshot(conversationID: String) async throws -> AppleConversationRuntimeSnapshot {
        try await fetchConversationRuntimeSnapshot(conversationID: conversationID, configuration: nil)
    }

    func fetchConversationRuntimeSnapshot(conversationID: String, configuration: MacRemoteHostConfiguration?) async throws -> AppleConversationRuntimeSnapshot {
        let ep = endpoint(for: try configuration ?? requireConversationConfiguration(conversationID))
        return try await mapClientError { try await AppleRemoteHostAPI.fetchConversationRuntimeSnapshot(endpoint: ep, conversationID: conversationID, timeout: 20) }
    }

    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch) async throws -> AppleConversationRuntimeSnapshot {
        try await patchConversationControlState(conversationID: conversationID, patch: patch, configuration: nil)
    }

    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch, configuration: MacRemoteHostConfiguration?) async throws -> AppleConversationRuntimeSnapshot {
        let ep = endpoint(for: try configuration ?? requireConversationConfiguration(conversationID))
        return try await mapClientError { try await AppleRemoteHostAPI.patchConversationControlState(endpoint: ep, conversationID: conversationID, patch: patch, timeout: 20) }
    }

    func updateRemoteConversationModelOverride(conversationId: String, modelOverride: String?, configuration: MacRemoteHostConfiguration? = nil) async throws {
        let trimmed = modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let patch = (trimmed?.isEmpty == false) ? AppleConversationControlPatch(modelOverride: trimmed) : AppleConversationControlPatch(clearModelOverride: true)
        _ = try await patchConversationControlState(conversationID: conversationId, patch: patch, configuration: configuration)
    }

    /// The managed server already returns its canonical snapshot on POST. Submit only the
    /// field being edited, so changing the default never overwrites the shared folder list.
    func localHostWorkspaceSettings(
        _ host: MacManagedNolaServerInfo, change: MacHostWorkspaceChange? = nil
    ) async throws -> MacHostWorkspaceSettings {
        let endpoint = host.localClient
        let url = endpoint.url(path: "agent/settings").appending(queryItems: [
            URLQueryItem(name: "expected_host_id", value: host.hostID)
        ])
        let settings = try await mapClientError {
            try await AppleRemoteHostHTTP.sendDecodable(
                MacHostWorkspaceSettings.self, endpoint: endpoint, url: url,
                method: change == nil ? "GET" : "POST", timeout: 15,
                jsonBody: change?.fields, encryptBody: change != nil
            )
        }
        guard settings.hostID == host.hostID else { throw MacRemoteHostError.invalidResponse }
        return settings
    }

    private func fetchSettingsObject(
        configuration: MacRemoteHostConfiguration,
        modelsOnly: Bool = false,
        view: String? = nil,
        timeoutInterval: TimeInterval = 20
    ) async throws -> [String: Any] {
        try await mapClientError {
            try await AppleRemoteHostAPI.fetchSettingsObject(endpoint: endpoint(for: configuration), modelsOnly: modelsOnly, view: view, timeout: timeoutInterval)
        }
    }

    /// Catch up only to this committed notification. Subsequent source output
    /// cannot move the read window or become an implicit completion condition.
    private func synchronizeAssistantJournal(
        through: MacAssistantJournalCursor, conversationID: String, configuration: MacRemoteHostConfiguration,
        application: MacApplicationPort
    ) async throws -> MacAssistantJournalCursor {
        guard let sourceHostID = configuration.expectedHostID,
              through.identity.conversation_id == conversationID,
              UInt64(through.sequence) != nil else { throw MacRemoteHostError.invalidResponse }
        var state = try application.assistantJournalReceptionState(sourceHostID: sourceHostID, through: through)
        while !state.complete {
            try Task.checkCancellation()
            let result: MacAssistantJournalPage = try await journalRequest(.records(after: state.after, through: through), configuration: configuration)
            for record in try result.validatedRecords(after: state.after, through: through) {
                _ = try await ingestAssistantJournalRecord(record, sourceHostID: sourceHostID,
                    configuration: configuration, application: application)
            }
            let previous = state.after
            state = try application.assistantJournalReceptionState(sourceHostID: sourceHostID, through: through)
            guard state.complete || state.after != previous else { throw MacRemoteHostError.invalidResponse }
        }
        return state.after
    }

    /// One committed record at a time. No operation parsing, body concatenation,
    /// in-memory recovery cursor or permission inference belongs in this adapter.
    private func ingestAssistantJournalRecord(
        _ record: MacAssistantJournalRecord, sourceHostID: String,
        configuration: MacRemoteHostConfiguration, application: MacApplicationPort
    ) async throws -> MacAssistantJournalReceipt {
        // Freeze this target for the whole transfer, including cleanup. A settings
        // change while awaiting a page must not redirect an existing source lease.
        var need = try application.nextAssistantJournalContent(sourceHostID: sourceHostID, record: record)
        var snapshot: MacAssistantJournalSnapshot?
        do {
            if need != nil {
                let opened: MacAssistantJournalSnapshot = try await journalRequest(.open(record.cursor), configuration: configuration)
                guard opened.at == record.cursor else { throw MacRemoteHostError.invalidResponse }
                snapshot = opened
            }
            while let current = need {
                try Task.checkCancellation()
                guard let snapshot else { throw MacRemoteHostError.invalidResponse }
                let chunk: MacAssistantJournalChunk = try await journalRequest(.chunk(snapshot, current), configuration: configuration)
                try application.stageAssistantJournalContent(sourceHostID: sourceHostID, record: record, need: current, chunk: chunk)
                need = try application.nextAssistantJournalContent(sourceHostID: sourceHostID, record: record)
                guard need != current else { throw MacRemoteHostError.invalidResponse }
            }
            try Task.checkCancellation()
            let receipt = try application.receiveAssistantJournalRecord(sourceHostID: sourceHostID, record: record)
            guard receipt.cursor == record.cursor else { throw MacRemoteHostError.invalidResponse }
            if let snapshot {
                let _: MacCanonicalJSONValue? = try? await journalRequest(.release(snapshot), configuration: configuration)
            }
            return receipt
        } catch {
            if let snapshot {
                let _: MacCanonicalJSONValue? = try? await journalRequest(.release(snapshot), configuration: configuration)
            }
            throw error
        }
    }

    private func journalRequest<Result: Decodable & Sendable>(
        _ input: MacAssistantJournalReadRequest, configuration: MacRemoteHostConfiguration
    ) async throws -> Result {
        try await authenticatedReadEncodable(input, path: "chat/conversations", configuration: configuration)
    }

    private func authenticatedReadEncodable<Input: Encodable, Result: Decodable & Sendable>(
        _ input: Input, path: String, configuration: MacRemoteHostConfiguration,
        responseByteLimit: Int = 512 * 1024, requestByteLimit: Int = 64 * 1024, expertRoomEnvelope: Bool = false
    ) async throws -> Result {
        let inputData = try AppleJSONCodec.encoder.encode(input)
        guard inputData.count <= requestByteLimit,
              let payload = try JSONSerialization.jsonObject(with: inputData) as? [String: Any] else {
            throw MacRemoteHostError.invalidResponse
        }
        return try await authenticatedRead(payload, path: path, configuration: configuration, responseByteLimit: responseByteLimit, requestByteLimit: requestByteLimit, expertRoomEnvelope: expertRoomEnvelope)
    }

    private func authenticatedGetRead<Result: Decodable & Sendable>(
        queryItems: [URLQueryItem],
        path: String,
        configuration: MacRemoteHostConfiguration,
        responseByteLimit: Int = 512 * 1024,
        expertRoomEnvelope: Bool = false
    ) async throws -> Result {
        guard let expectedHostID = configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        let baseURL = mobileURL(baseURL: configuration.baseURL, path: path)
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)
        if !queryItems.isEmpty { components?.queryItems = queryItems }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: components?.url ?? baseURL, method: "GET", token: configuration.token, clientName: "nola-macos"
        )
        return try await executeAuthenticatedRead(request, configuration: configuration, expectedHostID: expectedHostID, responseByteLimit: responseByteLimit, expertRoomEnvelope: expertRoomEnvelope)
    }

    private func authenticatedRead<Result: Decodable & Sendable>(_ payload: [String: Any], path: String,
        configuration: MacRemoteHostConfiguration, responseByteLimit: Int = 512 * 1024, requestByteLimit: Int = 64 * 1024, expertRoomEnvelope: Bool = false) async throws -> Result {
        guard try JSONSerialization.data(withJSONObject: payload).count <= requestByteLimit,
              let expectedHostID = configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: mobileURL(baseURL: configuration.baseURL, path: path), method: "POST",
            token: configuration.token, clientName: "nola-macos", jsonBody: payload, encryptBody: true
        )
        return try await executeAuthenticatedRead(request, configuration: configuration, expectedHostID: expectedHostID, responseByteLimit: responseByteLimit, expertRoomEnvelope: expertRoomEnvelope)
    }

    private func executeAuthenticatedRead<Result: Decodable & Sendable>(
        _ request: URLRequest,
        configuration: MacRemoteHostConfiguration,
        expectedHostID: String,
        responseByteLimit: Int,
        expertRoomEnvelope: Bool
    ) async throws -> Result {
        try await mapClientError {
            let (bytes, response) = try await NolaTailcatTransport.session.bytes(for: request)
            guard let http = response as? HTTPURLResponse else { throw MacRemoteHostError.invalidResponse }
            let data = try await AppleRemoteHostHTTP.collectBoundedBytes(bytes, limit: responseByteLimit)
            return try AppleRemoteHostHTTP.decodePairedReadResponse(
                data: data,
                httpStatusCode: http.statusCode,
                token: configuration.token,
                expectedHostID: expectedHostID,
                envelope: expertRoomEnvelope ? .agentRooms : .result
            )
        }
    }

    func expertJournalMarkdown(at cursor: MacAssistantJournalCursor, target: MacRemoteSubmissionTarget) async throws -> String? {
        guard cursor.identity.source_store_epoch == target.expectedSourceStoreEpoch else { throw MacRemoteHostError.invalidResponse }
        let configuration = target.configuration
        let snapshot: MacAssistantJournalSnapshot = try await journalRequest(.open(cursor), configuration: configuration)
        guard snapshot.at == cursor else { throw MacRemoteHostError.invalidResponse }
        do {
            let text = try await MacJournalTextRead.publicMarkdown(at: cursor, parts: { after in
                try await self.journalRequest(.parts(snapshot, after: after), configuration: configuration)
            }, range: { part, content, offset in
                try await self.journalRequest(.range(snapshot, partID: part, content: content, offset: offset), configuration: configuration)
            })
            let _: MacCanonicalJSONValue? = try? await journalRequest(.release(snapshot), configuration: configuration)
            return text
        } catch {
            let _: MacCanonicalJSONValue? = try? await journalRequest(.release(snapshot), configuration: configuration)
            throw error
        }
    }

    func expertRooms(command: MacCanonicalJSONValue, target: MacRemoteSubmissionTarget) async throws -> AppleExpertRoomHostResponse<MacCanonicalJSONValue> {
        let host = try requireHostID(target)
        let value: AppleExpertRoomHostResponse<MacCanonicalJSONValue> = try await authenticatedReadEncodable(
            ApplePairedUIRequests.ExpertRooms(expected_host_id: host, expected_source_store_epoch: target.expectedSourceStoreEpoch, command: command),
            path: "agent-rooms", configuration: target.configuration, expertRoomEnvelope: true)
        try value.validate(hostID: host, expectedEpoch: target.expectedSourceStoreEpoch)
        return value
    }

    func queuedUIInput(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> MacUIQueueState {
        let (host, epoch) = try requireHostAndEpoch(target)
        let state: MacUIQueueState = try await authenticatedReadEncodable(
            ApplePairedUIRequests.QueueHead(expected_host_id: host, expected_source_store_epoch: epoch, conversation_id: conversationID, client_id: target.clientID),
            path: "chat/conversations/\(conversationID)/events", configuration: target.configuration)
        try state.validate(hostID: host, clientID: target.clientID, conversationID: conversationID)
        return state
    }

    func cancelQueuedUIInput(conversationID: String, commandID: String, requestDigest: String, target: MacRemoteSubmissionTarget) async throws {
        let (host, epoch) = try requireHostAndEpoch(target)
        let result: AppleCancelQueuedUIResult = try await authenticatedReadEncodable(
            ApplePairedUIRequests.CancelQueue(expected_host_id: host, expected_source_store_epoch: epoch, conversation_id: conversationID, client_id: target.clientID, command_id: commandID, request_digest: requestDigest),
            path: "chat/conversations/\(conversationID)/cancel", configuration: target.configuration)
        guard result.cancelled, result.command_id == commandID else { throw MacRemoteHostError.invalidResponse }
    }

    func listUISurfaces(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> [AppleUISnapshot<MacCanonicalJSONValue>] {
        let (host, epoch) = try requireHostAndEpoch(target)
        let snapshots: [AppleUISnapshot<MacCanonicalJSONValue>] = try await authenticatedReadEncodable(
            ApplePairedUIRequests.ListSurfaces(expected_host_id: host, expected_source_store_epoch: epoch, conversation_id: conversationID),
            path: "chat/conversations/\(conversationID)/ui-surfaces", configuration: target.configuration, responseByteLimit: 16 * 1024 * 1024)
        guard snapshots.count <= 8, snapshots.allSatisfy({ $0.identity.owner.conversation_id == conversationID && $0.identity.owner.authority_id == epoch }) else { throw MacRemoteHostError.invalidResponse }
        return snapshots
    }

    func previewUISurface(_ input: AppleUIPreviewInput<MacCanonicalJSONValue>, target: MacRemoteSubmissionTarget) async throws -> AppleUIPreviewResult<MacCanonicalJSONValue> {
        let host = try requireHostID(target)
        return try await authenticatedReadEncodable(
            ApplePairedUIRequests.PreviewSurface(expected_host_id: host, identity: input.identity, expected_surface_revision: input.expected_surface_revision, edits: input.edits, draft_generation: input.draft_generation),
            path: "chat/conversations/\(input.identity.owner.conversation_id)/ui-surface-preview", configuration: target.configuration, responseByteLimit: 2 * 1024 * 1024)
    }

    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?, target: MacRemoteSubmissionTarget) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue> {
        let host = try requireHostID(target)
        return try await authenticatedReadEncodable(
            ApplePairedUIRequests.SurfaceChanges(expected_host_id: host, identity: identity, base_revision: baseRevision),
            path: "chat/conversations/\(identity.owner.conversation_id)/ui-surface-changes", configuration: target.configuration, responseByteLimit: 2 * 1024 * 1024)
    }

    func readUISurfaceRevision(_ reference: AppleUISurfaceReference, target: MacRemoteSubmissionTarget) async throws -> AppleUISnapshot<MacCanonicalJSONValue>? {
        let host = try requireHostID(target)
        let snapshot: AppleUISnapshot<MacCanonicalJSONValue>? = try await authenticatedReadEncodable(
            ApplePairedUIRequests.SurfaceRevision(expected_host_id: host, identity: reference.identity, revision: reference.revision),
            path: "chat/conversations/\(reference.identity.owner.conversation_id)/ui-surface-revision", configuration: target.configuration, responseByteLimit: 2 * 1024 * 1024)
        guard snapshot == nil || (snapshot?.identity == reference.identity && snapshot?.revision == reference.revision
            && (snapshot?.phase == .readOnly || snapshot?.phase == .deleted)) else { throw MacRemoteHostError.invalidResponse }
        return snapshot
    }

    func submitUIInteraction(_ input: AppleUISubmission<MacCanonicalJSONValue>, target: MacRemoteSubmissionTarget) async -> AppleUISubmissionOutcome<MacCanonicalJSONValue> {
        guard let host = target.configuration.expectedHostID else {
            return .rejected(NSLocalizedString("Please reconnect to the conversation's Host.", comment: "Missing host ID when submitting UI interaction"))
        }
        do {
            let response: AppleUISubmissionWireResponse<MacCanonicalJSONValue> = try await authenticatedReadEncodable(
                ApplePairedUIRequests.SubmitInteraction(expected_host_id: host, client_id: target.clientID, input: input),
                path: "chat/conversations/\(input.interaction.identity.owner.conversation_id)/ui-interactions", configuration: target.configuration,
                responseByteLimit: 2 * 1024 * 1024, requestByteLimit: 128 * 1024)
            return AppleRemoteHostAPI.evaluateUISubmissionResponse(
                status: response.status, receipt: response.receipt, message: response.message, input: input,
                mismatchMessage: NSLocalizedString("Form submission result ownership or version mismatch.", comment: "UI interaction receipt mismatch error"),
                rejectedDefault: NSLocalizedString("The form has been updated. Please review and confirm again.", comment: "UI interaction conflict or rejected error"),
                unknownDefault: NSLocalizedString("Form submission result could not be confirmed.", comment: "UI interaction unknown status error")
            )
        } catch { return .unknown(error.localizedDescription) }
    }

    func permissionConfiguration(identity: MacRemoteSubmissionIdentity, target: MacRemoteSubmissionTarget,
                                 expectedRevision: Int64?, profile: MacPermissionMode?, minimumPolicyRevision: Int64?) async throws -> MacRemotePermissionConfiguration {
        guard identity.source_host_id == target.configuration.expectedHostID,
              identity.client_id == target.clientID,
              expectedRevision.map({ $0 >= 0 && $0 < Int64.max }) ?? true,
              (expectedRevision == nil) == (profile == nil) else { throw MacRemoteHostError.invalidResponse }
        var payload: [String: Any] = ["operation": profile == nil ? "read" : "patch",
            "expected_host_id": identity.source_host_id, "client_id": identity.client_id,
            "conversation_id": identity.conversation_id, "expected_run_id": identity.submission_id,
            "assistant_message_id": identity.assistant_message_id]
        if let expectedRevision, let profile {
            payload["expected_revision"] = expectedRevision
            payload["permission_profile"] = profile.rawValue
        }
        if let minimumPolicyRevision { payload["minimum_policy_revision"] = minimumPolicyRevision }
        let result: MacRemotePermissionConfiguration = try await authenticatedRead(payload,
            path: "chat/conversations/\(identity.conversation_id)/configuration", configuration: target.configuration)
        try result.validate(identity: identity)
        if let expectedRevision, let profile {
            guard result.configuration_revision == expectedRevision + 1,
                  result.permission_profile == profile else { throw MacRemoteHostError.invalidResponse }
        }
        return result
    }

    func observeRun(conversationID: String, expectedRunID: String?, assistantMessageID: String?,
                    target: MacRemoteSubmissionTarget) async throws -> MacRemoteRunObservationBatch {
        let configuration = target.configuration
        guard let hostID = configuration.expectedHostID,
              (expectedRunID == nil) == (assistantMessageID == nil) else { throw MacRemoteHostError.invalidResponse }
        var queryItems: [URLQueryItem] = [
            URLQueryItem(name: "operation", value: expectedRunID == nil ? "discover" : "observe"),
            URLQueryItem(name: "conversation_id", value: conversationID),
            URLQueryItem(name: "expected_host_id", value: hostID),
            URLQueryItem(name: "client_id", value: target.clientID),
        ]
        if let expectedRunID, let assistantMessageID {
            queryItems.append(URLQueryItem(name: "expected_run_id", value: expectedRunID))
            queryItems.append(URLQueryItem(name: "assistant_message_id", value: assistantMessageID))
        }
        let observation: MacRemoteRunObservation? = try await authenticatedGetRead(
            queryItems: queryItems,
            path: "chat/conversations/\(conversationID)/observe",
            configuration: configuration
        )
        try Task.checkCancellation()
        guard let observation else {
            guard expectedRunID == nil else { throw MacRemoteHostError.invalidResponse }
            return MacRemoteRunObservationBatch(observation: nil, events: [])
        }
        try observation.validate(conversationID: conversationID, clientID: target.clientID,
            expectedRunID: expectedRunID, assistantMessageID: assistantMessageID)
        guard let receipt = observation.submission_receipt else { throw MacRemoteHostError.invalidResponse }
        do {
            guard receipt.identity.source_host_id == hostID, receipt.identity.client_id == target.clientID,
                  receipt.identity.conversation_id == conversationID, receipt.identity.submission_id == observation.run_id,
                  receipt.identity.assistant_message_id == observation.assistant_message_id,
                  receipt.phase == .admitted, receipt.admission?.identity == observation.admission?.identity else {
                throw MacRemoteHostError.invalidResponse
            }
            let application = configurationStore.applicationPort
            if try application.remoteSubmissionIntent(conversationID: conversationID) != nil {
                _ = try application.acceptRemoteSubmissionReceipt(receipt)
            } else if try application.canonicalRunTerminal(conversationID: conversationID, runID: observation.run_id) == nil {
                try application.adoptObservedRemoteRun(receipt)
            }
        }
        try await synchronizeRunMessageAdmissions(conversationID: conversationID, runID: observation.run_id,
            through: observation.admission, configuration: configuration)
        if let usage = observation.context_usage {
            try await receiveContextUsage(usage, conversationID: conversationID, runID: observation.run_id,
                configuration: configuration)
        }
        let cursors = try await synchronizeRunAssistantJournals(conversationID: conversationID,
            runID: observation.run_id, configuration: configuration)
        if let seal = observation.terminal_seal {
            guard let terminal = try configurationStore.applicationPort.canonicalRunTerminal(
                conversationID: conversationID, runID: observation.run_id),
                  terminal.assistantMessageID == observation.assistant_message_id,
                  terminal.status == .sealed, terminal.result == seal.result,
                  terminal.resultDigest == seal.result_digest else { throw MacRemoteHostError.invalidResponse }
            if let owner = activeToolPlanOwners[conversationID], owner.runID == observation.run_id {
                retireToolPlan(conversationID: conversationID, owner: owner)
            }
        }
        var events = cursors.map { cursor in
            MacLocalAgentEvent(kind: .status, text: "", title: nil, detail: nil, isError: false,
                assistantJournalCursor: cursor).bindingCanonicalRun(observation.run_id)
        }
        if observation.context_usage != nil {
            events.append(MacLocalAgentEvent(kind: .status, text: "", title: nil,
                detail: "context_usage_committed", isError: false).bindingCanonicalRun(observation.run_id))
        }
        for permission in observation.permissions {
            let encoded = try AppleJSONCodec.encoder.encode(permission)
            guard let object = try JSONSerialization.jsonObject(with: encoded) as? [String: Any],
                  object["type"] as? String == "permission_request",
                  object["host_id"] as? String == hostID,
                  object["client_id"] as? String == target.clientID,
                  object["session_id"] as? String == conversationID,
                  object["canonical_run_id"] as? String == observation.run_id,
                  object["request_id"] as? String == object["id"] as? String,
                  let request = permissionRequest(from: object),
                  request.callID?.isEmpty == false,
                  request.protocolVersion == MacRemotePermissionRequest.supportedProtocolVersion,
                  let expires = request.expiresAt, expires > Int64(Date().timeIntervalSince1970),
                  !request.nonce.isEmpty else { throw MacRemoteHostError.invalidResponse }
            events.append(MacLocalAgentEvent(kind: .status, text: "", title: nil, detail: nil, isError: false,
                permissionRequest: request).bindingCanonicalRun(observation.run_id))
        }
        try Task.checkCancellation()
        observedRunTargets[conversationID] = (observation.run_id, target)
        observedPermissions = observedPermissions.filter { $0.value.request.sessionID != conversationID }
        for event in events {
            if let request = event.permissionRequest {
                observedPermissions[request.nonce] = (request, target, observation.run_id, observation.assistant_message_id)
            }
        }
        return MacRemoteRunObservationBatch(observation: observation, events: events)
    }

    private func submissionEvent(_ intent: MacRemoteSubmissionIntent) -> MacLocalAgentEvent {
        if intent.phase == .cancelled || intent.phase == .rejected,
           let owner = activeToolPlanOwners[intent.identity.conversation_id], owner.runID == intent.identity.submission_id {
            retireToolPlan(conversationID: intent.identity.conversation_id, owner: owner)
        }
        return MacLocalAgentEvent(kind: .status, text: "", title: nil, detail: "submission_receipt", isError: false)
            .bindingCanonicalRun(intent.phase == .admitted ? intent.identity.submission_id : nil)
            .bindingSubmissionIntent(intent)
    }

    func refreshSubmission(conversationID: String, target: MacRemoteSubmissionTarget, cancel: Bool, expectedIdentity: MacRemoteSubmissionIdentity?) async throws -> MacRemoteSubmissionIntent? {
        let application = configurationStore.applicationPort
        guard let intent = try application.remoteSubmissionIntent(conversationID: conversationID) else { return nil }
        guard expectedIdentity.map({ $0 == intent.identity }) ?? !cancel else { throw MacRemoteHostError.invalidResponse }
        guard intent.identity.source_host_id == target.configuration.expectedHostID,
              intent.identity.client_id == target.clientID else { throw MacRemoteHostError.invalidResponse }
        guard let digest = intent.request_digest else {
            return cancel ? try application.abandonPreparedRemoteSubmission(intent.identity) : intent
        }
        let identity = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(intent.identity))
        let receipt: MacSourceSubmissionReceipt? = try await authenticatedRead(
            ["operation":cancel ? "cancel" : "observe", "identity":identity, "request_digest":digest],
            path: "chat/conversations/\(conversationID)", configuration: target.configuration)
        try Task.checkCancellation()
        guard let receipt else {
            return cancel ? try application.abandonPreparedRemoteSubmission(intent.identity) : intent
        }
        guard receipt.identity == intent.identity, receipt.request_digest == digest else { throw MacRemoteHostError.invalidResponse }
        let accepted = try application.acceptRemoteSubmissionReceipt(receipt)
        if accepted.phase == .cancelled || accepted.phase == .rejected { _ = submissionEvent(accepted) }
        if accepted.phase == .admitted {
            _ = try await synchronizeRunAssistantJournals(conversationID: conversationID,
                runID: intent.identity.submission_id, configuration: target.configuration)
            if cancel { try await cancelRun(identity: intent.identity, configuration: target.configuration) }
        }
        return accepted
    }

    func run(
        conversationID: String,
        submissionID: String,
        userMessageID: String,
        assistantMessageID: String,
        prompt: String,
        contextComponents: [MacCoreContextComponent] = [],
        modelID: String,
        modelProviderID: String?,
        modelIntent: MacRemoteModelIntent?,
        memoryEnabled: Bool,
        executionBackend: String,
        externalSessionID: String?,
        submission: MacRemoteSubmissionControl
    ) async -> AsyncThrowingStream<MacLocalAgentEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    try await self.start(
                        conversationID: conversationID,
                        submissionID: submissionID,
                        userMessageID: userMessageID,
                        assistantMessageID: assistantMessageID,
                        prompt: prompt,
                        contextComponents: contextComponents,
                        modelID: modelID,
                        modelProviderID: modelProviderID,
                        modelIntent: modelIntent,
                        memoryEnabled: memoryEnabled,
                        executionBackend: executionBackend,
                        externalSessionID: externalSessionID,
                        submission: submission,
                        continuation: continuation
                    )
                } catch {
                    if submission.ticket.phase == .preparing { submission.ticket.rejectBeforeTransport() }
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }


    func synchronizeRunAssistantJournals(conversationID: String, runID: String,
                                                configuration: MacRemoteHostConfiguration) async throws -> [MacAssistantJournalCursor] {
        try await synchronizeRunMessageAdmissions(conversationID: conversationID, runID: runID,
                                                  configuration: configuration)
        var after: String?
        // Terminal recovery must include the immutable completion frontier,
        // not merely whichever heads happen to be current on successive reads.
        // Application admits the terminal only after its required content is
        // durable; neither the HTTP notification nor this query unlocks the UI.
        let seal: MacAssistantRunTerminalSeal? = try await journalRequest(
            .terminalSeal(conversationID: conversationID, runID: runID), configuration: configuration)
        var recovered: [MacAssistantJournalCursor] = []
        if let seal {
            recovered = try await synchronizeSealedAssistantFrontier(seal, conversationID: conversationID,
                runID: runID, configuration: configuration)
        }
        for _ in 0..<64 {
            try Task.checkCancellation()
            let heads: [MacAssistantJournalCursor] = try await journalRequest(
                .heads(conversationID: conversationID, runID: runID, afterMessageID: after), configuration: configuration)
            guard heads.count <= 64 else { throw MacRemoteHostError.invalidResponse }
            for head in heads {
                let messageID = head.identity.assistant_message_id
                guard head.identity.conversation_id == conversationID, head.identity.run_id == runID,
                      !messageID.isEmpty,
                      after.map({ Array($0.utf8).lexicographicallyPrecedes(Array(messageID.utf8)) }) ?? true else {
                    throw MacRemoteHostError.invalidResponse
                }
                _ = try await synchronizeAssistantJournal(through: head, conversationID: conversationID,
                    configuration: configuration, application: configurationStore.applicationPort)
                after = messageID
                recovered.append(head)
            }
            if heads.count < 64 { return recovered }
        }
        throw MacRemoteHostError.invalidResponse
    }

    private func admittedContextRoot(conversationID: String, runID: String) throws -> String? {
        let application = configurationStore.applicationPort
        if let active = try application.activeRunIdentity(conversationID: conversationID), active.runID == runID {
            return active.assistantMessageID
        }
        return try application.canonicalRunTerminal(conversationID: conversationID, runID: runID)?.assistantMessageID
    }

    private func receiveContextUsage(_ record: MacCommittedRunContextUsage, conversationID: String,
        runID: String, configuration: MacRemoteHostConfiguration) async throws {
        let application = configurationStore.applicationPort
        guard let hostID = configuration.expectedHostID,
              record.identity.conversation_id == conversationID, record.identity.run_id == runID,
              record.admission.identity == record.identity,
              try admittedContextRoot(conversationID: conversationID, runID: runID) == record.identity.assistant_message_id else {
            throw MacRemoteHostError.invalidResponse
        }
        try await synchronizeRunMessageAdmissions(conversationID: conversationID, runID: runID,
            through: record.admission, configuration: configuration)
        try Task.checkCancellation()
        _ = try application.acceptRemoteRunContextUsage(sourceHostID: hostID, record: record)
    }

    private func synchronizeRunMessageAdmissions(conversationID: String, runID: String,
        through required: MacRunMessageAdmissionCursor? = nil,
        configuration: MacRemoteHostConfiguration) async throws {
        let through: MacRunMessageAdmissionCursor
        if let required { through = required }
        else {
            through = try await journalRequest(.admissionHead(conversationID: conversationID, runID: runID),
                                               configuration: configuration)
        }
        guard through.identity.conversation_id == conversationID, through.identity.run_id == runID,
              let limit = UInt64(through.sequence), String(limit) == through.sequence,
              let sourceHostID = configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        let application = configurationStore.applicationPort
        var after = try application.runMessageAdmissionReceptionState(sourceHostID: sourceHostID, through: through)
        guard after.identity == through.identity, let start = UInt64(after.sequence) else {
            throw MacRemoteHostError.invalidResponse
        }
        if start >= limit { return } // Core verified the requested historical frontier.
        while after != through {
            try Task.checkCancellation()
            let page: MacRunMessageAdmissionPage = try await journalRequest(
                .admissions(after: after, through: through), configuration: configuration)
            guard page.after == after, page.through == through, page.next.identity == through.identity,
                  let next = UInt64(page.next.sequence), let previous = UInt64(after.sequence),
                  next > previous, next <= limit, !page.records.isEmpty, page.records.count <= 64,
                  UInt64(page.records.count) == next - previous,
                  page.complete == (page.next == through) else { throw MacRemoteHostError.invalidResponse }
            let received = try application.receiveRunMessageAdmissions(sourceHostID: sourceHostID, page: page)
            guard received == page.next else { throw MacRemoteHostError.invalidResponse }
            after = received
        }
    }

    private func synchronizeSealedAssistantFrontier(_ seal: MacAssistantRunTerminalSeal,
        conversationID: String, runID: String,
        configuration: MacRemoteHostConfiguration) async throws -> [MacAssistantJournalCursor] {
        func number(_ value: String) -> UInt64? {
            guard let decoded = UInt64(value), String(decoded) == value else { return nil }
            return decoded
        }
        guard seal.protocol_version == 1,
              seal.identity.conversation_id == conversationID, seal.identity.run_id == runID,
              !seal.core_session_id.isEmpty, !seal.transition_id.isEmpty,
              seal.result.run_id == runID, seal.result.conversation_id == conversationID,
              let total = number(seal.entry_count), let heads = number(seal.heads_count),
              let children = number(seal.child_receipt_count), heads > 0,
              !heads.addingReportingOverflow(children).overflow,
              heads + children == total else { throw MacRemoteHostError.invalidResponse }
        guard let sourceHostID = configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        try await synchronizeRunMessageAdmissions(conversationID: conversationID, runID: runID,
                                                  through: seal.admission, configuration: configuration)
        let application = configurationStore.applicationPort
        var reception = try application.beginReceiveAssistantRunTerminal(sourceHostID: sourceHostID, seal: seal)
        guard reception.seal == seal, let resumedAt = number(reception.next_entry), resumedAt <= total,
              reception.manifest_complete == (resumedAt == total) else { throw MacRemoteHostError.invalidResponse }
        // Stage the complete immutable owner set before receiving its journals.
        // This admits additional assistant owners without inventing message/Run
        // bindings in the client, and survives a disconnect between pages.
        while !reception.manifest_complete {
            try Task.checkCancellation()
            guard let start = number(reception.next_entry) else { throw MacRemoteHostError.invalidResponse }
            let page: MacAssistantRunTerminalManifestPage = try await journalRequest(
                .terminalManifest(seal, afterEntry: reception.next_entry), configuration: configuration)
            guard page.seal == seal, page.after_entry == reception.next_entry,
                  let next = number(page.next_entry), next > start, next <= total,
                  page.entries.count <= 64, UInt64(page.entries.count) == next - start,
                  page.complete == (next == total) else { throw MacRemoteHostError.invalidResponse }
            reception = try application.stageAssistantRunTerminalManifest(sourceHostID: sourceHostID, page: page)
            guard reception.seal == seal, reception.next_entry == page.next_entry,
                  reception.manifest_complete == page.complete else { throw MacRemoteHostError.invalidResponse }
        }
        var after: UInt64 = 0
        var headCount: UInt64 = 0
        var childCount: UInt64 = 0
        var recovered: [MacAssistantJournalCursor] = []
        while after < total {
            try Task.checkCancellation()
            let page: MacAssistantRunTerminalManifestPage = try await journalRequest(
                .terminalManifest(seal, afterEntry: String(after)), configuration: configuration)
            guard page.seal == seal, page.after_entry == String(after),
                  let next = number(page.next_entry), next > after, next <= total,
                  page.entries.count <= 64, UInt64(page.entries.count) == next - after,
                  page.complete == (next == total) else { throw MacRemoteHostError.invalidResponse }
            for entry in page.entries {
                switch entry {
                case .assistant(let through, _, _, _, _):
                    guard through.identity.conversation_id == conversationID,
                          through.identity.run_id == runID,
                          through.identity.source_store_epoch == seal.identity.source_store_epoch else {
                        throw MacRemoteHostError.invalidResponse
                    }
                    _ = try await synchronizeAssistantJournal(through: through, conversationID: conversationID,
                        configuration: configuration, application: configurationStore.applicationPort)
                    recovered.append(through)
                    headCount += 1
                case .childReceipt:
                    // Presentation never decides whether a child is required,
                    // nor synthesizes a local task receipt from remote metadata.
                    childCount += 1
                }
            }
            after = next
        }
        guard headCount == heads, childCount == children else { throw MacRemoteHostError.invalidResponse }
        let committed = try application.commitReceivedAssistantRunTerminal(sourceHostID: sourceHostID, seal: seal)
        guard committed.seal == seal, committed.next_entry == seal.entry_count,
              committed.manifest_complete, committed.committed else { throw MacRemoteHostError.invalidResponse }
        return recovered
    }

    private func recoverTerminalEvent(conversationID: String, runID: String,
        configuration: MacRemoteHostConfiguration, expectedDigest: String? = nil) async throws -> MacLocalAgentEvent? {
        try Task.checkCancellation()
        let seal: MacAssistantRunTerminalSeal? = try await journalRequest(
            .terminalSeal(conversationID: conversationID, runID: runID), configuration: configuration)
        guard let seal else { return nil }
        guard expectedDigest == nil || seal.seal_digest == expectedDigest else { throw MacRemoteHostError.invalidResponse }
        _ = try await synchronizeSealedAssistantFrontier(seal, conversationID: conversationID,
            runID: runID, configuration: configuration)
        let usage: MacCommittedRunContextUsage? = try await journalRequest(.contextUsage(seal.identity), configuration: configuration)
        if let usage {
            try await receiveContextUsage(usage, conversationID: conversationID, runID: runID, configuration: configuration)
        }
        return MacLocalAgentEvent(kind: .status, text: "", title: nil, detail: nil, isError: false,
            assistantRunTerminalSealDigest: seal.seal_digest).bindingCanonicalRun(runID)
    }

    private func submissionFrontier(conversationID: String,
        target: MacRemoteSubmissionTarget) async throws -> AppleSubmissionFrontier {
        guard let host = target.configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        // Capture the displayed canonical parent before the source read. A newer
        // source parent is a reload requirement, not permission to silently rebase.
        let window = try configurationStore.applicationPort.loadConversationWindow(
            conversationID, limit: 1, contentByteLimit: 1)
        let parent = window.projection.messages.last?.messageID
        let identity = window.assistantJournalHeads.last?.identity
        guard parent == nil || identity?.assistant_message_id == parent else {
            throw MacRemoteHostError.invalidResponse
        }
        let admittedAssistant: String?
        if let identity {
            // A continuation journal can be the visible tail; source authority
            // remains the original admitted assistant, not that continuation.
            guard let terminal = try configurationStore.applicationPort.canonicalRunTerminal(
                conversationID: conversationID, runID: identity.run_id) else {
                throw MacRemoteHostError.invalidResponse
            }
            admittedAssistant = terminal.assistantMessageID
        } else { admittedAssistant = nil }
        let frontier: AppleSubmissionFrontier = try await authenticatedRead([
            "expected_host_id": host, "client_id": target.clientID, "conversation_id": conversationID,
            "expected_run_id": identity?.run_id as Any? ?? NSNull(),
            "assistant_message_id": admittedAssistant as Any? ?? NSNull()
        ], path: "chat/conversations/\(conversationID)/configuration", configuration: target.configuration)
        try frontier.validate(host: host, client: target.clientID, conversation: conversationID, observedParent: parent)
        return frontier
    }

    private func prepareAgentPayload(
        conversationID: String, submissionID: String, userMessageID: String, assistantMessageID: String,
        prompt: String, contextComponents: [MacCoreContextComponent], memoryEnabled: Bool,
        executionBackend: String, modelID: String, modelProviderID: String?, modelIntent: MacRemoteModelIntent?,
        target: MacRemoteSubmissionTarget, checkPreparation: (() throws -> Void)? = nil
    ) async throws -> (payload: [String: Any], toolPlan: MacRemoteHostToolPlan) {
        let configuration = target.configuration
        let frontier = try await submissionFrontier(conversationID: conversationID, target: target)
        let settings = try await fetchSettingsObject(configuration: configuration)
        try checkPreparation?()
        let plan: MacRemoteHostToolPlan = try await authenticatedRead(
            ["expected_host_id": configuration.expectedHostID ?? "", "client_id": target.clientID, "session_id": conversationID],
            path: "agent/tool-plan/prepare", configuration: configuration)
        try plan.validate(hostID: configuration.expectedHostID ?? "", clientID: target.clientID, sessionID: conversationID)
        try checkPreparation?()
        var payload: [String: Any] = [
            "messages": [["role": "user", "content": prompt]],
            "context_components": try MacRemoteContextPayload.encode(contextComponents),
            "memory_enabled": memoryEnabled, "execution_backend": executionBackend,
            "conversationId": conversationID, "submission_id": submissionID,
            "user_message_id": userMessageID, "assistant_message_id": assistantMessageID,
            "stream": true, "client_id": target.clientID, "tool_plan_ref": plan.referenceObject,
            "expected_configuration_revision": frontier.configuration_revision as Any? ?? NSNull(),
            "expected_parent_message_id": frontier.parent_message_id as Any? ?? NSNull(),
        ]
        if let expectedHostID = configuration.expectedHostID { payload["expected_host_id"] = expectedHostID }
        payload["expert_mentions"] = try MacRemoteContextPayload.mentions(contextComponents)
        payload["selected_experts"] = try MacRemoteContextPayload.selectedExperts(contextComponents)
        if let epoch = try MacRemoteContextPayload.selectionEpoch(contextComponents) { payload["expected_source_store_epoch"] = epoch }
        try MacRemoteModelPayload.apply(to: &payload, intent: modelIntent, settings: settings,
            expectedHostID: configuration.expectedHostID, executionBackend: executionBackend, modelID: modelID, modelProviderID: modelProviderID)
        return (payload, plan)
    }

    func prepareRoomRequest(snapshot: MacRoomRemoteRequestPreparation, modelIntent: MacRemoteModelIntent,
        modelID: String, modelProviderID: String?, memoryEnabled: Bool) async throws -> MacRemoteSubmissionIntent {
        let target = snapshot.target
        let application = configurationStore.applicationPort
        guard let intent = try application.remoteSubmissionIntent(conversationID: snapshot.conversationID),
              intent.identity.submission_id == snapshot.submissionID,
              intent.identity.source_host_id == target.configuration.expectedHostID,
              intent.identity.client_id == target.clientID else { throw MacRemoteHostError.invalidResponse }
        if intent.request_digest != nil { return intent }
        do {
            let (payload, _) = try await prepareAgentPayload(
                conversationID: intent.identity.conversation_id, submissionID: intent.identity.submission_id,
                userMessageID: intent.identity.user_message_id, assistantMessageID: intent.identity.assistant_message_id,
                prompt: snapshot.prompt, contextComponents: snapshot.contextComponents, memoryEnabled: memoryEnabled,
                executionBackend: "nola", modelID: modelID, modelProviderID: modelProviderID, modelIntent: modelIntent, target: target)
            let request = try AppleJSONCodec.decoder.decode(MacCanonicalJSONValue.self, from: JSONSerialization.data(withJSONObject: payload))
            return try application.bindRemoteSubmissionRequest(identity: intent.identity, request: request)
        } catch {
            _ = try? application.abandonPreparedRemoteSubmission(intent.identity)
            throw error
        }
    }

    func runBoundRoomRequest(identity: MacRemoteSubmissionIdentity, digest: String,
        target: MacRemoteSubmissionTarget) async -> AsyncThrowingStream<MacLocalAgentEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    guard identity.source_host_id == target.configuration.expectedHostID,
                          identity.client_id == target.clientID else { throw MacRemoteHostError.invalidResponse }
                    let original = try configurationStore.applicationPort.remoteSubmissionRequest(identity: identity, digest: digest)
                    guard var payload = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(original)) as? [String: Any] else {
                        throw MacRemoteHostError.invalidResponse
                    }
                    payload["request_digest"] = digest
                    runTargets[identity.conversation_id] = target
                    activeToolPlanOwners[identity.conversation_id] = ToolPlanOwner(runID: identity.submission_id)
                    try await streamAgentPayload(payload, path: "chat/conversations/\(identity.conversation_id)/messages",
                        conversationID: identity.conversation_id, configuration: target.configuration, continuation: continuation)
                } catch {
                    if !Task.isCancelled,
                       let receipt = try? await refreshSubmission(conversationID: identity.conversation_id,
                           target: target, cancel: false, expectedIdentity: identity),
                       receipt.phase == .rejected || receipt.phase == .cancelled {
                        continuation.yield(submissionEvent(receipt))
                        continuation.finish()
                        return
                    }
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func start(
        conversationID: String, submissionID: String, userMessageID: String, assistantMessageID: String,
        prompt: String, contextComponents: [MacCoreContextComponent], modelID: String, modelProviderID: String?,
        modelIntent: MacRemoteModelIntent?, memoryEnabled: Bool, executionBackend: String, externalSessionID: String?,
        submission: MacRemoteSubmissionControl, continuation: AsyncThrowingStream<MacLocalAgentEvent, Error>.Continuation
    ) async throws {
        guard submission.ticket.identity.conversationID == conversationID,
              submission.ticket.identity.submissionID == submissionID else {
            throw MacRunSubmissionTicket.SubmissionError.identityMismatch
        }
        try submission.ticket.checkPreparation()
        var (payload, toolPlan) = try await prepareAgentPayload(
            conversationID: conversationID, submissionID: submissionID, userMessageID: userMessageID,
            assistantMessageID: assistantMessageID, prompt: prompt, contextComponents: contextComponents,
            memoryEnabled: memoryEnabled, executionBackend: executionBackend, modelID: modelID,
            modelProviderID: modelProviderID, modelIntent: modelIntent, target: submission.target,
            checkPreparation: { try submission.ticket.checkPreparation() })
        payload["expert_dispatch"] = "main_agent"
        if let queuedMessageID = submission.queuedMessageID { payload["queued_message_id"] = queuedMessageID }
        if let command = submission.queuedUserCommandID {
            guard !command.isEmpty, command.utf8.count <= 128,
                  command == command.trimmingCharacters(in: .whitespacesAndNewlines),
                  !command.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains),
                  command == submissionID, userMessageID == "ui:\(command):user",
                  assistantMessageID == "\(command):assistant", executionBackend == "nola" else {
                throw MacRemoteHostError.invalidResponse
            }
            payload["queued_user_command_id"] = command
        }
        if let externalSessionID, !externalSessionID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            payload["external_session_id"] = externalSessionID
        }
        try await streamAgentPayload(payload, path: "chat/conversations/\(conversationID)/messages", conversationID: conversationID,
                                     configuration: submission.target.configuration, continuation: continuation,
                                     submission: submission, preparedToolPlan: toolPlan)
    }

    func resume(conversationID: String, expectedRunID: String) async -> AsyncThrowingStream<MacLocalAgentEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let observedTarget = observedRunTargets[conversationID].flatMap {
                        $0.runID == expectedRunID ? $0.target : nil
                    }
                    guard let configuration = observedTarget?.configuration ?? configuration(for: conversationID),
                          let hostID = configuration.expectedHostID else {
                        throw MacRemoteHostError.notConfigured
                    }
                    let application = configurationStore.applicationPort
                    guard let active = try application.activeRunIdentity(conversationID: conversationID),
                          active.runID == expectedRunID, let assistantID = active.assistantMessageID else {
                        throw MacRemoteHostError.invalidResponse
                    }
                    let inspection = try application.inspectRunRecovery(conversationID: conversationID,
                        expectedRunID: expectedRunID, assistantMessageID: assistantID)
                    try inspection.requireActiveRemoteSource(hostID)
                    let clientID = try observedTarget?.clientID ?? runTargets[conversationID]?.clientID ?? configurationStore.clientID()
                    let payload = try MacRemoteResumeRequest(conversationID: conversationID,
                        expectedRunID: expectedRunID, expectedHostID: hostID, clientID: clientID).payload()
                    let observedOwner = activeToolPlanOwners[conversationID]
                    let preparedPlan: MacRemoteHostToolPlan
                    if let existingPlan = activeToolPlans[conversationID], observedOwner?.runID == expectedRunID {
                        preparedPlan = existingPlan
                    } else {
                        preparedPlan = try await readRunToolPlan(configuration: configuration, clientID: clientID,
                            conversationID: conversationID, runID: expectedRunID, assistantID: assistantID)
                    }
                    try Task.checkCancellation()
                    // Original Run catalog fetch suspends this actor. A newer submission or
                    // resume may have taken ownership while it was in flight.
                    guard activeToolPlanOwners[conversationID] == observedOwner,
                          try application.activeRunIdentity(conversationID: conversationID)?.runID == expectedRunID else {
                        throw MacRemoteHostError.invalidResponse
                    }
                    // Adopt connection and plan together only after preparation
                    // still belongs to this Run. No await splits this adoption.
                    runTargets[conversationID] = MacRemoteSubmissionTarget(
                        configuration: configuration, clientID: clientID)
                    activeToolPlans[conversationID] = preparedPlan
                    activeToolPlanOwners[conversationID] = ToolPlanOwner(runID: expectedRunID)
                    try await streamAgentPayload(payload, path: "chat/conversations/\(conversationID)/messages",
                        conversationID: conversationID, configuration: configuration, continuation: continuation)
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func streamAgentPayload(_ payload: [String: Any], path: String, conversationID: String,
                                    configuration: MacRemoteHostConfiguration,
                                    continuation: AsyncThrowingStream<MacLocalAgentEvent, Error>.Continuation,
                                    submission: MacRemoteSubmissionControl? = nil,
                                    preparedToolPlan: MacRemoteHostToolPlan? = nil) async throws {
        var planOwner = activeToolPlanOwners[conversationID]
        let url = mobileURL(baseURL: configuration.baseURL, path: path)
        var wirePayload = payload
        var submissionIdentity: MacRemoteSubmissionIdentity?
        if let submission {
            guard let preparedToolPlan else { throw MacRemoteHostError.invalidResponse }
            try submission.ticket.claimDispatch()
            do { try await submission.beforeDispatch() }
            catch {
                submission.ticket.rejectBeforeTransport()
                throw error
            }
            do {
                guard let intent = try configurationStore.applicationPort.remoteSubmissionIntent(conversationID: conversationID),
                      intent.identity.submission_id == submission.ticket.identity.submissionID,
                      intent.identity.source_host_id == configuration.expectedHostID,
                      intent.identity.client_id == submission.target.clientID else { throw MacRemoteHostError.invalidResponse }
                let semanticRequest = try AppleJSONCodec.decoder.decode(MacCanonicalJSONValue.self,
                    from: JSONSerialization.data(withJSONObject: payload))
                let bound = try configurationStore.applicationPort.bindRemoteSubmissionRequest(
                    identity: intent.identity, request: semanticRequest)
                submissionIdentity = intent.identity
                guard bound.phase == .bound, let digest = bound.request_digest else { throw MacRemoteHostError.invalidResponse }
                wirePayload["request_digest"] = digest
            } catch {
                // Nothing was dispatched to the Host yet; abandon any unbound prepared intent
                // and mark the ticket rejected before transport so recovery does not trap the turn.
                if let intent = try? configurationStore.applicationPort.remoteSubmissionIntent(conversationID: conversationID),
                   intent.identity.submission_id == submission.ticket.identity.submissionID,
                   intent.request_digest == nil {
                    _ = try? configurationStore.applicationPort.abandonPreparedRemoteSubmission(intent.identity)
                }
                submission.ticket.rejectBeforeTransport()
                throw error
            }
            let owner = ToolPlanOwner(runID: submission.ticket.identity.submissionID)
            activeToolPlans[conversationID] = preparedToolPlan
            activeToolPlanOwners[conversationID] = owner
            planOwner = owner
            runTargets[conversationID] = submission.target
        }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: url, method: "POST", token: configuration.token, clientName: "nola-macos",
            timeout: 300, accept: "text/event-stream", jsonBody: wirePayload, encryptBody: true
        )
        let stream: AppleHTTPBodyStream
        do {
            stream = try await openEventStream(for: request)
        } catch let MacRemoteHostError.http(409, payload) {
            // Only an authenticated refusal of this exact queue submission
            // can discard the overlay. A lost connection must stay recoverable.
            guard let submission, submission.queuedMessageID != nil,
                  let identity = submissionIdentity, submission.ticket.phase == .dispatching,
                  let envelope = try? JSONSerialization.jsonObject(with: Data(payload.utf8)) as? [String: Any],
                  envelope["type"] as? String == "encrypted",
                  let rejection = try? AppleMobileBridgeCrypto.decryptJSON(envelope, token: configuration.token),
                  rejection["code"] as? String == "queued_message_stale" else {
                throw MacRemoteHostError.http(409, payload)
            }
            _ = try configurationStore.applicationPort.abandonPreparedRemoteSubmission(identity)
            submission.ticket.rejectBeforeAdmission()
            if let owner = planOwner, activeToolPlanOwners[conversationID] == owner {
                retireToolPlan(conversationID: conversationID, owner: owner)
                runTargets.removeValue(forKey: conversationID)
            }
            throw MacApplicationServiceError.queuedMessageStale
        }
        defer { stream.cancel() }

        func tryRecoverStreamEnd() async -> Bool {
            guard !Task.isCancelled else { return false }
            if let submission,
               let refreshed = try? await refreshSubmission(conversationID: conversationID, target: submission.target,
                    cancel: false, expectedIdentity: submissionIdentity) {
                continuation.yield(submissionEvent(refreshed))
                if refreshed.phase == .admitted { submission.ticket.markAccepted() }
                if refreshed.phase == .rejected || refreshed.phase == .cancelled { return true }
            }
            if let owner = planOwner,
               let event = try? await recoverTerminalEvent(conversationID: conversationID, runID: owner.runID, configuration: configuration),
               terminalRetiresToolPlan(event, conversationID: conversationID, owner: owner, hostID: configuration.expectedHostID) {
                continuation.yield(event)
                return true
            }
            return false
        }

        var receivedTerminalEvent = false
        do {
            try await AppleSSEFrameParser.consumeFrames(stream: stream) { frame in
                guard let event = try await parseFrame(
                    frame, configuration: configuration, expectedConversationID: conversationID, expectedRunID: planOwner?.runID
                ) else { return false }
                if event.canonicalRunID == submission?.ticket.identity.submissionID { submission?.ticket.markAccepted() }
                if case .turnCompleted = event.v2Event {
                    activeToolPlans.removeValue(forKey: conversationID)
                    activeToolPlanOwners.removeValue(forKey: conversationID)
                    receivedTerminalEvent = true
                    continuation.yield(event); continuation.finish()
                    return true
                }
                if terminalRetiresToolPlan(event, conversationID: conversationID, owner: planOwner, hostID: configuration.expectedHostID) {
                    receivedTerminalEvent = true
                    continuation.yield(event); continuation.finish()
                    return true
                }
                continuation.yield(event)
                return false
            }
            if receivedTerminalEvent { return }
        } catch {
            if await tryRecoverStreamEnd() { continuation.finish(); return }
            throw error
        }
        if await tryRecoverStreamEnd() { continuation.finish(); return }
        throw MacRemoteHostError.transportInterrupted
    }

    func resolvePermission(
        request permissionRequest: MacRemotePermissionRequest,
        allow: Bool,
        scope: MacPermissionGrantScope = .once
    ) async throws {
        if permissionRequest.nonce.hasPrefix("v2-") {
            guard let configuration = configuration(for: permissionRequest.sessionID),
                  configuration.expectedHostID == permissionRequest.hostID else {
                throw MacRemoteHostError.notConfigured
            }
            try await v2RespondPermission(
                conversationID: permissionRequest.sessionID,
                requestID: permissionRequest.id,
                allow: allow,
                scope: scope.wireScope,
                configuration: configuration
            )
            return
        }
        try await sendPermissionDecision(request: permissionRequest, decision: permissionRequest.decision(allow: allow, scope: scope))
    }

    func providePermissionInstruction(request: MacRemotePermissionRequest, instruction: String) async throws {
        try await sendPermissionDecision(request: request, decision: request.instructionDecision(instruction))
    }

    private func readRunToolPlan(configuration: MacRemoteHostConfiguration, clientID: String,
                                 conversationID: String, runID: String, assistantID: String) async throws -> MacRemoteHostToolPlan {
        guard let hostID = configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        let plan: MacRemoteHostToolPlan = try await authenticatedRead(
            ["expected_host_id": hostID, "client_id": clientID, "session_id": conversationID,
             "expected_run_id": runID, "assistant_message_id": assistantID],
            path: "agent/tool-plan/read", configuration: configuration)
        try plan.validate(hostID: hostID, clientID: clientID, sessionID: conversationID)
        return plan
    }

    private func sendPermissionDecision(request permissionRequest: MacRemotePermissionRequest, decision: MacRemotePermissionDecision) async throws {
        guard !decision.resolution.isAllowed || permissionRequest.canApprove else { throw MacRemoteHostError.invalidResponse }
        let observed = observedPermissions[permissionRequest.nonce]
        guard observed == nil || observed?.request == permissionRequest else { throw MacRemoteHostError.invalidResponse }
        guard let configuration = observed?.target.configuration ?? configuration(for: permissionRequest.sessionID) else {
            throw MacRemoteHostError.notConfigured
        }
        let runID: String
        let assistantID: String
        if let observed {
            runID = observed.runID
            assistantID = observed.assistantID
        } else {
            guard let active = try configurationStore.applicationPort.activeRunIdentity(conversationID: permissionRequest.sessionID),
                  let messageID = active.assistantMessageID,
                  activeToolPlanOwners[permissionRequest.sessionID]?.runID == active.runID else {
                throw MacRemoteHostError.invalidResponse
            }
            runID = active.runID
            assistantID = messageID
        }
        let toolPlan = try await readRunToolPlan(configuration: configuration, clientID: permissionRequest.clientID,
            conversationID: permissionRequest.sessionID, runID: runID, assistantID: assistantID)
        guard toolPlan.reference.host_id == permissionRequest.hostID,
              permissionRequest.toolCatalogEvidence?.toolID == permissionRequest.toolName,
              observed == nil || observedPermissions[permissionRequest.nonce]?.request == permissionRequest else {
            throw MacRemoteHostError.invalidResponse
        }
        if observed == nil {
            guard activeToolPlanOwners[permissionRequest.sessionID]?.runID == runID,
                  try configurationStore.applicationPort.activeRunIdentity(conversationID: permissionRequest.sessionID)?.runID == runID else {
                throw MacRemoteHostError.invalidResponse
            }
        }
        // The original authenticated Run catalog describes availability, never consent.
        // Core validates this exact nonce/call/resource and the current user decision.
        var decisionPayload = decision.payload
        if case .authorization(let allow, let scope) = decision.resolution {
            decisionPayload["allow"] = allow
            decisionPayload["scope"] = scope.wireScope
        }
        try await mapClientError {
            let request = try AppleRemoteHostHTTP.makeRequest(
                url: mobileURL(baseURL: configuration.baseURL, path: "chat/conversations/\(permissionRequest.sessionID)/permission"),
                method: "POST", token: configuration.token, clientName: "nola-macos",
                jsonBody: decisionPayload, encryptBody: true
            )
            _ = try await AppleRemoteHostHTTP.send(request, session: NolaTailcatTransport.session)
        }
    }

    func sendTaskGuidance(
        conversationID: String,
        parentRunID: String,
        taskID: String,
        message: String,
        target: MacRemoteSubmissionTarget
    ) async throws -> AppleTaskGuidanceReceipt {
        guard let hostID = target.configuration.expectedHostID, !parentRunID.isEmpty else {
            throw AppleTaskGuidanceOutbox.Failure.invalidOwner
        }
        let configuration = target.configuration
        return try await AppleTaskGuidanceOutbox.shared.submit(hostId: hostID,
            conversationId: conversationID, parentRunId: parentRunID, taskId: taskID, message: message) { path, data in
                try await self.postTaskPayload(configuration: configuration, path: path, data: data)
            }
    }

    func requestTaskCancellation(
        conversationID: String,
        parentRunID: String,
        taskID: String,
        target: MacRemoteSubmissionTarget
    ) async throws -> AppleTaskCancellationReceipt {
        let configuration = target.configuration
        guard let hostID = configuration.expectedHostID else { throw MacRemoteHostError.notConfigured }
        let intent = AppleTaskCancellationIntent(hostId: hostID, conversationId: conversationID,
            parentRunId: parentRunID, taskId: taskID)
        return try await AppleTaskCancellationTransport.request(intent) { path, data in
            try await self.postTaskPayload(configuration: configuration, path: path, data: data)
        }
    }

    func cancelRun(identity: MacRemoteSubmissionIdentity) async throws {
        // Cancellation is a control request, not evidence that the Run ended.
        // Keep its permission receipt on failure and on acceptance; a delayed
        // HTTP completion must also never retire a newer Run's receipt.
        guard let configuration = observedRunTargets[identity.conversation_id].flatMap({ $0.runID == identity.submission_id ? $0.target.configuration : nil })
                ?? configuration(for: identity.conversation_id) else {
            throw MacRemoteHostError.notConfigured
        }
        try await cancelRun(identity: identity, configuration: configuration)
    }

    func cancelRun(
        identity: MacRemoteSubmissionIdentity,
        configuration: MacRemoteHostConfiguration
    ) async throws {
        guard identity.source_host_id == configuration.expectedHostID,
              try configurationStore.applicationPort.activeRunIdentity(conversationID: identity.conversation_id)?.runID == identity.submission_id else {
            throw MacRemoteHostError.invalidResponse
        }
        try await mapClientError {
            let request = try AppleRemoteHostHTTP.makeRequest(
                url: mobileURL(baseURL: configuration.baseURL, path: "chat/conversations/\(identity.conversation_id)/cancel"),
                method: "POST", token: configuration.token, clientName: "nola-macos", timeout: 20,
                jsonBody: try AppleRemoteCancellationRequest(identity: identity).object(),
                encryptBody: true, mobileCryptoHeader: false
            )
            _ = try await AppleRemoteHostHTTP.send(request, session: NolaTailcatTransport.session)
        }
    }

    func taskEvents(
        conversationID: String,
        afterCursor: Int64
    ) async -> AsyncThrowingStream<MacRemoteTaskProjectionEvent, Error> {
        AsyncThrowingStream { continuation in
            let producer = Task {
                do {
                    try await self.startTaskEvents(
                        conversationID: conversationID,
                        afterCursor: afterCursor,
                        continuation: continuation
                    )
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in producer.cancel() }
        }
    }

    private func startTaskEvents(
        conversationID: String,
        afterCursor: Int64,
        continuation: AsyncThrowingStream<MacRemoteTaskProjectionEvent, Error>.Continuation
    ) async throws {
        guard case .remote(let sourceHost, let epoch) = try configurationStore.applicationPort
            .conversationSourceOwner(conversationID: conversationID) else {
            throw MacRemoteHostError.invalidResponse
        }
        let configuration: MacRemoteHostConfiguration
        if let observed = observedRunTargets[conversationID] {
            guard observed.target.configuration.expectedHostID == sourceHost,
                  observed.target.expectedSourceStoreEpoch.map({ $0 == epoch }) != false else {
                throw MacRemoteHostError.invalidResponse
            }
            configuration = observed.target.configuration
            try await AppleTaskGuidanceOutbox.shared.recover(hostId: sourceHost,
                conversationId: conversationID, parentRunId: observed.runID) { path, data in
                    try await self.postTaskPayload(configuration: configuration, path: path, data: data)
                }
        } else {
            guard let source = configurationStore.configuration(sourceHostID: sourceHost),
                  source.expectedHostID == sourceHost else { throw MacRemoteHostError.notConfigured }
            configuration = source
        }
        let url = try AppleRemoteHostURL.taskEventsURL(baseURL: configuration.baseURL, useMobilePrefix: true,
            conversationID: conversationID, afterCursor: UInt64(max(0, afterCursor)), hostID: sourceHost, storeEpoch: epoch)
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: url, method: "GET", token: configuration.token,
            clientName: "nola-macos", timeout: 35, accept: "text/event-stream"
        )
        let stream = try await openEventStream(for: request)
        defer { stream.cancel() }
        try await mapClientError {
            try await AppleSSEFrameParser.consumeFrames(stream: stream) { frame in
                if let object = try AppleSSEFrameParser.decodeJSONFrame(frame, token: configuration.token),
                   let event = try MacRemoteTaskProjectionEvent.decode(object, expectedConversationID: conversationID) {
                    continuation.yield(event)
                }
                return false
            }
        }
        continuation.finish()
    }

    func saveConversationSelection(conversationID: String, title: String, profile: MacRemoteModelProfile?,
        allowCreate: Bool, target: MacRemoteSubmissionTarget) async throws {
        guard let host = target.configuration.expectedHostID, !host.isEmpty,
              profile.map({ $0.hostID == host }) ?? true else { throw MacRemoteHostError.invalidResponse }
        let selection: [String: Any] = profile.map { ["kind":"model", "profile_id":$0.profileID, "profile_revision":$0.revision] }
            ?? ["kind":"inherit"]
        func exchange(_ action: [String: Any]) async throws -> [String: Any] {
            let body = try JSONSerialization.data(withJSONObject: ["expected_host_id":host,
                "conversation_id":conversationID, "action":action])
            let data = try await postTaskPayload(configuration: target.configuration,
                path: "chat/conversations/\(conversationID)/configuration", data: body)
            guard let value = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                  value["source_host_id"] as? String == host, value["conversation_id"] as? String == conversationID,
                  let result = value["result"] as? [String: Any] else { throw MacRemoteHostError.invalidResponse }
            return result
        }
        let current = try await exchange(["type":"read"])
        let result: [String: Any]
        if current["status"] as? String == "not_found" {
            guard allowCreate else { throw MacRemoteHostError.invalidResponse }
            result = try await exchange(["type":"create", "title":title, "selection":selection])
        } else {
            guard current["status"] as? String == "read",
                  let revision = current["configuration_revision"] as? NSNumber, revision.int64Value > 0 else {
                throw MacRemoteHostError.invalidResponse
            }
            result = try await exchange(["type":"select", "expected_revision":revision, "selection":selection])
        }
        guard ["created", "committed"].contains(result["status"] as? String ?? ""),
              ((result["configuration_revision"] as? NSNumber)?.int64Value ?? 0) > 0 else {
            throw MacRemoteHostError.invalidResponse
        }
        if let expected = profile.map({ "configured:" + $0.profileID }) {
            guard result["model_selection_id"] as? String == expected else { throw MacRemoteHostError.invalidResponse }
        } else {
            guard result["model_selection_id"] is NSNull else { throw MacRemoteHostError.invalidResponse }
        }
    }

    func conversationProgress(conversationID: String, target: MacRemoteSubmissionTarget) async throws -> MacRemoteConversationProgress {
        guard let host = target.configuration.expectedHostID else { throw MacRemoteHostError.invalidResponse }
        let data = try await getTaskPayload(
            configuration: target.configuration,
            path: "chat/conversations/\(conversationID)/progress",
            queryItems: AppleRemoteHostURL.progressQuery(hostID: host, conversationID: conversationID,
                storeEpoch: target.expectedSourceStoreEpoch)
        )
        let value = try AppleJSONCodec.decoder.decode(MacRemoteConversationProgress.self, from: data)
        guard value.matches(owner: conversationID, host: host) else {
            throw MacRemoteHostError.invalidResponse
        }
        return value
    }

    func goalControl(_ intent: AppleGoalControlIntent, target: MacRemoteSubmissionTarget) async throws -> AppleGoalControlResponse {
        guard target.configuration.expectedHostID == intent.expected_host_id else { throw MacRemoteHostError.invalidResponse }
        let data = try await postTaskPayload(configuration: target.configuration,
            path: "chat/conversations/\(intent.conversation_id)/goal", data: AppleJSONCodec.encoder.encode(intent), acceptedStatuses: [200, 202, 409])
        let response = try AppleJSONCodec.decoder.decode(AppleGoalControlResponse.self, from: data)
        guard response.source_host_id == intent.expected_host_id else { throw MacRemoteHostError.invalidResponse }
        return response
    }

    private func sendMobileTaskPayload(
        method: String,
        configuration: MacRemoteHostConfiguration,
        path: String,
        queryItems: [URLQueryItem] = [],
        jsonBody: [String: Any]? = nil,
        acceptedStatuses: Set<Int>? = nil
    ) async throws -> Data {
        try await mapClientError {
            let baseURL = mobileURL(baseURL: configuration.baseURL, path: path)
            var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)
            if !queryItems.isEmpty { components?.queryItems = queryItems }
            let request = try AppleRemoteHostHTTP.makeRequest(
                url: components?.url ?? baseURL, method: method, token: configuration.token,
                clientName: "nola-macos", jsonBody: jsonBody, encryptBody: jsonBody != nil
            )
            let (data, _) = try await AppleRemoteHostHTTP.send(request, session: NolaTailcatTransport.session, acceptedStatusCodes: acceptedStatuses)
            let decoded = try AppleRemoteHostHTTP.decodeMobileResponseObject(data, token: configuration.token)
            return try JSONSerialization.data(withJSONObject: decoded)
        }
    }

    private func getTaskPayload(
        configuration: MacRemoteHostConfiguration, path: String, queryItems: [URLQueryItem], acceptedStatuses: Set<Int>? = nil
    ) async throws -> Data {
        try await sendMobileTaskPayload(method: "GET", configuration: configuration, path: path, queryItems: queryItems, acceptedStatuses: acceptedStatuses)
    }

    private func postTaskPayload(configuration: MacRemoteHostConfiguration, path: String, data: Data, acceptedStatuses: Set<Int>? = nil) async throws -> Data {
        guard let payload = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw MacRemoteHostError.invalidResponse }
        return try await sendMobileTaskPayload(method: "POST", configuration: configuration, path: path, jsonBody: payload, acceptedStatuses: acceptedStatuses)
    }

    func parseFrame(
        _ frame: String,
        configuration: MacRemoteHostConfiguration,
        expectedConversationID: String,
        expectedRunID: String?
    ) async throws -> MacLocalAgentEvent? {
        guard let sourceHostID = configuration.expectedHostID,
              !expectedConversationID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw MacRemoteHostError.invalidResponse
        }
        guard var object = try await mapClientError({ try AppleSSEFrameParser.decodeJSONFrame(frame, token: configuration.token) }) else {
            return nil
        }
        if object["type"] as? String == "submission_receipt" {
            guard let rawReceipt = object["receipt"], JSONSerialization.isValidJSONObject(rawReceipt) else {
                throw MacRemoteHostError.invalidResponse
            }
            let receipt = try AppleJSONCodec.decoder.decode(MacSourceSubmissionReceipt.self,
                from: JSONSerialization.data(withJSONObject: rawReceipt))
            guard receipt.identity.source_host_id == sourceHostID,
                  receipt.identity.conversation_id == expectedConversationID,
                  receipt.identity.submission_id == expectedRunID else { throw MacRemoteHostError.invalidResponse }
            let accepted = try configurationStore.applicationPort.acceptRemoteSubmissionReceipt(receipt)
            return submissionEvent(accepted)
        }
        if object["type"] as? String == "context_usage" {
            // Notification values are untrusted hints. Resolve only the frozen
            // execution's admitted root and fetch its committed source record.
            guard let runID = expectedRunID,
                  object["session_id"] as? String == expectedConversationID,
                  let root = try admittedContextRoot(
                    conversationID: expectedConversationID, runID: runID) else {
                throw MacRemoteHostError.invalidResponse
            }
            let admission: MacRunMessageAdmissionCursor = try await journalRequest(
                .admissionHead(conversationID: expectedConversationID, runID: runID), configuration: configuration)
            guard admission.identity.conversation_id == expectedConversationID,
                  admission.identity.run_id == runID,
                  admission.identity.assistant_message_id == root else {
                throw MacRemoteHostError.invalidResponse
            }
            let usage: MacCommittedRunContextUsage? = try await journalRequest(
                .contextUsage(admission.identity), configuration: configuration)
            guard let usage else { return nil }
            guard usage.identity == admission.identity else { throw MacRemoteHostError.invalidResponse }
            try await receiveContextUsage(usage, conversationID: expectedConversationID, runID: runID,
                configuration: configuration)
            return MacLocalAgentEvent(kind: .status, text: "", title: nil,
                detail: "context_usage_committed", isError: false).bindingCanonicalRun(runID)
        }
        if ["assistant_journal_committed_v1", "assistant_run_terminal_committed_v1"].contains(object["type"] as? String ?? "") {
            guard object["source_host_id"] as? String == sourceHostID else {
                throw MacRemoteHostError.invalidResponse
            }
        }
        if object["type"] as? String == "assistant_run_terminal_committed_v1" {
            guard let expectedRunID, !expectedRunID.isEmpty,
                  object["run_id"] as? String == expectedRunID,
                  object["session_id"] as? String == expectedConversationID,
                  let digest = object["seal_digest"] as? String else { throw MacRemoteHostError.invalidResponse }
            guard let event = try await recoverTerminalEvent(conversationID: expectedConversationID,
                runID: expectedRunID, configuration: configuration, expectedDigest: digest) else {
                throw MacRemoteHostError.invalidResponse
            }
            return event
        }
        if object["type"] as? String == "assistant_journal_committed_v1" {
            let notification = try AppleJSONCodec.decoder.decode(MacAssistantJournalNotification.self,
                from: JSONSerialization.data(withJSONObject: object))
            guard notification.source_host_id == sourceHostID,
                  notification.session_id == expectedConversationID,
                  expectedRunID == nil || notification.through.identity.run_id == expectedRunID,
                  notification.session_id == notification.through.identity.conversation_id else {
                throw MacRemoteHostError.invalidResponse
            }
            let existing = try? configurationStore.applicationPort.assistantJournalReceptionState(
                sourceHostID: sourceHostID, through: notification.through)
            // Known owners already have durable admission. Only a new owner
            // needs a metadata fetch; ordinary text deltas stay incremental.
            if existing?.after.sequence == "0" || existing == nil {
                try await synchronizeRunMessageAdmissions(conversationID: expectedConversationID,
                    runID: notification.through.identity.run_id, configuration: configuration)
            }
            guard let accepted = try await AppleLiveJournalCatchUp.receive(notification.through, synchronize: { cursor in
                try await self.synchronizeAssistantJournal(through: cursor, conversationID: expectedConversationID,
                    configuration: configuration, application: self.configurationStore.applicationPort)
            }, heads: { after in
                try await self.journalRequest(.heads(conversationID: expectedConversationID,
                    runID: notification.through.identity.run_id, afterMessageID: after), configuration: configuration)
            }) else { return nil }
            // Content is durable locally before the cursor reaches the view.
            // This marker is neither an activity row nor a permission decision.
            return MacLocalAgentEvent(kind: .status, text: "", title: nil, detail: nil, isError: false,
                assistantJournalCursor: accepted).bindingCanonicalRun(notification.through.identity.run_id)
        }
        if object["type"] as? String == "status_notice" {
            // Transient Host retry / backoff notice (e.g. HTTP 429/5xx retry); not a protocol error.
            return nil
        }
        object["source_host_id"] = sourceHostID
        if let v2Event = decodeV2Event(
            from: object,
            sourceHostID: sourceHostID,
            expectedConversationID: expectedConversationID,
            expectedRunID: expectedRunID
        ) {
            return v2Event
        }
        if object["type"] as? String == "permission_request" {
            guard object["host_id"] as? String == sourceHostID,
                  object["client_id"] as? String == (try configurationStore.clientID()),
                  let expectedRunID, object["canonical_run_id"] as? String == expectedRunID,
                  object["session_id"] as? String == expectedConversationID,
                  permissionRequest(from: object) != nil else {
                throw MacRemoteHostError.invalidResponse
            }
            // Continue through the shared event decoder so its trace/request
            // identity checks remain in force as well as the remote evidence.
        }
        let trace = MacAgentTraceEnvelope.decode(object["trace"])
        let conversationID = trace?.conversationID ?? object["session_id"] as? String
        guard let conversationID,
              conversationID == expectedConversationID,
              JSONSerialization.isValidJSONObject(object),
              let canonicalData = try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys]),
              let canonicalLine = String(data: canonicalData, encoding: .utf8),
              let event = MacAgentHostRuntime.decode(
                line: canonicalLine,
                conversationID: conversationID,
                controlSessionID: conversationID
              ) else {
            throw MacRemoteHostError.invalidResponse
        }
        return event
    }

    private func permissionRequest(from object: [String: Any]) -> MacRemotePermissionRequest? {
        guard let instructions = MacPermissionInstruction.decode(object["permission_instructions"]) else { return nil }
        guard let id = object["id"] as? String,
              let allowConversation = object["allow_conversation"] as? Bool,
              let protocolVersion = (object["protocol_version"] as? NSNumber)?.intValue,
              protocolVersion == MacRemotePermissionRequest.supportedProtocolVersion,
              let nonce = object["nonce"] as? String,
              let hostID = object["host_id"] as? String,
              let clientID = object["client_id"] as? String,
              let sessionID = object["session_id"] as? String,
              let toolName = object["tool_name"] as? String,
              let toolCatalogEvidence = MacRemotePermissionToolEvidence.decode(object["tool_catalog_evidence"], toolName: toolName) else {
            return nil
        }
        let review = AppleRemoteHostHTTP.safeReviewText(from: object)
        let rawArgs = object["args"] as? [String: Any]
        let arguments = rawArgs.flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys]) }
        let rawPrefix = (object["suggested_prefix"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let suggestedPrefix = rawPrefix?.isEmpty == false ? rawPrefix : nil
        return MacRemotePermissionRequest(
            id: id,
            allowConversation: allowConversation,
            protocolVersion: protocolVersion,
            nonce: nonce,
            hostID: hostID,
            clientID: clientID,
            sessionID: sessionID,
            toolName: toolName,
            arguments: arguments.flatMap { String(data: $0, encoding: .utf8) } ?? "",
            permissionInstructions: instructions,
            supportsIntervention: object["supports_intervention"] as? Bool,
            callID: object["call_id"] as? String,
            reason: object["reason"] as? String ?? "",
            message: object["message"] as? String ?? "Allow this host tool once?",
            expiresAt: (object["expires_at"] as? NSNumber)?.int64Value,
            policyDigest: object["policy_digest"] as? String,
            manifestDigest: object["manifest_digest"] as? String,
            manifestValidUntilMs: (object["manifest_valid_until_ms"] as? NSNumber)?.int64Value,
            toolCatalogEvidence: toolCatalogEvidence,
            safeReviewText: review,
            taskID: (object["task_id"] as? String).flatMap { $0.isEmpty ? nil : $0 },
            subagentName: ((object["subagent_name"] as? String) ?? (object["agent_name"] as? String)).flatMap { $0.isEmpty ? nil : $0 },
            suggestedPrefix: suggestedPrefix,
            targetPreview: object["target_preview"] as? String
        )
    }

    private func mobileURL(baseURL: URL, path: String) -> URL {
        AppleRemoteHostURL.mobileBridgeURL(baseURL: baseURL, path: path)
    }

    private func decodeV2Event(
        from object: [String: Any],
        sourceHostID: String,
        expectedConversationID: String,
        expectedRunID: String?
    ) -> MacLocalAgentEvent? {
        guard let type = object["type"] as? String else { return nil }
        let frameConversationID = (object["conversation_id"] as? String) ?? (object["session_id"] as? String)
        if let frameConversationID, !frameConversationID.isEmpty, frameConversationID != expectedConversationID,
           type != "session_started", type != "turn_completed" {
            return nil
        }
        let clientID = type == "permission_requested" ? try? configurationStore.clientID() : nil
        return MacAgentHostRuntime.decodeV2StreamEvent(
            object: object, type: type, conversationID: expectedConversationID,
            hostID: sourceHostID, clientID: clientID ?? "nola-macos", runID: expectedRunID
        )?.bindingCanonicalRun(expectedRunID)
    }

    func v2RespondPermission(conversationID: String, requestID: String, allow: Bool, scope: String = "once", configuration: MacRemoteHostConfiguration) async throws {
        try await mapClientError {
            try await AppleRemoteHostAPI.v2RespondPermission(endpoint: endpoint(for: configuration), conversationID: conversationID, requestID: requestID, allow: allow, scope: scope)
        }
    }

    func v2RespondUserInput(conversationID: String, requestID: String, answer: String?) async throws {
        try await v2RespondUserInput(conversationID: conversationID, requestID: requestID, answer: answer, configuration: try requireConversationConfiguration(conversationID))
    }

    func v2RespondUserInput(conversationID: String, requestID: String, answer: String?, configuration: MacRemoteHostConfiguration) async throws {
        try await mapClientError {
            try await AppleRemoteHostAPI.v2RespondUserInput(endpoint: endpoint(for: configuration), conversationID: conversationID, requestID: requestID, answer: answer)
        }
    }

    @discardableResult
    func v2SubmitUiInteraction(conversationId: String, interactionData: Data) async throws -> Data {
        try await v2SubmitUiInteraction(conversationId: conversationId, interactionData: interactionData, configuration: try requireConversationConfiguration(conversationId))
    }

    @discardableResult
    func v2SubmitUiInteraction(conversationId: String, interactionData: Data, configuration: MacRemoteHostConfiguration) async throws -> Data {
        try await mapClientError {
            try await AppleRemoteHostAPI.v2SubmitUiInteractionData(endpoint: endpoint(for: configuration), conversationID: conversationId, interactionData: interactionData)
        }
    }

    func v2ListUiSurfaces(conversationId: String) async throws -> [String] {
        try await v2ListUiSurfaces(conversationId: conversationId, configuration: try requireConversationConfiguration(conversationId))
    }

    func v2ListUiSurfaces(conversationId: String, configuration: MacRemoteHostConfiguration) async throws -> [String] {
        let dicts = try await mapClientError { try await AppleRemoteHostAPI.v2ListUiSurfacesRaw(endpoint: endpoint(for: configuration), conversationID: conversationId) }
        return dicts.compactMap { dict in
            guard JSONSerialization.isValidJSONObject(dict),
                  let encoded = try? JSONSerialization.data(withJSONObject: dict, options: [.sortedKeys]) else { return nil }
            return String(data: encoded, encoding: .utf8)
        }
    }
}

struct MacMessagingChannelItem: Identifiable, Sendable {
    let id, kind, displayName, state: String
    let enabled, hasSecret: Bool
}

struct MacMessagingPairingCode: Identifiable, Sendable {
    var id: String { code }
    let code, senderId: String
}

struct MacMessagingChannelAccess: Sendable {
    let openDm: Bool
    let allowedUsers: [String]
    let feishuAppId, feishuDomain, weixinBaseUrl: String?
    let pendingPairings: [MacMessagingPairingCode]
}

struct MacWeixinQrStart: Sendable { let qrcode, qrcodeImgContent, baseUrl: String }
struct MacWeixinQrStatus: Sendable { let status: String; let confirmed: Bool; let redirectHost: String? }

struct MacMessagingChannelConversation: Codable, Identifiable, Sendable {
    var id: String { session_id }
    let session_id, title, chat_id, sender, workspace_root, last_message_preview: String
    let message_count: Int
    let created_at_ms, updated_at_ms: Int64

    enum CodingKeys: String, CodingKey { case session_id, title, chat_id, sender, workspace_root, message_count, last_message_preview, created_at_ms, updated_at_ms }

    init(session_id: String, title: String, chat_id: String, sender: String, workspace_root: String, message_count: Int, last_message_preview: String, created_at_ms: Int64, updated_at_ms: Int64) {
        self.session_id = session_id; self.title = title; self.chat_id = chat_id; self.sender = sender
        self.workspace_root = workspace_root; self.message_count = message_count; self.last_message_preview = last_message_preview
        self.created_at_ms = created_at_ms; self.updated_at_ms = updated_at_ms
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        session_id = try c.decode(String.self, forKey: .session_id)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        chat_id = try c.decodeIfPresent(String.self, forKey: .chat_id) ?? ""
        sender = try c.decodeIfPresent(String.self, forKey: .sender) ?? ""
        workspace_root = try c.decodeIfPresent(String.self, forKey: .workspace_root) ?? ""
        message_count = try c.decodeIfPresent(Int.self, forKey: .message_count) ?? 0
        last_message_preview = try c.decodeIfPresent(String.self, forKey: .last_message_preview) ?? ""
        created_at_ms = try c.decodeIfPresent(Int64.self, forKey: .created_at_ms) ?? 0
        updated_at_ms = try c.decodeIfPresent(Int64.self, forKey: .updated_at_ms) ?? 0
    }
}

struct MacMessagingChannelMessage: Codable, Identifiable, Sendable {
    var id: Int64 { seq }
    let seq, created_at_ms: Int64
    let direction, sender, chat_id, text: String

    enum CodingKeys: String, CodingKey { case seq, direction, sender, chat_id, text, created_at_ms }

    init(seq: Int64, direction: String, sender: String, chat_id: String, text: String, created_at_ms: Int64) {
        self.seq = seq; self.direction = direction; self.sender = sender; self.chat_id = chat_id; self.text = text; self.created_at_ms = created_at_ms
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        seq = try c.decodeIfPresent(Int64.self, forKey: .seq) ?? 0
        direction = try c.decodeIfPresent(String.self, forKey: .direction) ?? "inbound"
        sender = try c.decodeIfPresent(String.self, forKey: .sender) ?? ""
        chat_id = try c.decodeIfPresent(String.self, forKey: .chat_id) ?? ""
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        created_at_ms = try c.decodeIfPresent(Int64.self, forKey: .created_at_ms) ?? 0
    }
}

extension MacRemoteHostService {
    private nonisolated static let messagingChannelPathAllowed = CharacterSet.urlPathAllowed.subtracting(CharacterSet(charactersIn: "/"))

    private func encodedMessagingChannelID(_ id: String) -> String {
        id.addingPercentEncoding(withAllowedCharacters: Self.messagingChannelPathAllowed) ?? id
    }

    private func messagingPath(_ id: String, _ suffix: String = "") -> String {
        "/api/messaging-channels/\(encodedMessagingChannelID(id))\(suffix)"
    }

    private func performMessagingJSONRequest(
        method: String, path: String, queryItems: [URLQueryItem] = [], body: [String: Any]? = nil, timeoutInterval: TimeInterval = 20
    ) async throws -> [String: Any] {
        let targetBaseURL: URL
        let targetToken: String
        if let configuration = configurationStore.load() {
            targetBaseURL = configuration.baseURL; targetToken = configuration.token
        } else if case .ready(let info) = await MainActor.run(body: { MacManagedNolaServer.shared.state }) {
            if var loopback = URLComponents(url: info.origin, resolvingAgainstBaseURL: false), loopback.scheme == "http", let port = loopback.port {
                loopback.host = "127.0.0.1"; loopback.port = port
                targetBaseURL = loopback.url ?? info.origin
            } else {
                targetBaseURL = info.origin
            }
            targetToken = info.accessToken
        } else {
            throw MacRemoteHostError.notConfigured
        }
        var components = URLComponents(url: targetBaseURL, resolvingAgainstBaseURL: false)
        let basePath = components?.percentEncodedPath.trimmingCharacters(in: CharacterSet(charactersIn: "/")) ?? ""
        let relPath = path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        components?.percentEncodedPath = basePath.isEmpty ? "/\(relPath)" : "/\(basePath)/\(relPath)"
        if !queryItems.isEmpty { components?.queryItems = queryItems }
        guard let url = components?.url else { throw MacRemoteHostError.invalidResponse }
        let (data, http) = try await mapClientError {
            let request = try AppleRemoteHostHTTP.makeRequest(
                url: url, method: method, token: targetToken, clientName: "nola-macos",
                timeout: timeoutInterval, jsonBody: body, encryptBody: false, mobileCryptoHeader: false
            )
            return try await AppleRemoteHostHTTP.send(request, session: NolaTailcatTransport.session)
        }
        if http.statusCode == 204 && data.isEmpty { return [:] }
        guard let object = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] else { throw MacRemoteHostError.invalidResponse }
        return object
    }

    func fetchMessagingChannels() async throws -> [MacMessagingChannelItem] {
        let rows = (try await performMessagingJSONRequest(method: "GET", path: "/api/messaging-channels"))["channels"] as? [[String: Any]] ?? []
        return rows.compactMap { row in
            guard let id = (row["connection_id"] as? String) ?? (row["id"] as? String), !id.isEmpty else { return nil }
            let enabled = (row["enabled"] as? Bool) ?? false
            return MacMessagingChannelItem(
                id: id, kind: (row["kind"] as? String) ?? "telegram",
                displayName: (row["display_name"] as? String) ?? (row["name"] as? String) ?? id,
                state: (row["state"] as? String) ?? (enabled ? "ready" : "disabled"),
                enabled: enabled, hasSecret: (row["has_webhook_secret"] as? Bool) ?? false
            )
        }
    }

    func saveMessagingChannel(
        id: String, kind: String, displayName: String, secret: String?, feishuAppId: String?, feishuDomain: String?,
        weixinBaseUrl: String?, openDm: Bool, allowedUsers: [String], enabled: Bool, updateAccess: Bool = true
    ) async throws {
        var providerConfig: [String: Any] = [:]
        var accessBody: [String: Any] = ["open_dm": openDm, "allowed_users": allowedUsers]
        for (raw, cfgKey, accKey) in [(feishuAppId, "app_id", "feishu_app_id"), (feishuDomain, "domain", "feishu_domain"), (weixinBaseUrl, "base_url", "weixin_base_url")] {
            if let v = raw?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty {
                providerConfig[cfgKey] = v; accessBody[accKey] = v
            }
        }
        var payload: [String: Any] = [
            "connection_id": id, "kind": kind, "display_name": displayName.isEmpty ? id : displayName,
            "account_id": "", "credential_ref": "", "webhook_secret_ref": "", "verify_token_ref": "",
            "provider_config": providerConfig, "enabled": enabled,
        ]
        if let sec = secret?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty { payload["webhook_secret"] = sec }
        _ = try await performMessagingJSONRequest(method: "PUT", path: "/api/messaging-channels", body: payload)
        guard updateAccess else { return }
        _ = try await performMessagingJSONRequest(method: "PUT", path: messagingPath(id, "/access"), body: accessBody)
    }

    func updateMessagingChannelOpenDm(id: String, openDm: Bool) async throws {
        _ = try await performMessagingJSONRequest(method: "PUT", path: messagingPath(id, "/access"), body: ["open_dm": openDm])
    }

    func deleteMessagingChannel(id: String) async throws {
        _ = try await performMessagingJSONRequest(method: "DELETE", path: messagingPath(id))
    }

    func fetchMessagingChannelAccess(id: String) async throws -> MacMessagingChannelAccess {
        let obj = try await performMessagingJSONRequest(method: "GET", path: messagingPath(id, "/access"))
        let cfg = obj["config"] as? [String: Any] ?? [:]
        let pending = (obj["pending_pairings"] as? [[String: Any]] ?? []).compactMap { row -> MacMessagingPairingCode? in
            guard let code = row["code"] as? String, let sender = row["sender_id"] as? String else { return nil }
            return MacMessagingPairingCode(code: code, senderId: sender)
        }
        return MacMessagingChannelAccess(
            openDm: (cfg["open_dm"] as? Bool) ?? false, allowedUsers: cfg["allowed_users"] as? [String] ?? [],
            feishuAppId: cfg["feishu_app_id"] as? String, feishuDomain: cfg["feishu_domain"] as? String,
            weixinBaseUrl: cfg["weixin_base_url"] as? String, pendingPairings: pending
        )
    }

    func approveMessagingPairing(channelId: String, codeOrSender: String) async throws {
        _ = try await performMessagingJSONRequest(method: "POST", path: messagingPath(channelId, "/pairing/approve"), body: ["code": codeOrSender])
    }

    func startWeixinQrLogin(channelId: String, baseUrl: String?) async throws -> MacWeixinQrStart {
        var body: [String: Any] = [:]
        if let b = baseUrl?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty { body["base_url"] = b }
        let qr = (try await performMessagingJSONRequest(method: "POST", path: messagingPath(channelId, "/weixin/qr"), body: body))["qr"] as? [String: Any] ?? [:]
        guard let code = qr["qrcode"] as? String, !code.isEmpty else { throw MacRemoteHostError.invalidResponse }
        return MacWeixinQrStart(qrcode: code, qrcodeImgContent: (qr["qrcode_img_content"] as? String) ?? "", baseUrl: (qr["base_url"] as? String) ?? "")
    }

    func pollWeixinQrStatus(channelId: String, qrcode: String, baseUrl: String?) async throws -> MacWeixinQrStatus {
        var q = [URLQueryItem(name: "qrcode", value: qrcode)]
        if let b = baseUrl?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmpty { q.append(URLQueryItem(name: "base_url", value: b)) }
        let st = (try await performMessagingJSONRequest(method: "GET", path: messagingPath(channelId, "/weixin/qr/status"), queryItems: q, timeoutInterval: 45))["status"] as? [String: Any] ?? [:]
        return MacWeixinQrStatus(status: (st["status"] as? String) ?? "wait", confirmed: (st["confirmed"] as? Bool) ?? false, redirectHost: st["redirect_host"] as? String)
    }

    func fetchMessagingChannelConversations(id: String) async throws -> [MacMessagingChannelConversation] {
        let rows = (try await performMessagingJSONRequest(method: "GET", path: messagingPath(id, "/conversations")))["conversations"] as? [Any] ?? []
        return try AppleJSONCodec.decoder.decode([MacMessagingChannelConversation].self, from: JSONSerialization.data(withJSONObject: rows))
    }

    func fetchMessagingChannelMessages(channelID: String, sessionID: String) async throws -> [MacMessagingChannelMessage] {
        let path = messagingPath(channelID, "/conversations/\(encodedMessagingChannelID(sessionID))/messages")
        let rows = (try await performMessagingJSONRequest(method: "GET", path: path))["messages"] as? [Any] ?? []
        return try AppleJSONCodec.decoder.decode([MacMessagingChannelMessage].self, from: JSONSerialization.data(withJSONObject: rows))
    }
}

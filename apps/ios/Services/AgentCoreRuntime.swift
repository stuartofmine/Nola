// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

#if canImport(NolaCore)
import NolaCore
#endif

nonisolated public enum AgentCorePlatform: String, Codable, Sendable { case cli, ios, android, other }

nonisolated public enum AgentCoreExecutionMode: String, Codable, Sendable {
    case deviceLocal = "device_local", hostRemote = "host_remote", hybrid
}

nonisolated public enum AgentCoreInputOrigin: String, Codable, Sendable {
    case unknown
    case interactiveUser = "interactive_user"
    case goalInteractiveUser = "goal_interactive_user"
    case goalContinuation = "goal_continuation"
    case scheduledAction = "scheduled_action"
    case replay
    case systemRecovery = "system_recovery"
    case delegatedAgent = "delegated_agent"

    public var isAutomated: Bool {
        switch self {
        case .scheduledAction, .replay, .systemRecovery, .delegatedAgent, .goalContinuation: true
        case .unknown, .interactiveUser, .goalInteractiveUser: false
        }
    }
}

nonisolated public enum AgentCoreCapability: String, Codable, Sendable {
    case skillContext = "skill_context", none
    case dataSources = "data_sources"
    case filesRead = "files_read", filesWrite = "files_write"
    case process, network, background, camera, microphone, photos, location, calendar, reminders, contacts, health, notifications, clipboard, computer
}

nonisolated public enum AgentCorePermissionDecision: String, Codable, Sendable {
    case allowOnce = "allow_once", allowConversation = "allow_conversation", allowAlways = "allow_always", deny
}

nonisolated public struct AgentCoreTokenUsage: Codable, Sendable, Equatable {
    public var promptTokens, cachedInputTokens, cacheWriteInputTokens, completionTokens, totalTokens, reasoningTokens: Int?

    public init(promptTokens: Int? = nil, cachedInputTokens: Int? = nil, cacheWriteInputTokens: Int? = nil, completionTokens: Int? = nil, totalTokens: Int? = nil, reasoningTokens: Int? = nil) {
        self.promptTokens = promptTokens; self.cachedInputTokens = cachedInputTokens; self.cacheWriteInputTokens = cacheWriteInputTokens
        self.completionTokens = completionTokens; self.totalTokens = totalTokens; self.reasoningTokens = reasoningTokens
    }

    enum CodingKeys: String, CodingKey {
        case promptTokens = "prompt_tokens", cachedInputTokens = "cached_input_tokens", cacheWriteInputTokens = "cache_write_input_tokens"
        case completionTokens = "completion_tokens", totalTokens = "total_tokens", reasoningTokens = "reasoning_tokens"
    }
}

nonisolated public struct AgentCorePromptCacheDiagnostic: Codable, Sendable, Equatable {
    var cacheUsage: IOSConversationProjectionV1.CacheUsage? = nil
    public let schemaVersion: UInt32
    public let status: String
    public let identityStable: Bool
    public let identitySHA256: String?
    public let reasons: [String]
    public let fragmentChanges: [AgentCorePromptCacheFragmentChange]?
    public let cacheReadInputTokens, cacheWriteInputTokens: Int?

    enum CodingKeys: String, CodingKey {
        case cacheUsage, schemaVersion, status, identityStable, reasons, fragmentChanges, cacheReadInputTokens, cacheWriteInputTokens
        case identitySHA256 = "identitySha256"
    }
}

nonisolated public struct AgentCorePromptCacheFragmentChange: Codable, Sendable, Equatable {
    public let fragmentId, kind: String
}

nonisolated public struct AgentCoreRuntimeConfig: Codable, Sendable {
    static let localHostID = "ios-local"
    public var platform: AgentCorePlatform
    public var executionMode: AgentCoreExecutionMode
    public var hostId, model, stablePromptDigest: String?
    public var promptFragmentIds: [String]
    public var stablePromptFragmentDigests: [String: String]?
    public var maxIterations: Int
    public var contextWindowTokens: Int?
    public var reservedOutputTokens: Int
    public var grantedCapabilities: [AgentCoreCapability]
    public var permissionProfile: ApplePermissionMode

    public init(
        platform: AgentCorePlatform = .ios, executionMode: AgentCoreExecutionMode = .deviceLocal,
        hostId: String? = nil, model: String? = nil, stablePromptDigest: String? = nil,
        promptFragmentIds: [String] = [], stablePromptFragmentDigests: [String: String]? = nil,
        maxIterations: Int = 0, contextWindowTokens: Int? = nil, reservedOutputTokens: Int = 4_096,
        grantedCapabilities: [AgentCoreCapability] = [.network], permissionProfile: ApplePermissionMode = .workspaceAuto
    ) {
        self.platform = platform; self.executionMode = executionMode; self.hostId = hostId; self.model = model
        self.stablePromptDigest = stablePromptDigest; self.promptFragmentIds = promptFragmentIds
        self.stablePromptFragmentDigests = stablePromptFragmentDigests; self.maxIterations = maxIterations
        self.contextWindowTokens = contextWindowTokens; self.reservedOutputTokens = reservedOutputTokens
        self.grantedCapabilities = grantedCapabilities; self.permissionProfile = permissionProfile
    }

    enum CodingKeys: String, CodingKey {
        case platform, model
        case executionMode = "execution_mode", hostId = "host_id", stablePromptDigest = "stable_prompt_digest"
        case promptFragmentIds = "prompt_fragment_ids", stablePromptFragmentDigests = "stable_prompt_fragment_digests"
        case maxIterations = "max_iterations", contextWindowTokens = "context_window_tokens", reservedOutputTokens = "reserved_output_tokens"
        case grantedCapabilities = "granted_capabilities", permissionProfile = "permission_profile"
    }
}

nonisolated public struct AgentCorePermissionProjection: Codable, Sendable {
    public let revision: UInt64
    public let pending: [AgentCorePendingPermissionRequest]
    public var activePolicy: AgentActivePermissionPolicy? = nil
    enum CodingKeys: String, CodingKey { case revision, pending, activePolicy = "active_policy" }
}

nonisolated public struct AgentActivePermissionPolicy: Codable, Sendable {
    public let runID: String
    public let configurationRevision: Int64
    public let profile: ApplePermissionMode
    enum CodingKeys: String, CodingKey { case runID = "run_id", configurationRevision = "configuration_revision", profile }
}

nonisolated public struct AgentPermissionInstruction: Codable, Equatable, Sendable {
    public let permissionRequestId, instruction: String
    enum CodingKeys: String, CodingKey { case permissionRequestId = "permission_request_id", instruction }

    public static func decodeCore(_ value: AgentCoreJSONValue?) -> [Self]? {
        guard let value else { return [] }
        guard let data = try? AppleJSONCodec.encoder.encode(value),
              let object = try? JSONSerialization.jsonObject(with: data) else { return nil }
        return decode(object)
    }

    public static func decode(_ value: Any?) -> [Self]? {
        guard let value else { return [] }
        guard let records = value as? [[String: Any]],
              records.allSatisfy({ Set($0.keys) == ["permission_request_id", "instruction"] }),
              let data = try? JSONSerialization.data(withJSONObject: records),
              let result = try? AppleJSONCodec.decoder.decode([Self].self, from: data),
              result.allSatisfy({ !$0.permissionRequestId.isEmpty && !$0.instruction.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else { return nil }
        return result
    }
}

nonisolated public struct AgentCorePendingPermissionRequest: Codable, Sendable {
    public let allowConversation: Bool
    public let requestId, turnId, callId, capabilityId, resource, permissionDomain, rationale: String
    public let arguments, evaluation: AgentCoreJSONValue
    public let permissionInstructions: [AgentPermissionInstruction]?

    enum CodingKeys: String, CodingKey {
        case resource, arguments, rationale, evaluation
        case allowConversation = "allow_conversation", permissionInstructions = "permission_instructions"
        case permissionDomain = "permission_domain", requestId = "request_id", turnId = "turn_id"
        case callId = "call_id", capabilityId = "capability_id"
    }
}

nonisolated public enum AgentCoreRuntimeError: LocalizedError {
    case libraryUnavailable, incompatibleABI(UInt32), runtimeCreationFailed, missingResult, invalidUTF8
    case core(String), coreProtocol(message: String, code: String, category: String)

    public var errorDescription: String? {
        switch self {
        case .libraryUnavailable: "NolaCore static library is unavailable"
        case .incompatibleABI(let version): "Unsupported NolaCore ABI version: \(version)"
        case .runtimeCreationFailed: "Failed to create NolaCore agent runtime"
        case .missingResult: "NolaCore returned no result"
        case .invalidUTF8: "NolaCore returned invalid UTF-8"
        case .core(let message), .coreProtocol(let message, _, _): message
        }
    }
}

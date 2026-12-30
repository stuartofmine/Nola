// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements WebAgentProvider logic in the iOS LLM integration layer.
// - Interfaces:
//   - HostAgentToolEvent
//   - HostAgentPermissionRequest
//   - WebAgentStreamEvent
//   - WebAgentEventStreaming
//   - WebAgentProvider
// - APIs:
//   - none
//
import Foundation
import CryptoKit
import Security

private func decodeLossyArray<Element: Decodable, Key: CodingKey>(_ type: Element.Type, from container: KeyedDecodingContainer<Key>, forKey key: Key) -> [Element] { AppleLossyDecoding.array(type, from: container, forKey: key) }
private func decodeLossyStringArray<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> [String]? { AppleLossyDecoding.stringArray(container, key) }
nonisolated private func decodeString<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> String? { AppleLossyDecoding.string(container, key) }
nonisolated private func decodeFirstNonBlankString<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ keys: Key...) -> String? {
    for key in keys { if let v = AppleLossyDecoding.string(container, key), !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return v } }
    return nil
}
private func decodeBoolish<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> Bool? { AppleLossyDecoding.boolish(container, key) }

nonisolated public struct HostAgentToolEvent: Identifiable, Codable, Equatable, Sendable {
    nonisolated public enum Status: String, Codable, Sendable { case running, succeeded, failed, cancelled, permissionRequired }
    public let id, name, argsPreview, display, text: String
    public let status: Status
    public let screenshotURL, finalURL, downloadURL: URL?
    public let pageTitle, downloadFilename, screenshotWarning: String?
    public let sensitive: Bool
    // Only the typed ToolFinished path can identify text as a Core summary.
    // Legacy metadata can contain arbitrary command output in the same field.
    let textIsCoreSummary: Bool

    public init(id: String, name: String, argsPreview: String = "", status: Status, display: String = "", text: String = "",
                screenshotURL: URL? = nil, finalURL: URL? = nil, pageTitle: String? = nil, downloadURL: URL? = nil,
                downloadFilename: String? = nil, screenshotWarning: String? = nil, sensitive: Bool = false, textIsCoreSummary: Bool = false) {
        self.id = id; self.name = name; self.argsPreview = argsPreview; self.status = status
        self.display = display; self.text = text; self.screenshotURL = screenshotURL; self.finalURL = finalURL
        self.pageTitle = pageTitle; self.downloadURL = downloadURL; self.downloadFilename = downloadFilename
        self.screenshotWarning = screenshotWarning; self.sensitive = sensitive
        self.textIsCoreSummary = textIsCoreSummary
    }

    private enum CodingKeys: String, CodingKey {
        case id, name, argsPreview, status, display, text, screenshotURL, finalURL, pageTitle, downloadURL, downloadFilename, screenshotWarning, sensitive
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id); name = try c.decode(String.self, forKey: .name)
        argsPreview = try c.decodeIfPresent(String.self, forKey: .argsPreview) ?? ""
        status = try c.decode(Status.self, forKey: .status)
        display = try c.decodeIfPresent(String.self, forKey: .display) ?? ""
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        screenshotURL = try c.decodeIfPresent(URL.self, forKey: .screenshotURL); finalURL = try c.decodeIfPresent(URL.self, forKey: .finalURL)
        pageTitle = try c.decodeIfPresent(String.self, forKey: .pageTitle); downloadURL = try c.decodeIfPresent(URL.self, forKey: .downloadURL)
        downloadFilename = try c.decodeIfPresent(String.self, forKey: .downloadFilename); screenshotWarning = try c.decodeIfPresent(String.self, forKey: .screenshotWarning)
        sensitive = try c.decodeIfPresent(Bool.self, forKey: .sensitive) ?? false
        textIsCoreSummary = false
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(id, forKey: .id); try c.encode(name, forKey: .name); try c.encode(argsPreview, forKey: .argsPreview)
        try c.encode(status, forKey: .status); try c.encode(display, forKey: .display); try c.encode(text, forKey: .text)
        try c.encodeIfPresent(screenshotURL, forKey: .screenshotURL); try c.encodeIfPresent(finalURL, forKey: .finalURL)
        try c.encodeIfPresent(pageTitle, forKey: .pageTitle); try c.encodeIfPresent(downloadURL, forKey: .downloadURL)
        try c.encodeIfPresent(downloadFilename, forKey: .downloadFilename); try c.encodeIfPresent(screenshotWarning, forKey: .screenshotWarning)
        if sensitive { try c.encode(true, forKey: .sensitive) }
    }

    public nonisolated var isBrowserTool: Bool { name.hasPrefix("chrome_native_") }
    public nonisolated var isComputerTool: Bool { name.hasPrefix("computer_") }
    public nonisolated var redactedArgsPreview: String { Self.redactSensitiveContent(argsPreview) }
    public nonisolated var redactedDisplay: String { Self.redactSensitiveContent(display) }
    public nonisolated var redactedText: String { Self.redactSensitiveContent(text) }
    public nonisolated var redactedScreenshotWarning: String { Self.redactSensitiveContent(screenshotWarning ?? "") }
    public nonisolated var containsSensitiveData: Bool {
        sensitive || Self.containsSensitiveData(in: [argsPreview, display, text, screenshotURL?.absoluteString, finalURL?.absoluteString, downloadURL?.absoluteString, pageTitle, downloadFilename, screenshotWarning].compactMap { $0 }.joined(separator: "\n"))
    }

    // A single expanded tool can redraw for every stream delta. Compile the
    // existing checks once, and fail closed if a pattern cannot be compiled.
    private static let sensitivePatterns = [
            #"(?i)client[_\s-]?secret"#, #"(?i)api[_\s-]?key"#, #"(?i)access[_\s-]?token"#, #"(?i)refresh[_\s-]?token"#,
            #"(?i)id[_\s-]?token"#, #"(?i)"?(?:token|secret|cookie|session(?:[_\s-]?id)?|auth)"?\s*[:=]"#,
            #"(?i)authorization"#, #"(?i)password"#, #"(?i)private[_\s-]?key"#, #"(?i)credential"#,
            #"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{8,}"#, #"sk-[A-Za-z0-9_-]{16,}"#, #"GOCSPX-[A-Za-z0-9_-]+"#,
            #"gh[pousr]_[A-Za-z0-9_]{20,}"#, #"github_pat_[A-Za-z0-9_]{20,}"#, #"-----BEGIN [A-Z ]*PRIVATE KEY-----"#,
    ].map { try? NSRegularExpression(pattern: $0) }

    public nonisolated static func containsSensitiveData(in text: String) -> Bool {
        guard !text.isEmpty else { return false }
        let range = NSRange(text.startIndex..., in: text)
        return sensitivePatterns.contains { pattern in
            guard let pattern else { return true }
            return pattern.firstMatch(in: text, range: range) != nil
        }
    }

    public nonisolated static func redactSensitiveContent(_ text: String) -> String {
        [
            (#"(?is)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----"#, "[敏感密钥已隐藏]"),
            (#"(?i)("?(?:client[_\s-]?secret|api[_\s-]?key|access[_\s-]?token|refresh[_\s-]?token|id[_\s-]?token|token|secret|cookie|session(?:[_\s-]?id)?|auth|authorization|password|private[_\s-]?key|credential)"?\s*(?::|=|\bis\b)\s*"?)((?:Bearer\s+)?[^"\s,}]+)("?)"#, "$1[已隐藏]$3"),
            (#"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{8,}"#, "Bearer [已隐藏]"),
            (#"sk-[A-Za-z0-9_-]{16,}"#, "sk-[已隐藏]"), (#"GOCSPX-[A-Za-z0-9_-]+"#, "GOCSPX-[已隐藏]"),
            (#"gh[pousr]_[A-Za-z0-9_]{20,}"#, "gh[已隐藏]"), (#"github_pat_[A-Za-z0-9_]{20,}"#, "github_pat_[已隐藏]"),
        ].reduce(text) { $0.replacingOccurrences(of: $1.0, with: $1.1, options: .regularExpression) }
    }
}

public struct HostAgentPermissionRequest: Identifiable, Codable, Equatable {
    public let allowConversation: Bool
    public let supportsIntervention, requiresHostReview, deviceBridge: Bool?
    public let id, toolName, argsPreview, match, reason, message: String
    public let nonce, hostId, clientId, sessionId, canonicalRunID, originKind, taskID, suggestedPrefix: String?
    public let expiresAt: Int64?
    public let protocolVersion: Int?
    public let permissionInstructions: [AgentPermissionInstruction]?
    public var allowsIntervention: Bool { deviceBridge != true && supportsIntervention == true }
    public var canApprove: Bool {
        (requiresHostReview != true && (hostId == nil || deviceBridge == true)) || !argsPreview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    public init(
        id: String, allowConversation: Bool, supportsIntervention: Bool? = nil, toolName: String, argsPreview: String = "",
        match: String = "*", reason: String = "", message: String = "", nonce: String? = nil, hostId: String? = nil,
        clientId: String? = nil, sessionId: String? = nil, canonicalRunID: String? = nil, expiresAt: Int64? = nil,
        protocolVersion: Int? = nil, deviceBridge: Bool = false, requiresHostReview: Bool = false, originKind: String? = nil,
        taskID: String? = nil, permissionInstructions: [AgentPermissionInstruction] = [], suggestedPrefix: String? = nil
    ) {
        self.id = id; self.allowConversation = allowConversation; self.supportsIntervention = supportsIntervention
        self.toolName = toolName; self.argsPreview = argsPreview; self.match = match; self.reason = reason
        self.message = message; self.nonce = nonce; self.hostId = hostId; self.clientId = clientId
        self.sessionId = sessionId; self.canonicalRunID = canonicalRunID; self.expiresAt = expiresAt
        self.protocolVersion = protocolVersion; self.deviceBridge = deviceBridge; self.requiresHostReview = requiresHostReview
        self.originKind = originKind; self.taskID = taskID; self.permissionInstructions = permissionInstructions
        self.suggestedPrefix = suggestedPrefix
    }
}

public enum HostAgentPermissionDecision: Equatable, Sendable {
    case deny, allowOnce, allowConversation, allowAlways, returnToComposer, provideInstruction(String)

    public var isAllowed: Bool {
        switch self { case .allowOnce, .allowConversation, .allowAlways: true; default: false }
    }
    public var resolutionPayload: [String: Any] {
        switch self {
        case .provideInstruction(let instruction): return ["type": "intervention", "intervention": ["type": "provide_instruction", "instruction": instruction]]
        case .returnToComposer: return ["type": "intervention", "intervention": ["type": "return_to_composer"]]
        case .deny, .allowOnce, .allowConversation, .allowAlways: return ["type": "authorization", "decision": wireValue]
        }
    }
    nonisolated public static func validatedInstruction(_ text: String, requestID: String = "", existing: [AgentPermissionInstruction] = []) -> HostAgentPermissionDecision? {
        let instruction = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !instruction.isEmpty, instruction.utf8.count <= 4096, existing.count < 16 else { return nil }
        var bytes = instruction.utf8.count + requestID.utf8.count
        for record in existing {
            guard record.instruction.utf8.count <= 4096 else { return nil }
            bytes += record.instruction.utf8.count + record.permissionRequestId.utf8.count
            guard bytes <= 16_384 else { return nil }
        }
        return bytes <= 16_384 ? .provideInstruction(instruction) : nil
    }
    public var wireValue: String {
        switch self {
        case .deny: "deny"; case .allowOnce: "allow_once"; case .allowConversation: "allow_conversation"
        case .allowAlways: "allow_always"; case .returnToComposer: "return_to_composer"; case .provideInstruction: "provide_instruction"
        }
    }
}

public struct HostDeviceToolRequest: Identifiable, Sendable, Equatable {
    public let id, nonce, hostId, clientId, sessionId, toolName, argsPreview: String
    public let capability: AgentCoreCapability?
    public let policyDigest, manifestDigest: String?
    public let manifestValidUntilMs: Int64?
    public let arguments: AgentCoreJSONValue
    public let expiresAt: Int64
    public let protocolVersion: Int

    public init(
        id: String, nonce: String, hostId: String, clientId: String, sessionId: String, toolName: String,
        capability: AgentCoreCapability? = nil, policyDigest: String? = nil, manifestDigest: String? = nil,
        manifestValidUntilMs: Int64? = nil, arguments: AgentCoreJSONValue, argsPreview: String, expiresAt: Int64, protocolVersion: Int
    ) {
        self.id = id; self.nonce = nonce; self.hostId = hostId; self.clientId = clientId; self.sessionId = sessionId
        self.toolName = toolName; self.capability = capability; self.policyDigest = policyDigest
        self.manifestDigest = manifestDigest; self.manifestValidUntilMs = manifestValidUntilMs
        self.arguments = arguments; self.argsPreview = argsPreview; self.expiresAt = expiresAt; self.protocolVersion = protocolVersion
    }
}

public enum WebAgentStreamEvent {
    case coreTurnTerminal(AgentCoreTurnTerminalEnvelope, trace: AgentTraceEvent?)
    case coreTaskUpdated(AgentCoreTaskEventEnvelope)
    case corePermissionProjectionUpdated(AgentCorePermissionProjection)
    case coreMemoryRuntimeProjectionUpdated(AgentCoreJSONValue)
    case contextUsageUpdated(HostAgentContextUsageProjection)
    case assistantJournalCommitted(AgentCoreJSONValue)
    case assistantRunTerminalSealed(AgentCoreJSONValue)
    case submissionReceipt(AgentCoreJSONValue)
    case trace(AgentTraceEvent)
    case permissionRequest(HostAgentPermissionRequest, trace: AgentTraceEvent)
    case delegatedPermissionRequest(HostAgentPermissionRequest)
    case deviceToolRequest(HostDeviceToolRequest, trace: AgentTraceEvent)
    case externalSessionStarted(backendID: String, sessionID: String)
    case v2SessionStarted(sessionId: String)
    case v2TextDelta(String)
    case v2StreamReset
    case v2ModelRetry(message: String)
    case v2ReasoningDelta(String)
    case v2ToolStarted(callID: String, name: String, arguments: String? = nil)
    case v2ToolFinished(callID: String, name: String, isError: Bool, summary: String, cancelled: Bool = false)
    case v2Compacted(summary: String)
    case v2UiSurface(AgentCoreJSONValue)
    case v2PermissionRequested(requestID: String, tool: String, reason: String, allowSessionGrant: Bool, preview: String, target: String, suggestedPrefix: String? = nil)
    case v2UserQuestion(requestID: String, question: String, options: [String])
    case v2UserQuestionResolved(requestID: String)
    case v2TurnCompleted(sessionID: String, finalText: String, cancelled: Bool = false, incomplete: Bool = false)
    case error(String)
}

public struct HostAgentContextUsageProjection: Codable, Sendable, Equatable {
    public let protocolVersion, usedTokens, contextWindowTokens, promptTokenLimit, reservedOutputTokens: Int
    public let sessionID, sourceHostID: String
    public let messageTokens, toolSchemaTokens, componentTokens, toolResultTokens, conversationTokens, messageCount, toolCount: Int?
    public let breakdownStatus: String?
    public let usagePercent: Double

    private enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol_version", sessionID = "session_id", sourceHostID = "source_host_id"
        case usedTokens = "used_tokens", contextWindowTokens = "context_window_tokens", promptTokenLimit = "prompt_token_limit"
        case reservedOutputTokens = "reserved_output_tokens", messageTokens = "message_tokens", toolSchemaTokens = "tool_schema_tokens"
        case componentTokens = "component_tokens", toolResultTokens = "tool_result_tokens", conversationTokens = "conversation_tokens"
        case messageCount = "message_count", toolCount = "tool_count", breakdownStatus = "breakdown_status", usagePercent = "usage_percent"
    }
}

public extension HostAgentToolEvent {
    nonisolated static let conversationMetaKey = "hostToolEventsJSON"

    nonisolated static func encodeForConversationMeta(_ events: [HostAgentToolEvent]) -> String? {
        guard !events.isEmpty, let data = try? AppleJSONCodec.encoder.encode(events.map { $0.redactedForConversationMeta() }) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    nonisolated static func decodeFromConversationMeta(_ meta: [String: String]?) -> [HostAgentToolEvent] {
        guard let raw = meta?[conversationMetaKey], let data = raw.data(using: .utf8),
              let events = try? AppleJSONCodec.decoder.decode([HostAgentToolEvent].self, from: data) else { return [] }
        return events
    }

    nonisolated private func redactedForConversationMeta() -> HostAgentToolEvent {
        let s = containsSensitiveData
        return HostAgentToolEvent(
            id: id, name: name, argsPreview: s ? "" : Self.redactSensitiveContent(argsPreview), status: status,
            display: Self.redactSensitiveContent(display), text: s ? "" : Self.redactSensitiveContent(text),
            screenshotURL: s ? nil : screenshotURL, finalURL: s ? nil : finalURL,
            pageTitle: s ? nil : pageTitle.map(Self.redactSensitiveContent), downloadURL: s ? nil : downloadURL,
            downloadFilename: s ? nil : downloadFilename.map(Self.redactSensitiveContent),
            screenshotWarning: screenshotWarning.map(Self.redactSensitiveContent), sensitive: s
        )
    }
}

public protocol WebAgentEventStreaming {
    func generateAgentEventStream(input: ModelInput) -> AsyncThrowingStream<WebAgentStreamEvent, Error>
}

nonisolated struct WebAgentTransportResponse: Sendable {
    let bytes: AsyncThrowingStream<UInt8, Error>
    let response: URLResponse
}

nonisolated public struct WebAgentTaskProjectionEvent: Sendable {
    public let conversationId: String
    public let cursor: UInt64
    public let projection: AgentCoreTaskProjection?
    let items: [AppleHostTaskListItem]?

    static func decode(_ frame: [String: Any], conversationID: String, after cursorFloor: UInt64) throws -> Self {
        struct Envelope: Decodable {
            let conversationId: String?
            let conversation_id: String?
            let cursor: UInt64
        }
        let envelope = try AppleJSONCodec.decoder.decode(Envelope.self, from: JSONSerialization.data(withJSONObject: frame))
        guard let owner = envelope.conversationId ?? envelope.conversation_id, owner == conversationID,
              envelope.conversation_id.map({ $0 == owner }) != false, envelope.cursor >= cursorFloor,
              let object = frame["taskProjection"] as? [String: Any] else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        if let items = try AppleHostTaskListItem.decode(object, conversationID: owner) {
            return Self(conversationId: owner, cursor: envelope.cursor, projection: nil, items: items)
        }
        let projection = try AppleJSONCodec.decoder.decode(AgentCoreTaskProjection.self, from: JSONSerialization.data(withJSONObject: object))
        let coreOwners = Set(projection.tasks.values.map(\.ownerSessionId))
        guard coreOwners.count <= 1,
              object["session_id"].map({ value in
                  guard let coreSession = value as? String else { return false }
                  return coreOwners.isEmpty || coreOwners.contains(coreSession)
              }) != false,
              projection.tasks.allSatisfy({ $0.key == $0.value.id }) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return Self(conversationId: owner, cursor: envelope.cursor, projection: projection, items: nil)
    }
}

typealias WebAgentStreamLoader = @Sendable (URLRequest) async throws -> WebAgentTransportResponse

public struct WebAgentProvider: LLMClient, LLMRemoteAuxiliaryInvocationProviding, WebAgentEventStreaming, @unchecked Sendable {
    nonisolated public static let hostPermissionProtocolVersion = 1

    private static let defaultMaxIterations = 0

    private static func localized(_ key: String, value: String) -> String {
        NSLocalizedString(key, value: value, comment: "")
    }

    private static func localizedFormat(_ key: String, value: String, _ arguments: CVarArg...) -> String {
        String(format: localized(key, value: value), locale: Locale.current, arguments: arguments)
    }

    public struct Config: Codable, Equatable {
        public var baseURL: URL
        public var token, model, clientId: String
        public var pinnedCertificateSHA256, expectedHostId: String?

        public init(baseURL: URL, token: String, model: String = "", pinnedCertificateSHA256: String? = nil, expectedHostId: String? = nil, clientId: String? = nil) {
            self.baseURL = baseURL; self.token = token; self.model = model
            self.pinnedCertificateSHA256 = Self.normalizedFingerprint(pinnedCertificateSHA256)
            let normalizedHostId = expectedHostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            self.expectedHostId = normalizedHostId.isEmpty ? nil : normalizedHostId
            let trimmedClient = clientId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            self.clientId = trimmedClient.isEmpty ? Self.persistentClientId() : trimmedClient
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: self.expectedHostId, certificatePin: self.pinnedCertificateSHA256)
        }

        public static func normalizedFingerprint(_ value: String?) -> String? {
            let n = (value ?? "").filter(\.isHexDigit).uppercased()
            return n.count == 64 ? n : nil
        }

        private static func persistentClientId() -> String {
            let key = "nola.mobile.webHostClientId"
            if let existing = UserDefaults.standard.string(forKey: key), !existing.isEmpty { return existing }
            let generated = UUID().uuidString.lowercased()
            UserDefaults.standard.set(generated, forKey: key)
            return generated
        }

        public static var currentClientId: String { persistentClientId() }
    }

    public struct LoginResponse: Decodable {
        public let token: String
        public let token_type, local_user_id, display_name, email: String?
        public let expires_in: Int?
    }

    public struct HostUploadedSkill: Decodable, Equatable {
        public let name, content: String
        public let description, packageReference: String?
        public let enabled: Bool?
        private enum CodingKeys: String, CodingKey { case name, content, text, description, enabled, instructionsRef = "instructions_ref" }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            let rawName = decodeString(c, .name)?.trimmingCharacters(in: .whitespacesAndNewlines)
            name = rawName?.isEmpty == false ? rawName! : "Host Skill"
            content = decodeFirstNonBlankString(c, .content, .text) ?? ""
            description = decodeString(c, .description); enabled = decodeBoolish(c, .enabled)
            let ref = decodeString(c, .instructionsRef)
            packageReference = IOSGitHubSkillPackages.sourceURL(reference: ref) == nil ? nil : ref
        }
    }

    public struct HostUploadedDocument: Decodable, Equatable {
        public let name, content: String
        public let description, kind: String?
        public let enabled: Bool?
        private enum CodingKeys: String, CodingKey { case name, content, text, description, kind, enabled }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            let rawName = decodeString(c, .name)?.trimmingCharacters(in: .whitespacesAndNewlines)
            name = rawName?.isEmpty == false ? rawName! : "Host Document"
            content = decodeFirstNonBlankString(c, .content, .text) ?? ""
            description = decodeString(c, .description); kind = decodeString(c, .kind); enabled = decodeBoolish(c, .enabled)
        }
    }

    public struct HostMCPServer: Decodable, Equatable {
        private struct CatalogEntry: Decodable, Equatable {
            let label: String?
            private enum CodingKeys: String, CodingKey { case name, uri, uriTemplate, uri_template, id, title }
            init(from decoder: Decoder) throws {
                if let raw = try? decoder.singleValueContainer().decode(String.self) {
                    let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
                    label = trimmed.isEmpty ? nil : trimmed; return
                }
                let c = try decoder.container(keyedBy: CodingKeys.self)
                label = decodeFirstNonBlankString(c, .name, .uri, .uriTemplate, .uri_template, .id, .title)?.trimmingCharacters(in: .whitespacesAndNewlines)
            }
        }
        public let name, serverID, endpoint: String
        public let description, availability, protocolVersion: String?
        public let enabled: Bool?
        public let tools, resources, resourceTemplates, prompts: [String]
        private enum CodingKeys: String, CodingKey {
            case name, displayName = "display_name", serverID = "server_id", endpoint, url, description, enabled, availability
            case protocolVersion = "protocol_version", protocolVersionCamel = "protocolVersion"
            case tools, resources, resourceTemplates = "resource_templates", resourceTemplatesCamel = "resourceTemplates", prompts
        }
        private static func decodeCatalogNames(_ c: KeyedDecodingContainer<CodingKeys>, keys: CodingKeys...) -> [String] {
            for key in keys where c.contains(key) {
                if let map = try? c.decode([String: CatalogEntry].self, forKey: key) { return map.keys.sorted() }
                let names = decodeLossyArray(CatalogEntry.self, from: c, forKey: key).compactMap(\.label)
                if !names.isEmpty { return names }
                if let strings = decodeLossyStringArray(c, key), !strings.isEmpty { return strings }
            }
            return []
        }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            let rawName = decodeFirstNonBlankString(c, .displayName, .name, .serverID)?.trimmingCharacters(in: .whitespacesAndNewlines)
            name = rawName?.isEmpty == false ? rawName! : "MCP Server"
            serverID = decodeString(c, .serverID) ?? name
            endpoint = decodeFirstNonBlankString(c, .endpoint, .url) ?? ""
            description = decodeString(c, .description); enabled = decodeBoolish(c, .enabled)
            availability = decodeString(c, .availability); protocolVersion = decodeFirstNonBlankString(c, .protocolVersion, .protocolVersionCamel)
            tools = Self.decodeCatalogNames(c, keys: .tools); resources = Self.decodeCatalogNames(c, keys: .resources)
            resourceTemplates = Self.decodeCatalogNames(c, keys: .resourceTemplates, .resourceTemplatesCamel)
            prompts = Self.decodeCatalogNames(c, keys: .prompts)
        }
    }

    public struct HostComputerUseStatus: Decodable, Equatable {
        public struct Host: Decodable, Equatable { public let host_id: String; public let capabilities: [String]?; public let last_seen_age_sec: Double? }
        public let feature_enabled, token_configured, connected: Bool?
        public let hosts: [Host]?
        public let tools: [String]?
        private enum CodingKeys: String, CodingKey { case feature_enabled, token_configured, connected, hosts, tools }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            feature_enabled = decodeBoolish(c, .feature_enabled); token_configured = decodeBoolish(c, .token_configured)
            connected = decodeBoolish(c, .connected); hosts = decodeLossyArray(Host.self, from: c, forKey: .hosts)
            tools = decodeLossyStringArray(c, .tools)
        }
    }

    public struct HostNativeBrowserStatus: Decodable, Equatable {
        public struct Host: Decodable, Equatable { public let host_id: String; public let capabilities: [String]?; public let last_seen_age_sec: Double? }
        public let token_configured, connected, structured_search: Bool?
        public let hosts: [Host]?
        public let tools: [String]?
        public let pending_commands, in_flight_commands: Int?
        private enum CodingKeys: String, CodingKey { case token_configured, connected, structured_search, hosts, tools, pending_commands, in_flight_commands }
        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            token_configured = decodeBoolish(c, .token_configured); connected = decodeBoolish(c, .connected)
            structured_search = decodeBoolish(c, .structured_search); hosts = decodeLossyArray(Host.self, from: c, forKey: .hosts)
            tools = decodeLossyStringArray(c, .tools)
            pending_commands = try? c.decodeIfPresent(Int.self, forKey: .pending_commands)
            in_flight_commands = try? c.decodeIfPresent(Int.self, forKey: .in_flight_commands)
        }
    }

    public struct HostAgentSettings: Decodable, Equatable {
        public struct Messaging: Decodable, Equatable {
            public struct Worker: Decodable, Equatable {
                public let enabled: Bool
                public init(enabled: Bool) { self.enabled = enabled }
                private enum CodingKeys: String, CodingKey { case enabled }
                public init(from decoder: Decoder) throws { enabled = decodeBoolish(try decoder.container(keyedBy: CodingKeys.self), .enabled) ?? false }
            }
            public struct Channel: Decodable, Equatable, Identifiable {
                public var id: String { connection_id }
                public let connection_id, kind, state: String
                public let display_name, account_id, last_received_at: String?
                public let enabled: Bool
                private enum CodingKeys: String, CodingKey { case connection_id, id, kind, display_name, name, account_id, enabled, state, last_received_at }
                public init(from decoder: Decoder) throws {
                    let c = try decoder.container(keyedBy: CodingKeys.self)
                    if let cid = try c.decodeIfPresent(String.self, forKey: .connection_id), !cid.isEmpty { connection_id = cid }
                    else { connection_id = try c.decode(String.self, forKey: .id) }
                    kind = try c.decode(String.self, forKey: .kind)
                    display_name = decodeFirstNonBlankString(c, .display_name, .name)
                    account_id = try? c.decodeIfPresent(String.self, forKey: .account_id)
                    enabled = decodeBoolish(c, .enabled) ?? false
                    state = (try? c.decodeIfPresent(String.self, forKey: .state)) ?? "awaiting_verification"
                    last_received_at = try? c.decodeIfPresent(String.self, forKey: .last_received_at)
                }
            }
            public let worker: Worker
            public let channels: [Channel]
            public let error, management_path: String?
            private enum CodingKeys: String, CodingKey { case worker, channels, error, management_path }
            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                worker = (try? c.decodeIfPresent(Worker.self, forKey: .worker)) ?? Worker(enabled: false)
                channels = decodeLossyArray(Channel.self, from: c, forKey: .channels)
                error = try? c.decodeIfPresent(String.self, forKey: .error); management_path = try? c.decodeIfPresent(String.self, forKey: .management_path)
            }
        }

        public struct ExecutionBackend: Decodable, Equatable, Identifiable {
            public enum AvailabilityState: Equatable { case available, notInstalled, signInRequired, incompatible, unreachable, unavailable }
            public typealias Capabilities = AppleExecutionBackendCapabilities
            public typealias UsageQuota = AppleExecutionBackendUsageQuota
            public typealias Model = AppleExecutionBackendModel
            public var models: [Model]? = nil
            public let enabledModelIDs: [String]
            /// Every model, with the ones enabled on the computer first.
            public var modelChoices: [Model] {
                let all = models ?? []
                return all.filter { enabledModelIDs.contains($0.id) } + all.filter { !enabledModelIDs.contains($0.id) }
            }
            public let id, display_name, availability: String
            public let available: Bool?
            public let policyDenied: Bool
            public let executable_path, version, diagnostic, default_model_id, default_reasoning_effort: String?
            public let installCommands: [String]?
            public let capabilities: Capabilities
            public let usageQuota: UsageQuota?
            private enum CodingKeys: String, CodingKey {
                case models, id, display_name, availability, available, executable_path, version, diagnostic
                case policyDenied = "policy_denied", enabledModelIDs = "enabled_model_ids"
                case installCommands = "install_commands", default_model_id, default_reasoning_effort, capabilities, usageQuota = "usage_quota"
            }
            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                let id = try c.decode(String.self, forKey: .id); self.id = id
                display_name = (try? c.decodeIfPresent(String.self, forKey: .display_name)) ?? id
                let available = try? c.decodeIfPresent(Bool.self, forKey: .available); self.available = available
                policyDenied = (try? c.decodeIfPresent(Bool.self, forKey: .policyDenied)) ?? false
                availability = (try? c.decodeIfPresent(String.self, forKey: .availability)) ?? (available == true ? "available" : "unavailable")
                executable_path = try? c.decodeIfPresent(String.self, forKey: .executable_path); version = try? c.decodeIfPresent(String.self, forKey: .version)
                diagnostic = try? c.decodeIfPresent(String.self, forKey: .diagnostic)
                let decodedInstall = AppleLossyDecoding.installCommands(c, .installCommands)
                installCommands = decodedInstall.isEmpty ? nil : decodedInstall
                let decodedModels = AppleLossyDecoding.array(Model.self, from: c, forKey: .models)
                models = decodedModels.isEmpty ? nil : decodedModels
                enabledModelIDs = (try? c.decodeIfPresent([String].self, forKey: .enabledModelIDs)) ?? []
                default_model_id = try? c.decodeIfPresent(String.self, forKey: .default_model_id)
                default_reasoning_effort = try? c.decodeIfPresent(String.self, forKey: .default_reasoning_effort)
                capabilities = (try? c.decodeIfPresent(Capabilities.self, forKey: .capabilities)) ?? Capabilities()
                usageQuota = try? c.decodeIfPresent(UsageQuota.self, forKey: .usageQuota)
            }
            public var availabilityState: AvailabilityState {
                if policyDenied || availability == "policy_denied" { return .unavailable }
                return switch availability {
                case "available": .available; case "not_installed": .notInstalled; case "unauthenticated": .signInRequired
                case "incompatible": .incompatible; case "unreachable": .unreachable
                default: available == true ? .available : .unavailable
                }
            }
        }

        public struct HostIdentity: Decodable, Equatable {
            public let id: String
            public let name, display_name: String?
            public let permission_protocol_version: Int
            public var effectiveDisplayName: String? {
                [display_name, name].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first(where: { !$0.isEmpty })
            }
            private enum CodingKeys: String, CodingKey { case id, name, display_name, permission_protocol_version }
            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                id = try c.decode(String.self, forKey: .id); name = try? c.decodeIfPresent(String.self, forKey: .name)
                display_name = try? c.decodeIfPresent(String.self, forKey: .display_name)
                permission_protocol_version = try c.decode(Int.self, forKey: .permission_protocol_version)
                guard permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion else {
                    throw DecodingError.dataCorruptedError(forKey: .permission_protocol_version, in: c, debugDescription: "Unsupported host permission protocol version")
                }
            }
        }

        public struct HostModelProfile: Decodable, Equatable, Identifiable {
            public let id, displayName, modelName: String
            public let provider: String?
            public let source: String?
            public let enabled: Bool
            private enum CodingKeys: String, CodingKey { case id, profile_id, display_name, displayName, model_name, modelName, modelId, provider, source, enabled }
            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                let resolvedModel = decodeFirstNonBlankString(c, .model_name, .modelName, .modelId)
                let resolvedID = decodeFirstNonBlankString(c, .id, .profile_id) ?? resolvedModel ?? UUID().uuidString
                let resolvedDisplay = decodeFirstNonBlankString(c, .display_name, .displayName) ?? resolvedModel ?? resolvedID
                id = resolvedID; modelName = resolvedModel ?? resolvedDisplay; displayName = resolvedDisplay
                provider = decodeFirstNonBlankString(c, .provider)
                source = decodeFirstNonBlankString(c, .source)
                enabled = decodeBoolish(c, .enabled) ?? true
            }
        }

        public struct DefaultChatModelResolution: Decodable, Equatable {
            public let kind, profile_id, model_id, connection_id: String?
            private enum CodingKeys: String, CodingKey { case kind, profile_id, model_id, connection_id }
            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                kind = decodeFirstNonBlankString(c, .kind); profile_id = decodeFirstNonBlankString(c, .profile_id)
                model_id = decodeFirstNonBlankString(c, .model_id); connection_id = decodeFirstNonBlankString(c, .connection_id)
            }
        }

        public let uploaded_skills: [HostUploadedSkill]
        public let uploaded_documents: [HostUploadedDocument]
        public let mcp_servers: [HostMCPServer]
        public let enable_local_dev_tools, is_scratch_workspace: Bool?
        public let computer_use: HostComputerUseStatus?
        public let native_browser: HostNativeBrowserStatus?
        public let host_identity: HostIdentity?
        public let execution_backends: [ExecutionBackend]
        public let execution_backend, workspace_root, default_workspace_dir: String?
        public let messaging: Messaging?
        public let model_profiles: [HostModelProfile]
        public let default_chat_model_resolution: DefaultChatModelResolution?
        public let shared_root_dirs, recent_workspaces: [String]

        public var effectiveWorkspaceRoot: String? {
            [workspace_root, default_workspace_dir].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first(where: { !$0.isEmpty })
        }
        public var defaultModelProfileID: String? { default_chat_model_resolution?.profile_id }
        public var defaultModelID: String? { default_chat_model_resolution?.model_id }
        public func isDefaultModel(_ profile: HostModelProfile) -> Bool {
            if let pid = defaultModelProfileID, !pid.isEmpty, profile.id == pid { return true }
            if let mid = defaultModelID, !mid.isEmpty, profile.modelName == mid { return true }
            return false
        }

        private enum CodingKeys: String, CodingKey {
            case uploaded_skills, uploaded_documents, mcp_servers, enable_local_dev_tools, computer_use, native_browser
            case host_identity, execution_backends, execution_backend, messaging, model_profiles, default_chat_model_resolution
            case workspace_root, workspaceRoot, default_workspace_dir, shared_root_dirs, is_scratch_workspace, recent_workspaces
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            uploaded_skills = decodeLossyArray(HostUploadedSkill.self, from: c, forKey: .uploaded_skills)
            uploaded_documents = decodeLossyArray(HostUploadedDocument.self, from: c, forKey: .uploaded_documents)
            mcp_servers = decodeLossyArray(HostMCPServer.self, from: c, forKey: .mcp_servers)
            enable_local_dev_tools = decodeBoolish(c, .enable_local_dev_tools)
            computer_use = try? c.decodeIfPresent(HostComputerUseStatus.self, forKey: .computer_use)
            native_browser = try? c.decodeIfPresent(HostNativeBrowserStatus.self, forKey: .native_browser)
            host_identity = try c.decodeIfPresent(HostIdentity.self, forKey: .host_identity)
            execution_backends = decodeLossyArray(ExecutionBackend.self, from: c, forKey: .execution_backends)
            execution_backend = try? c.decodeIfPresent(String.self, forKey: .execution_backend)
            messaging = try? c.decodeIfPresent(Messaging.self, forKey: .messaging)
            model_profiles = decodeLossyArray(HostModelProfile.self, from: c, forKey: .model_profiles)
            default_chat_model_resolution = try? c.decodeIfPresent(DefaultChatModelResolution.self, forKey: .default_chat_model_resolution)
            workspace_root = decodeFirstNonBlankString(c, .workspace_root, .workspaceRoot)
            default_workspace_dir = decodeFirstNonBlankString(c, .default_workspace_dir)
            shared_root_dirs = decodeLossyStringArray(c, .shared_root_dirs) ?? []
            is_scratch_workspace = decodeBoolish(c, .is_scratch_workspace)
            recent_workspaces = decodeLossyStringArray(c, .recent_workspaces) ?? []
        }
    }

    private let config: Config
    private let streamLoader: WebAgentStreamLoader?

    public init(config: Config) {
        self.config = config; self.streamLoader = nil
        NolaTailcatTransport.register(baseURL: config.baseURL, token: config.token, hostID: config.expectedHostId, certificatePin: config.pinnedCertificateSHA256)
    }

    init(config: Config, streamLoader: @escaping WebAgentStreamLoader) { self.config = config; self.streamLoader = streamLoader }

    public static func login(baseURL: URL, email: String, password: String, pinnedCertificateSHA256: String? = nil) async throws -> LoginResponse {
        guard baseURL.scheme?.lowercased() == "https" || baseURL.host.map(isLoopbackHost) == true else {
            throw NolaError.llm(.invalidResponse(reason: "Password login requires HTTPS outside this device. Use a securely transferred access token for an HTTP LAN host."))
        }
        var request = URLRequest(url: mobileURL(baseURL: baseURL, path: "login"))
        request.httpMethod = "POST"; request.timeoutInterval = 20
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("nola-ios", forHTTPHeaderField: "X-Nola-Client")
        request.httpBody = try JSONSerialization.data(withJSONObject: ["email": email, "password": password])
        do {
            let (data, response) = try await makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256)).data(for: request)
            try validateHTTP(response: response, data: data)
            return try AppleJSONCodec.decoder.decode(LoginResponse.self, from: data)
        } catch { throw friendlyHostError(error, baseURL: baseURL) }
    }

    private static let insecureHostMessage = "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."

    private static func requireAllowedTransport(_ baseURL: URL) throws {
        guard MobileHostTransportPolicy.allows(baseURL) else { throw NolaError.llm(.invalidResponse(reason: insecureHostMessage)) }
    }

    static func makeEndpoint(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, registerPairedTailcat: Bool = true) throws -> AppleRemoteHostEndpoint {
        try requireAllowedTransport(baseURL)
        if registerPairedTailcat {
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL), certificatePin: pinnedCertificateSHA256)
        }
        return AppleRemoteHostEndpoint(baseURL: baseURL, token: token, clientName: "nola-ios", useMobilePrefix: false, session: makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256)))
    }

    private func endpoint() -> AppleRemoteHostEndpoint {
        AppleRemoteHostEndpoint(baseURL: config.baseURL, token: config.token, clientName: "nola-ios", useMobilePrefix: false, session: Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256))
    }

    private static func withEndpoint<T>(
        baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil,
        registerPairedTailcat: Bool = true, useMobileProviderFailure: Bool = false,
        _ body: (AppleRemoteHostEndpoint) async throws -> T
    ) async throws -> T {
        let ep = try makeEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, registerPairedTailcat: registerPairedTailcat)
        do { return try await body(ep) }
        catch { throw mapClientError(error, baseURL: baseURL, useMobileProviderFailure: useMobileProviderFailure) }
    }

    private static func withTransientEndpoint<T>(
        baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, expectedHostID: String? = nil,
        registerPairedIfUnset: Bool = true, _ body: (AppleRemoteHostEndpoint) async throws -> T
    ) async throws -> T {
        let resolvedHostID = expectedHostID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let registeredTransient = (resolvedHostID?.isEmpty == false)
        if let resolvedHostID, !resolvedHostID.isEmpty {
            NolaTailcatTransport.registerTransient(origin: baseURL, hostID: resolvedHostID, token: token, certificatePin: pinnedCertificateSHA256)
        } else if registerPairedIfUnset {
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL), certificatePin: pinnedCertificateSHA256)
        } else if let pairedHostID = ModelSelectionManager.pairedWebHostIdentity(for: baseURL) {
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: pairedHostID, certificatePin: pinnedCertificateSHA256)
        }
        let ep = try makeEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, registerPairedTailcat: false)
        do { return try await body(ep) }
        catch {
            if registeredTransient { NolaTailcatTransport.unregisterTransient(origin: baseURL) }
            throw mapClientError(error, baseURL: baseURL)
        }
    }

    private func withMappedV2<T>(_ body: (AppleRemoteHostEndpoint) async throws -> T) async throws -> T {
        do { return try await body(endpoint()) }
        catch let error as AppleRemoteHostClientError { throw Self.mapClientError(error, baseURL: config.baseURL) }
    }

    private func sendData(_ request: URLRequest, byteLimit: Int? = nil) async throws -> (Data, URLResponse) {
        if let streamLoader {
            let loaded = try await streamLoader(request)
            let data: Data
            if let byteLimit { data = try await AppleRemoteHostHTTP.collectBoundedBytes(loaded.bytes, limit: byteLimit) }
            else {
                var body = Data()
                for try await byte in loaded.bytes { body.append(byte) }
                data = body
            }
            return (data, loaded.response)
        }
        if let byteLimit {
            return try await AppleBoundedHTTP.read(request, session: endpoint().session, limit: byteLimit)
        }
        return try await endpoint().session.data(for: request)
    }

    private func sendStream(_ request: URLRequest, continuation: AsyncThrowingStream<WebAgentStreamEvent, Error>.Continuation) async throws {
        if let streamLoader {
            let loaded = try await streamLoader(request)
            try await consumeEvents(bytes: loaded.bytes, response: loaded.response, continuation: continuation)
        } else {
            let (stream, response) = try await AppleHTTPBodyStream.open(request, session: endpoint().session)
            defer { stream.cancel() }
            if !(200...299).contains(response.statusCode) {
                let body = try await stream.prefix(upTo: Self.errorResponseByteLimit)
                try validateStreamResponse(response, body: body)
            }
            try await AppleSSEFrameParser.consumeFrames(stream: stream) { raw in
                if let event = try Self.parseSSEPayload(raw, token: config.token) { continuation.yield(event) }
                return false
            }
        }
    }

    private static func mapClientError(_ error: Error, baseURL: URL, useMobileProviderFailure: Bool = false) -> Error {
        if let clientError = error as? AppleRemoteHostClientError {
            switch clientError {
            case .http(let status, let message):
                if status == 401 || (!useMobileProviderFailure && status == 403) {
                    return NolaError.llm(.invalidInput(reason: localizedFormat("chat.web_host.auth_failed", value: "Host authentication failed: %@", message)))
                }
                if useMobileProviderFailure {
                    return NolaError.llm(.providerFailure(code: "http_\(status)", message: message, retryable: status >= 500))
                }
                return NolaError.llm(.invalidResponse(reason: message))
            case .invalidEnvelope: return NolaError.llm(.invalidResponse(reason: "Invalid encrypted Web bridge event"))
            case .invalidURL: return NolaError.llm(.invalidResponse(reason: "Invalid host URL"))
            case .invalidResponse(let reason): return NolaError.llm(.invalidResponse(reason: reason))
            case .budgetExceeded(let reason): return IOSApplicationRuntimeError.rejected(reason)
            }
        }
        return friendlyHostError(error, baseURL: baseURL)
    }

    public static func validateToken(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, expectedHostID: String? = nil, retry: Bool = true) async throws {
        try requireAllowedTransport(baseURL)
        try await withTransientEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, expectedHostID: expectedHostID, registerPairedIfUnset: false) { ep in
            let req = try AppleRemoteHostHTTP.makeRequest(url: ep.url(path: "me"), method: "GET", token: token, clientName: "nola-ios", timeout: 50, mobileCryptoHeader: false, clearAuthorizationHeader: true)
            try await IOSHostReadGate.read(from: baseURL, retry: retry) {
                _ = try await AppleRemoteHostHTTP.send(req, session: ep.session)
            }
        }
    }

    private static func hostSettingsURL(baseURL: URL, modelsOnly: Bool) -> URL {
        AppleRemoteHostURL.hostSettingsURL(baseURL: baseURL, useMobilePrefix: false, modelsOnly: modelsOnly)
    }

    public static func fetchHostAgentSettings(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, modelsOnly: Bool = false, expectedHostID: String? = nil) async throws -> HostAgentSettings {
        try await withTransientEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, expectedHostID: expectedHostID) { ep in
            try await IOSHostReadGate.read(from: baseURL) {
                let decoded = try await AppleRemoteHostAPI.fetchSettingsObject(endpoint: ep, modelsOnly: modelsOnly, timeout: 45)
                return try AppleJSONCodec.decoder.decode(HostAgentSettings.self, from: JSONSerialization.data(withJSONObject: decoded))
            }
        }
    }

    public static func requestWebManagementURL(baseURL: URL, token: String, target: String = "/settings#channels", pinnedCertificateSHA256: String? = nil) async throws -> URL {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256) {
            try await AppleRemoteHostAPI.requestWebManagementURL(endpoint: $0, target: target, timeout: 45)
        }
    }

    public static func parseDocumentAttachment(baseURL: URL, token: String, filename: String, mimeType: String, base64Data: String, pinnedCertificateSHA256: String? = nil) async throws -> String {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, registerPairedTailcat: false) { ep in
            let decoded = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: ep, url: ep.url(path: "attachments/parse"), method: "POST", timeout: 120, jsonBody: ["filename": filename, "mime_type": mimeType, "data_base64": base64Data], encryptBody: true)
            if (decoded["extracted"] as? Bool) == false { throw NolaError.llm(.invalidResponse(reason: "Host parser could not extract text from this document")) }
            guard let text = decoded["text"] as? String, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw NolaError.llm(.invalidResponse(reason: "Host parser returned empty text"))
            }
            return text
        }
    }

    public static func fetchWorkspaceDirectories(baseURL: URL, token: String, path: String? = nil, pinnedCertificateSHA256: String? = nil) async throws -> IOSHostWorkspaceDirectoryListing {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256) {
            try await AppleRemoteHostAPI.fetchWorkspaceDirectories(endpoint: $0, path: path, timeout: 30)
        }
    }

    public static func updateConversationWorkspace(baseURL: URL, token: String, conversationId: String, workspaceRoot: String, expectedHostID: String? = nil, pinnedCertificateSHA256: String? = nil) async throws -> (workspaceRoot: String, isScratch: Bool) {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256) {
            try await AppleRemoteHostAPI.updateConversationWorkspace(endpoint: $0, conversationID: conversationId, workspaceRoot: workspaceRoot, expectedHostID: expectedHostID, requireResolvedNonEmpty: true, timeout: 30)
        }
    }

    public static func probeHostLatency(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, expectedHostID: String? = nil) async -> (isReachable: Bool, latencyMs: Int?, transport: String) {
        let start = CFAbsoluteTimeGetCurrent()
        let transport = IOSPairedHostRoster.transportLabel(for: baseURL)
        do {
            try await validateToken(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, expectedHostID: expectedHostID, retry: false)
            return (true, max(1, Int(((CFAbsoluteTimeGetCurrent() - start) * 1000.0).rounded())), transport)
        } catch {
            return (false, nil, transport)
        }
    }

    func fetchConversationRuntimeSnapshot(conversationID: String) async throws -> AppleConversationRuntimeSnapshot {
        try await Self.fetchConversationRuntimeSnapshot(baseURL: config.baseURL, token: config.token, conversationID: conversationID, pinnedCertificateSHA256: config.pinnedCertificateSHA256)
    }

    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch) async throws -> AppleConversationRuntimeSnapshot {
        try await Self.patchConversationControlState(baseURL: config.baseURL, token: config.token, conversationID: conversationID, patch: patch, pinnedCertificateSHA256: config.pinnedCertificateSHA256)
    }

    func fetchExecutionBackendsUsage(backendID: String? = nil, refresh: Bool = false) async throws -> [HostAgentSettings.ExecutionBackend] {
        try await Self.fetchExecutionBackendsUsage(baseURL: config.baseURL, token: config.token, backendID: backendID, refresh: refresh, pinnedCertificateSHA256: config.pinnedCertificateSHA256)
    }

    static func fetchExecutionBackendsUsage(baseURL: URL, token: String, backendID: String? = nil, refresh: Bool = false, pinnedCertificateSHA256: String? = nil) async throws -> [HostAgentSettings.ExecutionBackend] {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, useMobileProviderFailure: true) {
            try await AppleRemoteHostAPI.fetchExecutionBackendsUsage(endpoint: $0, backendID: backendID, refresh: refresh, timeout: 30)
        }
    }

    static func fetchConversationRuntimeSnapshot(baseURL: URL, token: String, conversationID: String, pinnedCertificateSHA256: String? = nil) async throws -> AppleConversationRuntimeSnapshot {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, useMobileProviderFailure: true) {
            try await AppleRemoteHostAPI.fetchConversationRuntimeSnapshot(endpoint: $0, conversationID: conversationID, timeout: 30)
        }
    }

    static func patchConversationControlState(baseURL: URL, token: String, conversationID: String, patch: AppleConversationControlPatch, pinnedCertificateSHA256: String? = nil) async throws -> AppleConversationRuntimeSnapshot {
        try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, useMobileProviderFailure: true) {
            try await AppleRemoteHostAPI.patchConversationControlState(endpoint: $0, conversationID: conversationID, patch: patch, timeout: 30)
        }
    }

    public static func updateConversationModelOverride(baseURL: URL, token: String, conversationId: String, modelOverride: String?, pinnedCertificateSHA256: String? = nil) async throws -> String? {
        let trimmed = modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let patch = (trimmed?.isEmpty == false) ? AppleConversationControlPatch(modelOverride: trimmed) : AppleConversationControlPatch(clearModelOverride: true)
        let snapshot = try await patchConversationControlState(baseURL: baseURL, token: token, conversationID: conversationId, patch: patch, pinnedCertificateSHA256: pinnedCertificateSHA256)
        if let resolved = snapshot.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines), !resolved.isEmpty { return resolved }
        return (trimmed?.isEmpty == false) ? trimmed : nil
    }

    public static func fetchConversationRuntimeSnapshotModelOverride(baseURL: URL, token: String, conversationId: String, pinnedCertificateSHA256: String? = nil) async throws -> String? {
        let trimmed = conversationId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        let resolved = try await fetchConversationRuntimeSnapshot(baseURL: baseURL, token: token, conversationID: trimmed, pinnedCertificateSHA256: pinnedCertificateSHA256)
            .control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (resolved?.isEmpty == false) ? resolved : nil
    }

    public struct ActivePairedHostCredentials: Sendable, Equatable {
        public let baseURL: URL
        public let token: String
        public let pinnedCertificateSHA256: String?
        public let displayName: String
        public init(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, displayName: String) {
            self.baseURL = baseURL; self.token = token; self.pinnedCertificateSHA256 = pinnedCertificateSHA256; self.displayName = displayName
        }
    }

    public static func activePairedHostCredentials() -> ActivePairedHostCredentials? {
        var candidates = IOSPairedHostRoster.activeProfile().map { [$0] } ?? []
        for profile in IOSPairedHostRoster.loadProfiles() where !candidates.contains(where: { $0.id == profile.id }) { candidates.append(profile) }
        for profile in candidates {
            if let url = profile.baseURL, ModelSelectionManager.pairedWebHostIdentity(for: url) != nil,
               let token = IOSPairedHostRoster.token(for: profile), !token.isEmpty {
                return ActivePairedHostCredentials(baseURL: url, token: token, pinnedCertificateSHA256: profile.tlsCertificateSHA256, displayName: profile.displayName)
            }
        }
        for model in ModelSelectionManager.getAvailableModels() where model.isWebBackend {
            if let raw = model.baseURL, let url = URL(string: raw), ModelSelectionManager.pairedWebHostIdentity(for: url) != nil,
               let token = model.resolvedAPIKey, !token.isEmpty {
                return ActivePairedHostCredentials(baseURL: url, token: token, pinnedCertificateSHA256: model.tlsCertificateSHA256, displayName: model.name)
            }
        }
        return nil
    }

    private static func requirePairedHostForGitHubSkills() throws -> ActivePairedHostCredentials {
        guard let host = activePairedHostCredentials() else {
            throw NolaError.llm(.providerFailure(code: "no_paired_host", message: localized("personal.capabilities.github.no_host", value: "Connect a desktop Host to search and install skills from GitHub."), retryable: false))
        }
        return host
    }

    public static func searchHostGitHubSkills(query: String, limit: Int = 10) async throws -> [IOSHostGitHubSkillSearchResult] {
        let host = try requirePairedHostForGitHubSkills()
        return try await searchHostGitHubSkills(baseURL: host.baseURL, token: host.token, query: query, limit: limit, pinnedCertificateSHA256: host.pinnedCertificateSHA256)
    }

    public static func searchHostGitHubSkills(baseURL: URL, token: String, query: String, limit: Int = 10, pinnedCertificateSHA256: String? = nil) async throws -> [IOSHostGitHubSkillSearchResult] {
        let trimmedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedQuery.isEmpty else { return [] }
        return try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, useMobileProviderFailure: true) { ep in
            let url = ep.url(path: "mobile/skills/github/search").appending(queryItems: [
                URLQueryItem(name: "q", value: trimmedQuery), URLQueryItem(name: "limit", value: String(min(max(limit, 1), 30))),
            ])
            let decoded = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: ep, url: url, method: "GET", timeout: 30)
            if (decoded["ok"] as? Bool) == false {
                throw NolaError.llm(.providerFailure(code: (decoded["error"] as? String) ?? "github_error", message: (decoded["message"] as? String) ?? (decoded["error"] as? String) ?? "GitHub skill search failed", retryable: false))
            }
            guard let resultsObj = decoded["results"] else { return [] }
            return try AppleJSONCodec.decoder.decode([IOSHostGitHubSkillSearchResult].self, from: JSONSerialization.data(withJSONObject: resultsObj))
        }
    }

    public static func installHostGitHubSkill(source: String, skillPath: String? = nil) async throws -> IOSHostGitHubSkillInstallResult {
        let host = try requirePairedHostForGitHubSkills()
        return try await installHostGitHubSkill(baseURL: host.baseURL, token: host.token, source: source, skillPath: skillPath, pinnedCertificateSHA256: host.pinnedCertificateSHA256)
    }

    public static func installHostGitHubSkill(baseURL: URL, token: String, source: String, skillPath: String? = nil, pinnedCertificateSHA256: String? = nil) async throws -> IOSHostGitHubSkillInstallResult {
        let trimmedSource = source.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSource.isEmpty else {
            throw NolaError.llm(.providerFailure(code: "invalid_source", message: "missing 'source' (owner/repo or https://github.com/...)", retryable: false))
        }
        var payload: [String: Any] = ["source": trimmedSource]
        if let trimmedPath = skillPath?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmedPath.isEmpty { payload["skill_path"] = trimmedPath }
        return try await withEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pinnedCertificateSHA256, useMobileProviderFailure: true) { ep in
            let decoded = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: ep, url: ep.url(path: "mobile/skills/github/install"), method: "POST", timeout: 60, jsonBody: payload, encryptBody: true)
            if (decoded["ok"] as? Bool) == false {
                throw NolaError.llm(.providerFailure(code: (decoded["error"] as? String) ?? "install_error", message: (decoded["message"] as? String) ?? (decoded["error"] as? String) ?? "GitHub skill install failed", retryable: false))
            }
            return try AppleJSONCodec.decoder.decode(IOSHostGitHubSkillInstallResult.self, from: JSONSerialization.data(withJSONObject: decoded["installed"] ?? decoded))
        }
    }

    private var frozenAuxiliaryProfile:(String,AgentCoreJSONValue)?
    func freezeAuxiliaryModel() async throws -> WebAgentProvider {
        guard let host=config.expectedHostId else {throw IOSApplicationRuntimeError.invalidResponse}
        let value=try await auxiliaryRequest(.object(["expected_host_id":.string(host)]),path:"prepare",timeout:30)
        guard let fields=value.objectFields,fields["source_host_id"] == .string(host),
              let profile=fields["profile_id"]?.stringScalar,let revision=fields["revision"] else {throw IOSApplicationRuntimeError.invalidResponse}
        var client=WebAgentProvider(config:config)
        client.frozenAuxiliaryProfile=(profile,revision)
        return client
    }

    public func generateSummary(input: ModelInput, timeout: TimeInterval?) async throws -> ModelOutput {
        try await LLMSummaryInvocation(ownerID: "local-account", provider: self).generate(input: input, timeout: timeout)
    }

    // Physical auxiliary ownership is remote, never one local wrapper row.
    public var supportsAuxiliaryPhysicalInvocation: Bool { false }
    public var remoteAuxiliarySourceHostID: String? { config.expectedHostId }

    public func inspectRemoteAuxiliary(_ observation: AgentCoreJSONValue,
        observe: @escaping @Sendable (AgentCoreJSONValue) throws -> Void) async throws -> Bool {
        guard case .object(let prior) = observation,
              case .string(let host)? = prior["source_host_id"], host == config.expectedHostId,
              case .string(let operation)? = prior["operation_id"],
              case .string(let attempt)? = prior["attempt_id"] else {
            throw IOSApplicationRuntimeError.rejected("Pending auxiliary source requires its original paired Host")
        }
        let response = try await auxiliaryRequest(.object(["expected_host_id": .string(host),
            "operation_id": .string(operation), "attempt_id": .string(attempt)]), path: "inspect", timeout: 30)
        guard case .object(let envelope) = response,
              envelope["source_host_id"] == .string(host), envelope["operation_id"] == .string(operation),
              envelope["attempt_id"] == .string(attempt), case .object(let receipt)? = envelope["receipt"],
              case .object(let op)? = receipt["operation"], op["id"] == .string(operation),
              case .object(let owner)? = op["owner"], owner["kind"] == .string("source_authority"),
              owner["source_host_id"] == .string(host), let receiptValue = envelope["receipt"] else {
            throw IOSApplicationRuntimeError.rejected("Pending auxiliary source receipt changed identity")
        }
        // Canonical ObserveSource checks frozen config, owner, Attempt and
        // revision monotonicity against the existing durable observation.
        try observe(.object(["source_host_id": .string(host), "operation_id": .string(operation),
            "attempt_id": .string(attempt), "receipt": receiptValue]))
        return op["state"] == .string("succeeded") || op["state"] == .string("failed") || op["state"] == .string("cancelled")
    }

    public func generateRemoteAuxiliary(input: ModelInput, operationID: UUID,
        scenario: LLMAuxiliaryInvocationScenario, timeout: TimeInterval?,
        existingReceipt: AgentCoreJSONValue?,
        observe: @escaping @Sendable (AgentCoreJSONValue) throws -> Void) async throws -> LLMSummaryPhysicalReceipt {
        guard input.attachments.isEmpty, input.providerContinuationJSON == nil else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary port accepts bounded text ModelInput only")
        }
        let output = try await generateRemoteAuxiliaryJSON(inputData: AppleJSONCodec.sortedEncoder.encode(input),
            operationID: operationID, scenario: scenario, timeout: timeout,
            existingReceipt: existingReceipt, observe: observe)
        guard case .object(let fields) = output, case .string(let text)? = fields["content"] else {
            throw NolaError.llm(.decoding)
        }
        let tools: Bool? = if case .bool(let value)? = fields["has_tool_calls"] { value } else { nil }
        return LLMSummaryPhysicalReceipt(
            output: try LLMResponseValidator.summary(text, input: input),
            finishReason: fields["finish_reason"]?.stringScalar, hasToolCalls: tools,
            usage: fields["usage"] ?? .null)
    }

    func generateRemoteAuxiliaryJSON(inputData: Data, operationID: UUID,
        scenario: LLMAuxiliaryInvocationScenario, timeout: TimeInterval?,
        existingReceipt: AgentCoreJSONValue?,
        observe: @escaping @Sendable (AgentCoreJSONValue) throws -> Void) async throws -> AgentCoreJSONValue {
        guard let host = config.expectedHostId else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary invocation requires a paired Host")
        }
        let operation = operationID.uuidString.lowercased()
        let attempt = "\(operation):physical"
        guard inputData.count <= 256 * 1024, let inputJSON = String(data: inputData, encoding: .utf8) else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary port accepts bounded text ModelInput only")
        }
        let digest = SHA256.hash(data: inputData).map { String(format: "%02x", $0) }.joined()
        let control: AgentCoreJSONValue = .object(["expected_host_id": .string(host),
            "operation_id": .string(operation), "attempt_id": .string(attempt)])

        @Sendable nonisolated func integer(_ value: AgentCoreJSONValue?) -> Int64? {
            switch value {
            case .signedInteger(let value)?: return value
            case .unsignedInteger(let value)?: return Int64(exactly: value)
            case .number(let value)?: return value.isFinite ? Int64(exactly: value) : nil
            default: return nil
            }
        }
        @Sendable nonisolated func fields(_ value: AgentCoreJSONValue) throws -> [String: AgentCoreJSONValue] {
            guard case .object(let fields) = value else { throw IOSApplicationRuntimeError.rejected("Invalid auxiliary receipt") }
            return fields
        }
        @Sendable nonisolated func source(_ raw: AgentCoreJSONValue) throws -> (AgentCoreJSONValue, [String: AgentCoreJSONValue]) {
            let envelope = try fields(raw)
            guard envelope["source_host_id"] == .string(host), envelope["operation_id"] == .string(operation),
                  envelope["attempt_id"] == .string(attempt), let receipt = envelope["receipt"] else {
                throw IOSApplicationRuntimeError.rejected("Auxiliary source receipt identity changed")
            }
            let receiptFields = try fields(receipt)
            let op = try fields(receiptFields["operation"] ?? .null)
            let owner = try fields(op["owner"] ?? .null)
            let configuration = try fields(op["configuration"] ?? .null)
            guard op["id"] == .string(operation), op["scenario"] == .string(scenario.rawValue),
                  owner["kind"] == .string("source_authority"), owner["source_host_id"] == .string(host),
                  configuration["input_digest"] == .string(digest), integer(configuration["max_attempts"]) == 1,
                  receiptFields["dispatch_permitted"] == .bool(false) else {
                throw IOSApplicationRuntimeError.rejected("Auxiliary receipt changed frozen operation input")
            }
            if let attemptValue = receiptFields["attempt"], attemptValue != .null {
                let row = try fields(attemptValue)
                guard row["id"] == .string(attempt), row["operation_id"] == .string(operation) else {
                    throw IOSApplicationRuntimeError.rejected("Auxiliary receipt contains a foreign physical Attempt")
                }
            }
            return (receipt, configuration)
        }
        @Sendable nonisolated func record(_ raw: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
            let (receipt, _) = try source(raw)
            try observe(.object(["source_host_id": .string(host), "operation_id": .string(operation),
                "attempt_id": .string(attempt), "receipt": receipt]))
            return receipt
        }
        @Sendable nonisolated func result(_ receipt: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
            let receipt = try fields(receipt)
            let op = try fields(receipt["operation"] ?? .null)
            if op["state"] == .string("cancelled") { throw CancellationError() }
            guard let rowValue = receipt["attempt"], rowValue != .null else {
                if op["state"] == .string("cancelled") { throw CancellationError() }
                throw LLMRemoteAuxiliaryOutcomeUnknown(sourceHostID: host, operationID: operation, attemptID: attempt)
            }
            let row = try fields(rowValue)
            if row["state"] == .string("succeeded"), let output = row["output"], output != .null {
                return output
            }
            if row["state"] == .string("cancelled") { throw CancellationError() }
            if row["state"] == .string("failed") {
                throw IOSApplicationRuntimeError.rejected("Remote auxiliary physical request failed; its usage receipt is retained")
            }
            throw LLMRemoteAuxiliaryOutcomeUnknown(sourceHostID: host, operationID: operation, attemptID: attempt)
        }

        let profile: String
        let revision: AgentCoreJSONValue
        let duration: AgentCoreJSONValue
        if let existingReceipt {
            let synthetic: AgentCoreJSONValue = .object(["source_host_id": .string(host), "operation_id": .string(operation),
                "attempt_id": .string(attempt), "receipt": existingReceipt])
            let (_, configuration) = try source(synthetic)
            guard case .string(let provider)? = configuration["provider"], provider.hasPrefix("configured:"),
                  let frozenRevision = configuration["configuration_revision"], let frozenDuration = configuration["maximum_duration_ms"] else {
                throw IOSApplicationRuntimeError.rejected("Auxiliary source has no frozen Host model profile")
            }
            profile = String(provider.dropFirst("configured:".count)); revision = frozenRevision; duration = frozenDuration
            let inspected = try record(await auxiliaryRequest(control, path: "inspect", timeout: 30))
            let op = try fields(try fields(inspected)["operation"] ?? .null)
            if op["state"] != .string("ready") { return try result(inspected) }
        } else if let frozenAuxiliaryProfile {
            profile=frozenAuxiliaryProfile.0; revision=frozenAuxiliaryProfile.1
            duration = .unsignedInteger(UInt64(max(1,min(timeout ?? 300,3600))*1000))
        } else {
            let preparation: [String: AgentCoreJSONValue] = ["expected_host_id": .string(host)]
            let prepared = try fields(await auxiliaryRequest(.object(preparation), path: "prepare", timeout: 30))
            guard prepared["source_host_id"] == .string(host), case .string(let selected)? = prepared["profile_id"],
                  let selectedRevision = prepared["revision"], (integer(selectedRevision) ?? 0) > 0 else {
                throw IOSApplicationRuntimeError.rejected("Invalid auxiliary model preparation witness")
            }
            profile = selected; revision = selectedRevision
            duration = .unsignedInteger(UInt64(max(1, min(timeout ?? 300, 3600)) * 1000))
        }
        let request: AgentCoreJSONValue = .object(["expected_host_id": .string(host), "operation_id": .string(operation),
            "attempt_id": .string(attempt), "profile_id": .string(profile), "expected_profile_revision": revision,
            "scenario": .string(scenario.rawValue), "input_json": .string(inputJSON), "maximum_duration_ms": duration])
        let admittedEnvelope = try await auxiliaryRequest(request, path: "admit", timeout: 30)
        let (_, admittedConfiguration) = try source(admittedEnvelope)
        guard admittedConfiguration["provider"] == .string("configured:\(profile)"),
              integer(admittedConfiguration["configuration_revision"]) == integer(revision),
              integer(admittedConfiguration["maximum_duration_ms"]) == integer(duration) else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary admission changed its prepared model or budget")
        }
        let admitted = try record(admittedEnvelope)
        let admittedOp = try fields(try fields(admitted)["operation"] ?? .null)
        if admittedOp["state"] != .string("ready") { return try result(admitted) }
        // The source Ready receipt is durable locally before any physical
        // request. A crash/timeout retains its original operation identity.
        return try await withTaskCancellationHandler {
            try Task.checkCancellation()
            let envelope: AgentCoreJSONValue
            do {
                envelope = try await auxiliaryRequest(request, path: "invoke", timeout: Double(integer(duration) ?? 300000) / 1000 + 15)
            } catch {
                // Query once using the same identity. Never automatically
                // dispatch again after an uncertain transport outcome.
                guard let inspected = try? await auxiliaryRequest(control, path: "inspect", timeout: 30) else {
                    throw LLMRemoteAuxiliaryOutcomeUnknown(sourceHostID: host, operationID: operation, attemptID: attempt)
                }
                envelope = inspected
            }
            let receipt = try record(envelope)
            try Task.checkCancellation()
            return try result(receipt)
        } onCancel: {
            Task {
                if let response = try? await auxiliaryRequest(control, path: "cancel", timeout: 30) {
                    _ = try? record(response)
                }
            }
        }
    }

    private func auxiliaryRequest(_ input: AgentCoreJSONValue, path: String, timeout: TimeInterval) async throws -> AgentCoreJSONValue {
        guard MobileHostTransportPolicy.allows(config.baseURL), config.expectedHostId != nil else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary request requires a paired secure Host transport")
        }
        let encoded = try AppleJSONCodec.encoder.encode(input)
        guard encoded.count <= 512 * 1024, let payload = try JSONSerialization.jsonObject(with: encoded) as? [String: Any] else {
            throw IOSApplicationRuntimeError.rejected("Invalid bounded auxiliary request")
        }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint().url(path: "mobile/auxiliary/\(path)"), method: "POST", token: config.token, clientName: "nola-ios",
            timeout: timeout, jsonBody: payload, encryptBody: true, clearAuthorizationHeader: true
        )
        let (data, response) = try await sendData(request, byteLimit: 4 * 1024 * 1024)
        try Self.validateHTTP(response: response, data: data)
        guard data.count <= 4 * 1024 * 1024,
              let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              envelope["type"] as? String == "encrypted" else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary response requires authenticated encryption")
        }
        let decoded = try Self.decryptMobileJSON(envelope, token: config.token)
        return try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: decoded))
    }

    public func chat(message: String, systemPrompt: String?, enableThinking: Bool, timeout: TimeInterval?) async throws -> String {
        var userPrefs = ["message": message]
        if let systemPrompt, !systemPrompt.isEmpty { userPrefs["custom_system_prompt"] = systemPrompt }
        if let timeout, timeout > 0 { userPrefs["request_timeout_seconds"] = String(timeout) }
        if !enableThinking { userPrefs["enable_thinking"] = "false" }
        let input = ModelInput(
            dateRange: .init(start: AppleJSONCodec.iso8601String(from: Date().addingTimeInterval(-86400)), end: AppleJSONCodec.iso8601String(from: Date())),
            candidates: [], userPrefs: userPrefs
        )
        var text = ""
        for try await chunk in generateSummaryStream(input: input) { text += chunk }
        return text
    }

    public func generateSummaryStream(input: ModelInput) -> AsyncThrowingStream<String, Error> {
        // String chunks cannot express replacement or retraction. This API
        // returns one final public result; chat uses journal-backed presentation.
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    let prepared = try await prepareStandaloneSubmission(makeHostAgentPayload(input: input))
                    var receipt: IOSSourceSubmissionReceipt?
                    var terminalDigest: String?
                    do {
                        for try await event in generateAgentEventStream(input: input,
                            boundRequestDigest: prepared.digest, frozenPayload: prepared.request) {
                            switch event {
                            case .submissionReceipt(let raw):
                                let candidate = try AppleJSONCodec.decoder.decode(IOSSourceSubmissionReceipt.self,
                                    from: AppleJSONCodec.encoder.encode(raw))
                                try validateSummaryReceipt(candidate, identity: prepared.identity, digest: prepared.digest)
                                if let admitted = receipt?.admission, candidate.admission?.identity != admitted.identity {
                                    throw IOSApplicationRuntimeError.rejected("Summary admission changed source epoch")
                                }
                                receipt = candidate
                            case .assistantRunTerminalSealed(let raw):
                                struct Hint: Decodable { let source_host_id: String; let session_id: String; let run_id: String; let seal_digest: String }
                                let hint = try AppleJSONCodec.decoder.decode(Hint.self, from: AppleJSONCodec.encoder.encode(raw))
                                guard hint.source_host_id == prepared.identity.source_host_id,
                                      hint.session_id == prepared.identity.conversation_id,
                                      hint.run_id == prepared.identity.submission_id else {
                                    throw IOSApplicationRuntimeError.rejected("Summary terminal owner changed")
                                }
                                terminalDigest = hint.seal_digest
                            default:
                                // Trace, Part mirrors and EOF are not public text
                                // or authoritative completion evidence.
                                break
                            }
                        }
                    } catch is CancellationError { throw CancellationError() }
                    catch let error as IOSApplicationRuntimeError { throw error }
                    catch let error as DecodingError { throw error }
                    catch {
                        // A transport failure is recoverable only through the
                        // exact original receipt and sealed result below.
                    }
                    try Task.checkCancellation()
                    if receipt?.phase != "admitted" {
                        receipt = try await submissionReceipt(identity: prepared.identity, digest: prepared.digest, cancel: false)
                    }
                    guard let receipt else {
                        throw IOSApplicationRuntimeError.rejected("The Host has not confirmed the original submission. Its outcome remains recoverable; it was not resubmitted.")
                    }
                    try validateSummaryReceipt(receipt, identity: prepared.identity, digest: prepared.digest)
                    guard receipt.phase == "admitted", let admission = receipt.admission else {
                        throw IOSApplicationRuntimeError.rejected(receipt.rejection_code ?? "The original summary submission has not been admitted.")
                    }
                    let text = try await readCompletedSummary(admission: admission, expectedSealDigest: terminalDigest)
                    // Even a transport error can be recovered by an exact sealed
                    // source result. Without a seal the read throws, never success.
                    continuation.yield(text)
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { @Sendable _ in task.cancel() }
        }
    }

    private func validateSummaryReceipt(_ receipt: IOSSourceSubmissionReceipt,
        identity: IOSRemoteSubmissionIdentity, digest: String) throws {
        guard receipt.protocol_version == 1, receipt.identity == identity, receipt.request_digest == digest,
              identity.source_host_id == config.expectedHostId, identity.client_id == config.clientId else {
            throw IOSApplicationRuntimeError.rejected("Summary submission receipt changed owner")
        }
        if receipt.phase == "admitted" {
            guard let admission = receipt.admission,
                  admission.identity.conversation_id == identity.conversation_id,
                  admission.identity.run_id == identity.submission_id,
                  admission.identity.assistant_message_id == identity.assistant_message_id else {
                throw IOSApplicationRuntimeError.rejected("Summary admission does not own the requested root")
            }
        }
    }

    func readCompletedSummary(admission: IOSRunMessageAdmissionCursor, expectedSealDigest: String?) async throws -> String {
        let identity = admission.identity
        let seal: IOSAssistantRunTerminalSeal? = try await journalRequest(.terminalSeal(
            conversationID: identity.conversation_id, runID: identity.run_id))
        guard let seal else {
            throw IOSApplicationRuntimeError.rejected("The Host stream ended without a durable terminal seal. The original Run remains recoverable.")
        }
        guard seal.protocol_version == 1, seal.identity == identity,
              seal.admission.identity == identity,
              expectedSealDigest.map({ $0 == seal.seal_digest }) ?? true,
              seal.result.run_id == identity.run_id,
              seal.result.conversation_id == identity.conversation_id,
              seal.result.value.kind == .answered else {
            throw IOSApplicationRuntimeError.rejected("The original summary Run did not complete with a matching source seal.")
        }
        guard let count = UInt64(seal.entry_count), String(count) == seal.entry_count else {
            throw IOSApplicationRuntimeError.rejected("Invalid summary terminal manifest length")
        }
        var after: UInt64 = 0
        var heads: [(ordinal: Int64, cursor: IOSAssistantJournalCursor)] = []
        var seen = Set<String>()
        repeat {
            let page: IOSAssistantRunTerminalManifestPage = try await journalRequest(.terminalManifest(seal, afterEntry: String(after)))
            guard page.seal == seal, page.after_entry == String(after), page.entries.count <= 64,
                  let next = UInt64(page.next_entry), String(next) == page.next_entry,
                  next >= after, next - after == UInt64(page.entries.count), next <= count,
                  page.complete == (next == count), page.complete || next > after else {
                throw IOSApplicationRuntimeError.rejected("Invalid summary terminal manifest page")
            }
            for entry in page.entries {
                if case .assistant(let through, let ordinal, _, _, _) = entry {
                    guard through.identity.source_store_epoch == identity.source_store_epoch,
                          through.identity.conversation_id == identity.conversation_id,
                          through.identity.run_id == identity.run_id else {
                        throw IOSApplicationRuntimeError.rejected("Summary manifest contains a foreign Run")
                    }
                    guard seen.insert(through.identity.assistant_message_id).inserted else {
                        throw IOSApplicationRuntimeError.rejected("Duplicate summary assistant")
                    }
                    heads.append((ordinal, through))
                }
            }
            after = next
            if page.complete { break }
        } while true
        let ordered = try Self.summaryAssistantHeads(heads, root: identity, expectedCount: seal.heads_count)
        var text = ""
        for head in ordered {
            // Each read stays pinned to its own manifest-proven message owner.
            let reader = IOSAssistantJournalReader(transport: { command in
                try await readSummaryJournalCommand(command, owner: head.identity)
            })
            text += try await reader.read(at: head).text
        }
        return text
    }

    static func summaryAssistantHeads(_ heads: [(ordinal: Int64, cursor: IOSAssistantJournalCursor)],
        root: IOSAssistantJournalIdentity, expectedCount: String) throws -> [IOSAssistantJournalCursor] {
        guard let count = UInt64(expectedCount), String(count) == expectedCount,
              count == UInt64(heads.count),
              Set(heads.map { $0.ordinal }).count == heads.count,
              Set(heads.map { $0.cursor.identity.assistant_message_id }).count == heads.count,
              heads.allSatisfy({ $0.ordinal >= 0 && $0.cursor.identity.source_store_epoch == root.source_store_epoch
                  && $0.cursor.identity.conversation_id == root.conversation_id
                  && $0.cursor.identity.run_id == root.run_id }),
              heads.isEmpty || heads.contains(where: { $0.cursor.identity == root }) else {
            throw IOSApplicationRuntimeError.rejected("Invalid sealed summary assistant ownership")
        }
        return heads.sorted { $0.ordinal < $1.ordinal }.map(\.cursor)
    }

    private func readSummaryJournalCommand(_ command: AgentCoreJSONValue,
        owner: IOSAssistantJournalIdentity) async throws -> AgentCoreJSONValue {
        guard let expectedHostId = config.expectedHostId, !expectedHostId.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Journal requires a paired authenticated Host")
        }
        guard case .object(var fields) = command, case .string(let type)? = fields.removeValue(forKey: "type") else {
            throw IOSApplicationRuntimeError.rejected("Invalid summary journal read")
        }
        let operations = ["open_assistant_journal_snapshot":"open_snapshot",
            "read_assistant_journal_parts":"parts",
            "read_assistant_journal_part_changes":"changes", "read_assistant_journal_range":"range",
            "release_assistant_journal_snapshot":"release_snapshot"]
        guard let operation = operations[type] else { throw IOSApplicationRuntimeError.rejected("Unsupported summary journal read") }
        let at: AgentCoreJSONValue?
        if type == "open_assistant_journal_snapshot" { at = fields["at"] }
        else if case .object(let snapshot)? = fields["snapshot"] { at = snapshot["at"] }
        else { at = nil }
        guard let at, try AppleJSONCodec.decoder.decode(IOSAssistantJournalCursor.self,
            from: AppleJSONCodec.encoder.encode(at)).identity == owner else {
            throw IOSApplicationRuntimeError.rejected("Summary journal request escaped its admitted root")
        }
        fields["expected_host_id"] = .string(expectedHostId)
        fields["operation"] = .string(operation)
        return try await pairedReadRequest(AgentCoreJSONValue.object(fields), path: "chat/conversations/\(owner.conversation_id)/messages")
    }

    static func summaryStreamErrorLine(for message: String) -> String {
        let redacted = HostAgentToolEvent.redactSensitiveContent(message)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return localizedFormat(
            "chat.web_agent.summary.error_format",
            value: "\nError: %@\n",
            redacted.isEmpty ? localized("chat.web_agent.summary.done", value: "Done") : redacted
        )
    }

    public func generateAgentEventStream(input: ModelInput) -> AsyncThrowingStream<WebAgentStreamEvent, Error> {
        generateAgentEventStream(input: input, boundRequestDigest: nil)
    }

    func generateAgentEventStream(input: ModelInput, boundRequestDigest: String?, frozenPayload: AgentCoreJSONValue? = nil) -> AsyncThrowingStream<WebAgentStreamEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    try await streamEvents(input: input, boundRequestDigest: boundRequestDigest, frozenPayload: frozenPayload, continuation: continuation)
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { @Sendable _ in task.cancel() }
        }
    }

    private func postEncryptedConversationAction(conversationID: String, subpath: String, payload: [String: Any], byteLimit: Int? = nil) async throws {
        try Self.requireAllowedTransport(config.baseURL)
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint().url(path: "chat/conversations/\(conversationID)/\(subpath)"), method: "POST",
            token: config.token, clientName: "nola-ios", jsonBody: payload, encryptBody: true, clearAuthorizationHeader: true
        )
        let (data, response) = try await sendData(request, byteLimit: byteLimit)
        try Self.validateHTTP(response: response, data: data)
    }

    public func submitHostPermissionDecision(_ payload: [String: Any]) async throws {
        let conversationID = (payload["session_id"] as? String) ?? (payload["conversation_id"] as? String) ?? "default"
        try await postEncryptedConversationAction(conversationID: conversationID, subpath: "permission", payload: payload)
    }

    func cancelHostGeneration(identity: IOSRemoteSubmissionIdentity) async throws {
        guard identity.source_host_id == journalSourceHostID, identity.client_id == observationClientID else {
            throw NolaError.llm(.invalidResponse(reason: "Cancellation must retain its admitted submission owner."))
        }
        try await postEncryptedConversationAction(conversationID: identity.conversation_id, subpath: "cancel", payload: try AppleRemoteCancellationRequest(identity: identity).object(), byteLimit: 64 * 1024)
    }

    private func sendTaskData(path: String, data: Data, invalidError: Error) async throws -> Data {
        guard let payload = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw invalidError }
        return try await submitHostTaskPayload(path: path, payload: payload)
    }

    public func cancelHostTask(conversationId: String, parentRunId: String, taskId: String) async throws -> AppleTaskCancellationReceipt {
        guard let hostId = config.expectedHostId, !hostId.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let intent = AppleTaskCancellationIntent(hostId: hostId, conversationId: conversationId, parentRunId: parentRunId, taskId: taskId)
        return try await AppleTaskCancellationTransport.request(intent) { try await self.sendTaskData(path: $0, data: $1, invalidError: IOSApplicationRuntimeError.invalidResponse) }
    }

    public func submitHostTaskGuidance(conversationId: String, parentRunId: String, taskId: String, message: String) async throws -> AppleTaskGuidanceReceipt {
        guard let hostId = config.expectedHostId else { throw AppleTaskGuidanceOutbox.Failure.invalidOwner }
        return try await AppleTaskGuidanceOutbox.shared.submit(hostId: hostId, conversationId: conversationId, parentRunId: parentRunId, taskId: taskId, message: message) {
            try await self.sendTaskData(path: $0, data: $1, invalidError: AppleTaskGuidanceOutbox.Failure.invalidReceipt)
        }
    }

    public func recoverHostTaskGuidance(conversationId: String, parentRunId: String) async throws {
        guard let hostId = config.expectedHostId else { throw AppleTaskGuidanceOutbox.Failure.invalidOwner }
        try await AppleTaskGuidanceOutbox.shared.recover(hostId: hostId, conversationId: conversationId, parentRunId: parentRunId) {
            try await self.sendTaskData(path: $0, data: $1, invalidError: AppleTaskGuidanceOutbox.Failure.invalidReceipt)
        }
    }

    public func taskProjectionEvents(conversationId: String, afterCursor: UInt64, expectedSourceStoreEpoch: String? = nil) -> AsyncThrowingStream<WebAgentTaskProjectionEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    try Self.requireAllowedTransport(config.baseURL)
                    let ep = endpoint()
                    let url = try AppleRemoteHostURL.taskEventsURL(baseURL: ep.baseURL, useMobilePrefix: ep.useMobilePrefix,
                        conversationID: conversationId, afterCursor: afterCursor, hostID: config.expectedHostId,
                        storeEpoch: expectedSourceStoreEpoch)
                    let request = try AppleRemoteHostHTTP.makeRequest(url: url, method: "GET", token: config.token, clientName: "nola-ios", timeout: 35, accept: "text/event-stream", clearAuthorizationHeader: true)
                    let (stream, response) = try await IOSHostReadGate.read(from: config.baseURL) {
                        try await AppleHTTPBodyStream.open(request, session: ep.session)
                    }
                    defer { stream.cancel() }
                    if !(200...299).contains(response.statusCode) { throw IOSRunObservationTransportError.http(response.statusCode) }
                    try await AppleSSEFrameParser.consumeFrames(stream: stream) { raw in
                        guard let decoded = try AppleSSEFrameParser.decodeJSONFrame(raw, token: config.token) else { return false }
                        if decoded["type"] as? String == "conversation_removed", decoded["conversationId"] as? String == conversationId { throw IOSRunObservationTransportError.http(404) }
                        if decoded["type"] as? String == "task_projection" { continuation.yield(try WebAgentTaskProjectionEvent.decode(decoded, conversationID: conversationId, after: afterCursor)) }
                        return false
                    }
                    continuation.finish()
                } catch is CancellationError { continuation.finish() }
                catch { continuation.finish(throwing: Self.mapClientError(error, baseURL: config.baseURL)) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func submitHostTaskPayload(path: String, payload: [String: Any]) async throws -> Data {
        try Self.requireAllowedTransport(config.baseURL)
        let ep = endpoint()
        let decoded = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: ep, url: ep.url(path: path), method: "POST", jsonBody: payload, encryptBody: true)
        return try JSONSerialization.data(withJSONObject: decoded)
    }

    public func submitDeviceToolResult(_ payload: [String: Any]) async throws {
        let conversationID = [payload["conversation_id"] as? String, payload["session_id"] as? String, payload["conversationId"] as? String]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.first(where: { !$0.isEmpty }) ?? "default"
        try await postEncryptedConversationAction(conversationID: conversationID, subpath: "device-tool", payload: payload)
    }

    func matchesUIHost(baseURL: String?, certificateSHA256: String?) -> Bool {
        guard let baseURL, let url = URL(string: baseURL), config.expectedHostId?.isEmpty == false else { return false }
        return config.baseURL == url && config.pinnedCertificateSHA256 == Config.normalizedFingerprint(certificateSHA256)
    }

    var journalSourceHostID: String? { config.expectedHostId }
    var uiIntentSource: AppleUIIntentSource {
        AppleUIIntentSource(hostID: config.expectedHostId, address: config.baseURL.absoluteString,
            certificate: config.pinnedCertificateSHA256, clientID: config.clientId)
    }
    var observationClientID: String { config.clientId }

    /// Acts on work handed to other agents. Core's own words explain a refusal.
    func controlDispatch(action: String, id: String, prompt: String?) async throws -> AgentCoreJSONValue {
        try Self.requireAllowedTransport(config.baseURL)
        let ep = endpoint(), target = id.addingPercentEncoding(withAllowedCharacters: .alphanumerics.union(["-", "_"])) ?? id
        let path = switch action {
        case "cancel": "runs/\(target)/cancel"
        case "continue": "work/\(target)/followup"
        default: "work/\(target)/\(action)"
        }
        var body = ["locale": Locale.preferredLanguages.first ?? "en"]
        body["prompt"] = prompt
        do {
            return try await AppleRemoteHostHTTP.sendDecodable(AgentCoreJSONValue.self, endpoint: ep, url: ep.url(path: "orchestration/" + path),
                method: action == "diff" ? "GET" : "POST", jsonBody: action == "diff" ? nil : body, encryptBody: action != "diff")
        } catch AppleRemoteHostClientError.http(_, let message) { throw IOSApplicationRuntimeError.rejected(message) }
    }

    func conversationProgress(conversationID: String, expectedSourceStoreEpoch: String? = nil) async throws -> IOSInspectorProgressSnapshot {
        guard let source = config.expectedHostId, !source.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Progress requires a paired Host")
        }
        let result: AgentCoreJSONValue = try await pairedGetRequest(
            queryItems: AppleRemoteHostURL.progressQuery(hostID: source, conversationID: conversationID,
                storeEpoch: expectedSourceStoreEpoch),
            path: "chat/conversations/\(conversationID)/progress",
            envelope: .sourceProjection
        )
        var snapshot = try IOSInspectorProgressSnapshot.decode(result, sourceHostID: source, conversationID: conversationID)
        do {
            _ = try await AppleGoalControlOutbox.shared.reconcile(hostID: source, conversationID: conversationID,
                appliedOperations: snapshot.facts?.goal_projection?.applied_operations ?? [:],
                expectedSourceStoreEpoch: expectedSourceStoreEpoch)
        } catch { snapshot.goalControlNotice = error.localizedDescription }
        snapshot.supportsGoalControl = true
        snapshot.pendingGoalControl = try await AppleGoalControlOutbox.shared.pending(hostID: source, conversationID: conversationID)
        snapshot.goalDraft = try await AppleGoalControlOutbox.shared.draft(hostID: source, conversationID: conversationID)
        return snapshot
    }

    func controlConversationGoal(conversationID: String, control: AppleGoalControl?, expectedSourceStoreEpoch: String? = nil,
        outbox: AppleGoalControlOutbox = .shared) async throws -> Bool {
        guard let source = config.expectedHostId, !source.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let intent: AppleGoalControlIntent
        if let control {
            intent = AppleGoalControlIntent(hostID: source, conversationID: conversationID, control: control,
                expectedSourceStoreEpoch: expectedSourceStoreEpoch)
        }
        else {
            guard let saved = try await outbox.pending(hostID: source, conversationID: conversationID) else {
                throw AppleGoalControlOutbox.Failure.invalidIntent
            }
            intent = saved
        }
        return try await outbox.submit(intent) { [self] saved in
            guard saved.expected_host_id == source, saved.conversation_id == conversationID else { throw IOSApplicationRuntimeError.invalidResponse }
            return try await pairedReadRequest(saved.bound(to: expectedSourceStoreEpoch),
                path: "chat/conversations/\(conversationID)/goal", envelope: .goalControl,
                acceptedStatusCodes: [200, 202, 409])
        }
    }

    func discardConversationGoalControl(conversationID: String, outbox: AppleGoalControlOutbox = .shared) async throws {
        guard let source = config.expectedHostId, !source.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        try await outbox.discard(hostID: source, conversationID: conversationID)
    }

    func taskChildWindow(_ query: AppleTaskChildWindowRequest) async throws -> IOSConversationProjectionWindowV1 {
        guard let expectedHostId = config.expectedHostId, !expectedHostId.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Journal requires a paired authenticated Host")
        }
        guard case .object(var fields) = try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self,
            from: AppleJSONCodec.encoder.encode(query)) else { throw IOSApplicationRuntimeError.invalidResponse }
        fields["expected_host_id"] = .string(expectedHostId)
        fields["operation"] = .string("task_child_window")
        return try await pairedReadRequest(AgentCoreJSONValue.object(fields), path: "chat/conversations/\(query.destination.parentConversationID)/messages",
            responseByteLimit: 4 * 1024 * 1024)
    }

    func taskChildJournalContent(at cursor: IOSAssistantJournalCursor) async throws -> IOSJournalMessageContent {
        let reader = IOSAssistantJournalReader(transport: { command in
            try await self.readSummaryJournalCommand(command, owner: cursor.identity)
        })
        return try await reader.read(at: cursor)
    }

    func journalRequest<Result: Decodable & Sendable>(_ input: IOSAssistantJournalReadRequest) async throws -> Result {
        try await IOSHostReadGate.read(from: config.baseURL) {
            try await pairedReadRequest(input, path: "chat/conversations")
        }
    }

    func compactContext(owner: IOSConfirmedTerminalOwner) async throws -> IOSRemoteContextCompactionReceipt {
        guard let sourceHost = config.expectedHostId else {
            throw IOSApplicationRuntimeError.rejected("Context maintenance requires a paired Host")
        }
        struct Request: Encodable {
            let expected_host_id: String
            let client_id: String
            let conversation_id: String
            let expected_run_id: String
            let assistant_message_id: String
        }
        let receipt: IOSRemoteContextCompactionReceipt
        do {
            receipt = try await pairedReadRequest(Request(expected_host_id: sourceHost,
                client_id: config.clientId, conversation_id: owner.conversation_id,
                expected_run_id: owner.run_id, assistant_message_id: owner.assistant_message_id),
                path: "chat/conversations/\(owner.conversation_id)/compact", timeout: 180)
        } catch {
            // A lost reply does not prove that the Host failed to commit. Never
            // replay this maintenance command automatically or mutate a mirror.
            throw IOSApplicationRuntimeError.rejected(NSLocalizedString("chat.context.host.unconfirmed",
                value: "Host context maintenance could not be confirmed. Reload the Host state before trying again.",
                comment: "Unknown authoritative maintenance result"))
        }
        try receipt.validate(conversationID: owner.conversation_id)
        return receipt
    }

    func submitUIInteraction(_ input: AppleUISubmission<AgentCoreJSONValue>) async -> AppleUISubmissionOutcome<AgentCoreJSONValue> {
        guard let source = config.expectedHostId else { return .rejected("UI interaction requires a paired Host") }
        do {
            let result: AppleUISubmissionWireResponse<AgentCoreJSONValue> = try await pairedReadRequest(
                ApplePairedUIRequests.SubmitInteraction(expected_host_id: source, client_id: config.clientId, input: input),
                path: "chat/conversations/\(input.interaction.identity.owner.conversation_id)/ui-interactions", responseByteLimit: 2 * 1024 * 1024, requestByteLimit: 128 * 1024)
            return AppleRemoteHostAPI.evaluateUISubmissionResponse(
                status: result.status, receipt: result.receipt, message: result.message, input: input,
                mismatchMessage: "UI receipt identity or revision changed", rejectedDefault: "UI interaction was rejected",
                unknownDefault: result.status == "unknown" ? "UI interaction outcome is unknown" : "Invalid UI interaction outcome"
            )
        } catch { return .unknown(error.localizedDescription) }
    }

    typealias UIQueueHead = AppleUIQueueHead

    nonisolated struct UIQueueState: Decodable, Sendable {
        let head: UIQueueHead?
        let dispatch: IOSSourceSubmissionReceipt?
        private enum CodingKeys: String, CodingKey { case head, dispatch }
        init(from decoder: Decoder) throws {
            let fields = try decoder.container(keyedBy: CodingKeys.self)
            guard fields.contains(.head), fields.contains(.dispatch) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Queue state requires head and dispatch"))
            }
            head = try fields.decodeIfPresent(UIQueueHead.self, forKey: .head)
            dispatch = try fields.decodeIfPresent(IOSSourceSubmissionReceipt.self, forKey: .dispatch)
        }
        func validate(hostID: String, clientID: String, conversationID: String) throws {
            if let head, !head.isValid() { throw IOSApplicationRuntimeError.invalidResponse }
            guard let receipt = dispatch else { return }
            guard let head, receipt.protocol_version == 1,
                  receipt.identity.source_host_id == hostID, receipt.identity.client_id == clientID,
                  receipt.identity.conversation_id == conversationID, receipt.identity.submission_id == head.command_id,
                  receipt.identity.user_message_id == head.user_message_id,
                  !receipt.request_digest.isEmpty,
                  ["prepared", "admitted", "rejected", "cancelled"].contains(receipt.phase) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
    }

    func idleUIQueueHead(conversationID: String, expectedSourceStoreEpoch: String) async throws -> UIQueueState {
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.rejected("UI queue requires a paired Host") }
        guard !expectedSourceStoreEpoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let state: UIQueueState = try await pairedReadRequest(
            ApplePairedUIRequests.QueueHead(expected_host_id: source, expected_source_store_epoch: expectedSourceStoreEpoch, conversation_id: conversationID, client_id: config.clientId),
            path: "chat/conversations/\(conversationID)/events", responseByteLimit: 64 * 1024)
        try state.validate(hostID: source, clientID: config.clientId, conversationID: conversationID)
        return state
    }

    func cancelQueuedUIInput(conversationID: String, expectedSourceStoreEpoch: String, commandID: String, requestDigest: String) async throws {
        guard let source = config.expectedHostId, !expectedSourceStoreEpoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let result: AppleCancelQueuedUIResult = try await pairedReadRequest(
            ApplePairedUIRequests.CancelQueue(expected_host_id: source, expected_source_store_epoch: expectedSourceStoreEpoch, conversation_id: conversationID, client_id: config.clientId, command_id: commandID, request_digest: requestDigest),
            path: "chat/conversations/\(conversationID)/cancel")
        guard result.cancelled, result.command_id == commandID else { throw IOSApplicationRuntimeError.invalidResponse }
    }

    func previewUISurface(_ input: AppleUIPreviewInput<AgentCoreJSONValue>) async throws -> AppleUIPreviewResult<AgentCoreJSONValue> {
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await pairedReadRequest(
            ApplePairedUIRequests.PreviewSurface(expected_host_id: source, identity: input.identity, expected_surface_revision: input.expected_surface_revision, edits: input.edits, draft_generation: input.draft_generation),
            path: "chat/conversations/\(input.identity.owner.conversation_id)/ui-surface-preview", responseByteLimit: 2 * 1024 * 1024)
    }

    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?) async throws -> AppleUISurfaceUpdate<AgentCoreJSONValue> {
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await pairedReadRequest(
            ApplePairedUIRequests.SurfaceChanges(expected_host_id: source, identity: identity, base_revision: baseRevision),
            path: "chat/conversations/\(identity.owner.conversation_id)/ui-surface-changes", responseByteLimit: 2 * 1024 * 1024)
    }

    func readUISurfaceRevision(_ reference: AppleUISurfaceReference) async throws -> AppleUISnapshot<AgentCoreJSONValue>? {
        guard let source = config.expectedHostId, !source.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let snapshot: AppleUISnapshot<AgentCoreJSONValue>? = try await pairedReadRequest(
            ApplePairedUIRequests.SurfaceRevision(expected_host_id: source, identity: reference.identity, revision: reference.revision),
            path: "chat/conversations/\(reference.identity.owner.conversation_id)/ui-surface-revision", responseByteLimit: 2 * 1024 * 1024)
        guard snapshot == nil || (snapshot?.identity == reference.identity && snapshot?.revision == reference.revision
            && (snapshot?.phase == .readOnly || snapshot?.phase == .deleted)) else { throw IOSApplicationRuntimeError.invalidResponse }
        return snapshot
    }

    func listUISurfaces(conversationID: String, expectedSourceStoreEpoch: String) async throws -> [AppleUISnapshot<AgentCoreJSONValue>] {
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.rejected("UI projection requires a paired Host") }
        guard !expectedSourceStoreEpoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let surfaces: [AppleUISnapshot<AgentCoreJSONValue>] = try await pairedReadRequest(
            ApplePairedUIRequests.ListSurfaces(expected_host_id: source, expected_source_store_epoch: expectedSourceStoreEpoch, conversation_id: conversationID),
            path: "chat/conversations/\(conversationID)/ui-surfaces", responseByteLimit: 16 * 1024 * 1024)
        guard surfaces.count <= 8,
              surfaces.allSatisfy({ $0.identity.owner.conversation_id == conversationID && $0.identity.owner.authority_id == expectedSourceStoreEpoch }) else {
            throw IOSApplicationRuntimeError.rejected("UI projection belongs to another conversation or exceeds its budget")
        }
        return surfaces
    }

    public func v2RespondPermission(conversationID: String, requestID: String, allow: Bool, scope: String = "once") async throws {
        try await withMappedV2 { try await AppleRemoteHostAPI.v2RespondPermission(endpoint: $0, conversationID: conversationID, requestID: requestID, allow: allow, scope: scope) }
    }

    public func v2RespondUserInput(conversationID: String, requestID: String, answer: String?) async throws {
        try await withMappedV2 { try await AppleRemoteHostAPI.v2RespondUserInput(endpoint: $0, conversationID: conversationID, requestID: requestID, answer: answer) }
    }

    @discardableResult
    public func v2SubmitUiInteraction(conversationId: String, interaction: [String: Any]) async throws -> [String: Any] {
        try await withMappedV2 { ep in
            let data = try await AppleRemoteHostAPI.v2SubmitUiInteractionData(endpoint: ep, conversationID: conversationId, interactionData: try JSONSerialization.data(withJSONObject: interaction))
            return (try? JSONSerialization.jsonObject(with: data) as? [String: Any]) ?? [:]
        }
    }

    public func v2ListUiSurfaces(conversationId: String) async throws -> [AgentCoreJSONValue] {
        try await IOSHostReadGate.read(from: config.baseURL) {
            try await withMappedV2 { try await AppleRemoteHostAPI.v2ListUiSurfacesRaw(endpoint: $0, conversationID: conversationId).compactMap { Self.coreJSONValue(from: $0) } }
        }
    }

    func observeRun(_ input: IOSRunObservationRequest) async throws -> IOSRunObservation? {
        var queryItems = [
            URLQueryItem(name: "operation", value: input.operation),
            URLQueryItem(name: "conversation_id", value: input.conversation_id),
            URLQueryItem(name: "expected_host_id", value: input.expected_host_id),
            URLQueryItem(name: "client_id", value: input.client_id),
        ]
        if let expectedRunID = input.expected_run_id {
            queryItems.append(URLQueryItem(name: "expected_run_id", value: expectedRunID))
        }
        if let assistantMessageID = input.assistant_message_id {
            queryItems.append(URLQueryItem(name: "assistant_message_id", value: assistantMessageID))
        }
        let envelope: IOSRunObservationEnvelope = try await IOSHostReadGate.read(from: config.baseURL) {
            try await pairedGetRequest(queryItems: queryItems, path: "chat/conversations/\(input.conversation_id)/observe", envelope: .sourceProjection)
        }
        return try envelope.validated(for: input)
    }

    nonisolated struct ConversationPin: Decodable, Sendable {
        let isPinned: Bool
        var isArchived: Bool? = nil
        var idleSinceMs: Int64? = nil
        let configurationRevision: Int64
        let conversation_id: String?

        func shelf(for row: AppleConversationShelf) -> AppleConversationShelf {
            .init(isPinned: isPinned, isArchived: isArchived ?? false, idleSinceMs: idleSinceMs ?? row.idleSinceMs)
        }
    }

    func conversationPins(_ ids: [String], retry: Bool = false) async throws -> [String: ConversationPin] {
        nonisolated struct Response: Decodable, Sendable { let pins: [String: ConversationPin] }
        guard let host = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        var pins: [String: ConversationPin] = [:]
        for start in stride(from: 0, to: ids.count, by: 256) {
            let page = ids[start..<min(start + 256, ids.count)]
            guard let first = page.first, UUID(uuidString: first) != nil else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            let result: Response = try await IOSHostReadGate.read(from: config.baseURL, retry: retry && start == 0) {
                try await pairedReadRequest(AgentCoreJSONValue.object([
                    "expected_host_id": .string(host), "operation": .string("read"),
                    "conversation_id": .string(first), "pin_ids": .array(page.map { .string($0) })
                ]), path: "chat/conversations/\(first)/configuration")
            }
            for (id, pin) in result.pins {
                guard page.contains(id), pin.configurationRevision > 0 else { throw IOSApplicationRuntimeError.invalidResponse }
                pins[id] = pin
            }
        }
        return pins
    }

    func setConversationShelf(_ id: String, _ change: AppleConversationShelf.Change, expectedRevision: Int64) async throws {
        guard let host = config.expectedHostId, UUID(uuidString: id) != nil,
              expectedRevision > 0, expectedRevision < Int64.max else { throw IOSApplicationRuntimeError.invalidResponse }
        var request: [String: AgentCoreJSONValue] = [
            "expected_host_id": .string(host), "operation": .string("patch"),
            "conversation_id": .string(id), "expected_revision": .signedInteger(expectedRevision),
        ]
        for (field, on) in change.patch { request[field] = .bool(on) }
        let result: ConversationPin = try await pairedReadRequest(AgentCoreJSONValue.object(request), path: "chat/conversations/\(id)/configuration")
        let saved = switch change { case .pinned(let on): result.isPinned == on; case .archived(let on): result.isArchived == on }
        guard result.conversation_id == id, saved,
              result.configurationRevision == expectedRevision + 1 else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
    }

    func permissionConfiguration(owner: IOSRemoteSubmissionIdentity,
        expectedRevision: Int64? = nil, profile: ApplePermissionMode? = nil, minimumPolicyRevision: Int64? = nil) async throws -> IOSRemotePermissionConfiguration {
        struct Request: Encodable {
            let operation: String
            let expected_host_id: String
            let client_id: String
            let conversation_id: String
            let expected_run_id: String
            let assistant_message_id: String
            let expected_revision: Int64?
            let permission_profile: ApplePermissionMode?
            let minimum_policy_revision: Int64?
        }
        guard owner.source_host_id == config.expectedHostId, owner.client_id == config.clientId,
              expectedRevision.map({ $0 >= 0 && $0 < Int64.max }) ?? true,
              (expectedRevision == nil) == (profile == nil) else {
            throw IOSApplicationRuntimeError.rejected("Permission configuration pairing changed")
        }
        let request = Request(
            operation: profile == nil ? "read" : "patch", expected_host_id: owner.source_host_id,
            client_id: owner.client_id, conversation_id: owner.conversation_id,
            expected_run_id: owner.submission_id, assistant_message_id: owner.assistant_message_id,
            expected_revision: expectedRevision, permission_profile: profile, minimum_policy_revision: minimumPolicyRevision)
        let value: IOSRemotePermissionConfiguration = try await IOSHostReadGate.read(from: config.baseURL, automatic: profile == nil) {
            try await pairedReadRequest(request, path: "chat/conversations/\(owner.conversation_id)/configuration")
        }
        try value.validate(conversationID: owner.conversation_id, runID: owner.submission_id)
        if value.owner.kind == .remote, value.owner.identity != owner {
            throw IOSApplicationRuntimeError.rejected("Permission configuration source identity changed")
        }
        if value.owner.kind == .local, value.owner.assistant_message_id != owner.assistant_message_id {
            throw IOSApplicationRuntimeError.rejected("Permission configuration assistant owner changed")
        }
        if let profile, let expectedRevision {
            guard value.permission_profile == profile, value.configuration_revision == expectedRevision + 1 else {
                throw IOSApplicationRuntimeError.rejected("Host permission save was not confirmed")
            }
        }
        return value
    }

    func submissionReceipt(identity: IOSRemoteSubmissionIdentity, digest: String, cancel: Bool) async throws -> IOSSourceSubmissionReceipt? {
        struct Query: Encodable { let expected_host_id: String; let operation: String; let identity: IOSRemoteSubmissionIdentity; let request_digest: String }
        guard let expectedHostId = config.expectedHostId,
              identity.source_host_id == expectedHostId,
              identity.client_id == config.clientId else {
            throw IOSApplicationRuntimeError.rejected("Submission source identity changed")
        }
        let receipt: IOSSourceSubmissionReceipt? = try await pairedReadRequest(Query(expected_host_id: expectedHostId, operation: cancel ? "cancel" : "observe",
            identity: identity, request_digest: digest), path: "chat/conversations/\(identity.conversation_id)")
        guard receipt == nil || (receipt?.identity == identity && receipt?.request_digest == digest) else {
            throw IOSApplicationRuntimeError.rejected("Submission receipt owner changed")
        }
        return receipt
    }

    func resumeObservedRun(_ run: IOSRunObservation) -> AsyncThrowingStream<WebAgentStreamEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    guard let host = config.expectedHostId, run.client_id == config.clientId,
                          run.recovery == "resume_required", run.worker.state == "absent",
                          MobileHostTransportPolicy.allows(config.baseURL) else {
                        throw IOSApplicationRuntimeError.rejected("Resume requires an exact recoverable paired Host Run")
                    }
                    try run.validate(conversation: run.conversation_id, client: config.clientId, previous: nil)
                    let request = try AppleRemoteHostHTTP.makeRequest(
                        url: endpoint().url(path: "chat/conversations/\(run.conversation_id)/messages"), method: "POST",
                        token: config.token, clientName: "nola-ios", timeout: 60, accept: "text/event-stream",
                        jsonBody: ["conversation_id": run.conversation_id, "expected_run_id": run.run_id, "expected_host_id": host, "client_id": config.clientId],
                        encryptBody: true, clearAuthorizationHeader: true
                    )
                    try await sendStream(request, continuation: continuation)
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func sameExpertConnection(as other: WebAgentProvider) -> Bool { config == other.config }

    func expertRooms(command: AgentCoreJSONValue, expectedEpoch: String?) async throws -> AppleExpertRoomHostResponse<AgentCoreJSONValue> {
        guard let host = config.expectedHostId else { throw IOSApplicationRuntimeError.rejected("Reconnect the conversation's Host before choosing an expert.") }
        let value: AppleExpertRoomHostResponse<AgentCoreJSONValue> = try await pairedReadRequest(
            ApplePairedUIRequests.ExpertRooms(expected_host_id: host, expected_source_store_epoch: expectedEpoch, command: command),
            path: "agent-rooms", envelope: .agentRooms)
        try value.validate(hostID: host, expectedEpoch: expectedEpoch)
        return value
    }

    private typealias PairedReadEnvelope = ApplePairedReadEnvelope

    private func pairedGetRequest<Result: Decodable & Sendable>(
        queryItems: [URLQueryItem],
        path: String,
        envelope responseEnvelope: PairedReadEnvelope = .result,
        timeout: TimeInterval = 30,
        responseByteLimit: Int = 512 * 1024,
        acceptedStatusCodes: Set<Int>? = nil
    ) async throws -> Result {
        guard let source = config.expectedHostId, MobileHostTransportPolicy.allows(config.baseURL) else {
            throw IOSApplicationRuntimeError.rejected("Journal requires a paired authenticated Host")
        }
        let baseURL = Self.mobileURL(baseURL: config.baseURL, path: path)
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)
        if !queryItems.isEmpty { components?.queryItems = queryItems }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: components?.url ?? baseURL, method: "GET", token: config.token, clientName: "nola-ios",
            timeout: timeout, clearAuthorizationHeader: true
        )
        return try await executePairedReadRequest(request, source: source, envelope: responseEnvelope, responseByteLimit: responseByteLimit, acceptedStatusCodes: acceptedStatusCodes)
    }

    private func pairedReadRequest<Input: Encodable, Result: Decodable & Sendable>(
        _ input: Input, path: String, envelope responseEnvelope: PairedReadEnvelope = .result,
        timeout: TimeInterval = 30, responseByteLimit: Int = 512 * 1024, requestByteLimit: Int = 64 * 1024, acceptedStatusCodes: Set<Int>? = nil
    ) async throws -> Result {
        guard let source = config.expectedHostId, MobileHostTransportPolicy.allows(config.baseURL) else {
            throw IOSApplicationRuntimeError.rejected("Journal requires a paired authenticated Host")
        }
        let encoded = try AppleJSONCodec.encoder.encode(input)
        guard encoded.count <= requestByteLimit, let payload = try JSONSerialization.jsonObject(with: encoded) as? [String: Any] else {
            throw IOSApplicationRuntimeError.rejected("Invalid journal request budget")
        }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: Self.mobileURL(baseURL: config.baseURL, path: path), method: "POST", token: config.token, clientName: "nola-ios",
            timeout: timeout, jsonBody: payload, encryptBody: true, clearAuthorizationHeader: true
        )
        return try await executePairedReadRequest(request, source: source, envelope: responseEnvelope, responseByteLimit: responseByteLimit, acceptedStatusCodes: acceptedStatusCodes)
    }

    private func executePairedReadRequest<Result: Decodable & Sendable>(
        _ request: URLRequest, source: String, envelope responseEnvelope: PairedReadEnvelope,
        responseByteLimit: Int, acceptedStatusCodes: Set<Int>?
    ) async throws -> Result {
        func decode(_ data: Data, response: URLResponse) throws -> Result {
            let statusCode = (response as? HTTPURLResponse)?.statusCode ?? 200
            if let http = response as? HTTPURLResponse,
               !(acceptedStatusCodes?.contains(http.statusCode) ?? (200...299).contains(http.statusCode)) {
                throw IOSRunObservationTransportError.http(http.statusCode)
            }
            do {
                return try AppleRemoteHostHTTP.decodePairedReadResponse(
                    data: data, httpStatusCode: statusCode, token: config.token,
                    expectedHostID: source, envelope: responseEnvelope, acceptedStatusCodes: acceptedStatusCodes
                )
            } catch AppleRemoteHostClientError.invalidEnvelope {
                throw IOSApplicationRuntimeError.rejected("Journal response is not authenticated encryption")
            } catch AppleRemoteHostClientError.invalidResponse(let reason) where reason == "Source Host mismatch" {
                throw IOSApplicationRuntimeError.rejected("Journal source Host changed")
            } catch is AppleRemoteHostClientError {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
        if let streamLoader {
            let loaded = try await streamLoader(request)
            let data = try await AppleRemoteHostHTTP.collectBoundedBytes(loaded.bytes, limit: responseByteLimit)
            return try decode(data, response: loaded.response)
        }
        let (data, response) = try await AppleBoundedHTTP.read(request, session: endpoint().session, limit: responseByteLimit)
        return try decode(data, response: response)
    }

    func prepareStandaloneSubmission(_ original: [String: Any], previous: IOSRemoteSubmissionIdentity? = nil) async throws
        -> (identity: IOSRemoteSubmissionIdentity, digest: String, request: AgentCoreJSONValue) {
        var payload = original
        // Standalone summary/model-test calls still own a new explicit
        // submission; these identifiers are created once before hashing.
        if payload["conversationId"] == nil { payload["conversationId"] = UUID().uuidString }
        if payload["submission_id"] == nil { payload["submission_id"] = UUID().uuidString }
        if payload["user_message_id"] == nil { payload["user_message_id"] = UUID().uuidString }
        guard let host = config.expectedHostId, let conversation = payload["conversationId"] as? String,
              let submission = payload["submission_id"] as? String, let user = payload["user_message_id"] as? String else {
            throw IOSApplicationRuntimeError.rejected("Submission requires explicit conversation and message identity")
        }
        if payload["assistant_message_id"] == nil { payload["assistant_message_id"] = "\(submission):assistant" }
        guard let assistant = payload["assistant_message_id"] as? String else {
            throw IOSApplicationRuntimeError.rejected("Submission requires explicit conversation and message identity")
        }
        let identity = IOSRemoteSubmissionIdentity(source_host_id: host, client_id: config.clientId,
            conversation_id: conversation, submission_id: submission, user_message_id: user, assistant_message_id: assistant)
        if let previous {
            guard previous.source_host_id == host, previous.client_id == config.clientId,
                  previous.conversation_id == conversation,
                  previous.assistant_message_id == payload["expected_parent_message_id"] as? String else {
                throw IOSApplicationRuntimeError.rejected("Previous submission belongs to a different source or parent")
            }
        }
        payload = try await prepareHostToolPlan(payload, sourceRunID: previous?.submission_id,
            sourceAssistantMessageID: previous?.assistant_message_id)
        struct Query: Encodable { let operation = "prepare"; let identity: IOSRemoteSubmissionIdentity; let request: AgentCoreJSONValue }
        nonisolated struct Prepared: Decodable, Sendable { let identity: IOSRemoteSubmissionIdentity; let request_digest: String }
        let prepared: Prepared = try await pairedReadRequest(Query(identity: identity,
            request: AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: payload))),
            path: "chat/conversations/\(conversation)")
        guard prepared.identity == identity else { throw IOSApplicationRuntimeError.rejected("Submission preparation owner changed") }
        guard prepared.request_digest.utf8.count == 64,
              prepared.request_digest.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw IOSApplicationRuntimeError.rejected("Invalid prepared submission digest")
        }
        let frozen = try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: payload))
        return (identity, prepared.request_digest, frozen)
    }

    private func streamEvents(input: ModelInput, boundRequestDigest: String?, frozenPayload: AgentCoreJSONValue?, continuation: AsyncThrowingStream<WebAgentStreamEvent, Error>.Continuation) async throws {
        try Self.requireAllowedTransport(config.baseURL)
        let v2ConvID = input.userPrefs["host_conversation_id"] ?? input.userPrefs["conversation_id"] ?? "default"
        let timeout: TimeInterval = input.userPrefs["request_timeout_seconds"].flatMap(TimeInterval.init).flatMap { $0 > 0 ? $0 : nil } ?? 60
        var payload: [String: Any]
        if let frozenPayload {
            guard let frozen = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(frozenPayload)) as? [String: Any] else {
                throw IOSApplicationRuntimeError.rejected("Invalid frozen submission request")
            }
            payload = frozen
        } else { payload = makeHostAgentPayload(input: input) }
        let digest: String
        if let boundRequestDigest { digest = boundRequestDigest }
        else {
            let prepared = try await prepareStandaloneSubmission(payload)
            guard let preparedPayload = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(prepared.request)) as? [String: Any] else {
                throw IOSApplicationRuntimeError.rejected("Invalid prepared submission request")
            }
            payload = preparedPayload; digest = prepared.digest
        }
        payload["request_digest"] = digest
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(v2ConvID)/messages"),
            method: "POST", token: config.token, clientName: "nola-ios", timeout: timeout,
            accept: "text/event-stream", jsonBody: payload, encryptBody: true, clearAuthorizationHeader: true
        )
        try await sendStream(request, continuation: continuation)
    }

    private static let errorResponseByteLimit = 64 * 1024

    private func validateStreamResponse(_ response: HTTPURLResponse, body: Data) throws {
        if response.statusCode == 409 {
            switch (try? AppleRemoteHostHTTP.decodeMobileResponseObject(body, token: config.token))?["code"] as? String {
            case IOSStaleQueuedMessage.code: throw IOSStaleQueuedMessage()
            case IOSStaleMessageEdit.code: throw IOSStaleMessageEdit()
            default: break
            }
            throw IOSRunObservationTransportError.http(409)
        }
        try Self.validateHTTP(response: response, data: body)
    }

    private func consumeEvents<Bytes: AsyncSequence>(
        bytes: Bytes, response: URLResponse,
        continuation: AsyncThrowingStream<WebAgentStreamEvent, Error>.Continuation
    ) async throws where Bytes.Element == UInt8, Bytes.AsyncIterator: SendableMetatype {
        if let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            var body = Data()
            var iterator = bytes.makeAsyncIterator()
            while let byte = try await IOSHTTPByteIterator.next(&iterator) {
                body.append(byte)
                if body.count >= Self.errorResponseByteLimit { break }
            }
            try validateStreamResponse(http, body: body)
        }
        try await AppleSSEFrameParser.consumeFrames(bytes: bytes) { raw in
            if raw == "[DONE]" { return true }
            if let event = try Self.parseSSEPayload(raw, token: config.token) { continuation.yield(event) }
            return false
        }
    }

    private static func isLoopbackHost(_ host: String) -> Bool {
        AppleRemoteHostURL.isLoopbackHost(host.trimmingCharacters(in: CharacterSet(charactersIn: ".")))
    }

    private func hostModelSettings(modelsOnly: Bool = false) async throws -> [String: Any] {
        guard MobileHostTransportPolicy.allows(config.baseURL) else { throw IOSApplicationRuntimeError.rejected("Host transport is not permitted") }
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: Self.hostSettingsURL(baseURL: config.baseURL, modelsOnly: modelsOnly),
            method: "GET", token: config.token, clientName: "nola-ios", timeout: 15, mobileCryptoHeader: false, clearAuthorizationHeader: true
        )
        let (data, response) = try await sendData(request)
        try Self.validateHTTP(response: response, data: data)
        return try AppleRemoteHostHTTP.decodeMobileResponseObject(data, token: config.token)
    }

    /// Read the same Host contract through this owner's configured transport.
    /// Capability refresh and inference must not use different connections.
    func hostAgentSettings(retry: Bool = false) async throws -> HostAgentSettings {
        do {
            return try await IOSHostReadGate.read(from: config.baseURL, retry: retry) {
                try AppleJSONCodec.decoder.decode(HostAgentSettings.self,
                    from: JSONSerialization.data(withJSONObject: try await hostModelSettings()))
            }
        } catch {
            throw Self.friendlyHostError(error, baseURL: config.baseURL)
        }
    }

    func prepareHostToolPlan(_ original: [String: Any], sourceRunID: String? = nil,
                             sourceAssistantMessageID: String? = nil) async throws -> [String: Any] {
        if let commandID = original["queued_user_command_id"] as? String {
            guard !commandID.isEmpty, commandID.utf8.count <= 128,
                  commandID.trimmingCharacters(in: .whitespacesAndNewlines) == commandID,
                  !commandID.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains),
                  original["submission_id"] as? String == commandID,
                  original["user_message_id"] as? String == "ui:\(commandID):user",
                  original["assistant_message_id"] as? String == "\(commandID):assistant",
                  (original["execution_backend"] as? String ?? "nola") == "nola",
                  (original["external_session_id"] as? String ?? "").isEmpty else {
                throw IOSApplicationRuntimeError.rejected("Invalid queued UI command identity")
            }
        }
        guard let host = config.expectedHostId, let sessionID = original["conversationId"] as? String,
              !sessionID.isEmpty, original["tool_plan_ref"] == nil else {
            throw IOSApplicationRuntimeError.rejected("Tool plan requires an unbound paired conversation")
        }
        guard (sourceRunID == nil) == (sourceAssistantMessageID == nil),
              original["expected_configuration_revision"] == nil else {
            throw IOSApplicationRuntimeError.rejected("Submission frontier is already frozen or its source witness is incomplete")
        }
        struct FrontierQuery: Encodable {
            let expected_host_id: String
            let client_id: String
            let conversation_id: String
            let expected_run_id: String?
            let assistant_message_id: String?
        }
        let frontier: AppleSubmissionFrontier = try await pairedReadRequest(FrontierQuery(
            expected_host_id: host, client_id: config.clientId, conversation_id: sessionID,
            expected_run_id: sourceRunID, assistant_message_id: sourceAssistantMessageID),
            path: "chat/conversations/\(sessionID)/configuration")
        try frontier.validate(host: host, client: config.clientId, conversation: sessionID,
            observedParent: original["expected_parent_message_id"] as? String)
        // Only fresh requests enter this path. Bound/unknown submissions replay
        // their exact durable payload and honor any explicit conversation model override.
        let frozenSelection: AppleRemoteHostModelCatalog.EffectiveSelection?
        if (original["execution_backend"] as? String ?? "nola") == "nola" {
            guard original["model_intent"] == nil else {
                throw IOSApplicationRuntimeError.rejected("Model intent is already frozen")
            }
            let requestedModelID = (original["selectedModelId"] as? String)
                ?? (original["modelId"] as? String)
                ?? frontier.selected_model_id
            frozenSelection = try AppleRemoteHostModelCatalog.freezeEffective(
                selectedModelID: requestedModelID,
                settings: await hostModelSettings(modelsOnly: true),
                expectedHostID: host
            )
        } else { frozenSelection = nil }
        struct Query: Encodable { let expected_host_id: String; let client_id: String; let session_id: String }
        let plan: IOSRemoteHostToolPlan = try await pairedReadRequest(
            Query(expected_host_id: host, client_id: config.clientId, session_id: sessionID), path: "agent/tool-plan/prepare")
        var payload = original
        payload["expected_configuration_revision"] = frontier.configuration_revision.map { $0 as Any } ?? NSNull()
        payload["expected_parent_message_id"] = frontier.parent_message_id.map { $0 as Any } ?? NSNull()
        if let frozenSelection {
            switch frozenSelection {
            case .intent(let frozenModel):
                try AppleRemoteHostModelCatalog.validateUnchanged(frozenModel, settings: await hostModelSettings(modelsOnly: true))
                // Prompt voice is independent of the model's reasoning tier.
                payload["model_intent"] = try frozenModel.payload(tier: "balanced")
            case .localModelID(let localID):
                payload["selectedModelSource"] = "local"
                payload["modelId"] = localID
            }
        }
        payload["tool_plan_ref"] = try plan.validatedReference(hostID: host, clientID: config.clientId, sessionID: sessionID)
        return payload
    }

    public func makeHostAgentPayload(input: ModelInput) -> [String: Any] {
        var payload = Self.makeHostAgentPayload(input: input)
        let expectedHostId = config.expectedHostId
            ?? ModelSelectionManager.pairedWebHostIdentity(for: config.baseURL)
        if let expectedHostId { payload["expected_host_id"] = expectedHostId }
        payload["client_id"] = config.clientId
        if input.userPrefs["hybrid_device_tools_enabled"] == "true",
           let expectedHostId,
           let sessionId = payload["conversationId"] as? String,
           let bridge = Self.deviceBridgeAdvertisement(
                hostId: expectedHostId,
                clientId: config.clientId,
                sessionId: sessionId,
                allowedCapabilities: Set(
                    (input.userPrefs["hybrid_device_capabilities"] ?? "")
                        .split(separator: ",")
                        .map(String.init)
                ),
                userApprovedResultEgress: input.userPrefs["hybrid_device_result_egress_enabled"] == "true",
                isForeground: input.userPrefs["app_foreground"] != "false"
           ) {
            payload["device_bridge"] = bridge
        }
        return payload
    }

    private static func deviceBridgeAdvertisement(
        hostId: String, clientId: String, sessionId: String,
        allowedCapabilities: Set<String>, userApprovedResultEgress: Bool, isForeground: Bool
    ) -> [String: Any]? {
        let identity = AgentCoreExpectedIdentity(hostId: hostId, clientId: clientId, sessionId: sessionId)
        guard let plan = try? AgentCoreToolCatalog.prepareBoundPlan(
            for: .hybrid, expectedIdentity: identity, isForeground: isForeground, allowedCapabilities: allowedCapabilities,
            resultEgressAuthorization: IOSAgentResultEgressAuthorization.explicitUserApproval(identity: identity, userApproved: userApprovedResultEgress)
        ) else { return nil }
        let tools = plan.output.enabledTools.compactMap { tool -> [String: Any]? in
            guard tool.route == "device", allowedCapabilities.contains(tool.capability),
                  let data = try? AppleJSONCodec.encoder.encode(tool.schema),
                  let schema = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
            return [
                "schema": schema, "capability": tool.capability,
                "allow_result_egress": !tool.requiresResultEgress || plan.resultEgressGrants.contains { $0.toolId == tool.toolId && $0.route == tool.route },
            ]
        }
        guard !tools.isEmpty else { return nil }
        return [
            "protocol_version": 1, "host_id": hostId, "client_id": clientId, "session_id": sessionId,
            "allow_result_egress": !plan.resultEgressGrants.isEmpty, "policy_digest": plan.output.policyDigest,
            "manifest_digest": plan.output.manifestDigest, "manifest_valid_until_ms": plan.output.manifestValidUntilMs, "tools": tools,
        ]
    }

    public static func makeHostAgentPayload(input: ModelInput) -> [String: Any] {
        let message = input.userPrefs["message"] ?? ""
        let maxIterations = max(0, Int(input.userPrefs["web_agent_max_iterations"] ?? "") ?? defaultMaxIterations)
        let hostMessages: [[String: Any]] = {
            guard let raw = input.userPrefs["host_agent_messages"], let data = raw.data(using: .utf8),
                  let parsed = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
                return [["role": "user", "content": message]]
            }
            let sanitized = parsed.compactMap { item -> [String: Any]? in
                let role = (item["role"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let content = (item["content"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard (role == "user" || role == "assistant"), !content.isEmpty else { return nil }
                return ["role": role, "content": content]
            }
            return sanitized.isEmpty ? [["role": "user", "content": message]] : sanitized
        }()
        var payload: [String: Any] = [
            "content": message, "messages": hostMessages, "expert_dispatch": "main_agent",
            "allow_local_dev_tools": input.userPrefs["host_allow_local_dev_tools"] != "false",
            "agent_mode": true, "max_iterations": maxIterations,
            "timezone": TimeZone.current.identifier, "language": Locale.current.identifier,
            "expected_parent_message_id": input.userPrefs["expected_parent_message_id"].map { $0 as Any } ?? NSNull(),
        ]
        if !input.attachments.isEmpty {
            payload["attachments"] = input.attachments.map { a -> [String: String] in
                a.text.map { ["name": a.name, "mimeType": a.mimeType, "text": $0] } ?? ["name": a.name, "mimeType": a.mimeType, "data_base64": a.base64Data]
            }
        }
        if let selected = input.selectedExperts, !selected.isEmpty {
            if let mentions = input.expertMentions {
                payload["expert_mentions"] = ["version": mentions.version, "segments": mentions.segments.map {
                    var value = ["text": $0.text]; value["agent_id"] = $0.agentID; return value
                }] as [String: Any]
            }
            payload["expected_source_store_epoch"] = input.expertSelectionSourceEpoch
            payload["selected_experts"] = selected.map { e -> [String: Any] in
                ["agent_id": e.agentID, "agent_revision": e.agentRevision, "participant_id": e.participantID as Any? ?? NSNull(), "context_conversation_id": e.contextConversationID as Any? ?? NSNull()]
            }
        }
        let trimmedPairs: [(String, String)] = [
            ("host_conversation_id", "conversationId"), ("submission_id", "submission_id"),
            ("user_message_id", "user_message_id"), ("assistant_message_id", "assistant_message_id"),
            ("execution_backend", "execution_backend"), ("external_session_id", "external_session_id"),
            ("native_app_host_id", "native_app_host_id"),
        ]
        for (prefKey, payloadKey) in trimmedPairs {
            if let v = input.userPrefs[prefKey]?.trimmingCharacters(in: .whitespacesAndNewlines), !v.isEmpty { payload[payloadKey] = v }
        }
        if let commandID = input.userPrefs["queued_user_command_id"] { payload["queued_user_command_id"] = commandID }
        if let profile = input.userPrefs["permission_profile"]?.trimmingCharacters(in: .whitespacesAndNewlines), ApplePermissionMode(rawValue: profile) != nil {
            payload["permission_profile"] = profile; payload["permissionProfile"] = profile
        }
        for key in ["response_style", "custom_system_prompt"] {
            if let v = input.userPrefs[key], !v.isEmpty { payload[key] = v }
        }
        return payload
    }

    public static func parseSSEObject(_ object: [String: Any]) -> WebAgentStreamEvent? {
        let type = object["type"] as? String
        if type == "submission_receipt", let receipt = object["receipt"] as? [String: Any], let value = coreJSONValue(from: receipt) { return .submissionReceipt(value) }
        if type == "assistant_journal_committed_v1" || type == "assistant_run_terminal_committed_v1" {
            guard let value = coreJSONValue(from: object) else { return .error("Invalid assistant journal notification") }
            return type == "assistant_journal_committed_v1" ? .assistantJournalCommitted(value) : .assistantRunTerminalSealed(value)
        }
        if type == "external_session_started" {
            let backendID = (object["backend_id"] as? String ?? object["execution_backend"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let sessionID = (object["session_id"] as? String ?? object["external_session_id"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            guard !backendID.isEmpty, !sessionID.isEmpty else { return .error("Agent Host protocol violation: malformed external session event") }
            return .externalSessionStarted(backendID: backendID, sessionID: sessionID)
        }
        if let type, ["turn_completed", "turn_failed", "turn_cancelled"].contains(type), object["protocol_version"] as? Int == 1, object["event"] == nil,
           let terminal = AgentCoreTurnTerminalEnvelope.decodeHost(from: object) {
            return .coreTurnTerminal(terminal, trace: AgentTraceAdapter.decodeNestedTrace(from: object))
        }
        if let v2 = AppleV2StreamEventPayload.decode(object) {
            switch v2 {
            case .sessionStarted(let sessionId, _): return .v2SessionStarted(sessionId: sessionId)
            case .textDelta(let delta): return .v2TextDelta(delta)
            case .streamReset: return .v2StreamReset
            case .modelRetry(let message): return .v2ModelRetry(message: message)
            case .reasoningDelta(let delta): return .v2ReasoningDelta(delta)
            case .toolStarted(let callID, let name, let arguments): return .v2ToolStarted(callID: callID, name: name, arguments: arguments)
            case .toolFinished(let callID, let name, let isError, let summary, let cancelled):
                return .v2ToolFinished(callID: callID, name: name, isError: isError, summary: summary, cancelled: cancelled)
            case .compacted(let summary): return .v2Compacted(summary: summary)
            case .uiSurface(let snap): if let snap, let val = coreJSONValue(from: snap) { return .v2UiSurface(val) }
            case .permissionRequested(let requestID, let tool, let reason, let allowSessionGrant, _, let preview, let target, let suggestedPrefix):
                return .v2PermissionRequested(requestID: requestID, tool: tool, reason: reason, allowSessionGrant: allowSessionGrant, preview: preview, target: target, suggestedPrefix: suggestedPrefix)
            case .userQuestion(let requestID, let question, let options): return .v2UserQuestion(requestID: requestID, question: question, options: options)
            case .userQuestionResolved(let requestID): return .v2UserQuestionResolved(requestID: requestID)
            case .turnCompleted(let sessionID, let finalText, let cancelled, let incomplete):
                return .v2TurnCompleted(sessionID: sessionID, finalText: finalText, cancelled: cancelled, incomplete: incomplete)
            case .expertReply: if type == "expert_reply" { return nil }
            }
        }
        switch type {
        case "core_task_updated":
            guard let value = coreJSONValue(from: object), let envelope = AgentCoreTaskEventEnvelope.decodeHost(from: value) else {
                return .error("Agent Host protocol violation: malformed Core task projection")
            }
            return .coreTaskUpdated(envelope)
        case "core_skill_runtime_updated", "core_capabilities_activated", "status_notice", "permission_resolved", "expert_reply":
            return nil
        case "core_permission_projection_updated":
            guard let p = object["permission_projection"], JSONSerialization.isValidJSONObject(p),
                  let data = try? JSONSerialization.data(withJSONObject: p),
                  let value = try? AppleJSONCodec.decoder.decode(AgentCorePermissionProjection.self, from: data) else {
                return .error("Agent Host protocol violation: malformed Core permission projection")
            }
            return .corePermissionProjectionUpdated(value)
        case "core_memory_runtime_projection_updated":
            guard let p = object["memory_runtime_projection"], let value = coreJSONValue(from: p) else {
                return .error("Agent Host protocol violation: malformed Core memory runtime projection")
            }
            return .coreMemoryRuntimeProjectionUpdated(value)
        case "context_usage":
            guard object["protocol_version"] as? Int == 1, let data = try? JSONSerialization.data(withJSONObject: object),
                  let projection = try? AppleJSONCodec.decoder.decode(HostAgentContextUsageProjection.self, from: data) else {
                return .error("Agent Host protocol violation: malformed context usage projection")
            }
            return .contextUsageUpdated(projection)
        case "status":
            let detail = (object["detail"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            if detail == "external_session_started" {
                let backendID = (object["title"] as? String ?? object["backend_id"] as? String ?? object["execution_backend"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let sessionID = (object["text"] as? String ?? object["external_session_id"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                return (!backendID.isEmpty && !sessionID.isEmpty) ? .externalSessionStarted(backendID: backendID, sessionID: sessionID) : nil
            }
            if detail == "context_usage_committed", let data = try? JSONSerialization.data(withJSONObject: object),
               let projection = try? AppleJSONCodec.decoder.decode(HostAgentContextUsageProjection.self, from: data) {
                return .contextUsageUpdated(projection)
            }
            return nil
        case "error":
            if let code = (object["reason_code"] ?? object["code"]) as? String, AppleMainExpertDispatchRejection(rawValue: code) != nil { return .error(code) }
            if let msg = (object["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !msg.isEmpty { return .error(msg) }
            return .error("Agent Host returned an unspecified transport error")
        default: break
        }
        if type == "permission_request", let task = object["task_id"] as? String, !task.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            guard object["protocol_version"] as? Int == hostPermissionProtocolVersion, let request = permissionRequest(from: object) else {
                return .error("Invalid delegated permission challenge")
            }
            return .delegatedPermissionRequest(request)
        }
        guard let trace = AgentTraceAdapter.decodeNestedTrace(from: object) else {
            if let type, !type.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
               type != "permission_request", type != "device_tool_request", object["protocol_version"] == nil { return nil }
            return .error("Agent Host protocol violation: event is missing Core Trace")
        }
        switch type {
        case "permission_request":
            guard object["protocol_version"] as? Int == hostPermissionProtocolVersion else { return .error("Unsupported host permission protocol version") }
            guard let request = permissionRequest(from: object) else { return .error("Invalid permission instruction metadata") }
            return .permissionRequest(request, trace: trace)
        case "device_tool_request":
            return deviceToolRequest(from: object).map { .deviceToolRequest($0, trace: trace) }
        default:
            return .trace(trace)
        }
    }

    static func coreJSONValue(from object: [String: Any]) -> AgentCoreJSONValue? { coreJSONValue(from: object as Any) }

    static func coreJSONValue(from object: Any) -> AgentCoreJSONValue? {
        guard JSONSerialization.isValidJSONObject(object), let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return try? AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: data)
    }

    nonisolated static func sseDataLineValue(_ line: String) -> String? { AppleSSEFrameParser.dataLineValue(line) }
    nonisolated static func sseFramePayload(from dataLines: [String]) -> String? { AppleSSEFrameParser.framePayload(from: dataLines) }

    static func parseSSEPayload(_ raw: String, token: String) throws -> WebAgentStreamEvent? {
        guard let object = try? AppleSSEFrameParser.decodeJSONFrame(raw, token: token) else {
            if raw != "[DONE]", let data = raw.data(using: .utf8),
               let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any], parsed["type"] as? String == "encrypted" {
                throw NolaError.llm(.invalidResponse(reason: "Invalid encrypted Web bridge event"))
            }
            return nil
        }
        return parseSSEObject(object)
    }

    static func permissionRequest(from object: [String: Any]) -> HostAgentPermissionRequest? {
        guard let allowConversation = object["allow_conversation"] as? Bool,
              let instructions = AgentPermissionInstruction.decode(object["permission_instructions"]),
              let id = object["id"] as? String, !id.isEmpty else { return nil }
        let nonBlank: (String) -> String? = { key in
            (object[key] as? String).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.flatMap { $0.isEmpty ? nil : $0 }
        }
        return HostAgentPermissionRequest(
            id: id, allowConversation: allowConversation, supportsIntervention: object["supports_intervention"] as? Bool,
            toolName: (object["tool_name"] as? String) ?? (object["name"] as? String) ?? "tool",
            argsPreview: AppleRemoteHostHTTP.safeReviewText(from: object),
            match: object["match"] as? String ?? "*", reason: object["reason"] as? String ?? "",
            message: object["message"] as? String ?? "", nonce: object["nonce"] as? String,
            hostId: object["host_id"] as? String, clientId: object["client_id"] as? String,
            sessionId: object["session_id"] as? String, canonicalRunID: object["canonical_run_id"] as? String,
            expiresAt: (object["expires_at"] as? NSNumber)?.int64Value,
            protocolVersion: (object["protocol_version"] as? NSNumber)?.intValue,
            requiresHostReview: true, taskID: nonBlank("task_id"),
            permissionInstructions: instructions, suggestedPrefix: nonBlank("suggested_prefix")
        )
    }

    private static func deviceToolRequest(from object: [String: Any]) -> HostDeviceToolRequest? {
        guard let id = object["id"] as? String, let nonce = object["nonce"] as? String,
              let hostId = object["host_id"] as? String, let clientId = object["client_id"] as? String,
              let sessionId = object["session_id"] as? String, let toolName = object["tool_name"] as? String,
              let expiresAt = (object["expires_at"] as? NSNumber)?.int64Value,
              let protocolVersion = (object["protocol_version"] as? NSNumber)?.intValue,
              let rawArguments = object["arguments"], let arguments = coreJSONValue(from: rawArguments) else { return nil }
        let argsPreview = (object["args"] as? [String: Any]).flatMap { try? JSONSerialization.data(withJSONObject: $0, options: [.sortedKeys]) }.flatMap { String(data: $0, encoding: .utf8) } ?? ""
        return HostDeviceToolRequest(
            id: id, nonce: nonce, hostId: hostId, clientId: clientId, sessionId: sessionId, toolName: toolName,
            capability: (object["capability"] as? String).flatMap(AgentCoreCapability.init(rawValue:)),
            policyDigest: object["policy_digest"] as? String, manifestDigest: object["manifest_digest"] as? String,
            manifestValidUntilMs: (object["manifest_valid_until_ms"] as? NSNumber)?.int64Value,
            arguments: arguments, argsPreview: argsPreview, expiresAt: expiresAt, protocolVersion: protocolVersion
        )
    }

    private static func boolish(_ value: Any?) -> Bool? { AppleLossyDecoding.boolish(from: value) }
    public static func mobileURL(baseURL: URL, path: String) -> URL { AppleRemoteHostURL.apiURL(baseURL: baseURL, path: path) }
    public static func controlPlaneURL(baseURL: URL, path: String) -> URL? { AppleRemoteHostURL.controlPlaneURL(baseURL: baseURL, path: path) }
    nonisolated static func encryptMobileJSON(_ payload: [String: Any], token: String) throws -> [String: Any] { try AppleMobileBridgeCrypto.encryptJSON(payload, token: token) }
    nonisolated static func decryptMobileJSON(_ envelope: [String: Any], token: String) throws -> [String: Any] {
        do { return try AppleMobileBridgeCrypto.decryptJSON(envelope, token: token) }
        catch { throw NolaError.llm(.invalidResponse(reason: "Invalid encrypted Web bridge event")) }
    }
    static func applyMobileAuth(to request: inout URLRequest, token: String) {
        request.setValue(nil, forHTTPHeaderField: "Authorization")
        AppleMobileBridgeCrypto.applyAuthentication(to: &request, token: token, clientName: "nola-ios")
    }

    private final class PinnedSessionCache: @unchecked Sendable {
        private static let maxCachedSessions = 4
        private let lock = NSLock()
        private var sessions: [String: URLSession] = [:]
        private var order: [String] = []
        func session(for normalizedSHA256: String) -> URLSession {
            var evicted: [URLSession] = []
            let result = lock.withLock { () -> URLSession in
                if let cached = sessions[normalizedSHA256] {
                    order.removeAll { $0 == normalizedSHA256 }
                    order.append(normalizedSHA256)
                    return cached
                }
                let config = NolaTailcatTransport.sessionConfiguration()
                config.urlCache = nil; config.httpCookieStorage = nil; config.urlCredentialStorage = nil
                let session = URLSession(configuration: config, delegate: PinnedCertificateDelegate(expectedSHA256: normalizedSHA256), delegateQueue: nil)
                sessions[normalizedSHA256] = session
                order.append(normalizedSHA256)
                while order.count > Self.maxCachedSessions {
                    let oldest = order.removeFirst()
                    if let old = sessions.removeValue(forKey: oldest) {
                        evicted.append(old)
                    }
                }
                return session
            }
            for old in evicted { old.finishTasksAndInvalidate() }
            return result
        }
    }

    private static let pinnedSessionCache = PinnedSessionCache()
    static func makeURLSession(pinnedCertificateSHA256: String?) -> URLSession {
        Config.normalizedFingerprint(pinnedCertificateSHA256).map(pinnedSessionCache.session(for:)) ?? NolaTailcatTransport.session
    }

    private static let publicPreviewSession: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.urlCredentialStorage = nil
        configuration.urlCache = nil
        return URLSession(configuration: configuration)
    }()

    nonisolated static let maxPreviewBytes = 50 * 1024 * 1024
    nonisolated static let maxVideoPreviewBytes: Int64 = 256 * 1024 * 1024

    public static func fetchHostResource(from url: URL, token: String? = nil, pinnedCertificateSHA256: String? = nil) async throws -> Data {
        guard url.host != nil, url.user == nil, url.password == nil else { throw URLError(.badURL) }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 20)
        request.setValue("*/*", forHTTPHeaderField: "Accept")
        request.httpShouldHandleCookies = false
        let session: URLSession
        if let token = token?.trimmingCharacters(in: .whitespacesAndNewlines), !token.isEmpty {
            try requireAllowedTransport(url)
            applyMobileAuth(to: &request, token: token)
            session = makeURLSession(pinnedCertificateSHA256: pinnedCertificateSHA256)
        } else {
            guard url.scheme?.lowercased() == "https" else { throw URLError(.unsupportedURL) }
            session = publicPreviewSession
        }
        let (data, response) = try await AppleBoundedHTTP.read(request, session: session, limit: maxPreviewBytes, errorLimit: 64 * 1024)
        try validateHTTP(response: response, data: data)
        return data
    }

    public static func downloadHostResourceToFile(
        from url: URL,
        destination: URL,
        token: String? = nil,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> URL {
        guard url.host != nil, url.user == nil, url.password == nil else { throw URLError(.badURL) }
        var request = URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData, timeoutInterval: 120)
        request.setValue("*/*", forHTTPHeaderField: "Accept")
        request.httpShouldHandleCookies = false
        let session: URLSession
        if let token = token?.trimmingCharacters(in: .whitespacesAndNewlines), !token.isEmpty {
            try requireAllowedTransport(url)
            applyMobileAuth(to: &request, token: token)
            session = makeURLSession(pinnedCertificateSHA256: pinnedCertificateSHA256)
        } else {
            guard url.scheme?.lowercased() == "https" else { throw URLError(.unsupportedURL) }
            session = publicPreviewSession
        }
        let (tempURL, response) = try await session.download(for: request)
        defer { try? FileManager.default.removeItem(at: tempURL) }
        try validateHTTP(response: response, data: Data())
        let attrs = try FileManager.default.attributesOfItem(atPath: tempURL.path)
        let size = (attrs[.size] as? NSNumber)?.int64Value ?? 0
        guard size > 0, size <= maxVideoPreviewBytes else { throw URLError(.dataLengthExceedsMaximum) }
        try FileManager.default.createDirectory(at: destination.deletingLastPathComponent(), withIntermediateDirectories: true)
        if FileManager.default.fileExists(atPath: destination.path) {
            try? FileManager.default.removeItem(at: destination)
        }
        try FileManager.default.moveItem(at: tempURL, to: destination)
        return destination
    }

    private final class PinnedCertificateDelegate: NSObject, URLSessionDelegate {
        let expectedSHA256: String
        init(expectedSHA256: String) { self.expectedSHA256 = expectedSHA256 }
        func urlSession(_ session: URLSession, didReceive challenge: URLAuthenticationChallenge, completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void) {
            guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
                  let trust = challenge.protectionSpace.serverTrust,
                  let certificate = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first else {
                completionHandler(.performDefaultHandling, nil); return
            }
            let actual = Data(SHA256.hash(data: SecCertificateCopyData(certificate) as Data)).map { String(format: "%02X", $0) }.joined()
            completionHandler(actual == expectedSHA256 ? .useCredential : .cancelAuthenticationChallenge, actual == expectedSHA256 ? URLCredential(trust: trust) : nil)
        }
    }

    private static func validateHTTP(response: URLResponse, data: Data) throws {
        guard let http = response as? HTTPURLResponse else { throw NolaError.llm(.network(URLError(.badServerResponse))) }
        guard (200...299).contains(http.statusCode) else {
            let message = extractErrorMessage(from: data) ?? "HTTP \(http.statusCode)"
            if http.statusCode == 401 || http.statusCode == 403 {
                throw NolaError.llm(.invalidInput(reason: localizedFormat("chat.web_host.auth_failed", value: "Host authentication failed: %@", message)))
            }
            throw NolaError.llm(.invalidResponse(reason: message))
        }
    }

    private static func extractErrorMessage(from data: Data) -> String? {
        data.isEmpty ? nil : (AppleRemoteHostHTTP.extractOptionalErrorMessage(from: data) ?? String(data: data.prefix(500), encoding: .utf8))
    }

    private static func friendlyHostError(_ error: Error, baseURL: URL) -> Error {
        if let tailcatMessage = NolaTailcatTransport.userFacingErrorMessage(for: error) {
            return NolaError.llm(.network(NSError(domain: "WebAgentProvider.Tailcat", code: (error as NSError).code, userInfo: [NSLocalizedDescriptionKey: tailcatMessage])))
        }
        if case .failed(let stage) = NolaTailcatTransport.currentTransportMode(for: baseURL),
           let stageMessage = NolaTailcatTransport.userFacingMessage(forCode: stage) {
            return NolaError.llm(.network(NSError(domain: "WebAgentProvider.Tailcat", code: (error as NSError).code, userInfo: [NSLocalizedDescriptionKey: stageMessage])))
        }
        if let urlError = error as? URLError {
            switch urlError.code {
            case .cannotConnectToHost, .cannotFindHost, .notConnectedToInternet, .networkConnectionLost:
                let target = (baseURL.host ?? "").isEmpty ? baseURL.absoluteString : (baseURL.host ?? "")
                return NolaError.llm(.network(NSError(domain: "WebAgentProvider", code: urlError.errorCode, userInfo: [NSLocalizedDescriptionKey: localizedFormat("chat.web_host.connection_failed", value: "Cannot connect to host %@. Open Nola on your Mac, enable device connections, and confirm both devices are on the same network.", target)])))
            case .timedOut: return NolaError.llm(.timeout)
            default: return error
            }
        }
        return error
    }
}

public typealias IOSHostWorkspaceDirectoryListing = AppleRemoteWorkspaceDirectoryListing

nonisolated public struct IOSHostGitHubSkillSearchResult: Decodable, Equatable, Identifiable, Sendable {
    public var id: String { repo }
    public let repo, description, url: String
    public let stars: Int
    public let defaultBranch, updatedAt: String?
    private enum CodingKeys: String, CodingKey { case repo, description, stars, url, defaultBranch = "default_branch", updatedAt = "updated_at" }
    public init(repo: String, description: String = "", stars: Int = 0, url: String = "", defaultBranch: String? = nil, updatedAt: String? = nil) {
        self.repo = repo; self.description = description; self.stars = stars; self.url = url; self.defaultBranch = defaultBranch; self.updatedAt = updatedAt
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        repo = decodeString(c, .repo)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        description = decodeString(c, .description)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        stars = (try? c.decodeIfPresent(Int.self, forKey: .stars)) ?? 0
        url = decodeString(c, .url)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        defaultBranch = decodeFirstNonBlankString(c, .defaultBranch); updatedAt = decodeFirstNonBlankString(c, .updatedAt)
    }
}

nonisolated public struct IOSHostGitHubSkillInstallResult: Decodable, Equatable, Sendable {
    public let name, description, repo, branch, skillPath: String
    public let loadName, path: String?
    private enum CodingKeys: String, CodingKey { case name, loadName = "load_name", description, repo, branch, skillPath = "skill_path", path }
    public init(name: String, loadName: String? = nil, description: String = "", repo: String = "", branch: String = "", skillPath: String = "", path: String? = nil) {
        self.name = name; self.loadName = loadName; self.description = description; self.repo = repo; self.branch = branch; self.skillPath = skillPath; self.path = path
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = decodeString(c, .name)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        loadName = decodeFirstNonBlankString(c, .loadName)
        description = decodeString(c, .description)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        repo = decodeString(c, .repo)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        branch = decodeString(c, .branch)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        skillPath = decodeString(c, .skillPath)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        path = decodeFirstNonBlankString(c, .path)
    }
}

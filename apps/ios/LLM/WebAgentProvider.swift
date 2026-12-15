// SPDX-License-Identifier: Apache-2.0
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

/// Shared byte framing for chat and task SSE. Empty lines are protocol data,
/// and UTF-8 scalars may span arbitrary network chunks.
nonisolated struct WebAgentSSELineFramer {
    private var bytes = Data()
    mutating func append(_ byte: UInt8) -> String? {
        guard byte == 0x0A else { bytes.append(byte); return nil }
        defer { bytes.removeAll(keepingCapacity: true) }
        return String(decoding: bytes, as: UTF8.self)
    }
    mutating func finish() -> String? {
        guard !bytes.isEmpty else { return nil }
        defer { bytes.removeAll(keepingCapacity: true) }
        return String(decoding: bytes, as: UTF8.self)
    }
}

private struct LossyDecodedArray<Element: Decodable>: Decodable {
    let elements: [Element]

    init(from decoder: Decoder) throws {
        var container = try decoder.unkeyedContainer()
        var decoded: [Element] = []
        while !container.isAtEnd {
            if let element = try? container.decode(Element.self) {
                decoded.append(element)
            } else {
                _ = try? container.decode(DiscardedDecodable.self)
            }
        }
        self.elements = decoded
    }
}

private struct DiscardedDecodable: Decodable {}

private func decodeLossyArray<Element: Decodable, Key: CodingKey>(
    _ type: Element.Type,
    from container: KeyedDecodingContainer<Key>,
    forKey key: Key
) -> [Element] {
    (try? container.decode(LossyDecodedArray<Element>.self, forKey: key).elements) ?? []
}

private func decodeLossyStringArray<Key: CodingKey>(
    _ container: KeyedDecodingContainer<Key>,
    _ key: Key
) -> [String]? {
    let values = decodeLossyArray(String.self, from: container, forKey: key)
        .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
        .filter { !$0.isEmpty }
    return values.isEmpty ? nil : values
}

private func decodeString<Key: CodingKey>(
    _ container: KeyedDecodingContainer<Key>,
    _ key: Key
) -> String? {
    if let value = try? container.decodeIfPresent(String.self, forKey: key) {
        return value
    }
    if let value = try? container.decodeIfPresent(Int.self, forKey: key) {
        return String(value)
    }
    if let value = try? container.decodeIfPresent(Double.self, forKey: key) {
        return String(value)
    }
    if let value = try? container.decodeIfPresent(Bool.self, forKey: key) {
        return value ? "true" : "false"
    }
    return nil
}

private func decodeFirstNonBlankString<Key: CodingKey>(
    _ container: KeyedDecodingContainer<Key>,
    _ keys: Key...
) -> String? {
    for key in keys {
        guard let value = decodeString(container, key) else { continue }
        if !value.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return value
        }
    }
    return nil
}

private func decodeBoolish<Key: CodingKey>(
    _ container: KeyedDecodingContainer<Key>,
    _ key: Key
) -> Bool? {
    if let value = try? container.decodeIfPresent(Bool.self, forKey: key) {
        return value
    }
    if let value = try? container.decodeIfPresent(Int.self, forKey: key) {
        if value == 0 { return false }
        if value == 1 { return true }
        return nil
    }
    if let value = try? container.decodeIfPresent(Double.self, forKey: key) {
        if value == 0 { return false }
        if value == 1 { return true }
        return nil
    }
    if let value = try? container.decodeIfPresent(String.self, forKey: key) {
        switch value.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "true", "1", "yes", "y", "on":
            return true
        case "false", "0", "no", "n", "off":
            return false
        default:
            return nil
        }
    }
    return nil
}

nonisolated public struct HostAgentToolEvent: Identifiable, Codable, Equatable, Sendable {
    nonisolated public enum Status: String, Codable, Sendable {
        case running
        case succeeded
        case failed
        case cancelled
        case permissionRequired
    }

    public let id: String
    public let name: String
    public let argsPreview: String
    public let status: Status
    public let display: String
    public let text: String
    public let screenshotURL: URL?
    public let finalURL: URL?
    public let pageTitle: String?
    public let downloadURL: URL?
    public let downloadFilename: String?
    public let screenshotWarning: String?
    public let sensitive: Bool

    public init(
        id: String,
        name: String,
        argsPreview: String = "",
        status: Status,
        display: String = "",
        text: String = "",
        screenshotURL: URL? = nil,
        finalURL: URL? = nil,
        pageTitle: String? = nil,
        downloadURL: URL? = nil,
        downloadFilename: String? = nil,
        screenshotWarning: String? = nil,
        sensitive: Bool = false
    ) {
        self.id = id
        self.name = name
        self.argsPreview = argsPreview
        self.status = status
        self.display = display
        self.text = text
        self.screenshotURL = screenshotURL
        self.finalURL = finalURL
        self.pageTitle = pageTitle
        self.downloadURL = downloadURL
        self.downloadFilename = downloadFilename
        self.screenshotWarning = screenshotWarning
        self.sensitive = sensitive
    }

    private enum CodingKeys: String, CodingKey {
        case id
        case name
        case argsPreview
        case status
        case display
        case text
        case screenshotURL
        case finalURL
        case pageTitle
        case downloadURL
        case downloadFilename
        case screenshotWarning
        case sensitive
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.id = try container.decode(String.self, forKey: .id)
        self.name = try container.decode(String.self, forKey: .name)
        self.argsPreview = try container.decodeIfPresent(String.self, forKey: .argsPreview) ?? ""
        self.status = try container.decode(Status.self, forKey: .status)
        self.display = try container.decodeIfPresent(String.self, forKey: .display) ?? ""
        self.text = try container.decodeIfPresent(String.self, forKey: .text) ?? ""
        self.screenshotURL = try container.decodeIfPresent(URL.self, forKey: .screenshotURL)
        self.finalURL = try container.decodeIfPresent(URL.self, forKey: .finalURL)
        self.pageTitle = try container.decodeIfPresent(String.self, forKey: .pageTitle)
        self.downloadURL = try container.decodeIfPresent(URL.self, forKey: .downloadURL)
        self.downloadFilename = try container.decodeIfPresent(String.self, forKey: .downloadFilename)
        self.screenshotWarning = try container.decodeIfPresent(String.self, forKey: .screenshotWarning)
        self.sensitive = try container.decodeIfPresent(Bool.self, forKey: .sensitive) ?? false
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(id, forKey: .id)
        try container.encode(name, forKey: .name)
        try container.encode(argsPreview, forKey: .argsPreview)
        try container.encode(status, forKey: .status)
        try container.encode(display, forKey: .display)
        try container.encode(text, forKey: .text)
        try container.encodeIfPresent(screenshotURL, forKey: .screenshotURL)
        try container.encodeIfPresent(finalURL, forKey: .finalURL)
        try container.encodeIfPresent(pageTitle, forKey: .pageTitle)
        try container.encodeIfPresent(downloadURL, forKey: .downloadURL)
        try container.encodeIfPresent(downloadFilename, forKey: .downloadFilename)
        try container.encodeIfPresent(screenshotWarning, forKey: .screenshotWarning)
        if sensitive {
            try container.encode(true, forKey: .sensitive)
        }
    }

    public nonisolated var isBrowserTool: Bool {
        name.hasPrefix("chrome_native_")
    }

    public nonisolated var isComputerTool: Bool {
        name.hasPrefix("computer_")
    }

    public nonisolated var containsSensitiveData: Bool {
        if sensitive { return true }
        return Self.containsSensitiveData(
            in: [
                argsPreview,
                display,
                text,
                screenshotURL?.absoluteString,
                finalURL?.absoluteString,
                downloadURL?.absoluteString,
                pageTitle,
                downloadFilename,
                screenshotWarning,
            ]
                .compactMap { $0 }
                .joined(separator: "\n")
        )
    }

    public nonisolated var redactedArgsPreview: String {
        Self.redactSensitiveContent(argsPreview)
    }

    public nonisolated var redactedDisplay: String {
        Self.redactSensitiveContent(display)
    }

    public nonisolated var redactedText: String {
        Self.redactSensitiveContent(text)
    }

    public nonisolated var redactedScreenshotWarning: String {
        Self.redactSensitiveContent(screenshotWarning ?? "")
    }

    public nonisolated static func containsSensitiveData(in text: String) -> Bool {
        let patterns = [
            #"(?i)client[_\s-]?secret"#,
            #"(?i)api[_\s-]?key"#,
            #"(?i)access[_\s-]?token"#,
            #"(?i)refresh[_\s-]?token"#,
            #"(?i)id[_\s-]?token"#,
            #"(?i)"?(?:token|secret|cookie|session(?:[_\s-]?id)?|auth)"?\s*[:=]"#,
            #"(?i)authorization"#,
            #"(?i)password"#,
            #"(?i)private[_\s-]?key"#,
            #"(?i)credential"#,
            #"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{8,}"#,
            #"sk-[A-Za-z0-9_-]{16,}"#,
            #"GOCSPX-[A-Za-z0-9_-]+"#,
            #"gh[pousr]_[A-Za-z0-9_]{20,}"#,
            #"github_pat_[A-Za-z0-9_]{20,}"#,
            #"-----BEGIN [A-Z ]*PRIVATE KEY-----"#,
        ]
        return patterns.contains { pattern in
            text.range(of: pattern, options: .regularExpression) != nil
        }
    }

    public nonisolated static func redactSensitiveContent(_ text: String) -> String {
        var redacted = text
        let replacements: [(String, String)] = [
            (#"(?is)-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----"#, "[敏感密钥已隐藏]"),
            (#"(?i)("?(?:client[_\s-]?secret|api[_\s-]?key|access[_\s-]?token|refresh[_\s-]?token|id[_\s-]?token|token|secret|cookie|session(?:[_\s-]?id)?|auth|authorization|password|private[_\s-]?key|credential)"?\s*(?::|=|\bis\b)\s*"?)((?:Bearer\s+)?[^"\s,}]+)("?)"#, "$1[已隐藏]$3"),
            (#"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{8,}"#, "Bearer [已隐藏]"),
            (#"sk-[A-Za-z0-9_-]{16,}"#, "sk-[已隐藏]"),
            (#"GOCSPX-[A-Za-z0-9_-]+"#, "GOCSPX-[已隐藏]"),
            (#"gh[pousr]_[A-Za-z0-9_]{20,}"#, "gh[已隐藏]"),
            (#"github_pat_[A-Za-z0-9_]{20,}"#, "github_pat_[已隐藏]"),
        ]
        for (pattern, replacement) in replacements {
            redacted = redacted.replacingOccurrences(
                of: pattern,
                with: replacement,
                options: .regularExpression
            )
        }
        return redacted
    }
}

public struct HostAgentPermissionRequest: Identifiable, Codable, Equatable {
    public let allowConversation: Bool
    public let supportsIntervention: Bool?
    public var allowsIntervention: Bool { deviceBridge != true && supportsIntervention == true }
    public let id: String
    public let toolName: String
    public let argsPreview: String
    public let requiresHostReview: Bool?
    public var canApprove: Bool {
        if requiresHostReview != true && (hostId == nil || deviceBridge == true) { return true }
        return !argsPreview.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
    public let match: String
    public let reason: String
    public let message: String
    public let nonce: String?
    public let hostId: String?
    public let clientId: String?
    public let sessionId: String?
    public let canonicalRunID: String?
    public let expiresAt: Int64?
    public let protocolVersion: Int?
    public let originKind: String?
    public let deviceBridge: Bool?
    public let taskID: String?
    public let permissionInstructions: [AgentPermissionInstruction]?
    public let suggestedPrefix: String?

    public init(
        id: String,
        allowConversation: Bool,
        supportsIntervention: Bool? = nil,
        toolName: String,
        argsPreview: String = "",
        match: String = "*",
        reason: String = "",
        message: String = "",
        nonce: String? = nil,
        hostId: String? = nil,
        clientId: String? = nil,
        sessionId: String? = nil,
        canonicalRunID: String? = nil,
        expiresAt: Int64? = nil,
        protocolVersion: Int? = nil,
        deviceBridge: Bool = false,
        requiresHostReview: Bool = false,
        originKind: String? = nil,
        taskID: String? = nil,
        permissionInstructions: [AgentPermissionInstruction] = [],
        suggestedPrefix: String? = nil
    ) {
        self.id = id
        self.allowConversation = allowConversation
        self.supportsIntervention = supportsIntervention
        self.toolName = toolName
        self.argsPreview = argsPreview
        self.match = match
        self.reason = reason
        self.message = message
        self.nonce = nonce
        self.hostId = hostId
        self.clientId = clientId
        self.sessionId = sessionId
        self.canonicalRunID = canonicalRunID
        self.expiresAt = expiresAt
        self.protocolVersion = protocolVersion
        self.deviceBridge = deviceBridge
        self.requiresHostReview = requiresHostReview
        self.originKind = originKind
        self.taskID = taskID
        self.permissionInstructions = permissionInstructions
        self.suggestedPrefix = suggestedPrefix
    }
}

public enum HostAgentPermissionDecision: Equatable, Sendable {
    case deny
    case allowOnce
    case allowConversation
    case allowAlways
    case returnToComposer
    case provideInstruction(String)

    public var isAllowed: Bool {
        switch self {
        case .allowOnce, .allowConversation, .allowAlways: true
        case .deny, .returnToComposer, .provideInstruction: false
        }
    }
    public var resolutionPayload: [String: Any] {
        switch self {
        case .provideInstruction(let instruction):
            return ["type": "intervention", "intervention": ["type": "provide_instruction", "instruction": instruction]]
        case .returnToComposer:
            return ["type": "intervention", "intervention": ["type": "return_to_composer"]]
        case .deny, .allowOnce, .allowConversation, .allowAlways:
            return ["type": "authorization", "decision": wireValue]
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
        guard bytes <= 16_384 else { return nil }
        return .provideInstruction(instruction)
    }
    public var wireValue: String {
        switch self {
        case .deny: "deny"
        case .allowOnce: "allow_once"
        case .allowConversation: "allow_conversation"
        case .allowAlways: "allow_always"
        case .returnToComposer: "return_to_composer"
        case .provideInstruction: "provide_instruction"
        }
    }
}

public struct HostDeviceToolRequest: Identifiable, Sendable, Equatable {
    public let id: String
    public let nonce: String
    public let hostId: String
    public let clientId: String
    public let sessionId: String
    public let toolName: String
    /// Informational only. Core resolves the trusted capability from toolName.
    public let capability: AgentCoreCapability?
    public let policyDigest: String?
    public let manifestDigest: String?
    public let manifestValidUntilMs: Int64?
    public let arguments: AgentCoreJSONValue
    public let argsPreview: String
    public let expiresAt: Int64
    public let protocolVersion: Int

    public init(
        id: String,
        nonce: String,
        hostId: String,
        clientId: String,
        sessionId: String,
        toolName: String,
        capability: AgentCoreCapability? = nil,
        policyDigest: String? = nil,
        manifestDigest: String? = nil,
        manifestValidUntilMs: Int64? = nil,
        arguments: AgentCoreJSONValue,
        argsPreview: String,
        expiresAt: Int64,
        protocolVersion: Int
    ) {
        self.id = id
        self.nonce = nonce
        self.hostId = hostId
        self.clientId = clientId
        self.sessionId = sessionId
        self.toolName = toolName
        self.capability = capability
        self.policyDigest = policyDigest
        self.manifestDigest = manifestDigest
        self.manifestValidUntilMs = manifestValidUntilMs
        self.arguments = arguments
        self.argsPreview = argsPreview
        self.expiresAt = expiresAt
        self.protocolVersion = protocolVersion
    }
}

public enum WebAgentStreamEvent {
    case coreTurnTerminal(AgentCoreTurnTerminalEnvelope, trace: AgentTraceEvent?)
    case coreTaskUpdated(AgentCoreTaskEventEnvelope)
    case coreSkillRuntimeUpdated(AgentCoreSkillRuntimeUpdateEnvelope)
    case coreCapabilitiesActivated(AgentCoreCapabilityActivationEnvelope)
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
    case v2ReasoningDelta(String)
    case v2ToolStarted(callID: String, name: String)
    case v2ToolFinished(callID: String, name: String, isError: Bool, summary: String)
    case v2Compacted(summary: String)
    case v2UiSurface(AgentCoreJSONValue)
    case v2PermissionRequested(requestID: String, tool: String, reason: String, allowSessionGrant: Bool, preview: String, target: String, suggestedPrefix: String? = nil)
    case v2UserQuestion(requestID: String, question: String, options: [String])
    case v2TurnCompleted(sessionID: String, finalText: String)
    case error(String)
}

public struct HostAgentContextUsageProjection: Codable, Sendable, Equatable {
    public let protocolVersion: Int
    public let sessionID: String
    public let sourceHostID: String
    public let usedTokens: Int
    public let contextWindowTokens: Int
    public let promptTokenLimit: Int
    public let reservedOutputTokens: Int
    public let messageTokens: Int?
    public let toolSchemaTokens: Int?
    public let componentTokens: Int?
    public let toolResultTokens: Int?
    public let conversationTokens: Int?
    public let messageCount: Int?
    public let toolCount: Int?
    public let breakdownStatus: String?
    public let usagePercent: Double

    private enum CodingKeys: String, CodingKey {
        case protocolVersion = "protocol_version"
        case sessionID = "session_id"
        case sourceHostID = "source_host_id"
        case usedTokens = "used_tokens"
        case contextWindowTokens = "context_window_tokens"
        case promptTokenLimit = "prompt_token_limit"
        case reservedOutputTokens = "reserved_output_tokens"
        case messageTokens = "message_tokens"
        case toolSchemaTokens = "tool_schema_tokens"
        case componentTokens = "component_tokens"
        case toolResultTokens = "tool_result_tokens"
        case conversationTokens = "conversation_tokens"
        case messageCount = "message_count"
        case toolCount = "tool_count"
        case breakdownStatus = "breakdown_status"
        case usagePercent = "usage_percent"
    }
}

public extension HostAgentToolEvent {
    nonisolated static let conversationMetaKey = "hostToolEventsJSON"

    nonisolated static func encodeForConversationMeta(_ events: [HostAgentToolEvent]) -> String? {
        let safeEvents = events.map { $0.redactedForConversationMeta() }
        guard !events.isEmpty,
              let data = try? JSONEncoder().encode(safeEvents) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    nonisolated static func decodeFromConversationMeta(_ meta: [String: String]?) -> [HostAgentToolEvent] {
        guard let raw = meta?[conversationMetaKey],
              let data = raw.data(using: .utf8),
              let events = try? JSONDecoder().decode([HostAgentToolEvent].self, from: data) else {
            return []
        }
        return events
    }

    nonisolated private func redactedForConversationMeta() -> HostAgentToolEvent {
        let sensitive = containsSensitiveData
        return HostAgentToolEvent(
            id: id,
            name: name,
            argsPreview: sensitive ? "" : Self.redactSensitiveContent(argsPreview),
            status: status,
            display: Self.redactSensitiveContent(display),
            text: sensitive ? "" : Self.redactSensitiveContent(text),
            screenshotURL: sensitive ? nil : screenshotURL,
            finalURL: sensitive ? nil : finalURL,
            pageTitle: sensitive ? nil : pageTitle.map(Self.redactSensitiveContent),
            downloadURL: sensitive ? nil : downloadURL,
            downloadFilename: sensitive ? nil : downloadFilename.map(Self.redactSensitiveContent),
            screenshotWarning: screenshotWarning.map(Self.redactSensitiveContent),
            sensitive: sensitive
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
        let decoder = JSONDecoder()
        let envelope = try decoder.decode(Envelope.self, from: JSONSerialization.data(withJSONObject: frame))
        guard let owner = envelope.conversationId ?? envelope.conversation_id, owner == conversationID,
              envelope.conversation_id.map({ $0 == owner }) != false, envelope.cursor >= cursorFloor,
              let object = frame["taskProjection"] as? [String: Any] else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        if let items = try AppleHostTaskListItem.decode(object, conversationID: owner) {
            return Self(conversationId: owner, cursor: envelope.cursor, projection: nil, items: items)
        }
        let projection = try decoder.decode(AgentCoreTaskProjection.self, from: JSONSerialization.data(withJSONObject: object))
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
        public var token: String
        public var model: String
        public var pinnedCertificateSHA256: String?
        public var expectedHostId: String?
        public var clientId: String

        public init(baseURL: URL, token: String, model: String = "", pinnedCertificateSHA256: String? = nil, expectedHostId: String? = nil, clientId: String? = nil) {
            self.baseURL = baseURL
            self.token = token
            self.model = model
            self.pinnedCertificateSHA256 = Self.normalizedFingerprint(pinnedCertificateSHA256)
            let normalizedHostId = expectedHostId?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            self.expectedHostId = normalizedHostId.isEmpty ? nil : normalizedHostId
            self.clientId = clientId?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
                ? clientId!.trimmingCharacters(in: .whitespacesAndNewlines)
                : Self.persistentClientId()
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: self.expectedHostId, certificatePin: self.pinnedCertificateSHA256)
        }

        public static func normalizedFingerprint(_ value: String?) -> String? {
            let normalized = (value ?? "")
                .filter { $0.isHexDigit }
                .uppercased()
            return normalized.count == 64 ? normalized : nil
        }

        private static func persistentClientId() -> String {
            let key = "nola.mobile.webHostClientId"
            if let existing = UserDefaults.standard.string(forKey: key), !existing.isEmpty {
                return existing
            }
            let generated = UUID().uuidString.lowercased()
            UserDefaults.standard.set(generated, forKey: key)
            return generated
        }

        public static var currentClientId: String { persistentClientId() }
    }

    public struct LoginResponse: Decodable {
        public let token: String
        public let token_type: String?
        public let expires_in: Int?
        public let local_user_id: String?
        public let display_name: String?
        public let email: String?
    }

    public struct HostUploadedSkill: Decodable, Equatable {
        public let name: String
        public let content: String
        public let description: String?
        public let enabled: Bool?
        public let packageReference: String?

        private enum CodingKeys: String, CodingKey {
            case name
            case content
            case text
            case description
            case enabled
            case instructionsRef = "instructions_ref"
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            let name = decodeString(container, .name)?.trimmingCharacters(in: .whitespacesAndNewlines)
            self.name = name?.isEmpty == false ? name! : "Host Skill"
            self.content = decodeFirstNonBlankString(container, .content, .text) ?? ""
            self.description = decodeString(container, .description)
            self.enabled = decodeBoolish(container, .enabled)
            let reference = decodeString(container, .instructionsRef)
            self.packageReference = IOSGitHubSkillPackages.sourceURL(reference: reference) == nil ? nil : reference
        }
    }

    public struct HostUploadedDocument: Decodable, Equatable {
        public let name: String
        public let content: String
        public let description: String?
        public let kind: String?
        public let enabled: Bool?

        private enum CodingKeys: String, CodingKey {
            case name
            case content
            case text
            case description
            case kind
            case enabled
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            let name = decodeString(container, .name)?.trimmingCharacters(in: .whitespacesAndNewlines)
            self.name = name?.isEmpty == false ? name! : "Host Document"
            self.content = decodeFirstNonBlankString(container, .content, .text) ?? ""
            self.description = decodeString(container, .description)
            self.kind = decodeString(container, .kind)
            self.enabled = decodeBoolish(container, .enabled)
        }
    }

    public struct HostMCPServer: Decodable, Equatable {
        private struct CatalogEntry: Decodable, Equatable {}

        public let name: String
        public let serverID: String
        public let endpoint: String
        public let description: String?
        public let enabled: Bool?
        public let availability: String?
        public let protocolVersion: String?
        public let tools: [String]
        public let resources: [String]
        public let resourceTemplates: [String]
        public let prompts: [String]

        private enum CodingKeys: String, CodingKey {
            case name
            case displayName = "display_name"
            case serverID = "server_id"
            case endpoint
            case url
            case description
            case enabled
            case availability
            case protocolVersion = "protocol_version"
            case tools
            case resources
            case resourceTemplates = "resource_templates"
            case prompts
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            let name = decodeFirstNonBlankString(container, .displayName, .name, .serverID)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            self.name = name?.isEmpty == false ? name! : "MCP Server"
            self.serverID = decodeString(container, .serverID) ?? self.name
            self.endpoint = decodeFirstNonBlankString(container, .endpoint, .url) ?? ""
            self.description = decodeString(container, .description)
            self.enabled = decodeBoolish(container, .enabled)
            self.availability = decodeString(container, .availability)
            self.protocolVersion = decodeString(container, .protocolVersion)
            self.tools = (try? container.decode([String: CatalogEntry].self, forKey: .tools))
                .map { $0.keys.sorted() } ?? []
            self.resources = (try? container.decode([String: CatalogEntry].self, forKey: .resources))
                .map { $0.keys.sorted() } ?? []
            self.resourceTemplates = (try? container.decode([String: CatalogEntry].self, forKey: .resourceTemplates))
                .map { $0.keys.sorted() } ?? []
            self.prompts = (try? container.decode([String: CatalogEntry].self, forKey: .prompts))
                .map { $0.keys.sorted() } ?? []
        }
    }

    public struct HostComputerUseStatus: Decodable, Equatable {
        public struct Host: Decodable, Equatable {
            public let host_id: String
            public let capabilities: [String]?
            public let last_seen_age_sec: Double?
        }

        public let feature_enabled: Bool?
        public let token_configured: Bool?
        public let connected: Bool?
        public let hosts: [Host]?
        public let tools: [String]?

        private enum CodingKeys: String, CodingKey {
            case feature_enabled
            case token_configured
            case connected
            case hosts
            case tools
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            self.feature_enabled = decodeBoolish(container, .feature_enabled)
            self.token_configured = decodeBoolish(container, .token_configured)
            self.connected = decodeBoolish(container, .connected)
            self.hosts = decodeLossyArray(Host.self, from: container, forKey: .hosts)
            self.tools = decodeLossyStringArray(container, .tools)
        }
    }

    public struct HostNativeBrowserStatus: Decodable, Equatable {
        public struct Host: Decodable, Equatable {
            public let host_id: String
            public let capabilities: [String]?
            public let last_seen_age_sec: Double?
        }

        public let token_configured: Bool?
        public let connected: Bool?
        public let structured_search: Bool?
        public let hosts: [Host]?
        public let tools: [String]?
        public let pending_commands: Int?
        public let in_flight_commands: Int?

        private enum CodingKeys: String, CodingKey {
            case token_configured
            case connected
            case structured_search
            case hosts
            case tools
            case pending_commands
            case in_flight_commands
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            self.token_configured = decodeBoolish(container, .token_configured)
            self.connected = decodeBoolish(container, .connected)
            self.structured_search = decodeBoolish(container, .structured_search)
            self.hosts = decodeLossyArray(Host.self, from: container, forKey: .hosts)
            self.tools = decodeLossyStringArray(container, .tools)
            self.pending_commands = try? container.decodeIfPresent(Int.self, forKey: .pending_commands)
            self.in_flight_commands = try? container.decodeIfPresent(Int.self, forKey: .in_flight_commands)
        }
    }

    public struct HostAgentSettings: Decodable, Equatable {
        public struct Messaging: Decodable, Equatable {
            public struct Worker: Decodable, Equatable {
                public let enabled: Bool

                public init(enabled: Bool) {
                    self.enabled = enabled
                }

                private enum CodingKeys: String, CodingKey { case enabled }

                public init(from decoder: Decoder) throws {
                    let container = try decoder.container(keyedBy: CodingKeys.self)
                    self.enabled = decodeBoolish(container, .enabled) ?? false
                }
            }

            public struct Channel: Decodable, Equatable, Identifiable {
                public var id: String { connection_id }
                public let connection_id: String
                public let kind: String
                public let display_name: String?
                public let account_id: String?
                public let enabled: Bool
                public let state: String
                public let last_received_at: String?

                private enum CodingKeys: String, CodingKey {
                    case connection_id, kind, display_name, account_id, enabled, state, last_received_at
                }

                public init(from decoder: Decoder) throws {
                    let container = try decoder.container(keyedBy: CodingKeys.self)
                    self.connection_id = try container.decode(String.self, forKey: .connection_id)
                    self.kind = try container.decode(String.self, forKey: .kind)
                    self.display_name = try? container.decodeIfPresent(String.self, forKey: .display_name)
                    self.account_id = try? container.decodeIfPresent(String.self, forKey: .account_id)
                    self.enabled = decodeBoolish(container, .enabled) ?? false
                    self.state = (try? container.decodeIfPresent(String.self, forKey: .state)) ?? "awaiting_verification"
                    self.last_received_at = try? container.decodeIfPresent(String.self, forKey: .last_received_at)
                }
            }

            public let worker: Worker
            public let channels: [Channel]
            public let error: String?
            public let management_path: String?

            private enum CodingKeys: String, CodingKey {
                case worker, channels, error, management_path
            }

            public init(from decoder: Decoder) throws {
                let container = try decoder.container(keyedBy: CodingKeys.self)
                self.worker = (try? container.decodeIfPresent(Worker.self, forKey: .worker))
                    ?? Worker(enabled: false)
                self.channels = decodeLossyArray(Channel.self, from: container, forKey: .channels)
                self.error = try? container.decodeIfPresent(String.self, forKey: .error)
                self.management_path = try? container.decodeIfPresent(String.self, forKey: .management_path)
            }
        }

        public struct ExecutionBackend: Decodable, Equatable, Identifiable {
            public enum AvailabilityState: Equatable {
                case available
                case notInstalled
                case signInRequired
                case incompatible
                case unreachable
                case unavailable
            }

            public struct Capabilities: Decodable, Equatable {
                public let streams_text: Bool
                public let streams_reasoning: Bool
                public let streams_tools: Bool
                public let supports_resume: Bool
                public let supports_cancel: Bool
                public let supports_permission_bridge: Bool

                private enum CodingKeys: String, CodingKey {
                    case streams_text, streams_reasoning, streams_tools, supports_resume, supports_cancel, supports_permission_bridge
                }

                public init(
                    streams_text: Bool = false,
                    streams_reasoning: Bool = false,
                    streams_tools: Bool = false,
                    supports_resume: Bool = false,
                    supports_cancel: Bool = false,
                    supports_permission_bridge: Bool = false
                ) {
                    self.streams_text = streams_text
                    self.streams_reasoning = streams_reasoning
                    self.streams_tools = streams_tools
                    self.supports_resume = supports_resume
                    self.supports_cancel = supports_cancel
                    self.supports_permission_bridge = supports_permission_bridge
                }

                public init(from decoder: Decoder) throws {
                    let c = try decoder.container(keyedBy: CodingKeys.self)
                    self.streams_text = (try? c.decodeIfPresent(Bool.self, forKey: .streams_text)) ?? false
                    self.streams_reasoning = (try? c.decodeIfPresent(Bool.self, forKey: .streams_reasoning)) ?? false
                    self.streams_tools = (try? c.decodeIfPresent(Bool.self, forKey: .streams_tools)) ?? false
                    self.supports_resume = (try? c.decodeIfPresent(Bool.self, forKey: .supports_resume)) ?? false
                    self.supports_cancel = (try? c.decodeIfPresent(Bool.self, forKey: .supports_cancel)) ?? false
                    self.supports_permission_bridge = (try? c.decodeIfPresent(Bool.self, forKey: .supports_permission_bridge)) ?? false
                }
            }

            public struct UsageQuota: Decodable, Equatable {
                public let available: Bool
                public let source: String?
                public let planType: String?
                public let allowed: Bool?
                public let limitReached: Bool?
                public let usedPercent: Int?
                public let remainingPercent: Int?
                public let windowSeconds: Int?
                public let resetAfterSeconds: Int?
                public let hasCredits: Bool?
                public let unlimited: Bool?
                public let creditsBalance: String?
                public let summary: String?
                public let error: String?

                private enum CodingKeys: String, CodingKey {
                    case available, source, allowed, unlimited, summary, error
                    case planType = "plan_type"
                    case limitReached = "limit_reached"
                    case usedPercent = "used_percent"
                    case remainingPercent = "remaining_percent"
                    case windowSeconds = "window_seconds"
                    case resetAfterSeconds = "reset_after_seconds"
                    case hasCredits = "has_credits"
                    case creditsBalance = "credits_balance"
                }

                public init(from decoder: Decoder) throws {
                    let c = try decoder.container(keyedBy: CodingKeys.self)
                    self.available = (try? c.decodeIfPresent(Bool.self, forKey: .available)) ?? false
                    self.source = try? c.decodeIfPresent(String.self, forKey: .source)
                    self.planType = try? c.decodeIfPresent(String.self, forKey: .planType)
                    self.allowed = try? c.decodeIfPresent(Bool.self, forKey: .allowed)
                    self.limitReached = try? c.decodeIfPresent(Bool.self, forKey: .limitReached)
                    self.usedPercent = try? c.decodeIfPresent(Int.self, forKey: .usedPercent)
                    self.remainingPercent = try? c.decodeIfPresent(Int.self, forKey: .remainingPercent)
                    self.windowSeconds = try? c.decodeIfPresent(Int.self, forKey: .windowSeconds)
                    self.resetAfterSeconds = try? c.decodeIfPresent(Int.self, forKey: .resetAfterSeconds)
                    self.hasCredits = try? c.decodeIfPresent(Bool.self, forKey: .hasCredits)
                    self.unlimited = try? c.decodeIfPresent(Bool.self, forKey: .unlimited)
                    self.creditsBalance = try? c.decodeIfPresent(String.self, forKey: .creditsBalance)
                    self.summary = try? c.decodeIfPresent(String.self, forKey: .summary)
                    self.error = try? c.decodeIfPresent(String.self, forKey: .error)
                }
            }

            public struct Model: Decodable, Equatable, Identifiable {
                public let id: String
                public let display_name: String
                public let provider_id: String?
                public let reasoning_efforts: [String]?
                public let default_reasoning_effort: String?
                public let context_window: Int?

                private enum CodingKeys: String, CodingKey {
                    case id, display_name, provider_id, reasoning_efforts, default_reasoning_effort, context_window
                }

                public init(from decoder: Decoder) throws {
                    let c = try decoder.container(keyedBy: CodingKeys.self)
                    let id = try c.decode(String.self, forKey: .id)
                    self.id = id
                    self.display_name = (try? c.decodeIfPresent(String.self, forKey: .display_name)) ?? id
                    self.provider_id = try? c.decodeIfPresent(String.self, forKey: .provider_id)
                    self.reasoning_efforts = try? c.decodeIfPresent([String].self, forKey: .reasoning_efforts)
                    self.default_reasoning_effort = try? c.decodeIfPresent(String.self, forKey: .default_reasoning_effort)
                    self.context_window = try? c.decodeIfPresent(Int.self, forKey: .context_window)
                }
            }

            public var models: [Model]? = nil
            public let id: String
            public let display_name: String
            public let availability: String
            public let available: Bool?
            public let executable_path: String?
            public let version: String?
            public let diagnostic: String?
            public let installCommands: [String]?
            public let default_model_id: String?
            public let default_reasoning_effort: String?
            public let capabilities: Capabilities
            public let usageQuota: UsageQuota?

            private enum CodingKeys: String, CodingKey {
                case models, id, display_name, availability, available, executable_path, version, diagnostic
                case installCommands = "install_commands"
                case default_model_id, default_reasoning_effort, capabilities
                case usageQuota = "usage_quota"
            }

            public init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                let id = try c.decode(String.self, forKey: .id)
                self.id = id
                self.display_name = (try? c.decodeIfPresent(String.self, forKey: .display_name)) ?? id
                let available = try? c.decodeIfPresent(Bool.self, forKey: .available)
                self.available = available
                self.availability = (try? c.decodeIfPresent(String.self, forKey: .availability))
                    ?? (available == true ? "available" : "unavailable")
                self.executable_path = try? c.decodeIfPresent(String.self, forKey: .executable_path)
                self.version = try? c.decodeIfPresent(String.self, forKey: .version)
                self.diagnostic = try? c.decodeIfPresent(String.self, forKey: .diagnostic)
                self.installCommands = try? c.decodeIfPresent([String].self, forKey: .installCommands)
                self.models = try? c.decodeIfPresent([Model].self, forKey: .models)
                self.default_model_id = try? c.decodeIfPresent(String.self, forKey: .default_model_id)
                self.default_reasoning_effort = try? c.decodeIfPresent(String.self, forKey: .default_reasoning_effort)
                self.capabilities = (try? c.decodeIfPresent(Capabilities.self, forKey: .capabilities)) ?? Capabilities()
                self.usageQuota = try? c.decodeIfPresent(UsageQuota.self, forKey: .usageQuota)
            }

            public var availabilityState: AvailabilityState {
                switch availability {
                case "available": return .available
                case "not_installed": return .notInstalled
                case "unauthenticated": return .signInRequired
                case "incompatible": return .incompatible
                case "unreachable": return .unreachable
                default: return available == true ? .available : .unavailable
                }
            }
        }

        public struct HostIdentity: Decodable, Equatable {
            public let id: String
            public let name: String?
            public let display_name: String?
            public let permission_protocol_version: Int

            public var effectiveDisplayName: String? {
                if let display = display_name?.trimmingCharacters(in: .whitespacesAndNewlines), !display.isEmpty {
                    return display
                }
                if let name = name?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
                    return name
                }
                return nil
            }

            private enum CodingKeys: String, CodingKey { case id, name, display_name, permission_protocol_version }

            public init(from decoder: Decoder) throws {
                let values = try decoder.container(keyedBy: CodingKeys.self)
                id = try values.decode(String.self, forKey: .id)
                name = try? values.decodeIfPresent(String.self, forKey: .name)
                display_name = try? values.decodeIfPresent(String.self, forKey: .display_name)
                permission_protocol_version = try values.decode(Int.self, forKey: .permission_protocol_version)
                guard permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion else {
                    throw DecodingError.dataCorruptedError(forKey: .permission_protocol_version, in: values, debugDescription: "Unsupported host permission protocol version")
                }
            }
        }

        public struct HostModelProfile: Decodable, Equatable, Identifiable {
            public let id: String
            public let displayName: String
            public let modelName: String
            public let provider: String?
            public let enabled: Bool

            private enum CodingKeys: String, CodingKey {
                case id
                case profile_id
                case display_name
                case displayName
                case model_name
                case modelName
                case modelId
                case provider
                case enabled
            }

            public init(from decoder: Decoder) throws {
                let container = try decoder.container(keyedBy: CodingKeys.self)
                let resolvedModel = decodeFirstNonBlankString(container, .model_name, .modelName, .modelId)
                let resolvedID = decodeFirstNonBlankString(container, .id, .profile_id) ?? resolvedModel ?? UUID().uuidString
                let resolvedDisplay = decodeFirstNonBlankString(container, .display_name, .displayName) ?? resolvedModel ?? resolvedID
                self.id = resolvedID
                self.modelName = resolvedModel ?? resolvedDisplay
                self.displayName = resolvedDisplay
                self.provider = decodeFirstNonBlankString(container, .provider)
                self.enabled = decodeBoolish(container, .enabled) ?? true
            }
        }

        public struct DefaultChatModelResolution: Decodable, Equatable {
            public let kind: String?
            public let profile_id: String?
            public let model_id: String?
            public let connection_id: String?

            private enum CodingKeys: String, CodingKey {
                case kind, profile_id, model_id, connection_id
            }

            public init(from decoder: Decoder) throws {
                let container = try decoder.container(keyedBy: CodingKeys.self)
                self.kind = decodeFirstNonBlankString(container, .kind)
                self.profile_id = decodeFirstNonBlankString(container, .profile_id)
                self.model_id = decodeFirstNonBlankString(container, .model_id)
                self.connection_id = decodeFirstNonBlankString(container, .connection_id)
            }
        }

        public let uploaded_skills: [HostUploadedSkill]
        public let uploaded_documents: [HostUploadedDocument]
        public let mcp_servers: [HostMCPServer]
        public let enable_local_dev_tools: Bool?
        public let computer_use: HostComputerUseStatus?
        public let native_browser: HostNativeBrowserStatus?
        public let host_identity: HostIdentity?
        public let execution_backends: [ExecutionBackend]
        public let execution_backend: String?
        public let messaging: Messaging?
        public let model_profiles: [HostModelProfile]
        public let default_chat_model_resolution: DefaultChatModelResolution?
        public let workspace_root: String?
        public let default_workspace_dir: String?
        public let shared_root_dirs: [String]
        public let is_scratch_workspace: Bool?
        public let recent_workspaces: [String]

        public var effectiveWorkspaceRoot: String? {
            if let root = workspace_root?.trimmingCharacters(in: .whitespacesAndNewlines), !root.isEmpty {
                return root
            }
            if let def = default_workspace_dir?.trimmingCharacters(in: .whitespacesAndNewlines), !def.isEmpty {
                return def
            }
            return nil
        }

        public var defaultModelProfileID: String? {
            default_chat_model_resolution?.profile_id
        }

        public var defaultModelID: String? {
            default_chat_model_resolution?.model_id
        }

        public func isDefaultModel(_ profile: HostModelProfile) -> Bool {
            if let defaultPID = defaultModelProfileID, !defaultPID.isEmpty, profile.id == defaultPID {
                return true
            }
            if let defaultMID = defaultModelID, !defaultMID.isEmpty, profile.modelName == defaultMID {
                return true
            }
            return false
        }

        private enum CodingKeys: String, CodingKey {
            case uploaded_skills
            case uploaded_documents
            case mcp_servers
            case enable_local_dev_tools
            case computer_use
            case native_browser
            case host_identity
            case execution_backends
            case execution_backend
            case messaging
            case model_profiles
            case default_chat_model_resolution
            case workspace_root
            case workspaceRoot
            case default_workspace_dir
            case shared_root_dirs
            case is_scratch_workspace
            case recent_workspaces
        }

        public init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            self.uploaded_skills = decodeLossyArray(
                HostUploadedSkill.self,
                from: container,
                forKey: .uploaded_skills
            )
            self.uploaded_documents = decodeLossyArray(
                HostUploadedDocument.self,
                from: container,
                forKey: .uploaded_documents
            )
            self.mcp_servers = decodeLossyArray(
                HostMCPServer.self,
                from: container,
                forKey: .mcp_servers
            )
            self.enable_local_dev_tools = decodeBoolish(container, .enable_local_dev_tools)
            self.computer_use = try? container.decodeIfPresent(HostComputerUseStatus.self, forKey: .computer_use)
            self.native_browser = try? container.decodeIfPresent(HostNativeBrowserStatus.self, forKey: .native_browser)
            self.host_identity = try container.decodeIfPresent(HostIdentity.self, forKey: .host_identity)
            self.execution_backends = decodeLossyArray(
                ExecutionBackend.self,
                from: container,
                forKey: .execution_backends
            )
            self.execution_backend = try? container.decodeIfPresent(String.self, forKey: .execution_backend)
            self.messaging = try? container.decodeIfPresent(Messaging.self, forKey: .messaging)
            self.model_profiles = decodeLossyArray(
                HostModelProfile.self,
                from: container,
                forKey: .model_profiles
            )
            self.default_chat_model_resolution = try? container.decodeIfPresent(
                DefaultChatModelResolution.self,
                forKey: .default_chat_model_resolution
            )
            self.workspace_root = decodeFirstNonBlankString(container, .workspace_root, .workspaceRoot)
            self.default_workspace_dir = decodeFirstNonBlankString(container, .default_workspace_dir)
            self.shared_root_dirs = decodeLossyStringArray(container, .shared_root_dirs) ?? []
            self.is_scratch_workspace = decodeBoolish(container, .is_scratch_workspace)
            self.recent_workspaces = decodeLossyStringArray(container, .recent_workspaces) ?? []
        }
    }

    private let config: Config
    private let streamLoader: WebAgentStreamLoader?

    public init(config: Config) {
        self.config = config
        self.streamLoader = nil
        NolaTailcatTransport.register(baseURL: config.baseURL, token: config.token, hostID: config.expectedHostId, certificatePin: config.pinnedCertificateSHA256)
    }

    init(config: Config, streamLoader: @escaping WebAgentStreamLoader) {
        self.config = config
        self.streamLoader = streamLoader
    }

    public static func login(baseURL: URL, email: String, password: String, pinnedCertificateSHA256: String? = nil) async throws -> LoginResponse {
        let secureTransport = baseURL.scheme?.lowercased() == "https"
            || baseURL.host.map(isLoopbackHost) == true
        guard secureTransport else {
            throw NolaError.llm(.invalidResponse(reason: "Password login requires HTTPS outside this device. Use a securely transferred access token for an HTTP LAN host."))
        }
        let url = mobileURL(baseURL: baseURL, path: "login")
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 20
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("nola-ios", forHTTPHeaderField: "X-Nola-Client")
        request.httpBody = try JSONSerialization.data(withJSONObject: [
            "email": email,
            "password": password,
        ])

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
            return try JSONDecoder().decode(LoginResponse.self, from: data)
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func validateToken(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil,
                                     expectedHostID: String? = nil) async throws {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let resolvedHostID = expectedHostID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let registeredTransient = (resolvedHostID?.isEmpty == false)
        if let resolvedHostID, !resolvedHostID.isEmpty {
            NolaTailcatTransport.registerTransient(
                origin: baseURL,
                hostID: resolvedHostID,
                token: token,
                certificatePin: pinnedCertificateSHA256
            )
        } else if let pairedHostID = ModelSelectionManager.pairedWebHostIdentity(for: baseURL) {
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: pairedHostID, certificatePin: pinnedCertificateSHA256)
        }
        let url = mobileURL(baseURL: baseURL, path: "me")
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 50
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
        } catch {
            if registeredTransient {
                NolaTailcatTransport.unregisterTransient(origin: baseURL)
            }
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    private static func hostSettingsURL(baseURL: URL, modelsOnly: Bool) -> URL {
        let url = mobileURL(baseURL: baseURL, path: "agent/settings")
        return modelsOnly ? url.appending(queryItems: [.init(name: "view", value: "models")]) : url
    }

    public static func fetchHostAgentSettings(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil,
                                              modelsOnly: Bool = false,
                                              expectedHostID: String? = nil) async throws -> HostAgentSettings {
        let resolvedHostID = expectedHostID?.trimmingCharacters(in: .whitespacesAndNewlines)
        let registeredTransient = (resolvedHostID?.isEmpty == false)
        if let resolvedHostID, !resolvedHostID.isEmpty {
            NolaTailcatTransport.registerTransient(
                origin: baseURL,
                hostID: resolvedHostID,
                token: token,
                certificatePin: pinnedCertificateSHA256
            )
        } else {
            NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL), certificatePin: pinnedCertificateSHA256)
        }
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let url = hostSettingsURL(baseURL: baseURL, modelsOnly: modelsOnly)
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 45
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
            guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid host agent settings response"))
            }
            let decoded: [String: Any]
            if object["type"] as? String == "encrypted" {
                decoded = try decryptMobileJSON(object, token: token)
            } else {
                decoded = object
            }
            let normalized = try JSONSerialization.data(withJSONObject: decoded)
            return try JSONDecoder().decode(HostAgentSettings.self, from: normalized)
        } catch {
            if registeredTransient {
                NolaTailcatTransport.unregisterTransient(origin: baseURL)
            }
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func requestWebManagementURL(
        baseURL: URL,
        token: String,
        target: String = "/settings#channels",
        pinnedCertificateSHA256: String? = nil
    ) async throws -> URL {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        NolaTailcatTransport.register(baseURL: baseURL, token: token, hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL), certificatePin: pinnedCertificateSHA256)
        let url = mobileURL(baseURL: baseURL, path: "web-handoff")
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 45
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        request.httpBody = try JSONSerialization.data(withJSONObject: encryptMobileJSON(
            ["target": target],
            token: token
        ))
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
            guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid Host browser handoff response"))
            }
            let object = root["type"] as? String == "encrypted"
                ? try decryptMobileJSON(root, token: token)
                : root
            guard let path = object["path"] as? String,
                  let managementURL = controlPlaneURL(baseURL: baseURL, path: path) else {
                throw NolaError.llm(.invalidResponse(reason: "Host browser handoff did not include a valid path"))
            }
            return managementURL
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func parseDocumentAttachment(
        baseURL: URL,
        token: String,
        filename: String,
        mimeType: String,
        base64Data: String,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> String {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let url = mobileURL(baseURL: baseURL, path: "attachments/parse")
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        // The Host emits an SSE comment heartbeat every 15 seconds. Keep a
        // wider idle allowance for transient LAN stalls without imposing a
        // total duration limit on long-running Agent turns.
        request.timeoutInterval = 120
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        let payload: [String: Any] = [
            "filename": filename,
            "mime_type": mimeType,
            "data_base64": base64Data
        ]
        request.httpBody = try JSONSerialization.data(withJSONObject: encryptMobileJSON(payload, token: token))
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
            guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid host attachment parse response"))
            }
            let decoded: [String: Any]
            if object["type"] as? String == "encrypted" {
                decoded = try decryptMobileJSON(object, token: token)
            } else {
                decoded = object
            }
            if let extracted = decoded["extracted"] as? Bool, !extracted {
                throw NolaError.llm(.invalidResponse(reason: "Host parser could not extract text from this document"))
            }
            guard let text = decoded["text"] as? String,
                  !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw NolaError.llm(.invalidResponse(reason: "Host parser returned empty text"))
            }
            return text
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func fetchWorkspaceDirectories(
        baseURL: URL,
        token: String,
        path: String? = nil,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> IOSHostWorkspaceDirectoryListing {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        var url = mobileURL(baseURL: baseURL, path: "workspace/directories")
        if let trimmed = path?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
            url = url.appending(queryItems: [URLQueryItem(name: "path", value: trimmed)])
        }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
            guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid host workspace directories response"))
            }
            let decoded: [String: Any]
            if object["type"] as? String == "encrypted" {
                decoded = try decryptMobileJSON(object, token: token)
            } else {
                decoded = object
            }
            let normalized = try JSONSerialization.data(withJSONObject: decoded)
            return try JSONDecoder().decode(IOSHostWorkspaceDirectoryListing.self, from: normalized)
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func updateConversationWorkspace(
        baseURL: URL,
        token: String,
        conversationId: String,
        workspaceRoot: String,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> (workspaceRoot: String, isScratch: Bool) {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let trimmedConversationId = conversationId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedConversationId.isEmpty else {
            throw NolaError.llm(.invalidResponse(reason: "Conversation identifier is required."))
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        let url = mobileURL(baseURL: baseURL, path: "chat/conversations/\(trimmedConversationId)/workspace")
        var request = URLRequest(url: url)
        request.httpMethod = "PATCH"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        request.httpBody = try JSONSerialization.data(withJSONObject: encryptMobileJSON(
            ["workspace_root": workspaceRoot],
            token: token
        ))
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateHTTP(response: response, data: data)
            guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid host workspace update response"))
            }
            let decoded: [String: Any]
            if object["type"] as? String == "encrypted" {
                decoded = try decryptMobileJSON(object, token: token)
            } else {
                decoded = object
            }
            let resolvedPath = (decoded["workspace_root"] as? String)?
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let isScratch = (decoded["is_scratch_workspace"] as? Bool) ?? false
            return (
                workspaceRoot: (resolvedPath?.isEmpty == false ? resolvedPath! : workspaceRoot),
                isScratch: isScratch
            )
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func probeHostLatency(
        baseURL: URL,
        token: String,
        pinnedCertificateSHA256: String? = nil,
        expectedHostID: String? = nil
    ) async -> (isReachable: Bool, latencyMs: Int?, transport: String) {
        let start = CFAbsoluteTimeGetCurrent()
        do {
            try await validateToken(
                baseURL: baseURL,
                token: token,
                pinnedCertificateSHA256: pinnedCertificateSHA256,
                expectedHostID: expectedHostID
            )
            let elapsedMs = max(1, Int(((CFAbsoluteTimeGetCurrent() - start) * 1000.0).rounded()))
            let transport = IOSPairedHostRoster.transportLabel(for: baseURL)
            return (true, elapsedMs, transport)
        } catch {
            let transport = IOSPairedHostRoster.transportLabel(for: baseURL)
            return (false, nil, transport)
        }
    }

    func fetchConversationRuntimeSnapshot(
        conversationID: String
    ) async throws -> AppleConversationRuntimeSnapshot {
        try await Self.fetchConversationRuntimeSnapshot(
            baseURL: config.baseURL,
            token: config.token,
            conversationID: conversationID,
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
    }

    func patchConversationControlState(
        conversationID: String,
        patch: AppleConversationControlPatch
    ) async throws -> AppleConversationRuntimeSnapshot {
        try await Self.patchConversationControlState(
            baseURL: config.baseURL,
            token: config.token,
            conversationID: conversationID,
            patch: patch,
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
    }

    func fetchExecutionBackendsUsage(
        backendID: String? = nil,
        refresh: Bool = false
    ) async throws -> [HostAgentSettings.ExecutionBackend] {
        try await Self.fetchExecutionBackendsUsage(
            baseURL: config.baseURL,
            token: config.token,
            backendID: backendID,
            refresh: refresh,
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
    }

    static func fetchExecutionBackendsUsage(
        baseURL: URL,
        token: String,
        backendID: String? = nil,
        refresh: Bool = false,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> [HostAgentSettings.ExecutionBackend] {
        struct UsageResponse: Decodable {
            let backends: [HostAgentSettings.ExecutionBackend]
            private enum CodingKeys: String, CodingKey { case backends }
            init(from decoder: Decoder) throws {
                let c = try decoder.container(keyedBy: CodingKeys.self)
                self.backends = (try? c.decodeIfPresent([HostAgentSettings.ExecutionBackend].self, forKey: .backends)) ?? []
            }
        }
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        var url = mobileURL(baseURL: baseURL, path: "execution-backends/usage")
        if var components = URLComponents(url: url, resolvingAgainstBaseURL: false) {
            var queryItems: [URLQueryItem] = []
            if let trimmed = backendID?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
                queryItems.append(URLQueryItem(name: "backend_id", value: trimmed))
            }
            if refresh {
                queryItems.append(URLQueryItem(name: "refresh", value: "true"))
            }
            if !queryItems.isEmpty {
                components.queryItems = queryItems
                if let composed = components.url {
                    url = composed
                }
            }
        }
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateMobileHTTP(response: response, data: data, token: token)
            let decodedData = try unwrapMobileResponseData(data, token: token)
            return try JSONDecoder().decode(UsageResponse.self, from: decodedData).backends
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    static func fetchConversationRuntimeSnapshot(
        baseURL: URL,
        token: String,
        conversationID: String,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> AppleConversationRuntimeSnapshot {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let trimmedConversationId = conversationID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedConversationId.isEmpty else {
            throw NolaError.llm(.invalidResponse(reason: "Conversation identifier is required."))
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        let url = mobileURL(baseURL: baseURL, path: "chat/conversations/\(trimmedConversationId)/runtime-snapshot")
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateMobileHTTP(response: response, data: data, token: token)
            let decodedData = try unwrapMobileResponseData(data, token: token)
            return try JSONDecoder().decode(AppleConversationRuntimeSnapshot.self, from: decodedData)
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    static func patchConversationControlState(
        baseURL: URL,
        token: String,
        conversationID: String,
        patch: AppleConversationControlPatch,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> AppleConversationRuntimeSnapshot {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let trimmedConversationId = conversationID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedConversationId.isEmpty else {
            throw NolaError.llm(.invalidResponse(reason: "Conversation identifier is required."))
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        let url = mobileURL(baseURL: baseURL, path: "chat/conversations/\(trimmedConversationId)/runtime-state")
        var request = URLRequest(url: url)
        request.httpMethod = "PATCH"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        let patchData = try JSONEncoder().encode(patch)
        request.httpBody = try JSONSerialization.data(withJSONObject: encryptMobileJSONData(
            patchData,
            token: token
        ))
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateMobileHTTP(response: response, data: data, token: token)
            let decodedData = try unwrapMobileResponseData(data, token: token)
            return try JSONDecoder().decode(AppleConversationRuntimeSnapshot.self, from: decodedData)
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func updateConversationModelOverride(
        baseURL: URL,
        token: String,
        conversationId: String,
        modelOverride: String?,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> String? {
        let trimmedOverride = modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        let patch = (trimmedOverride?.isEmpty == false)
            ? AppleConversationControlPatch(modelOverride: trimmedOverride)
            : AppleConversationControlPatch(clearModelOverride: true)
        let snapshot = try await patchConversationControlState(
            baseURL: baseURL,
            token: token,
            conversationID: conversationId,
            patch: patch,
            pinnedCertificateSHA256: pinnedCertificateSHA256
        )
        if let resolved = snapshot.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines),
           !resolved.isEmpty {
            return resolved
        }
        return (trimmedOverride?.isEmpty == false) ? trimmedOverride : nil
    }

    public static func fetchConversationRuntimeSnapshotModelOverride(
        baseURL: URL,
        token: String,
        conversationId: String,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> String? {
        let trimmedConversationId = conversationId.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedConversationId.isEmpty else { return nil }
        let snapshot = try await fetchConversationRuntimeSnapshot(
            baseURL: baseURL,
            token: token,
            conversationID: trimmedConversationId,
            pinnedCertificateSHA256: pinnedCertificateSHA256
        )
        let resolved = snapshot.control.modelOverride?.trimmingCharacters(in: .whitespacesAndNewlines)
        return (resolved?.isEmpty == false) ? resolved : nil
    }

    public struct ActivePairedHostCredentials: Sendable, Equatable {
        public let baseURL: URL
        public let token: String
        public let pinnedCertificateSHA256: String?
        public let displayName: String

        public init(baseURL: URL, token: String, pinnedCertificateSHA256: String? = nil, displayName: String) {
            self.baseURL = baseURL
            self.token = token
            self.pinnedCertificateSHA256 = pinnedCertificateSHA256
            self.displayName = displayName
        }
    }

    public static func activePairedHostCredentials() -> ActivePairedHostCredentials? {
        var candidates: [IOSPairedHostProfile] = []
        if let active = IOSPairedHostRoster.activeProfile() {
            candidates.append(active)
        }
        for profile in IOSPairedHostRoster.loadProfiles() where !candidates.contains(where: { $0.id == profile.id }) {
            candidates.append(profile)
        }
        for profile in candidates {
            if let url = profile.baseURL,
               ModelSelectionManager.pairedWebHostIdentity(for: url) != nil,
               let token = IOSPairedHostRoster.token(for: profile),
               !token.isEmpty {
                return ActivePairedHostCredentials(
                    baseURL: url,
                    token: token,
                    pinnedCertificateSHA256: profile.tlsCertificateSHA256,
                    displayName: profile.displayName
                )
            }
        }
        for model in ModelSelectionManager.getAvailableModels() where model.isWebBackend {
            if let raw = model.baseURL,
               let url = URL(string: raw),
               ModelSelectionManager.pairedWebHostIdentity(for: url) != nil,
               let token = model.resolvedAPIKey,
               !token.isEmpty {
                return ActivePairedHostCredentials(
                    baseURL: url,
                    token: token,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    displayName: model.name
                )
            }
        }
        return nil
    }

    public static func searchHostGitHubSkills(
        query: String,
        limit: Int = 10
    ) async throws -> [IOSHostGitHubSkillSearchResult] {
        guard let host = activePairedHostCredentials() else {
            throw NolaError.llm(.providerFailure(
                code: "no_paired_host",
                message: localized(
                    "personal.capabilities.github.no_host",
                    value: "Connect a desktop Host to search and install skills from GitHub."
                ),
                retryable: false
            ))
        }
        return try await searchHostGitHubSkills(
            baseURL: host.baseURL,
            token: host.token,
            query: query,
            limit: limit,
            pinnedCertificateSHA256: host.pinnedCertificateSHA256
        )
    }

    public static func searchHostGitHubSkills(
        baseURL: URL,
        token: String,
        query: String,
        limit: Int = 10,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> [IOSHostGitHubSkillSearchResult] {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let trimmedQuery = query.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedQuery.isEmpty else {
            return []
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        let boundedLimit = min(max(limit, 1), 30)
        var url = mobileURL(baseURL: baseURL, path: "mobile/skills/github/search")
        url = url.appending(queryItems: [
            URLQueryItem(name: "q", value: trimmedQuery),
            URLQueryItem(name: "limit", value: String(boundedLimit)),
        ])
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 30
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateMobileHTTP(response: response, data: data, token: token)
            guard let decoded = try decodeMobileResponseObject(data, token: token) else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid host GitHub skill search response"))
            }
            if (decoded["ok"] as? Bool) == false {
                let message = (decoded["message"] as? String)
                    ?? (decoded["error"] as? String)
                    ?? "GitHub skill search failed"
                throw NolaError.llm(.providerFailure(
                    code: (decoded["error"] as? String) ?? "github_error",
                    message: message,
                    retryable: false
                ))
            }
            guard let resultsObj = decoded["results"] else {
                return []
            }
            let resultsData = try JSONSerialization.data(withJSONObject: resultsObj)
            return try JSONDecoder().decode([IOSHostGitHubSkillSearchResult].self, from: resultsData)
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
        }
    }

    public static func installHostGitHubSkill(
        source: String,
        skillPath: String? = nil
    ) async throws -> IOSHostGitHubSkillInstallResult {
        guard let host = activePairedHostCredentials() else {
            throw NolaError.llm(.providerFailure(
                code: "no_paired_host",
                message: localized(
                    "personal.capabilities.github.no_host",
                    value: "Connect a desktop Host to search and install skills from GitHub."
                ),
                retryable: false
            ))
        }
        return try await installHostGitHubSkill(
            baseURL: host.baseURL,
            token: host.token,
            source: source,
            skillPath: skillPath,
            pinnedCertificateSHA256: host.pinnedCertificateSHA256
        )
    }

    public static func installHostGitHubSkill(
        baseURL: URL,
        token: String,
        source: String,
        skillPath: String? = nil,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> IOSHostGitHubSkillInstallResult {
        guard MobileHostTransportPolicy.allows(baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let trimmedSource = source.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSource.isEmpty else {
            throw NolaError.llm(.providerFailure(
                code: "invalid_source",
                message: "missing 'source' (owner/repo or https://github.com/...)",
                retryable: false
            ))
        }
        NolaTailcatTransport.register(
            baseURL: baseURL,
            token: token,
            hostID: ModelSelectionManager.pairedWebHostIdentity(for: baseURL),
            certificatePin: pinnedCertificateSHA256
        )
        let url = mobileURL(baseURL: baseURL, path: "mobile/skills/github/install")
        var payload: [String: Any] = ["source": trimmedSource]
        if let trimmedPath = skillPath?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmedPath.isEmpty {
            payload["skill_path"] = trimmedPath
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.timeoutInterval = 60
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        request.httpBody = try JSONSerialization.data(withJSONObject: encryptMobileJSON(payload, token: token))
        applyMobileAuth(to: &request, token: token)

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))
        do {
            let (data, response) = try await session.data(for: request)
            try validateMobileHTTP(response: response, data: data, token: token)
            guard let decoded = try decodeMobileResponseObject(data, token: token) else {
                throw NolaError.llm(.invalidResponse(reason: "Invalid host GitHub skill install response"))
            }
            if (decoded["ok"] as? Bool) == false {
                let message = (decoded["message"] as? String)
                    ?? (decoded["error"] as? String)
                    ?? "GitHub skill install failed"
                throw NolaError.llm(.providerFailure(
                    code: (decoded["error"] as? String) ?? "install_error",
                    message: message,
                    retryable: false
                ))
            }
            let installedObj = decoded["installed"] ?? decoded
            let installedData = try JSONSerialization.data(withJSONObject: installedObj)
            return try JSONDecoder().decode(IOSHostGitHubSkillInstallResult.self, from: installedData)
        } catch {
            throw friendlyHostError(error, baseURL: baseURL)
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
        let encoder = JSONEncoder(); encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        let output = try await generateRemoteAuxiliaryJSON(inputData: encoder.encode(input),
            operationID: operationID, scenario: scenario, timeout: timeout,
            existingReceipt: existingReceipt, observe: observe)
        guard case .object(let fields) = output else {
            throw IOSApplicationRuntimeError.rejected("Invalid auxiliary output receipt")
        }
        let reason: String? = if case .string(let value)? = fields["finish_reason"] { value } else { nil }
        let tools: Bool? = if case .bool(let value)? = fields["has_tool_calls"] { value } else { nil }
        return LLMSummaryPhysicalReceipt(
            output: try JSONDecoder().decode(ModelOutput.self, from: JSONEncoder().encode(output)),
            finishReason: reason, hasToolCalls: tools)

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

        @Sendable func integer(_ value: AgentCoreJSONValue?) -> Int64? {
            switch value {
            case .signedInteger(let value)?: return value
            case .unsignedInteger(let value)?: return Int64(exactly: value)
            case .number(let value)?: return value.isFinite ? Int64(exactly: value) : nil
            default: return nil
            }
        }
        @Sendable func fields(_ value: AgentCoreJSONValue) throws -> [String: AgentCoreJSONValue] {
            guard case .object(let fields) = value else { throw IOSApplicationRuntimeError.rejected("Invalid auxiliary receipt") }
            return fields
        }
        @Sendable func source(_ raw: AgentCoreJSONValue) throws -> (AgentCoreJSONValue, [String: AgentCoreJSONValue]) {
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
        @Sendable func record(_ raw: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
            let (receipt, _) = try source(raw)
            try observe(.object(["source_host_id": .string(host), "operation_id": .string(operation),
                "attempt_id": .string(attempt), "receipt": receipt]))
            return receipt
        }
        @Sendable func result(_ receipt: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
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
        let encoded = try JSONEncoder().encode(input)
        guard encoded.count <= 512 * 1024,
              let payload = try JSONSerialization.jsonObject(with: encoded) as? [String: Any] else {
            throw IOSApplicationRuntimeError.rejected("Invalid bounded auxiliary request")
        }
        var request = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "mobile/auxiliary/\(path)"))
        request.httpMethod = "POST"; request.timeoutInterval = timeout
        request.httpBody = try JSONSerialization.data(withJSONObject: Self.encryptMobileJSON(payload, token: config.token))
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)
        let data: Data
        let response: URLResponse
        if let streamLoader {
            let loaded = try await streamLoader(request)
            var collected = Data()
            for try await byte in loaded.bytes {
                guard collected.count < 4 * 1024 * 1024 else { throw IOSApplicationRuntimeError.rejected("Auxiliary response exceeds budget") }
                collected.append(byte)
            }
            data = collected; response = loaded.response
        } else {
            let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
            (data, response) = try await session.data(for: request)
        }
        try Self.validateHTTP(response: response, data: data)
        guard data.count <= 4 * 1024 * 1024,
              let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              envelope["type"] as? String == "encrypted" else {
            throw IOSApplicationRuntimeError.rejected("Auxiliary response requires authenticated encryption")
        }
        let decoded = try Self.decryptMobileJSON(envelope, token: config.token)
        return try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: decoded))
    }

    public func chat(message: String, systemPrompt: String?, enableThinking: Bool, timeout: TimeInterval?) async throws -> String {
        var userPrefs = ["message": message]
        if let systemPrompt, !systemPrompt.isEmpty {
            userPrefs["custom_system_prompt"] = systemPrompt
        }
        if let timeout, timeout > 0 {
            userPrefs["request_timeout_seconds"] = String(timeout)
        }
        if !enableThinking {
            userPrefs["enable_thinking"] = "false"
        }
        let input = ModelInput(
            dateRange: ModelInput.DateRange(
                start: ISO8601DateFormatter().string(from: Date().addingTimeInterval(-86400)),
                end: ISO8601DateFormatter().string(from: Date())
            ),
            candidates: [],
            userPrefs: userPrefs
        )
        var text = ""
        for try await chunk in generateSummaryStream(input: input) {
            text += chunk
        }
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
                                let candidate = try JSONDecoder().decode(IOSSourceSubmissionReceipt.self,
                                    from: JSONEncoder().encode(raw))
                                try validateSummaryReceipt(candidate, identity: prepared.identity, digest: prepared.digest)
                                if let admitted = receipt?.admission, candidate.admission?.identity != admitted.identity {
                                    throw IOSApplicationRuntimeError.rejected("Summary admission changed source epoch")
                                }
                                receipt = candidate
                            case .assistantRunTerminalSealed(let raw):
                                struct Hint: Decodable { let source_host_id: String; let session_id: String; let run_id: String; let seal_digest: String }
                                let hint = try JSONDecoder().decode(Hint.self, from: JSONEncoder().encode(raw))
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
        guard let at, try JSONDecoder().decode(IOSAssistantJournalCursor.self,
            from: JSONEncoder().encode(at)).identity == owner else {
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

    public func submitHostPermissionDecision(_ payload: [String: Any]) async throws {
        guard MobileHostTransportPolicy.allows(config.baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let conversationID = (payload["session_id"] as? String)
            ?? (payload["conversation_id"] as? String)
            ?? "default"
        var request = URLRequest(
            url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationID)/permission")
        )
        request.httpMethod = "POST"
        request.timeoutInterval = 30
        request.httpBody = try JSONSerialization.data(
            withJSONObject: Self.encryptMobileJSON(payload, token: config.token)
        )
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)

        let session = Self.makeURLSession(
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
        let (data, response) = try await session.data(for: request)
        try Self.validateHTTP(response: response, data: data)
    }

    func cancelHostGeneration(identity: IOSRemoteSubmissionIdentity) async throws {
        guard identity.source_host_id == journalSourceHostID,
              identity.client_id == observationClientID else {
            throw NolaError.llm(.invalidResponse(reason: "Cancellation must retain its admitted submission owner."))
        }
        guard MobileHostTransportPolicy.allows(config.baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        var request = URLRequest(
            url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(identity.conversation_id)/cancel")
        )
        request.httpMethod = "POST"
        request.timeoutInterval = 30
        request.httpBody = try JSONSerialization.data(
            withJSONObject: Self.encryptMobileJSON(
                try AppleRemoteCancellationRequest(identity: identity).object(),
                token: config.token
            )
        )
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)

        if let streamLoader {
            let loaded = try await streamLoader(request)
            var data = Data()
            for try await byte in loaded.bytes {
                guard data.count < 64 * 1024 else { throw IOSApplicationRuntimeError.rejected("Cancellation response exceeds control limit") }
                data.append(byte)
            }
            try Self.validateHTTP(response: loaded.response, data: data)
            return
        }

        let session = Self.makeURLSession(
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
        let (data, response) = try await session.data(for: request)
        try Self.validateHTTP(response: response, data: data)
    }

    public func cancelHostTask(
        conversationId: String,
        parentRunId: String,
        taskId: String
    ) async throws -> AppleTaskCancellationReceipt {
        guard let hostId = config.expectedHostId, !hostId.isEmpty else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let intent = AppleTaskCancellationIntent(hostId: hostId, conversationId: conversationId,
            parentRunId: parentRunId, taskId: taskId)
        return try await AppleTaskCancellationTransport.request(intent) { path, data in
            guard let payload = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            return try await self.submitHostTaskPayload(path: path, payload: payload)
        }
    }

    public func submitHostTaskGuidance(
        conversationId: String,
        parentRunId: String,
        taskId: String,
        message: String
    ) async throws -> AppleTaskGuidanceReceipt {
        guard let hostId = config.expectedHostId else { throw AppleTaskGuidanceOutbox.Failure.invalidOwner }
        return try await AppleTaskGuidanceOutbox.shared.submit(hostId: hostId,
            conversationId: conversationId, parentRunId: parentRunId, taskId: taskId, message: message) { path, data in
                guard let payload = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                    throw AppleTaskGuidanceOutbox.Failure.invalidReceipt
                }
                return try await self.submitHostTaskPayload(path: path, payload: payload)
            }
    }

    public func recoverHostTaskGuidance(conversationId: String, parentRunId: String) async throws {
        guard let hostId = config.expectedHostId else { throw AppleTaskGuidanceOutbox.Failure.invalidOwner }
        try await AppleTaskGuidanceOutbox.shared.recover(hostId: hostId,
            conversationId: conversationId, parentRunId: parentRunId) { path, data in
                guard let payload = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                    throw AppleTaskGuidanceOutbox.Failure.invalidReceipt
                }
                return try await self.submitHostTaskPayload(path: path, payload: payload)
            }
    }

    public func taskProjectionEvents(
        conversationId: String,
        afterCursor: UInt64
    ) -> AsyncThrowingStream<WebAgentTaskProjectionEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    guard MobileHostTransportPolicy.allows(config.baseURL) else {
                        throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
                    }
                    let baseEventsURL = Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationId)/tasks/events")
                    var components = URLComponents(url: baseEventsURL, resolvingAgainstBaseURL: false)
                    components?.queryItems = [
                        URLQueryItem(name: "conversationId", value: conversationId),
                        URLQueryItem(name: "afterCursor", value: String(afterCursor)),
                        URLQueryItem(name: "timeoutMs", value: "25000"),
                    ]
                    var request = URLRequest(url: components?.url ?? baseEventsURL)
                    request.httpMethod = "GET"
                    request.timeoutInterval = 35
                    request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
                    request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
                    Self.applyMobileAuth(to: &request, token: config.token)

                    let session = Self.makeURLSession(
                        pinnedCertificateSHA256: config.pinnedCertificateSHA256
                    )
                    let (bytes, response) = try await session.bytes(for: request)
                    if let http = response as? HTTPURLResponse,
                       !(200 ... 299).contains(http.statusCode) {
                        throw IOSRunObservationTransportError.http(http.statusCode)
                    }

                    var dataLines: [String] = []
                    func flushFrame() throws {
                        guard let raw = Self.sseFramePayload(from: dataLines) else {
                            dataLines.removeAll()
                            return
                        }
                        dataLines.removeAll()
                        guard raw != "[DONE]",
                              let data = raw.data(using: .utf8),
                              let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                            return
                        }
                        let decoded = envelope["type"] as? String == "encrypted"
                            ? try Self.decryptMobileJSON(envelope, token: config.token)
                            : envelope
                        if decoded["type"] as? String == "conversation_removed",
                           decoded["conversationId"] as? String == conversationId {
                            throw IOSRunObservationTransportError.http(404)
                        }
                        guard decoded["type"] as? String == "task_projection" else { return }
                        continuation.yield(try WebAgentTaskProjectionEvent.decode(decoded, conversationID: conversationId, after: afterCursor))
                    }

                    // AsyncLineSequence omits empty lines; SSE uses them as
                    // frame boundaries. Preserve raw framing like consumeEvents.
                    var lineFramer = WebAgentSSELineFramer()
                    var iterator = bytes.makeAsyncIterator()
                    while let byte = try await IOSHTTPByteIterator.next(&iterator) {
                        try Task.checkCancellation()
                        if let line = lineFramer.append(byte) {
                            if line.trimmingCharacters(in: .newlines).isEmpty {
                                try flushFrame()
                            } else if let value = Self.sseDataLineValue(line) {
                                dataLines.append(value)
                            }
                        }
                    }
                    if let line = lineFramer.finish(), let value = Self.sseDataLineValue(line) {
                        dataLines.append(value)
                    }
                    try flushFrame()
                    continuation.finish()
                } catch is CancellationError {
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func submitHostTaskPayload(path: String, payload: [String: Any]) async throws -> Data {
        guard MobileHostTransportPolicy.allows(config.baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        var request = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: path))
        request.httpMethod = "POST"
        request.timeoutInterval = 30
        request.httpBody = try JSONSerialization.data(
            withJSONObject: Self.encryptMobileJSON(payload, token: config.token)
        )
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)

        let session = Self.makeURLSession(
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
        let (data, response) = try await session.data(for: request)
        try Self.validateHTTP(response: response, data: data)
        guard let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw NolaError.llm(.invalidResponse(reason: "Invalid Host task response."))
        }
        let decoded = envelope["type"] as? String == "encrypted"
            ? try Self.decryptMobileJSON(envelope, token: config.token)
            : envelope
        return try JSONSerialization.data(withJSONObject: decoded)
    }

    public func submitDeviceToolResult(_ payload: [String: Any]) async throws {
        guard MobileHostTransportPolicy.allows(config.baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let conversationID = [
            payload["conversation_id"] as? String,
            payload["session_id"] as? String,
            payload["conversationId"] as? String,
        ]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first(where: { !$0.isEmpty }) ?? "default"
        var request = URLRequest(
            url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationID)/device-tool")
        )
        request.httpMethod = "POST"
        request.timeoutInterval = 30
        request.httpBody = try JSONSerialization.data(
            withJSONObject: Self.encryptMobileJSON(payload, token: config.token)
        )
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)

        let session = Self.makeURLSession(
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
        let (data, response) = try await session.data(for: request)
        try Self.validateHTTP(response: response, data: data)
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

    func conversationProgress(conversationID: String) async throws -> IOSInspectorProgressSnapshot {
        guard let source = config.expectedHostId, !source.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Progress requires a paired Host")
        }
        let result: AgentCoreJSONValue = try await pairedGetRequest(
            queryItems: [
                URLQueryItem(name: "expected_host_id", value: source),
                URLQueryItem(name: "conversation_id", value: conversationID),
            ],
            path: "chat/conversations/\(conversationID)/progress",
            envelope: .sourceProjection
        )
        var snapshot = try IOSInspectorProgressSnapshot.remote(result, sourceHostID: source, conversationID: conversationID)
        do {
            _ = try await AppleGoalControlOutbox.shared.reconcile(hostID: source, conversationID: conversationID,
                appliedOperations: snapshot.facts?.goal_projection?.applied_operations ?? [:])
        } catch { snapshot.goalControlNotice = error.localizedDescription }
        snapshot.supportsGoalControl = true
        snapshot.pendingGoalControl = try await AppleGoalControlOutbox.shared.pending(hostID: source, conversationID: conversationID)
        snapshot.goalDraft = try await AppleGoalControlOutbox.shared.draft(hostID: source, conversationID: conversationID)
        return snapshot
    }

    func controlConversationGoal(conversationID: String, control: AppleGoalControl?, outbox: AppleGoalControlOutbox = .shared) async throws -> Bool {
        guard let source = config.expectedHostId, !source.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let intent: AppleGoalControlIntent
        if let control { intent = AppleGoalControlIntent(hostID: source, conversationID: conversationID, control: control) }
        else {
            guard let saved = try await outbox.pending(hostID: source, conversationID: conversationID) else {
                throw AppleGoalControlOutbox.Failure.invalidIntent
            }
            intent = saved
        }
        return try await outbox.submit(intent) { [self] saved in
            guard saved.expected_host_id == source, saved.conversation_id == conversationID else { throw IOSApplicationRuntimeError.invalidResponse }
            return try await pairedReadRequest(saved, path: "chat/conversations/\(conversationID)/goal", envelope: .goalControl,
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
        guard case .object(var fields) = try JSONDecoder().decode(AgentCoreJSONValue.self,
            from: JSONEncoder().encode(query)) else { throw IOSApplicationRuntimeError.invalidResponse }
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
        try await pairedReadRequest(input, path: "chat/conversations")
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
        struct Request: Encodable {
            let expected_host_id: String
            let client_id: String
            let input: AppleUISubmission<AgentCoreJSONValue>
        }
        nonisolated struct Response: Decodable, Sendable {
            let status: String
            let receipt: AppleUIInteractionReceipt<AgentCoreJSONValue>?
            let message: String?
        }
        do {
            let result: Response = try await pairedReadRequest(Request(expected_host_id: source, client_id: config.clientId, input: input),
                path: "chat/conversations/\(input.interaction.identity.owner.conversation_id)/ui-interactions", responseByteLimit: 2 * 1024 * 1024,
                requestByteLimit: 128 * 1024)
            switch result.status {
            case "committed":
                guard let receipt = result.receipt,
                      receipt.snapshot.identity == input.interaction.identity,
                      receipt.snapshot.revision > input.interaction.expected_surface_revision,
                      receipt.snapshot.revision - input.interaction.expected_surface_revision == 1,
                      receipt.queued_submission_id == nil || receipt.queued_submission_id == input.submission_id else {
                    return .unknown("UI receipt identity or revision changed")
                }
                return .committed(receipt)
            case "rejected", "conflict": return .rejected(result.message ?? "UI interaction was rejected")
            case "unknown": return .unknown(result.message ?? "UI interaction outcome is unknown")
            default: return .unknown("Invalid UI interaction outcome")
            }
        } catch { return .unknown(error.localizedDescription) }
    }

    nonisolated struct UIQueueHead: Decodable, Sendable {
        var submission_text: String? = nil
        let command_id: String
        let kind: String
        let user_message_id: String?
        let lease_owner: String?
        let lease_until_ms: Int64?

        func validate() throws {
            guard !command_id.isEmpty,
                  (lease_owner == nil) == (lease_until_ms == nil),
                  ["user_input", "active_submission", "permission_policy", "task_terminal", "task_guidance"].contains(kind) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
    }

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
            try head?.validate()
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
        guard let source = config.expectedHostId else {
            throw IOSApplicationRuntimeError.rejected("UI queue requires a paired Host")
        }
        guard !expectedSourceStoreEpoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        struct Query: Encodable { let expected_host_id: String; let expected_source_store_epoch: String; let conversation_id: String; let client_id: String }
        let state: UIQueueState = try await pairedReadRequest(
            Query(expected_host_id: source, expected_source_store_epoch: expectedSourceStoreEpoch, conversation_id: conversationID, client_id: config.clientId),
            path: "chat/conversations/\(conversationID)/events", responseByteLimit: 64 * 1024)
        try state.validate(hostID: source, clientID: config.clientId, conversationID: conversationID)
        return state
    }

    func cancelQueuedUIInput(conversationID: String, expectedSourceStoreEpoch: String, commandID: String, requestDigest: String) async throws {
        guard !expectedSourceStoreEpoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        struct Query: Encodable { let expected_host_id: String; let expected_source_store_epoch: String; let conversation_id: String; let client_id: String; let command_id: String; let request_digest: String }
        nonisolated struct Result: Decodable, Sendable { let cancelled: Bool; let command_id: String }
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        let result: Result = try await pairedReadRequest(Query(expected_host_id: source, expected_source_store_epoch: expectedSourceStoreEpoch, conversation_id: conversationID,
            client_id: config.clientId, command_id: commandID, request_digest: requestDigest), path: "chat/conversations/\(conversationID)/cancel")
        guard result.cancelled, result.command_id == commandID else { throw IOSApplicationRuntimeError.invalidResponse }
    }

    func previewUISurface(_ input: AppleUIPreviewInput<AgentCoreJSONValue>) async throws -> AppleUIPreviewResult<AgentCoreJSONValue> {
        struct Request: Encodable {
            let expected_host_id: String
            let identity: AppleUISurfaceIdentity
            let expected_surface_revision: UInt64
            let edits: [AppleUIEdit<AgentCoreJSONValue>]
            let draft_generation: UInt64
        }
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await pairedReadRequest(Request(expected_host_id: source, identity: input.identity,
            expected_surface_revision: input.expected_surface_revision, edits: input.edits, draft_generation: input.draft_generation),
            path: "chat/conversations/\(input.identity.owner.conversation_id)/ui-surface-preview", responseByteLimit: 2 * 1024 * 1024)
    }

    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?) async throws -> AppleUISurfaceUpdate<AgentCoreJSONValue> {
        struct Request: Encodable { let expected_host_id: String; let identity: AppleUISurfaceIdentity; let base_revision: UInt64? }
        guard let source = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await pairedReadRequest(Request(expected_host_id: source, identity: identity, base_revision: baseRevision),
            path: "chat/conversations/\(identity.owner.conversation_id)/ui-surface-changes", responseByteLimit: 2 * 1024 * 1024)
    }

    func readUISurfaceRevision(_ reference: AppleUISurfaceReference) async throws -> AppleUISnapshot<AgentCoreJSONValue>? {
        struct Request: Encodable {
            let expected_host_id: String
            let identity: AppleUISurfaceIdentity
            let revision: UInt64
        }
        guard let source = config.expectedHostId, !source.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        let snapshot: AppleUISnapshot<AgentCoreJSONValue>? = try await pairedReadRequest(
            Request(expected_host_id: source, identity: reference.identity, revision: reference.revision),
            path: "chat/conversations/\(reference.identity.owner.conversation_id)/ui-surface-revision", responseByteLimit: 2 * 1024 * 1024)
        guard snapshot == nil || (snapshot?.identity == reference.identity && snapshot?.revision == reference.revision
            && (snapshot?.phase == .readOnly || snapshot?.phase == .deleted)) else { throw IOSApplicationRuntimeError.invalidResponse }
        return snapshot
    }

    func listUISurfaces(conversationID: String, expectedSourceStoreEpoch: String) async throws -> [AppleUISnapshot<AgentCoreJSONValue>] {
        guard let source = config.expectedHostId else {
            throw IOSApplicationRuntimeError.rejected("UI projection requires a paired Host")
        }
        guard !expectedSourceStoreEpoch.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        struct Query: Encodable { let expected_host_id: String; let expected_source_store_epoch: String; let conversation_id: String }
        let surfaces: [AppleUISnapshot<AgentCoreJSONValue>] = try await pairedReadRequest(
            Query(expected_host_id: source, expected_source_store_epoch: expectedSourceStoreEpoch, conversation_id: conversationID),
            path: "chat/conversations/\(conversationID)/ui-surfaces", responseByteLimit: 16 * 1024 * 1024)
        guard surfaces.count <= 8,
              surfaces.allSatisfy({ $0.identity.owner.conversation_id == conversationID && $0.identity.owner.authority_id == expectedSourceStoreEpoch }) else {
            throw IOSApplicationRuntimeError.rejected("UI projection belongs to another conversation or exceeds its budget")
        }
        return surfaces
    }

    private func encodeV2Body(_ body: [String: Any], onto req: inout URLRequest) throws {
        if !config.token.isEmpty {
            req.httpBody = try JSONSerialization.data(withJSONObject: Self.encryptMobileJSON(body, token: config.token))
            req.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        } else {
            req.httpBody = try JSONSerialization.data(withJSONObject: body)
        }
        req.setValue("application/json", forHTTPHeaderField: "Content-Type")
        Self.applyMobileAuth(to: &req, token: config.token)
    }

    public func v2RespondPermission(conversationID: String, requestID: String, allow: Bool, scope: String = "once") async throws {
        var req = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationID)/permission"))
        req.httpMethod = "POST"
        try encodeV2Body(["request_id": requestID, "allow": allow, "scope": scope], onto: &req)
        let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
        let (_, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw NolaError.llm(.invalidResponse(reason: "Permission response failed (\(http.statusCode))"))
        }
    }

    public func v2RespondUserInput(conversationID: String, requestID: String, answer: String?) async throws {
        var req = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationID)/user-input"))
        req.httpMethod = "POST"
        var body: [String: Any] = ["request_id": requestID]
        if let answer { body["answer"] = answer }
        try encodeV2Body(body, onto: &req)
        let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
        let (_, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw NolaError.llm(.invalidResponse(reason: "User input response failed (\(http.statusCode))"))
        }
    }

    @discardableResult
    public func v2SubmitUiInteraction(conversationId: String, interaction: [String: Any]) async throws -> [String: Any] {
        var req = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationId)/ui-interactions"))
        req.httpMethod = "POST"
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        try encodeV2Body(interaction, onto: &req)
        let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
        let (data, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw NolaError.llm(.invalidResponse(reason: "UI interaction submission failed (\(http.statusCode))"))
        }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [:] }
        if object["type"] as? String == "encrypted", !config.token.isEmpty {
            return (try? Self.decryptMobileJSON(object, token: config.token)) ?? object
        }
        return object
    }

    public func v2ListUiSurfaces(conversationId: String) async throws -> [AgentCoreJSONValue] {
        var req = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(conversationId)/ui-surfaces"))
        req.httpMethod = "GET"
        req.setValue("application/json", forHTTPHeaderField: "Accept")
        Self.applyMobileAuth(to: &req, token: config.token)
        let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
        let (data, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw NolaError.llm(.invalidResponse(reason: "UI surfaces fetch failed (\(http.statusCode))"))
        }
        guard let rawObject = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [] }
        let object: [String: Any]
        if rawObject["type"] as? String == "encrypted", !config.token.isEmpty {
            object = (try? Self.decryptMobileJSON(rawObject, token: config.token)) ?? rawObject
        } else {
            object = rawObject
        }
        let rawSurfaces = (object["surfaces"] as? [Any]) ?? (object["result"] as? [Any]) ?? []
        var result: [AgentCoreJSONValue] = []
        for item in rawSurfaces {
            if let dict = item as? [String: Any],
               let phase = (dict["phase"] as? String)?.lowercased(),
               phase == "deleted" {
                continue
            }
            if let value = Self.coreJSONValue(from: item) {
                result.append(value)
            }
        }
        return result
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
        let envelope: IOSRunObservationEnvelope = try await pairedGetRequest(
            queryItems: queryItems,
            path: "chat/conversations/\(input.conversation_id)/observe",
            envelope: .sourceProjection
        )
        return try envelope.validated(for: input)
    }

    nonisolated struct ConversationPin: Decodable, Sendable {
        let isPinned: Bool
        let configurationRevision: Int64
        let conversation_id: String?
    }

    func conversationPins(_ ids: [String]) async throws -> [String: ConversationPin] {
        nonisolated struct Response: Decodable, Sendable { let pins: [String: ConversationPin] }
        guard let host = config.expectedHostId else { throw IOSApplicationRuntimeError.invalidResponse }
        var pins: [String: ConversationPin] = [:]
        for start in stride(from: 0, to: ids.count, by: 256) {
            let page = ids[start..<min(start + 256, ids.count)]
            guard let first = page.first, UUID(uuidString: first) != nil else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            let result: Response = try await pairedReadRequest(AgentCoreJSONValue.object([
                "expected_host_id": .string(host), "operation": .string("read"),
                "conversation_id": .string(first), "pin_ids": .array(page.map { .string($0) })
            ]), path: "chat/conversations/\(first)/configuration")
            for (id, pin) in result.pins {
                guard page.contains(id), pin.configurationRevision > 0 else { throw IOSApplicationRuntimeError.invalidResponse }
                pins[id] = pin
            }
        }
        return pins
    }

    func setConversationPin(_ id: String, pinned: Bool, expectedRevision: Int64) async throws {
        guard let host = config.expectedHostId, UUID(uuidString: id) != nil,
              expectedRevision > 0, expectedRevision < Int64.max else { throw IOSApplicationRuntimeError.invalidResponse }
        let result: ConversationPin = try await pairedReadRequest(AgentCoreJSONValue.object([
            "expected_host_id": .string(host), "operation": .string("patch"),
            "conversation_id": .string(id), "isPinned": .bool(pinned),
            "expected_revision": .signedInteger(expectedRevision)
        ]), path: "chat/conversations/\(id)/configuration")
        guard result.conversation_id == id, result.isPinned == pinned,
              result.configurationRevision == expectedRevision + 1 else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
    }

    func permissionConfiguration(owner: IOSRemoteSubmissionIdentity,
        expectedRevision: Int64? = nil, profile: IOSPermissionMode? = nil, minimumPolicyRevision: Int64? = nil) async throws -> IOSRemotePermissionConfiguration {
        struct Request: Encodable {
            let operation: String
            let expected_host_id: String
            let client_id: String
            let conversation_id: String
            let expected_run_id: String
            let assistant_message_id: String
            let expected_revision: Int64?
            let permission_profile: IOSPermissionMode?
            let minimum_policy_revision: Int64?
        }
        guard owner.source_host_id == config.expectedHostId, owner.client_id == config.clientId,
              expectedRevision.map({ $0 >= 0 && $0 < Int64.max }) ?? true,
              (expectedRevision == nil) == (profile == nil) else {
            throw IOSApplicationRuntimeError.rejected("Permission configuration pairing changed")
        }
        let value: IOSRemotePermissionConfiguration = try await pairedReadRequest(Request(
            operation: profile == nil ? "read" : "patch", expected_host_id: owner.source_host_id,
            client_id: owner.client_id, conversation_id: owner.conversation_id,
            expected_run_id: owner.submission_id, assistant_message_id: owner.assistant_message_id,
            expected_revision: expectedRevision, permission_profile: profile, minimum_policy_revision: minimumPolicyRevision), path: "chat/conversations/\(owner.conversation_id)/configuration")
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
                    var request = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(run.conversation_id)/messages"))
                    request.httpMethod = "POST"; request.timeoutInterval = 60
                    request.httpBody = try JSONSerialization.data(withJSONObject: Self.encryptMobileJSON([
                        "conversation_id": run.conversation_id, "expected_run_id": run.run_id,
                        "expected_host_id": host, "client_id": config.clientId,
                    ], token: config.token))
                    request.setValue("application/json", forHTTPHeaderField: "Content-Type")
                    request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
                    request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
                    Self.applyMobileAuth(to: &request, token: config.token)
                    if let streamLoader {
                        let loaded = try await streamLoader(request)
                        try await consumeEvents(bytes: loaded.bytes, response: loaded.response, continuation: continuation)
                    } else {
                        let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
                        let (bytes, response) = try await session.bytes(for: request)
                        try await consumeEvents(bytes: bytes, response: response, continuation: continuation)
                    }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    func sameExpertConnection(as other: WebAgentProvider) -> Bool { config == other.config }

    func expertRooms(command: AgentCoreJSONValue, expectedEpoch: String?) async throws -> AppleExpertRoomHostResponse<AgentCoreJSONValue> {
        guard let host = config.expectedHostId else { throw IOSApplicationRuntimeError.rejected("Reconnect the conversation's Host before choosing an expert.") }
        struct Query: Encodable { let expected_host_id: String; let expected_source_store_epoch: String?; let command: AgentCoreJSONValue }
        let value: AppleExpertRoomHostResponse<AgentCoreJSONValue> = try await pairedReadRequest(
            Query(expected_host_id: host, expected_source_store_epoch: expectedEpoch, command: command),
            path: "agent-rooms", envelope: .agentRooms)
        try value.validate(hostID: host, expectedEpoch: expectedEpoch)
        return value
    }

    private enum PairedReadEnvelope: Equatable { case result, sourceProjection, goalControl, agentRooms }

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
        if !queryItems.isEmpty {
            components?.queryItems = queryItems
        }
        var request = URLRequest(url: components?.url ?? baseURL)
        request.httpMethod = "GET"
        request.timeoutInterval = timeout
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)
        return try await executePairedReadRequest(
            request,
            source: source,
            envelope: responseEnvelope,
            responseByteLimit: responseByteLimit,
            acceptedStatusCodes: acceptedStatusCodes
        )
    }

    private func pairedReadRequest<Input: Encodable, Result: Decodable & Sendable>(_ input: Input, path: String, envelope responseEnvelope: PairedReadEnvelope = .result, timeout: TimeInterval = 30, responseByteLimit: Int = 512 * 1024, requestByteLimit: Int = 64 * 1024, acceptedStatusCodes: Set<Int>? = nil) async throws -> Result {
        guard let source = config.expectedHostId, MobileHostTransportPolicy.allows(config.baseURL) else {
            throw IOSApplicationRuntimeError.rejected("Journal requires a paired authenticated Host")
        }
        let encoded = try JSONEncoder().encode(input)
        guard encoded.count <= requestByteLimit, let payload = try JSONSerialization.jsonObject(with: encoded) as? [String: Any] else {
            throw IOSApplicationRuntimeError.rejected("Invalid journal request budget")
        }
        var request = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: path))
        request.httpMethod = "POST"
        request.timeoutInterval = timeout
        request.httpBody = try JSONSerialization.data(withJSONObject: Self.encryptMobileJSON(payload, token: config.token))
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
        Self.applyMobileAuth(to: &request, token: config.token)
        return try await executePairedReadRequest(
            request,
            source: source,
            envelope: responseEnvelope,
            responseByteLimit: responseByteLimit,
            acceptedStatusCodes: acceptedStatusCodes
        )
    }

    private func executePairedReadRequest<Result: Decodable & Sendable>(
        _ request: URLRequest,
        source: String,
        envelope responseEnvelope: PairedReadEnvelope,
        responseByteLimit: Int,
        acceptedStatusCodes: Set<Int>?
    ) async throws -> Result {
        func collect<Bytes: AsyncSequence>(_ bytes: Bytes, response: URLResponse) async throws -> Result where Bytes.Element == UInt8, Bytes.AsyncIterator: SendableMetatype {
            var data = Data()
            var iterator = bytes.makeAsyncIterator()
            while let byte = try await IOSHTTPByteIterator.next(&iterator) {
                guard data.count < responseByteLimit else { throw IOSApplicationRuntimeError.rejected("Paired response exceeds budget") }
                data.append(byte)
            }
            if let http = response as? HTTPURLResponse,
               !(acceptedStatusCodes?.contains(http.statusCode) ?? (200...299).contains(http.statusCode)) {
                throw IOSRunObservationTransportError.http(http.statusCode)
            }
            guard let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any], envelope["type"] as? String == "encrypted" else {
                throw IOSApplicationRuntimeError.rejected("Journal response is not authenticated encryption")
            }
            let object = try Self.decryptMobileJSON(envelope, token: config.token)
            guard (object[responseEnvelope == .agentRooms ? "host_id" : "source_host_id"] as? String) == source else {
                throw IOSApplicationRuntimeError.rejected("Journal source Host changed")
            }
            let result: Any
            switch responseEnvelope {
            case .result:
                guard let value = object["result"] else { throw IOSApplicationRuntimeError.invalidResponse }
                result = value
            case .sourceProjection, .agentRooms:
                result = object
            case .goalControl:
                var control = object
                if (response as? HTTPURLResponse)?.statusCode == 202 {
                    control["controlPending"] = true
                    control["authoritative"] = false
                }
                result = control
            }
            return try JSONDecoder().decode(Result.self, from: JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed]))
        }
        if let streamLoader {
            let loaded = try await streamLoader(request)
            return try await collect(loaded.bytes, response: loaded.response)
        }
        let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
        let (bytes, response) = try await session.bytes(for: request)
        return try await collect(bytes, response: response)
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
            request: JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: payload))),
            path: "chat/conversations/\(conversation)")
        guard prepared.identity == identity else { throw IOSApplicationRuntimeError.rejected("Submission preparation owner changed") }
        guard prepared.request_digest.utf8.count == 64,
              prepared.request_digest.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
            throw IOSApplicationRuntimeError.rejected("Invalid prepared submission digest")
        }
        let frozen = try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: payload))
        return (identity, prepared.request_digest, frozen)
    }

    private func streamEvents(input: ModelInput, boundRequestDigest: String?, frozenPayload: AgentCoreJSONValue?, continuation: AsyncThrowingStream<WebAgentStreamEvent, Error>.Continuation) async throws {
        guard MobileHostTransportPolicy.allows(config.baseURL) else {
            throw NolaError.llm(.invalidResponse(reason: "Public Web Host addresses require HTTPS. HTTP is limited to this device or a private local network."))
        }
        let v2ConvID = input.userPrefs["host_conversation_id"] ?? input.userPrefs["conversation_id"] ?? "default"
        var request = URLRequest(url: Self.mobileURL(baseURL: config.baseURL, path: "chat/conversations/\(v2ConvID)/messages"))
        request.httpMethod = "POST"
        if let rawTimeout = input.userPrefs["request_timeout_seconds"],
           let parsedTimeout = TimeInterval(rawTimeout), parsedTimeout > 0 {
            request.timeoutInterval = parsedTimeout
        } else {
            request.timeoutInterval = 60
        }
        var payload: [String: Any]
        if let frozenPayload {
            guard let frozen = try JSONSerialization.jsonObject(with: JSONEncoder().encode(frozenPayload)) as? [String: Any] else {
                throw IOSApplicationRuntimeError.rejected("Invalid frozen submission request")
            }
            payload = frozen
        } else { payload = makeHostAgentPayload(input: input) }
        let digest: String
        if let boundRequestDigest { digest = boundRequestDigest }
        else {
            let prepared = try await prepareStandaloneSubmission(payload)
            guard let preparedPayload = try JSONSerialization.jsonObject(with: JSONEncoder().encode(prepared.request)) as? [String: Any] else {
                throw IOSApplicationRuntimeError.rejected("Invalid prepared submission request")
            }
            payload = preparedPayload
            digest = prepared.digest
        }
        payload["request_digest"] = digest
        let encryptedPayload = try Self.encryptMobileJSON(payload, token: config.token)
        request.httpBody = try JSONSerialization.data(withJSONObject: encryptedPayload)
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.setValue("text/event-stream", forHTTPHeaderField: "Accept")
        request.setValue(Bundle.main.preferredLocalizations.first ?? Locale.current.identifier, forHTTPHeaderField: "Accept-Language")
        Self.applyMobileAuth(to: &request, token: config.token)
        request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")

        if let streamLoader {
            let loaded = try await streamLoader(request)
            try await consumeEvents(
                bytes: loaded.bytes,
                response: loaded.response,
                continuation: continuation
            )
            return
        }

        let session = Self.makeURLSession(
            pinnedCertificateSHA256: config.pinnedCertificateSHA256
        )
        let (bytes, response) = try await session.bytes(for: request)
        try await consumeEvents(
            bytes: bytes,
            response: response,
            continuation: continuation
        )
    }

    private static let errorResponseByteLimit = 64 * 1024

    private func consumeEvents<Bytes: AsyncSequence>(
        bytes: Bytes,
        response: URLResponse,
        continuation: AsyncThrowingStream<WebAgentStreamEvent, Error>.Continuation
    ) async throws where Bytes.Element == UInt8, Bytes.AsyncIterator: SendableMetatype {
        if let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            if http.statusCode == 409 { throw IOSRunObservationTransportError.http(409) }
            var body = Data()
            var iterator = bytes.makeAsyncIterator()
            while let byte = try await IOSHTTPByteIterator.next(&iterator) {
                body.append(byte)
                if body.count >= Self.errorResponseByteLimit { break }
            }
            try Self.validateHTTP(response: http, data: body)
        }

        var dataLines: [String] = []
        func flushFrame() throws -> Bool {
            guard let raw = Self.sseFramePayload(from: dataLines) else {
                dataLines.removeAll()
                return false
            }
            dataLines.removeAll()
            if raw == "[DONE]" {
                return true
            }
            guard let event = try Self.parseSSEPayload(raw, token: config.token) else {
                return false
            }
            continuation.yield(event)
            return false
        }

        func consumeLine(_ line: String) throws -> Bool {
            if Task.isCancelled {
                throw CancellationError()
            }
            if line.trimmingCharacters(in: .newlines).isEmpty {
                if try flushFrame() {
                    return true
                }
                return false
            }
            if let value = Self.sseDataLineValue(line) {
                dataLines.append(value)
            }
            return false
        }

        var lineFramer = WebAgentSSELineFramer()
        var reachedDone = false
        var iterator = bytes.makeAsyncIterator()
        while let byte = try await IOSHTTPByteIterator.next(&iterator) {
            if let line = lineFramer.append(byte) {
                if try consumeLine(line) {
                    reachedDone = true
                    break
                }
            }
        }
        if !reachedDone, let line = lineFramer.finish() {
            reachedDone = try consumeLine(line)
        }
        if !reachedDone, !dataLines.isEmpty {
            _ = try flushFrame()
        }
    }

    private static func isLoopbackHost(_ host: String) -> Bool {
        let normalized = host
            .trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
            .trimmingCharacters(in: CharacterSet(charactersIn: "."))
            .lowercased()
        if normalized == "localhost" ||
            normalized == "localhost.localdomain" ||
            normalized.hasSuffix(".localhost") ||
            normalized == "::1" ||
            normalized == "0:0:0:0:0:0:0:1" {
            return true
        }
        let parts = normalized.split(separator: ".")
        guard parts.count == 4, parts.first == "127" else { return false }
        return parts.allSatisfy { part in
            guard let value = Int(part) else { return false }
            return (0...255).contains(value)
        }
    }

    private func hostModelSettings(modelsOnly: Bool = false) async throws -> [String: Any] {
        guard MobileHostTransportPolicy.allows(config.baseURL) else {
            throw IOSApplicationRuntimeError.rejected("Host transport is not permitted")
        }
        let url = Self.hostSettingsURL(baseURL: config.baseURL, modelsOnly: modelsOnly)
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 15
        request.setValue("application/json", forHTTPHeaderField: "Accept")
        Self.applyMobileAuth(to: &request, token: config.token)
        let data: Data
        let response: URLResponse
        if let streamLoader {
            let loaded = try await streamLoader(request)
            var body = Data()
            for try await byte in loaded.bytes { body.append(byte) }
            data = body
            response = loaded.response
        } else {
            let session = Self.makeURLSession(pinnedCertificateSHA256: config.pinnedCertificateSHA256)
            (data, response) = try await session.data(for: request)
        }
        try Self.validateHTTP(response: response, data: data)
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return object["type"] as? String == "encrypted"
            ? try Self.decryptMobileJSON(object, token: config.token) : object
    }

    /// Read the same Host contract through this owner's configured transport.
    /// Capability refresh and inference must not use different connections.
    func hostAgentSettings() async throws -> HostAgentSettings {
        do {
            return try JSONDecoder().decode(HostAgentSettings.self,
                from: JSONSerialization.data(withJSONObject: try await hostModelSettings()))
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
        // their exact durable payload and never resolve a new default model.
        let frozenModel: AppleRemoteHostModelCatalog.DefaultIntent?
        if (original["execution_backend"] as? String ?? "nola") == "nola" {
            guard original["model_intent"] == nil else {
                throw IOSApplicationRuntimeError.rejected("Model intent is already frozen")
            }
            frozenModel = try AppleRemoteHostModelCatalog.freezeDefault(
                settings: await hostModelSettings(modelsOnly: true), expectedHostID: host)
        } else { frozenModel = nil }
        struct Query: Encodable { let expected_host_id: String; let client_id: String; let session_id: String }
        let plan: IOSRemoteHostToolPlan = try await pairedReadRequest(
            Query(expected_host_id: host, client_id: config.clientId, session_id: sessionID), path: "agent/tool-plan/prepare")
        var payload = original
        payload["expected_configuration_revision"] = frontier.configuration_revision.map { $0 as Any } ?? NSNull()
        payload["expected_parent_message_id"] = frontier.parent_message_id.map { $0 as Any } ?? NSNull()
        if let frozenModel {
            try AppleRemoteHostModelCatalog.validateUnchanged(frozenModel, settings: await hostModelSettings(modelsOnly: true))
            // Prompt voice is independent of the model's reasoning tier.
            payload["model_intent"] = try frozenModel.payload(tier: "balanced")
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
        hostId: String,
        clientId: String,
        sessionId: String,
        allowedCapabilities: Set<String>,
        userApprovedResultEgress: Bool,
        isForeground: Bool
    ) -> [String: Any]? {
        let identity = AgentCoreExpectedIdentity(hostId: hostId, clientId: clientId, sessionId: sessionId)
        let resultEgressAuthorization = IOSAgentResultEgressAuthorization.explicitUserApproval(
            identity: identity,
            userApproved: userApprovedResultEgress
        )
        guard let plan = try? AgentCoreToolCatalog.prepareBoundPlan(
            for: .hybrid,
            expectedIdentity: identity,
            isForeground: isForeground,
            allowedCapabilities: allowedCapabilities,
            resultEgressAuthorization: resultEgressAuthorization
        ) else {
            return nil
        }
        let tools = plan.output.enabledTools.compactMap { tool -> [String: Any]? in
            guard tool.route == "device",
                  allowedCapabilities.contains(tool.capability),
                  let data = try? JSONEncoder().encode(tool.schema),
                  let schema = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
                return nil
            }
            return [
                "schema": schema,
                "capability": tool.capability,
                "allow_result_egress": !tool.requiresResultEgress || plan.resultEgressGrants.contains(where: {
                    $0.toolId == tool.toolId && $0.route == tool.route
                }),
            ]
        }
        guard !tools.isEmpty else { return nil }
        return [
            "protocol_version": 1,
            "host_id": hostId,
            "client_id": clientId,
            "session_id": sessionId,
            "allow_result_egress": !plan.resultEgressGrants.isEmpty,
            "policy_digest": plan.output.policyDigest,
            "manifest_digest": plan.output.manifestDigest,
            "manifest_valid_until_ms": plan.output.manifestValidUntilMs,
            "tools": tools,
        ]
    }

    public static func makeHostAgentPayload(input: ModelInput) -> [String: Any] {
        let message = input.userPrefs["message"] ?? ""
        let allowLocalDevTools = input.userPrefs["host_allow_local_dev_tools"] != "false"
        let requestedMaxIterations = Int(input.userPrefs["web_agent_max_iterations"] ?? "")
        let maxIterations = max(0, requestedMaxIterations ?? defaultMaxIterations)
        let hostMessages: [[String: Any]] = {
            guard let raw = input.userPrefs["host_agent_messages"],
                  let data = raw.data(using: .utf8),
                  let parsed = try? JSONSerialization.jsonObject(with: data) as? [[String: Any]] else {
                return [["role": "user", "content": message]]
            }
            let allowedRoles: Set<String> = ["user", "assistant"]
            let sanitized = parsed.compactMap { item -> [String: Any]? in
                let role = (item["role"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let content = (item["content"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                guard allowedRoles.contains(role), !content.isEmpty else { return nil }
                return ["role": role, "content": content]
            }
            return sanitized.isEmpty ? [["role": "user", "content": message]] : sanitized
        }()
        // iOS acts as an input surface for the Web host. Endpoint/API key/model
        // remain owned by the host-side Web settings; mobile only sends prompt
        // and execution preferences.
        var payload: [String: Any] = [
            "content": message,
            "messages": hostMessages,
            "expert_dispatch": "main_agent",
            "allow_local_dev_tools": allowLocalDevTools,
            "agent_mode": true,
            "max_iterations": maxIterations,
            "timezone": TimeZone.current.identifier,
            "language": Locale.current.identifier,
        ]
        if !input.attachments.isEmpty {
            payload["attachments"] = input.attachments.map { attachment -> [String: String] in
                if let text = attachment.text {
                    return ["name": attachment.name, "mimeType": attachment.mimeType, "text": text]
                }
                return ["name": attachment.name, "mimeType": attachment.mimeType, "data_base64": attachment.base64Data]
            }
        }
        if let selected = input.selectedExperts, !selected.isEmpty {
            if let mentions = input.expertMentions {
                payload["expert_mentions"] = ["version": mentions.version, "segments": mentions.segments.map { segment in
                    var value = ["text": segment.text]
                    value["agent_id"] = segment.agentID
                    return value
                }] as [String: Any]
            }
            payload["expected_source_store_epoch"] = input.expertSelectionSourceEpoch
            payload["selected_experts"] = selected.map { entry -> [String: Any] in
                ["agent_id": entry.agentID, "agent_revision": entry.agentRevision,
                 "participant_id": entry.participantID as Any? ?? NSNull(),
                 "context_conversation_id": entry.contextConversationID as Any? ?? NSNull()]
            }
        }
        if let conversationId = input.userPrefs["host_conversation_id"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !conversationId.isEmpty {
            payload["conversationId"] = conversationId
        }
        for identityField in ["submission_id", "user_message_id", "assistant_message_id"] {
            if let value = input.userPrefs[identityField]?.trimmingCharacters(
                in: .whitespacesAndNewlines
            ), !value.isEmpty {
                payload[identityField] = value
            }
        }
        payload["expected_parent_message_id"] = input.userPrefs["expected_parent_message_id"].map { $0 as Any } ?? NSNull()
        if let commandID = input.userPrefs["queued_user_command_id"] {
            payload["queued_user_command_id"] = commandID
        }
        if let executionBackend = input.userPrefs["execution_backend"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !executionBackend.isEmpty {
            payload["execution_backend"] = executionBackend
        }
        if let externalSessionID = input.userPrefs["external_session_id"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !externalSessionID.isEmpty {
            payload["external_session_id"] = externalSessionID
        }
        if let permissionProfile = input.userPrefs["permission_profile"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           IOSPermissionMode(rawValue: permissionProfile) != nil {
            payload["permission_profile"] = permissionProfile
            payload["permissionProfile"] = permissionProfile
        }
        if let responseStyle = input.userPrefs["response_style"], !responseStyle.isEmpty {
            payload["response_style"] = responseStyle
        }
        if let customSystemPrompt = input.userPrefs["custom_system_prompt"], !customSystemPrompt.isEmpty {
            payload["custom_system_prompt"] = customSystemPrompt
        }
        if let nativeAppHostId = input.userPrefs["native_app_host_id"]?.trimmingCharacters(in: .whitespacesAndNewlines),
           !nativeAppHostId.isEmpty {
            payload["native_app_host_id"] = nativeAppHostId
        }
        return payload
    }

    public static func parseSSEObject(_ object: [String: Any]) -> WebAgentStreamEvent? {
        if object["type"] as? String == "submission_receipt", let receipt = object["receipt"] as? [String: Any],
           let value = coreJSONValue(from: receipt) { return .submissionReceipt(value) }
        if let type = object["type"] as? String,
           ["assistant_journal_committed_v1", "assistant_run_terminal_committed_v1"].contains(type) {
            guard let value = coreJSONValue(from: object) else {
                return .error("Invalid assistant journal notification")
            }
            return type == "assistant_journal_committed_v1"
                ? .assistantJournalCommitted(value) : .assistantRunTerminalSealed(value)
        }
        if object["type"] as? String == "external_session_started" {
            let backendID = (object["backend_id"] as? String ?? object["execution_backend"] as? String ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let sessionID = (object["session_id"] as? String ?? object["external_session_id"] as? String ?? "")
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !backendID.isEmpty, !sessionID.isEmpty else {
                return .error("Agent Host protocol violation: malformed external session event")
            }
            return .externalSessionStarted(backendID: backendID, sessionID: sessionID)
        }
        if let type = object["type"] as? String,
           ["turn_completed", "turn_failed", "turn_cancelled"].contains(type),
           object["protocol_version"] as? Int == 1,
           object["event"] == nil,
           let terminal = AgentCoreTurnTerminalEnvelope.decodeHost(from: object) {
            return .coreTurnTerminal(terminal, trace: AgentTraceAdapter.decodeNestedTrace(from: object))
        }
        if let type = object["type"] as? String {
            switch type {
            case "session_started":
                return .v2SessionStarted(sessionId: object["session_id"] as? String ?? "")
            case "text_delta":
                return .v2TextDelta(object["delta"] as? String ?? "")
            case "stream_reset":
                return .v2StreamReset
            case "reasoning_delta":
                return .v2ReasoningDelta(object["delta"] as? String ?? "")
            case "tool_started":
                return .v2ToolStarted(
                    callID: object["call_id"] as? String ?? "",
                    name: object["name"] as? String ?? "tool"
                )
            case "tool_finished":
                return .v2ToolFinished(
                    callID: object["call_id"] as? String ?? "",
                    name: object["name"] as? String ?? "tool",
                    isError: (object["is_error"] as? Bool) ?? false,
                    summary: object["summary"] as? String ?? ""
                )
            case "compacted":
                let explicitSummary = (object["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let summary: String
                if let explicitSummary, !explicitSummary.isEmpty {
                    summary = explicitSummary
                } else if let before = object["tokens_before"], let after = object["tokens_after"] {
                    summary = "Context compacted (\(before) → \(after) tokens)"
                } else if let after = object["tokens_after"] {
                    summary = "Context compacted (\(after) tokens)"
                } else {
                    summary = "Context compacted"
                }
                return .v2Compacted(summary: summary)
            case "ui_surface":
                if let snap = object["snapshot"], let val = coreJSONValue(from: snap) {
                    return .v2UiSurface(val)
                }
            case "permission_requested":
                let suggestedPrefix = (object["suggested_prefix"] as? String)
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .flatMap { $0.isEmpty ? nil : $0 }
                return .v2PermissionRequested(
                    requestID: object["request_id"] as? String ?? "",
                    tool: object["tool"] as? String ?? "tool",
                    reason: object["reason"] as? String ?? "",
                    allowSessionGrant: object["allow_session_grant"] as? Bool == true,
                    preview: Self.reviewText(object),
                    target: object["target_preview"] as? String ?? "",
                    suggestedPrefix: suggestedPrefix
                )
            case "user_question":
                return .v2UserQuestion(
                    requestID: object["request_id"] as? String ?? "",
                    question: object["question"] as? String ?? "",
                    options: (object["options"] as? [String]) ?? []
                )
            case "turn_completed" where object["protocol_version"] == nil:
                return .v2TurnCompleted(
                    sessionID: object["session_id"] as? String ?? "",
                    finalText: object["final_text"] as? String ?? ""
                )
            case "core_task_updated":
                guard let value = coreJSONValue(from: object),
                      let envelope = AgentCoreTaskEventEnvelope.decodeHost(from: value) else {
                    return .error("Agent Host protocol violation: malformed Core task projection")
                }
                return .coreTaskUpdated(envelope)
            case "core_skill_runtime_updated":
                guard let value = coreJSONValue(from: object),
                      let envelope = AgentCoreSkillRuntimeUpdateEnvelope.decode(from: value) else {
                    return .error("Agent Host protocol violation: malformed Core Skill projection")
                }
                return .coreSkillRuntimeUpdated(envelope)
            case "core_capabilities_activated":
                guard let value = coreJSONValue(from: object),
                      let envelope = AgentCoreCapabilityActivationEnvelope.decode(from: value) else {
                    return .error("Agent Host protocol violation: malformed Core capability projection")
                }
                return .coreCapabilitiesActivated(envelope)
            case "core_permission_projection_updated":
                guard let projection = object["permission_projection"],
                      JSONSerialization.isValidJSONObject(projection),
                      let data = try? JSONSerialization.data(withJSONObject: projection),
                      let value = try? JSONDecoder().decode(AgentCorePermissionProjection.self, from: data) else {
                    return .error("Agent Host protocol violation: malformed Core permission projection")
                }
                return .corePermissionProjectionUpdated(value)
            case "core_memory_runtime_projection_updated":
                guard let projection = object["memory_runtime_projection"],
                      let value = coreJSONValue(from: projection) else {
                    return .error("Agent Host protocol violation: malformed Core memory runtime projection")
                }
                return .coreMemoryRuntimeProjectionUpdated(value)
            case "context_usage":
                guard object["protocol_version"] as? Int == 1,
                      let data = try? JSONSerialization.data(withJSONObject: object),
                      let projection = try? JSONDecoder().decode(
                        HostAgentContextUsageProjection.self,
                        from: data
                      ) else {
                    return .error("Agent Host protocol violation: malformed context usage projection")
                }
                return .contextUsageUpdated(projection)
            case "status_notice":
                // Transient Host retry / backoff notice (e.g. HTTP 429/5xx retry); not a protocol error.
                return nil
            case "permission_resolved", "user_question_resolved", "expert_reply":
                // Valid v2 Host SSE events settled durably via journal/projection.
                return nil
            case "status":
                let detail = (object["detail"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                if detail == "external_session_started" {
                    let backendID = (object["title"] as? String
                        ?? object["backend_id"] as? String
                        ?? object["execution_backend"] as? String
                        ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    let sessionID = (object["text"] as? String
                        ?? object["external_session_id"] as? String
                        ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                    if !backendID.isEmpty, !sessionID.isEmpty {
                        return .externalSessionStarted(backendID: backendID, sessionID: sessionID)
                    }
                    return nil
                }
                if detail == "context_usage_committed",
                   let data = try? JSONSerialization.data(withJSONObject: object),
                   let projection = try? JSONDecoder().decode(
                    HostAgentContextUsageProjection.self,
                    from: data
                   ) {
                    return .contextUsageUpdated(projection)
                }
                return nil
            case "error":
                if let code = (object["reason_code"] ?? object["code"]) as? String,
                   AppleMainExpertDispatchRejection(rawValue: code) != nil { return .error(code) }
                let message = (object["message"] as? String)?.trimmingCharacters(
                    in: .whitespacesAndNewlines
                )
                if let message, !message.isEmpty {
                    return .error(message)
                }
                return .error("Agent Host returned an unspecified transport error")
            default:
                break
            }
        }
        // Delegated approval is an owner-bound Host challenge, not a parent
        // Core trace. Never manufacture a trace for the child's operation.
        if object["type"] as? String == "permission_request",
           let task = object["task_id"] as? String, !task.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            guard object["protocol_version"] as? Int == hostPermissionProtocolVersion,
                  let request = permissionRequest(from: object) else {
                return .error("Invalid delegated permission challenge")
            }
            return .delegatedPermissionRequest(request)
        }
        guard let trace = AgentTraceAdapter.decodeNestedTrace(from: object) else {
            if let type = object["type"] as? String,
               !type.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
               type != "permission_request",
               type != "device_tool_request",
               object["protocol_version"] == nil {
                // Gracefully ignore unknown informational v2 Host SSE event types
                // instead of synthesizing a fatal protocol error.
                return nil
            }
            return .error("Agent Host protocol violation: event is missing Core Trace")
        }
        guard let type = object["type"] as? String else { return .trace(trace) }
        switch type {
        case "permission_request":
            guard let version = object["protocol_version"] as? Int,
                  version == hostPermissionProtocolVersion else {
                return .error("Unsupported host permission protocol version")
            }
            guard let request = permissionRequest(from: object) else {
                return .error("Invalid permission instruction metadata")
            }
            return .permissionRequest(request, trace: trace)
        case "device_tool_request":
            guard let request = deviceToolRequest(from: object) else { return nil }
            return .deviceToolRequest(request, trace: trace)
        default:
            return .trace(trace)
        }
    }

    static func coreJSONValue(from object: [String: Any]) -> AgentCoreJSONValue? {
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return try? JSONDecoder().decode(AgentCoreJSONValue.self, from: data)
    }

    static func coreJSONValue(from object: Any) -> AgentCoreJSONValue? {
        guard JSONSerialization.isValidJSONObject(object),
              let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        return try? JSONDecoder().decode(AgentCoreJSONValue.self, from: data)
    }

    nonisolated static func sseDataLineValue(_ line: String) -> String? {
        let normalized = line.hasSuffix("\r") ? String(line.dropLast()) : line
        guard normalized.hasPrefix("data:") else { return nil }
        var value = String(normalized.dropFirst(5))
        if value.first == " " {
            value.removeFirst()
        }
        return value
    }

    nonisolated static func sseFramePayload(from dataLines: [String]) -> String? {
        guard !dataLines.isEmpty else { return nil }
        let raw = dataLines
            .joined(separator: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? nil : raw
    }

    static func parseSSEPayload(_ raw: String, token: String) throws -> WebAgentStreamEvent? {
        guard raw != "[DONE]",
              let data = raw.data(using: .utf8),
              let parsed = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        let object: [String: Any]
        if parsed["type"] as? String == "encrypted" {
            object = try decryptMobileJSON(parsed, token: token)
        } else {
            object = parsed
        }
        return parseSSEObject(object)
    }

    static func isNonFatalAgentErrorMessage(_ message: String) -> Bool {
        let lowered = message.lowercased()
        return lowered.contains("reached max iterations") || lowered.contains("max iterations")
    }

    private static func reviewText(_ object: [String: Any]) -> String {
        guard let text = object["safe_review_text"] as? String, text.utf8.count <= 32_768 else { return "" }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func permissionRequest(from object: [String: Any]) -> HostAgentPermissionRequest? {
        guard let allowConversation = object["allow_conversation"] as? Bool else { return nil }
        guard let instructions = AgentPermissionInstruction.decode(object["permission_instructions"]) else { return nil }
        guard let id = object["id"] as? String, !id.isEmpty else { return nil }
        let toolName = (object["tool_name"] as? String) ?? (object["name"] as? String) ?? "tool"
        let argsPreview = reviewText(object)
        let taskID = (object["task_id"] as? String)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : $0 }
        let suggestedPrefix = (object["suggested_prefix"] as? String)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .flatMap { $0.isEmpty ? nil : $0 }
        return HostAgentPermissionRequest(
            id: id,
            allowConversation: allowConversation,
            supportsIntervention: object["supports_intervention"] as? Bool,
            toolName: toolName,
            argsPreview: argsPreview,
            match: object["match"] as? String ?? "*",
            reason: object["reason"] as? String ?? "",
            message: object["message"] as? String ?? "",
            nonce: object["nonce"] as? String,
            hostId: object["host_id"] as? String,
            clientId: object["client_id"] as? String,
            sessionId: object["session_id"] as? String,
            canonicalRunID: object["canonical_run_id"] as? String,
            expiresAt: (object["expires_at"] as? NSNumber)?.int64Value,
            protocolVersion: (object["protocol_version"] as? NSNumber)?.intValue,
            requiresHostReview: true,
            taskID: taskID,
            permissionInstructions: instructions,
            suggestedPrefix: suggestedPrefix
        )
    }

    private static func deviceToolRequest(from object: [String: Any]) -> HostDeviceToolRequest? {
        guard let id = object["id"] as? String,
              let nonce = object["nonce"] as? String,
              let hostId = object["host_id"] as? String,
              let clientId = object["client_id"] as? String,
              let sessionId = object["session_id"] as? String,
              let toolName = object["tool_name"] as? String,
              let expiresAt = (object["expires_at"] as? NSNumber)?.int64Value,
              let protocolVersion = (object["protocol_version"] as? NSNumber)?.intValue,
              let rawArguments = object["arguments"],
              JSONSerialization.isValidJSONObject(rawArguments),
              let data = try? JSONSerialization.data(withJSONObject: rawArguments),
              let arguments = try? JSONDecoder().decode(AgentCoreJSONValue.self, from: data) else {
            return nil
        }
        let argsPreview = (object["args"] as? [String: Any]).flatMap { value -> String? in
            guard let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) else { return nil }
            return String(data: data, encoding: .utf8)
        } ?? ""
        return HostDeviceToolRequest(
            id: id,
            nonce: nonce,
            hostId: hostId,
            clientId: clientId,
            sessionId: sessionId,
            toolName: toolName,
            capability: (object["capability"] as? String).flatMap(AgentCoreCapability.init(rawValue:)),
            policyDigest: object["policy_digest"] as? String,
            manifestDigest: object["manifest_digest"] as? String,
            manifestValidUntilMs: (object["manifest_valid_until_ms"] as? NSNumber)?.int64Value,
            arguments: arguments,
            argsPreview: argsPreview,
            expiresAt: expiresAt,
            protocolVersion: protocolVersion
        )
    }

    private static func hasUnsafeURLCharacters(_ value: String) -> Bool {
        value.unicodeScalars.contains { scalar in
            scalar.value <= 0x20 || scalar.value == 0x7F
        }
    }

    private static func boolish(_ value: Any?) -> Bool? {
        if let bool = value as? Bool {
            return bool
        }
        if let number = value as? NSNumber {
            if number.doubleValue == 0 {
                return false
            }
            if number.doubleValue == 1 {
                return true
            }
            return nil
        }
        if let string = value as? String {
            switch string.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "true", "1", "yes", "y", "on":
                return true
            case "false", "0", "no", "n", "off":
                return false
            default:
                return nil
            }
        }
        return nil
    }

    public static func mobileURL(baseURL: URL, path: String) -> URL {
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)
        var parts = (components?.path ?? baseURL.path)
            .split(separator: "/")
            .map(String.init)

        if let apiIndex = parts.lastIndex(of: "api") {
            parts = Array(parts.prefix(apiIndex))
        }

        components?.path = parts.isEmpty ? "" : "/" + parts.joined(separator: "/")
        let root = components?.url ?? baseURL
        var url = root
            .appendingPathComponent("api")
        for part in path.split(separator: "/") {
            url.appendPathComponent(String(part))
        }
        return url
    }

    public static func controlPlaneURL(baseURL: URL, path: String) -> URL? {
        guard var origin = URLComponents(url: baseURL, resolvingAgainstBaseURL: false),
              origin.scheme != nil,
              origin.host != nil else { return nil }
        if let absolute = URL(string: path),
           let scheme = absolute.scheme?.lowercased(),
           scheme == "http" || scheme == "https" {
            return absolute
        }
        let requested = URLComponents(string: path)
        origin.path = "/" + (requested?.path ?? path)
            .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        origin.query = requested?.query
        origin.fragment = requested?.fragment
        return origin.url
    }

    nonisolated static func encryptMobileJSON(_ payload: [String: Any], token: String) throws -> [String: Any] {
        let plaintext = try JSONSerialization.data(withJSONObject: payload)
        return try encryptMobileJSONData(plaintext, token: token)
    }

    nonisolated static func encryptMobileJSONData(_ plaintext: Data, token: String) throws -> [String: Any] {
        let key = SymmetricKey(data: Data(SHA256.hash(data: Data(token.utf8))))
        let nonce = AES.GCM.Nonce()
        let sealed = try AES.GCM.seal(plaintext, using: key, nonce: nonce, authenticating: mobileCryptoAAD)
        return [
            "v": 1,
            "alg": "AES-256-GCM",
            "nonce": base64URLEncode(Data(nonce)),
            "ciphertext": base64URLEncode(sealed.ciphertext),
            "tag": base64URLEncode(sealed.tag),
        ]
    }

    nonisolated static func unwrapMobileResponseData(_ data: Data, token: String) throws -> Data {
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw NolaError.llm(.invalidResponse(reason: "Invalid host runtime response"))
        }
        if object["type"] as? String == "encrypted" {
            let decrypted = try decryptMobileJSON(object, token: token)
            return try JSONSerialization.data(withJSONObject: decrypted)
        }
        return data
    }

    nonisolated static func decryptMobileJSON(_ envelope: [String: Any], token: String) throws -> [String: Any] {
        guard (envelope["v"] as? Int) == 1,
              (envelope["alg"] as? String) == "AES-256-GCM",
              let nonceText = envelope["nonce"] as? String,
              let ciphertextText = envelope["ciphertext"] as? String,
              let tagText = envelope["tag"] as? String else {
            throw NolaError.llm(.invalidResponse(reason: "Invalid encrypted Web bridge event"))
        }
        let nonceData = try base64URLDecode(nonceText)
        let ciphertext = try base64URLDecode(ciphertextText)
        let tag = try base64URLDecode(tagText)
        let nonce = try AES.GCM.Nonce(data: nonceData)
        let sealed = try AES.GCM.SealedBox(nonce: nonce, ciphertext: ciphertext, tag: tag)
        let key = SymmetricKey(data: Data(SHA256.hash(data: Data(token.utf8))))
        let plaintext = try AES.GCM.open(sealed, using: key, authenticating: mobileCryptoAAD)
        guard let object = try JSONSerialization.jsonObject(with: plaintext) as? [String: Any] else {
            throw NolaError.llm(.invalidResponse(reason: "Invalid encrypted Web bridge JSON"))
        }
        return object
    }

    nonisolated private static let mobileCryptoAAD = Data("nola-mobile-bridge-v1".utf8)

    static func applyMobileAuth(to request: inout URLRequest, token: String) {
        guard let url = request.url else { return }
        let timestamp = UInt64(Date().timeIntervalSince1970)
        let nonce = UUID().uuidString.lowercased()
        let method = (request.httpMethod ?? "GET").uppercased()
        let comps = URLComponents(url: url, resolvingAgainstBaseURL: false)
        let path = (comps?.percentEncodedPath ?? url.path) + (comps?.percentEncodedQuery.map { "?\($0)" } ?? "")
        let bodyDigest = SHA256.hash(data: request.httpBody ?? Data())
            .map { String(format: "%02x", $0) }
            .joined()
        let message = "v1\n\(method)\n\(path)\n\(timestamp)\n\(nonce)\n\(bodyDigest)"
        let key = SymmetricKey(data: Data(token.utf8))
        let signature = HMAC<SHA256>.authenticationCode(for: Data(message.utf8), using: key)
        request.setValue(nil, forHTTPHeaderField: "Authorization")
        request.setValue("nola-ios", forHTTPHeaderField: "X-Nola-Client")
        request.setValue(String(timestamp), forHTTPHeaderField: "X-Nola-Mobile-Timestamp")
        request.setValue(nonce, forHTTPHeaderField: "X-Nola-Mobile-Nonce")
        request.setValue(bodyDigest, forHTTPHeaderField: "X-Nola-Mobile-Body-SHA256")
        request.setValue(base64URLEncode(Data(signature)), forHTTPHeaderField: "X-Nola-Mobile-Auth")
    }

    nonisolated private static func base64URLEncode(_ data: Data) -> String {
        data.base64EncodedString()
            .replacingOccurrences(of: "+", with: "-")
            .replacingOccurrences(of: "/", with: "_")
            .replacingOccurrences(of: "=", with: "")
    }

    nonisolated private static func base64URLDecode(_ text: String) throws -> Data {
        var normalized = text
            .replacingOccurrences(of: "-", with: "+")
            .replacingOccurrences(of: "_", with: "/")
        normalized += String(repeating: "=", count: (4 - normalized.count % 4) % 4)
        guard let data = Data(base64Encoded: normalized) else {
            throw NolaError.llm(.invalidResponse(reason: "Invalid encrypted Web bridge base64"))
        }
        return data
    }

    private final class PinnedSessionCache: @unchecked Sendable {
        private let lock = NSLock()
        private var sessions: [String: URLSession] = [:]

        func session(for normalizedSHA256: String) -> URLSession {
            lock.withLock {
                if let cached = sessions[normalizedSHA256] {
                    return cached
                }
                let configuration = NolaTailcatTransport.sessionConfiguration()
                configuration.urlCache = nil
                configuration.httpCookieStorage = nil
                configuration.urlCredentialStorage = nil
                let delegate = PinnedCertificateDelegate(expectedSHA256: normalizedSHA256)
                let session = URLSession(configuration: configuration, delegate: delegate, delegateQueue: nil)
                sessions[normalizedSHA256] = session
                return session
            }
        }
    }

    private static let pinnedSessionCache = PinnedSessionCache()

    private static func makeURLSession(pinnedCertificateSHA256: String?) -> URLSession {
        guard let normalized = Config.normalizedFingerprint(pinnedCertificateSHA256) else {
            return NolaTailcatTransport.session
        }
        return pinnedSessionCache.session(for: normalized)
    }

    public static func fetchHostResource(
        from url: URL,
        token: String? = nil,
        pinnedCertificateSHA256: String? = nil
    ) async throws -> Data {
        var request = URLRequest(url: url)
        request.httpMethod = "GET"
        request.timeoutInterval = 20
        request.setValue("*/*", forHTTPHeaderField: "Accept")
        if let trimmedToken = token?.trimmingCharacters(in: .whitespacesAndNewlines),
           !trimmedToken.isEmpty {
            applyMobileAuth(to: &request, token: trimmedToken)
        }

        let session = makeURLSession(pinnedCertificateSHA256: Config.normalizedFingerprint(pinnedCertificateSHA256))

        let (data, response) = try await session.data(for: request)
        try validateHTTP(response: response, data: data)
        return data
    }

    private final class PinnedCertificateDelegate: NSObject, URLSessionDelegate {
        let expectedSHA256: String

        init(expectedSHA256: String) {
            self.expectedSHA256 = expectedSHA256
        }

        func urlSession(
            _ session: URLSession,
            didReceive challenge: URLAuthenticationChallenge,
            completionHandler: @escaping (URLSession.AuthChallengeDisposition, URLCredential?) -> Void
        ) {
            guard challenge.protectionSpace.authenticationMethod == NSURLAuthenticationMethodServerTrust,
                  let trust = challenge.protectionSpace.serverTrust,
                  let certificate = (SecTrustCopyCertificateChain(trust) as? [SecCertificate])?.first else {
                completionHandler(.performDefaultHandling, nil)
                return
            }
            let data = SecCertificateCopyData(certificate) as Data
            let actual = Data(SHA256.hash(data: data)).map { String(format: "%02X", $0) }.joined()
            if actual == expectedSHA256 {
                completionHandler(.useCredential, URLCredential(trust: trust))
            } else {
                completionHandler(.cancelAuthenticationChallenge, nil)
            }
        }
    }

    private static func validateHTTP(response: URLResponse, data: Data) throws {
        guard let http = response as? HTTPURLResponse else {
            throw NolaError.llm(.network(URLError(.badServerResponse)))
        }
        guard (200...299).contains(http.statusCode) else {
            let message = extractErrorMessage(from: data) ?? "HTTP \(http.statusCode)"
            if http.statusCode == 401 || http.statusCode == 403 {
                let format = NSLocalizedString(
                    "chat.web_host.auth_failed",
                    value: "Host authentication failed: %@",
                    comment: "Host authentication failure message"
                )
                throw NolaError.llm(.invalidInput(reason: String(format: format, message)))
            }
            throw NolaError.llm(.invalidResponse(reason: message))
        }
    }

    private static func extractErrorMessage(from data: Data) -> String? {
        guard !data.isEmpty else { return nil }
        if let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let error = object["error"] as? String { return error }
            if let detail = object["detail"] as? String { return detail }
        }
        return String(data: data.prefix(500), encoding: .utf8)
    }

    private static func decodeMobileResponseObject(_ data: Data, token: String) throws -> [String: Any]? {
        guard !data.isEmpty,
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        if object["type"] as? String == "encrypted" {
            return try decryptMobileJSON(object, token: token)
        }
        return object
    }

    private static func validateMobileHTTP(response: URLResponse, data: Data, token: String) throws {
        guard let http = response as? HTTPURLResponse else {
            throw NolaError.llm(.network(URLError(.badServerResponse)))
        }
        guard (200...299).contains(http.statusCode) else {
            let decoded = try? decodeMobileResponseObject(data, token: token)
            let errorCode = (decoded?["error"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "http_\(http.statusCode)"
            let message: String = {
                if let msg = (decoded?["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !msg.isEmpty {
                    return msg
                }
                if let detail = (decoded?["detail"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !detail.isEmpty {
                    return detail
                }
                if let err = (decoded?["error"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !err.isEmpty {
                    return err
                }
                if let text = String(data: data.prefix(500), encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty {
                    return text
                }
                return "HTTP \(http.statusCode)"
            }()
            if http.statusCode == 401 {
                let format = NSLocalizedString(
                    "chat.web_host.auth_failed",
                    value: "Host authentication failed: %@",
                    comment: "Host authentication failure message"
                )
                throw NolaError.llm(.invalidInput(reason: String(format: format, message)))
            }
            throw NolaError.llm(.providerFailure(
                code: errorCode,
                message: message,
                retryable: http.statusCode >= 500
            ))
        }
    }

    private static func friendlyHostError(_ error: Error, baseURL: URL) -> Error {
        if let tailcatMessage = NolaTailcatTransport.userFacingErrorMessage(for: error) {
            return NolaError.llm(.network(NSError(
                domain: "WebAgentProvider.Tailcat",
                code: (error as NSError).code,
                userInfo: [NSLocalizedDescriptionKey: tailcatMessage]
            )))
        }
        if case .failed(let stage) = NolaTailcatTransport.currentTransportMode(for: baseURL),
           let stageMessage = NolaTailcatTransport.userFacingMessage(forCode: stage) {
            return NolaError.llm(.network(NSError(
                domain: "WebAgentProvider.Tailcat",
                code: (error as NSError).code,
                userInfo: [NSLocalizedDescriptionKey: stageMessage]
            )))
        }
        let host = baseURL.host ?? ""
        if let urlError = error as? URLError {
            switch urlError.code {
            case .cannotConnectToHost, .cannotFindHost, .notConnectedToInternet, .networkConnectionLost:
                let target = host.isEmpty ? baseURL.absoluteString : host
                let format = NSLocalizedString(
                    "chat.web_host.connection_failed",
                    value: "Cannot connect to host %@. Open Nola on your Mac, enable device connections, and confirm both devices are on the same network.",
                    comment: "Host connection failure troubleshooting message"
                )
                return NolaError.llm(.network(NSError(
                    domain: "WebAgentProvider",
                    code: urlError.errorCode,
                    userInfo: [
                        NSLocalizedDescriptionKey: String(format: format, target)
                    ]
                )))
            case .timedOut:
                return NolaError.llm(.timeout)
            default:
                return error
            }
        }
        return error
    }
}

nonisolated public struct IOSHostWorkspaceDirectoryEntry: Decodable, Equatable, Identifiable, Sendable {
    public var id: String { path }
    public let name: String
    public let path: String
    public let is_root: Bool

    private enum CodingKeys: String, CodingKey {
        case name
        case path
        case is_root
    }

    public init(name: String, path: String, is_root: Bool) {
        self.name = name
        self.path = path
        self.is_root = is_root
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.name = try container.decode(String.self, forKey: .name)
        self.path = try container.decode(String.self, forKey: .path)
        self.is_root = decodeBoolish(container, .is_root) ?? false
    }
}

nonisolated public struct IOSHostWorkspaceDirectoryListing: Decodable, Equatable, Sendable {
    public let path: String?
    public let parent: String?
    public let entries: [IOSHostWorkspaceDirectoryEntry]
    public let shared_root_dirs: [String]
    public let default_workspace_dir: String?
    public let is_scratch_workspace: Bool
    public let recent_workspaces: [String]

    private enum CodingKeys: String, CodingKey {
        case path
        case parent
        case entries
        case shared_root_dirs
        case default_workspace_dir
        case is_scratch_workspace
        case recent_workspaces
    }

    public init(
        path: String?,
        parent: String?,
        entries: [IOSHostWorkspaceDirectoryEntry],
        shared_root_dirs: [String],
        default_workspace_dir: String?,
        is_scratch_workspace: Bool,
        recent_workspaces: [String]
    ) {
        self.path = path
        self.parent = parent
        self.entries = entries
        self.shared_root_dirs = shared_root_dirs
        self.default_workspace_dir = default_workspace_dir
        self.is_scratch_workspace = is_scratch_workspace
        self.recent_workspaces = recent_workspaces
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.path = decodeFirstNonBlankString(container, .path)
        self.parent = decodeFirstNonBlankString(container, .parent)
        self.entries = decodeLossyArray(IOSHostWorkspaceDirectoryEntry.self, from: container, forKey: .entries)
        self.shared_root_dirs = decodeLossyStringArray(container, .shared_root_dirs) ?? []
        self.default_workspace_dir = decodeFirstNonBlankString(container, .default_workspace_dir)
        self.is_scratch_workspace = decodeBoolish(container, .is_scratch_workspace) ?? false
        self.recent_workspaces = decodeLossyStringArray(container, .recent_workspaces) ?? []
    }
}

nonisolated public struct IOSHostGitHubSkillSearchResult: Decodable, Equatable, Identifiable, Sendable {
    public var id: String { repo }
    public let repo: String
    public let description: String
    public let stars: Int
    public let url: String
    public let defaultBranch: String?
    public let updatedAt: String?

    private enum CodingKeys: String, CodingKey {
        case repo
        case description
        case stars
        case url
        case defaultBranch = "default_branch"
        case updatedAt = "updated_at"
    }

    public init(
        repo: String,
        description: String = "",
        stars: Int = 0,
        url: String = "",
        defaultBranch: String? = nil,
        updatedAt: String? = nil
    ) {
        self.repo = repo
        self.description = description
        self.stars = stars
        self.url = url
        self.defaultBranch = defaultBranch
        self.updatedAt = updatedAt
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.repo = decodeString(container, .repo)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.description = decodeString(container, .description)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.stars = (try? container.decodeIfPresent(Int.self, forKey: .stars)) ?? 0
        self.url = decodeString(container, .url)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.defaultBranch = decodeFirstNonBlankString(container, .defaultBranch)
        self.updatedAt = decodeFirstNonBlankString(container, .updatedAt)
    }
}

nonisolated public struct IOSHostGitHubSkillInstallResult: Decodable, Equatable, Sendable {
    public let name: String
    public let loadName: String?
    public let description: String
    public let repo: String
    public let branch: String
    public let skillPath: String
    public let path: String?

    private enum CodingKeys: String, CodingKey {
        case name
        case loadName = "load_name"
        case description
        case repo
        case branch
        case skillPath = "skill_path"
        case path
    }

    public init(
        name: String,
        loadName: String? = nil,
        description: String = "",
        repo: String = "",
        branch: String = "",
        skillPath: String = "",
        path: String? = nil
    ) {
        self.name = name
        self.loadName = loadName
        self.description = description
        self.repo = repo
        self.branch = branch
        self.skillPath = skillPath
        self.path = path
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.name = decodeString(container, .name)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.loadName = decodeFirstNonBlankString(container, .loadName)
        self.description = decodeString(container, .description)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.repo = decodeString(container, .repo)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.branch = decodeString(container, .branch)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.skillPath = decodeString(container, .skillPath)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        self.path = decodeFirstNonBlankString(container, .path)
    }
}

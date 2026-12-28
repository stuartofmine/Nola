// SPDX-License-Identifier: AGPL-3.0-only
// Shared AES-GCM mobile bridge crypto, HMAC auth signing, lossy decoders, and shared runtime/workspace DTOs for macOS & iOS.

import CryptoKit
import Foundation

nonisolated enum AppleMobileCryptoError: Error {
    case invalidEnvelope
    case invalidBase64
}

nonisolated enum AppleMobileBridgeCrypto {
    private static let aad = Data("nola-mobile-bridge-v1".utf8)

    static func base64URLEncode(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    static func base64URLDecode(_ text: String) throws -> Data {
        var normalized = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        let remainder = normalized.count % 4
        if remainder != 0 { normalized += String(repeating: "=", count: 4 - remainder) }
        guard let data = Data(base64Encoded: normalized) else { throw AppleMobileCryptoError.invalidBase64 }
        return data
    }

    static func encryptJSON(_ payload: [String: Any], token: String) throws -> [String: Any] {
        try encryptData(JSONSerialization.data(withJSONObject: payload), token: token)
    }

    static func encryptData(_ plaintext: Data, token: String) throws -> [String: Any] {
        let key = SymmetricKey(data: Data(SHA256.hash(data: Data(token.utf8))))
        let nonce = AES.GCM.Nonce()
        let sealed = try AES.GCM.seal(plaintext, using: key, nonce: nonce, authenticating: aad)
        return ["v": 1, "alg": "AES-256-GCM", "nonce": base64URLEncode(Data(nonce)), "ciphertext": base64URLEncode(sealed.ciphertext), "tag": base64URLEncode(sealed.tag)]
    }

    static func decryptJSON(_ envelope: [String: Any], token: String) throws -> [String: Any] {
        guard (envelope["v"] as? Int) == 1, envelope["alg"] as? String == "AES-256-GCM",
              let nonceText = envelope["nonce"] as? String, let ciphertextText = envelope["ciphertext"] as? String,
              let tagText = envelope["tag"] as? String else { throw AppleMobileCryptoError.invalidEnvelope }
        let box = try AES.GCM.SealedBox(nonce: AES.GCM.Nonce(data: base64URLDecode(nonceText)), ciphertext: base64URLDecode(ciphertextText), tag: base64URLDecode(tagText))
        let plaintext = try AES.GCM.open(box, using: SymmetricKey(data: Data(SHA256.hash(data: Data(token.utf8)))), authenticating: aad)
        guard let object = try JSONSerialization.jsonObject(with: plaintext) as? [String: Any] else { throw AppleMobileCryptoError.invalidEnvelope }
        return object
    }

    static func unwrapResponseData(_ data: Data, token: String) throws -> Data {
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw AppleMobileCryptoError.invalidEnvelope }
        if object["type"] as? String == "encrypted" { return try JSONSerialization.data(withJSONObject: decryptJSON(object, token: token)) }
        return data
    }

    static func applyAuthentication(to request: inout URLRequest, token: String, clientName: String? = nil) {
        guard let url = request.url else { return }
        let timestamp = UInt64(Date().timeIntervalSince1970)
        let nonce = UUID().uuidString.lowercased()
        let comps = URLComponents(url: url, resolvingAgainstBaseURL: false)
        let path = (comps?.percentEncodedPath ?? url.path) + (comps?.percentEncodedQuery.map { "?\($0)" } ?? "")
        let bodyDigest = SHA256.hash(data: request.httpBody ?? Data()).map { String(format: "%02x", $0) }.joined()
        let method = (request.httpMethod ?? "GET").uppercased()
        let signature = HMAC<SHA256>.authenticationCode(for: Data("v1\n\(method)\n\(path)\n\(timestamp)\n\(nonce)\n\(bodyDigest)".utf8), using: SymmetricKey(data: Data(token.utf8)))
        if let clientName { request.setValue(clientName, forHTTPHeaderField: "X-Nola-Client") }
        request.setValue(String(timestamp), forHTTPHeaderField: "X-Nola-Mobile-Timestamp")
        request.setValue(nonce, forHTTPHeaderField: "X-Nola-Mobile-Nonce")
        request.setValue(bodyDigest, forHTTPHeaderField: "X-Nola-Mobile-Body-SHA256")
        request.setValue(base64URLEncode(Data(signature)), forHTTPHeaderField: "X-Nola-Mobile-Auth")
    }
}

public nonisolated struct AppleExecutionBackendUsageBucket: Hashable, Sendable, Decodable {
    public let id: String?
    public let group: String?
    public let window: String?
    public let label: String
    public let remainingPercent: Int?
    public let usedPercent: Int?
    public let resetAt: String?

    private enum CodingKeys: String, CodingKey {
        case id, group, window, label
        case remainingPercent = "remaining_percent"
        case usedPercent = "used_percent"
        case resetAt = "reset_at"
        case resetTime = "reset_time"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try? c.decodeIfPresent(String.self, forKey: .id)
        group = try? c.decodeIfPresent(String.self, forKey: .group)
        window = try? c.decodeIfPresent(String.self, forKey: .window)
        let explicitLabel = try? c.decodeIfPresent(String.self, forKey: .label)
        let fallbackParts = [group, window].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        label = explicitLabel?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty == false
            ? explicitLabel!
            : (!fallbackParts.isEmpty ? fallbackParts.joined(separator: " · ") : (id ?? ""))
        remainingPercent = (try? c.decodeIfPresent(Int.self, forKey: .remainingPercent))
            ?? (try? c.decodeIfPresent(Double.self, forKey: .remainingPercent)).map { Int($0.rounded()) }
        usedPercent = (try? c.decodeIfPresent(Int.self, forKey: .usedPercent))
            ?? (try? c.decodeIfPresent(Double.self, forKey: .usedPercent)).map { Int($0.rounded()) }
        resetAt = (try? c.decodeIfPresent(String.self, forKey: .resetAt))
            ?? (try? c.decodeIfPresent(String.self, forKey: .resetTime))
            ?? (try? c.decodeIfPresent(Int64.self, forKey: .resetAt)).map { String($0) }
    }
}

public nonisolated struct AppleExecutionBackendUsageQuota: Hashable, Sendable, Decodable {
    public let available: Bool
    public let source, planType, creditsBalance, summary, error, resetAt: String?
    public let allowed, limitReached, hasCredits, unlimited: Bool?
    public let usedPercent, remainingPercent, windowSeconds, resetAfterSeconds: Int?
    public let buckets: [AppleExecutionBackendUsageBucket]?

    private enum CodingKeys: String, CodingKey {
        case available, source, allowed, unlimited, summary, error, buckets
        case planType = "plan_type", limitReached = "limit_reached", usedPercent = "used_percent"
        case remainingPercent = "remaining_percent", windowSeconds = "window_seconds"
        case resetAfterSeconds = "reset_after_seconds", resetAt = "reset_at"
        case hasCredits = "has_credits", creditsBalance = "credits_balance"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        available = (try? c.decodeIfPresent(Bool.self, forKey: .available)) ?? false
        source = try? c.decodeIfPresent(String.self, forKey: .source)
        planType = try? c.decodeIfPresent(String.self, forKey: .planType)
        allowed = try? c.decodeIfPresent(Bool.self, forKey: .allowed)
        limitReached = try? c.decodeIfPresent(Bool.self, forKey: .limitReached)
        usedPercent = (try? c.decodeIfPresent(Int.self, forKey: .usedPercent))
            ?? (try? c.decodeIfPresent(Double.self, forKey: .usedPercent)).map { Int($0.rounded()) }
        remainingPercent = (try? c.decodeIfPresent(Int.self, forKey: .remainingPercent))
            ?? (try? c.decodeIfPresent(Double.self, forKey: .remainingPercent)).map { Int($0.rounded()) }
        windowSeconds = try? c.decodeIfPresent(Int.self, forKey: .windowSeconds)
        resetAfterSeconds = try? c.decodeIfPresent(Int.self, forKey: .resetAfterSeconds)
        if let str = try? c.decodeIfPresent(String.self, forKey: .resetAt) {
            resetAt = str
        } else if let ts = try? c.decodeIfPresent(Int64.self, forKey: .resetAt) {
            resetAt = ISO8601DateFormatter().string(from: Date(timeIntervalSince1970: TimeInterval(ts)))
        } else {
            resetAt = nil
        }
        hasCredits = try? c.decodeIfPresent(Bool.self, forKey: .hasCredits)
        unlimited = try? c.decodeIfPresent(Bool.self, forKey: .unlimited)
        creditsBalance = try? c.decodeIfPresent(String.self, forKey: .creditsBalance)
        summary = try? c.decodeIfPresent(String.self, forKey: .summary)
        error = try? c.decodeIfPresent(String.self, forKey: .error)
        buckets = try? c.decodeIfPresent([AppleExecutionBackendUsageBucket].self, forKey: .buckets)
    }
}

nonisolated enum AppleRemoteHostRuntimeURL {
    static func executionBackendsUsage(base: URL, backendID: String?, refresh: Bool) -> URL {
        guard var components = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return base }
        var queryItems: [URLQueryItem] = []
        if let trimmed = backendID?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty {
            queryItems.append(URLQueryItem(name: "backend_id", value: trimmed))
        }
        if refresh { queryItems.append(URLQueryItem(name: "refresh", value: "true")) }
        if !queryItems.isEmpty { components.queryItems = queryItems }
        return components.url ?? base
    }

    static func conversationEndpoint(base: URL, conversationID: String, endpoint: String) -> URL? {
        let trimmed = conversationID.trimmingCharacters(in: .whitespacesAndNewlines)
        let allowed = CharacterSet.urlPathAllowed.subtracting(CharacterSet(charactersIn: "/"))
        guard !trimmed.isEmpty, trimmed != ".", trimmed != "..",
              let encoded = trimmed.addingPercentEncoding(withAllowedCharacters: allowed),
              var components = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return nil }
        components.percentEncodedPath += "/\(encoded)/\(endpoint)"
        return components.url
    }
}

private nonisolated struct AppleDiscardedDecodable: Decodable {}
private nonisolated struct AppleLossyDecodedArray<Element: Decodable>: Decodable {
    let elements: [Element]
    init(from decoder: Decoder) throws {
        var container = try decoder.unkeyedContainer()
        var decoded: [Element] = []
        while !container.isAtEnd {
            if let element = try? container.decode(Element.self) { decoded.append(element) }
            else { _ = try? container.decode(AppleDiscardedDecodable.self) }
        }
        self.elements = decoded
    }
}

private nonisolated struct AppleInstallCommandItem: Decodable {
    let command: String
    private enum CodingKeys: String, CodingKey { case command }
    init(from decoder: Decoder) throws {
        if let single = try? decoder.singleValueContainer(),
           let text = try? single.decode(String.self) {
            self.command = text
            return
        }
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.command = try container.decode(String.self, forKey: .command)
    }
}

nonisolated enum AppleLossyDecoding {
    static func array<Element: Decodable, Key: CodingKey>(_ type: Element.Type, from container: KeyedDecodingContainer<Key>, forKey key: Key) -> [Element] {
        (try? container.decode(AppleLossyDecodedArray<Element>.self, forKey: key).elements) ?? []
    }
    static func installCommands<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> [String] {
        array(AppleInstallCommandItem.self, from: container, forKey: key)
            .map { $0.command.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
    }
    static func stringArray<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> [String]? {
        let values = array(String.self, from: container, forKey: key).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        return values.isEmpty ? nil : values
    }
    static func string<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> String? {
        if let v = try? container.decodeIfPresent(String.self, forKey: key) { return v }
        if let v = try? container.decodeIfPresent(Int.self, forKey: key) { return String(v) }
        if let v = try? container.decodeIfPresent(Double.self, forKey: key) { return String(v) }
        if let v = try? container.decodeIfPresent(Bool.self, forKey: key) { return v ? "true" : "false" }
        return nil
    }
    static func firstNonBlankString<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ keys: Key...) -> String? {
        for key in keys { if let v = string(container, key), !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return v } }
        return nil
    }
    static func boolish<Key: CodingKey>(_ container: KeyedDecodingContainer<Key>, _ key: Key) -> Bool? {
        if let v = try? container.decodeIfPresent(Bool.self, forKey: key) { return v }
        if let v = try? container.decodeIfPresent(Int.self, forKey: key) { return v == 0 ? false : (v == 1 ? true : nil) }
        if let v = try? container.decodeIfPresent(Double.self, forKey: key) { return v == 0 ? false : (v == 1 ? true : nil) }
        if let v = try? container.decodeIfPresent(String.self, forKey: key) { return boolish(from: v) }
        return nil
    }
    static func boolish(from value: Any?) -> Bool? {
        if let b = value as? Bool { return b }
        if let n = value as? NSNumber { return n.doubleValue == 0 ? false : (n.doubleValue == 1 ? true : nil) }
        if let s = value as? String {
            switch s.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
            case "true", "1", "yes", "y", "on": return true
            case "false", "0", "no", "n", "off": return false
            default: return nil
            }
        }
        return nil
    }
}

public nonisolated struct AppleExecutionBackendCapabilities: Hashable, Sendable, Decodable {
    public let streamsText, streamsReasoning, streamsTools, supportsResume, supportsCancel, supportsPermissionBridge: Bool
    public var streams_text: Bool { streamsText }; public var streams_reasoning: Bool { streamsReasoning }
    public var streams_tools: Bool { streamsTools }; public var supports_resume: Bool { supportsResume }
    public var supports_cancel: Bool { supportsCancel }; public var supports_permission_bridge: Bool { supportsPermissionBridge }
    private enum CodingKeys: String, CodingKey {
        case streamsText = "streams_text", streamsReasoning = "streams_reasoning", streamsTools = "streams_tools"
        case supportsResume = "supports_resume", supportsCancel = "supports_cancel", supportsPermissionBridge = "supports_permission_bridge"
    }
    public init(streamsText: Bool = false, streamsReasoning: Bool = false, streamsTools: Bool = false, supportsResume: Bool = false, supportsCancel: Bool = false, supportsPermissionBridge: Bool = false) {
        self.streamsText = streamsText; self.streamsReasoning = streamsReasoning; self.streamsTools = streamsTools
        self.supportsResume = supportsResume; self.supportsCancel = supportsCancel; self.supportsPermissionBridge = supportsPermissionBridge
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        streamsText = (try? c.decodeIfPresent(Bool.self, forKey: .streamsText)) ?? false
        streamsReasoning = (try? c.decodeIfPresent(Bool.self, forKey: .streamsReasoning)) ?? false
        streamsTools = (try? c.decodeIfPresent(Bool.self, forKey: .streamsTools)) ?? false
        supportsResume = (try? c.decodeIfPresent(Bool.self, forKey: .supportsResume)) ?? false
        supportsCancel = (try? c.decodeIfPresent(Bool.self, forKey: .supportsCancel)) ?? false
        supportsPermissionBridge = (try? c.decodeIfPresent(Bool.self, forKey: .supportsPermissionBridge)) ?? false
    }
}

public nonisolated struct AppleExecutionBackendModel: Identifiable, Hashable, Sendable, Decodable {
    public let id, displayName: String
    public let providerID, defaultReasoningEffort: String?
    public let reasoningEfforts: [String]
    public let contextWindow: Int?
    public var display_name: String { displayName }; public var provider_id: String? { providerID }
    public var reasoning_efforts: [String]? { reasoningEfforts.isEmpty ? nil : reasoningEfforts }
    public var default_reasoning_effort: String? { defaultReasoningEffort }; public var context_window: Int? { contextWindow }
    private enum CodingKeys: String, CodingKey {
        case id, displayName = "display_name", providerID = "provider_id"
        case reasoningEfforts = "reasoning_efforts", defaultReasoningEffort = "default_reasoning_effort", contextWindow = "context_window"
    }
    public init(id: String, displayName: String, providerID: String? = nil, reasoningEfforts: [String] = [], defaultReasoningEffort: String? = nil, contextWindow: Int? = nil) {
        self.id = id; self.displayName = displayName; self.providerID = providerID
        self.reasoningEfforts = reasoningEfforts; self.defaultReasoningEffort = defaultReasoningEffort; self.contextWindow = contextWindow
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let id = try c.decode(String.self, forKey: .id)
        self.init(
            id: id, displayName: (try? c.decodeIfPresent(String.self, forKey: .displayName)) ?? id,
            providerID: try? c.decodeIfPresent(String.self, forKey: .providerID),
            reasoningEfforts: (try? c.decodeIfPresent([String].self, forKey: .reasoningEfforts)) ?? [],
            defaultReasoningEffort: try? c.decodeIfPresent(String.self, forKey: .defaultReasoningEffort),
            contextWindow: try? c.decodeIfPresent(Int.self, forKey: .contextWindow)
        )
    }
}

public nonisolated struct AppleRemoteWorkspaceDirectoryEntry: Identifiable, Codable, Hashable, Sendable {
    public var id: String { path }
    public let name, path: String
    public let isRoot: Bool
    public var is_root: Bool { isRoot }
    private enum CodingKeys: String, CodingKey { case name, path, isRoot = "is_root" }
    public init(name: String, path: String, isRoot: Bool) { self.name = name; self.path = path; self.isRoot = isRoot }
    public init(name: String, path: String, is_root: Bool) { self.init(name: name, path: path, isRoot: is_root) }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name); path = try c.decode(String.self, forKey: .path)
        isRoot = AppleLossyDecoding.boolish(c, .isRoot) ?? false
    }
}

public nonisolated struct AppleRemoteWorkspaceDirectoryListing: Codable, Equatable, Sendable {
    public let path, parent: String?
    public let entries: [AppleRemoteWorkspaceDirectoryEntry]
    public let sharedRootDirs, recentWorkspaces: [String]
    public let defaultWorkspaceDir: String
    public let isScratchWorkspace: Bool
    public var shared_root_dirs: [String] { sharedRootDirs }
    public var default_workspace_dir: String? { defaultWorkspaceDir.isEmpty ? nil : defaultWorkspaceDir }
    public var is_scratch_workspace: Bool { isScratchWorkspace }
    public var recent_workspaces: [String] { recentWorkspaces }
    private enum CodingKeys: String, CodingKey {
        case path, parent, entries
        case sharedRootDirs = "shared_root_dirs", defaultWorkspaceDir = "default_workspace_dir"
        case isScratchWorkspace = "is_scratch_workspace", recentWorkspaces = "recent_workspaces"
    }
    public init(path: String?, parent: String?, entries: [AppleRemoteWorkspaceDirectoryEntry], sharedRootDirs: [String], defaultWorkspaceDir: String, isScratchWorkspace: Bool, recentWorkspaces: [String]) {
        self.path = path; self.parent = parent; self.entries = entries; self.sharedRootDirs = sharedRootDirs
        self.defaultWorkspaceDir = defaultWorkspaceDir; self.isScratchWorkspace = isScratchWorkspace; self.recentWorkspaces = recentWorkspaces
    }
    public init(path: String?, parent: String?, entries: [AppleRemoteWorkspaceDirectoryEntry], shared_root_dirs: [String], default_workspace_dir: String?, is_scratch_workspace: Bool, recent_workspaces: [String]) {
        self.init(path: path, parent: parent, entries: entries, sharedRootDirs: shared_root_dirs, defaultWorkspaceDir: default_workspace_dir ?? "", isScratchWorkspace: is_scratch_workspace, recentWorkspaces: recent_workspaces)
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        path = AppleLossyDecoding.firstNonBlankString(c, .path); parent = AppleLossyDecoding.firstNonBlankString(c, .parent)
        entries = AppleLossyDecoding.array(AppleRemoteWorkspaceDirectoryEntry.self, from: c, forKey: .entries)
        sharedRootDirs = AppleLossyDecoding.stringArray(c, .sharedRootDirs) ?? []
        defaultWorkspaceDir = AppleLossyDecoding.firstNonBlankString(c, .defaultWorkspaceDir) ?? ""
        isScratchWorkspace = AppleLossyDecoding.boolish(c, .isScratchWorkspace) ?? false
        recentWorkspaces = AppleLossyDecoding.stringArray(c, .recentWorkspaces) ?? []
    }
}

public nonisolated struct AppleUIQueueHead: Decodable, Sendable {
    public var submission_text: String? = nil
    public let command_id, kind: String
    public let user_message_id, lease_owner: String?
    public let lease_until_ms: Int64?
    public func isValid() -> Bool {
        !command_id.isEmpty && (lease_owner == nil) == (lease_until_ms == nil)
            && ["user_input", "active_submission", "permission_policy", "task_terminal", "task_guidance"].contains(kind)
    }
}

// SPDX-License-Identifier: Apache-2.0
// Unified Apple Remote Host HTTP/SSE/E2EE/Paired-Read transport & API client shared by macOS & iOS.

import Foundation

nonisolated enum AppleRemoteHostURL {
    static func apiURL(baseURL: URL, path: String) -> URL { build(baseURL: baseURL, prefixComponents: ["api"], path: path) }
    static func mobileBridgeURL(baseURL: URL, path: String) -> URL { build(baseURL: baseURL, prefixComponents: ["api", "mobile"], path: path) }
    static func endpointURL(baseURL: URL, path: String, useMobilePrefix: Bool) -> URL { useMobilePrefix ? mobileBridgeURL(baseURL: baseURL, path: path) : apiURL(baseURL: baseURL, path: path) }

    private static func build(baseURL: URL, prefixComponents: [String], path: String) -> URL {
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)
        var parts = (components?.path ?? baseURL.path).split(separator: "/").map(String.init)
        if let i = parts.lastIndex(of: "api") { parts = Array(parts.prefix(i)) } else if parts.last == "v1" { parts.removeLast() }
        components?.path = parts.isEmpty ? "" : "/" + parts.joined(separator: "/")
        var url = components?.url ?? baseURL
        for c in prefixComponents { url.appendPathComponent(c) }
        for c in path.split(separator: "/") { url.appendPathComponent(String(c)) }
        return url
    }

    static func controlPlaneURL(baseURL: URL, path: String) -> URL? {
        guard var origin = URLComponents(url: baseURL, resolvingAgainstBaseURL: false), origin.scheme != nil, origin.host != nil else { return nil }
        if let abs = URL(string: path), let s = abs.scheme?.lowercased(), s == "http" || s == "https" { return abs }
        let req = URLComponents(string: path)
        origin.path = "/" + (req?.path ?? path).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        origin.query = req?.query; origin.fragment = req?.fragment; return origin.url
    }

    static func hostSettingsURL(baseURL: URL, useMobilePrefix: Bool, modelsOnly: Bool = false) -> URL {
        let base = endpointURL(baseURL: baseURL, path: "agent/settings", useMobilePrefix: useMobilePrefix)
        guard modelsOnly, var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return base }
        c.queryItems = [URLQueryItem(name: "view", value: "models")]; return c.url ?? base
    }

    private static func ipv4Octets(_ host: String) -> [Int]? {
        let parts = host.split(separator: ".").compactMap { Int($0) }
        return parts.count == 4 && parts.allSatisfy({ (0...255).contains($0) }) ? parts : nil
    }
    static func isLoopbackHost(_ host: String) -> Bool {
        let h = host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        return ["localhost", "localhost.localdomain", "::1", "0:0:0:0:0:0:0:1"].contains(h) || h.hasSuffix(".localhost") || ipv4Octets(h)?[0] == 127
    }
    static func isTailcatCGNAT(_ host: String) -> Bool { ipv4Octets(host).map { $0[0] == 100 && (64...127).contains($0[1]) } ?? false }
    static func isPrivateLANIPv4(_ host: String) -> Bool { ipv4Octets(host).map { $0[0] == 10 || ($0[0] == 172 && (16...31).contains($0[1])) || ($0[0] == 192 && $0[1] == 168) } ?? false }
}

nonisolated enum AppleRemoteHostClientError: Error, Sendable {
    case invalidURL, invalidEnvelope, invalidResponse(String), http(status: Int, message: String), budgetExceeded(String)
}

nonisolated struct AppleRemoteHostEndpoint: @unchecked Sendable {
    let baseURL: URL; let token, clientName: String; let useMobilePrefix: Bool; let session: URLSession
    init(baseURL: URL, token: String, clientName: String, useMobilePrefix: Bool, session: URLSession = NolaTailcatTransport.session) {
        self.baseURL = baseURL; self.token = token; self.clientName = clientName; self.useMobilePrefix = useMobilePrefix; self.session = session
    }
    func url(path: String, useMobilePrefix override: Bool? = nil) -> URL { AppleRemoteHostURL.endpointURL(baseURL: baseURL, path: path, useMobilePrefix: override ?? useMobilePrefix) }
}

nonisolated enum ApplePairedReadEnvelope: Equatable, Sendable { case result, sourceProjection, goalControl, agentRooms }

/// A queue operation must use the same execution host as the conversation.
nonisolated protocol AppleLocalQueue: Sendable {
    func conversationRuntimeSnapshot(conversationID: String) throws -> AppleConversationRuntimeSnapshot
    func enqueueConversationMessage(conversationID: String, content: String, mode: String) throws -> AppleConversationQueueResponse
    func steerQueuedMessageNow(conversationID: String, itemID: String) throws -> AppleConversationQueueResponse
    func removeQueuedMessage(conversationID: String, itemID: String) throws -> AppleConversationQueueResponse
}

nonisolated enum AppleConversationQueue: Sendable {
    case local(any AppleLocalQueue)
    case remote(AppleRemoteHostEndpoint)
    case unavailable

    enum Action: Sendable {
        case enqueue(String), steer(String), remove(String)
    }

    func load(_ id: String) async throws -> [AppleQueuedMessageItem] {
        switch self {
        case .local(let runtime):
            return try await Task.detached(priority: .utility) {
                try runtime.conversationRuntimeSnapshot(conversationID: id).queuedMessages
            }.value
        case .remote(let endpoint):
            return try await AppleRemoteHostAPI.fetchConversationRuntimeSnapshot(endpoint: endpoint, conversationID: id).queuedMessages
        case .unavailable: throw AppleRemoteHostClientError.invalidURL
        }
    }

    func apply(_ action: Action, to id: String) async throws -> AppleConversationQueueResponse {
        switch self {
        case .local(let runtime):
            return try await Task.detached(priority: .userInitiated) {
                switch action {
                case .enqueue(let text): return try runtime.enqueueConversationMessage(conversationID: id, content: text, mode: "queue")
                case .steer(let item): return try runtime.steerQueuedMessageNow(conversationID: id, itemID: item)
                case .remove(let item): return try runtime.removeQueuedMessage(conversationID: id, itemID: item)
                }
            }.value
        case .remote(let endpoint):
            guard var url = AppleRemoteHostRuntimeURL.conversationEndpoint(
                base: endpoint.url(path: "chat/conversations", useMobilePrefix: false),
                conversationID: id, endpoint: "queue"
            ) else { throw AppleRemoteHostClientError.invalidURL }
            var body: [String: String]? = [:]
            switch action {
            case .enqueue(let text): body = ["content": text, "mode": "queue"]
            case .steer(let item), .remove(let item):
                guard !item.isEmpty, item != ".", item != "..", !item.contains("/") else { throw AppleRemoteHostClientError.invalidURL }
                url.appendPathComponent(item)
                if case .steer = action { url.appendPathComponent("steer") } else { body = nil }
            }
            return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationQueueResponse.self, endpoint: endpoint,
                url: url, method: body == nil ? "DELETE" : "POST", jsonBody: body, encryptBody: true)
        case .unavailable: throw AppleRemoteHostClientError.invalidURL
        }
    }
}

nonisolated enum AppleRemoteHostHTTP {
    static func extractOptionalErrorMessage(from data: Data) -> String? {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        return ["message", "error", "detail"].lazy.compactMap { obj[$0] as? String }.first { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }
    static func extractErrorMessage(from data: Data, fallbackMaxBytes: Int = 1_000) -> String {
        extractOptionalErrorMessage(from: data) ?? String(decoding: data.prefix(fallbackMaxBytes), as: UTF8.self)
    }
    static func decodeMobileResponseObject(_ data: Data, token: String) throws -> [String: Any] {
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw AppleRemoteHostClientError.invalidResponse("Invalid JSON response") }
        guard root["type"] as? String == "encrypted" else { return root }
        do { return try AppleMobileBridgeCrypto.decryptJSON(root, token: token) } catch { throw AppleRemoteHostClientError.invalidEnvelope }
    }

    static func makeRequest(
        url: URL, method: String = "GET", token: String, clientName: String,
        timeout: TimeInterval = AppleRemoteHostTimeoutPreference.currentSeconds, accept: String = "application/json",
        jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false,
        mobileCryptoHeader: Bool = true, clearAuthorizationHeader: Bool = false
    ) throws -> URLRequest {
        var req = URLRequest(url: url); req.httpMethod = method; req.timeoutInterval = timeout; req.setValue(accept, forHTTPHeaderField: "Accept")
        if let jsonBody {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            let obj: Any = (encryptBody && !token.isEmpty) ? try AppleMobileBridgeCrypto.encryptJSON(jsonBody, token: token) : jsonBody
            req.httpBody = try JSONSerialization.data(withJSONObject: obj)
            if encryptBody && !token.isEmpty { req.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto") }
        } else if let rawBodyData {
            req.setValue("application/json", forHTTPHeaderField: "Content-Type")
            if encryptBody && !token.isEmpty {
                req.httpBody = try JSONSerialization.data(withJSONObject: AppleMobileBridgeCrypto.encryptData(rawBodyData, token: token))
                req.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
            } else { req.httpBody = rawBodyData }
        }
        if mobileCryptoHeader && !token.isEmpty { req.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto") }
        if clearAuthorizationHeader { req.setValue(nil, forHTTPHeaderField: "Authorization") }
        AppleMobileBridgeCrypto.applyAuthentication(to: &req, token: token, clientName: clientName); return req
    }

    static func send(_ request: URLRequest, session: URLSession, token: String? = nil, acceptedStatusCodes: Set<Int>? = nil) async throws -> (Data, HTTPURLResponse) {
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else { throw AppleRemoteHostClientError.invalidResponse("Non-HTTP response") }
        guard acceptedStatusCodes?.contains(http.statusCode) ?? (200...299).contains(http.statusCode) else {
            let msg: String
            if let token, !token.isEmpty, let dec = try? decodeMobileResponseObject(data, token: token),
               let err = (dec["message"] as? String) ?? (dec["error"] as? String), !err.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { msg = err }
            else { msg = extractErrorMessage(from: data) }
            throw AppleRemoteHostClientError.http(status: http.statusCode, message: msg)
        }
        return (data, http)
    }

    private static func sendForEndpoint(_ ep: AppleRemoteHostEndpoint, url: URL, method: String, timeout: TimeInterval,
                                        jsonBody: [String: Any]?, rawBodyData: Data?, encryptBody: Bool, mobileCryptoHeader: Bool) async throws -> Data {
        let req = try makeRequest(url: url, method: method, token: ep.token, clientName: ep.clientName, timeout: timeout, jsonBody: jsonBody,
                                  rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader, clearAuthorizationHeader: ep.clientName == "nola-ios")
        return try await send(req, session: ep.session, token: ep.token).0
    }

    static func sendJSONObject(endpoint: AppleRemoteHostEndpoint, url: URL, method: String = "GET", timeout: TimeInterval = AppleRemoteHostTimeoutPreference.currentSeconds,
                               jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false, mobileCryptoHeader: Bool = true) async throws -> [String: Any] {
        try decodeMobileResponseObject(try await sendForEndpoint(endpoint, url: url, method: method, timeout: timeout, jsonBody: jsonBody, rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader), token: endpoint.token)
    }

    static func sendDecodable<T: Decodable>(_ type: T.Type, endpoint: AppleRemoteHostEndpoint, url: URL, method: String = "GET", timeout: TimeInterval = 30,
                                            jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false, mobileCryptoHeader: Bool = true) async throws -> T {
        let data = try await sendForEndpoint(endpoint, url: url, method: method, timeout: timeout, jsonBody: jsonBody, rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader)
        let unwrapped: Data
        do { unwrapped = try AppleMobileBridgeCrypto.unwrapResponseData(data, token: endpoint.token) } catch { throw AppleRemoteHostClientError.invalidResponse("Invalid encrypted response") }
        return try AppleJSONCodec.decoder.decode(T.self, from: unwrapped)
    }

    static func decodePairedReadResponse<Result: Decodable & Sendable>(data: Data, httpStatusCode: Int, token: String, expectedHostID: String, envelope: ApplePairedReadEnvelope, acceptedStatusCodes: Set<Int>? = nil) throws -> Result {
        let statusOK = acceptedStatusCodes?.contains(httpStatusCode) ?? (200...299).contains(httpStatusCode)
        guard let rawEnvelope = try JSONSerialization.jsonObject(with: data) as? [String: Any], rawEnvelope["type"] as? String == "encrypted" else {
            if !statusOK { throw AppleRemoteHostClientError.http(status: httpStatusCode, message: extractErrorMessage(from: data)) }
            throw AppleRemoteHostClientError.invalidEnvelope
        }
        let object: [String: Any]
        do { object = try AppleMobileBridgeCrypto.decryptJSON(rawEnvelope, token: token) } catch { throw AppleRemoteHostClientError.invalidEnvelope }
        guard statusOK else { throw AppleRemoteHostClientError.http(status: httpStatusCode, message: (object["error"] as? String) ?? (object["message"] as? String) ?? "Journal request failed") }
        guard object[envelope == .agentRooms ? "host_id" : "source_host_id"] as? String == expectedHostID else { throw AppleRemoteHostClientError.invalidResponse("Source Host mismatch") }
        let result: Any
        switch envelope {
        case .result: guard let value = object["result"] else { throw AppleRemoteHostClientError.invalidResponse("Missing result field") }; result = value
        case .sourceProjection, .agentRooms: result = object
        case .goalControl: var c = object; if httpStatusCode == 202 { c["controlPending"] = true; c["authoritative"] = false }; result = c
        }
        return try AppleJSONCodec.decoder.decode(Result.self, from: JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed]))
    }

    static func safeReviewText(from object: [String: Any]) -> String {
        guard let text = object["safe_review_text"] as? String, text.utf8.count <= 32_768 else { return "" }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func collectBoundedBytes<Bytes: AsyncSequence>(_ bytes: Bytes, limit: Int) async throws -> Data where Bytes.Element == UInt8 {
        var data = Data()
        for try await byte in bytes { guard data.count < limit else { throw AppleRemoteHostClientError.budgetExceeded("Paired response exceeds budget") }; data.append(byte) }
        return data
    }
}

nonisolated enum AppleV2StreamEventPayload {
    case sessionStarted(sessionID: String, model: String), streamReset, textDelta(String), reasoningDelta(String)
    case toolStarted(callID: String, name: String), toolFinished(callID: String, name: String, isError: Bool, summary: String)
    case compacted(summary: String), uiSurface(snapshot: Any?), expertReply(expertName: String, content: String)
    case permissionRequested(requestID: String, tool: String, reason: String, allowSessionGrant: Bool, arguments: Any?, preview: String, target: String, suggestedPrefix: String?)
    case userQuestion(requestID: String, question: String, options: [String]), turnCompleted(sessionID: String, finalText: String)

    static func decode(_ o: [String: Any], defaultConversationID: String = "") -> Self? {
        guard let type = o["type"] as? String else { return nil }
        switch type {
        case "session_started": return .sessionStarted(sessionID: (o["session_id"] as? String) ?? defaultConversationID, model: (o["model"] as? String) ?? "")
        case "stream_reset": return .streamReset
        case "text_delta": return .textDelta((o["delta"] as? String) ?? "")
        case "reasoning_delta": return .reasoningDelta((o["delta"] as? String) ?? "")
        case "tool_started": return .toolStarted(callID: (o["call_id"] as? String) ?? "", name: (o["name"] as? String) ?? "tool")
        case "tool_finished": return .toolFinished(callID: (o["call_id"] as? String) ?? "", name: (o["name"] as? String) ?? "tool", isError: (o["is_error"] as? Bool) ?? false, summary: (o["summary"] as? String) ?? "")
        case "compacted":
            let exp = (o["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let sum = (exp?.isEmpty == false) ? exp! : (o["tokens_before"] != nil && o["tokens_after"] != nil) ? "Context compacted (\(o["tokens_before"]!) → \(o["tokens_after"]!) tokens)" : o["tokens_after"].map { "Context compacted (\($0) tokens)" } ?? "Context compacted"
            return .compacted(summary: sum)
        case "ui_surface": return .uiSurface(snapshot: o["snapshot"])
        case "expert_reply", "room_reply":
            let p = (o["reply"] as? [String: Any]) ?? o
            let raw = ["expert_name", "expertName", "name"].compactMap { (p[$0] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? ""
            return .expertReply(expertName: raw.isEmpty ? "Expert" : raw, content: (p["content"] as? String) ?? (p["text"] as? String) ?? (p["reply"] as? String) ?? "")
        case "permission_requested":
            let pfx = (o["suggested_prefix"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return .permissionRequested(requestID: (o["request_id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
                tool: (o["tool"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "tool", reason: (o["reason"] as? String) ?? "",
                allowSessionGrant: o["allow_session_grant"] as? Bool == true, arguments: o["arguments"], preview: AppleRemoteHostHTTP.safeReviewText(from: o),
                target: (o["target_preview"] as? String) ?? "", suggestedPrefix: pfx?.isEmpty == false ? pfx : nil)
        case "user_question": return .userQuestion(requestID: (o["request_id"] as? String) ?? "", question: (o["question"] as? String) ?? "", options: (o["options"] as? [String]) ?? [])
        case "turn_completed" where o["protocol_version"] == nil: return .turnCompleted(sessionID: (o["session_id"] as? String) ?? defaultConversationID, finalText: (o["final_text"] as? String) ?? "")
        default: return nil
        }
    }
}

nonisolated struct AppleUISubmissionWireResponse<JSONValue: JournalJSONValue>: Decodable, Sendable { let status: String; let receipt: AppleUIInteractionReceipt<JSONValue>?; let message: String? }
nonisolated struct AppleCancelQueuedUIResult: Decodable, Sendable { let cancelled: Bool; let command_id: String }

nonisolated enum ApplePairedUIRequests {
    struct ExpertRooms<JSONValue: Encodable>: Encodable { let expected_host_id: String; let expected_source_store_epoch: String?; let command: JSONValue }
    struct QueueHead: Encodable { let expected_host_id, expected_source_store_epoch, conversation_id, client_id: String }
    struct CancelQueue: Encodable { let expected_host_id, expected_source_store_epoch, conversation_id, client_id, command_id, request_digest: String }
    struct ListSurfaces: Encodable { let expected_host_id, expected_source_store_epoch, conversation_id: String }
    struct PreviewSurface<JSONValue: JournalJSONValue>: Encodable { let expected_host_id: String; let identity: AppleUISurfaceIdentity; let expected_surface_revision: UInt64; let edits: [AppleUIEdit<JSONValue>]; let draft_generation: UInt64 }
    struct SurfaceChanges: Encodable { let expected_host_id: String; let identity: AppleUISurfaceIdentity; let base_revision: UInt64? }
    struct SurfaceRevision: Encodable { let expected_host_id: String; let identity: AppleUISurfaceIdentity; let revision: UInt64 }
    struct SubmitInteraction<JSONValue: JournalJSONValue>: Encodable { let expected_host_id, client_id: String; let input: AppleUISubmission<JSONValue> }
}

nonisolated enum AppleRemoteHostAPI {
    private struct ExecutionBackendsUsageResponse<Backend: Decodable>: Decodable {
        let backends: [Backend]; private enum CodingKeys: String, CodingKey { case backends }
        init(from decoder: Decoder) throws { backends = (try? decoder.container(keyedBy: CodingKeys.self).decodeIfPresent([Backend].self, forKey: .backends)) ?? [] }
    }

    static func fetchExecutionBackendsUsage<Backend: Decodable>(endpoint: AppleRemoteHostEndpoint, backendID: String? = nil, refresh: Bool = false, timeout: TimeInterval = 25) async throws -> [Backend] {
        let url = AppleRemoteHostRuntimeURL.executionBackendsUsage(base: endpoint.url(path: "execution-backends/usage", useMobilePrefix: false), backendID: backendID, refresh: refresh)
        return try await AppleRemoteHostHTTP.sendDecodable(ExecutionBackendsUsageResponse<Backend>.self, endpoint: endpoint, url: url, timeout: timeout).backends
    }

    static func fetchConversationRuntimeSnapshot(endpoint: AppleRemoteHostEndpoint, conversationID: String, timeout: TimeInterval = 20) async throws -> AppleConversationRuntimeSnapshot {
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(base: endpoint.url(path: "chat/conversations", useMobilePrefix: false), conversationID: conversationID, endpoint: "runtime-snapshot") else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationRuntimeSnapshot.self, endpoint: endpoint, url: url, timeout: timeout)
    }

    static func patchConversationControlState(endpoint: AppleRemoteHostEndpoint, conversationID: String, patch: AppleConversationControlPatch, timeout: TimeInterval = 20) async throws -> AppleConversationRuntimeSnapshot {
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(base: endpoint.url(path: "chat/conversations", useMobilePrefix: false), conversationID: conversationID, endpoint: "runtime-state") else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationRuntimeSnapshot.self, endpoint: endpoint, url: url, method: "PATCH", timeout: timeout, rawBodyData: try AppleJSONCodec.encoder.encode(patch), encryptBody: true)
    }

    static func fetchWorkspaceDirectories(endpoint: AppleRemoteHostEndpoint, path: String? = nil, timeout: TimeInterval = 30) async throws -> AppleRemoteWorkspaceDirectoryListing {
        var c = URLComponents(url: endpoint.url(path: "workspace/directories"), resolvingAgainstBaseURL: false)
        if let t = path?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty { c?.queryItems = [URLQueryItem(name: "path", value: t)] }
        guard let url = c?.url else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleRemoteWorkspaceDirectoryListing.self, endpoint: endpoint, url: url, timeout: timeout)
    }

    static func updateConversationWorkspace(endpoint: AppleRemoteHostEndpoint, conversationID: String, workspaceRoot: String, requireResolvedNonEmpty: Bool = false, timeout: TimeInterval = 30) async throws -> (workspaceRoot: String, isScratch: Bool) {
        let id = conversationID.trimmingCharacters(in: .whitespacesAndNewlines); guard !id.isEmpty else { throw AppleRemoteHostClientError.invalidURL }
        let obj = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: endpoint, url: endpoint.url(path: "chat/conversations/\(id)/workspace"), method: "PATCH", timeout: timeout,
                                                               jsonBody: ["workspace_root": requireResolvedNonEmpty ? workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines) : workspaceRoot], encryptBody: true)
        let resolved = (obj["workspace_root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        if requireResolvedNonEmpty {
            guard let resolved, !resolved.isEmpty else { throw AppleRemoteHostClientError.invalidResponse("Missing workspace_root in response") }
            return (resolved, obj["is_scratch_workspace"] as? Bool ?? false)
        }
        return (resolved?.isEmpty == false ? resolved! : workspaceRoot, obj["is_scratch_workspace"] as? Bool ?? false)
    }

    static func requestWebManagementURL(endpoint: AppleRemoteHostEndpoint, target: String = "/settings#channels", timeout: TimeInterval = 30) async throws -> URL {
        let obj = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: endpoint, url: endpoint.url(path: "web-handoff"), method: "POST", timeout: timeout, jsonBody: ["target": target], encryptBody: true)
        guard let path = obj["path"] as? String, let url = AppleRemoteHostURL.controlPlaneURL(baseURL: endpoint.baseURL, path: path) else { throw AppleRemoteHostClientError.invalidResponse("Host browser handoff did not include a valid path") }
        return url
    }

    static func fetchSettingsObject(endpoint: AppleRemoteHostEndpoint, modelsOnly: Bool = false, timeout: TimeInterval = 20) async throws -> [String: Any] {
        try await AppleRemoteHostHTTP.sendJSONObject(endpoint: endpoint, url: AppleRemoteHostURL.hostSettingsURL(baseURL: endpoint.baseURL, useMobilePrefix: endpoint.useMobilePrefix, modelsOnly: modelsOnly), timeout: timeout, mobileCryptoHeader: false)
    }

    private static func v2Post(endpoint: AppleRemoteHostEndpoint, path: String, jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil) async throws -> Data {
        let req = try AppleRemoteHostHTTP.makeRequest(url: endpoint.url(path: path), method: "POST", token: endpoint.token, clientName: endpoint.clientName, jsonBody: jsonBody, rawBodyData: rawBodyData,
                                                      encryptBody: !endpoint.token.isEmpty, mobileCryptoHeader: !endpoint.token.isEmpty, clearAuthorizationHeader: endpoint.clientName == "nola-ios")
        return try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token).0
    }

    static func v2RespondPermission(endpoint: AppleRemoteHostEndpoint, conversationID: String, requestID: String, allow: Bool, scope: String = "once") async throws {
        _ = try await v2Post(endpoint: endpoint, path: "chat/conversations/\(conversationID)/permission", jsonBody: ["request_id": requestID, "allow": allow, "scope": scope])
    }
    static func v2RespondUserInput(endpoint: AppleRemoteHostEndpoint, conversationID: String, requestID: String, answer: String?) async throws {
        var body: [String: Any] = ["request_id": requestID]; if let answer { body["answer"] = answer }
        _ = try await v2Post(endpoint: endpoint, path: "chat/conversations/\(conversationID)/user-input", jsonBody: body)
    }
    static func v2SubmitUiInteractionData(endpoint: AppleRemoteHostEndpoint, conversationID: String, interactionData: Data) async throws -> Data {
        let data = try await v2Post(endpoint: endpoint, path: "chat/conversations/\(conversationID)/ui-interactions", rawBodyData: interactionData)
        if !endpoint.token.isEmpty, let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any], root["type"] as? String == "encrypted" {
            return try JSONSerialization.data(withJSONObject: AppleMobileBridgeCrypto.decryptJSON(root, token: endpoint.token))
        }
        return data
    }
    static func v2ListUiSurfacesRaw(endpoint: AppleRemoteHostEndpoint, conversationID: String) async throws -> [[String: Any]] {
        let req = try AppleRemoteHostHTTP.makeRequest(url: endpoint.url(path: "chat/conversations/\(conversationID)/ui-surfaces"), method: "GET", token: endpoint.token, clientName: endpoint.clientName, mobileCryptoHeader: false, clearAuthorizationHeader: endpoint.clientName == "nola-ios")
        let (data, _) = try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token)
        guard let raw = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [] }
        let root = (raw["type"] as? String == "encrypted" && !endpoint.token.isEmpty) ? try AppleMobileBridgeCrypto.decryptJSON(raw, token: endpoint.token) : raw
        return ((root["surfaces"] as? [Any]) ?? (root["result"] as? [Any]) ?? []).compactMap { guard let d = $0 as? [String: Any], (d["phase"] as? String)?.lowercased() != "deleted" else { return nil }; return d }
    }

    static func evaluateUISubmissionResponse<JSONValue: Codable & Equatable & Sendable>(status: String, receipt: AppleUIInteractionReceipt<JSONValue>?, message: String?, input: AppleUISubmission<JSONValue>, mismatchMessage: String, rejectedDefault: String, unknownDefault: String) -> AppleUISubmissionOutcome<JSONValue> {
        switch status {
        case "committed":
            guard let receipt, receipt.snapshot.identity == input.interaction.identity, receipt.snapshot.revision > input.interaction.expected_surface_revision,
                  receipt.snapshot.revision - input.interaction.expected_surface_revision == 1, receipt.queued_submission_id == nil || receipt.queued_submission_id == input.submission_id else { return .unknown(mismatchMessage) }
            return .committed(receipt)
        case "rejected", "conflict": return .rejected(message ?? rejectedDefault)
        default: return .unknown(message ?? unknownDefault)
        }
    }
}

nonisolated struct AppleSSELineFramer: Sendable {
    private var bytes = Data()
    mutating func append(_ byte: UInt8) -> String? { guard byte == 0x0A else { bytes.append(byte); return nil }; defer { bytes.removeAll(keepingCapacity: true) }; return String(decoding: bytes, as: UTF8.self) }
    mutating func finish() -> String? { guard !bytes.isEmpty else { return nil }; defer { bytes.removeAll(keepingCapacity: true) }; return String(decoding: bytes, as: UTF8.self) }
}

nonisolated enum AppleSSEFrameParser {
    static func dataLineValue(_ line: String) -> String? {
        let norm = line.hasSuffix("\r") ? String(line.dropLast()) : line
        guard norm.hasPrefix("data:") else { return nil }
        var v = String(norm.dropFirst(5)); if v.first == " " { v.removeFirst() }; return v
    }
    static func framePayload(from dataLines: [String]) -> String? {
        guard !dataLines.isEmpty else { return nil }
        let raw = dataLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? nil : raw
    }
    static func decodeJSONFrame(_ raw: String, token: String) throws -> [String: Any]? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "[DONE]" else { return nil }
        guard let data = trimmed.data(using: .utf8), let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw AppleRemoteHostClientError.invalidResponse("Invalid SSE JSON frame") }
        guard parsed["type"] as? String == "encrypted" else { return parsed }
        do { return try AppleMobileBridgeCrypto.decryptJSON(parsed, token: token) } catch { throw AppleRemoteHostClientError.invalidEnvelope }
    }
    static func consumeFrames<Bytes: AsyncSequence>(bytes: Bytes, onFrame: (String) async throws -> Bool) async throws where Bytes.Element == UInt8 {
        var framer = AppleSSELineFramer(); var dataLines: [String] = []
        func flush() async throws -> Bool {
            guard !dataLines.isEmpty else { return false }
            let payload = framePayload(from: dataLines); dataLines.removeAll(keepingCapacity: true)
            guard let payload else { return false }; return try await onFrame(payload)
        }
        func handleLine(_ line: String) async throws -> Bool {
            let t = line.trimmingCharacters(in: .whitespacesAndNewlines)
            if t.isEmpty { return try await flush() }
            if t.hasPrefix(":") { return false }
            if let v = dataLineValue(line) { dataLines.append(v) }
            return false
        }
        for try await byte in bytes { try Task.checkCancellation(); if let line = framer.append(byte), try await handleLine(line) { return } }
        if let trailing = framer.finish(), try await handleLine(trailing) { return }
        _ = try await flush()
    }
}

nonisolated struct AppleBotContextRead: Encodable, Sendable {
    let type = "bot_context_get"
    let conversation_id: String
}

nonisolated struct AppleBotContextResponse: Decodable, Sendable {
    struct Snapshot: Decodable, Sendable {
        let text: String
        let estimated_tokens, memory_tokens, memory_budget: Int
        let truncated, unreadable: [String]
    }
    let context: Snapshot?

    static func remote(_ endpoint: AppleRemoteHostEndpoint, conversationID: String) async throws -> Self {
        let url = endpoint.url(path: "bots/context/latest", useMobilePrefix: false)
            .appending(queryItems: [URLQueryItem(name: "conversation_id", value: conversationID)])
        return try await AppleRemoteHostHTTP.sendDecodable(Self.self, endpoint: endpoint, url: url, timeout: 20)
    }
}

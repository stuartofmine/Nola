// SPDX-License-Identifier: Apache-2.0
// Unified Apple Remote Host HTTP/SSE/E2EE/Paired-Read transport & API client shared by macOS & iOS.

import Foundation

nonisolated enum AppleRemoteHostURL {
    static func apiURL(baseURL: URL, path: String) -> URL { build(baseURL: baseURL, prefixComponents: ["api"], path: path) }
    static func mobileBridgeURL(baseURL: URL, path: String) -> URL { build(baseURL: baseURL, prefixComponents: ["api", "mobile"], path: path) }
    static func endpointURL(baseURL: URL, path: String, useMobilePrefix: Bool) -> URL {
        useMobilePrefix ? mobileBridgeURL(baseURL: baseURL, path: path) : apiURL(baseURL: baseURL, path: path)
    }

    private static func build(baseURL: URL, prefixComponents: [String], path: String) -> URL {
        var components = URLComponents(url: baseURL, resolvingAgainstBaseURL: false)
        var parts = (components?.path ?? baseURL.path).split(separator: "/").map(String.init)
        if let apiIndex = parts.lastIndex(of: "api") { parts = Array(parts.prefix(apiIndex)) }
        else if parts.last == "v1" { parts.removeLast() }
        components?.path = parts.isEmpty ? "" : "/" + parts.joined(separator: "/")
        var url = components?.url ?? baseURL
        for component in prefixComponents { url.appendPathComponent(component) }
        for component in path.split(separator: "/") { url.appendPathComponent(String(component)) }
        return url
    }

    static func controlPlaneURL(baseURL: URL, path: String) -> URL? {
        guard var origin = URLComponents(url: baseURL, resolvingAgainstBaseURL: false), origin.scheme != nil, origin.host != nil else { return nil }
        if let absolute = URL(string: path), let scheme = absolute.scheme?.lowercased(), scheme == "http" || scheme == "https" { return absolute }
        let requested = URLComponents(string: path)
        origin.path = "/" + (requested?.path ?? path).trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        origin.query = requested?.query
        origin.fragment = requested?.fragment
        return origin.url
    }

    static func hostSettingsURL(baseURL: URL, useMobilePrefix: Bool, modelsOnly: Bool = false) -> URL {
        let base = endpointURL(baseURL: baseURL, path: "agent/settings", useMobilePrefix: useMobilePrefix)
        guard modelsOnly, var components = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return base }
        components.queryItems = [URLQueryItem(name: "view", value: "models")]
        return components.url ?? base
    }

    static func isLoopbackHost(_ host: String) -> Bool {
        let h = host.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
        if h == "localhost" || h == "localhost.localdomain" || h == "::1" || h == "0:0:0:0:0:0:0:1" || h.hasSuffix(".localhost") { return true }
        let parts = h.split(separator: ".").compactMap { Int($0) }
        return parts.count == 4 && parts[0] == 127 && parts.allSatisfy { (0...255).contains($0) }
    }

    static func isTailcatCGNAT(_ host: String) -> Bool {
        let parts = host.split(separator: ".").compactMap { Int($0) }
        return parts.count == 4 && parts[0] == 100 && (64...127).contains(parts[1]) && parts.allSatisfy { (0...255).contains($0) }
    }

    static func isPrivateLANIPv4(_ host: String) -> Bool {
        let parts = host.split(separator: ".").compactMap { Int($0) }
        guard parts.count == 4, parts.allSatisfy({ (0...255).contains($0) }) else { return false }
        return parts[0] == 10 || (parts[0] == 172 && (16...31).contains(parts[1])) || (parts[0] == 192 && parts[1] == 168)
    }
}

nonisolated enum AppleRemoteHostClientError: Error, Sendable {
    case invalidURL, invalidEnvelope
    case invalidResponse(String)
    case http(status: Int, message: String)
    case budgetExceeded(String)
}

nonisolated struct AppleRemoteHostEndpoint: @unchecked Sendable {
    let baseURL: URL
    let token, clientName: String
    let useMobilePrefix: Bool
    let session: URLSession

    init(baseURL: URL, token: String, clientName: String, useMobilePrefix: Bool, session: URLSession = NolaTailcatTransport.session) {
        self.baseURL = baseURL; self.token = token; self.clientName = clientName
        self.useMobilePrefix = useMobilePrefix; self.session = session
    }

    func url(path: String, useMobilePrefix override: Bool? = nil) -> URL {
        AppleRemoteHostURL.endpointURL(baseURL: baseURL, path: path, useMobilePrefix: override ?? useMobilePrefix)
    }
}

nonisolated enum ApplePairedReadEnvelope: Equatable, Sendable {
    case result, sourceProjection, goalControl, agentRooms
}

nonisolated enum AppleRemoteHostHTTP {
    static func extractOptionalErrorMessage(from data: Data) -> String? {
        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        for key in ["message", "error", "detail"] {
            if let text = obj[key] as? String, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return text }
        }
        return nil
    }

    static func extractErrorMessage(from data: Data, fallbackMaxBytes: Int = 1_000) -> String {
        extractOptionalErrorMessage(from: data) ?? String(decoding: data.prefix(fallbackMaxBytes), as: UTF8.self)
    }

    static func decodeMobileResponseObject(_ data: Data, token: String) throws -> [String: Any] {
        guard let root = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw AppleRemoteHostClientError.invalidResponse("Invalid JSON response")
        }
        if root["type"] as? String == "encrypted" {
            do { return try AppleMobileBridgeCrypto.decryptJSON(root, token: token) }
            catch { throw AppleRemoteHostClientError.invalidEnvelope }
        }
        return root
    }

    static func makeRequest(
        url: URL, method: String = "GET", token: String, clientName: String, timeout: TimeInterval = AppleRemoteHostTimeoutPreference.currentSeconds,
        accept: String = "application/json", jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil,
        encryptBody: Bool = false, mobileCryptoHeader: Bool = true, clearAuthorizationHeader: Bool = false
    ) throws -> URLRequest {
        var request = URLRequest(url: url)
        request.httpMethod = method
        request.timeoutInterval = timeout
        request.setValue(accept, forHTTPHeaderField: "Accept")
        if let jsonBody {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            if encryptBody && !token.isEmpty {
                request.httpBody = try JSONSerialization.data(withJSONObject: AppleMobileBridgeCrypto.encryptJSON(jsonBody, token: token))
                request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
            } else {
                request.httpBody = try JSONSerialization.data(withJSONObject: jsonBody)
            }
        } else if let rawBodyData {
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            if encryptBody && !token.isEmpty {
                request.httpBody = try JSONSerialization.data(withJSONObject: AppleMobileBridgeCrypto.encryptData(rawBodyData, token: token))
                request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto")
            } else {
                request.httpBody = rawBodyData
            }
        }
        if mobileCryptoHeader && !token.isEmpty { request.setValue("aes-gcm-v1", forHTTPHeaderField: "X-Nola-Mobile-Crypto") }
        if clearAuthorizationHeader { request.setValue(nil, forHTTPHeaderField: "Authorization") }
        AppleMobileBridgeCrypto.applyAuthentication(to: &request, token: token, clientName: clientName)
        return request
    }

    static func send(_ request: URLRequest, session: URLSession, token: String? = nil, acceptedStatusCodes: Set<Int>? = nil) async throws -> (Data, HTTPURLResponse) {
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else { throw AppleRemoteHostClientError.invalidResponse("Non-HTTP response") }
        guard acceptedStatusCodes?.contains(http.statusCode) ?? (200...299).contains(http.statusCode) else {
            let message: String
            if let token, !token.isEmpty, let decrypted = try? decodeMobileResponseObject(data, token: token),
               let err = (decrypted["message"] as? String) ?? (decrypted["error"] as? String),
               !err.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { message = err }
            else { message = extractErrorMessage(from: data) }
            throw AppleRemoteHostClientError.http(status: http.statusCode, message: message)
        }
        return (data, http)
    }

    static func sendJSONObject(
        endpoint: AppleRemoteHostEndpoint, url: URL, method: String = "GET", timeout: TimeInterval = AppleRemoteHostTimeoutPreference.currentSeconds,
        jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false, mobileCryptoHeader: Bool = true
    ) async throws -> [String: Any] {
        let req = try makeRequest(
            url: url, method: method, token: endpoint.token, clientName: endpoint.clientName, timeout: timeout,
            jsonBody: jsonBody, rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader,
            clearAuthorizationHeader: endpoint.clientName == "nola-ios"
        )
        let (data, _) = try await send(req, session: endpoint.session, token: endpoint.token)
        return try decodeMobileResponseObject(data, token: endpoint.token)
    }

    static func sendDecodable<T: Decodable>(
        _ type: T.Type, endpoint: AppleRemoteHostEndpoint, url: URL, method: String = "GET", timeout: TimeInterval = 30,
        jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false, mobileCryptoHeader: Bool = true
    ) async throws -> T {
        let req = try makeRequest(
            url: url, method: method, token: endpoint.token, clientName: endpoint.clientName, timeout: timeout,
            jsonBody: jsonBody, rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader,
            clearAuthorizationHeader: endpoint.clientName == "nola-ios"
        )
        let (data, _) = try await send(req, session: endpoint.session, token: endpoint.token)
        let unwrapped: Data
        do { unwrapped = try AppleMobileBridgeCrypto.unwrapResponseData(data, token: endpoint.token) }
        catch { throw AppleRemoteHostClientError.invalidResponse("Invalid encrypted response") }
        return try JSONDecoder().decode(T.self, from: unwrapped)
    }

    static func decodePairedReadResponse<Result: Decodable & Sendable>(
        data: Data, httpStatusCode: Int, token: String, expectedHostID: String,
        envelope: ApplePairedReadEnvelope, acceptedStatusCodes: Set<Int>? = nil
    ) throws -> Result {
        let statusOK = acceptedStatusCodes?.contains(httpStatusCode) ?? (200...299).contains(httpStatusCode)
        guard let rawEnvelope = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              rawEnvelope["type"] as? String == "encrypted" else {
            if !statusOK { throw AppleRemoteHostClientError.http(status: httpStatusCode, message: extractErrorMessage(from: data)) }
            throw AppleRemoteHostClientError.invalidEnvelope
        }
        let object: [String: Any]
        do { object = try AppleMobileBridgeCrypto.decryptJSON(rawEnvelope, token: token) }
        catch { throw AppleRemoteHostClientError.invalidEnvelope }
        guard statusOK else {
            throw AppleRemoteHostClientError.http(status: httpStatusCode, message: (object["error"] as? String) ?? (object["message"] as? String) ?? "Journal request failed")
        }
        guard object[envelope == .agentRooms ? "host_id" : "source_host_id"] as? String == expectedHostID else {
            throw AppleRemoteHostClientError.invalidResponse("Source Host mismatch")
        }
        let result: Any
        switch envelope {
        case .result:
            guard let value = object["result"] else { throw AppleRemoteHostClientError.invalidResponse("Missing result field") }
            result = value
        case .sourceProjection, .agentRooms: result = object
        case .goalControl:
            var control = object
            if httpStatusCode == 202 { control["controlPending"] = true; control["authoritative"] = false }
            result = control
        }
        return try JSONDecoder().decode(Result.self, from: JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed]))
    }

    static func safeReviewText(from object: [String: Any]) -> String {
        guard let text = object["safe_review_text"] as? String, text.utf8.count <= 32_768 else { return "" }
        return text.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func collectBoundedBytes<Bytes: AsyncSequence>(_ bytes: Bytes, limit: Int) async throws -> Data where Bytes.Element == UInt8 {
        var data = Data()
        for try await byte in bytes {
            guard data.count < limit else { throw AppleRemoteHostClientError.budgetExceeded("Paired response exceeds budget") }
            data.append(byte)
        }
        return data
    }
}

nonisolated enum AppleV2StreamEventPayload {
    case sessionStarted(sessionID: String, model: String)
    case streamReset
    case textDelta(String)
    case reasoningDelta(String)
    case toolStarted(callID: String, name: String)
    case toolFinished(callID: String, name: String, isError: Bool, summary: String)
    case compacted(summary: String)
    case uiSurface(snapshot: Any?)
    case expertReply(expertName: String, content: String)
    case permissionRequested(requestID: String, tool: String, reason: String, allowSessionGrant: Bool, arguments: Any?, preview: String, target: String, suggestedPrefix: String?)
    case userQuestion(requestID: String, question: String, options: [String])
    case turnCompleted(sessionID: String, finalText: String)

    static func decode(_ object: [String: Any], defaultConversationID: String = "") -> Self? {
        guard let type = object["type"] as? String else { return nil }
        switch type {
        case "session_started":
            return .sessionStarted(sessionID: (object["session_id"] as? String) ?? defaultConversationID, model: (object["model"] as? String) ?? "")
        case "stream_reset":
            return .streamReset
        case "text_delta":
            return .textDelta((object["delta"] as? String) ?? "")
        case "reasoning_delta":
            return .reasoningDelta((object["delta"] as? String) ?? "")
        case "tool_started":
            return .toolStarted(callID: (object["call_id"] as? String) ?? "", name: (object["name"] as? String) ?? "tool")
        case "tool_finished":
            return .toolFinished(callID: (object["call_id"] as? String) ?? "", name: (object["name"] as? String) ?? "tool", isError: (object["is_error"] as? Bool) ?? false, summary: (object["summary"] as? String) ?? "")
        case "compacted":
            let explicit = (object["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            let summary: String
            if let explicit, !explicit.isEmpty { summary = explicit }
            else if let before = object["tokens_before"], let after = object["tokens_after"] { summary = "Context compacted (\(before) → \(after) tokens)" }
            else if let after = object["tokens_after"] { summary = "Context compacted (\(after) tokens)" }
            else { summary = "Context compacted" }
            return .compacted(summary: summary)
        case "ui_surface":
            return .uiSurface(snapshot: object["snapshot"])
        case "expert_reply", "room_reply":
            let payload = (object["reply"] as? [String: Any]) ?? object
            let rawName = ["expert_name", "expertName", "name"].compactMap { (payload[$0] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) }.first { !$0.isEmpty } ?? ""
            let content = (payload["content"] as? String) ?? (payload["text"] as? String) ?? (payload["reply"] as? String) ?? ""
            return .expertReply(expertName: rawName.isEmpty ? "Expert" : rawName, content: content)
        case "permission_requested":
            let rawPrefix = (object["suggested_prefix"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
            return .permissionRequested(
                requestID: (object["request_id"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "",
                tool: (object["tool"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? "tool",
                reason: (object["reason"] as? String) ?? "",
                allowSessionGrant: object["allow_session_grant"] as? Bool == true,
                arguments: object["arguments"],
                preview: AppleRemoteHostHTTP.safeReviewText(from: object),
                target: (object["target_preview"] as? String) ?? "",
                suggestedPrefix: rawPrefix?.isEmpty == false ? rawPrefix : nil
            )
        case "user_question":
            return .userQuestion(requestID: (object["request_id"] as? String) ?? "", question: (object["question"] as? String) ?? "", options: (object["options"] as? [String]) ?? [])
        case "turn_completed" where object["protocol_version"] == nil:
            return .turnCompleted(sessionID: (object["session_id"] as? String) ?? defaultConversationID, finalText: (object["final_text"] as? String) ?? "")
        default:
            return nil
        }
    }
}

nonisolated struct AppleUISubmissionWireResponse<JSONValue: JournalJSONValue>: Decodable, Sendable {
    let status: String
    let receipt: AppleUIInteractionReceipt<JSONValue>?
    let message: String?
}

nonisolated struct AppleCancelQueuedUIResult: Decodable, Sendable {
    let cancelled: Bool
    let command_id: String
}

nonisolated enum ApplePairedUIRequests {
    struct ExpertRooms<JSONValue: Encodable>: Encodable { let expected_host_id: String; let expected_source_store_epoch: String?; let command: JSONValue }
    struct QueueHead: Encodable { let expected_host_id: String; let expected_source_store_epoch: String; let conversation_id: String; let client_id: String }
    struct CancelQueue: Encodable { let expected_host_id: String; let expected_source_store_epoch: String; let conversation_id: String; let client_id: String; let command_id: String; let request_digest: String }
    struct ListSurfaces: Encodable { let expected_host_id: String; let expected_source_store_epoch: String; let conversation_id: String }
    struct PreviewSurface<JSONValue: JournalJSONValue>: Encodable {
        let expected_host_id: String; let identity: AppleUISurfaceIdentity; let expected_surface_revision: UInt64
        let edits: [AppleUIEdit<JSONValue>]; let draft_generation: UInt64
    }
    struct SurfaceChanges: Encodable { let expected_host_id: String; let identity: AppleUISurfaceIdentity; let base_revision: UInt64? }
    struct SurfaceRevision: Encodable { let expected_host_id: String; let identity: AppleUISurfaceIdentity; let revision: UInt64 }
    struct SubmitInteraction<JSONValue: JournalJSONValue>: Encodable {
        let expected_host_id: String; let client_id: String; let input: AppleUISubmission<JSONValue>
    }
}

nonisolated enum AppleRemoteHostAPI {
    private struct ExecutionBackendsUsageResponse<Backend: Decodable>: Decodable {
        let backends: [Backend]
        private enum CodingKeys: String, CodingKey { case backends }
        init(from decoder: Decoder) throws {
            backends = (try? decoder.container(keyedBy: CodingKeys.self).decodeIfPresent([Backend].self, forKey: .backends)) ?? []
        }
    }

    static func fetchExecutionBackendsUsage<Backend: Decodable>(
        endpoint: AppleRemoteHostEndpoint, backendID: String? = nil, refresh: Bool = false, timeout: TimeInterval = 25
    ) async throws -> [Backend] {
        let url = AppleRemoteHostRuntimeURL.executionBackendsUsage(base: endpoint.url(path: "execution-backends/usage", useMobilePrefix: false), backendID: backendID, refresh: refresh)
        return try await AppleRemoteHostHTTP.sendDecodable(ExecutionBackendsUsageResponse<Backend>.self, endpoint: endpoint, url: url, timeout: timeout).backends
    }

    static func fetchConversationRuntimeSnapshot(endpoint: AppleRemoteHostEndpoint, conversationID: String, timeout: TimeInterval = 20) async throws -> AppleConversationRuntimeSnapshot {
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(base: endpoint.url(path: "chat/conversations", useMobilePrefix: false), conversationID: conversationID, endpoint: "runtime-snapshot") else {
            throw AppleRemoteHostClientError.invalidURL
        }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationRuntimeSnapshot.self, endpoint: endpoint, url: url, timeout: timeout)
    }

    static func patchConversationControlState(endpoint: AppleRemoteHostEndpoint, conversationID: String, patch: AppleConversationControlPatch, timeout: TimeInterval = 20) async throws -> AppleConversationRuntimeSnapshot {
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(base: endpoint.url(path: "chat/conversations", useMobilePrefix: false), conversationID: conversationID, endpoint: "runtime-state") else {
            throw AppleRemoteHostClientError.invalidURL
        }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationRuntimeSnapshot.self, endpoint: endpoint, url: url, method: "PATCH", timeout: timeout, rawBodyData: try JSONEncoder().encode(patch), encryptBody: true)
    }

    static func fetchWorkspaceDirectories(endpoint: AppleRemoteHostEndpoint, path: String? = nil, timeout: TimeInterval = 30) async throws -> AppleRemoteWorkspaceDirectoryListing {
        var components = URLComponents(url: endpoint.url(path: "workspace/directories"), resolvingAgainstBaseURL: false)
        if let trimmed = path?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty { components?.queryItems = [URLQueryItem(name: "path", value: trimmed)] }
        guard let url = components?.url else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleRemoteWorkspaceDirectoryListing.self, endpoint: endpoint, url: url, timeout: timeout)
    }

    static func updateConversationWorkspace(endpoint: AppleRemoteHostEndpoint, conversationID: String, workspaceRoot: String, requireResolvedNonEmpty: Bool = false, timeout: TimeInterval = 30) async throws -> (workspaceRoot: String, isScratch: Bool) {
        let trimmedID = conversationID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedID.isEmpty else { throw AppleRemoteHostClientError.invalidURL }
        let object = try await AppleRemoteHostHTTP.sendJSONObject(
            endpoint: endpoint, url: endpoint.url(path: "chat/conversations/\(trimmedID)/workspace"), method: "PATCH",
            timeout: timeout, jsonBody: ["workspace_root": requireResolvedNonEmpty ? workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines) : workspaceRoot], encryptBody: true
        )
        let resolved = (object["workspace_root"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        if requireResolvedNonEmpty {
            guard let resolved, !resolved.isEmpty else { throw AppleRemoteHostClientError.invalidResponse("Missing workspace_root in response") }
            return (workspaceRoot: resolved, isScratch: object["is_scratch_workspace"] as? Bool ?? false)
        }
        return (workspaceRoot: (resolved?.isEmpty == false ? resolved! : workspaceRoot), isScratch: object["is_scratch_workspace"] as? Bool ?? false)
    }

    static func requestWebManagementURL(endpoint: AppleRemoteHostEndpoint, target: String = "/settings#channels", timeout: TimeInterval = 30) async throws -> URL {
        let object = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: endpoint, url: endpoint.url(path: "web-handoff"), method: "POST", timeout: timeout, jsonBody: ["target": target], encryptBody: true)
        guard let path = object["path"] as? String, let managementURL = AppleRemoteHostURL.controlPlaneURL(baseURL: endpoint.baseURL, path: path) else {
            throw AppleRemoteHostClientError.invalidResponse("Host browser handoff did not include a valid path")
        }
        return managementURL
    }

    static func fetchSettingsObject(endpoint: AppleRemoteHostEndpoint, modelsOnly: Bool = false, timeout: TimeInterval = 20) async throws -> [String: Any] {
        try await AppleRemoteHostHTTP.sendJSONObject(
            endpoint: endpoint,
            url: AppleRemoteHostURL.hostSettingsURL(baseURL: endpoint.baseURL, useMobilePrefix: endpoint.useMobilePrefix, modelsOnly: modelsOnly),
            timeout: timeout, mobileCryptoHeader: false
        )
    }

    static func v2RespondPermission(endpoint: AppleRemoteHostEndpoint, conversationID: String, requestID: String, allow: Bool, scope: String = "once") async throws {
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint.url(path: "chat/conversations/\(conversationID)/permission"), method: "POST", token: endpoint.token, clientName: endpoint.clientName,
            jsonBody: ["request_id": requestID, "allow": allow, "scope": scope], encryptBody: !endpoint.token.isEmpty,
            mobileCryptoHeader: !endpoint.token.isEmpty, clearAuthorizationHeader: endpoint.clientName == "nola-ios"
        )
        _ = try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token)
    }

    static func v2RespondUserInput(endpoint: AppleRemoteHostEndpoint, conversationID: String, requestID: String, answer: String?) async throws {
        var body: [String: Any] = ["request_id": requestID]
        if let answer { body["answer"] = answer }
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint.url(path: "chat/conversations/\(conversationID)/user-input"), method: "POST", token: endpoint.token, clientName: endpoint.clientName,
            jsonBody: body, encryptBody: !endpoint.token.isEmpty, mobileCryptoHeader: !endpoint.token.isEmpty, clearAuthorizationHeader: endpoint.clientName == "nola-ios"
        )
        _ = try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token)
    }

    static func v2SubmitUiInteractionData(endpoint: AppleRemoteHostEndpoint, conversationID: String, interactionData: Data) async throws -> Data {
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint.url(path: "chat/conversations/\(conversationID)/ui-interactions"), method: "POST", token: endpoint.token, clientName: endpoint.clientName,
            rawBodyData: interactionData, encryptBody: !endpoint.token.isEmpty, mobileCryptoHeader: !endpoint.token.isEmpty, clearAuthorizationHeader: endpoint.clientName == "nola-ios"
        )
        let (data, _) = try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token)
        if !endpoint.token.isEmpty, let root = try? JSONSerialization.jsonObject(with: data) as? [String: Any], root["type"] as? String == "encrypted" {
            return try JSONSerialization.data(withJSONObject: AppleMobileBridgeCrypto.decryptJSON(root, token: endpoint.token))
        }
        return data
    }

    static func v2ListUiSurfacesRaw(endpoint: AppleRemoteHostEndpoint, conversationID: String) async throws -> [[String: Any]] {
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint.url(path: "chat/conversations/\(conversationID)/ui-surfaces"), method: "GET", token: endpoint.token, clientName: endpoint.clientName,
            mobileCryptoHeader: false, clearAuthorizationHeader: endpoint.clientName == "nola-ios"
        )
        let (data, _) = try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token)
        guard let raw = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [] }
        let root = (raw["type"] as? String == "encrypted" && !endpoint.token.isEmpty) ? try AppleMobileBridgeCrypto.decryptJSON(raw, token: endpoint.token) : raw
        let rawSurfaces = (root["surfaces"] as? [Any]) ?? (root["result"] as? [Any]) ?? []
        return rawSurfaces.compactMap { item in
            guard let dict = item as? [String: Any], (dict["phase"] as? String)?.lowercased() != "deleted" else { return nil }
            return dict
        }
    }

    static func evaluateUISubmissionResponse<JSONValue: Codable & Equatable & Sendable>(
        status: String, receipt: AppleUIInteractionReceipt<JSONValue>?, message: String?, input: AppleUISubmission<JSONValue>,
        mismatchMessage: String, rejectedDefault: String, unknownDefault: String
    ) -> AppleUISubmissionOutcome<JSONValue> {
        switch status {
        case "committed":
            guard let receipt, receipt.snapshot.identity == input.interaction.identity,
                  receipt.snapshot.revision > input.interaction.expected_surface_revision,
                  receipt.snapshot.revision - input.interaction.expected_surface_revision == 1,
                  receipt.queued_submission_id == nil || receipt.queued_submission_id == input.submission_id else { return .unknown(mismatchMessage) }
            return .committed(receipt)
        case "rejected", "conflict": return .rejected(message ?? rejectedDefault)
        default: return .unknown(message ?? unknownDefault)
        }
    }
}

nonisolated struct AppleSSELineFramer: Sendable {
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

nonisolated enum AppleSSEFrameParser {
    static func dataLineValue(_ line: String) -> String? {
        let normalized = line.hasSuffix("\r") ? String(line.dropLast()) : line
        guard normalized.hasPrefix("data:") else { return nil }
        var value = String(normalized.dropFirst(5))
        if value.first == " " { value.removeFirst() }
        return value
    }

    static func framePayload(from dataLines: [String]) -> String? {
        guard !dataLines.isEmpty else { return nil }
        let raw = dataLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
        return raw.isEmpty ? nil : raw
    }

    static func decodeJSONFrame(_ raw: String, token: String) throws -> [String: Any]? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "[DONE]" else { return nil }
        guard let data = trimmed.data(using: .utf8), let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            throw AppleRemoteHostClientError.invalidResponse("Invalid SSE JSON frame")
        }
        if parsed["type"] as? String == "encrypted" {
            do { return try AppleMobileBridgeCrypto.decryptJSON(parsed, token: token) }
            catch { throw AppleRemoteHostClientError.invalidEnvelope }
        }
        return parsed
    }

    static func consumeFrames<Bytes: AsyncSequence>(bytes: Bytes, onFrame: (String) async throws -> Bool) async throws where Bytes.Element == UInt8 {
        var framer = AppleSSELineFramer()
        var dataLines: [String] = []
        func flush() async throws -> Bool {
            guard !dataLines.isEmpty else { return false }
            let payload = framePayload(from: dataLines); dataLines.removeAll(keepingCapacity: true)
            guard let payload else { return false }
            return try await onFrame(payload)
        }
        func handleLine(_ line: String) async throws -> Bool {
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty { return try await flush() }
            if trimmed.hasPrefix(":") { return false }
            if let value = dataLineValue(line) { dataLines.append(value) }
            return false
        }
        for try await byte in bytes {
            try Task.checkCancellation()
            if let line = framer.append(byte), try await handleLine(line) { return }
        }
        if let trailing = framer.finish(), try await handleLine(trailing) { return }
        _ = try await flush()
    }
}

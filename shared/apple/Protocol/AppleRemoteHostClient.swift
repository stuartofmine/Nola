// SPDX-License-Identifier: AGPL-3.0-only
// Unified Apple Remote Host HTTP/SSE/E2EE/Paired-Read transport & API client shared by macOS & iOS.

import Foundation

nonisolated enum AppleRemoteHostURL {
    static func apiURL(baseURL: URL, path: String) -> URL { build(baseURL: baseURL, prefixComponents: ["api"], path: path) }
    static func mobileBridgeURL(baseURL: URL, path: String) -> URL { build(baseURL: baseURL, prefixComponents: ["api", "mobile"], path: path) }
    static func endpointURL(baseURL: URL, path: String, useMobilePrefix: Bool) -> URL { useMobilePrefix ? mobileBridgeURL(baseURL: baseURL, path: path) : apiURL(baseURL: baseURL, path: path) }

    static func progressQuery(hostID: String, conversationID: String, storeEpoch: String?) throws -> [URLQueryItem] {
        guard !hostID.isEmpty, !conversationID.isEmpty, storeEpoch?.isEmpty != true else {
            throw AppleRemoteHostClientError.invalidEnvelope
        }
        var items = [
            URLQueryItem(name: "expected_host_id", value: hostID),
            URLQueryItem(name: "conversation_id", value: conversationID),
            URLQueryItem(name: "include_tasks", value: "1"),
            URLQueryItem(name: "locale", value: Locale.preferredLanguages.first ?? "en")
        ]
        if let storeEpoch {
            items.append(URLQueryItem(name: "expected_source_store_epoch", value: storeEpoch))
        }
        return items
    }

    /// A long-lived stream must keep its original host even if the active
    /// settings change between observations or during a reconnect.
    static func taskEventsURL(baseURL: URL, useMobilePrefix: Bool, conversationID: String, afterCursor: UInt64,
                              hostID: String?, storeEpoch: String?) throws -> URL {
        let root = endpointURL(baseURL: baseURL, path: "chat/conversations", useMobilePrefix: useMobilePrefix)
        guard !conversationID.isEmpty, conversationID != ".", conversationID != "..",
              var components = URLComponents(url: root, resolvingAgainstBaseURL: false),
              let owner = conversationID.addingPercentEncoding(withAllowedCharacters:
                CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-_.~")) else {
            throw AppleRemoteHostClientError.invalidURL
        }
        components.percentEncodedPath += "/\(owner)/tasks/events"
        var query = [
            URLQueryItem(name: "conversationId", value: conversationID),
            URLQueryItem(name: "afterCursor", value: String(afterCursor)),
            URLQueryItem(name: "timeoutMs", value: "25000"),
            URLQueryItem(name: "locale", value: Locale.preferredLanguages.first ?? "en"),
        ]
        if let hostID {
            guard !hostID.isEmpty else { throw AppleRemoteHostClientError.invalidEnvelope }
            query.append(URLQueryItem(name: "expected_host_id", value: hostID))
        }
        if let storeEpoch {
            guard !storeEpoch.isEmpty, hostID != nil else { throw AppleRemoteHostClientError.invalidEnvelope }
            query.append(URLQueryItem(name: "expected_source_store_epoch", value: storeEpoch))
        }
        components.queryItems = query
        let encoded = components.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%2B")
        components.percentEncodedQuery = encoded
        guard let url = components.url else { throw AppleRemoteHostClientError.invalidURL }
        return url
    }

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

    static func hostSettingsURL(baseURL: URL, useMobilePrefix: Bool, modelsOnly: Bool = false, view: String? = nil) -> URL {
        let base = endpointURL(baseURL: baseURL, path: "agent/settings", useMobilePrefix: useMobilePrefix)
        let effectiveView = view ?? (modelsOnly ? "models" : nil)
        guard let effectiveView, !effectiveView.isEmpty, var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return base }
        c.queryItems = [URLQueryItem(name: "view", value: effectiveView)]; return c.url ?? base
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

nonisolated struct AppleRemoteHostServiceError: Error, Sendable {
    let status: Int
    let code: String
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

/// Coalesces connection probes and enforces a 30-second offline circuit breaker
/// per `(scheme, host, port)` origin across shared Apple clients (iOS & macOS).
/// Never caches authenticated responses; writes and explicit user mutations do
/// not pass through this gate.
actor AppleHostReadGate {
    private static let shared = AppleHostReadGate()
    private let clock = ContinuousClock()

    private struct Origin: Hashable, Sendable {
        let scheme: String
        let host: String
        let port: Int

        nonisolated init(_ url: URL) {
            scheme = url.scheme?.lowercased() ?? ""
            host = url.host?.lowercased() ?? ""
            port = url.port ?? (scheme == "https" ? 443 : 80)
        }
    }

    private enum State {
        case probing(UUID, retry: Bool, [AsyncStream<Void>.Continuation])
        case ready(UUID, ContinuousClock.Instant)
        case offline(UUID, URLError.Code, ContinuousClock.Instant)
    }

    private var origins: [Origin: State] = [:]

    nonisolated static func offlineCode(_ error: Error) -> URLError.Code? {
        guard let code = (error as? URLError)?.code else { return nil }
        switch code {
        case .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .notConnectedToInternet,
             .timedOut, .networkConnectionLost:
            return code
        default:
            return nil
        }
    }

    static func read<Value>(
        from url: URL, retry: Bool = false, automatic: Bool = true, isolation: isolated (any Actor)? = #isolation,
        _ operation: () async throws -> Value
    ) async throws -> Value {
        guard automatic else { return try await operation() }
        let origin = Origin(url)
        let ticket = try await shared.acquire(origin, retry: retry)
        do {
            try Task.checkCancellation()
            let value = try await operation()
            await shared.finish(origin, ticket: ticket, error: nil)
            return value
        } catch {
            await shared.finish(origin, ticket: ticket, error: error)
            throw error
        }
    }

    private func acquire(_ origin: Origin, retry: Bool) async throws -> UUID {
        var mayRetry = retry
        var waitedFor: UUID?
        while true {
            try Task.checkCancellation()
            let now = clock.now
            switch origins[origin] {
            case let .ready(ticket, until) where now < until:
                return ticket
            case let .offline(failed, code, until) where now < until && (!mayRetry || (waitedFor != nil && waitedFor != failed)):
                throw URLError(code)
            case let .probing(ticket, isRetry, waiters):
                let (stream, signal) = AsyncStream<Void>.makeStream()
                origins[origin] = .probing(ticket, retry: isRetry, waiters + [signal])
                // Only the failed probe we joined can grant a retry. Another
                // waiter may finish that retry before this task even resumes.
                mayRetry = mayRetry && !isRetry && waitedFor == nil
                waitedFor = ticket
                for await _ in stream {}
            default:
                origins = origins.filter { _, state in
                    switch state {
                    case .probing: return true
                    case .offline(_, _, let until), .ready(_, let until): return now < until
                    }
                }
                let ticket = UUID()
                origins[origin] = .probing(ticket, retry: retry, [])
                return ticket
            }
        }
    }

    private func finish(_ origin: Origin, ticket: UUID, error: Error?) {
        let offline = error.flatMap(Self.offlineCode)
        switch origins[origin] {
        case let .probing(active, _, waiters) where active == ticket:
            defer { for signal in waiters { signal.finish() } }
            if let offline {
                origins[origin] = .offline(ticket, offline, clock.now + .seconds(30))
            } else if error == nil {
                origins[origin] = .ready(ticket, clock.now + .seconds(30))
            } else {
                origins[origin] = nil
            }
        case let .ready(active, _) where active == ticket:
            if let offline { origins[origin] = .offline(ticket, offline, clock.now + .seconds(30)) }
        default:
            break
        }
    }
}

/// A queue operation must use the same execution host as the conversation.
nonisolated protocol AppleLocalQueue: Sendable {
    func executeSlashCommand(conversationID: String?, input: String) throws -> CoreSlashCommandResult
    func conversationRuntimeSnapshot(conversationID: String) throws -> AppleConversationRuntimeSnapshot
    func enqueueConversationMessage(conversationID: String, content: String, mode: String, expectedRunID: String?) throws -> AppleConversationQueueResponse
    func steerQueuedMessageNow(conversationID: String, itemID: String, expectedRunID: String?) throws -> AppleConversationQueueResponse
    func removeQueuedMessage(conversationID: String, itemID: String) throws -> AppleConversationQueueResponse
}

nonisolated enum AppleConversationQueue: Sendable {
    case local(any AppleLocalQueue)
    case remote(AppleRemoteHostEndpoint)
    case unavailable

    enum Action: Sendable {
        case enqueue(String), enqueueNow(String), steer(String), remove(String)
    }

    func executeCommand(_ input: String, conversationID: String?) async throws -> CoreSlashCommandResult {
        switch self {
        case .local(let runtime):
            return try await Task.detached(priority: .userInitiated) {
                try runtime.executeSlashCommand(conversationID: conversationID, input: input)
            }.value
        case .remote(let endpoint):
            var body = ["input": input, "locale": ComposerCommand.locale]
            body["conversation_id"] = conversationID
            return try await AppleRemoteHostHTTP.sendDecodable(CoreSlashCommandResult.self, endpoint: endpoint,
                url: endpoint.url(path: "chat/slash-commands/execute", useMobilePrefix: false),
                method: "POST", jsonBody: body, encryptBody: true)
        case .unavailable: throw AppleRemoteHostClientError.invalidURL
        }
    }

    func load(_ id: String, retry: Bool = false) async throws -> [AppleQueuedMessageItem] {
        switch self {
        case .local(let runtime):
            return try await Task.detached(priority: .utility) {
                try runtime.conversationRuntimeSnapshot(conversationID: id).queuedMessages
            }.value
        case .remote(let endpoint):
            return try await AppleRemoteHostAPI.fetchConversationRuntimeSnapshot(
                endpoint: endpoint, conversationID: id, retry: retry
            ).queuedMessages
        case .unavailable: throw AppleRemoteHostClientError.invalidURL
        }
    }

    func apply(_ action: Action, to id: String, expectedRunID: String? = nil) async throws -> AppleConversationQueueResponse {
        switch self {
        case .local(let runtime):
            return try await Task.detached(priority: .userInitiated) {
                switch action {
                case .enqueueNow(let text): return try runtime.enqueueConversationMessage(conversationID: id, content: text, mode: "steer", expectedRunID: expectedRunID)
                case .enqueue(let text): return try runtime.enqueueConversationMessage(conversationID: id, content: text, mode: "queue", expectedRunID: nil)
                case .steer(let item): return try runtime.steerQueuedMessageNow(conversationID: id, itemID: item, expectedRunID: expectedRunID)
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
            case .enqueueNow(let text): body = ["content": text, "mode": "steer"]
            case .enqueue(let text): body = ["content": text, "mode": "queue"]
            case .steer(let item), .remove(let item):
                guard !item.isEmpty, item != ".", item != "..", !item.contains("/") else { throw AppleRemoteHostClientError.invalidURL }
                url.appendPathComponent(item)
                if case .steer = action { url.appendPathComponent("steer") } else { body = nil }
            }
            if let expectedRunID { body?["expected_run_id"] = expectedRunID }
            return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationQueueResponse.self, endpoint: endpoint,
                url: url, method: body == nil ? "DELETE" : "POST", jsonBody: body, encryptBody: true, preserveErrorCode: true)
        case .unavailable: throw AppleRemoteHostClientError.invalidURL
        }
    }
}

/// The Apple deployment targets’ iterator entry point requires a nonisolated conformance. Bind that
/// contract directly to the iterator, rather than an AsyncSequence associated
/// conformance. This does not require a mutable iterator instance to be Sendable.
nonisolated enum AppleHTTPByteIterator {
    static func next<Iterator: AsyncIteratorProtocol & SendableMetatype>(
        _ iterator: inout Iterator
    ) async throws -> UInt8? where Iterator.Element == UInt8 {
        try await iterator.next()
    }
}

/// Single-consumer bridge. Use the caller's session (including certificate
/// pins and Tailcat URL protocols), and only install a per-task delegate.
/// At most one waiter is active. Both normal EOF and cancellation wake it.
nonisolated final class AppleHTTPBodyStream: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private enum Packet: Sendable {
        case headers(HTTPURLResponse)
        case bytes(Data)
    }

    private let lock = NSLock()
    private static let pauseAt = 512 * 1024
    private static let pendingLimit = 32 * 1024 * 1024
    private var task: URLSessionDataTask?
    private var waiter: CheckedContinuation<Packet?, Error>?
    private var headers: HTTPURLResponse?
    private var pending = Data()
    private var paused = false
    private var terminal: Result<Packet?, Error>?

    /// Cancel the body on all exits, including when the consumer accepts a
    /// terminal event before the peer closes its HTTP connection.
    static func open(_ request: URLRequest, session: URLSession) async throws -> (AppleHTTPBodyStream, HTTPURLResponse) {
        try Task.checkCancellation()
        let stream = AppleHTTPBodyStream()
        let task = session.dataTask(with: request)
        stream.task = task
        task.delegate = stream
        task.resume()
        do {
            guard case .headers(let response) = try await stream.next() else { throw URLError(.badServerResponse) }
            return (stream, response)
        } catch {
            stream.cancel()
            throw error
        }
    }

    func read() async throws -> Data? {
        guard let packet = try await next() else { return nil }
        guard case .bytes(let data) = packet else { throw URLError(.badServerResponse) }
        return data
    }

    func prefix(upTo limit: Int) async throws -> Data {
        var body = Data()
        while body.count < limit, let packet = try await read() {
            body.append(packet.prefix(limit - body.count))
        }
        return body
    }

    private func next() async throws -> Packet? {
        try Task.checkCancellation()
        let packet = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Packet?, Error>) in
                receive(continuation)
            }
        } onCancel: { self.cancel() }
        try Task.checkCancellation()
        return packet
    }

    private func receive(_ continuation: CheckedContinuation<Packet?, Error>) {
        var resume: URLSessionDataTask?
        let result: Result<Packet?, Error>
        lock.lock()
        if let headers {
            result = .success(.headers(headers))
            self.headers = nil
        } else if !pending.isEmpty {
            result = .success(.bytes(pending))
            pending = Data()
            if paused { paused = false; resume = task }
        } else if let terminal {
            result = terminal
        } else if waiter != nil {
            result = .failure(URLError(.cannotDecodeContentData))
        } else {
            waiter = continuation
            lock.unlock()
            return
        }
        lock.unlock()
        resume?.resume()
        continuation.resume(with: result)
    }

    func cancel() {
        finish(.failure(CancellationError()), cancelTask: true)
    }

    private func finish(_ result: Result<Packet?, Error>, cancelTask: Bool = false) {
        lock.lock()
        guard terminal == nil else { lock.unlock(); return }
        terminal = result
        let (completion, current) = (waiter, task)
        waiter = nil
        task = nil
        if cancelTask { headers = nil; pending = Data() }
        lock.unlock()
        if cancelTask { current?.cancel() }
        completion?.resume(with: result)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard let http = response as? HTTPURLResponse else {
            finish(.failure(URLError(.badServerResponse)), cancelTask: true)
            completionHandler(.cancel)
            return
        }
        lock.lock()
        guard terminal == nil else { lock.unlock(); completionHandler(.cancel); return }
        let completion = waiter
        waiter = nil
        if completion == nil { headers = http }
        lock.unlock()
        completionHandler(.allow)
        completion?.resume(returning: .headers(http))
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        guard !data.isEmpty else { return }
        lock.lock()
        guard terminal == nil else { lock.unlock(); return }
        guard data.count <= Self.pendingLimit - pending.count else {
            lock.unlock()
            finish(.failure(URLError(.dataLengthExceedsMaximum)), cancelTask: true)
            return
        }
        if let completion = waiter {
            waiter = nil
            lock.unlock()
            completion.resume(returning: .bytes(data))
            return
        }
        if pending.isEmpty { pending = data } else { pending.append(data) }
        let pause = pending.count >= Self.pauseAt && !paused
        lock.unlock()
        guard pause else { return }
        // Delegate deliveries are serial. The reader may already have
        // drained the buffer while Foundation was suspending the task.
        dataTask.suspend()
        let drained = lock.withLock {
            guard terminal == nil, pending.count >= Self.pauseAt else { return true }
            paused = true
            return false
        }
        if drained { dataTask.resume() }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        // Drain already delivered bytes even if the network then failed.
        if let error { finish(.failure(error)) } else { finish(.success(nil)) }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

nonisolated enum AppleBoundedHTTP {
    static func read(_ request: URLRequest, session: URLSession, limit: Int, errorLimit: Int? = nil) async throws -> (Data, HTTPURLResponse) {
        guard limit >= 0, (errorLimit ?? 0) >= 0 else { throw URLError(.dataLengthExceedsMaximum) }
        let (stream, response) = try await AppleHTTPBodyStream.open(request, session: session)
        defer { stream.cancel() }
        let budget = (200..<300).contains(response.statusCode) ? limit : min(limit, errorLimit ?? limit)
        guard response.expectedContentLength <= Int64(budget) else { throw URLError(.dataLengthExceedsMaximum) }
        var body = Data()
        while let packet = try await stream.read() {
            guard packet.count <= budget - body.count else { throw URLError(.dataLengthExceedsMaximum) }
            if body.isEmpty { body = packet } else { body.append(packet) }
        }
        return (body, response)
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
        // Core words what it answers for this reader.
        req.setValue(Bundle.main.preferredLocalizations.first ?? Locale.current.identifier, forHTTPHeaderField: "Accept-Language")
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

    static func send(_ request: URLRequest, session: URLSession, token: String? = nil, acceptedStatusCodes: Set<Int>? = nil,
                     preserveErrorCode: Bool = false) async throws -> (Data, HTTPURLResponse) {
        let (data, response) = try await session.data(for: request)
        guard let http = response as? HTTPURLResponse else { throw AppleRemoteHostClientError.invalidResponse("Non-HTTP response") }
        guard acceptedStatusCodes?.contains(http.statusCode) ?? (200...299).contains(http.statusCode) else {
            let msg: String
            if let token, !token.isEmpty, let dec = try? decodeMobileResponseObject(data, token: token) {
                if preserveErrorCode, let code = dec["error"] as? String {
                    throw AppleRemoteHostServiceError(status: http.statusCode, code: code)
                }
                let text = (dec["message"] as? String) ?? (dec["error"] as? String) ?? ""
                msg = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? extractErrorMessage(from: data) : text
            } else { msg = extractErrorMessage(from: data) }
            throw AppleRemoteHostClientError.http(status: http.statusCode, message: msg)
        }
        return (data, http)
    }

    private static func sendForEndpoint(_ ep: AppleRemoteHostEndpoint, url: URL, method: String, timeout: TimeInterval,
                                        jsonBody: [String: Any]?, rawBodyData: Data?, encryptBody: Bool, mobileCryptoHeader: Bool,
                                        preserveErrorCode: Bool = false) async throws -> Data {
        let req = try makeRequest(url: url, method: method, token: ep.token, clientName: ep.clientName, timeout: timeout, jsonBody: jsonBody,
                                  rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader, clearAuthorizationHeader: ep.clientName == "nola-ios")
        return try await send(req, session: ep.session, token: ep.token, preserveErrorCode: preserveErrorCode).0
    }

    static func sendJSONObject(endpoint: AppleRemoteHostEndpoint, url: URL, method: String = "GET", timeout: TimeInterval = AppleRemoteHostTimeoutPreference.currentSeconds,
                               jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false, mobileCryptoHeader: Bool = true) async throws -> [String: Any] {
        try decodeMobileResponseObject(try await sendForEndpoint(endpoint, url: url, method: method, timeout: timeout, jsonBody: jsonBody, rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader), token: endpoint.token)
    }

    static func sendDecodable<T: Decodable>(_ type: T.Type, endpoint: AppleRemoteHostEndpoint, url: URL, method: String = "GET", timeout: TimeInterval = 30,
                                            jsonBody: [String: Any]? = nil, rawBodyData: Data? = nil, encryptBody: Bool = false, mobileCryptoHeader: Bool = true,
                                            preserveErrorCode: Bool = false) async throws -> T {
        let data = try await sendForEndpoint(endpoint, url: url, method: method, timeout: timeout, jsonBody: jsonBody, rawBodyData: rawBodyData, encryptBody: encryptBody, mobileCryptoHeader: mobileCryptoHeader, preserveErrorCode: preserveErrorCode)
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

    static func collectBoundedBytes<Bytes: AsyncSequence>(_ bytes: Bytes, limit: Int) async throws -> Data where Bytes.Element == UInt8, Bytes.AsyncIterator: SendableMetatype {
        var data = Data()
        var iterator = bytes.makeAsyncIterator()
        while let byte = try await AppleHTTPByteIterator.next(&iterator) {
            if data.count & 0xfff == 0 { try Task.checkCancellation() }
            guard data.count < limit else { throw AppleRemoteHostClientError.budgetExceeded("Paired response exceeds budget") }
            data.append(byte)
        }
        return data
    }
}

nonisolated enum AppleV2StreamEventPayload {
    /// The model did not answer and is asked again. Core wrote the words.
    case modelRetry(message: String)
    case sessionStarted(sessionID: String, model: String), streamReset, textDelta(String), reasoningDelta(String)
    case toolStarted(callID: String, name: String, arguments: String? = nil)
    case toolFinished(callID: String, name: String, isError: Bool, summary: String, cancelled: Bool = false)
    case compacted(summary: String), uiSurface(snapshot: Any?), expertReply(expertName: String, content: String)
    case permissionRequested(requestID: String, tool: String, reason: String, allowSessionGrant: Bool, arguments: Any?, preview: String, target: String, suggestedPrefix: String?)
    case permissionResolved(requestID: String), userQuestionResolved(requestID: String)
    case userQuestion(requestID: String, question: String, options: [String]), turnCompleted(sessionID: String, finalText: String, cancelled: Bool = false, incomplete: Bool = false)

    /// Both the native pump and remote SSE carry the same Core arguments.
    /// Clipping the JSON here would make long commands impossible to inspect.
    static func toolArguments(in event: [String: Any]) -> String? {
        guard let value = event["arguments"] as? [String: Any],
              event["sensitive"] as? Bool != true, value["sensitive"] as? Bool != true,
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys, .withoutEscapingSlashes])
        else { return nil }
        return String(data: data, encoding: .utf8)
    }

    static func compactionSummary(tokensBefore: Int?, tokensAfter: Int?) -> String {
        #if os(iOS)
        let title = String(localized: "chat.context.host.compacted")
        #else
        let title = String(localized: "Context compacted")
        #endif
        guard let after = tokensAfter, (0...Int(Int32.max)).contains(after) else {
            return title
        }
        #if os(iOS)
        let total = String.localizedStringWithFormat(String(localized: "model.parameters.tokens_format"), Int32(after))
        #else
        let total = String.localizedStringWithFormat(String(localized: "%d tokens"), Int32(after))
        #endif
        let before = tokensBefore.flatMap { $0 >= 0 ? $0.formatted() + " → " : nil } ?? ""
        return "\(title) \(before)\(total)"
    }

    /// A terminal frame can carry a partial answer. The embedded runner
    /// and remote Host both keep stop_reason for earlier v2 peers.
    static func terminalFlags(_ event: [String: Any]) -> (cancelled: Bool, incomplete: Bool) {
        let status = event["status"] as? String
        let stopped = !(event["stop_reason"] as? String ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        let cancelled = event["cancelled"] as? Bool == true || status == "cancelled"
        return (cancelled, !cancelled && (stopped || status == "incomplete" || status == "failed"))
    }

    static func decode(_ o: [String: Any], defaultConversationID: String = "") -> Self? {
        guard let type = o["type"] as? String else { return nil }
        switch type {
        case "session_started": return .sessionStarted(sessionID: (o["session_id"] as? String) ?? defaultConversationID, model: (o["model"] as? String) ?? "")
        case "stream_reset": return .streamReset
        case "status_notice":
            guard let message = (o["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !message.isEmpty else { return nil }
            return .modelRetry(message: message)
        case "text_delta": return .textDelta((o["delta"] as? String) ?? "")
        case "reasoning_delta": return .reasoningDelta((o["delta"] as? String) ?? "")
        case "tool_started":
            return .toolStarted(callID: (o["call_id"] as? String) ?? "", name: (o["name"] as? String) ?? "tool",
                                arguments: toolArguments(in: o))
        case "tool_finished":
            return .toolFinished(callID: (o["call_id"] as? String) ?? "", name: (o["name"] as? String) ?? "tool",
                                 isError: o["is_error"] as? Bool == true, summary: (o["summary"] as? String) ?? "",
                                 cancelled: o["cancelled"] as? Bool == true)
        case "compacted":
            if let summary = (o["summary"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines), !summary.isEmpty {
                return .compacted(summary: summary)
            }
            return .compacted(summary: compactionSummary(tokensBefore: o["tokens_before"] as? Int,
                                                          tokensAfter: o["tokens_after"] as? Int))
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
        case "user_question", "user_question_resolved", "permission_resolved":
            guard let id = o["request_id"] as? String, !id.isEmpty else { return nil }
            if type == "permission_resolved" { return .permissionResolved(requestID: id) }
            if type == "user_question_resolved" { return .userQuestionResolved(requestID: id) }
            guard let prompt = o["question"] as? String, !prompt.isEmpty else { return nil }
            return .userQuestion(requestID: id, question: prompt, options: (o["options"] as? [String]) ?? [])
        case "turn_completed" where o["protocol_version"] == nil:
            let flags = terminalFlags(o)
            return .turnCompleted(sessionID: (o["session_id"] as? String) ?? defaultConversationID,
                                  finalText: (o["final_text"] as? String) ?? "", cancelled: flags.cancelled,
                                  incomplete: flags.incomplete)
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
        return try await AppleHostReadGate.read(from: url, retry: refresh) {
            try await AppleRemoteHostHTTP.sendDecodable(ExecutionBackendsUsageResponse<Backend>.self, endpoint: endpoint, url: url, timeout: timeout).backends
        }
    }

    static func fetchConversationRuntimeSnapshot(endpoint: AppleRemoteHostEndpoint, conversationID: String, timeout: TimeInterval = 20, retry: Bool = false) async throws -> AppleConversationRuntimeSnapshot {
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(base: endpoint.url(path: "chat/conversations", useMobilePrefix: false), conversationID: conversationID, endpoint: "runtime-snapshot") else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleHostReadGate.read(from: url, retry: retry) {
            try await AppleRemoteHostHTTP.sendDecodable(AppleConversationRuntimeSnapshot.self, endpoint: endpoint, url: url, timeout: timeout)
        }
    }

    static func patchConversationControlState(endpoint: AppleRemoteHostEndpoint, conversationID: String, patch: AppleConversationControlPatch, timeout: TimeInterval = 20) async throws -> AppleConversationRuntimeSnapshot {
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(base: endpoint.url(path: "chat/conversations", useMobilePrefix: false), conversationID: conversationID, endpoint: "runtime-state") else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleConversationRuntimeSnapshot.self, endpoint: endpoint, url: url, method: "PATCH", timeout: timeout, rawBodyData: try AppleJSONCodec.encoder.encode(patch), encryptBody: true)
    }

    static func sameOwner(_ id: String, _ owner: String) -> Bool {
        if let uuid = UUID(uuidString: owner) { return UUID(uuidString: id) == uuid }
        return !owner.isEmpty && id == owner
    }

    private struct ConversationHeader: Decodable {
        let conversationId: String
        let workspace_root: String?
    }

    /// Resolve the bound folder on the selected Host, including for paired chats.
    /// The Host's default workspace and the phone's local paths are unrelated.
    static func conversationWorkspace(_ client: AppleRemoteHostEndpoint, owner: String) async throws -> String {
        guard !owner.isEmpty, let url = AppleRemoteHostRuntimeURL.conversationEndpoint(
            base: client.url(path: "chat/conversations", useMobilePrefix: false),
            conversationID: owner, endpoint: "configuration"
        ) else { return "" }
        do {
            let headerUrl = url.appending(queryItems: [URLQueryItem(name: "header_only", value: "true")])
            let header = try await AppleHostReadGate.read(from: headerUrl) {
                try await AppleRemoteHostHTTP.sendDecodable(
                    ConversationHeader.self, endpoint: client,
                    url: headerUrl, timeout: 12
                )
            }
            guard sameOwner(header.conversationId, owner) else { throw AppleRemoteHostClientError.invalidEnvelope }
            return header.workspace_root ?? ""
        } catch AppleRemoteHostClientError.http(404, _) {
            return ""
        }
    }

    static func fetchWorkspaceDirectories(endpoint: AppleRemoteHostEndpoint, path: String? = nil, timeout: TimeInterval = 30) async throws -> AppleRemoteWorkspaceDirectoryListing {
        var c = URLComponents(url: endpoint.url(path: "workspace/directories"), resolvingAgainstBaseURL: false)
        if let t = path?.trimmingCharacters(in: .whitespacesAndNewlines), !t.isEmpty { c?.queryItems = [URLQueryItem(name: "path", value: t)] }
        guard let url = c?.url else { throw AppleRemoteHostClientError.invalidURL }
        return try await AppleRemoteHostHTTP.sendDecodable(AppleRemoteWorkspaceDirectoryListing.self, endpoint: endpoint, url: url, timeout: timeout)
    }

    static func updateConversationWorkspace(endpoint: AppleRemoteHostEndpoint, conversationID: String, workspaceRoot: String, expectedHostID: String? = nil, requireResolvedNonEmpty: Bool = false, timeout: TimeInterval = 30) async throws -> (workspaceRoot: String, isScratch: Bool) {
        let id = conversationID.trimmingCharacters(in: .whitespacesAndNewlines); guard !id.isEmpty else { throw AppleRemoteHostClientError.invalidURL }
        guard let url = AppleRemoteHostRuntimeURL.conversationEndpoint(
            base: endpoint.url(path: "chat/conversations"), conversationID: id, endpoint: "workspace"
        ) else { throw AppleRemoteHostClientError.invalidURL }
        var body = ["workspace_root": requireResolvedNonEmpty ? workspaceRoot.trimmingCharacters(in: .whitespacesAndNewlines) : workspaceRoot]
        if let expectedHostID, !expectedHostID.isEmpty { body["expected_host_id"] = expectedHostID }
        let obj = try await AppleRemoteHostHTTP.sendJSONObject(endpoint: endpoint, url: url, method: "PATCH", timeout: timeout,
                                                               jsonBody: body, encryptBody: true)
        if let returned = obj["conversation_id"] as? String, !sameOwner(returned, id) {
            throw AppleRemoteHostClientError.invalidEnvelope
        }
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

    static func fetchSettingsObject(endpoint: AppleRemoteHostEndpoint, modelsOnly: Bool = false, view: String? = nil, timeout: TimeInterval = 20, retry: Bool = false) async throws -> [String: Any] {
        let url = AppleRemoteHostURL.hostSettingsURL(baseURL: endpoint.baseURL, useMobilePrefix: endpoint.useMobilePrefix, modelsOnly: modelsOnly, view: view)
        return try await AppleHostReadGate.read(from: url, retry: retry) {
            try await AppleRemoteHostHTTP.sendJSONObject(endpoint: endpoint, url: url, timeout: timeout, mobileCryptoHeader: false)
        }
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
        let url = endpoint.url(path: "chat/conversations/\(conversationID)/ui-surfaces")
        let req = try AppleRemoteHostHTTP.makeRequest(url: url, method: "GET", token: endpoint.token, clientName: endpoint.clientName, mobileCryptoHeader: false, clearAuthorizationHeader: endpoint.clientName == "nola-ios")
        let (data, _) = try await AppleHostReadGate.read(from: url) {
            try await AppleRemoteHostHTTP.send(req, session: endpoint.session, token: endpoint.token)
        }
        guard let raw = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return [] }
        let root = (raw["type"] as? String == "encrypted" && !endpoint.token.isEmpty) ? try AppleMobileBridgeCrypto.decryptJSON(raw, token: endpoint.token) : raw
        return ((root["surfaces"] as? [Any]) ?? (root["result"] as? [Any]) ?? []).compactMap { guard let d = $0 as? [String: Any], (d["phase"] as? String)?.lowercased() != "deleted" else { return nil }; return d }
    }

    static func evaluateUISubmissionResponse<JSONValue: Codable & Equatable & Sendable>(status: String, receipt: AppleUIInteractionReceipt<JSONValue>?, message: String?, input: AppleUISubmission<JSONValue>, mismatchMessage: String, rejectedDefault: String, unknownDefault: String) -> AppleUISubmissionOutcome<JSONValue> {
        switch status {
        case "committed":
            guard let receipt, receipt.snapshot.identity == input.interaction.identity, receipt.snapshot.revision > input.interaction.expected_surface_revision,
                  // A local click counts from the state as it is now.
                  input.interaction.action?.isLocal == true || receipt.snapshot.revision - input.interaction.expected_surface_revision == 1, receipt.queued_submission_id == nil || receipt.queued_submission_id == input.submission_id else { return .unknown(mismatchMessage) }
            return .committed(receipt)
        case "rejected", "conflict": return .rejected(message ?? rejectedDefault)
        default: return .unknown(message ?? unknownDefault)
        }
    }
}

/// Scan bytes inside the network packet. Decode only whole UTF-8 lines;
/// either half of a CRLF or a multi-byte character can cross a packet.
nonisolated private struct AppleSSELineFramer {
    private static let limit = 16 * 1024 * 1024
    private var line = Data()
    private var frame = Data()
    private var hasData = false
    private var firstLine = true
    private var skipLF = false

    mutating func append(_ packet: Data, into frames: inout [String]) throws {
        try packet.withUnsafeBytes { (raw: UnsafeRawBufferPointer) in
            let bytes = raw.bindMemory(to: UInt8.self)
            var start = 0
            while start < bytes.count {
                if skipLF {
                    skipLF = false
                    if bytes[start] == 10 { start += 1; continue }
                }
                let end = bytes[start...].firstIndex { $0 == 10 || $0 == 13 } ?? bytes.count
                guard end - start <= Self.limit - line.count else { throw URLError(.dataLengthExceedsMaximum) }
                line.append(contentsOf: bytes[start..<end])
                if end == bytes.count { break }
                skipLF = bytes[end] == 13
                try finishLine(into: &frames)
                start = end + 1
            }
        }
    }

    mutating func finish(into frames: inout [String]) throws {
        if !line.isEmpty { try finishLine(into: &frames) }
        try flush(into: &frames)
    }

    private mutating func finishLine(into frames: inout [String]) throws {
        defer { line.removeAll(keepingCapacity: line.count < 64 * 1024) }
        if firstLine {
            firstLine = false
            if line.starts(with: [0xef, 0xbb, 0xbf]) { line.removeFirst(3) }
        }
        if line.isEmpty { try flush(into: &frames); return }
        guard line.starts(with: "data:".utf8) else { return }
        var value = line.dropFirst(5)
        if value.first == 32 { value = value.dropFirst() }
        guard value.count + (hasData ? 1 : 0) <= Self.limit - frame.count else {
            throw URLError(.dataLengthExceedsMaximum)
        }
        if hasData { frame.append(10) }
        frame.append(value)
        hasData = true
    }

    private mutating func flush(into frames: inout [String]) throws {
        guard hasData else { return }
        guard let payload = String(data: frame, encoding: .utf8) else { throw URLError(.cannotDecodeContentData) }
        frame.removeAll(keepingCapacity: frame.count < 64 * 1024)
        hasData = false
        let trimmed = AppleSSEFrameParser.trimPayload(payload)
        if !trimmed.isEmpty { frames.append(trimmed) }
    }
}

nonisolated enum AppleSSEFrameParser {
    fileprivate static func trimPayload(_ text: String) -> String {
        if text.first?.isWhitespace == true || text.last?.isWhitespace == true {
            return text.trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return text
    }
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
        let trimmed = trimPayload(raw)
        guard !trimmed.isEmpty, trimmed != "[DONE]" else { return nil }
        guard let data = trimmed.data(using: .utf8), let parsed = try JSONSerialization.jsonObject(with: data) as? [String: Any] else { throw AppleRemoteHostClientError.invalidResponse("Invalid SSE JSON frame") }
        guard parsed["type"] as? String == "encrypted" else { return parsed }
        do { return try AppleMobileBridgeCrypto.decryptJSON(parsed, token: token) } catch { throw AppleRemoteHostClientError.invalidEnvelope }
    }
    static func consumeFrames(
        stream: AppleHTTPBodyStream, onFrame: (String) async throws -> Bool
    ) async throws {
        try await consumeFrames(next: { try await stream.read() }, onFrame: onFrame)
    }

    /// Keep the byte-sequence entry point for clients with a custom loader.
    static func consumeFrames<Bytes: AsyncSequence>(
        bytes: Bytes, onFrame: (String) async throws -> Bool
    ) async throws where Bytes.Element == UInt8, Bytes.AsyncIterator: SendableMetatype {
        var iterator = bytes.makeAsyncIterator()
        try await consumeFrames(next: {
            var chunk = Data()
            while let byte = try await AppleHTTPByteIterator.next(&iterator) {
                chunk.append(byte)
                if byte == 10 || byte == 13 || chunk.count >= 32 * 1024 { break }
            }
            return chunk.isEmpty ? nil : chunk
        }, onFrame: onFrame)
    }

    private static func consumeFrames(
        next: () async throws -> Data?, onFrame: (String) async throws -> Bool
    ) async throws {
        var framer = AppleSSELineFramer()
        while true {
            let packet = try await next()
            try Task.checkCancellation()
            var payloads = [String]()
            var framingError: Error?
            do {
                if let packet { try framer.append(packet, into: &payloads) }
                else { try framer.finish(into: &payloads) }
            } catch {
                // Deliver earlier complete events even when a later frame
                // in this packet exceeds the limit or has invalid UTF-8.
                framingError = error
            }
            for payload in payloads {
                try Task.checkCancellation()
                if payload == "[DONE]" { return }
                if try await onFrame(payload) { return }
            }
            if let framingError { throw framingError }
            if packet == nil { return }
        }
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

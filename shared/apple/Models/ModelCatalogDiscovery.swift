// SPDX-License-Identifier: Apache-2.0
import Foundation
import CoreFoundation
#if canImport(NolaCore)
import NolaCore
#endif

#if canImport(NolaCore)
private nonisolated func coreJSONCall(_ data: Data, _ fn: (UnsafePointer<UInt8>?, Int) -> UnsafeMutablePointer<CChar>?) -> [String: Any]? {
    guard let ptr = data.withUnsafeBytes({ fn($0.bindMemory(to: UInt8.self).baseAddress, $0.count) }) else { return nil }
    defer { nola_core_free_c_string(ptr) }
    return (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
}
private nonisolated func coreJSONCall(_ object: Any, _ fn: (UnsafePointer<UInt8>?, Int) -> UnsafeMutablePointer<CChar>?) -> [String: Any]? {
    guard let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
    return coreJSONCall(data, fn)
}
#endif

nonisolated func appleCoreToolPresentationMeta(_ rawName: String) -> (displayCategory: String, isPlumbing: Bool)? {
    #if canImport(NolaCore)
    guard let obj = coreJSONCall(Data(rawName.utf8), nola_core_tool_metadata_json),
          let category = obj["display_category"] as? String else { return nil }
    return (category, (obj["is_plumbing"] as? Bool) ?? false)
    #else
    return nil
    #endif
}

nonisolated func appleCoreValidateRemoteEndpointURL(_ raw: String) -> Bool? {
    #if canImport(NolaCore)
    return coreJSONCall(Data(raw.utf8), nola_core_validate_remote_endpoint_url_json)?["valid"] as? Bool
    #else
    return nil
    #endif
}

nonisolated func appleCoreEstimateTokens(_ text: String) -> Int? {
    #if canImport(NolaCore)
    return text.withCString { Int(nola_v2_estimate_tokens($0)) }
    #else
    return nil
    #endif
}

nonisolated func appleCoreExecuteWebTool(tool: String, arguments: [String: Any]) -> (ok: Bool, payload: Any)? {
    #if canImport(NolaCore)
    guard let obj = coreJSONCall(["tool": tool, "arguments": arguments], nola_core_web_tool_execute_json),
          let ok = obj["ok"] as? Bool, let payload = obj["payload"] else { return nil }
    return (ok, payload)
    #else
    return nil
    #endif
}

nonisolated let appleCoreDefaultContextWindowTokens: Int = 262_144

nonisolated func appleCoreContextBudget(
    contextWindowTokens: Int? = nil, reasoningEnabled: Bool = false, maxOutputTokens: Int? = nil,
    compactThresholdTokens: Int? = nil, overflowOccurred: Bool = false
) -> [String: Any]? {
    #if canImport(NolaCore)
    var payload: [String: Any] = ["reasoning_enabled": reasoningEnabled]
    if let contextWindowTokens, contextWindowTokens >= 512 { payload["context_window_tokens"] = contextWindowTokens }
    if let maxOutputTokens { payload["max_output_tokens"] = maxOutputTokens }
    if let compactThresholdTokens, compactThresholdTokens >= 1_024 { payload["compact_threshold_tokens"] = compactThresholdTokens }
    if overflowOccurred { payload["overflow_occurred"] = true }
    return coreJSONCall(payload, nola_core_context_budget_json)
    #else
    return nil
    #endif
}

nonisolated func appleCoreResolveContextWindow(_ configured: Int?, reasoningEnabled: Bool = false, overflowOccurred: Bool = false) -> Int {
    if let resolved = appleCoreContextBudget(contextWindowTokens: configured, reasoningEnabled: reasoningEnabled, overflowOccurred: overflowOccurred)?["context_window_tokens"] as? Int, resolved >= 4_096 { return resolved }
    let base = (configured ?? 0) >= 512 ? min(configured!, 4_000_000) : appleCoreDefaultContextWindowTokens
    return overflowOccurred ? max(base / 2, 4_096) : base
}

nonisolated func appleCoreDiscoverLanHosts(timeoutMs: Int = 900) -> [[String: Any]] {
    #if canImport(NolaCore)
    return (coreJSONCall(["timeout_ms": timeoutMs], nola_core_lan_discover_json)?["hosts"] as? [[String: Any]]) ?? []
    #else
    return []
    #endif
}

nonisolated func appleCorePlanAutomation(_ request: [String: Any]) -> [String: Any]? {
    #if canImport(NolaCore)
    return coreJSONCall(request, nola_core_automation_plan_json)
    #else
    return nil
    #endif
}

nonisolated final class AppleCoreAgentTurnPump: @unchecked Sendable {
    #if canImport(NolaCore)
    private var handle: OpaquePointer?
    #endif
    private let lock = NSLock()
    static var isAvailable: Bool {
        #if canImport(NolaCore)
        return nola_core_agent_turn_abi_version() == 1
        #else
        return false
        #endif
    }
    #if canImport(NolaCore)
    init?(application: OpaquePointer, request: [String: Any]) {
        guard let reqData = try? JSONSerialization.data(withJSONObject: request) else { return nil }
        var errPtr: UnsafeMutablePointer<CChar>? = nil
        let raw = reqData.withUnsafeBytes { nola_core_agent_turn_start(application, $0.bindMemory(to: UInt8.self).baseAddress, $0.count, &errPtr) }
        if let errPtr { nola_core_free_c_string(errPtr) }
        guard let raw else { return nil }
        self.handle = raw
    }
    private func currentHandle() -> OpaquePointer? { lock.lock(); defer { lock.unlock() }; return handle }
    #endif
    func poll(waitMs: UInt32 = 200) -> [String: Any]? {
        #if canImport(NolaCore)
        guard let current = currentHandle() else { return ["kind": "eof"] }
        guard let ptr = nola_core_agent_turn_poll(current, waitMs) else { return nil }
        defer { nola_core_free_c_string(ptr) }
        return (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
        #else
        return ["kind": "eof"]
        #endif
    }
    @discardableResult func respond(_ payload: [String: Any]) -> Bool {
        #if canImport(NolaCore)
        guard let current = currentHandle() else { return false }
        return (coreJSONCall(payload) { nola_core_agent_turn_respond(current, $0, $1) }?["ok"] as? Bool) == true
        #else
        return false
        #endif
    }
    func cancel() {
        #if canImport(NolaCore)
        if let current = currentHandle() { nola_core_agent_turn_cancel(current) }
        #endif
    }
    func close() {
        #if canImport(NolaCore)
        lock.lock(); let current = handle; handle = nil; lock.unlock()
        if let current { nola_core_agent_turn_cancel(current); nola_core_agent_turn_free(current) }
        #endif
    }
    deinit { close() }
}

nonisolated final class AppleModelCatalogTransport: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private static let budget = AppleModelCatalogBudget()
    private let lock = NSLock(); private let limit = 2 * 1024 * 1024
    private var continuation: CheckedContinuation<(Data, URLResponse), Error>?
    private var session: URLSession?; private var response: URLResponse?
    private var body = Data(); private var finished = false

    static func fetch(_ request: URLRequest, configuration: URLSessionConfiguration = .ephemeral, timeout: TimeInterval = 10) async throws -> (Data, URLResponse) {
        try Task.checkCancellation()
        guard budget.acquire() else { throw URLError(.resourceUnavailable) }
        defer { budget.release() }
        configuration.urlCredentialStorage = nil; configuration.httpCookieStorage = nil; configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = timeout; configuration.timeoutIntervalForResource = timeout
        let transport = AppleModelCatalogTransport()
        let result = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { transport.start(request, configuration: configuration, continuation: $0) }
        } onCancel: { transport.finish(.failure(CancellationError())) }
        try Task.checkCancellation(); return result
    }

    private func start(_ request: URLRequest, configuration: URLSessionConfiguration, continuation: CheckedContinuation<(Data, URLResponse), Error>) {
        lock.lock()
        guard !finished else { lock.unlock(); continuation.resume(throwing: CancellationError()); return }
        self.continuation = continuation
        let session = URLSession(configuration: configuration, delegate: self, delegateQueue: nil)
        self.session = session; let task = session.dataTask(with: request); lock.unlock(); task.resume()
    }

    private func finish(_ result: Result<(Data, URLResponse), Error>) {
        lock.lock()
        guard !finished else { lock.unlock(); return }
        finished = true; let cont = continuation, sess = session
        continuation = nil; session = nil; body = Data(); response = nil; lock.unlock()
        sess?.invalidateAndCancel(); cont?.resume(with: result)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse, completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard let http = response as? HTTPURLResponse else { completionHandler(.cancel); finish(.failure(URLError(.badServerResponse))); return }
        let maxBytes = (200..<300).contains(http.statusCode) ? limit : 64 * 1024
        guard response.expectedContentLength <= Int64(maxBytes) else { completionHandler(.cancel); finish(.failure(URLError(.dataLengthExceedsMaximum))); return }
        lock.lock(); let active = !finished; if active { self.response = response }; lock.unlock()
        completionHandler(active ? .allow : .cancel)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        lock.lock(); guard !finished else { lock.unlock(); return }
        guard data.count <= limit - body.count else { lock.unlock(); finish(.failure(URLError(.dataLengthExceedsMaximum))); return }
        body.append(data); lock.unlock()
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.lock()
        let result: Result<(Data, URLResponse), Error> = error.map { .failure($0) } ?? response.map { .success((body, $0)) } ?? .failure(URLError(.badServerResponse))
        lock.unlock(); finish(result)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse, newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

private nonisolated final class AppleModelCatalogBudget: @unchecked Sendable {
    private let lock = NSLock(); private var active = 0
    func acquire() -> Bool { lock.lock(); defer { lock.unlock() }; guard active < 3 else { return false }; active += 1; return true }
    func release() { lock.lock(); defer { lock.unlock() }; active -= 1 }
}

nonisolated enum AppleModelCatalogDiscovery {
    struct Model: Equatable, Sendable {
        let id, displayName: String
        var reasoningLevels: [String] = []
        var contextWindow: Int64? = nil; var outputLimit: Int64? = nil
        var modalities: [String] = []
        var reasoningSupported: Bool? = nil; var summarySupported: Bool? = nil
        var toolCalls: Bool? = nil; var samplingParameters: Bool? = nil; var imageGeneration: Bool? = nil

        static func fromCoreEntry(_ entry: [String: Any], fallback: Model? = nil, includeImageGeneration: Bool = true) -> Model? {
            guard let id = (entry["model_id"] as? String) ?? fallback?.id, !id.isEmpty else { return nil }
            let caps = entry["execution_capabilities"] as? [String: Any]
            return Model(
                id: id, displayName: (entry["display_name"] as? String) ?? fallback?.displayName ?? id,
                reasoningLevels: (entry["reasoning_levels"] as? [String]) ?? fallback?.reasoningLevels ?? [],
                contextWindow: (entry["context_window"] as? NSNumber)?.int64Value ?? fallback?.contextWindow,
                outputLimit: (entry["output_limit"] as? NSNumber)?.int64Value ?? fallback?.outputLimit,
                modalities: (entry["modalities"] as? [String]) ?? fallback?.modalities ?? [],
                reasoningSupported: (caps?["reasoning"] as? Bool) ?? fallback?.reasoningSupported,
                summarySupported: (entry["summary_supported"] as? Bool) ?? fallback?.summarySupported,
                toolCalls: (caps?["toolCalls"] as? Bool) ?? fallback?.toolCalls,
                samplingParameters: (caps?["samplingParameters"] as? Bool) ?? fallback?.samplingParameters,
                imageGeneration: includeImageGeneration ? ((caps?["imageGeneration"] as? Bool) ?? (caps?["image_generation"] as? Bool) ?? fallback?.imageGeneration) : fallback?.imageGeneration
            )
        }

        func catalogData(wireProtocol: String) throws -> Data {
            var entry: [String: Any] = [
                "model_id": id, "display_name": displayName, "protocol": wireProtocol,
                "context_window": contextWindow.map { $0 as Any } ?? NSNull(), "output_limit": outputLimit.map { $0 as Any } ?? NSNull(),
                "modalities": modalities, "reasoning_levels": reasoningLevels,
                "summary_supported": summarySupported.map { $0 as Any } ?? NSNull(), "execution_capabilities": NSNull()
            ]
            if reasoningSupported != nil || !reasoningLevels.isEmpty || toolCalls != nil || samplingParameters != nil || imageGeneration != nil {
                var caps: [String: Any] = ["toolCalls": toolCalls ?? true, "imageInput": modalities.isEmpty ? true : modalities.contains("image"),
                                           "reasoning": reasoningSupported ?? !reasoningLevels.isEmpty, "samplingParameters": samplingParameters ?? false]
                if let imageGeneration { caps["imageGeneration"] = imageGeneration }
                entry["execution_capabilities"] = caps
            }
            return try JSONSerialization.data(withJSONObject: entry)
        }
    }

    enum DiscoveryError: LocalizedError {
        case httpStatus(Int, String?), responseTooLarge(Int), invalidPayload, localNetworkProhibited(String)
        var errorDescription: String? {
            switch self {
            case .httpStatus(let code, let detail): return (detail?.isEmpty == false) ? "HTTP \(code): \(detail!)" : "HTTP \(code) \(HTTPURLResponse.localizedString(forStatusCode: code))"
            case .responseTooLarge(let bytes): return "Model catalog response exceeded size limit (\(bytes) bytes)"
            case .invalidPayload: return "Endpoint did not return a valid OpenAI/Anthropic model list (expected JSON with 'data' array)"
            case .localNetworkProhibited(let host): return "macOS blocked local network access to \(host) (Local network prohibited). Enable Nola in System Settings → Privacy & Security → Local Network, then try again."
            }
        }
    }

    static func request(endpoint: String, wireProtocol: String, secret: String) throws -> URLRequest {
        guard let base = URL(string: endpoint), var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { throw URLError(.badURL) }
        let path = c.path.trimmingCharacters(in: CharacterSet(charactersIn: "/")), basePath = path.isEmpty ? "" : "/" + path
        if path.isEmpty { c.path = wireProtocol == "gemini" ? "/v1beta/models" : "/v1/models" }
        else if path.hasSuffix("/models") { c.path = basePath }
        else if wireProtocol == "anthropic" && path != "v1" && !path.hasSuffix("/v1") { c.path = basePath + "/v1/models" }
        else if wireProtocol == "gemini" && !["v1beta", "v1"].contains(where: { path == $0 || path.hasSuffix("/" + $0) }) { c.path = basePath + "/v1beta/models" }
        else { c.path = basePath + "/models" }
        guard let url = c.url else { throw URLError(.badURL) }
        var req = URLRequest(url: url); req.timeoutInterval = 15
        if wireProtocol == "anthropic" { req.setValue("2023-06-01", forHTTPHeaderField: "anthropic-version") }
        if !secret.isEmpty {
            let (h, v) = wireProtocol == "anthropic" ? ("x-api-key", secret) : wireProtocol == "gemini" ? ("x-goog-api-key", secret) : ("Authorization", "Bearer " + secret)
            req.setValue(v, forHTTPHeaderField: h)
        }
        return req
    }

    static func parse(data: Data, response: URLResponse, wireProtocol: String = "chat_completions") throws -> [Model] {
        guard let http = response as? HTTPURLResponse else { throw URLError(.badServerResponse) }
        guard (200..<300).contains(http.statusCode) else { throw DiscoveryError.httpStatus(http.statusCode, extractErrorMessage(from: data)) }
        guard data.count <= 8 * 1024 * 1024 else { throw DiscoveryError.responseTooLarge(data.count) }
        guard let obj = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let models = (obj["data"] as? [[String: Any]]) ?? (obj["models"] as? [[String: Any]]) else { throw DiscoveryError.invalidPayload }
        #if canImport(NolaCore)
        if let rawStr = String(data: data, encoding: .utf8),
           let resp = coreJSONCall(["wire_protocol": wireProtocol, "raw_json": rawStr], nola_core_model_catalog_parse_json),
           resp["ok"] as? Bool == true, let coreModels = resp["models"] as? [[String: Any]] {
            return coreModels.compactMap { Model.fromCoreEntry($0) }
        }
        #endif
        return models.compactMap { e in
            if let m = e["supportedGenerationMethods"] as? [String], !m.isEmpty, !m.contains(where: { $0.caseInsensitiveCompare("generateContent") == .orderedSame }) { return nil }
            guard let rawId = (e["id"] as? String) ?? (e["name"] as? String), !rawId.isEmpty else { return nil }
            let id = rawId.hasPrefix("models/") ? String(rawId.dropFirst("models/".count)) : rawId
            var levels: [String] = []
            for raw in (e["supported_reasoning_levels"] ?? e["reasoning_levels"]) as? [Any] ?? [] {
                if let effort = (raw as? String) ?? ((raw as? [String: Any])?["effort"] as? String), !effort.isEmpty, !levels.contains(effort) { levels.append(effort) }
            }
            let limits = e["limit"] as? [String: Any] ?? [:], top = e["top_provider"] as? [String: Any] ?? [:], arch = e["architecture"] as? [String: Any] ?? [:]
            let modes = (e["modalities"] as? [String: Any])?["input"] as? [String] ?? e["modalities"] as? [String] ?? arch["input_modalities"] as? [String] ?? []
            let params = e["supported_parameters"] as? [String] ?? []
            let supportsReasoning = params.contains("reasoning") || params.contains("include_reasoning") || params.contains("reasoning_effort")
            if levels.isEmpty, supportsReasoning { levels = ["none", "low", "medium", "high"] }
            return Model(
                id: id, displayName: e["display_name"] as? String ?? e["name"] as? String ?? id, reasoningLevels: levels,
                contextWindow: integer(e["context_window"] ?? limits["context"] ?? e["context_length"] ?? e["max_model_len"] ?? e["max_context_length"] ?? top["context_length"]),
                outputLimit: integer(e["max_output_tokens"] ?? limits["output"] ?? top["max_completion_tokens"]), modalities: modes,
                reasoningSupported: boolean(e["reasoning"]) ?? (supportsReasoning ? true : nil),
                summarySupported: boolean(e["supports_reasoning_summary_parameter"]),
                toolCalls: boolean(e["tool_call"]) ?? (params.isEmpty ? nil : params.contains("tools")),
                samplingParameters: boolean(e["temperature"]) ?? (params.isEmpty ? nil : params.contains("temperature"))
            )
        }
    }

    private static func extractErrorMessage(from data: Data) -> String? {
        guard !data.isEmpty, data.count <= 64 * 1024, let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return nil }
        let msg = ((json["error"] as? [String: Any])?["message"] as? String) ?? (json["message"] as? String) ?? (json["error"] as? String)
        return (msg?.isEmpty == false) ? String(msg!.prefix(240)) : nil
    }
    private static func boolean(_ v: Any?) -> Bool? { guard let n = v as? NSNumber, CFGetTypeID(n) == CFBooleanGetTypeID() else { return nil }; return n.boolValue }
    private static func integer(_ v: Any?) -> Int64? { guard let n = v as? NSNumber, CFGetTypeID(n) != CFBooleanGetTypeID(), let i = Int64(n.stringValue), i > 0 else { return nil }; return i }

    static func propsRequest(endpoint: String, secret: String) -> URLRequest? {
        guard let base = URL(string: endpoint), var c = URLComponents(url: base, resolvingAgainstBaseURL: false) else { return nil }
        var segs = c.path.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
        if segs.last == "models" { segs.removeLast() }; if segs.last == "v1" { segs.removeLast() }
        c.path = segs.isEmpty ? "/props" : "/" + segs.joined(separator: "/") + "/props"; c.query = nil
        guard let url = c.url else { return nil }
        var req = URLRequest(url: url); req.timeoutInterval = 3
        if !secret.isEmpty { req.setValue("Bearer " + secret, forHTTPHeaderField: "Authorization") }
        return req
    }

    static func enrichWithProps(models: [Model], data: Data, response: URLResponse) -> [Model] {
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return models }
        #if canImport(NolaCore)
        if let propsStr = String(data: data, encoding: .utf8) {
            let coreIn = models.compactMap { m -> [String: Any]? in
                guard let d = try? m.catalogData(wireProtocol: "chat_completions") else { return nil }
                return (try? JSONSerialization.jsonObject(with: d)) as? [String: Any]
            }
            if let resp = coreJSONCall(["models": coreIn, "props_json": propsStr], nola_core_model_catalog_enrich_props_json),
               resp["ok"] as? Bool == true, let enriched = resp["models"] as? [[String: Any]], enriched.count == models.count {
                return enriched.enumerated().compactMap { Model.fromCoreEntry($0.element, fallback: models[$0.offset]) }
            }
        }
        #endif
        let caps = obj["chat_template_caps"] as? [String: Any] ?? [:], mods = obj["modalities"] as? [String: Any] ?? [:]
        let gen = obj["default_generation_settings"] as? [String: Any] ?? [:], genParams = gen["params"] as? [String: Any] ?? [:]
        let tpl = obj["chat_template"] as? String ?? "", alias = (obj["model_alias"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let supportsReasoning = boolean(caps["supports_preserve_reasoning"]) ?? ((tpl.contains("enable_thinking") || tpl.contains("<think>")) ? true : nil)
        let supportsTools = boolean(caps["supports_tool_calls"]) ?? boolean(caps["supports_tools"])
        let vision = boolean(mods["vision"]) == true, audio = boolean(mods["audio"]) == true
        let ctx = integer(gen["n_ctx"]), out = integer(genParams["n_predict"])
        return models.map { orig in
            guard models.count == 1 || (alias?.isEmpty == false && orig.id.caseInsensitiveCompare(alias!) == .orderedSame) else { return orig }
            var u = orig; u.contextWindow = u.contextWindow ?? ctx; u.outputLimit = u.outputLimit ?? out; u.toolCalls = u.toolCalls ?? supportsTools
            for (flag, mode) in [(vision, "image"), (audio, "audio")] where flag {
                if u.modalities.isEmpty { u.modalities = ["text"] }; if !u.modalities.contains(mode) { u.modalities.append(mode) }
            }
            if let supportsReasoning {
                u.reasoningSupported = u.reasoningSupported ?? supportsReasoning
                if supportsReasoning, u.reasoningLevels.isEmpty { u.reasoningLevels = ["none", "low", "medium", "high"] }
            }
            return u
        }
    }

    static func discover(endpoint: String, wireProtocol: String, secret: String) async throws -> [Model] {
        #if canImport(NolaCore)
        return try await Task.detached(priority: .userInitiated) {
            guard let obj = coreJSONCall(["endpoint": endpoint, "wire_protocol": wireProtocol, "api_key": secret], nola_core_model_catalog_discover_json) else { throw URLError(.badServerResponse) }
            if obj["ok"] as? Bool != true {
                let errMsg = (obj["error"] as? String) ?? "Model discovery failed"
                if errMsg.localizedCaseInsensitiveContains("local network prohibited") { throw DiscoveryError.localNetworkProhibited(URL(string: endpoint)?.host ?? endpoint) }
                throw NSError(domain: "Nola.ModelCatalogDiscovery", code: 1, userInfo: [NSLocalizedDescriptionKey: errMsg])
            }
            return ((obj["models"] as? [[String: Any]]) ?? []).compactMap { Model.fromCoreEntry($0, includeImageGeneration: false) }
        }.value
        #else
        let primary = try request(endpoint: endpoint, wireProtocol: wireProtocol, secret: secret)
        do {
            let (data, response) = try await AppleModelCatalogTransport.fetch(primary)
            var models: [Model]
            do { models = try parse(data: data, response: response, wireProtocol: wireProtocol) }
            catch DiscoveryError.httpStatus(404, _) {
                guard let url = primary.url, var c = URLComponents(url: url, resolvingAgainstBaseURL: false),
                      !c.path.contains("/v1/models"), c.path.hasSuffix("/models") else { throw DiscoveryError.httpStatus(404, nil) }
                c.path = String(c.path.dropLast("/models".count)) + "/v1/models"
                guard let fbURL = c.url else { throw DiscoveryError.httpStatus(404, nil) }
                var fb = primary; fb.url = fbURL
                let (fbData, fbResp) = try await AppleModelCatalogTransport.fetch(fb)
                models = try parse(data: fbData, response: fbResp, wireProtocol: wireProtocol)
            }
            if wireProtocol != "anthropic" && wireProtocol != "gemini", !models.isEmpty,
               models.contains(where: { $0.reasoningLevels.isEmpty || $0.outputLimit == nil || $0.toolCalls == nil }),
               let propsReq = propsRequest(endpoint: endpoint, secret: secret),
               let (pData, pResp) = try? await AppleModelCatalogTransport.fetch(propsReq, timeout: 3) {
                models = enrichWithProps(models: models, data: pData, response: pResp)
            }
            return models
        } catch {
            if String(describing: error).localizedCaseInsensitiveContains("local network prohibited") { throw DiscoveryError.localNetworkProhibited(primary.url?.host ?? endpoint) }
            throw error
        }
        #endif
    }
}

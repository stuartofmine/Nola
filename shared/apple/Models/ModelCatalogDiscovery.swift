// SPDX-License-Identifier: Apache-2.0
import Foundation
import CoreFoundation
#if canImport(NolaCore)
import NolaCore
#endif

/// Shared Apple bridge to Core-owned tool presentation metadata (`display_category`, `is_plumbing`).
nonisolated func appleCoreToolPresentationMeta(_ rawName: String) -> (displayCategory: String, isPlumbing: Bool)? {
    #if canImport(NolaCore)
    let bytes = Data(rawName.utf8)
    let ptr = bytes.withUnsafeBytes { buf in
        nola_core_tool_metadata_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
    }
    guard let ptr else { return nil }
    defer { nola_core_free_c_string(ptr) }
    guard let obj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
          let category = obj["display_category"] as? String else { return nil }
    return (category, (obj["is_plumbing"] as? Bool) ?? false)
    #else
    return nil
    #endif
}

/// Shared Apple bridge to Core-owned remote endpoint URL validation.
nonisolated func appleCoreValidateRemoteEndpointURL(_ raw: String) -> Bool? {
    #if canImport(NolaCore)
    let bytes = Data(raw.utf8)
    let ptr = bytes.withUnsafeBytes { buf in
        nola_core_validate_remote_endpoint_url_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
    }
    guard let ptr else { return nil }
    defer { nola_core_free_c_string(ptr) }
    guard let obj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
          let valid = obj["valid"] as? Bool else { return nil }
    return valid
    #else
    return nil
    #endif
}

/// Shared Apple bridge to Core-owned UTF-8/CJK token estimator (`nola_v2_estimate_tokens`).
nonisolated func appleCoreEstimateTokens(_ text: String) -> Int? {
    #if canImport(NolaCore)
    return text.withCString { cstr in
        Int(nola_v2_estimate_tokens(cstr))
    }
    #else
    return nil
    #endif
}

/// Shared Apple bridge to Core-owned DNS-pinned SSRF-safe `web_fetch` / `web_search`.
nonisolated func appleCoreExecuteWebTool(tool: String, arguments: [String: Any]) -> (ok: Bool, payload: Any)? {
    #if canImport(NolaCore)
    guard let reqData = try? JSONSerialization.data(withJSONObject: ["tool": tool, "arguments": arguments]) else {
        return nil
    }
    let ptr = reqData.withUnsafeBytes { buf in
        nola_core_web_tool_execute_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
    }
    guard let ptr else { return nil }
    defer { nola_core_free_c_string(ptr) }
    guard let obj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
          let ok = obj["ok"] as? Bool,
          let payload = obj["payload"] else { return nil }
    return (ok, payload)
    #else
    return nil
    #endif
}

/// Authoritative Core default context window when a model does not declare one (256K tokens).
nonisolated let appleCoreDefaultContextWindowTokens: Int = 262_144

/// Shared Apple bridge to Core-owned authoritative `ContextBudget` calculation (`nola_core_context_budget_json`).
nonisolated func appleCoreContextBudget(
    contextWindowTokens: Int? = nil,
    reasoningEnabled: Bool = false,
    maxOutputTokens: Int? = nil,
    compactThresholdTokens: Int? = nil,
    overflowOccurred: Bool = false
) -> [String: Any]? {
    #if canImport(NolaCore)
    var payload: [String: Any] = [
        "reasoning_enabled": reasoningEnabled
    ]
    if let contextWindowTokens, contextWindowTokens >= 512 {
        payload["context_window_tokens"] = contextWindowTokens
    }
    if let maxOutputTokens { payload["max_output_tokens"] = maxOutputTokens }
    if let compactThresholdTokens, compactThresholdTokens >= 1_024 {
        payload["compact_threshold_tokens"] = compactThresholdTokens
    }
    if overflowOccurred { payload["overflow_occurred"] = true }
    guard let reqData = try? JSONSerialization.data(withJSONObject: payload) else { return nil }
    let ptr = reqData.withUnsafeBytes { buf in
        nola_core_context_budget_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
    }
    guard let ptr else { return nil }
    defer { nola_core_free_c_string(ptr) }
    return (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
    #else
    return nil
    #endif
}

/// Resolve effective context window via Core policy: explicit model window when >= 512, else 256K;
/// halves dynamically (`/ 2`, floored at 4,096) when `overflowOccurred` is true.
nonisolated func appleCoreResolveContextWindow(
    _ configured: Int?,
    reasoningEnabled: Bool = false,
    overflowOccurred: Bool = false
) -> Int {
    if let budget = appleCoreContextBudget(
        contextWindowTokens: configured,
        reasoningEnabled: reasoningEnabled,
        overflowOccurred: overflowOccurred
    ), let resolved = budget["context_window_tokens"] as? Int, resolved >= 4_096 {
        return resolved
    }
    let base: Int
    if let configured, configured >= 512 {
        base = min(configured, 4_000_000)
    } else {
        base = appleCoreDefaultContextWindowTokens
    }
    return overflowOccurred ? max(base / 2, 4_096) : base
}

/// Shared Apple bridge to Core-owned UDP LAN host discovery (`nola_core_lan_discover_json`).
nonisolated func appleCoreDiscoverLanHosts(timeoutMs: Int = 900) -> [[String: Any]] {
    #if canImport(NolaCore)
    guard let reqData = try? JSONSerialization.data(withJSONObject: ["timeout_ms": timeoutMs]) else { return [] }
    let ptr = reqData.withUnsafeBytes { buf in
        nola_core_lan_discover_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
    }
    guard let ptr else { return [] }
    defer { nola_core_free_c_string(ptr) }
    guard let obj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
          let hosts = obj["hosts"] as? [[String: Any]] else { return [] }
    return hosts
    #else
    return []
    #endif
}

/// Shared Apple bridge to Core-owned Automation 5-field cron/recurrence planner (`nola_core_automation_plan_json`).
nonisolated func appleCorePlanAutomation(_ request: [String: Any]) -> [String: Any]? {
    #if canImport(NolaCore)
    guard let reqData = try? JSONSerialization.data(withJSONObject: request) else { return nil }
    let ptr = reqData.withUnsafeBytes { buf in
        nola_core_automation_plan_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
    }
    guard let ptr else { return nil }
    defer { nola_core_free_c_string(ptr) }
    return (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
    #else
    return nil
    #endif
}

/// Shared Apple handle wrapping Core's unified `AgentEngine` multi-step turn pump (`nola_core_agent_turn_*`).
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
        let raw = reqData.withUnsafeBytes { buf in
            nola_core_agent_turn_start(application, buf.bindMemory(to: UInt8.self).baseAddress, buf.count, &errPtr)
        }
        if let errPtr { nola_core_free_c_string(errPtr) }
        guard let raw else { return nil }
        self.handle = raw
    }
    #endif

    func poll(waitMs: UInt32 = 200) -> [String: Any]? {
        #if canImport(NolaCore)
        lock.lock()
        let current = handle
        lock.unlock()
        guard let current else { return ["kind": "eof"] }
        guard let ptr = nola_core_agent_turn_poll(current, waitMs) else { return nil }
        defer { nola_core_free_c_string(ptr) }
        return (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
        #else
        return ["kind": "eof"]
        #endif
    }

    @discardableResult
    func respond(_ payload: [String: Any]) -> Bool {
        #if canImport(NolaCore)
        lock.lock()
        let current = handle
        lock.unlock()
        guard let current,
              let data = try? JSONSerialization.data(withJSONObject: payload) else { return false }
        let ptr = data.withUnsafeBytes { buf in
            nola_core_agent_turn_respond(current, buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
        }
        guard let ptr else { return false }
        defer { nola_core_free_c_string(ptr) }
        let obj = (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
        return (obj?["ok"] as? Bool) == true
        #else
        return false
        #endif
    }

    func cancel() {
        #if canImport(NolaCore)
        lock.lock()
        let current = handle
        lock.unlock()
        if let current { nola_core_agent_turn_cancel(current) }
        #endif
    }

    func close() {
        #if canImport(NolaCore)
        lock.lock()
        let current = handle
        handle = nil
        lock.unlock()
        if let current {
            nola_core_agent_turn_cancel(current)
            nola_core_agent_turn_free(current)
        }
        #endif
    }

    deinit {
        close()
    }
}

/// Directory reads never follow redirects or accumulate an unbounded response.
nonisolated final class AppleModelCatalogTransport: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    private static let budget = AppleModelCatalogBudget()
    private let lock = NSLock()
    private var continuation: CheckedContinuation<(Data, URLResponse), Error>?
    private var session: URLSession?
    private var response: URLResponse?
    private var body = Data()
    private var finished = false
    private let limit = 2 * 1024 * 1024

    static func fetch(_ request: URLRequest, configuration: URLSessionConfiguration = .ephemeral, timeout: TimeInterval = 10) async throws -> (Data, URLResponse) {
        try Task.checkCancellation()
        guard budget.acquire() else { throw URLError(.resourceUnavailable) }
        defer { budget.release() }
        configuration.urlCredentialStorage = nil
        configuration.httpCookieStorage = nil
        configuration.urlCache = nil
        configuration.timeoutIntervalForRequest = timeout
        configuration.timeoutIntervalForResource = timeout
        let transport = AppleModelCatalogTransport()
        // Consume bounded data chunks on URLSession's delegate queue. Iterating
        // millions of individual AsyncBytes could keep the model picker busy
        // long after the response arrived.
        let result = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                transport.start(request, configuration: configuration, continuation: continuation)
            }
        } onCancel: {
            transport.finish(.failure(CancellationError()))
        }
        try Task.checkCancellation()
        return result
    }

    private func start(_ request: URLRequest, configuration: URLSessionConfiguration,
                       continuation: CheckedContinuation<(Data, URLResponse), Error>) {
        lock.lock()
        guard !finished else {
            lock.unlock()
            continuation.resume(throwing: CancellationError())
            return
        }
        self.continuation = continuation
        let session = URLSession(configuration: configuration, delegate: self, delegateQueue: nil)
        self.session = session
        let task = session.dataTask(with: request)
        lock.unlock()
        task.resume()
    }

    private func finish(_ result: Result<(Data, URLResponse), Error>) {
        lock.lock()
        guard !finished else { lock.unlock(); return }
        finished = true
        let continuation = continuation, session = session
        self.continuation = nil; self.session = nil
        body = Data(); response = nil
        lock.unlock()
        session?.invalidateAndCancel()
        continuation?.resume(with: result)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        guard let http = response as? HTTPURLResponse else {
            completionHandler(.cancel)
            finish(.failure(URLError(.badServerResponse)))
            return
        }
        let maxBytes = (200..<300).contains(http.statusCode) ? limit : 64 * 1024
        guard response.expectedContentLength <= Int64(maxBytes) else {
            completionHandler(.cancel)
            finish(.failure(URLError(.dataLengthExceedsMaximum)))
            return
        }
        lock.lock()
        let active = !finished
        if active { self.response = response }
        lock.unlock()
        completionHandler(active ? .allow : .cancel)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        lock.lock()
        guard !finished else { lock.unlock(); return }
        guard data.count <= limit - body.count else {
            lock.unlock()
            finish(.failure(URLError(.dataLengthExceedsMaximum)))
            return
        }
        body.append(data)
        lock.unlock()
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        lock.lock()
        let result: Result<(Data, URLResponse), Error>
        if let error { result = .failure(error) }
        else if let response { result = .success((body, response)) }
        else { result = .failure(URLError(.badServerResponse)) }
        lock.unlock()
        finish(result)
    }

    func urlSession(_ session: URLSession, task: URLSessionTask,
                    willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest,
                    completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

private nonisolated final class AppleModelCatalogBudget: @unchecked Sendable {
    private let lock = NSLock()
    private var active = 0
    func acquire() -> Bool {
        lock.lock(); defer { lock.unlock() }
        guard active < 3 else { return false }
        active += 1
        return true
    }
    func release() {
        lock.lock(); defer { lock.unlock() }
        active -= 1
    }
}


/// Discovery adapts external provider catalogs; enabled profiles remain Core-owned.
nonisolated enum AppleModelCatalogDiscovery {
    struct Model: Equatable, Sendable {
        let id: String
        let displayName: String
        var reasoningLevels: [String] = []
        var contextWindow: Int64? = nil
        var outputLimit: Int64? = nil
        var modalities: [String] = []
        var reasoningSupported: Bool? = nil
        var summarySupported: Bool? = nil
        var toolCalls: Bool? = nil
        var samplingParameters: Bool? = nil
        var imageGeneration: Bool? = nil

        /// Preserve observed metadata at the Core boundary; merely listing a
        /// model never enables it or invents an inference control.
        func catalogData(wireProtocol: String) throws -> Data {
            var entry: [String: Any] = [
                "model_id": id, "display_name": displayName, "protocol": wireProtocol,
                "context_window": contextWindow.map { $0 as Any } ?? NSNull(),
                "output_limit": outputLimit.map { $0 as Any } ?? NSNull(),
                "modalities": modalities, "reasoning_levels": reasoningLevels,
                "summary_supported": summarySupported.map { $0 as Any } ?? NSNull(),
                "execution_capabilities": NSNull()
            ]
            if reasoningSupported != nil || !reasoningLevels.isEmpty || toolCalls != nil || samplingParameters != nil || imageGeneration != nil {
                // Only treat image input as unsupported when the catalog explicitly declares
                // non-empty modalities omitting "image"; absent modality metadata stays optimistic.
                var caps: [String: Any] = [
                    "toolCalls": toolCalls ?? true,
                    "imageInput": modalities.isEmpty ? true : modalities.contains("image"),
                    "reasoning": reasoningSupported ?? !reasoningLevels.isEmpty,
                    "samplingParameters": samplingParameters ?? false
                ]
                if let imageGeneration {
                    caps["imageGeneration"] = imageGeneration
                }
                entry["execution_capabilities"] = caps
            }
            return try JSONSerialization.data(withJSONObject: entry)
        }
    }

    enum DiscoveryError: LocalizedError {
        case httpStatus(Int, String?)
        case responseTooLarge(Int)
        case invalidPayload
        case localNetworkProhibited(String)

        var errorDescription: String? {
            switch self {
            case .httpStatus(let code, let detail):
                if let detail, !detail.isEmpty {
                    return "HTTP \(code): \(detail)"
                }
                return "HTTP \(code) \(HTTPURLResponse.localizedString(forStatusCode: code))"
            case .responseTooLarge(let bytes):
                return "Model catalog response exceeded size limit (\(bytes) bytes)"
            case .invalidPayload:
                return "Endpoint did not return a valid OpenAI/Anthropic model list (expected JSON with 'data' array)"
            case .localNetworkProhibited(let host):
                return "macOS blocked local network access to \(host) (Local network prohibited). Enable Nola in System Settings → Privacy & Security → Local Network, then try again."
            }
        }
    }

    static func request(endpoint: String, wireProtocol: String, secret: String) throws -> URLRequest {
        guard let base = URL(string: endpoint),
              var components = URLComponents(url: base, resolvingAgainstBaseURL: false) else {
            throw URLError(.badURL)
        }
        let path = components.path.trimmingCharacters(in: CharacterSet(charactersIn: "/"))
        let basePath = path.isEmpty ? "" : "/" + path
        if path.isEmpty {
            components.path = wireProtocol == "gemini" ? "/v1beta/models" : "/v1/models"
        } else if path.hasSuffix("/models") {
            components.path = basePath
        } else if wireProtocol == "anthropic" && path != "v1" && !path.hasSuffix("/v1") {
            components.path = basePath + "/v1/models"
        } else if wireProtocol == "gemini" && path != "v1beta" && !path.hasSuffix("/v1beta") && path != "v1" && !path.hasSuffix("/v1") {
            components.path = basePath + "/v1beta/models"
        } else {
            components.path = basePath + "/models"
        }
        guard let url = components.url else { throw URLError(.badURL) }
        var request = URLRequest(url: url)
        request.timeoutInterval = 15
        if wireProtocol == "anthropic" {
            request.setValue("2023-06-01", forHTTPHeaderField: "anthropic-version")
        }
        if !secret.isEmpty {
            if wireProtocol == "anthropic" {
                request.setValue(secret, forHTTPHeaderField: "x-api-key")
            } else if wireProtocol == "gemini" {
                request.setValue(secret, forHTTPHeaderField: "x-goog-api-key")
            } else {
                request.setValue("Bearer " + secret, forHTTPHeaderField: "Authorization")
            }
        }
        return request
    }

    static func parse(data: Data, response: URLResponse, wireProtocol: String = "chat_completions") throws -> [Model] {
        guard let httpResponse = response as? HTTPURLResponse else {
            throw URLError(.badServerResponse)
        }
        guard (200..<300).contains(httpResponse.statusCode) else {
            let detail = extractErrorMessage(from: data)
            throw DiscoveryError.httpStatus(httpResponse.statusCode, detail)
        }
        let maxCatalogBytes = 8 * 1024 * 1024
        guard data.count <= maxCatalogBytes else {
            throw DiscoveryError.responseTooLarge(data.count)
        }
        guard let object = try JSONSerialization.jsonObject(with: data) as? [String: Any],
              let models = (object["data"] as? [[String: Any]]) ?? (object["models"] as? [[String: Any]]) else {
            throw DiscoveryError.invalidPayload
        }
        #if canImport(NolaCore)
        if let rawString = String(data: data, encoding: .utf8),
           let reqData = try? JSONSerialization.data(withJSONObject: ["wire_protocol": wireProtocol, "raw_json": rawString]) {
            let ptr = reqData.withUnsafeBytes { buf in
                nola_core_model_catalog_parse_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
            }
            if let ptr {
                defer { nola_core_free_c_string(ptr) }
                if let respObj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
                   respObj["ok"] as? Bool == true,
                   let coreModels = respObj["models"] as? [[String: Any]] {
                    return coreModels.compactMap { entry -> Model? in
                        guard let id = entry["model_id"] as? String, !id.isEmpty else { return nil }
                        let caps = entry["execution_capabilities"] as? [String: Any]
                        return Model(
                            id: id,
                            displayName: (entry["display_name"] as? String) ?? id,
                            reasoningLevels: (entry["reasoning_levels"] as? [String]) ?? [],
                            contextWindow: (entry["context_window"] as? NSNumber)?.int64Value,
                            outputLimit: (entry["output_limit"] as? NSNumber)?.int64Value,
                            modalities: (entry["modalities"] as? [String]) ?? [],
                            reasoningSupported: caps?["reasoning"] as? Bool,
                            summarySupported: entry["summary_supported"] as? Bool,
                            toolCalls: caps?["toolCalls"] as? Bool,
                            samplingParameters: caps?["samplingParameters"] as? Bool,
                            imageGeneration: (caps?["imageGeneration"] as? Bool) ?? (caps?["image_generation"] as? Bool)
                        )
                    }
                }
            }
        }
        #endif
        return models.compactMap {
            if let methods = $0["supportedGenerationMethods"] as? [String],
               !methods.isEmpty,
               !methods.contains(where: { $0.caseInsensitiveCompare("generateContent") == .orderedSame }) {
                return nil
            }
            guard let rawId = ($0["id"] as? String) ?? ($0["name"] as? String), !rawId.isEmpty else { return nil }
            let id = rawId.hasPrefix("models/") ? String(rawId.dropFirst("models/".count)) : rawId
            let entry = $0
            // An explicitly empty primary list stays empty. Missing metadata is
            // unknown, distinct from an advertised `none` effort.
            let rawLevels = entry["supported_reasoning_levels"] ?? entry["reasoning_levels"]
            var levels: [String] = []
            for raw in rawLevels as? [Any] ?? [] {
                if let effort = (raw as? String) ?? ((raw as? [String: Any])?["effort"] as? String),
                   !effort.isEmpty, !levels.contains(effort) { levels.append(effort) }
            }
            let limits = entry["limit"] as? [String: Any] ?? [:]
            let topProvider = entry["top_provider"] as? [String: Any] ?? [:]
            let architecture = entry["architecture"] as? [String: Any] ?? [:]
            let modes = (entry["modalities"] as? [String: Any])?["input"] as? [String]
                ?? entry["modalities"] as? [String]
                ?? architecture["input_modalities"] as? [String]
                ?? []
            let supportedParameters = entry["supported_parameters"] as? [String] ?? []
            let inferredTools: Bool? = boolean(entry["tool_call"])
                ?? (supportedParameters.isEmpty ? nil : supportedParameters.contains("tools"))
            let supportsReasoningParam = supportedParameters.contains("reasoning")
                || supportedParameters.contains("include_reasoning")
                || supportedParameters.contains("reasoning_effort")
            let inferredReasoning: Bool? = boolean(entry["reasoning"])
                ?? (supportsReasoningParam ? true : nil)
            if levels.isEmpty, supportsReasoningParam {
                levels = ["none", "low", "medium", "high"]
            }
            let inferredSampling: Bool? = boolean(entry["temperature"])
                ?? (supportedParameters.isEmpty ? nil : supportedParameters.contains("temperature"))
            return Model(id: id, displayName: entry["display_name"] as? String ?? entry["name"] as? String ?? id,
                reasoningLevels: levels,
                contextWindow: integer(
                    entry["context_window"]
                        ?? limits["context"]
                        ?? entry["context_length"]
                        ?? entry["max_model_len"]
                        ?? entry["max_context_length"]
                        ?? topProvider["context_length"]
                ),
                outputLimit: integer(
                    entry["max_output_tokens"]
                        ?? limits["output"]
                        ?? topProvider["max_completion_tokens"]
                ),
                modalities: modes, reasoningSupported: inferredReasoning,
                summarySupported: boolean(entry["supports_reasoning_summary_parameter"]),
                toolCalls: inferredTools, samplingParameters: inferredSampling)
        }
    }

    private static func extractErrorMessage(from data: Data) -> String? {
        guard !data.isEmpty, data.count <= 64 * 1024 else { return nil }
        if let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any] {
            if let errObj = json["error"] as? [String: Any],
               let msg = errObj["message"] as? String, !msg.isEmpty {
                return String(msg.prefix(240))
            }
            if let msg = json["message"] as? String, !msg.isEmpty {
                return String(msg.prefix(240))
            }
            if let msg = json["error"] as? String, !msg.isEmpty {
                return String(msg.prefix(240))
            }
        }
        return nil
    }

    private static func boolean(_ value: Any?) -> Bool? {
        guard let value = value as? NSNumber, CFGetTypeID(value) == CFBooleanGetTypeID() else { return nil }
        return value.boolValue
    }

    private static func integer(_ value: Any?) -> Int64? {
        guard let value = value as? NSNumber,
              CFGetTypeID(value) != CFBooleanGetTypeID(),
              let integer = Int64(value.stringValue), integer > 0 else { return nil }
        return integer
    }

    /// Build a best-effort `/props` request for llama.cpp / Strata compatible servers.
    static func propsRequest(endpoint: String, secret: String) -> URLRequest? {
        guard let base = URL(string: endpoint),
              var components = URLComponents(url: base, resolvingAgainstBaseURL: false) else {
            return nil
        }
        var segments = components.path
            .split(separator: "/", omittingEmptySubsequences: true)
            .map(String.init)
        if segments.last == "models" { segments.removeLast() }
        if segments.last == "v1" { segments.removeLast() }
        components.path = segments.isEmpty ? "/props" : "/" + segments.joined(separator: "/") + "/props"
        components.query = nil
        guard let url = components.url else { return nil }
        var request = URLRequest(url: url)
        request.timeoutInterval = 3
        if !secret.isEmpty {
            request.setValue("Bearer " + secret, forHTTPHeaderField: "Authorization")
        }
        return request
    }

    /// Enrich discovered OpenAI-compatible models with capabilities declared by llama.cpp / Strata `/props`.
    static func enrichWithProps(models: [Model], data: Data, response: URLResponse) -> [Model] {
        guard let http = response as? HTTPURLResponse, (200..<300).contains(http.statusCode),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return models
        }
        let templateCaps = object["chat_template_caps"] as? [String: Any] ?? [:]
        let modalitiesObj = object["modalities"] as? [String: Any] ?? [:]
        let genSettings = object["default_generation_settings"] as? [String: Any] ?? [:]
        let genParams = genSettings["params"] as? [String: Any] ?? [:]
        let chatTemplate = object["chat_template"] as? String ?? ""
        #if canImport(NolaCore)
        if let propsStr = String(data: data, encoding: .utf8) {
            let coreIn: [[String: Any]] = models.compactMap { m in
                guard let d = try? m.catalogData(wireProtocol: "chat_completions"),
                      let o = try? JSONSerialization.jsonObject(with: d) as? [String: Any] else { return nil }
                return o
            }
            if let reqData = try? JSONSerialization.data(withJSONObject: ["models": coreIn, "props_json": propsStr]) {
                let ptr = reqData.withUnsafeBytes { buf in
                    nola_core_model_catalog_enrich_props_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
                }
                if let ptr {
                    defer { nola_core_free_c_string(ptr) }
                    if let respObj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
                       respObj["ok"] as? Bool == true,
                       let enriched = respObj["models"] as? [[String: Any]],
                       enriched.count == models.count {
                        return enriched.enumerated().map { idx, entry in
                            let orig = models[idx]
                            let caps = entry["execution_capabilities"] as? [String: Any]
                            return Model(
                                id: (entry["model_id"] as? String) ?? orig.id,
                                displayName: (entry["display_name"] as? String) ?? orig.displayName,
                                reasoningLevels: (entry["reasoning_levels"] as? [String]) ?? orig.reasoningLevels,
                                contextWindow: (entry["context_window"] as? NSNumber)?.int64Value ?? orig.contextWindow,
                                outputLimit: (entry["output_limit"] as? NSNumber)?.int64Value ?? orig.outputLimit,
                                modalities: (entry["modalities"] as? [String]) ?? orig.modalities,
                                reasoningSupported: (caps?["reasoning"] as? Bool) ?? orig.reasoningSupported,
                                summarySupported: (entry["summary_supported"] as? Bool) ?? orig.summarySupported,
                                toolCalls: (caps?["toolCalls"] as? Bool) ?? orig.toolCalls,
                                samplingParameters: (caps?["samplingParameters"] as? Bool) ?? orig.samplingParameters,
                                imageGeneration: (caps?["imageGeneration"] as? Bool) ?? (caps?["image_generation"] as? Bool) ?? orig.imageGeneration
                            )
                        }
                    }
                }
            }
        }
        #endif
        let modelAlias = (object["model_alias"] as? String)?
            .trimmingCharacters(in: .whitespacesAndNewlines)

        let supportsReasoning: Bool? = {
            if let preserve = boolean(templateCaps["supports_preserve_reasoning"]) {
                return preserve
            }
            if chatTemplate.contains("enable_thinking") || chatTemplate.contains("<think>") {
                return true
            }
            return nil
        }()
        let supportsTools: Bool? = boolean(templateCaps["supports_tool_calls"])
            ?? boolean(templateCaps["supports_tools"])
        let supportsVision = boolean(modalitiesObj["vision"]) == true
        let supportsAudio = boolean(modalitiesObj["audio"]) == true
        let propsContext = integer(genSettings["n_ctx"])
        let propsOutput = integer(genParams["n_predict"])

        return models.map { original in
            let matchesTarget = models.count == 1
                || (modelAlias != nil && !modelAlias!.isEmpty && original.id.caseInsensitiveCompare(modelAlias!) == .orderedSame)
            guard matchesTarget else { return original }
            var updated = original
            if updated.contextWindow == nil, let propsContext {
                updated.contextWindow = propsContext
            }
            if updated.outputLimit == nil, let propsOutput {
                updated.outputLimit = propsOutput
            }
            if updated.toolCalls == nil, let supportsTools {
                updated.toolCalls = supportsTools
            }
            if supportsVision {
                if updated.modalities.isEmpty { updated.modalities = ["text"] }
                if !updated.modalities.contains("image") { updated.modalities.append("image") }
            }
            if supportsAudio {
                if updated.modalities.isEmpty { updated.modalities = ["text"] }
                if !updated.modalities.contains("audio") { updated.modalities.append("audio") }
            }
            if let supportsReasoning {
                if updated.reasoningSupported == nil {
                    updated.reasoningSupported = supportsReasoning
                }
                if supportsReasoning, updated.reasoningLevels.isEmpty {
                    updated.reasoningLevels = ["none", "low", "medium", "high"]
                }
            }
            return updated
        }
    }

    static func discover(endpoint: String, wireProtocol: String, secret: String) async throws -> [Model] {
        #if canImport(NolaCore)
        let coreOutcome: Result<[Model], Error> = await Task.detached(priority: .userInitiated) {
            let payload: [String: Any] = [
                "endpoint": endpoint,
                "wire_protocol": wireProtocol,
                "api_key": secret
            ]
            guard let reqData = try? JSONSerialization.data(withJSONObject: payload) else {
                return .failure(URLError(.badURL))
            }
            let ptr = reqData.withUnsafeBytes { buf in
                nola_core_model_catalog_discover_json(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
            }
            guard let ptr else {
                return .failure(URLError(.badServerResponse))
            }
            defer { nola_core_free_c_string(ptr) }
            guard let obj = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any] else {
                return .failure(DiscoveryError.invalidPayload)
            }
            if obj["ok"] as? Bool != true {
                let errMsg = (obj["error"] as? String) ?? "Model discovery failed"
                if errMsg.localizedCaseInsensitiveContains("local network prohibited") {
                    let host = URL(string: endpoint)?.host ?? endpoint
                    return .failure(DiscoveryError.localNetworkProhibited(host))
                }
                return .failure(NSError(domain: "Nola.ModelCatalogDiscovery", code: 1, userInfo: [NSLocalizedDescriptionKey: errMsg]))
            }
            let coreModels = (obj["models"] as? [[String: Any]]) ?? []
            let decoded: [Model] = coreModels.compactMap { entry in
                guard let id = entry["model_id"] as? String, !id.isEmpty else { return nil }
                let caps = entry["execution_capabilities"] as? [String: Any]
                return Model(
                    id: id,
                    displayName: (entry["display_name"] as? String) ?? id,
                    reasoningLevels: (entry["reasoning_levels"] as? [String]) ?? [],
                    contextWindow: (entry["context_window"] as? NSNumber)?.int64Value,
                    outputLimit: (entry["output_limit"] as? NSNumber)?.int64Value,
                    modalities: (entry["modalities"] as? [String]) ?? [],
                    reasoningSupported: caps?["reasoning"] as? Bool,
                    summarySupported: entry["summary_supported"] as? Bool,
                    toolCalls: caps?["toolCalls"] as? Bool,
                    samplingParameters: caps?["samplingParameters"] as? Bool
                )
            }
            return .success(decoded)
        }.value
        return try coreOutcome.get()
        #else
        let primaryRequest = try request(endpoint: endpoint, wireProtocol: wireProtocol, secret: secret)
        do {
            let (data, response) = try await AppleModelCatalogTransport.fetch(primaryRequest)
            var models: [Model]
            do {
                models = try parse(data: data, response: response, wireProtocol: wireProtocol)
            } catch DiscoveryError.httpStatus(404, _) {
                // Retry with `/v1/models` if a custom base path returned 404 on `/models`.
                if let url = primaryRequest.url,
                   var components = URLComponents(url: url, resolvingAgainstBaseURL: false),
                   !components.path.contains("/v1/models"),
                   components.path.hasSuffix("/models") {
                    components.path = String(components.path.dropLast("/models".count)) + "/v1/models"
                    if let fallbackURL = components.url {
                        var fallbackRequest = primaryRequest
                        fallbackRequest.url = fallbackURL
                        let (fbData, fbResponse) = try await AppleModelCatalogTransport.fetch(fallbackRequest)
                        models = try parse(data: fbData, response: fbResponse, wireProtocol: wireProtocol)
                    } else {
                        throw DiscoveryError.httpStatus(404, nil)
                    }
                } else {
                    throw DiscoveryError.httpStatus(404, nil)
                }
            }
            if wireProtocol != "anthropic" && wireProtocol != "gemini",
               !models.isEmpty,
               models.contains(where: { $0.reasoningLevels.isEmpty || $0.outputLimit == nil || $0.toolCalls == nil }),
               let propsReq = propsRequest(endpoint: endpoint, secret: secret) {
                if let (propsData, propsResponse) = try? await AppleModelCatalogTransport.fetch(propsReq, timeout: 3) {
                    models = enrichWithProps(models: models, data: propsData, response: propsResponse)
                }
            }
            return models
        } catch {
            if String(describing: error).localizedCaseInsensitiveContains("local network prohibited") {
                let host = primaryRequest.url?.host ?? endpoint
                throw DiscoveryError.localNetworkProhibited(host)
            }
            throw error
        }
        #endif
    }
}

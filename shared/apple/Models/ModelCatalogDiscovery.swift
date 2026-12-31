// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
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

nonisolated public let appleCoreDefaultContextWindowTokens: Int = 262_144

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

nonisolated func appleCoreApprovalWords(_ request: [String: Any]) -> [String: Any]? {
    #if canImport(NolaCore)
    return coreJSONCall(request, nola_core_approval_words_json)
    #else
    return nil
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
    // Each in-flight call borrows the same owner. close() removes it from
    // circulation and wakes the worker immediately, even during a long poll.
    private nonisolated final class Handle {
        let raw: OpaquePointer
        init(_ raw: OpaquePointer) { self.raw = raw }

        func cancel() {
            withExtendedLifetime(self) { nola_core_agent_turn_cancel(raw) }
        }

        // Rust's Drop joins its worker. Hand off the final release if the
        // last reference happened to be held by a main-thread cancellation.
        private nonisolated struct Release: @unchecked Sendable {
            let raw: OpaquePointer
            func perform() { nola_core_agent_turn_free(raw) }
        }
        deinit {
            let release = Release(raw: raw)
            if Thread.isMainThread {
                DispatchQueue.global(qos: .utility).async { release.perform() }
            } else {
                release.perform()
            }
        }
    }
    private var handle: Handle?
    private let lock = NSLock()
    // Core uses a single-consumer channel. Only polling is serialized.
    private let pollLock = NSLock()
    #endif
    static var isAvailable: Bool {
        #if canImport(NolaCore)
        return nola_core_agent_turn_abi_version() == 1
        #else
        return false
        #endif
    }
    #if canImport(NolaCore)
    convenience init?(application: OpaquePointer, request: [String: Any]) {
        guard let reqData = try? JSONSerialization.data(withJSONObject: request) else { return nil }
        self.init(application: application, requestData: reqData, onFailure: { _ in })
    }
    init?(application: OpaquePointer, requestData: Data, onFailure: (String) -> Void) {
        var errPtr: UnsafeMutablePointer<CChar>? = nil
        let raw = requestData.withUnsafeBytes { nola_core_agent_turn_start(application, $0.bindMemory(to: UInt8.self).baseAddress, $0.count, &errPtr) }
        if let errPtr {
            defer { nola_core_free_c_string(errPtr) }
            if raw == nil { onFailure(String(cString: errPtr)) }
        }
        guard let raw else { return nil }
        self.handle = Handle(raw)
    }
    private func currentHandle() -> Handle? { lock.withLock { handle } }
    #endif
    func poll(waitMs: UInt32 = 200) -> [String: Any]? {
        #if canImport(NolaCore)
        pollLock.lock()
        defer { pollLock.unlock() }
        guard let current = currentHandle() else { return ["kind": "eof"] }
        guard let ptr = withExtendedLifetime(current, { nola_core_agent_turn_poll(current.raw, waitMs) }) else { return nil }
        defer { nola_core_free_c_string(ptr) }
        return (try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr)))) as? [String: Any]
        #else
        return ["kind": "eof"]
        #endif
    }
    @discardableResult func respond(_ payload: [String: Any]) -> Bool {
        #if canImport(NolaCore)
        guard let current = currentHandle() else { return false }
        return withExtendedLifetime(current) {
            (coreJSONCall(payload) { nola_core_agent_turn_respond(current.raw, $0, $1) }?["ok"] as? Bool) == true
        }
        #else
        return false
        #endif
    }
    func cancel() {
        #if canImport(NolaCore)
        currentHandle()?.cancel()
        #endif
    }
    func close() {
        #if canImport(NolaCore)
        let current = lock.withLock { let current = handle; handle = nil; return current }
        current?.cancel()
        #endif
    }
    deinit { close() }
}

nonisolated enum AppleModelCatalogDiscovery {
    /// Keep the complete Rust entry for saving. The picker only needs a name and an ID.
    struct Model: Equatable, Sendable {
        let id: String
        let displayName: String
        let entry: AppleCoreJSONValue

        init(id: String) {
            self.id = id
            displayName = id
            entry = .string(id)
        }

        init(entry: [String: Any]) throws {
            guard let id = entry["model_id"] as? String, !id.isEmpty else { throw DiscoveryError.invalidPayload }
            self.id = id
            displayName = entry["display_name"] as? String ?? id
            self.entry = try AppleCoreJSONValue(foundationValue: entry)
        }
    }

    enum DiscoveryError: LocalizedError {
        case httpStatus(Int, String?), responseTooLarge(Int), invalidPayload, localNetworkProhibited(String)
        var errorDescription: String? {
            switch self {
            case .httpStatus(let code, let detail): return (detail?.isEmpty == false) ? "HTTP \(code): \(detail!)" : "HTTP \(code) \(HTTPURLResponse.localizedString(forStatusCode: code))"
            case .responseTooLarge(let bytes): return String.localizedStringWithFormat(String(localized: "model.setup.catalog_limit"), Int64(bytes))
            case .invalidPayload: return String(localized: "model.setup.discovery_failed")
            case .localNetworkProhibited(let host): return String.localizedStringWithFormat(String(localized: "model.setup.lan_error"), host)
            }
        }
    }

    static func discover(endpoint: String, wireProtocol: String, secret: String) async throws -> [Model] {
        #if canImport(NolaCore)
        try Task.checkCancellation()
        // Rust's synchronous HTTP client waits on its own runtime thread. Run the
        // blocking FFI call on a matching GCD queue, outside Swift's cooperative
        // executor. Cancelling the consumer never commits a late catalog result.
        let response = AsyncThrowingStream<[Model], Error>(bufferingPolicy: .bufferingNewest(1)) { continuation in
            DispatchQueue.global(qos: .default).async(qos: .default, flags: .enforceQoS) {
                do {
                    guard let obj = coreJSONCall(["endpoint": endpoint, "wire_protocol": wireProtocol, "api_key": secret],
                                                 nola_core_model_catalog_discover_json) else {
                        throw URLError(.badServerResponse)
                    }
                    guard obj["ok"] as? Bool == true else {
                        let message = (obj["error"] as? String) ?? String(localized: "model.setup.discovery_failed")
                        if message.localizedCaseInsensitiveContains("local network prohibited") {
                            throw DiscoveryError.localNetworkProhibited(URL(string: endpoint)?.host ?? endpoint)
                        }
                        if message.hasPrefix("HTTP "), let code = Int(message.dropFirst(5).prefix(3)) {
                            throw DiscoveryError.httpStatus(code, nil)
                        }
                        if message == "model catalog response exceeded 8 MiB" {
                            throw DiscoveryError.responseTooLarge(8 * 1024 * 1024)
                        }
                        throw DiscoveryError.invalidPayload
                    }
                    guard let rows = obj["models"] as? [[String: Any]] else { throw DiscoveryError.invalidPayload }
                    continuation.yield(try rows.map(Model.init(entry:)))
                    continuation.finish()
                } catch {
                    continuation.finish(throwing: error)
                }
            }
        }
        var iterator = response.makeAsyncIterator()
        let models = try await iterator.next()
        try Task.checkCancellation()
        guard let models else { throw URLError(.badServerResponse) }
        return models
        #else
        throw DiscoveryError.invalidPayload
        #endif
    }
}

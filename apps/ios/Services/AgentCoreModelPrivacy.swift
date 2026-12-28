// SPDX-License-Identifier: AGPL-3.0-only
// Swift adapter for Core-owned model request redaction.
import Foundation
#if canImport(NolaCore)
import NolaCore
#endif

nonisolated func redactedModelRequestBody(_ data: Data, credential: String, endpoint: String) throws -> Data {
    #if canImport(NolaCore)
    let result = data.withUnsafeBytes { body in
        Data(credential.utf8).withUnsafeBytes { key in
            endpoint.withCString { address in
                nola_core_redact_model_request_for_endpoint(
                    body.bindMemory(to: UInt8.self).baseAddress, body.count,
                    key.bindMemory(to: UInt8.self).baseAddress, key.count, address
                )
            }
        }
    }
    if let result {
        defer { nola_model_privacy_free(result) }
        return Data(bytes: result, count: strlen(result))
    }
    #endif
    throw NolaError.llm(.invalidInput(reason: "Model request privacy filter unavailable."))
}

/// Core-owned tool presentation metadata (`display_category`, `is_plumbing`).
nonisolated struct CoreToolPresentationMeta: Sendable {
    let displayCategory: String
    let isPlumbing: Bool
}

nonisolated func coreToolPresentationMeta(_ toolName: String) -> CoreToolPresentationMeta? {
    #if canImport(NolaCore)
    let data = Data(toolName.utf8)
    let ptr = data.withUnsafeBytes { bytes in
        nola_core_tool_metadata_json(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
    }
    guard let ptr else { return nil }
    defer { nola_core_free_c_string(ptr) }
    guard let json = try? JSONSerialization.jsonObject(with: Data(bytes: ptr, count: strlen(ptr))) as? [String: Any],
          let category = json["display_category"] as? String else { return nil }
    return CoreToolPresentationMeta(
        displayCategory: category,
        isPlumbing: (json["is_plumbing"] as? Bool) ?? false
    )
    #else
    return nil
    #endif
}

/// The account owner opens the stream without exposing credentials. The
/// shared client takes ownership of the returned stream, never the application.
nonisolated protocol CoreAccountStreamSource: Sendable {
    func startAccountStream(_ request: Data) throws -> OpaquePointer
}

/// Remote LLM streaming client shared by the Apple targets.
nonisolated enum CoreRemoteLlmStreamClient {
    static var isAvailable: Bool {
        #if canImport(NolaCore)
        return nola_core_llm_stream_abi_version() == 1
        #else
        return false
        #endif
    }

    static func stream(
        payload: [String: Any],
        application: (any CoreAccountStreamSource)? = nil,
        producer: LLMStreamProducerControl? = nil
    ) -> AsyncThrowingStream<LLMStreamEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task.detached(priority: .userInitiated) {
                #if canImport(NolaCore)
                do {
                    let reqData = try JSONSerialization.data(withJSONObject: payload)
                    let handle: OpaquePointer
                    if let application {
                        handle = try application.startAccountStream(reqData)
                    } else {
                        var errPtr: UnsafeMutablePointer<CChar>? = nil
                        let stream = reqData.withUnsafeBytes { bytes in
                            nola_core_llm_stream_start(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count, &errPtr)
                        }
                        defer { if let errPtr { nola_core_free_c_string(errPtr) } }
                        guard let stream else {
                            if let errPtr { throw NolaError.llm(.invalidInput(reason: String(cString: errPtr))) }
                            throw NolaError.llm(.notConfigured)
                        }
                        handle = stream
                    }
                    defer {
                        nola_core_llm_stream_cancel(handle)
                        nola_core_llm_stream_free(handle)
                    }
                    var receivedText = false
                    while true {
                        if Task.isCancelled {
                            nola_core_llm_stream_cancel(handle)
                            throw CancellationError()
                        }
                        guard let rawPtr = nola_core_llm_stream_poll(handle, 100) else { break }
                        let evData = Data(bytes: rawPtr, count: strlen(rawPtr))
                        nola_core_free_c_string(rawPtr)
                        guard let ev = try? JSONSerialization.jsonObject(with: evData) as? [String: Any],
                              let kind = ev["kind"] as? String else { continue }
                        switch kind {
                        case "stream_reset":
                            receivedText = false
                            continuation.yield(.streamReset)
                        case "idle":
                            continue
                        case "eof":
                            throw NolaError.llm(.network(URLError(.networkConnectionLost)))
                        case "text_delta":
                            if let text = ev["text"] as? String, !text.isEmpty {
                                receivedText = true
                                continuation.yield(.textDelta(text))
                            }
                        case "reasoning_delta":
                            if let text = ev["text"] as? String, !text.isEmpty {
                                continuation.yield(.reasoningDelta(text))
                            }
                        case "tool_call_delta":
                            let idx = (ev["index"] as? NSNumber)?.intValue ?? 0
                            let callId = ev["call_id"] as? String ?? ""
                            let name = ev["name"] as? String ?? ""
                            let argsDelta = ev["arguments_delta"] as? String ?? ""
                            continuation.yield(.toolCallDelta(.init(
                                index: idx,
                                callId: callId,
                                capabilityId: name,
                                argumentsDelta: argsDelta
                            )))
                        case "usage":
                            let inputTok = (ev["input_tokens"] as? NSNumber)?.intValue
                            let outputTok = (ev["output_tokens"] as? NSNumber)?.intValue
                            let totalTok = (inputTok != nil && outputTok != nil) ? (inputTok! + outputTok!) : nil
                            continuation.yield(.usage(.init(
                                promptTokens: inputTok,
                                cachedInputTokens: (ev["cache_read_tokens"] as? NSNumber)?.intValue,
                                cacheWriteInputTokens: (ev["cache_write_tokens"] as? NSNumber)?.intValue,
                                completionTokens: outputTok,
                                totalTokens: totalTok,
                                reasoningTokens: (ev["reasoning_tokens"] as? NSNumber)?.intValue
                            )))
                        case "continuation":
                            if let val = ev["value"],
                               let data = try? JSONSerialization.data(withJSONObject: val),
                               let text = String(data: data, encoding: .utf8) {
                                continuation.yield(.continuation(text))
                            }
                        case "completed":
                            // A provider can return a complete response without any SSE text deltas.
                            if !receivedText, let text = ev["content"] as? String, !text.isEmpty {
                                continuation.yield(.textDelta(text))
                            }
                            let finish = ev["stop_reason"] as? String ?? "stop"
                            continuation.yield(.completed(finishReason: finish))
                            continuation.finish()
                            return
                        case "error":
                            let msg = ev["message"] as? String ?? "Core remote LLM stream error"
                            let status = (ev["status_code"] as? NSNumber)?.intValue
                            if let status {
                                throw NolaError.llm(.providerFailure(
                                    code: "HTTP_\(status)",
                                    message: msg,
                                    retryable: status == 429 || status >= 500
                                ))
                            }
                            throw NolaError.llm(.invalidResponse(reason: msg))
                        default:
                            continue
                        }
                    }
                    try Task.checkCancellation()
                    throw NolaError.llm(.network(URLError(.networkConnectionLost)))
                } catch {
                    continuation.finish(throwing: error)
                }
                #else
                continuation.finish(throwing: NolaError.llm(.invalidInput(reason: "NolaCore unavailable")))
                #endif
            }
            producer?.install(task)
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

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

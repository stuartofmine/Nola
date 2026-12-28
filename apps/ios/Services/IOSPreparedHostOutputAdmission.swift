// SPDX-License-Identifier: AGPL-3.0-only
// Non-secret execution facts for the shared output admission boundary.
import Foundation
import CryptoKit

@MainActor
enum IOSPreparedHostOutputAdmission {
    static func httpRoute(configuration: OpenAIProvider.Config, provider: String,
                          chatGPTPlan: IOSChatGPTPlanRoute? = nil) throws -> AgentCoreJSONValue {
        let endpointURL = chatGPTPlan.flatMap { URL(string: $0.endpoint) } ?? configuration.baseURL
        guard var url = URLComponents(url: endpointURL, resolvingAgainstBaseURL: false),
              let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              let host = url.host, !host.isEmpty,
              url.user == nil, url.password == nil, url.fragment == nil else {
            throw IOSApplicationRuntimeError.rejected("Invalid non-secret model route")
        }
        let query = url.percentEncodedQuery
        url.percentEncodedQuery = nil
        url.scheme = scheme
        url.host = host.lowercased()
        if (scheme == "http" && url.port == 80) || (scheme == "https" && url.port == 443) { url.port = nil }
        if url.percentEncodedPath.isEmpty { url.percentEncodedPath = "/" }
        guard let endpoint = url.string else { throw IOSApplicationRuntimeError.invalidResponse }
        let wireProtocol: String
        let field: String
        switch configuration.wireProtocol {
        case .chatCompletions:
            wireProtocol = "chat_completions"
            field = (configuration.executionCapabilities.chatOutputTokenField ?? .auto)
                .requestKey(baseURL: configuration.baseURL)
        case .responses:
            wireProtocol = "responses"
            field = "max_output_tokens"
        case .anthropic:
            wireProtocol = "anthropic"
            field = "max_tokens"
        case .gemini:
            wireProtocol = "gemini"
            field = "maxOutputTokens"
        }
        // Core verifies canonical URL spelling. Do not decode/re-encode path
        // escapes to imitate WHATWG normalization or conceal a different route.
        let credential: AgentCoreJSONValue = chatGPTPlan.map {
            .object(["kind": .string("account"), "account_id": .string($0.account)])
        } ?? source(!configuration.apiKey.isEmpty)
        return .object([
            "kind": .string("http"), "protocol": .string(chatGPTPlan?.wireProtocol ?? wireProtocol), "siwc_account": .null,
            "output_token_field": .string(field), "provider": .string(provider),
            "endpoint": .string(endpoint), "model": .string(chatGPTPlan?.model ?? configuration.model),
            "endpoint_query_sha256": query.map { .string(sha($0)) } ?? .null,
            "endpoint_query_source": source(query != nil),
            "credential_sha256": .string(sha(configuration.apiKey)),
            "credential_source": credential,
        ])
    }

    static func nativeRoute(modelID: String) -> AgentCoreJSONValue {
        .object(["kind": .string("native"), "adapter": .string("mlx"),
            "adapter_contract_revision": .number(1), "model_id": .string(modelID), "profile_ref": .null])
    }

    static func admit(route: AgentCoreJSONValue, outputTokens: Int,
        using runtime: IOSApplicationRuntime) throws -> AgentCoreJSONValue {
        guard outputTokens > 0 else { throw IOSApplicationRuntimeError.invalidResponse }
        let limits: AgentCoreJSONValue = .object(["route": route,
            "max_input_tokens": .null, "max_output_tokens": .null, "max_total_tokens": .null])
        let preference: AgentCoreJSONValue = .object(["explicit": .number(Double(outputTokens))])
        let admitted = try runtime.admitHostOutput(routes: [limits], preference: preference)
        try requireExact(admitted, route: route, outputTokens: outputTokens)
        return admitted
    }

    static func requireExact(_ admission: AgentCoreJSONValue, route: AgentCoreJSONValue, outputTokens: Int) throws {
        guard case .object(let object) = admission,
              case .object(let resolved)? = object["resolved"],
              resolved["tokens"] == .number(Double(outputTokens)),
              case .array(let routes)? = object["routes"], routes.count == 1,
              case .object(let limits) = routes[0], limits["route"] == route else {
            throw IOSApplicationRuntimeError.rejected("Model output admission does not match execution")
        }
    }

    private static func source(_ present: Bool) -> AgentCoreJSONValue {
        .object(["kind": .string(present ? "ephemeral" : "none")])
    }

    private static func sha(_ value: String) -> String {
        SHA256.hash(data: Data(value.utf8)).map { String(format: "%02x", $0) }.joined()
    }
}

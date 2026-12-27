// SPDX-License-Identifier: AGPL-3.0-only
// Rust context_prepare response shared by both Apple clients.

import Foundation
#if canImport(NolaCore)
import NolaCore
#endif

nonisolated enum AppleContextPreparation {
    static func prepare<Input: Encodable, Output: Decodable>(_ input: Input, as: Output.Type) -> Output? {
#if canImport(NolaCore)
        guard nola_core_context_engine_abi_version() == 1,
              let data = try? JSONEncoder().encode(input) else { return nil }
        let pointer = data.withUnsafeBytes { bytes in
            nola_core_context_prepare(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
        guard let pointer else { return nil }
        defer { nola_core_free_c_string(pointer) }
        return try? JSONDecoder().decode(Output.self, from: Data(bytes: pointer, count: strlen(pointer)))
#else
        return nil
#endif
    }
}

nonisolated public struct AppleContextMetrics: Codable, Equatable, Sendable {
    public let messageTokens: Int
    public let toolSchemaTokens: Int
    public let totalPromptTokens: Int
    public let promptTokenLimit: Int
    public let reservedOutputTokens: Int
    public let usagePercent: Double
    public let beforeTokens: Int
    public let afterTokens: Int
    public let triggerTokens: Int
    public let targetTokens: Int
    public let archiveMessageCount: Int
    public let transactionCount: Int

    enum CodingKeys: String, CodingKey {
        case messageTokens = "message_tokens"
        case toolSchemaTokens = "tool_schema_tokens"
        case totalPromptTokens = "total_prompt_tokens"
        case promptTokenLimit = "prompt_token_limit"
        case reservedOutputTokens = "reserved_output_tokens"
        case usagePercent = "usage_percent"
        case beforeTokens = "before_tokens"
        case afterTokens = "after_tokens"
        case triggerTokens = "trigger_tokens"
        case targetTokens = "target_tokens"
        case archiveMessageCount = "archive_message_count"
        case transactionCount = "transaction_count"
    }
}

nonisolated public struct AppleContextComponentMetric<Kind: Codable & Equatable & Sendable>: Codable, Equatable, Sendable {
    public let kind: Kind
    public let usedTokens: Int
    public let droppedTokens: Int
    public let truncatedTokens: Int
    public let usedIds: [String]
    public let droppedIds: [String]
    public let truncatedIds: [String]

    enum CodingKeys: String, CodingKey {
        case kind
        case usedTokens = "used_tokens"
        case droppedTokens = "dropped_tokens"
        case truncatedTokens = "truncated_tokens"
        case usedIds = "used_ids"
        case droppedIds = "dropped_ids"
        case truncatedIds = "truncated_ids"
    }
}

nonisolated public struct AppleContextArchiveRequest<Message: Codable & Equatable & Sendable>: Codable, Equatable, Sendable {
    public let archiveId: String
    public let archiveDigest: String
    public let messageIndices: [Int]
    public let messageIds: [String]
    public let messages: [Message]
    public let existingSummary: String?
    public let targetSummaryTokens: Int

    enum CodingKeys: String, CodingKey {
        case archiveId = "archive_id"
        case archiveDigest = "archive_digest"
        case messageIndices = "message_indices"
        case messageIds = "message_ids"
        case messages
        case existingSummary = "existing_summary"
        case targetSummaryTokens = "target_summary_tokens"
    }
}

nonisolated public struct AppleContextResponse<Message: Codable & Equatable & Sendable, Tool: Codable & Equatable & Sendable, Kind: Codable & Equatable & Sendable>: Codable, Equatable, Sendable {
    public let schemaVersion: Int
    public let action: String
    public let messages: [Message]
    public let tools: [Tool]
    public let payloadDigest: String
    public let changed: Bool
    public let reason: String
    public let metrics: AppleContextMetrics
    public let componentMetrics: [AppleContextComponentMetric<Kind>]
    public let archiveRequest: AppleContextArchiveRequest<Message>?

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case action, messages, tools
        case payloadDigest = "payload_digest"
        case changed, reason, metrics
        case componentMetrics = "component_metrics"
        case archiveRequest = "archive_request"
    }
}

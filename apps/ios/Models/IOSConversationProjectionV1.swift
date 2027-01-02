// SPDX-License-Identifier: AGPL-3.0-only
// Versioned iOS decoder for the UI-neutral Core conversation projection.

import Foundation

nonisolated struct IOSConversationProjectionV1: Decodable, Equatable, Sendable {
    let contractVersion: UInt32
    let conversationID: String
    let revision: UInt64
    let title: String
    let messages: [Message]
    let activeRun: RunActivity?
    let contextUsage: ContextUsage
    let surface: Surface

    typealias Message = AppleConversationProjectionV1.Message<Part>
    typealias Role = AppleConversationProjectionV1.Role
    typealias MessageState = AppleConversationProjectionV1.MessageState

    typealias ActivityState = AppleConversationProjectionV1.ActivityState
    typealias AffectedResource = AppleConversationProjectionV1.AffectedResource

    /// The public and Core paths share one lossless integer codec. Decoding
    /// through a second Double-only tree would round Tool and history facts.
    typealias StructuredValue = AgentCoreJSONValue

    /// The kinds of parts that Core writes.
    enum Part: Decodable, Equatable, Sendable {
        case text(TextPart)
        case reasoning(ReasoningPart)
        case tool(ToolPart)
        case attachment(AttachmentPart)
        case uiSurface(AppleUISurfacePart)
        /// Core notes a compaction among the calls. It is a place in the chat, not a call to open.
        case compaction(id: String, revision: UInt64, title: String)
        case error(id: String, revision: UInt64, code: String, displayKey: String, recoverable: Bool)

        var partID: String {
            switch self {
            case .compaction(let id, _, _), .error(let id, _, _, _, _): id
            case .text(let value): value.partID
            case .reasoning(let value): value.partID
            case .tool(let value): value.partID
            case .attachment(let value): value.partID
            case .uiSurface(let value): value.partID
            }
        }

        private enum CodingKeys: String, CodingKey {
            case kind, revision, code, recoverable, partID = "part_id", displayKey = "display_key"
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            let kind = try v.decode(String.self, forKey: .kind)
            switch kind {
            case "text": self = .text(try TextPart(from: decoder))
            case "reasoning": self = .reasoning(try ReasoningPart(from: decoder))
            case "tool":
                let tool = try ToolPart(from: decoder)
                if let title = Self.compactionTitle(tool) {
                    self = .compaction(id: tool.partID, revision: tool.revision, title: title)
                } else {
                    self = .tool(tool)
                }
            case "attachment": self = .attachment(try AttachmentPart(from: decoder))
            case "ui_surface": self = .uiSurface(try AppleUISurfacePart(from: decoder))
            case "error":
                self = .error(id: try v.decode(String.self, forKey: .partID), revision: try v.decode(UInt64.self, forKey: .revision),
                    code: try v.decode(String.self, forKey: .code), displayKey: try v.decode(String.self, forKey: .displayKey),
                    recoverable: try v.decode(Bool.self, forKey: .recoverable))
            default: throw DecodingError.dataCorruptedError(forKey: .kind, in: v, debugDescription: "Unsupported projection Part kind: \(kind)")
            }
        }

        private static func compactionTitle(_ tool: ToolPart) -> String? {
            guard tool.capabilityID == "context.compacted", tool.state == .completed else { return nil }
            let input = tool.input.journalObject, output = tool.output?.journalObject
            func count(_ key: String) -> Int? {
                (input?[key] ?? output?[key])?.journalInt64.flatMap { Int(exactly: $0) }
            }
            let after = count("tokens_after")
            let title = AppleV2StreamEventPayload.compactionSummary(tokensBefore: count("tokens_before"), tokensAfter: after)
            guard after == nil, let raw = tool.summary ?? output?["summary"]?.journalString,
                  !raw.isEmpty, raw != tool.capabilityID else { return title }
            return title + " · " + AppleToolSummary.localized(raw, capabilityID: tool.capabilityID)
        }
    }

    typealias RunActivity = AppleConversationProjectionV1.RunActivity

    struct CacheUsage: Codable, Equatable, Sendable {
        let input_tokens: UInt64?
        let read_tokens: UInt64?
        let write_tokens: UInt64?
        let hit_rate_bps: UInt16?
        let is_compaction: Bool
    }

    // Conversation totals count requests. Only per-request usage has is_compaction.
    struct ConversationCacheUsage: Decodable, Equatable, Sendable {
        let input_tokens: UInt64?
        let read_tokens: UInt64?
        let write_tokens: UInt64?
        let hit_rate_bps: UInt16?
        let reported_requests: UInt64
        let unreported_requests: UInt64
    }

    typealias ContextBreakdown = AppleConversationProjectionV1.ContextBreakdown

    struct ContextUsage: Decodable, Equatable, Sendable {
        var breakdown: ContextBreakdown? = nil
        var measurement: IOSContextMeasurement? = nil
        var promptCacheMeasurement: IOSContextMeasurement? = nil
        var promptCacheDiagnostic: AgentCorePromptCacheDiagnostic? = nil
        var cacheUsage: CacheUsage? = nil
        var conversationCacheUsage: ConversationCacheUsage? = nil
        let usedTokens: UInt64; let windowTokens: UInt64; let promptTokenLimit: UInt64; let estimated: Bool; let measuredAtRevision: UInt64
        private enum CodingKeys: String, CodingKey {
            case measurement
            case breakdown = "context_breakdown"
            case promptCacheMeasurement = "prompt_cache_measurement"
            case promptCacheDiagnostic = "prompt_cache_diagnostic"
            case cacheUsage = "cache_usage"; case conversationCacheUsage = "conversation_cache_usage"; case estimated
            case usedTokens = "used_tokens"; case windowTokens = "context_window_tokens"
            case promptTokenLimit = "prompt_token_limit"; case measuredAtRevision = "measured_at_revision"
        }
    }

    typealias Surface = AppleConversationProjectionV1.Surface

    private enum CodingKeys: String, CodingKey { case revision, title, messages, surface; case contractVersion = "contract_version"; case conversationID = "conversation_id"; case activeRun = "active_run"; case contextUsage = "context_usage" }
    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        contractVersion = try v.decode(UInt32.self, forKey: .contractVersion)
        guard contractVersion == 1 else { throw DecodingError.dataCorruptedError(forKey: .contractVersion, in: v, debugDescription: "Unsupported conversation projection contract") }
        conversationID = try v.decode(String.self, forKey: .conversationID)
        revision = try v.decode(UInt64.self, forKey: .revision)
        title = try v.decode(String.self, forKey: .title)
        messages = try v.decode([Message].self, forKey: .messages)
        activeRun = try v.decodeIfPresent(RunActivity.self, forKey: .activeRun)
        contextUsage = try v.decode(ContextUsage.self, forKey: .contextUsage)
        surface = try v.decodeIfPresent(Surface.self, forKey: .surface)
            ?? Surface.derived(revision: revision, messages: messages, activeRun: activeRun)
    }
}

extension AppleConversationProjectionV1 {
    typealias StructuredValue = AgentCoreJSONValue
}

extension AppleConversationProjectionV1.Surface {
    nonisolated static func derived(
        revision: UInt64,
        messages: [IOSConversationProjectionV1.Message],
        activeRun: IOSConversationProjectionV1.RunActivity?
    ) -> Self {
        let live = messages.last { message in
            message.role == .assistant && (message.state == .pending || message.state == .running)
        }
        let archived = messages.flatMap(\.parts).compactMap { part -> String? in
            guard let state = part.activityState,
                  state == .completed || state == .sealed || state == .cancelled || state == .failed
            else { return nil }
            return part.partID
        }
        let hasVisibleText = live?.parts.contains { part in
            guard case .text(let value) = part, value.isDisclosed else { return false }
            return !value.markdown.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        } ?? false
        return Self(
            revision: revision,
            committedMessageIDs: messages
                .filter { $0.messageID != live?.messageID }
                .map(\.messageID),
            liveMessageID: live?.messageID,
            currentActivityPartID: activeRun?.activePartID,
            archivedActivityPartIDs: archived,
            showAssistantPlaceholder: live != nil && !hasVisibleText
        )
    }
}

private extension IOSConversationProjectionV1.Part {
    nonisolated var activityState: IOSConversationProjectionV1.ActivityState? {
        switch self {
        case .reasoning(let value): return value.state
        case .tool(let value): return value.state
        default:
            return nil
        }
    }
}

nonisolated protocol ConversationProjectionStore: AnyObject {
    func loadConversationProjection(conversationId: UUID) throws -> IOSConversationProjectionV1
    func loadConversationProjectionWindow(
        conversationId: UUID,
        beforeOrdinal: Int64?,
        limit: Int,
        contentByteLimit: Int
    ) throws -> IOSConversationProjectionWindowV1
}

nonisolated struct IOSConversationProjectionWindowV1: Decodable, Equatable, Sendable {
    let projection: IOSConversationProjectionV1
    let eventSequence: UInt64
    let totalMessageCount: UInt64
    let beforeOrdinal: Int64?
    let hasMore: Bool
    let assistantJournalHeads: [IOSAssistantJournalCursor]

    init(projection: IOSConversationProjectionV1, eventSequence: UInt64, totalMessageCount: UInt64,
         beforeOrdinal: Int64?, hasMore: Bool, assistantJournalHeads: [IOSAssistantJournalCursor] = []) {
        self.projection = projection; self.eventSequence = eventSequence
        self.totalMessageCount = totalMessageCount; self.beforeOrdinal = beforeOrdinal
        self.hasMore = hasMore; self.assistantJournalHeads = assistantJournalHeads
    }

    init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        projection = try v.decode(IOSConversationProjectionV1.self, forKey: .projection)
        eventSequence = try v.decode(UInt64.self, forKey: .eventSequence)
        totalMessageCount = try v.decode(UInt64.self, forKey: .totalMessageCount)
        beforeOrdinal = try v.decodeIfPresent(Int64.self, forKey: .beforeOrdinal)
        hasMore = try v.decode(Bool.self, forKey: .hasMore)
        if let heads = try? v.decode([IOSAssistantJournalCursor].self, forKey: .assistantJournalHeads) {
            assistantJournalHeads = heads
        } else {
            assistantJournalHeads = []
        }
    }

    private enum CodingKeys: String, CodingKey {
        case projection
        case eventSequence = "event_sequence"
        case totalMessageCount = "total_message_count"
        case beforeOrdinal = "before_ordinal"
        case hasMore = "has_more"
        case assistantJournalHeads = "assistant_journal_heads"
    }
}

extension IOSConversationProjectionV1.StructuredValue {
    nonisolated var displayText: String {
        switch self {
        case .null: return "null"
        case .bool(let value): return value ? "true" : "false"
        case .signedInteger(let value): return String(value)
        case .unsignedInteger(let value): return String(value)
        case .number(let value):
            // Manual Double values keep the established small-number display,
            // without a trapping cast at the signed integer boundary.
            if let integer = Int64(exactly: value) { return String(integer) }
            return String(value)
        case .string(let value): return value
        case .array(let values): return "[" + values.map(\.displayText).joined(separator: ", ") + "]"
        case .object(let values):
            return "{" + values.keys.sorted().map { "\($0): \(values[$0]?.displayText ?? "null")" }.joined(separator: ", ") + "}"
        }
    }
}

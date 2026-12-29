// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

/// A persisted v2 tool may carry its presentation hint as a string.
/// Live journal entries can wrap the same hint in an inline text value.
/// Missing or unfamiliar hints use the capability table. Tool identity and
/// state remain strictly decoded by the enclosing Part.
nonisolated struct AppleToolExecutionStageHint: Decodable, Sendable {
    let value: String?
    private enum Key: CodingKey { case kind, value }

    init(from decoder: Decoder) throws {
        let stage: String?
        if let text = try? decoder.singleValueContainer().decode(String.self) {
            stage = text
        } else if let fields = try? decoder.container(keyedBy: Key.self),
                  (try? fields.decode(String.self, forKey: .kind)) == "inline" {
            stage = try? fields.decode(String.self, forKey: .value)
        } else {
            stage = nil
        }
        value = stage.flatMap { !$0.isEmpty && $0.utf8.count <= 64 ? $0 : nil }
    }
}

/// Shared wire types for the Core conversation projection.
nonisolated enum AppleConversationProjectionV1 {
    nonisolated struct ContextBreakdown: Codable, Hashable, Sendable {
        let systemTokens, toolsTokens, memoryTokens, historyTokens, outputReservedTokens, remainingTokens, contextWindowTokens: UInt64
        private enum CodingKeys: String, CodingKey {
            case systemTokens = "system_tokens", toolsTokens = "tools_tokens", memoryTokens = "memory_tokens"
            case historyTokens = "history_tokens", outputReservedTokens = "output_reserved_tokens"
            case remainingTokens = "remaining_tokens", contextWindowTokens = "context_window_tokens"
        }
        init(systemTokens: UInt64 = 0, toolsTokens: UInt64 = 0, memoryTokens: UInt64 = 0, historyTokens: UInt64 = 0, outputReservedTokens: UInt64 = 0, remainingTokens: UInt64 = 0, contextWindowTokens: UInt64 = 0) {
            self.systemTokens = systemTokens; self.toolsTokens = toolsTokens; self.memoryTokens = memoryTokens
            self.historyTokens = historyTokens; self.outputReservedTokens = outputReservedTokens
            self.remainingTokens = remainingTokens; self.contextWindowTokens = contextWindowTokens
        }
        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            systemTokens = try c.decodeIfPresent(UInt64.self, forKey: .systemTokens) ?? 0
            toolsTokens = try c.decodeIfPresent(UInt64.self, forKey: .toolsTokens) ?? 0
            memoryTokens = try c.decodeIfPresent(UInt64.self, forKey: .memoryTokens) ?? 0
            historyTokens = try c.decodeIfPresent(UInt64.self, forKey: .historyTokens) ?? 0
            outputReservedTokens = try c.decodeIfPresent(UInt64.self, forKey: .outputReservedTokens) ?? 0
            remainingTokens = try c.decodeIfPresent(UInt64.self, forKey: .remainingTokens) ?? 0
            contextWindowTokens = try c.decodeIfPresent(UInt64.self, forKey: .contextWindowTokens) ?? 0
        }
    }

    enum Role: String, Decodable, Equatable, Sendable { case user, assistant, system }

    enum ActivityState: String, Decodable, Equatable, Sendable {
        case pending, running, completed, sealed, cancelled, failed
        case waitingForPermission = "waiting_for_permission", waitingForInput = "waiting_for_input"
    }

    struct RunActivity: Decodable, Equatable, Sendable {
        let runID: String; let state: ActivityState; let activePartID, displayKey: String?; let progress: Double?
        private enum CodingKeys: String, CodingKey {
            case state, progress, runID = "run_id", activePartID = "active_part_id", displayKey = "display_key"
        }
    }

    struct Surface: Decodable, Equatable, Sendable {
        let revision: UInt64
        let committedMessageIDs: [String]
        let liveMessageID, currentActivityPartID: String?
        let archivedActivityPartIDs: [String]
        let showAssistantPlaceholder: Bool
        private enum CodingKeys: String, CodingKey {
            case revision, committedMessageIDs = "committed_message_ids", liveMessageID = "live_message_id"
            case currentActivityPartID = "current_activity_part_id", archivedActivityPartIDs = "archived_activity_part_ids"
            case showAssistantPlaceholder = "show_assistant_placeholder"
        }
    }

    nonisolated struct ReasoningPart: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64; let state: ActivityState; let title: String; let summary: String?
        private enum CodingKeys: String, CodingKey { case revision, state, title, summary, partID = "part_id" }
    }

    struct AffectedResource: Decodable, Equatable, Sendable {
        let resourceType, uri, operation: String
        private enum CodingKeys: String, CodingKey { case uri, operation, resourceType = "resource_type" }
    }

    private struct SourceKey: CodingKey {
        let stringValue: String; let intValue: Int? = nil
        init?(stringValue: String) { self.stringValue = stringValue }
        init?(intValue: Int) { nil }
    }

    nonisolated struct ToolExecutionSource: Decodable, Equatable, Sendable {
        #if os(macOS)
        static let model = ToolExecutionSource()
        private init() { kind = .model; cell = nil }
        #endif
        enum Kind: String, Decodable, Sendable { case model, codeCell = "code_cell" }
        let kind: Kind; let cell: CodeCellIdentity?
        private enum CodingKeys: String, CodingKey { case kind, cell }

        init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            kind = try values.decode(Kind.self, forKey: .kind)
            let keys = try decoder.container(keyedBy: SourceKey.self)
            guard Set(keys.allKeys.map(\.stringValue)) == (kind == .model ? ["kind"] : ["kind", "cell"]) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unexpected tool execution source fields"))
            }
            cell = try values.decodeIfPresent(CodeCellIdentity.self, forKey: .cell)
            guard (kind == .codeCell) == (cell != nil) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Tool execution source and cell identity disagree"))
            }
        }
    }

    nonisolated struct CodeCellIdentity: Decodable, Equatable, Sendable {
        let hostID, conversationID, turnID, parentCallID, cellID, generation: String
        private enum CodingKeys: String, CodingKey, CaseIterable {
            case hostID = "host_id", conversationID = "conversation_id", turnID = "turn_id"
            case parentCallID = "parent_call_id", cellID = "cell_id", generation
        }

        init(from decoder: Decoder) throws {
            let keys = try decoder.container(keyedBy: SourceKey.self)
            guard Set(keys.allKeys.map(\.stringValue)) == Set(CodingKeys.allCases.map(\.rawValue)) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Code cell identity requires exactly six owner fields"))
            }
            let v = try decoder.container(keyedBy: CodingKeys.self)
            hostID = try v.decode(String.self, forKey: .hostID)
            conversationID = try v.decode(String.self, forKey: .conversationID)
            turnID = try v.decode(String.self, forKey: .turnID)
            parentCallID = try v.decode(String.self, forKey: .parentCallID)
            cellID = try v.decode(String.self, forKey: .cellID)
            generation = try v.decode(String.self, forKey: .generation)
            guard [hostID, conversationID, turnID, parentCallID, cellID, generation].allSatisfy({
                !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && $0.utf8.count <= 512
                    && $0.unicodeScalars.allSatisfy { !CharacterSet.controlCharacters.contains($0) }
            }) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Invalid code cell provenance identity"))
            }
        }
    }

    nonisolated struct SourcePart<Evidence: Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64; let sourceID, title, uri: String
        let mimeType, snippet: String?; let evidence: Evidence?
        private enum CodingKeys: String, CodingKey {
            case revision, title, uri, snippet, evidence, partID = "part_id", sourceID = "source_id", mimeType = "mime_type"
        }
    }

    nonisolated struct AttachmentPart: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64; let attachmentID, name: String
        let mimeType: String?; let uri: String; let operation: String?
        private enum CodingKeys: String, CodingKey {
            case revision, name, uri, operation, partID = "part_id", attachmentID = "attachment_id", mimeType = "mime_type"
        }
    }

    struct ModelAttemptFailure: Decodable, Equatable, Sendable { let code, message: String; let retryable: Bool }

    struct ModelAttemptPart: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64; let state: ActivityState; let attemptID: String
        let provider, model: String?; let failure: ModelAttemptFailure
        let fallbackAttemptID, fallbackProvider, fallbackModel: String?
        private enum CodingKeys: String, CodingKey {
            case revision, state, provider, model, failure, partID = "part_id", attemptID = "attempt_id"
            case fallbackAttemptID = "fallback_attempt_id", fallbackProvider = "fallback_provider", fallbackModel = "fallback_model"
        }
    }

    struct HistoricalProjection: Decodable, Equatable, Sendable {
        let owner: StructuredValue; let canonicalRevision: Int64; let source: StructuredValue?
        let schema: String?; let canonicalKind: String; let binding: String?
        let status: Status; let fields: [String: Field]; let canonicalText: TextPreview?

        var expertMentions: AppleExpertMentions? {
            guard canonicalKind == "text", case .complete(let value)? = fields["expert_mentions"] else { return nil }
            return try? AppleJSONCodec.decoder.decode(AppleExpertMentions.self, from: AppleJSONCodec.encoder.encode(value))
        }

        struct TextPreview: Decodable, Equatable, Sendable {
            let text: String; let totalUTF8Bytes: UInt64
            private enum CodingKeys: String, CodingKey { case text, totalUTF8Bytes = "total_utf8_bytes" }
        }
        struct Status: Decodable, Equatable, Sendable {
            enum State: String, Decodable { case supported, deferred, unsupported, notLoaded = "not_loaded" }
            let state: State; let code, reason: String?
        }
        enum Field: Decodable, Equatable, Sendable {
            case complete(StructuredValue), deferred(StructuredValue)
            private enum Keys: String, CodingKey { case availability, value, locator }
            init(from decoder: Decoder) throws {
                let v = try decoder.container(keyedBy: Keys.self)
                switch try v.decode(String.self, forKey: .availability) {
                case "complete": self = .complete(try v.decode(StructuredValue.self, forKey: .value))
                case "deferred": self = .deferred(try v.decode(StructuredValue.self, forKey: .locator))
                default: throw DecodingError.dataCorruptedError(forKey: .availability, in: v, debugDescription: "Unknown historical availability")
                }
            }
        }
        private enum CodingKeys: String, CodingKey {
            case owner, source, schema, binding, status, fields
            case canonicalRevision = "canonical_revision", canonicalKind = "canonical_kind", canonicalText = "canonical_text"
        }

        var uiSurfaceReference: AppleUISurfaceReference? {
            guard schema == "message_part_view", canonicalKind == "ui_surface", binding == "canonical", status.state == .supported,
                  fields.values.allSatisfy({ if case .complete = $0 { return true }; return false }),
                  case .complete(.string("ui_surface"))? = fields["kind"],
                  case .complete(.string(let partID))? = fields["part_id"], !partID.isEmpty,
                  case .complete(let revisionValue)? = fields["revision"],
                  let revisionData = try? AppleJSONCodec.encoder.encode(revisionValue),
                  (try? AppleJSONCodec.decoder.decode(UInt64.self, from: revisionData)) != nil,
                  case .complete(let value)? = fields["surface"],
                  case .complete(.string)? = fields["summary"],
                  let encoded = try? AppleJSONCodec.encoder.encode(value) else { return nil }
            return try? AppleJSONCodec.decoder.decode(AppleUISurfaceReference.self, from: encoded)
        }

        var uiActionSummary: String? {
            guard schema == "message_part_view", canonicalKind == "ui_action", binding == "canonical",
                  status.state == .supported, case .complete(.string(let summary))? = fields["summary"] else { return nil }
            return summary
        }

        var decodedText: String? {
            guard status.state != .unsupported, status.state != .notLoaded else { return nil }
            let name: String
            switch (schema, canonicalKind) {
            case ("agent_part", "text"): name = "text"
            case ("message_part_view", "text"): name = "markdown"
            case ("agent_part", "reasoning"): name = "detail"
            case ("message_part_view", "reasoning"): name = "summary"
            default: return nil
            }
            if case .complete(.string(let value)) = fields[name] { return value }
            return nil
        }
    }

    struct FullOutput: Codable, Hashable, Sendable {
        let messageID, partID, toolCallID: String
        private enum CodingKeys: String, CodingKey, CaseIterable {
            case messageID = "message_id", partID = "part_id", toolCallID = "tool_call_id"
        }
        init?(messageID: String, partID: String, toolCallID: String) {
            guard [messageID, partID, toolCallID].allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else { return nil }
            self.messageID = messageID; self.partID = partID; self.toolCallID = toolCallID
        }
        init(from decoder: Decoder) throws {
            let keys = try decoder.container(keyedBy: SourceKey.self)
            guard Set(keys.allKeys.map(\.stringValue)) == Set(CodingKeys.allCases.map(\.rawValue)) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Full output contains only an exact public owner"))
            }
            let v = try decoder.container(keyedBy: CodingKeys.self)
            messageID = try v.decode(String.self, forKey: .messageID)
            partID = try v.decode(String.self, forKey: .partID)
            toolCallID = try v.decode(String.self, forKey: .toolCallID)
            guard [messageID, partID, toolCallID].allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Empty full output owner"))
            }
        }
    }

    struct TextPart<ReviewType: Decodable & Equatable & Sendable & RawRepresentable>: Decodable, Equatable, Sendable where ReviewType.RawValue == String {
        typealias Review = ReviewType
        let partID: String; let revision: UInt64; let markdown: String; let isFinal: Bool; let review: ReviewType?
        var isDisclosed: Bool { review == nil || review?.rawValue == "approved" }
        private enum CodingKeys: String, CodingKey { case revision, markdown, review, partID = "part_id", isFinal = "is_final" }
    }

    struct ToolPart<Origin: Decodable & Equatable & Sendable, Permission: Decodable & Equatable & Sendable, Artifact: Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let executionSource: ToolExecutionSource; let partID: String; let revision: UInt64
        let toolCallID, capabilityID: String; let state: ActivityState
        let executionStage: String?
        let displayKey: String?; let title: String; let summary: String?
        let origin: Origin; let permission: Permission?
        let input: StructuredValue; let output: StructuredValue?; let outputPreview: String?
        let fullOutput: FullOutput?; let artifacts: [Artifact]; let affectedResources: [AffectedResource]
        let startedAtMs, finishedAtMs: UInt64?

        private enum CodingKeys: String, CodingKey {
            case revision, state, title, summary, origin, permission, input, output, artifacts
            case partID = "part_id", toolCallID = "tool_call_id", capabilityID = "capability_id"
            case executionSource = "execution_source", displayKey = "display_key", outputPreview = "output_preview"
            case executionStage = "execution_stage"
            case fullOutput = "full_output", affectedResources = "affected_resources"
            case startedAtMs = "started_at_ms", finishedAtMs = "finished_at_ms"
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            partID = try v.decode(String.self, forKey: .partID)
            revision = try v.decode(UInt64.self, forKey: .revision)
            toolCallID = try v.decode(String.self, forKey: .toolCallID)
            capabilityID = try v.decode(String.self, forKey: .capabilityID)
            executionSource = try v.decode(ToolExecutionSource.self, forKey: .executionSource)
            guard !capabilityID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw DecodingError.dataCorruptedError(forKey: .capabilityID, in: v, debugDescription: "Tool requires capability identity")
            }
            state = try v.decode(ActivityState.self, forKey: .state)
            displayKey = try v.decodeIfPresent(String.self, forKey: .displayKey)
            executionStage = try v.decodeIfPresent(AppleToolExecutionStageHint.self, forKey: .executionStage)?.value
            title = try v.decode(String.self, forKey: .title)
            summary = try v.decodeIfPresent(String.self, forKey: .summary)
            origin = try v.decode(Origin.self, forKey: .origin)
            permission = try v.decodeIfPresent(Permission.self, forKey: .permission)
            input = try v.decode(StructuredValue.self, forKey: .input)
            output = v.contains(.output) ? try v.decode(StructuredValue.self, forKey: .output) : nil
            outputPreview = try v.decodeIfPresent(String.self, forKey: .outputPreview)
            fullOutput = try v.decodeIfPresent(FullOutput.self, forKey: .fullOutput)
            if let fullOutput, fullOutput.partID != partID || fullOutput.toolCallID != toolCallID {
                throw DecodingError.dataCorruptedError(forKey: .fullOutput, in: v, debugDescription: "Foreign full output owner")
            }
            artifacts = try v.decode([Artifact].self, forKey: .artifacts)
            affectedResources = try v.decode([AffectedResource].self, forKey: .affectedResources)
            startedAtMs = try v.decodeIfPresent(UInt64.self, forKey: .startedAtMs)
            finishedAtMs = try v.decodeIfPresent(UInt64.self, forKey: .finishedAtMs)
        }
    }

    struct CitationPart<Location: AppleSourceLocationFields & Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64; let sourceID, citationID, title, uri: String
        let mimeType, section: String?; let location: Location?; let originToolCallID: String
        let page, lineStart, lineEnd, rangeStart, rangeEnd: UInt64?

        private enum CodingKeys: String, CodingKey {
            case revision, title, uri, page, section, location
            case partID = "part_id", sourceID = "source_id", citationID = "citation_id", mimeType = "mime_type"
            case originToolCallID = "origin_tool_call_id", lineStart = "line_start", lineEnd = "line_end"
            case rangeStart = "range_start", rangeEnd = "range_end"
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            partID = try v.decode(String.self, forKey: .partID); revision = try v.decode(UInt64.self, forKey: .revision)
            sourceID = try v.decode(String.self, forKey: .sourceID); citationID = try v.decode(String.self, forKey: .citationID)
            title = try v.decode(String.self, forKey: .title); uri = try v.decode(String.self, forKey: .uri)
            mimeType = try v.decodeIfPresent(String.self, forKey: .mimeType); section = try v.decodeIfPresent(String.self, forKey: .section)
            location = try v.decodeIfPresent(Location.self, forKey: .location)
            originToolCallID = try v.decode(String.self, forKey: .originToolCallID)
            page = try v.decodeIfPresent(UInt64.self, forKey: .page)
            lineStart = try v.decodeIfPresent(UInt64.self, forKey: .lineStart)
            lineEnd = try v.decodeIfPresent(UInt64.self, forKey: .lineEnd)
            guard location?.page == page, location?.lineStart == lineStart, location?.lineEnd == lineEnd, location?.section == section else {
                throw DecodingError.dataCorruptedError(forKey: .location, in: v, debugDescription: "Citation convenience fields differ from its exact location")
            }
            rangeStart = try v.decodeIfPresent(UInt64.self, forKey: .rangeStart)
            rangeEnd = try v.decodeIfPresent(UInt64.self, forKey: .rangeEnd)
            guard (rangeStart == nil) == (rangeEnd == nil) else {
                throw DecodingError.dataCorruptedError(forKey: .rangeStart, in: v, debugDescription: "Citation range must have both bounds or neither")
            }
        }
    }

    enum MessageState: String, Decodable, Equatable, Sendable {
        case pending, running, completed, cancelled, failed
        init(from decoder: Decoder) throws {
            let raw = try decoder.singleValueContainer().decode(String.self)
            if raw == "final" { self = .completed; return }
            guard let value = Self(rawValue: raw) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Cannot initialize MessageState from invalid String value \(raw)"))
            }
            self = value
        }
    }

    struct Message<Part: Decodable & Equatable & Sendable & AppleProjectionPartOwnershipCheckable>: Decodable, Equatable, Sendable {
        let messageID: String; let role: Role; let state: MessageState; let revision: UInt64; let createdAtMs: Int64
        let error: String?; let parts: [Part]; let attachmentPayload: String?; let replyAttribution: AppleReplyAttribution?

        private enum CodingKeys: String, CodingKey {
            case role, state, revision, parts, error, messageID = "message_id", createdAtMs = "created_at_ms"
            case attachmentPayload = "attachment_payload", replyAttribution = "reply_attribution", replyAttributionCamel = "replyAttribution"
            case modelID = "model_id", modelIDCamel = "modelId", executionBackend = "execution_backend"
        }

        init(messageID: String, role: Role, state: MessageState, revision: UInt64, createdAtMs: Int64,
             error: String? = nil, parts: [Part], attachmentPayload: String? = nil, replyAttribution: AppleReplyAttribution? = nil) {
            self.messageID = messageID; self.role = role; self.state = state; self.revision = revision
            self.createdAtMs = createdAtMs; self.error = error; self.parts = parts
            self.attachmentPayload = attachmentPayload; self.replyAttribution = replyAttribution
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            messageID = try v.decode(String.self, forKey: .messageID); role = try v.decode(Role.self, forKey: .role)
            state = try v.decode(MessageState.self, forKey: .state); revision = try v.decode(UInt64.self, forKey: .revision)
            createdAtMs = try v.decode(Int64.self, forKey: .createdAtMs); error = try v.decodeIfPresent(String.self, forKey: .error)
            parts = try v.decode([Part].self, forKey: .parts); attachmentPayload = try v.decodeIfPresent(String.self, forKey: .attachmentPayload)
            var decoded = try v.decodeIfPresent(AppleReplyAttribution.self, forKey: .replyAttribution)
                ?? (try v.decodeIfPresent(AppleReplyAttribution.self, forKey: .replyAttributionCamel))
            // Ordinary assistant messages carry their model on the row. Only
            // the header should suppress the default Nola badge.
            if role == .assistant, decoded?.modelID == nil {
                let modelID = try v.decodeIfPresent(String.self, forKey: .modelID)
                    ?? v.decodeIfPresent(String.self, forKey: .modelIDCamel)
                if decoded != nil {
                    decoded?.modelID = modelID
                } else {
                    let backend = try v.decodeIfPresent(String.self, forKey: .executionBackend)
                    if modelID != nil || backend != nil {
                        decoded = .resolve(backendID: backend, modelID: modelID)
                    }
                }
            }
            replyAttribution = decoded
            for part in parts where !part.matchesMessageOwner(messageID) {
                throw DecodingError.dataCorruptedError(forKey: .parts, in: v, debugDescription: "Full output belongs to a foreign message, Part or tool call")
            }
        }
    }
}

nonisolated protocol AppleProjectionPartOwnershipCheckable { func matchesMessageOwner(_ messageID: String) -> Bool }

nonisolated protocol AppleSourceLocationFields {
    var page: UInt64? { get }; var lineStart: UInt64? { get }; var lineEnd: UInt64? { get }; var section: String? { get }
}

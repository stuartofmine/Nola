// SPDX-License-Identifier: Apache-2.0

import Foundation

/// Shared wire types for the Core conversation projection. Each client binds
/// StructuredValue to its existing JSON codec and owns its presentation rules.
nonisolated enum AppleConversationProjectionV1 {
    enum Role: String, Decodable, Equatable, Sendable {
        case user
        case assistant
        case system
    }

    enum ActivityState: String, Decodable, Equatable, Sendable {
        case pending
        case running
        case waitingForPermission = "waiting_for_permission"
        case waitingForInput = "waiting_for_input"
        case completed
        case sealed
        case cancelled
        case failed
    }

    struct RunActivity: Decodable, Equatable, Sendable {
        let runID: String
        let state: ActivityState
        let activePartID: String?
        let displayKey: String?
        let progress: Double?

        private enum CodingKeys: String, CodingKey {
            case state, progress
            case runID = "run_id"
            case activePartID = "active_part_id"
            case displayKey = "display_key"
        }
    }

    struct Surface: Decodable, Equatable, Sendable {
        let revision: UInt64
        let committedMessageIDs: [String]
        let liveMessageID: String?
        let currentActivityPartID: String?
        let archivedActivityPartIDs: [String]
        let showAssistantPlaceholder: Bool

        private enum CodingKeys: String, CodingKey {
            case revision
            case committedMessageIDs = "committed_message_ids"
            case liveMessageID = "live_message_id"
            case currentActivityPartID = "current_activity_part_id"
            case archivedActivityPartIDs = "archived_activity_part_ids"
            case showAssistantPlaceholder = "show_assistant_placeholder"
        }
    }

    nonisolated struct ReasoningPart: Decodable, Equatable, Sendable {
        let partID: String
        let revision: UInt64
        let state: ActivityState
        let title: String
        let summary: String?

        private enum CodingKeys: String, CodingKey {
            case revision, state, title, summary
            case partID = "part_id"
        }
    }

    struct AffectedResource: Decodable, Equatable, Sendable {
        let resourceType: String
        let uri: String
        let operation: String

        private enum CodingKeys: String, CodingKey {
            case uri, operation
            case resourceType = "resource_type"
        }
    }

    // Enumerate every wire key, including unknown keys that CodingKeys would omit.
    private struct SourceKey: CodingKey {
        let stringValue: String
        let intValue: Int? = nil

        init?(stringValue: String) {
            self.stringValue = stringValue
        }

        init?(intValue: Int) {
            return nil
        }
    }

    nonisolated struct ToolExecutionSource: Decodable, Equatable, Sendable {
        #if os(macOS)
        static let model = ToolExecutionSource()

        private init() {
            kind = .model
            cell = nil
        }
        #endif

        enum Kind: String, Decodable, Sendable {
            case model
            case codeCell = "code_cell"
        }
        let kind: Kind
        let cell: CodeCellIdentity?
        private enum CodingKeys: String, CodingKey {
            case kind
            case cell
        }

        init(from decoder: Decoder) throws {
            let values = try decoder.container(keyedBy: CodingKeys.self)
            kind = try values.decode(Kind.self, forKey: .kind)
            let keys = try decoder.container(keyedBy: SourceKey.self)
            let expected: Set<String> = kind == .model ? ["kind"] : ["kind", "cell"]
            guard Set(keys.allKeys.map(\.stringValue)) == expected else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath,
                    debugDescription: "Unexpected tool execution source fields"))
            }
            cell = try values.decodeIfPresent(CodeCellIdentity.self, forKey: .cell)
            guard (kind == .codeCell) == (cell != nil) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath,
                    debugDescription: "Tool execution source and cell identity disagree"))
            }
        }
    }

    nonisolated struct CodeCellIdentity: Decodable, Equatable, Sendable {
        let hostID: String
        let conversationID: String
        let turnID: String
        let parentCallID: String
        let cellID: String
        let generation: String
        private enum CodingKeys: String, CodingKey, CaseIterable {
            case hostID = "host_id", conversationID = "conversation_id", turnID = "turn_id"
            case parentCallID = "parent_call_id", cellID = "cell_id", generation
        }

        init(from decoder: Decoder) throws {
            let keys = try decoder.container(keyedBy: SourceKey.self)
            guard Set(keys.allKeys.map(\.stringValue)) == Set(CodingKeys.allCases.map(\.rawValue)) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath,
                    debugDescription: "Code cell identity requires exactly six owner fields"))
            }
            let values = try decoder.container(keyedBy: CodingKeys.self)
            hostID = try values.decode(String.self, forKey: .hostID)
            conversationID = try values.decode(String.self, forKey: .conversationID)
            turnID = try values.decode(String.self, forKey: .turnID)
            parentCallID = try values.decode(String.self, forKey: .parentCallID)
            cellID = try values.decode(String.self, forKey: .cellID)
            generation = try values.decode(String.self, forKey: .generation)
            guard [hostID, conversationID, turnID, parentCallID, cellID, generation].allSatisfy({
                !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    && $0.utf8.count <= 512
                    && $0.unicodeScalars.allSatisfy { !CharacterSet.controlCharacters.contains($0) }
            }) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath,
                    debugDescription: "Invalid code cell provenance identity"))
            }
        }
    }

    nonisolated struct SourcePart<Evidence: Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let partID: String
        let revision: UInt64
        let sourceID: String
        let title: String
        let uri: String
        let mimeType: String?
        let snippet: String?
        let evidence: Evidence?

        private enum CodingKeys: String, CodingKey {
            case revision, title, uri, snippet, evidence
            case partID = "part_id"
            case sourceID = "source_id"
            case mimeType = "mime_type"
        }
    }

    nonisolated struct AttachmentPart: Decodable, Equatable, Sendable {
        let partID: String
        let revision: UInt64
        let attachmentID: String
        let name: String
        let mimeType: String?
        let uri: String
        let operation: String?

        private enum CodingKeys: String, CodingKey {
            case revision, name, uri, operation
            case partID = "part_id"
            case attachmentID = "attachment_id"
            case mimeType = "mime_type"
        }
    }

    struct ModelAttemptFailure: Decodable, Equatable, Sendable {
        let code: String
        let message: String
        let retryable: Bool
    }

    struct ModelAttemptPart: Decodable, Equatable, Sendable {
        let partID: String
        let revision: UInt64
        let state: ActivityState
        let attemptID: String
        let provider: String?
        let model: String?
        let failure: ModelAttemptFailure
        let fallbackAttemptID: String?
        let fallbackProvider: String?
        let fallbackModel: String?

        private enum CodingKeys: String, CodingKey {
            case revision, state, provider, model, failure
            case partID = "part_id"
            case attemptID = "attempt_id"
            case fallbackAttemptID = "fallback_attempt_id"
            case fallbackProvider = "fallback_provider"
            case fallbackModel = "fallback_model"
        }
    }

    /// Read-only history cannot authorize tool or permission operations.
    struct HistoricalProjection: Decodable, Equatable, Sendable {
        let owner: StructuredValue
        let canonicalRevision: Int64
        let source: StructuredValue?
        let schema: String?
        let canonicalKind: String
        let binding: String?
        let status: Status
        let fields: [String: Field]
        var expertMentions: AppleExpertMentions? {
            guard canonicalKind == "text", case .complete(let value)? = fields["expert_mentions"] else { return nil }
            return try? JSONDecoder().decode(AppleExpertMentions.self, from: JSONEncoder().encode(value))
        }
        let canonicalText: TextPreview?
        struct TextPreview: Decodable, Equatable, Sendable {
            let text: String
            let totalUTF8Bytes: UInt64
            private enum CodingKeys: String, CodingKey {
                case text
                case totalUTF8Bytes = "total_utf8_bytes"
            }
        }
        struct Status: Decodable, Equatable, Sendable {
            enum State: String, Decodable {
                case supported
                case deferred
                case unsupported
                case notLoaded = "not_loaded"
            }
            let state: State
            let code: String?
            let reason: String?
        }
        enum Field: Decodable, Equatable, Sendable {
            case complete(StructuredValue)
            case deferred(StructuredValue)
            private enum Keys: String, CodingKey {
                case availability
                case value
                case locator
            }

            init(from decoder: Decoder) throws {
                let values = try decoder.container(keyedBy: Keys.self)
                switch try values.decode(String.self, forKey: .availability) {
                case "complete":
                    self = .complete(try values.decode(StructuredValue.self, forKey: .value))
                case "deferred":
                    self = .deferred(try values.decode(StructuredValue.self, forKey: .locator))
                default:
                    throw DecodingError.dataCorruptedError(
                        forKey: .availability,
                        in: values,
                        debugDescription: "Unknown historical availability"
                    )
                }
            }
        }
        private enum CodingKeys: String, CodingKey {
            case owner, source, schema, binding, status, fields
            case canonicalRevision = "canonical_revision"
            case canonicalKind = "canonical_kind"
            case canonicalText = "canonical_text"
        }
        /// A historical wrapper never grants edits. Decode only a complete,
        /// canonically bound reference; partial/untrusted fields stay diagnostic.
        var uiSurfaceReference: AppleUISurfaceReference? {
            guard schema == "message_part_view", canonicalKind == "ui_surface", binding == "canonical",
                  status.state == .supported,
                  fields.values.allSatisfy({ if case .complete = $0 { return true }; return false }),
                  case .complete(.string("ui_surface"))? = fields["kind"],
                  case .complete(.string(let partID))? = fields["part_id"], !partID.isEmpty,
                  case .complete(let revisionValue)? = fields["revision"],
                  let revisionData = try? JSONEncoder().encode(revisionValue),
                  (try? JSONDecoder().decode(UInt64.self, from: revisionData)) != nil,
                  case .complete(let value)? = fields["surface"],
                  case .complete(.string)? = fields["summary"],
                  let encoded = try? JSONEncoder().encode(value) else { return nil }
            return try? JSONDecoder().decode(AppleUISurfaceReference.self, from: encoded)
        }

        var uiActionSummary: String? {
            guard schema == "message_part_view", canonicalKind == "ui_action",
                  binding == "canonical", status.state == .supported,
                  case .complete(.string(let summary))? = fields["summary"] else { return nil }
            return summary
        }

        var decodedText: String? {
            guard status.state != .unsupported, status.state != .notLoaded,
                  ["text", "reasoning"].contains(canonicalKind) else { return nil }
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

    /// Exact canonical owner tuple; never exposes a private host path or read grant.
    struct FullOutput: Codable, Hashable, Sendable {
        let messageID: String
        let partID: String
        let toolCallID: String
        private enum CodingKeys: String, CodingKey, CaseIterable {
            case messageID = "message_id", partID = "part_id", toolCallID = "tool_call_id"
        }
        private struct AnyKey: CodingKey {
            let stringValue: String
            let intValue: Int? = nil
            init?(stringValue: String) { self.stringValue = stringValue }
            init?(intValue: Int) { return nil }
        }
        init?(messageID: String, partID: String, toolCallID: String) {
            guard [messageID, partID, toolCallID].allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else { return nil }
            self.messageID = messageID
            self.partID = partID
            self.toolCallID = toolCallID
        }
        init(from decoder: Decoder) throws {
            let keys = try decoder.container(keyedBy: AnyKey.self)
            guard Set(keys.allKeys.map(\.stringValue)) == Set(CodingKeys.allCases.map(\.rawValue)) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Full output contains only an exact public owner"))
            }
            let values = try decoder.container(keyedBy: CodingKeys.self)
            messageID = try values.decode(String.self, forKey: .messageID)
            partID = try values.decode(String.self, forKey: .partID)
            toolCallID = try values.decode(String.self, forKey: .toolCallID)
            guard [messageID, partID, toolCallID].allSatisfy({ !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else {
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Empty full output owner"))
            }
        }
    }

    struct TextPart<ReviewType: Decodable & Equatable & Sendable & RawRepresentable>: Decodable, Equatable, Sendable where ReviewType.RawValue == String {
        typealias Review = ReviewType
        let partID: String
        let revision: UInt64
        let markdown: String
        let isFinal: Bool
        let review: ReviewType?
        var isDisclosed: Bool { review == nil || review?.rawValue == "approved" }
        private enum CodingKeys: String, CodingKey {
            case revision, markdown, review
            case partID = "part_id", isFinal = "is_final"
        }
    }

    struct ToolPart<Origin: Decodable & Equatable & Sendable, Permission: Decodable & Equatable & Sendable, Artifact: Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let executionSource: ToolExecutionSource
        let partID: String
        let revision: UInt64
        let toolCallID: String
        let capabilityID: String
        let state: ActivityState
        let displayKey: String?
        let title: String
        let summary: String?
        let origin: Origin
        let permission: Permission?
        let input: StructuredValue
        let output: StructuredValue?
        let outputPreview: String?
        let fullOutput: FullOutput?
        let artifacts: [Artifact]
        let affectedResources: [AffectedResource]
        let startedAtMs: UInt64?
        let finishedAtMs: UInt64?

        private enum CodingKeys: String, CodingKey {
            case revision, state, title, summary, origin, permission, input, output, artifacts
            case partID = "part_id", toolCallID = "tool_call_id", capabilityID = "capability_id"
            case executionSource = "execution_source"
            case displayKey = "display_key", outputPreview = "output_preview", fullOutput = "full_output"
            case affectedResources = "affected_resources", startedAtMs = "started_at_ms", finishedAtMs = "finished_at_ms"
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
        let partID: String
        let revision: UInt64
        let sourceID: String
        let citationID: String
        let title: String
        let uri: String
        let mimeType: String?
        let section: String?
        let location: Location?
        let originToolCallID: String
        let page: UInt64?
        let lineStart: UInt64?
        let lineEnd: UInt64?
        let rangeStart: UInt64?
        let rangeEnd: UInt64?

        private enum CodingKeys: String, CodingKey {
            case revision, title, uri, page, section, location
            case partID = "part_id", sourceID = "source_id", citationID = "citation_id", mimeType = "mime_type"
            case originToolCallID = "origin_tool_call_id", lineStart = "line_start", lineEnd = "line_end"
            case rangeStart = "range_start", rangeEnd = "range_end"
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            partID = try v.decode(String.self, forKey: .partID)
            revision = try v.decode(UInt64.self, forKey: .revision)
            sourceID = try v.decode(String.self, forKey: .sourceID)
            citationID = try v.decode(String.self, forKey: .citationID)
            title = try v.decode(String.self, forKey: .title)
            uri = try v.decode(String.self, forKey: .uri)
            mimeType = try v.decodeIfPresent(String.self, forKey: .mimeType)
            section = try v.decodeIfPresent(String.self, forKey: .section)
            location = try v.decodeIfPresent(Location.self, forKey: .location)
            originToolCallID = try v.decode(String.self, forKey: .originToolCallID)
            page = try v.decodeIfPresent(UInt64.self, forKey: .page)
            lineStart = try v.decodeIfPresent(UInt64.self, forKey: .lineStart)
            lineEnd = try v.decodeIfPresent(UInt64.self, forKey: .lineEnd)
            guard location?.page == page, location?.lineStart == lineStart,
                  location?.lineEnd == lineEnd, location?.section == section else {
                throw DecodingError.dataCorruptedError(forKey: .location, in: v,
                    debugDescription: "Citation convenience fields differ from its exact location")
            }
            rangeStart = try v.decodeIfPresent(UInt64.self, forKey: .rangeStart)
            rangeEnd = try v.decodeIfPresent(UInt64.self, forKey: .rangeEnd)
            guard (rangeStart == nil) == (rangeEnd == nil) else {
                throw DecodingError.dataCorruptedError(forKey: .rangeStart, in: v,
                    debugDescription: "Citation range must have both bounds or neither")
            }
        }
    }
    enum MessageState: String, Decodable, Equatable, Sendable {
        case pending, running, completed, cancelled, failed

        init(from decoder: Decoder) throws {
            let raw = try decoder.singleValueContainer().decode(String.self)
            switch raw {
            case "final": self = .completed
            default:
                guard let value = Self(rawValue: raw) else {
                    throw DecodingError.dataCorrupted(DecodingError.Context(
                        codingPath: decoder.codingPath,
                        debugDescription: "Cannot initialize MessageState from invalid String value \(raw)"
                    ))
                }
                self = value
            }
        }
    }

    struct Message<Part: Decodable & Equatable & Sendable & AppleProjectionPartOwnershipCheckable>: Decodable, Equatable, Sendable {
        let messageID: String
        let role: Role
        let state: MessageState
        let revision: UInt64
        let createdAtMs: Int64
        let error: String?
        let parts: [Part]
        let attachmentPayload: String?
        let replyAttribution: AppleReplyAttribution?

        private enum CodingKeys: String, CodingKey {
            case role, state, revision, parts, error
            case messageID = "message_id", createdAtMs = "created_at_ms"
            case attachmentPayload = "attachment_payload"
            case replyAttribution = "reply_attribution", replyAttributionCamel = "replyAttribution"
        }

        init(messageID: String, role: Role, state: MessageState, revision: UInt64,
             createdAtMs: Int64, error: String? = nil, parts: [Part],
             attachmentPayload: String? = nil, replyAttribution: AppleReplyAttribution? = nil) {
            self.messageID = messageID; self.role = role; self.state = state; self.revision = revision
            self.createdAtMs = createdAtMs; self.error = error; self.parts = parts
            self.attachmentPayload = attachmentPayload; self.replyAttribution = replyAttribution
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            messageID = try v.decode(String.self, forKey: .messageID)
            role = try v.decode(Role.self, forKey: .role)
            state = try v.decode(MessageState.self, forKey: .state)
            revision = try v.decode(UInt64.self, forKey: .revision)
            createdAtMs = try v.decode(Int64.self, forKey: .createdAtMs)
            error = try v.decodeIfPresent(String.self, forKey: .error)
            parts = try v.decode([Part].self, forKey: .parts)
            attachmentPayload = try v.decodeIfPresent(String.self, forKey: .attachmentPayload)
            let decodedAttribution = try v.decodeIfPresent(AppleReplyAttribution.self, forKey: .replyAttribution)
                ?? v.decodeIfPresent(AppleReplyAttribution.self, forKey: .replyAttributionCamel)
            replyAttribution = decodedAttribution?.isDefaultNola == true ? nil : decodedAttribution
            for part in parts where !part.matchesMessageOwner(messageID) {
                throw DecodingError.dataCorruptedError(forKey: .parts, in: v,
                    debugDescription: "Full output belongs to a foreign message, Part or tool call")
            }
        }
    }
}

nonisolated protocol AppleProjectionPartOwnershipCheckable {
    func matchesMessageOwner(_ messageID: String) -> Bool
}

nonisolated protocol AppleSourceLocationFields {
    var page: UInt64? { get }
    var lineStart: UInt64? { get }
    var lineEnd: UInt64? { get }
    var section: String? { get }
}

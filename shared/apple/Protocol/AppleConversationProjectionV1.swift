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
}

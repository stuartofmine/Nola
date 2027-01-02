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

    nonisolated struct AttachmentPart: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64; let attachmentID, name: String
        let mimeType: String?; let uri: String; let operation: String?
        private enum CodingKeys: String, CodingKey {
            case revision, name, uri, operation, partID = "part_id", attachmentID = "attachment_id", mimeType = "mime_type"
        }
    }

    struct TextPart<ReviewType: Decodable & Equatable & Sendable & RawRepresentable>: Decodable, Equatable, Sendable where ReviewType.RawValue == String {
        typealias Review = ReviewType
        let partID: String; let revision: UInt64; let markdown: String; let isFinal: Bool; let review: ReviewType?
        var isDisclosed: Bool { review == nil || review?.rawValue == "approved" }
        private enum CodingKeys: String, CodingKey { case revision, markdown, review, partID = "part_id", isFinal = "is_final" }
    }

    struct ToolPart<Origin: Decodable & Equatable & Sendable, Permission: Decodable & Equatable & Sendable, Artifact: Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let partID: String; let revision: UInt64
        let toolCallID, capabilityID: String; let state: ActivityState
        let executionStage: String?
        let displayKey: String?; let title: String; let summary: String?
        let origin: Origin; let permission: Permission?
        let input: StructuredValue; let output: StructuredValue?; let outputPreview: String?
        let artifacts: [Artifact]; let affectedResources: [AffectedResource]
        let startedAtMs, finishedAtMs: UInt64?

        private enum CodingKeys: String, CodingKey {
            case revision, state, title, summary, origin, permission, input, output, artifacts
            case partID = "part_id", toolCallID = "tool_call_id", capabilityID = "capability_id"
            case displayKey = "display_key", outputPreview = "output_preview"
            case executionStage = "execution_stage"
            case affectedResources = "affected_resources"
            case startedAtMs = "started_at_ms", finishedAtMs = "finished_at_ms"
        }

        init(from decoder: Decoder) throws {
            let v = try decoder.container(keyedBy: CodingKeys.self)
            partID = try v.decode(String.self, forKey: .partID)
            revision = try v.decode(UInt64.self, forKey: .revision)
            toolCallID = try v.decode(String.self, forKey: .toolCallID)
            capabilityID = try v.decode(String.self, forKey: .capabilityID)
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
            artifacts = try v.decode([Artifact].self, forKey: .artifacts)
            affectedResources = try v.decode([AffectedResource].self, forKey: .affectedResources)
            startedAtMs = try v.decodeIfPresent(UInt64.self, forKey: .startedAtMs)
            finishedAtMs = try v.decodeIfPresent(UInt64.self, forKey: .finishedAtMs)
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

    struct Message<Part: Decodable & Equatable & Sendable>: Decodable, Equatable, Sendable {
        let messageID: String; let role: Role; let state: MessageState; let revision: UInt64; let createdAtMs: Int64
        let error: String?; let parts: [Part]; let attachmentPayload: String?; let replyAttribution: AppleReplyAttribution?
        /// The experts that a question names, as Core found them in its words.
        let expertMentions: AppleExpertMentions?

        private enum CodingKeys: String, CodingKey {
            case role, state, revision, parts, error, messageID = "message_id", createdAtMs = "created_at_ms"
            case expertMentions = "expert_mentions", attachmentPayload = "attachment_payload", replyAttribution = "reply_attribution", replyAttributionCamel = "replyAttribution"
            case modelID = "model_id", modelIDCamel = "modelId", executionBackend = "execution_backend"
        }

        init(messageID: String, role: Role, state: MessageState, revision: UInt64, createdAtMs: Int64,
             error: String? = nil, parts: [Part], attachmentPayload: String? = nil, replyAttribution: AppleReplyAttribution? = nil,
             expertMentions: AppleExpertMentions? = nil) {
            self.messageID = messageID; self.role = role; self.state = state; self.revision = revision
            self.createdAtMs = createdAtMs; self.error = error; self.parts = parts
            self.attachmentPayload = attachmentPayload; self.replyAttribution = replyAttribution; self.expertMentions = expertMentions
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
            expertMentions = try v.decodeIfPresent(AppleExpertMentions.self, forKey: .expertMentions)
        }
    }
}

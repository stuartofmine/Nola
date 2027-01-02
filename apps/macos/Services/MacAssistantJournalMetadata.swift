// SPDX-License-Identifier: AGPL-3.0-only
// Public presentation facts only. References are resolved through the owning
// committed Part; neither permission display nor a URI authorizes execution.
import Foundation

/// Unchanged content is reusable across message cursors, but never across
/// databases, owners, Parts or content generations.
nonisolated struct MacJournalFieldReadKey: Hashable {
    let databaseURL: URL
    let identity: MacAssistantJournalIdentity
    let partID: String
    let content: MacAssistantJournalContentReference?
}

nonisolated enum MacJournalArtifactDestination: Equatable {
    case web(URL), localFile(URL)

    static func resolve(_ uri: String, localJournal: Bool) -> Self? {
        if let url = AppleInlineReferenceStyle.safeWebURL(uri) { return .web(url) }
        if localJournal, let url = URL(string: uri), url.isFileURL, url.path.hasPrefix("/"),
           url.host == nil || url.host == "" || url.host == "localhost" {
            return .localFile(url)
        }
        return nil
    }
}

nonisolated enum MacJournalBodyPresentation: Hashable, Sendable {
    case markdown, plain, structured(String), commandInput
    case toolResult(summary: String), toolResultText(summary: String)

    static func toolField(_ field: String) -> Self {
        switch field {
        case "tool_input", "tool_output": return .structured("value")
        case "tool_artifacts": return .structured("artifacts")
        case "tool_resources": return .structured("resources")
        default: return .plain
        }
    }

    func display(_ text: String, complete: Bool, commandDetails: ((AppleToolDisplayName.CommandDetails) -> Void)? = nil) throws -> String {
        let key: String
        switch self {
        case .structured(let field): key = field
        case .commandInput, .toolResult: key = "value"
        case .toolResultText(let summary): return complete && text == summary ? "" : text
        case .markdown, .plain: return text
        }
        guard complete else { return "" }
        let decoded = try JSONDecoder().decode(MacCanonicalJSONValue.self, from: Data(text.utf8))
        guard case .object(let envelope) = decoded,
              Set(envelope.keys) == Set(["protocol_version", key]),
              envelope["protocol_version"] == .number(1), let value = envelope[key] else {
            throw MacRemoteHostError.invalidResponse
        }
        // Live v2 also stores its status summary in a two-field envelope.
        // Keep distinct output and every extended result accessible.
        if case .toolResult(let summary) = self, case .object(let fields) = value,
           fields.count == 2, fields["summary"]?.journalString == summary, fields["is_error"]?.journalBool != nil {
            return ""
        }
        if self == .commandInput, let command = AppleToolDisplayName.commandDetails(value),
           commandDetails != nil || (command.note == nil && command.options == nil) {
            commandDetails?(command)
            return command.text
        }
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]
        return String(decoding: try encoder.encode(value), as: UTF8.self)
    }
}

/// View-local handover evidence, never execution or permission authority.
nonisolated struct MacJournalActivityCoverage: Equatable {
    private var identity: MacAssistantJournalIdentity?
    private var partIDs = Set<String>()
    private var failurePartIDs = Set<String>()

    mutating func adopt(
        identity: MacAssistantJournalIdentity,
        partIDs: Set<String>,
        failurePartIDs: Set<String> = []
    ) {
        if self.identity != identity {
            self.identity = identity
            self.partIDs = partIDs
            self.failurePartIDs = failurePartIDs
        } else {
            // A removed Part must not return through an older trace snapshot.
            self.partIDs.formUnion(partIDs)
            self.failurePartIDs.formUnion(failurePartIDs)
        }
    }

    func contains(identity: MacAssistantJournalIdentity, partID: String) -> Bool {
        self.identity == identity && partIDs.contains(partID)
    }

    func hasFailure(identity: MacAssistantJournalIdentity) -> Bool {
        self.identity == identity && !failurePartIDs.isEmpty
    }
}

/// Source and citation IDs are independent namespaces, not trace Part IDs.
nonisolated struct MacJournalAttachmentCoverage: Equatable {
    private var identity: MacAssistantJournalIdentity?
    private var attachments = Set<String>()

    mutating func adopt(identity: MacAssistantJournalIdentity, attachmentIDs: Set<String>) {
        if self.identity != identity { self.identity = identity; attachments = attachmentIDs }
        else { attachments.formUnion(attachmentIDs) }
    }

    func contains(identity: MacAssistantJournalIdentity, attachmentID: String) -> Bool {
        self.identity == identity && attachments.contains(attachmentID)
    }
}

nonisolated enum MacJournalText: Decodable, Sendable {
    case inline(String)
    case field(String)
    private enum Keys: String, CodingKey { case kind, value }
    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        let value = try values.decode(String.self, forKey: .value)
        switch try values.decode(String.self, forKey: .kind) {
        case "inline": self = .inline(value)
        case "field": self = .field(value)
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unknown journal text representation")
        }
    }
}

nonisolated enum MacJournalResources: Decodable, Sendable {
    struct Resource: Decodable, Sendable {
        let resource_type: String
        let uri: String
        let operation: String
    }
    case inline([Resource])
    case field(String)
    private enum Keys: String, CodingKey { case kind, value }
    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        switch try values.decode(String.self, forKey: .kind) {
        case "inline": self = .inline(try values.decode([Resource].self, forKey: .value))
        case "field": self = .field(try values.decode(String.self, forKey: .value))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unknown journal resource representation")
        }
    }
}

nonisolated enum MacAssistantJournalMetadata: Decodable, Sendable {
    struct Text: Decodable, Sendable {
        let is_final: Bool
        let visibility: String
        let review: String?
    }
    struct Activity: Decodable, Sendable {
        let title: MacJournalText
        let state: String
        var isRunning: Bool { state == "running" }
    }
    struct Origin: Decodable, Sendable {
        let kind: String
        let provider_id: MacJournalText?
        let provider_title: MacJournalText?
        let namespace: MacJournalText?
    }
    struct Permission: Decodable, Sendable {
        let request_id: String
        let permission_domain: MacJournalText
        let rationale: MacJournalText
        let decision: MacJournalText?
    }
    struct Tool: Decodable, Sendable {
        let tool_call_id: String
        let capability_id: String
        let execution_stage: AppleToolExecutionStageHint?
        var executionStage: String? { execution_stage?.value }
        let title: MacJournalText
        let summary: MacJournalText?
        let origin: Origin
        let permission: Permission?
        let state: String
        let display_key: String?
        let affected_resources: MacJournalResources
        let artifacts: String
        let started_at_ms: String?
        let finished_at_ms: String?
    }
    struct Attachment: Decodable, Sendable {
        let attachment_id: String
        let name: MacJournalText
        let mime_type: MacJournalText?
        let uri: MacJournalText
        let operation: MacJournalText?
    }
    struct Failure: Decodable, Sendable {
        let code: String
        let display_key: String
        let recoverable: Bool
    }
    struct UISurface: Decodable, Sendable {
        let surface: AppleUISurfaceReference
        let summary: String
    }
    case uiSurface(UISurface)
    case text(Text), reasoning(Activity), tool(Tool), attachment(Attachment), error(Failure)

    private enum Keys: String, CodingKey { case kind, data }
    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: Keys.self)
        switch try values.decode(String.self, forKey: .kind) {
        case "ui_surface": self = .uiSurface(try values.decode(UISurface.self, forKey: .data))
        case "text": self = .text(try values.decode(Text.self, forKey: .data))
        case "reasoning": self = .reasoning(try values.decode(Activity.self, forKey: .data))
        case "tool": self = .tool(try values.decode(Tool.self, forKey: .data))
        case "attachment": self = .attachment(try values.decode(Attachment.self, forKey: .data))
        case "error": self = .error(try values.decode(Failure.self, forKey: .data))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unknown journal Part kind")
        }
    }
}

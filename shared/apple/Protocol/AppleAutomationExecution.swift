// SPDX-License-Identifier: Apache-2.0

import Foundation

nonisolated enum AppleAutomationExecutionScope: Codable, Equatable, Sendable {
    case localWorkspace(root: String)
    case deviceLocal(hostID: String)
    enum CodingKeys: String, CodingKey { case kind, root, hostID = "host_id" }
    init(from decoder: Decoder) throws {
        let values = try decoder.container(keyedBy: CodingKeys.self)
        switch try values.decode(String.self, forKey: .kind) {
        case "local_workspace": self = .localWorkspace(root: try values.decode(String.self, forKey: .root))
        case "device_local": self = .deviceLocal(hostID: try values.decode(String.self, forKey: .hostID))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: values, debugDescription: "Unknown execution scope")
        }
    }
    func encode(to encoder: Encoder) throws {
        var values = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .localWorkspace(let root): try values.encode("local_workspace", forKey: .kind); try values.encode(root, forKey: .root)
        case .deviceLocal(let host): try values.encode("device_local", forKey: .kind); try values.encode(host, forKey: .hostID)
        }
    }
}

#if os(macOS)
extension AppleAutomationExecutionScope: Hashable {}
#endif

nonisolated struct AppleAutomationExecutionLease: Codable, Equatable, Sendable {
    let occurrenceID: String
    let definitionRevision: Int64
    let workerID: String
    let leaseToken: String
    enum CodingKeys: String, CodingKey {
        case occurrenceID = "occurrence_id", definitionRevision = "definition_revision"
        case workerID = "worker_id", leaseToken = "lease_token"
    }
}

nonisolated struct AppleAutomationExecutionIdentity: Codable, Equatable, Sendable {
    let conversationID: String
    let submissionID: String
    let userMessageID: String
    let assistantMessageID: String
    enum CodingKeys: String, CodingKey {
        case conversationID = "conversation_id", submissionID = "submission_id"
        case userMessageID = "user_message_id", assistantMessageID = "assistant_message_id"
    }
}

nonisolated struct AppleAutomationExecutionBinding: Codable, Equatable, Sendable {
    let occurrenceID: String
    let definitionRevision: Int64
    let conversationID: String
    let submissionID: String
    let runID: String
    let invocationConfigDigest: String
    let boundAtMs: Int64
    enum CodingKeys: String, CodingKey {
        case occurrenceID = "occurrence_id", definitionRevision = "definition_revision"
        case conversationID = "conversation_id", submissionID = "submission_id", runID = "run_id"
        case invocationConfigDigest = "invocation_config_digest", boundAtMs = "bound_at_ms"
    }
}

nonisolated struct AppleAutomationExecutionReceipt<JSON: JournalJSONValue>: Codable, Equatable, Sendable {
    let binding: AppleAutomationExecutionBinding
    let terminal: AppleAssistantRunTerminalSeal<JSON>
    let reconciledAtMs: Int64
    let notificationID: String
    enum CodingKeys: String, CodingKey {
        case binding, terminal
        case reconciledAtMs = "reconciled_at_ms", notificationID = "notification_id"
    }
}

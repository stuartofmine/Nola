// SPDX-License-Identifier: Apache-2.0
// Typed desktop adapter for canonical shared rooms. No client-owned member database.
import Foundation

typealias MacRoomParticipant = AppleRoomParticipant
typealias MacAgentRoom = AppleAgentRoom
typealias MacAgentRoomSnapshot = AppleAgentRoomSnapshot
typealias MacConversationRoomAssociation = AppleConversationRoomAssociation
typealias MacPersistentAgent = ApplePersistentAgent<MacCanonicalJSONValue>
typealias MacAgentDirectory = AppleAgentDirectory<MacCanonicalJSONValue>
typealias MacRoomSubmissionInput = AppleRoomSubmissionInput
typealias MacRoomSubmission = AppleRoomSubmission<MacCanonicalJSONValue>

typealias MacAgentRoomService = AppleAgentRoomService

nonisolated extension AppleAgentRoomService {
    func resumePendingExpertAdmission(_ input: AppleAdmitExpertConversationMessage) throws -> AppleExpertMessageManifest<MacCanonicalJSONValue>? {
        try resumeExpertAdmission(input)
    }

    func expertChildInstructions(conversationID: String, expectedRunID: String) throws -> [AppleExpertPromptDefinition<MacCanonicalJSONValue>]? {
        let value = try expertHost(.loadChildInstructions(conversationID: conversationID, expectedRunID: expectedRunID, authority: .local()))
        if value == .null { return nil }
        return try JSONDecoder().decode([AppleExpertPromptDefinition<MacCanonicalJSONValue>].self, from: JSONEncoder().encode(value))
    }

    func previewExpertCapture(_ input: AppleAdmitExpertConversationMessage) throws -> AppleExpertCapturePreview<MacCanonicalJSONValue> {
        let value = try expertHost(.preview(input: input, authority: .local()))
        return try JSONDecoder().decode(AppleExpertCapturePreview<MacCanonicalJSONValue>.self, from: JSONEncoder().encode(value))
    }

    func admitExperts(_ request: AppleAdmitExpertConversationMessage, context: AppleExpertCaptureContext<MacCanonicalJSONValue>) throws -> AppleExpertMessageManifest<MacCanonicalJSONValue> {
        let result = try expertHost(.admit(input: request, context: context))
        let manifest = try JSONDecoder().decode(AppleExpertMessageManifest<MacCanonicalJSONValue>.self, from: JSONEncoder().encode(result))
        guard manifest.version == 1, manifest.input == request,
              manifest.entries.map(\.participant) == request.selected_participants else {
            throw MacApplicationPortError.rejected("Complete expert admission receipt ownership mismatch")
        }
        return manifest
    }

    func loadPreparedExpertResend(_ target: String) throws -> ApplePreparedExpertResend<MacCanonicalJSONValue>? {
        let value = try expertHost(.loadPreparedResend(conversationID: target, authority: .local()))
        if value == .null { return nil }
        return try JSONDecoder().decode(ApplePreparedExpertResend<MacCanonicalJSONValue>.self, from: JSONEncoder().encode(value))
    }
    func preparedEditedChild(_ target: String) throws -> ApplePreparedEditedResend<MacCanonicalJSONValue>? {
        let value = try execute(.object(["type": .string("load_prepared_edited_resend"), "conversation_id": .string(target)]))
        if value == .null { return nil }
        return try JSONDecoder().decode(ApplePreparedEditedResend<MacCanonicalJSONValue>.self, from: JSONEncoder().encode(value))
    }
}

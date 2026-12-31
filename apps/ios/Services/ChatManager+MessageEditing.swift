// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import UniformTypeIdentifiers

extension ChatManager {
    /// Rewind the existing owner; the regular execution path rebuilds current authority.
    func sendEditedMessage(_ request: AppleMessageEditSubmission, expectedModel: ModelInfo? = nil) async throws -> UUID {
        guard !isConversationExecution else { return try await container.chatManager.sendEditedMessage(request, expectedModel: expectedModel) }
        let runtime = container.applicationRuntime
        let input = request.inPlacePreparation()
        guard let owner = UUID(uuidString: input.conversation_id),
              let execution = executionForConversation(owner, prepareForSubmission: currentConversationId == owner)
                ?? ensureExecutionForConversation(owner) else { throw IOSApplicationRuntimeError.invalidResponse }
        if try runtime.editReceipt(request) == .admitted {
            NotificationCenter.default.post(name: .nolaConversationRewound, object: owner)
            return owner
        }
        guard execution.canBeginNewMessage, editedResendJobs[owner] == nil else { throw DeviceAgentCoordinatorError.alreadyRunning }
        // Check the same execution owner that will send, before Core notes the edit.
        guard let model = execution.getCurrentModel() else { throw ChatManagerError.noModelSelected }
        try expectedModel?.requireSameChatTarget(model)
        try execution.validateEditedResend(model: model, owner: owner)
        let preserved = preservedAttachmentsForEditedMessage(
            conversationID: input.conversation_id,
            messageID: input.message_id,
            runtime: runtime
        )
        let encoded = try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONEncoder().encode(input))
        let result = try runtime.executeAgentCommand(.object(["type": .string("prepare_in_place_resend"), "input": encoded]))
        let prepared = try JSONDecoder().decode(ApplePreparedInPlaceResend.self, from: JSONEncoder().encode(result))
        guard prepared.input == input else { throw IOSApplicationRuntimeError.invalidResponse }
        let rewindUserInfo: [AnyHashable: Any] = [
            "userMessageID": UUID(uuidString: prepared.user_message_id)
                ?? IOSCanonicalMessageIdentity.stableUUID(for: prepared.user_message_id),
            "assistantMessageID": UUID(uuidString: prepared.run_id + ":assistant")
                ?? IOSCanonicalMessageIdentity.stableUUID(for: prepared.run_id + ":assistant")
        ]
        let admission = AsyncThrowingStream<UUID, Error>.makeStream()
        execution.beginSubmissionAttempt()
        execution.prepareAgentTrace(conversationId: owner, canonicalAssistantMessageID: prepared.run_id + ":assistant")
        // A finished stream ignores later yields, including the completion fallback.
        let admit: @Sendable () -> Void = {
            admission.continuation.yield(owner)
            admission.continuation.finish()
        }
        execution.submissionCommitted = admit
        editedResendJobs[owner] = Task { @MainActor [self, execution] in
            defer {
                execution.submissionCommitted = nil; execution.editedTurn = nil
                editedResendJobs[owner] = nil
            }
            execution.editedTurn = (.init(queuedSubmissionID: prepared.run_id, userMessageID: prepared.user_message_id), prepared.replacement)
            do {
                _ = try await execution.processMessage(
                    input.edited_text,
                    userMessageMeta: preserved.metadata,
                    attachments: preserved.attachments,
                    selectedExperts: input.selected_experts ?? [],
                    expertMentions: input.expert_mentions, expectedModel: model
                )
                admit()
            } catch { execution.recordSubmissionFailure(error); admission.continuation.finish(throwing: error) }
        }
        for try await admitted in admission.stream {
            NotificationCenter.default.post(
                name: .nolaConversationRewound,
                object: admitted,
                userInfo: rewindUserInfo
            )
            return admitted
        }
        throw DeviceAgentCoordinatorError.missingTransition
    }

    private func validateEditedResend(model: ModelInfo, owner: UUID) throws {
        let parameters = try generationParameters(for: model, conversationID: owner)
        if model.isWebBackend {
            let provider = (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
            guard let host = model.pairedHostConnection, provider?.journalSourceHostID == host.hostID else {
                throw IOSApplicationRuntimeError.rejected(String(localized: "chat.web_host.missing_config_notice"))
            }
            _ = try requireJournalClient(provider)
            return
        }
        let runtime = container.applicationRuntime
        try Self.validateLocalRunAdmission(runtime: runtime, conversationID: owner.uuidString)
        try ModelParametersStore(applicationPort: runtime).parameterSnapshot(for: model.id).validateForSave(parameters)
        _ = try IOSPreparedRunModel.prepare(model: model, parameters: parameters, using: runtime)
    }

    func preservedAttachmentsForEditedMessage(
        conversationID: String,
        messageID: String,
        runtime: IOSApplicationRuntime
    ) -> (attachments: [ModelInput.Attachment], metadata: [String: String]?) {
        guard let conversation = try? runtime.loadConversation(id: conversationID),
              let original = conversation.messages.first(where: { $0.id == messageID }) else {
            return ([], nil)
        }

        var preservedMeta: [String: String] = [:]
        var attachments: [ModelInput.Attachment] = []
        var seenURIs = Set<String>()

        func loadAttachment(name: String, uriString: String, explicitMimeType: String?) -> ModelInput.Attachment? {
            guard !seenURIs.contains(uriString),
                  let url = URL(string: uriString),
                  url.isFileURL,
                  (try? url.resourceValues(forKeys: [.isRegularFileKey]).isRegularFile) == true,
                  let data = try? Data(contentsOf: url) else {
                return nil
            }
            seenURIs.insert(uriString)
            let mimeType = explicitMimeType
                ?? UTType(filenameExtension: url.pathExtension)?.preferredMIMEType
                ?? "application/octet-stream"
            return ModelInput.Attachment(
                name: name,
                mimeType: mimeType,
                base64Data: data.base64EncodedString()
            )
        }

        if let textPart = original.parts.first(where: { $0.kind == "text" }) ?? original.parts.first,
           let contentJSON = textPart.contentJSON,
           let meta = try? JSONDecoder().decode([String: String].self, from: Data(contentJSON.utf8)) {
            if let encoded = meta[ChatAttachmentMessagePayload.metadataKey] {
                preservedMeta[ChatAttachmentMessagePayload.metadataKey] = encoded
            }
            if let count = meta["attachmentCount"] {
                preservedMeta["attachmentCount"] = count
            }
            for item in ChatAttachmentMessagePayload.decode(from: meta) {
                guard let urlString = item.url,
                      let attachment = loadAttachment(name: item.name, uriString: urlString, explicitMimeType: nil) else {
                    continue
                }
                attachments.append(attachment)
            }
        }

        for part in original.parts where part.kind == "attachment" {
            guard let contentJSON = part.contentJSON,
                  let decoded = try? JSONDecoder().decode(IOSConversationProjectionV1.AttachmentPart.self, from: Data(contentJSON.utf8)),
                  let attachment = loadAttachment(name: decoded.name, uriString: decoded.uri, explicitMimeType: decoded.mimeType) else {
                continue
            }
            attachments.append(attachment)
        }

        return (attachments, preservedMeta.isEmpty ? nil : preservedMeta)
    }
}

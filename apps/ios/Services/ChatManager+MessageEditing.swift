// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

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
        let preserved = try await preservedAttachmentsForEditedMessage(
            conversationID: input.conversation_id,
            messageID: input.message_id,
            runtime: runtime
        )
        try Task.checkCancellation()
        guard execution.canBeginNewMessage, editedResendJobs[owner] == nil else { throw DeviceAgentCoordinatorError.alreadyRunning }
        // Check the same execution owner that will send, before Core notes the edit.
        guard let model = execution.getCurrentModel() else { throw ChatManagerError.noModelSelected }
        try expectedModel?.requireSameChatTarget(model)
        try execution.validateEditedResend(model: model, owner: owner)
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

    func conversationResource(_ part: AppleConversationResource.Part, conversationID: String,
                              runtime: IOSApplicationRuntime) async throws -> AppleConversationResource {
        let source = try runtime.conversationSourceOwner(conversationID: conversationID)
        let endpoint: AppleRemoteHostEndpoint?
        switch source {
        case .local: endpoint = nil
        case .remote(let host, _):
            guard let id = UUID(uuidString: conversationID), let provider = try uiProvider(conversationID: id) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            endpoint = try provider.conversationResourceEndpoint(hostID: host)
        case .unavailable: throw IOSApplicationRuntimeError.invalidResponse
        }
        let file = try await AppleConversationResource.resolve(part, conversationID: conversationID, databaseURL: runtime.databaseURL,
            source: source, endpoint: endpoint) { query in try await runtime.executeQueryAsync(query) }
        try Task.checkCancellation()
        guard try runtime.conversationSourceOwner(conversationID: conversationID) == source else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return file
    }

    @concurrent private static func restoredAttachment(_ file: AppleConversationResource,
                                                       part: AppleConversationResource.Part) async throws -> ModelInput.Attachment {
        let data = try file.contents()
        let mime = try part.mimeType ?? AppleValidatedAttachmentFile.inspect(file.url).mimeType
        // The indexed bytes have already gone through import. Re-encoding an image
        // here would change its digest on every edit.
        let text = mime.hasPrefix("image/") ? nil : AppleDocumentExtraction.parse(data, name: part.name, mime: mime)?.text ?? ""
        return .init(name: part.name, mimeType: mime, base64Data: data.base64EncodedString(), text: text)
    }

    func preservedAttachmentsForEditedMessage(
        conversationID: String,
        messageID: String,
        runtime: IOSApplicationRuntime
    ) async throws -> (attachments: [ModelInput.Attachment], metadata: [String: String]?) {
        // load_conversation may contain just the text row. Resource ownership is
        // carried by the canonical projection, even after a cold start.
        let projection = try await runtime.loadConversationProjectionV1Async(id: conversationID)
        guard IOSCommittedAssistantProjection.sameConversation(projection.conversationID, conversationID),
              let row = projection.messages.first(where: { $0.messageID == messageID }), row.role == .user else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let parts = row.parts.compactMap { part -> AppleConversationResource.Part? in
            guard case .attachment(let value) = part, AppleConversationResource.isOriginal(value) else { return nil }
            return value
        }
        if !parts.isEmpty {
            var attachments: [ModelInput.Attachment] = []
            var items: [ChatAttachmentMessagePayload.Item] = []
            for part in parts {
                let file = try await conversationResource(part, conversationID: conversationID, runtime: runtime)
                attachments.append(try await Self.restoredAttachment(file, part: part))
                items.append(.init(name: part.name, url: file.url.absoluteString, sizeBytes: file.size))
            }
            let payload = try AppleJSONCodec.encoder.encode(ChatAttachmentMessagePayload(version: 1, items: items))
            return (attachments, [ChatAttachmentMessagePayload.metadataKey: String(decoding: payload, as: UTF8.self),
                                  "attachmentCount": String(attachments.count)])
        }
        // A legacy import may only reopen this app's cache on a local conversation.
        guard try runtime.conversationSourceOwner(conversationID: conversationID) == .local,
              let conversation = try await runtime.loadConversationAsync(id: conversationID),
              let original = conversation.messages.first(where: { $0.id == messageID }) else { return ([], nil) }

        var preservedMeta: [String: String] = [:]
        var cached: [(name: String, url: URL, digest: String)] = []
        var seen = Set<String>()

        // Only resolve app-owned imports. A Host projection cannot grant
        // access to an arbitrary file URL on the phone.
        func preserve(name: String, uri: String) {
            guard let url = URL(string: uri), url.isFileURL else { return }
            let digest = url.deletingLastPathComponent().lastPathComponent
            guard digest.count == 64, digest.allSatisfy(\.isHexDigit),
                  let owned = ChatAttachmentStorage.existingURL(digest: digest, filename: name),
                  seen.insert(owned.path).inserted else { return }
            cached.append((name, owned, digest))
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
                if let uri = item.url { preserve(name: item.name, uri: uri) }
            }
        }

        for part in original.parts where part.kind == "attachment" {
            guard let contentJSON = part.contentJSON,
                  let decoded = try? JSONDecoder().decode(IOSConversationProjectionV1.AttachmentPart.self, from: Data(contentJSON.utf8)) else { continue }
            preserve(name: decoded.name, uri: decoded.uri)
        }

        let attachments = try await Task.detached(priority: .userInitiated) { [cached] in
            try cached.map { item -> ModelInput.Attachment in
                let file = try AppleValidatedAttachmentFile.inspect(item.url)
                let data = try ChatAttachmentStorage.cachedFile(item.url, size: file.byteCount, digest: item.digest)
                if file.isImage {
                    let image = try ChatAttachmentPipeline.normalizedImagePayload(data: data, contentType: file.contentType)
                    return .init(name: item.name, mimeType: image.mimeType, base64Data: image.data.base64EncodedString())
                }
                let parsed = AppleDocumentExtraction.parse(data, name: item.name, mime: file.mimeType)
                let text = parsed?.text ?? ""
                let document = AppleAttachmentDocument(format: parsed?.format, filename: item.name)
                return .init(name: item.name, mimeType: document?.mimeType ?? file.mimeType,
                             base64Data: try document?.original(data, text: text) ?? "", text: text)
            }
        }.value
        return (attachments, preservedMeta.isEmpty ? nil : preservedMeta)
    }
}

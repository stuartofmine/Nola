// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Expert room message dispatch, remote room execution/recovery, and edited message resend for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    func processExpertMessage(_ text: String, submissionID: String, entry: AppleExpertMessageEntry<AgentCoreJSONValue>) async throws {
        guard roomCanonicalIdentity == nil, !processingState.blocksInput,
              let uuid = UUID(uuidString: submissionID) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        guard entry.child_submission_id == submissionID, entry.participant.context_conversation_id == currentConversationId?.uuidString else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let prepared = try IOSPreparedRunModel.prepareExpert(entry, using: container.applicationRuntime)
        let captured: [AppleExpertPromptDefinition<AgentCoreJSONValue>]? = try container.applicationRuntime.expertHostOperation(
            .loadChildInstructions(conversationID: entry.participant.context_conversation_id, expectedRunID: entry.child_submission_id, authority: .local()))
        guard let captured else { throw IOSApplicationRuntimeError.rejected("The original expert instruction capture is unavailable") }
        let previousClient = executionClient
        roomPreparedModel = prepared
        roomExpertEntry = entry
        roomCapturedInstructions = captured
        executionClient = ModelService(provider: prepared.client)
        roomCanonicalIdentity = IOSCanonicalAgentTurnIdentity(queuedSubmissionID: submissionID,
            userMessageID: "\(submissionID):user")
        defer { roomCanonicalIdentity = nil; roomPreparedModel = nil; roomExpertEntry = nil; roomCapturedInstructions = nil; executionClient = previousClient }
        _ = try await processMessage(text, userMessageID: uuid)
    }

    func cancelPreparedRoomRequest(executionID: String) async throws {
        guard isConversationExecution, let context = currentConversationId?.uuidString,
              let store = container.conversationStore as? any ConversationRemoteTurnStore,
              let pending = try store.remoteSubmissionIntent(conversationID: context),
              pending.identity.submission_id == executionID,
              pending.phase == "prepared" || pending.phase == "bound" else { return }
        guard let provider = remoteSubmissionProviders[context]
                ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider else {
            throw IOSApplicationRuntimeError.rejected("The original paired Host is unavailable for cancellation")
        }
        _ = try await refreshRemoteSubmission(provider: provider, store: store,
            conversationID: context, cancel: true, expectedIdentity: pending.identity)
    }

    func prepareRemoteRoomExecution(text: String, executionID: UUID) async throws -> IOSRemoteSubmissionIntent {
        guard isConversationExecution, let context = currentConversationId,
              getCurrentModel()?.isWebBackend == true,
              let store = container.conversationStore as? any ConversationRemoteTurnStore else {
            throw IOSApplicationRuntimeError.rejected("Remote Room owner is unavailable")
        }
        let identity = IOSCanonicalAgentTurnIdentity(userMessageID: executionID)
        if let existing = try store.remoteSubmissionIntent(conversationID: context.uuidString),
           existing.identity.submission_id == identity.submissionID, existing.request_digest != nil {
            return existing
        }
        roomRemotePreparationOnly = true
        defer { roomRemotePreparationOnly = false }
        _ = try await processMessage(text, userMessageID: executionID)
        guard let bound = try store.remoteSubmissionIntent(conversationID: context.uuidString),
              bound.identity.submission_id == identity.submissionID, bound.phase == "bound", bound.request_digest != nil else {
            throw IOSApplicationRuntimeError.rejected("Room request was not durably frozen")
        }
        return bound
    }

    func executeRemoteRoomRequest(_ remote: IOSAgentRoomService.ExecutionIntent.Envelope.RemoteHost, text: String) async throws {
        guard isConversationExecution, currentConversationId?.uuidString == remote.identity.conversation_id,
              let provider = (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider,
              provider.journalSourceHostID == remote.identity.source_host_id,
              provider.observationClientID == remote.identity.client_id,
              let store = container.conversationStore as? any ConversationRemoteTurnStore,
              let original = try store.remoteSubmissionIntent(conversationID: remote.identity.conversation_id),
              original.identity == remote.identity, original.request_digest == remote.request_digest,
              let executionID = UUID(uuidString: remote.identity.submission_id) else {
            throw IOSApplicationRuntimeError.rejected("The original paired Room request is unavailable")
        }
        let observed = try await refreshRemoteSubmission(provider: provider, store: store,
            conversationID: remote.identity.conversation_id, cancel: false)
        if observed?.phase == "admitted" {
            await restoreRemoteJournalIfNeeded()
            return
        }
        guard observed?.phase == "bound" else {
            throw IOSApplicationRuntimeError.rejected("The original Room request is no longer dispatchable")
        }
        roomRemoteReplayIdentity = remote.identity
        defer { roomRemoteReplayIdentity = nil }
        // Source observation above proved no admission. The bound original is
        // replayed below; current tools/model/context are not used on the wire.
        processingState = .idle
        _ = try await processMessage(text, userMessageID: executionID)
    }
    /// Room recovery attaches only to this owner's exact canonical Run. It
    /// never begins another turn and preserves unknown-effect decision gates.
    func recoverRoomExecution(executionID: String) async throws {
        guard isConversationExecution, let conversationID = currentConversationId else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        if getCurrentModel()?.isWebBackend == true {
            await restoreRemoteJournalIfNeeded()
            return
        }
        await discoverUnknownEffectRecovery()
        guard deviceAgentCoordinator == nil, !messageInFlight,
              !unknownEffectRecoveryChecking, unknownEffectRecovery == nil,
              unknownEffectRecoveryError == nil, unknownEffectPendingConversationID == nil else { return }
        let projection = try container.applicationRuntime.loadConversationProjectionV1(id: conversationID.uuidString)
        guard projection.activeRun?.runID == executionID else { return }
        let identity = try IOSCanonicalAgentApplication.recoveryIdentity(store: container.applicationRuntime,
            conversationID: conversationID.uuidString, expectedRunID: executionID)
        let application = IOSCanonicalAgentApplication(store: container.applicationRuntime,
            descriptor: .init(conversationID: conversationID.uuidString, conversationTitle: "",
                identity: identity, userText: "", userContentJSON: nil, contextCheckpointID: nil, boundRunID: executionID))
        let frozen = try application.loadExactRunInvocation()
        guard let sessionID = frozen.coreSessionID else { throw DeviceAgentCoordinatorError.invalidTransition }
        let prepared = try IOSPreparedRunModel.recover(frozen, using: container.applicationRuntime)
        observeCommittedAssistant(conversationID: conversationID.uuidString,
            assistantMessageID: identity.assistantMessageID, generation: activeGenerationId)
        messageInFlight = true
        defer {
            messageInFlight = false
            scheduleQueuedSuccessorIfReady()
        }
        _ = try await runDeviceAgentTurn(sessionId: sessionID, input: "", history: [],
            conversationId: conversationID, preparedModel: prepared, turnIdentity: identity,
            persistedUserText: "", userContentJSON: nil, inputOrigin: .systemRecovery, recovering: frozen)
    }
}

extension ChatManager {
    /// Rewind the existing owner; the regular execution path rebuilds current authority.
    func sendEditedMessage(_ request: AppleMessageEditSubmission) async throws -> UUID {
        guard !isConversationExecution else { return try await container.chatManager.sendEditedMessage(request) }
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
        let preserved = preservedAttachmentsForEditedMessage(
            conversationID: input.conversation_id,
            messageID: input.message_id,
            runtime: runtime
        )
        let encoded = try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONEncoder().encode(input))
        let result = try runtime.executeAgentCommand(.object(["type": .string("prepare_in_place_resend"), "input": encoded]))
        let prepared = try JSONDecoder().decode(ApplePreparedInPlaceResend.self, from: JSONEncoder().encode(result))
        guard prepared.input == input else { throw IOSApplicationRuntimeError.invalidResponse }
        if prepared.deferred_rewind != true { NotificationCenter.default.post(name: .nolaConversationRewound, object: owner) }
        let rewindUserInfo: [AnyHashable: Any] = [
            "userMessageID": UUID(uuidString: prepared.user_message_id)
                ?? IOSCanonicalMessageIdentity.stableUUID(for: prepared.user_message_id),
            "assistantMessageID": UUID(uuidString: prepared.run_id + ":assistant")
                ?? IOSCanonicalMessageIdentity.stableUUID(for: prepared.run_id + ":assistant")
        ]
        let admission = AsyncThrowingStream<UUID, Error>.makeStream()
        execution.beginSubmissionAttempt()
        execution.prepareAgentTrace(conversationId: owner, canonicalAssistantMessageID: prepared.run_id + ":assistant")
        var admittedViaCallback = false
        execution.submissionCommitted = {
            admittedViaCallback = true
            admission.continuation.yield(owner)
            admission.continuation.finish()
        }
        editedResendJobs[owner] = Task { @MainActor [self, execution] in
            defer {
                execution.submissionCommitted = nil; execution.roomCanonicalIdentity = nil
                editedResendJobs[owner] = nil
            }
            execution.roomCanonicalIdentity = .init(queuedSubmissionID: prepared.run_id, userMessageID: prepared.user_message_id)
            do {
                _ = try await execution.processMessage(
                    input.edited_text,
                    userMessageMeta: preserved.metadata,
                    attachments: preserved.attachments,
                    selectedExperts: input.selected_experts ?? prepared.experts.map {
                        .init(agentID: $0.agent_id, agentRevision: $0.agent_revision, participantID: $0.participant_id, contextConversationID: $0.context_conversation_id)
                    },
                    expertMentions: input.expert_mentions
                )
                if !admittedViaCallback {
                    admission.continuation.yield(owner)
                    admission.continuation.finish()
                }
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

    /// Explicit cold recovery reads the durable original edited intent. No new
    /// editor IDs, current model selection, or source composer are substituted.
    func resumePreparedExpertConversation(_ conversationID: String) async throws -> Bool {
        guard !isConversationExecution else { return try await container.chatManager.resumePreparedExpertConversation(conversationID) }
        let runtime = container.applicationRuntime
        let loaded: ApplePreparedExpertResend<AgentCoreJSONValue>? = try runtime.expertHostOperation(
            .loadPreparedResend(conversationID: conversationID, authority: .local()))
        guard let prepared = loaded else { return false }
        guard prepared.input.target_conversation_id == conversationID else { throw IOSApplicationRuntimeError.invalidResponse }
        let source: AppleExpertMessageManifest<AgentCoreJSONValue>? = try runtime.expertHostOperation(
            .loadManifest(conversationID: prepared.input.source_conversation_id, messageID: prepared.input.source_message_id, authority: .local()))
        guard let manifest = source else { throw IOSApplicationRuntimeError.invalidResponse }
        _ = try await sendEditedExperts(input: prepared.input, sourceManifest: manifest)
        return true
    }

    /// Dispatch a complete Core expert plan. Admitted peers are observed on retry;
    /// a partial admission keeps the editor intent and never claims full success.
    func sendEditedExperts(input: ApplePrepareEditedResend,
        sourceManifest: AppleExpertMessageManifest<AgentCoreJSONValue>) async throws -> UUID {
        let runtime = container.applicationRuntime
        let plan: ApplePreparedExpertResend<AgentCoreJSONValue> = try runtime.expertHostOperation(
            .prepareResend(input: input, authority: .local()))
        guard plan.input == input, !plan.entries.isEmpty,
              plan.source_submission_id == sourceManifest.input.submission_id,
              plan.entries.count == sourceManifest.entries.count,
              sourceManifest.entries.map(\.participant) == sourceManifest.input.selected_participants,
              zip(plan.entries, sourceManifest.entries).allSatisfy({ entry, source in
                  entry.original.participant == source.participant && entry.original.child_submission_id == source.child_submission_id
                    && entry.original.child_user_message_id == source.child_user_message_id
                    && entry.participant.agent_id == source.participant.agent_id
                    && entry.participant.agent_revision == source.participant.agent_revision
                    && entry.prepared.source.run_id == source.child_submission_id
                    && entry.prepared.source.message_id == source.child_user_message_id
              }),
              let target = UUID(uuidString: input.target_conversation_id) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        var admitted = 0
        do {
            for entry in plan.entries {
                guard entry.prepared.input.target_conversation_id == entry.participant.context_conversation_id else {
                    throw IOSApplicationRuntimeError.invalidResponse
                }
                _ = try await dispatchPreparedEditedMessage(entry.prepared, expertRoomID: plan.room_id,
                    expertParentMessageID: plan.parent_message_id, expertParticipant: entry.participant)
                admitted += 1
            }
            let observed: ApplePreparedExpertResend<AgentCoreJSONValue>? = try runtime.expertHostOperation(
                .loadPreparedResend(conversationID: input.target_conversation_id, authority: .local()))
            guard let committed = observed else { throw IOSApplicationRuntimeError.invalidResponse }
            guard committed.input == input, committed.entries.count == plan.entries.count,
                  zip(committed.entries, plan.entries).allSatisfy({ current, original in
                      current.participant == original.participant &&
                      current.prepared.input == original.prepared.input &&
                      current.prepared.run_id == original.prepared.run_id &&
                      current.prepared.admitted_run_id == original.prepared.run_id
                  }) else { throw IOSApplicationRuntimeError.invalidResponse }
            return target
        } catch {
            if case IOSApplicationRuntimeError.outcomePending = error { throw error }
            throw IOSApplicationRuntimeError.rejected("Expert admission is partial (\(admitted)/\(plan.entries.count)). Retry this edit to resume the same intent. \(error.localizedDescription)")
        }
    }

    func dispatchPreparedEditedMessage(_ prepared: ApplePreparedEditedResend<AgentCoreJSONValue>,
        expertRoomID: String? = nil, expertParentMessageID: String? = nil,
        expertParticipant: AppleExpertParticipantReference? = nil) async throws -> UUID {
        let runtime = container.applicationRuntime
        guard let target = UUID(uuidString: prepared.input.target_conversation_id) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let roomService = IOSAgentRoomService(runtime: runtime)
        var roomReceipt: IOSRoomSubmission?
        var existingRoomIntent: IOSAgentRoomService.ExecutionIntent?
        if let expertRoomID, let expertParticipant, let expertParentMessageID {
            guard let receipt = try roomService.submission(roomID: expertRoomID, submissionID: prepared.run_id),
                  receipt.id == prepared.run_id, receipt.input.parentMessageID == expertParentMessageID,
                  receipt.contextConversationID == prepared.input.target_conversation_id,
                  receipt.selectedParticipantID == expertParticipant.participant_id else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            roomReceipt = receipt
            existingRoomIntent = try roomService.executionIntent(receipt)
        }
        let identity = try IOSCanonicalAgentTurnIdentity(editedResend: prepared)
        if let admitted = prepared.admitted_run_id {
            guard admitted == prepared.run_id,
                  roomReceipt == nil || roomReceipt?.executionID == prepared.run_id else { throw IOSApplicationRuntimeError.invalidResponse }
            if let roomReceipt { _ = try roomService.observeExecution(roomReceipt) }
            return target // Lost acknowledgement: observe the existing admission, never resubmit.
        }
        guard editedResendJobs[target] == nil else { throw DeviceAgentCoordinatorError.alreadyRunning }
        let capturedDefinitions: [AppleExpertPromptDefinition<AgentCoreJSONValue>]? = try runtime.expertHostOperation(
            .loadChildInstructions(conversationID: prepared.input.target_conversation_id, expectedRunID: prepared.run_id, authority: .local()))
        let definitions = capturedDefinitions ?? []
        let contextComponents = definitions.map {
            AgentCoreContextComponent(kind: .promptTemplate, id: $0.component_id,
                content: .string($0.content),
                source: .init(platform: .ios, title: "Expert instruction", mimeType: "text/plain"))
        }
        let model = try IOSPreparedRunModel.reconstitute(prepared.source.model, using: runtime)
        guard let conversation = try runtime.loadConversation(id: prepared.input.target_conversation_id),
              conversation.messages.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        guard let configured = container.conversationStore as? any ConfiguredConversationCreationStore else {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        if existingRoomIntent == nil {
            try configured.selectConversationModel(conversationID: target, model: model.displayModel, initialParameters: model.parameters)
        }
        guard let configuredTarget = try runtime.loadConversation(id: prepared.input.target_conversation_id),
              configuredTarget.messages.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
        if let receipt = roomReceipt {
            guard let revision = configuredTarget.configurationRevision,
                  let profile = try runtime.modelProfile(id: model.displayModel.id),
                  profile.enabled, profile.deletedAtMs == nil else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            let intent = IOSAgentRoomService.ExecutionIntent(execution_id: prepared.run_id,
                envelope: .init(kind: "native", platform: "ios", conversation_configuration_revision: revision,
                    model_profile_id: profile.id, model_profile_revision: profile.revision,
                    expected_parent_message_id: nil, text: prepared.input.edited_text))
            if let existingRoomIntent, existingRoomIntent != intent {
                throw IOSApplicationRuntimeError.rejected("The prepared expert target changed; no replacement request was sent")
            }
            let ready: IOSRoomSubmission
            if existingRoomIntent == nil { ready = try roomService.prepareExecution(receipt, intent: intent) }
            else { ready = receipt }
            let claim = try roomService.claimExecution(ready)
            guard claim.submission.executionID == prepared.run_id, claim.submission.state == "executing",
                  claim.submission.input == receipt.input else { throw IOSApplicationRuntimeError.invalidResponse }
            roomReceipt = claim.submission
        }
        let claimedRoomReceipt = roomReceipt
        let execution = ChatManager(container: container, restorePersistedState: false, isConversationExecution: true)
        execution.selectedModelInfo = model.displayModel
        execution.executionClient = ModelService(provider: model.client)
        execution.currentConversationId = target
        execution.activeGenerationId &+= 1
        execution.processingState = model.displayModel.isLocal ? .processingWithLocal : .processingWithCloud
        execution.beginSubmissionAttempt()
        execution.prepareAgentTrace(conversationId: target, canonicalAssistantMessageID: prepared.assistant_message_id)
        conversationExecutions[target] = execution
        let admission = AsyncThrowingStream<UUID, Error>.makeStream()
        execution.submissionCommitted = {
            do {
                let result = try runtime.executeAgentCommand(.object([
                    "type": .string("load_prepared_edited_resend"), "conversation_id": .string(prepared.input.target_conversation_id),
                ]))
                let committed = try JSONDecoder().decode(ApplePreparedEditedResend<AgentCoreJSONValue>.self,
                    from: JSONEncoder().encode(result))
                guard committed.input == prepared.input, committed.run_id == prepared.run_id,
                      committed.admitted_run_id == prepared.run_id,
                      committed.user_message_id == prepared.user_message_id,
                      committed.assistant_message_id == prepared.assistant_message_id else { throw IOSApplicationRuntimeError.invalidResponse }
                admission.continuation.yield(target)
                admission.continuation.finish()
            } catch { admission.continuation.finish(throwing: error) }
        }
        editedResendJobs[target] = Task { @MainActor [self, execution] in
            defer {
                execution.submissionCommitted = nil
                editedResendJobs[target] = nil
                if let claimedRoomReceipt { _ = try? roomService.observeExecution(claimedRoomReceipt) }
            }
            do {
                _ = try await execution.runDeviceAgentTurn(sessionId: prepared.input.target_conversation_id,
                    input: prepared.input.edited_text, history: [], conversationId: target, preparedModel: model,
                    turnIdentity: identity, persistedUserText: prepared.input.edited_text, userContentJSON: nil,
                    inputOrigin: .interactiveUser, expectedConfigurationRevision: configuredTarget.configurationRevision,
                    expectedParentMessageID: nil, contextComponents: contextComponents,
                    freshResendTarget: prepared.input.target_conversation_id)
                if case .error = execution.processingState {
                    // Preserve blocked-run error feedback set by runDeviceAgentTurn.
                } else {
                    execution.processingState = .idle
                }
                execution.thinkingFinished = true
                admission.continuation.finish(throwing: DeviceAgentCoordinatorError.missingTransition)
            } catch {
                execution.recordSubmissionFailure(error)
                execution.processingState = error is CancellationError ? .idle : .error(error.localizedDescription)
                admission.continuation.finish(throwing: error)
            }
        }
        for try await admitted in admission.stream { return admitted }
        throw DeviceAgentCoordinatorError.missingTransition
    }
}

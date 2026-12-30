// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    private func upsertHostToolEvent(_ event: HostAgentToolEvent) {
        if let idx = hostToolEvents.firstIndex(where: { $0.id == event.id }) {
            hostToolEvents[idx] = event
        } else {
            hostToolEvents.append(event)
        }
    }

    public func processMessage(
        _ message: String,
        displayMessage: String? = nil,
        userMessageMeta: [String: String]? = nil,
        attachments: [ModelInput.Attachment] = [],
        userMessageID: UUID? = nil,
        assistantMessageID: UUID? = nil,
        agentMode _: Bool = false,
        responseStyle: PromptResponseStyle? = nil,
        inputOrigin: AgentCoreInputOrigin = .interactiveUser,
        selectedExperts: [AppleMainExpertSelectionEntry] = [],
        expertMentions: AppleExpertMentions? = nil,
        expertSelectionSourceEpoch: String? = nil,
        goalInstruction: AgentCoreJSONValue? = nil,
        queuedMessageID: String? = nil, expectedModel: ModelInfo? = nil,
        onConfirmedCompletion: (@MainActor () -> Void)? = nil
    ) async throws -> String {
        if !isConversationExecution {
            guard let conversationID = ensureCurrentConversation(),
                  let session = executionForConversation(conversationID, prepareForSubmission: true) else {
                throw ChatManagerError.failedToCreateConversation("Missing conversation execution")
            }
            session.enableRetrieval = enableRetrieval
            session.preferredNativeAppHostId = preferredNativeAppHostId
            session.hybridDeviceToolsEnabled = hybridDeviceToolsEnabled
            session.hybridDeviceCapabilities = hybridDeviceCapabilities
            return try await session.processMessage(
                message, displayMessage: displayMessage, userMessageMeta: userMessageMeta,
                attachments: attachments, userMessageID: userMessageID, assistantMessageID: assistantMessageID,
                responseStyle: responseStyle, inputOrigin: inputOrigin, selectedExperts: selectedExperts,
                expertMentions: expertMentions, expertSelectionSourceEpoch: expertSelectionSourceEpoch,
                goalInstruction: goalInstruction, queuedMessageID: queuedMessageID, expectedModel: expectedModel,
                onConfirmedCompletion: onConfirmedCompletion
            )
        }
        if !selectedExperts.isEmpty { try AppleMainExpertSelectionContext(selectedExperts: selectedExperts).validate() }
        guard !messageInFlight, !processingState.blocksInput, activeCoreAgentTurnTask == nil else {
            throw DeviceAgentCoordinatorError.alreadyRunning
        }
        try validateNewMessageAdmission()
        messageInFlight = true
        defer {
            messageInFlight = false
            scheduleQueuedSuccessorIfReady()
            if remoteUIWakeRequested { wakeRemoteUIQueue() }
            wakeDeferredLocalGoalIfReady()
        }
        if remoteObservationUnresolved && observedRemoteRun == nil && remoteRunObservationError != nil {
            remoteObservationUnresolved = false
            remoteRunObservationError = nil
        }
        guard roomRemoteReplayIdentity != nil || (!remoteObservationUnresolved && observedRemoteRun == nil) else {
            throw IOSApplicationRuntimeError.rejected("The existing Host Run must be observed or resumed before another input")
        }
        knownUnsubmittedConversationID = nil
        remoteRunObserver.cancel()
        activeGenerationId &+= 1
        let myGeneration = activeGenerationId
        let isWebProvider = (effectiveLLMClient as? ModelService)?.currentProvider() is WebAgentProvider
        if isWebProvider { remoteStreamGeneration = myGeneration }
        defer {
            if remoteStreamGeneration == myGeneration { remoteStreamGeneration = nil }
            if !roomRemotePreparationOnly, activeGenerationId == myGeneration,
               (effectiveLLMClient as? ModelService)?.currentProvider() is WebAgentProvider {
                Task { [weak self] in await self?.restoreRemoteJournalIfNeeded() }
            }
        }
        committedAssistantOwner = nil; committedAssistantProjection = nil; committedJournalPresentation = nil
        remoteJournalPresentationCache = IOSRemoteJournalPresentationCache()

        let resolvedUserMessageID = userMessageID ?? UUID()
        let turnIdentity: IOSCanonicalAgentTurnIdentity
        if let roomCanonicalIdentity { turnIdentity = roomCanonicalIdentity }
        else if let queuedUIInput { turnIdentity = queuedUIInput.identity }
        else if let remoteQueuedUIIdentity { turnIdentity = remoteQueuedUIIdentity }
        else if let assistantMessageID {
            turnIdentity = try IOSCanonicalAgentTurnIdentity(userMessageID: resolvedUserMessageID, validatingVisibleAssistantMessageID: assistantMessageID)
        } else {
            turnIdentity = IOSCanonicalAgentTurnIdentity(userMessageID: resolvedUserMessageID)
        }

        var canonicalUserMessageMeta = mergedUserMessageMeta(displayMessage: displayMessage, extra: userMessageMeta) ?? [:]
        canonicalUserMessageMeta["nola.canonicalMessageID"] = turnIdentity.userMessageID
        guard let owner = currentConversationId,
              let submittedConversation = try? container.applicationRuntime.loadConversationTail(id: owner.uuidString),
              UUID(uuidString: submittedConversation.id) == owner else {
            throw IOSConversationPermissionError()
        }
        let submittedConfigurationRevision = submittedConversation.configurationRevision
        let submittedParentMessageID = submittedConversation.messages.last?.id

        let currentModel = getCurrentModel()
        try expectedModel?.requireSameChatTarget(currentModel)
        guard let model = currentModel else {
            let error = ChatManagerError.noModelSelected
            processingState = .error(error.errorDescription ?? L10n.chatErrorUnknown)
            throw error
        }
        guard (!roomRemotePreparationOnly && roomRemoteReplayIdentity == nil) || model.isWebBackend else {
            throw IOSApplicationRuntimeError.rejected("Room remote execution cannot switch to a device model")
        }
        if !model.isWebBackend && !IOSApplicationRuntime.isAvailable { throw IOSApplicationRuntimeError.applicationUnavailable }
        let useAutomaticDeviceAgent = !model.isWebBackend
        if let goalInstruction {
            guard useAutomaticDeviceAgent, let owner = currentConversationId,
                  let instruction = goalInstruction.objectFields, instruction.string("type") == "execute_goal",
                  instruction.string("conversation_id").flatMap(UUID.init(uuidString:)) == owner,
                  instruction.string("objective") == message, !isWebProvider, submissionCommitted == nil,
                  queuedUIInput == nil, remoteQueuedUIIdentity == nil else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
        hostToolEvents = []; v2CompactionSummary = nil
        var enteredStreamingPhase = false
        defer { if !enteredStreamingPhase, activeGenerationId == myGeneration, processingState.blocksInput { processingState = .idle } }

        if model.isLocal {
            processingState = .loadingLocalModel
            logger.log(.info, "ChatManager", "Loading local model", metadata: ["model": model.name])
            do { try await ensureLocalModelLoaded() }
            catch {
                processingState = .error(L10n.format("chat.error.failed_to_load_local_model_format", error.localizedDescription))
                logger.log(.error, "ChatManager", "Failed to load local model", metadata: ["error": error.localizedDescription])
                throw error
            }
        }

        let generationConversationId = currentConversationId
        var canonicalRemoteTurnStore: (any ConversationRemoteTurnStore)?
        var remoteSubmissionRetired = false
        var boundIdentity: IOSRemoteSubmissionIdentity?
        var sourceAdmitted = false
        var advanceAfterSeal = onConfirmedCompletion
        let journalProvider = (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        var journalConsumer: IOSAssistantJournalConsumer?

        guard generationConversationId == owner else { throw IOSConversationPermissionError() }
        if let conversationID = generationConversationId {
            observeCommittedAssistant(conversationID: conversationID.uuidString, assistantMessageID: turnIdentity.assistantMessageID, generation: myGeneration)
        }
        defer { if activeGenerationId == myGeneration { activeHostConversationId = nil } }

        var uiParams = try roomPreparedModel?.parameters ?? generationParameters(for: model, conversationID: generationConversationId)
        if roomPreparedModel == nil,
           let conv = conversation(),
           conv.botIdentity != nil,
           (uiParams.reasoningPreference?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true),
           let botEffort = conv.botReasoningEffort?.trimmingCharacters(in: .whitespacesAndNewlines),
           !botEffort.isEmpty, botEffort.lowercased() != "automatic" {
            uiParams.reasoningPreference = botEffort
        }
        let resolvedResponseStyle = roomPreparedModel?.parameters.responseStyle ?? responseStyle ?? conversation()?.promptResponseStyle ?? uiParams.responseStyle
        let thinkingEnabled = uiParams.showThinking
        guard ModelParameterLimits.remoteContextTokens.contains(uiParams.maxContextLength),
              ModelParameterLimits.outputTokens.contains(uiParams.maxOutputTokens) else {
            throw NolaError.llm(.invalidInput(reason: "Invalid conversation model limits"))
        }
        let preparedRunModel: IOSPreparedRunModel?
        if let roomPreparedModel { preparedRunModel = roomPreparedModel }
        else if useAutomaticDeviceAgent {
            preparedRunModel = try IOSPreparedRunModel.prepare(model: model, parameters: uiParams, using: container.applicationRuntime)
        } else { preparedRunModel = nil }

        processingState = model.isLocal ? .processingWithLocal : .processingWithCloud
        beginAgentTrace(conversationId: generationConversationId, assistantMessageID: turnIdentity.assistantMessageID)
        logger.log(.info, "ChatManager", "Processing message", metadata: ["provider": model.isLocal ? "local" : "cloud", "conversationId": generationConversationId?.uuidString ?? "", "messageLength": String(message.count)])

        var responseBasis: Set<String> = ((Int(userMessageMeta?["attachmentCount"] ?? "") ?? 0) > 0 || !attachments.isEmpty) ? ["file"] : []
        latestResponseMeta = [:]
        enteredStreamingPhase = true

        do {
            var promptToSend = message
            var preparedCorePayload: CorePreparedOutboundPayload?
            var preparedPromptComposition: AgentCorePromptComposition?
            if roomRemoteReplayIdentity == nil, let ctx = effectiveContextManager, let convId = generationConversationId {
                do {
                    logger.log(.debug, "ChatManager", ">>> Building context", metadata: ["conversationId": convId.uuidString])
                    let customInstructions = uiParams.customSystemPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
                    var userInstructionFragments: [AgentCorePromptFragment] = [
                        .init(id: "ios:user-response-style", layer: .responseStyle, trust: .userInstruction, cacheable: false, content: PromptTemplates.agentResponseStyle(resolvedResponseStyle))
                    ]
                    if !customInstructions.isEmpty {
                        userInstructionFragments.append(.init(id: "ios:user-custom-instructions", layer: .responseStyle, trust: .userInstruction, cacheable: false, content: customInstructions))
                    }
                    var components: [AgentCoreContextComponent] = []
                    if let entry = roomExpertEntry {
                        guard let definitions = roomCapturedInstructions else { throw IOSApplicationRuntimeError.invalidResponse }
                        userInstructionFragments = definitions.map { .init(id: $0.component_id, layer: .responseStyle, trust: .userInstruction, cacheable: false, content: $0.content) }
                        components = definitions.map { .init(kind: .promptTemplate, id: $0.component_id, content: .string($0.content), source: .init(platform: .ios, title: entry.display_name, mimeType: "text/plain")) }
                    } else if let store = container.conversationStore, let conversation = try store.getConversation(conversationId: convId), let templates = container.promptTemplates {
                        let template: PromptTemplate?
                        if let id = conversation.selectedPromptTemplateID { template = try templates.instructionTemplate(id: id) }
                        else if let language = conversation.language { template = try templates.getTemplate(for: language) }
                        else { template = nil }
                        if let template {
                            userInstructionFragments.append(.init(id: "prompt_template:\(template.id)", layer: .responseStyle, trust: .userInstruction, cacheable: false, content: template.content))
                            components.append(.init(kind: .promptTemplate, id: "prompt_template:\(template.id)", content: .string(template.content), source: .init(platform: .ios, title: template.name)))
                        }
                    }
                    for (index, attachment) in attachments.enumerated() {
                        components.append(.init(kind: .attachment, id: "attachment:\(index):\(attachment.name)", content: .string(attachment.name), source: .init(platform: .ios, title: attachment.name, mimeType: attachment.mimeType)))
                    }
                    let coreTools: [AgentCoreJSONValue] = useAutomaticDeviceAgent ? ((try? AgentCoreToolCatalog.prepareBoundPlan(
                        for: .deviceLocal,
                        expectedIdentity: AgentCoreExpectedIdentity(hostId: AgentCoreRuntimeConfig.localHostID, clientId: Bundle.main.bundleIdentifier ?? "nola-ios", sessionId: convId.uuidString),
                        isForeground: UIApplication.shared.applicationState == .active,
                        scopedGrants: agentCorePermissionBroker.scopedGrants, applicationRuntime: container.applicationRuntime
                    ).schemas) ?? []) : []
                    let payload = try await ctx.prepareOutboundPayload(for: convId, maxTokens: uiParams.maxContextLength, reservedOutputTokens: uiParams.maxOutputTokens, preserveRecentMessages: 8, additionalComponents: components, tools: coreTools, disclosesToCloud: !model.isLocal)
                    preparedCorePayload = payload
                    let composition = try AgentCorePromptComposer.compose([.init(id: "ios:host-identity", layer: .identity, trust: .hostFact, cacheable: true, content: PromptTemplates.agentIdentity)] + userInstructionFragments)
                    preparedPromptComposition = composition
                    let coreScopedContext = payload.messages.filter { $0.role == "system" && $0.contextKind != .promptTemplate }.map(\.content)
                    let renderedSystemPrompt = ([composition.rendered] + coreScopedContext).filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: "\n\n")
                    promptToSend = try payload.providerEnvelopeJSON(systemPrompt: renderedSystemPrompt, userQuery: message)
                    currentTokenCount = payload.metrics.totalPromptTokens
                } catch {
                    logger.log(.error, "ChatManager", "Outbound context preparation failed; request blocked", metadata: ["error": error.localizedDescription])
                    throw error
                }
            }

            let preparedAgentTurn = ConversationTurnInput(currentUserText: message, historySource: .prepared((preparedCorePayload?.messages ?? []).map { .init(role: $0.role, content: $0.content) }))
            func recordPreparedDataSourceUsage() async {
                guard let payload = preparedCorePayload, let conversationId = generationConversationId else { return }
                await effectiveContextManager?.recordPreparedDataSourceUsage(payload: payload, conversationId: conversationId, disclosedToCloud: !model.isLocal)
            }

            if useAutomaticDeviceAgent {
                guard let preparedRunModel else { throw NolaError.llm(.invalidInput(reason: "Run model was not prepared")) }
                await recordPreparedDataSourceUsage()
                return try await runDeviceAgentTurn(
                    sessionId: generationConversationId?.uuidString, input: goalInstruction == nil && queuedMessageID == nil ? preparedAgentTurn.input : message,
                    history: (preparedCorePayload?.preparedContextHistory ?? []) + preparedAgentTurn.history.map { AgentCoreMessage(role: $0.role, content: $0.content) },
                    conversationId: generationConversationId, preparedModel: preparedRunModel, turnIdentity: turnIdentity,
                    persistedUserText: expertMentions == nil ? message : (displayMessage ?? message),
                    userContentJSON: roomExpertEntry == nil ? (try? String(decoding: AppleJSONCodec.encoder.encode(canonicalUserMessageMeta), as: UTF8.self)) : nil,
                    attachments: attachments, inputOrigin: inputOrigin, expectedConfigurationRevision: submittedConfigurationRevision,
                    expectedParentMessageID: submittedParentMessageID,
                    contextComponents: (preparedCorePayload?.contextComponents ?? []) + (try mainExpertSelectionComponents(selectedExperts, expectedSourceEpoch: expertSelectionSourceEpoch, mentions: expertMentions)),
                    promptComposition: preparedPromptComposition, queuedUserAdmission: queuedUIInput?.admission,
                    goalInstruction: goalInstruction, queuedMessageID: queuedMessageID,
                    expectedModel: expectedModel,
                    onConfirmedCompletion: onConfirmedCompletion
                )
            }

            await recordPreparedDataSourceUsage()
            // Context preparation can suspend. Recheck Core before allocating
            // a remote intent so a rejected draft has no orphaned submission.
            guard myGeneration == activeGenerationId, currentConversationId == owner, !Task.isCancelled else {
                throw CancellationError()
            }
            let submittedConfiguration = try conversationForDispatch(owner, expectedRevision: submittedConfigurationRevision)
            try expectedModel?.requireSameChatTarget(submittedConfiguration.selectedModelInfo)
            let initialPermission = try IOSConversationSettingsObject.initialHostPermission(submittedConversation, confirmed: submittedConfiguration)
            guard let journalProvider, let remoteStore = container.conversationStore as? any ConversationRemoteTurnStore else {
                throw IOSApplicationRuntimeError.applicationUnavailable
            }
            if expectedModel != nil {
                guard let host = model.pairedHostConnection, journalProvider.journalSourceHostID == host.hostID else {
                    throw IOSChatModelChanged()
                }
            }
            let existingRoomRequest = try roomRemoteReplayIdentity.flatMap { try remoteStore.remoteSubmissionIntent(conversationID: $0.conversation_id) }
            if existingRoomRequest == nil {
                try remoteStore.prepareRemoteSubmission(.init(
                    sourceHostID: try requireJournalSourceHost(journalProvider),
                    clientID: try requireJournalClient(journalProvider),
                    conversationID: owner.uuidString, conversationTitle: submittedConfiguration.title ?? "",
                    identity: turnIdentity, userText: expertMentions == nil ? message : (displayMessage ?? message),
                    userContentJSON: try String(decoding: AppleJSONCodec.encoder.encode(canonicalUserMessageMeta), as: UTF8.self),
                    queuedMessageID: queuedMessageID,
                    contextCheckpointID: nil, createdAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
                ))
            }
            canonicalRemoteTurnStore = remoteStore
            activeHostConversationId = owner.uuidString
            journalConsumer = try IOSAssistantJournalConsumer(provider: journalProvider, store: remoteStore,
                conversationID: owner.uuidString, runID: turnIdentity.submissionID, assistantID: turnIdentity.assistantMessageID)

            currentResponse = ""; thinking = ""; thinkingFinished = false; hostToolEvents = []; v2CompactionSummary = nil
            if enableRetrieval { retrievalInProgress = true }
            let streamOutputEnabled = uiParams.streamOutput
            showThinking = thinkingEnabled

            var userPrefs: [String: String] = ["message": expertMentions == nil ? message : (displayMessage ?? message), "response_style": resolvedResponseStyle.rawValue]
            if let preparedCorePayload {
                userPrefs["prepared_core_payload"] = "true"
                userPrefs["prepared_core_payload_digest"] = preparedCorePayload.payloadDigest
                userPrefs["prepared_core_payload_json"] = promptToSend
            }
            let customSystemPrompt = uiParams.customSystemPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            if !customSystemPrompt.isEmpty, preparedCorePayload == nil || model.isWebBackend { userPrefs["custom_system_prompt"] = customSystemPrompt }
            if !thinkingEnabled { userPrefs["enable_thinking"] = "false" }
            if model.isWebBackend {
                userPrefs["expected_parent_message_id"] = submittedParentMessageID
                userPrefs["web_agent_max_iterations"] = "0"
                userPrefs["submission_id"] = turnIdentity.submissionID
                userPrefs["user_message_id"] = turnIdentity.userMessageID
                userPrefs["assistant_message_id"] = turnIdentity.assistantMessageID
                if let remoteQueuedUIIdentity { userPrefs["queued_user_command_id"] = remoteQueuedUIIdentity.submissionID }
                userPrefs["host_conversation_id"] = owner.uuidString
                userPrefs["execution_backend"] = submittedConfiguration.executionBackend
                userPrefs["permission_profile"] = initialPermission?.rawValue
                if let sessionID = submittedConfiguration.externalExecutionSessions[submittedConfiguration.executionBackend], !sessionID.isEmpty {
                    userPrefs["external_session_id"] = sessionID
                }
                userPrefs["agent_mode"] = "true"
                if hybridDeviceToolsEnabled {
                    userPrefs["hybrid_device_tools_enabled"] = "true"
                    userPrefs["hybrid_device_capabilities"] = hybridDeviceCapabilities.sorted().joined(separator: ",")
                    userPrefs["hybrid_device_result_egress_enabled"] = "true"
                }
                let nativeAppHostId = preferredNativeAppHostId.trimmingCharacters(in: .whitespacesAndNewlines)
                if !nativeAppHostId.isEmpty { userPrefs["native_app_host_id"] = nativeAppHostId }
            }

            let now = Date()
            let input = ModelInput(
                dateRange: ModelInput.DateRange(start: AppleJSONCodec.iso8601String(from: now.addingTimeInterval(-86400)), end: AppleJSONCodec.iso8601String(from: now)),
                candidates: [], userPrefs: userPrefs, attachments: attachments,
                selectedExperts: selectedExperts.isEmpty ? nil : selectedExperts,
                expertMentions: expertMentions, expertSelectionSourceEpoch: expertSelectionSourceEpoch
            )

            var accumulated = "", chunkIdx = 0, firstResponseLogged = false, webAgentThinkingOpen = false
            var emittedThinkingCharacterCount = 0, emittedResponseCharacterCount = 0, lastStreamProgress: Double = -1, sawThinkingTagInStream = false

            func consumeStreamChunk(_ chunk: String) throws {
                guard myGeneration == activeGenerationId else { throw CancellationError() }
                chunkIdx += 1
                if chunkIdx == 1 && retrievalInProgress { retrievalInProgress = false }
                accumulated += chunk
                if !sawThinkingTagInStream && (chunk.contains("<think") || chunk.contains("</think") || accumulated.contains("<think")) { sawThinkingTagInStream = true }
                if sawThinkingTagInStream {
                    let parsed = ChatThinkingParser.splitThinkingBlocks(from: accumulated)
                    if thinkingEnabled {
                        let thinkingDelta = try appendOnlyParsedDelta(parsed.thinking, emittedCharacterCount: &emittedThinkingCharacterCount, channel: "thinking")
                        if !thinkingDelta.isEmpty { thinking += thinkingDelta }
                    }
                    if streamOutputEnabled {
                        let cleanedLeading = ChatTextPolicy.trimmingLeadingNewlines(from: parsed.response)
                        let responseDelta = try appendOnlyParsedDelta(cleanedLeading, emittedCharacterCount: &emittedResponseCharacterCount, channel: "assistant")
                        if !responseDelta.isEmpty {
                            if !thinkingFinished { thinkingFinished = true }
                            currentResponse += responseDelta
                        }
                        if !firstResponseLogged, !cleanedLeading.isEmpty { firstResponseLogged = true }
                    }
                } else if streamOutputEnabled {
                    let responseDelta: String
                    if emittedResponseCharacterCount == 0 {
                        let cleaned = ChatTextPolicy.trimmingLeadingNewlines(from: accumulated)
                        responseDelta = cleaned; emittedResponseCharacterCount = cleaned.count
                    } else {
                        responseDelta = chunk; emittedResponseCharacterCount += chunk.count
                    }
                    if !responseDelta.isEmpty {
                        if !thinkingFinished { thinkingFinished = true }
                        currentResponse += responseDelta
                        if !firstResponseLogged { firstResponseLogged = true }
                    }
                }
                let prog = min(0.99, Double(chunkIdx) * 0.04)
                if chunkIdx == 1 || (prog - lastStreamProgress) >= 0.02 { lastStreamProgress = prog; processingState = .streaming(progress: prog) }
            }

            guard model.isWebBackend else {
                throw NolaError.llm(.invalidResponse(reason: "The Web Agent backend must provide the canonical Agent event stream."))
            }
            guard let conversationID = generationConversationId?.uuidString,
                  let intent = try remoteStore.remoteSubmissionIntent(conversationID: conversationID) else {
                throw IOSApplicationRuntimeError.rejected("Missing prepared remote submission")
            }
            let frozenPayload: AgentCoreJSONValue
            let bound: IOSRemoteSubmissionIntent
            if let replay = roomRemoteReplayIdentity {
                guard intent.identity == replay, let digest = intent.request_digest else { throw IOSApplicationRuntimeError.rejected("Room bound request identity changed") }
                frozenPayload = try remoteStore.remoteSubmissionRequest(identity: replay, digest: digest)
                bound = intent
            } else {
                let sourceWitness = try remoteStore.confirmedTerminalOwner(conversationID: conversationID, observedMessage: submittedConversation.messages.last)
                var payload = journalProvider.makeHostAgentPayload(input: input)
                if let queuedMessageID { payload["queued_message_id"] = queuedMessageID }
                if roomRemotePreparationOnly { payload.removeValue(forKey: "expert_dispatch") }
                do {
                    let semanticRequest = try await journalProvider.prepareHostToolPlan(payload, sourceRunID: sourceWitness?.run_id, sourceAssistantMessageID: sourceWitness?.assistant_message_id)
                    guard myGeneration == activeGenerationId else { throw CancellationError() }
                    frozenPayload = try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: JSONSerialization.data(withJSONObject: semanticRequest))
                    bound = try remoteStore.bindRemoteSubmissionRequest(identity: intent.identity, request: semanticRequest)
                } catch {
                    _ = try? remoteStore.abandonPreparedSubmission(intent.identity)
                    remoteSubmissionRetired = true
                    throw error
                }
            }
            guard bound.phase == "bound", let digest = bound.request_digest else { throw IOSApplicationRuntimeError.rejected("Remote submission is not dispatchable") }
            boundIdentity = bound.identity
            remoteSubmissionProviders[conversationID] = journalProvider
            if roomRemotePreparationOnly { processingState = .idle; return "" }

            let eventStream = journalProvider.generateAgentEventStream(input: input, boundRequestDigest: digest, frozenPayload: frozenPayload)
            var sourceDispatchError: String?
            defer {
                if myGeneration == activeGenerationId { cancelHostPermissionInteraction(); clearPendingV2UserQuestions() }
            }
            for try await event in eventStream {
                guard myGeneration == activeGenerationId else { throw CancellationError() }
                switch event {
                case .submissionReceipt(let raw):
                    let receipt = try AppleJSONCodec.decoder.decode(IOSSourceSubmissionReceipt.self, from: AppleJSONCodec.encoder.encode(raw))
                    guard receipt.identity == bound.identity, receipt.request_digest == digest else { throw IOSApplicationRuntimeError.rejected("Submission receipt identity changed") }
                    let accepted = try remoteStore.acceptRemoteSubmissionReceipt(receipt)
                    let alreadyAdmitted = sourceAdmitted
                    sourceAdmitted = accepted.phase == "admitted"
                    if sourceAdmitted && !alreadyAdmitted {
                        observeRemoteAgentTasks(conversationId: conversationID)
                        submissionCommitted?()
                        if let owner = generationConversationId {
                            Task { @MainActor [weak self] in await self?.autoNameConversationIfNeeded(conversationId: owner) }
                            permissionOwnerProjectionRunID = nil
                            refreshPermissionOwnerProjection(conversationID: owner)
                        }
                    }
                    if accepted.phase == "rejected" || accepted.phase == "cancelled" {
                        remoteSubmissionRetired = true
                        if queuedMessageID != nil, receipt.rejection_code == IOSStaleQueuedMessage.code {
                            throw IOSStaleQueuedMessage()
                        }
                        throw IOSApplicationRuntimeError.rejected(sourceDispatchError ?? receipt.rejection_code ?? "The original submission was cancelled before admission")
                    }
                case .coreTurnTerminal(let terminal, let trace):
                    if terminal.status != .completed { advanceAfterSeal = nil }
                    if let trace { agentTraceContext.adopt(trace); _ = applyAgentTrace(trace) }
                case .coreTaskUpdated(let envelope):
                    guard currentConversationId == generationConversationId else { continue }
                    if webAgentTaskProjectionReducer.apply(envelope, expectedSessionId: envelope.sessionId, expectedTurnId: envelope.turnId) == .applied {
                        agentTaskProjection = webAgentTaskProjectionReducer.projection
                    }
                case .corePermissionProjectionUpdated, .coreMemoryRuntimeProjectionUpdated:
                    break
                case .contextUsageUpdated(let usage):
                    guard UUID(uuidString: usage.sessionID) == generationConversationId, let journalConsumer else { throw IOSApplicationRuntimeError.rejected("Context usage wakeup has no admitted owner") }
                    _ = try await journalConsumer.recoverContextUsage()
                    guard myGeneration == activeGenerationId else { throw CancellationError() }
                    if let generationConversationId { refreshCommittedContextUsage(conversationID: generationConversationId) }
                case .assistantJournalCommitted(let hint):
                    guard let journalConsumer else { throw IOSApplicationRuntimeError.applicationUnavailable }
                    let previous = journalConsumer.receivedAssistantCursor
                    try await journalConsumer.receiveHint(hint, terminal: false)
                    guard myGeneration == activeGenerationId else { throw CancellationError() }
                    guard let cursor = journalConsumer.receivedAssistantCursor,
                          cursor.advances(previous, conversationID: conversationID, observedRunID: turnIdentity.submissionID)
                    else { continue }
                    if retrievalInProgress { retrievalInProgress = false }
                    if permissionOwnerProjectionRunID != bound.identity.submission_id, let owner = generationConversationId {
                        permissionOwnerProjectionRunID = bound.identity.submission_id
                        refreshPermissionOwnerProjection(conversationID: owner)
                    }
                    await refreshRemoteJournalPresentation(journalConsumer)
                    // Changes to a running part only need the new content. The
                    // metadata window is read on admission and at the seal.
                    if previous?.identity != cursor.identity { refreshCommittedAssistant() }
                case .assistantRunTerminalSealed(let hint):
                    guard let journalConsumer else { throw IOSApplicationRuntimeError.applicationUnavailable }
                    try await journalConsumer.receiveHint(hint, terminal: true)
                    guard myGeneration == activeGenerationId else { throw CancellationError() }
                    remoteObservationUnresolved = false; observedRemoteRun = nil
                    if let owner = generationConversationId { refreshPermissionOwnerProjection(conversationID: owner) }
                    await refreshRemoteJournalPresentation(journalConsumer, forceWindow: true)
                    refreshCommittedAssistant(); applyCommittedJournalText()
                case .trace(let trace):
                    agentTraceContext.adopt(trace); _ = applyAgentTrace(trace)
                case .permissionRequest(let request, _), .delegatedPermissionRequest(let request):
                    if case .permissionRequest(_, let trace) = event { agentTraceContext.adopt(trace); _ = applyAgentTrace(trace) }
                    guard sourceAdmitted, request.hostId == bound.identity.source_host_id, request.clientId == bound.identity.client_id,
                          request.sessionId == bound.identity.conversation_id, request.canonicalRunID == bound.identity.submission_id,
                          request.protocolVersion == WebAgentProvider.hostPermissionProtocolVersion, request.nonce?.isEmpty == false,
                          let expiresAt = request.expiresAt, expiresAt >= Int64(Date().timeIntervalSince1970) else {
                        throw NolaError.llm(.invalidResponse(reason: "The host permission request did not match the paired host identity."))
                    }
                    retrievalInProgress = false
                    processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                    startHostPermissionInteraction(
                        request, conversationId: generationConversationId, isCurrent: { myGeneration == self.activeGenerationId },
                        send: { try await journalProvider.submitHostPermissionDecision($0) },
                        onSubmitted: { [weak self] decision in
                            guard let self else { return }
                            if case .provideInstruction = decision { return }
                            self.applyAgentTrace(AgentTraceAdapter.permissionResolved(requestId: request.id, toolName: request.toolName, allowed: decision.isAllowed, context: &self.agentTraceContext))
                        }
                    )
                case .deviceToolRequest(let request, let trace):
                    agentTraceContext.adopt(trace); _ = applyAgentTrace(trace)
                    guard sourceAdmitted, request.hostId == bound.identity.source_host_id, request.clientId == bound.identity.client_id,
                          request.sessionId == generationConversationId?.uuidString, request.protocolVersion == 1,
                          !request.nonce.isEmpty, request.expiresAt >= Int64(Date().timeIntervalSince1970) else {
                        throw NolaError.llm(.invalidResponse(reason: "The device tool request did not match this paired host session."))
                    }
                    retrievalInProgress = false
                    guard let prepared = prepareHybridDeviceTool(request) else {
                        throw NolaError.llm(.invalidResponse(reason: "The paired host requested a device tool that is not enabled by the current Core plan."))
                    }
                    let displayRequest = HostAgentPermissionRequest(
                        id: request.id, allowConversation: false, toolName: prepared.resolvedTool.toolId,
                        argsPreview: request.argsPreview, match: prepared.permission.capability.rawValue,
                        reason: NSLocalizedString("chat.permission.hybrid.request_reason", value: "The paired host is requesting a device capability. The result will return only to this host session.", comment: "Hybrid device request reason"),
                        message: String(format: NSLocalizedString("chat.permission.hybrid.run_format", value: "Run %@ on this device", comment: "Hybrid device request action format"), AppleToolDisplayName.localized(prepared.resolvedTool.toolId) ?? prepared.resolvedTool.toolId),
                        nonce: request.nonce, hostId: request.hostId, clientId: request.clientId, sessionId: request.sessionId,
                        expiresAt: request.expiresAt, protocolVersion: request.protocolVersion, deviceBridge: true
                    )
                    cancelHostPermissionInteraction()
                    let decision = try await hostPermissionSession.waitForDecision(displayRequest, conversationID: generationConversationId)
                    guard myGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                    hostPermissionSession.clear(requestID: displayRequest.id)
                    let result = decision.isAllowed
                        ? await executeHybridDeviceTool(request, prepared: prepared)
                        : IOSAgentHostCallResult(callId: request.id, output: .object(["error": .string("Permission denied by user")]), isError: true)
                    guard myGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                    try await journalProvider.submitDeviceToolResult(deviceToolResultPayload(request: request, result: result))
                    guard myGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                    applyAgentTrace(AgentTraceAdapter.permissionResolved(requestId: request.id, toolName: request.toolName, allowed: decision.isAllowed, context: &agentTraceContext))
                case .externalSessionStarted(let backendID, let sessionID):
                    guard let conversationID = generationConversationId, let store = container.conversationStore,
                          var conversation = try store.getConversation(conversationId: conversationID),
                          conversation.executionBackend == backendID else {
                        throw NolaError.llm(.invalidResponse(reason: "The host returned an external session for a different execution unit."))
                    }
                    conversation.externalExecutionSessions[backendID] = sessionID
                    conversation.lastActiveAt = Date()
                    try store.updateConversationConfiguration(conversation)
                case .v2SessionStarted(let sessionId):
                    v2SessionID = sessionId.isEmpty ? conversationID : sessionId
                    retrievalInProgress = false; processingState = .streaming(progress: 0.05)
                    applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                case .v2StreamReset:
                    accumulated = ""; webAgentThinkingOpen = false
                    if currentConversationId == generationConversationId { currentResponse = ""; thinking = ""; thinkingFinished = false }
                case .v2ModelRetry(let message):
                    if currentConversationId == generationConversationId { modelRetry = message }
                case .v2TextDelta(let delta):
                    replyGoesOn()
                    // The Host sends both the journal cursor and the raw
                    // stream. A cursor can already include later deltas.
                    // Once admitted, never append them a second time.
                    guard journalConsumer?.receivedAssistantCursor == nil else { continue }
                    webAgentThinkingOpen = false
                    if !delta.isEmpty {
                        accumulated += delta; chunkIdx += 1
                        if currentConversationId == generationConversationId {
                            retrievalInProgress = false; thinkingFinished = true
                            if streamOutputEnabled { currentResponse += delta }
                            processingState = .streaming(progress: min(0.99, Double(chunkIdx) * 0.04))
                        }
                    }
                case .v2ReasoningDelta(let delta):
                    replyGoesOn()
                    guard journalConsumer?.receivedAssistantCursor == nil else { continue }
                    if !delta.isEmpty, currentConversationId == generationConversationId {
                        retrievalInProgress = false; thinkingFinished = false
                        if thinkingEnabled { thinking += delta }
                        processingState = .streaming(progress: min(0.98, max(0.05, Double(chunkIdx) * 0.04)))
                    }
                case .v2ToolStarted:
                    replyGoesOn()
                    if currentConversationId == generationConversationId {
                        if !thinking.isEmpty && !thinkingFinished { thinkingFinished = true }
                        applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                        retrievalInProgress = false; processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                    }
                case .v2ToolFinished:
                    replyGoesOn()
                    if currentConversationId == generationConversationId {
                        applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                        processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                    }
                case .v2Compacted(let summary):
                    v2CompactionSummary = summary.isEmpty ? String(localized: "chat.context.host.compacted") : summary
                    applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                case .v2UiSurface(let snapshot):
                    // The surface has its own identity and lifecycle. It does
                    // not create a tool call that could receive ToolFinished.
                    upsertV2UiSurface(snapshot)
                case .v2PermissionRequested(let requestID, let tool, let reason, let allowSessionGrant, let preview, let target, let suggestedPrefix):
                    guard !requestID.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
                    retrievalInProgress = false; thinkingFinished = true
                    processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                    let v2Request = HostAgentPermissionRequest(
                        id: requestID, allowConversation: allowSessionGrant, supportsIntervention: false,
                        toolName: tool, argsPreview: preview, match: target, reason: reason, message: reason.isEmpty ? tool : reason,
                        hostId: journalProvider.journalSourceHostID, sessionId: conversationID, requiresHostReview: true, suggestedPrefix: suggestedPrefix
                    )
                    startHostPermissionInteraction(
                        v2Request, conversationId: generationConversationId, isCurrent: { myGeneration == self.activeGenerationId },
                        send: { payload in
                            let resolution = payload["resolution"] as? [String: Any]
                            guard resolution?["type"] as? String != "intervention" else { throw IOSApplicationRuntimeError.invalidResponse }
                            let decision = (payload["decision"] as? String) ?? (resolution?["decision"] as? String)
                            let allow = (payload["allow"] as? Bool) ?? ["allow_once", "allow_conversation", "allow_always", "allow"].contains(decision ?? "")
                            let rememberForConversation = (payload["remember_for_conversation"] as? Bool) == true
                            let scope = (payload["scope"] as? String) ?? (decision == "allow_always" ? "always" : ((decision == "allow_conversation" || rememberForConversation) ? "session" : "once"))
                            try await journalProvider.v2RespondPermission(conversationID: self.v2SessionID ?? conversationID, requestID: requestID, allow: allow, scope: scope)
                        }
                    )
                case .v2UserQuestion(let requestID, let question, let options):
                    guard !requestID.isEmpty, AppleRemoteHostAPI.sameOwner(v2SessionID ?? conversationID, bound.identity.conversation_id) else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                    retrievalInProgress = false; thinkingFinished = true
                    enqueuePendingV2UserQuestion(V2UserQuestionPrompt(requestID: requestID, conversationID: bound.identity.conversation_id, question: question, options: options))
                    processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                case .v2UserQuestionResolved(let requestID):
                    // The host may time out the question or accept an answer on a different device.
                    guard let head = pendingV2UserQuestion, head.requestID == requestID,
                          AppleRemoteHostAPI.sameOwner(head.conversationID, bound.identity.conversation_id) else { continue }
                    pendingV2UserQuestions.removeFirst()
                case .v2TurnCompleted(let sessionID, _, let cancelled, let incomplete):
                    guard sessionID == conversationID else { throw IOSApplicationRuntimeError.rejected("Host completion refers to a different conversation") }
                    if cancelled || incomplete { advanceAfterSeal = nil }
                case .error(let message):
                    advanceAfterSeal = nil
                    if !sourceAdmitted { sourceDispatchError = message }
                    if webAgentThinkingOpen { try consumeStreamChunk("</think>\n"); webAgentThinkingOpen = false }
                    try consumeStreamChunk(WebAgentProvider.summaryStreamErrorLine(for: message))
                    applyAgentTrace(AgentTraceAdapter.web(.error(message), context: &agentTraceContext))
                    processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                }
            }
            if !sourceAdmitted {
                let original = try await refreshRemoteSubmission(provider: journalProvider, store: remoteStore, conversationID: conversationID, cancel: false)
                guard original?.identity == bound.identity, original?.request_digest == digest, original?.phase == "admitted" else {
                    throw IOSApplicationRuntimeError.rejected("The Host has not confirmed admission of the original submission")
                }
                sourceAdmitted = true
                submissionCommitted?()
            }

            guard let journalConsumer, let conversationID = generationConversationId else { throw IOSApplicationRuntimeError.rejected("Missing remote journal owner") }
            let finalJournalContent = try await settledHostJournal(journalConsumer, conversationID: conversationID, assistantID: turnIdentity.assistantMessageID, generation: myGeneration)
            let finalParsed = ChatThinkingParser.splitThinkingBlocks(from: accumulated)
            let journalReasoning = finalJournalContent.reasoning
            let finalThinking = !journalReasoning.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? journalReasoning : (!finalParsed.thinking.isEmpty ? finalParsed.thinking : thinking)
            let finalClean = ChatTextPolicy.trimmingLeadingNewlines(from: finalJournalContent.text)
            guard myGeneration == activeGenerationId else { return finalClean }

            retrievalInProgress = false
            if currentConversationId == generationConversationId {
                currentResponse = finalClean
                thinking = thinkingEnabled ? finalThinking : ""
                thinkingFinished = thinkingEnabled && !thinking.isEmpty
            }

            recordPersonalIntelligenceTurn(conversationId: conversationID, response: finalClean, model: model.name, route: model.isLocal ? "local" : "cloud")
            var meta = latestResponseMeta
            meta["model"] = model.name
            if let encoded = HostAgentToolEvent.encodeForConversationMeta(hostToolEvents) { meta[HostAgentToolEvent.conversationMetaKey] = encoded }
            if let encoded = ChatSourceReference.encodeForConversationMeta(sourceReferences) { meta[ChatSourceReference.conversationMetaKey] = encoded }
            if let encoded = AgentCoreTaskProjectionMeta.encode(agentTaskProjection, assistantMessageId: turnIdentity.visibleAssistantMessageID) { meta[AgentCoreTaskProjectionMeta.conversationMetaKey] = encoded }
            meta.merge(ChatAgentTraceMeta.values(thinking: thinkingEnabled ? finalThinking : "", phase: agentTraceProjection.phase), uniquingKeysWith: { _, latest in latest })
            if !hostToolEvents.isEmpty { responseBasis.insert("tools") }
            if !responseBasis.isEmpty { meta["nola.answerBasis"] = responseBasis.sorted().joined(separator: ",") }
            meta["nola.canonicalMessageID"] = turnIdentity.assistantMessageID
            latestResponseMeta = meta
            Task.detached { [weak self] in await self?.autoNameConversationIfNeeded(conversationId: conversationID) }

            finishHostTurn(journalConsumer, onConfirmedCompletion: advanceAfterSeal)
            logger.log(.info, "ChatManager", "Message processing sealed", metadata: ["responseLength": String(finalClean.count)])
            return finalClean
        } catch {
            if error is IOSStaleQueuedMessage, queuedMessageID != nil, !sourceAdmitted, !remoteSubmissionRetired {
                // A typed 409 precedes any receipt. Only retire our own bound
                // intent. The store rejects other owners and admitted turns.
                if let boundIdentity, let store = canonicalRemoteTurnStore {
                    remoteSubmissionRetired = (try? store.abandonPreparedSubmission(boundIdentity)) != nil
                } else if journalConsumer == nil {
                    remoteSubmissionRetired = true
                }
            }
            if !remoteSubmissionRetired, myGeneration == activeGenerationId, let journalConsumer, !Task.isCancelled {
                if let provider = journalProvider, let remoteStore = canonicalRemoteTurnStore, let conversationID = generationConversationId?.uuidString,
                   let refreshed = try? await refreshRemoteSubmission(provider: provider, store: remoteStore, conversationID: conversationID, cancel: false) {
                    remoteSubmissionRetired = refreshed.phase == "cancelled" || refreshed.phase == "rejected"
                    if !sourceAdmitted, refreshed.identity == boundIdentity, refreshed.phase == "admitted" {
                        sourceAdmitted = true
                        submissionCommitted?()
                    }
                }
                if !remoteSubmissionRetired, let owner = generationConversationId,
                   let content = try? await settledHostJournal(journalConsumer, conversationID: owner, assistantID: turnIdentity.assistantMessageID, generation: myGeneration) {
                    retrievalInProgress = false
                    finishHostTurn(journalConsumer, onConfirmedCompletion: sourceAdmitted ? advanceAfterSeal : nil)
                    return content.text
                }
            }
            retrievalInProgress = false
            if myGeneration == activeGenerationId {
                refreshCommittedAssistant()
                cancelHostPermissionInteraction()
                clearPendingV2UserQuestions()
            }
            if error is CancellationError && myGeneration != activeGenerationId { throw error }
            remoteObservationUnresolved = false
            if remoteSubmissionRetired { remoteSubmissionPending = false; processingState = .completed }
            else if error is CancellationError { processingState = .completed }
            else { processingState = .error(error.localizedDescription) }
            logger.log(.error, "ChatManager", "Message processing failed", metadata: ["errorCode": String((error as NSError).code), "conversationId": generationConversationId?.uuidString ?? ""])
            throw error
        }
    }

    private func finishHostTurn(_ consumer: IOSAssistantJournalConsumer, onConfirmedCompletion: (@MainActor () -> Void)?) {
        processingState = consumer.terminalResult?.value.blockedFeedback.map(ChatProcessingState.error) ?? .completed
        switch consumer.terminalResult?.value.kind {
        case .answered, .actionCompleted, .delegationAccepted: onConfirmedCompletion?()
        default: break
        }
    }

    func settledHostJournal(_ consumer: IOSAssistantJournalConsumer, conversationID: UUID, assistantID: String, generation: UInt64) async throws -> IOSJournalMessageContent {
        if consumer.terminalResult == nil {
            guard try await consumer.recoverTerminal() else {
                throw IOSApplicationRuntimeError.rejected("Host stream ended without a durable terminal seal; Run remains recoverable")
            }
        }
        try Task.checkCancellation()
        guard generation == activeGenerationId else { throw CancellationError() }
        await refreshRemoteJournalPresentation(consumer, forceWindow: true)
        let owner = IOSCommittedAssistantOwner(conversationID: conversationID.uuidString, assistantMessageID: assistantID, generation: generation)
        guard let snapshot = try IOSCommittedAssistantProjection.load(from: container.applicationRuntime, owner: owner),
              let cursor = snapshot.journalCursor else {
            throw IOSApplicationRuntimeError.rejected("Completed Run is missing its committed assistant journal")
        }
        let content = try await committedJournalReader.read(at: cursor)
        try Task.checkCancellation()
        guard generation == activeGenerationId else { throw CancellationError() }
        remoteObservationUnresolved = false; observedRemoteRun = nil
        refreshPermissionOwnerProjection(conversationID: conversationID)
        refreshCommittedContextUsage(conversationID: conversationID)
        refreshCommittedAssistant()
        presentJournalContent(content, generation: generation)
        return content
    }

    func appendOnlyParsedDelta(_ parsed: String, emittedCharacterCount: inout Int, channel: String) throws -> String {
        guard parsed.count >= emittedCharacterCount else {
            throw NolaError.llm(.invalidResponse(reason: "The provider rewrote the already emitted \(channel) stream."))
        }
        let start = parsed.index(parsed.startIndex, offsetBy: emittedCharacterCount)
        emittedCharacterCount = parsed.count
        return String(parsed[start...])
    }

    func mainExpertSelectionComponents(_ selected: [AppleMainExpertSelectionEntry], expectedSourceEpoch: String? = nil, mentions: AppleExpertMentions? = nil) throws -> [AgentCoreContextComponent] {
        guard !selected.isEmpty else { return [] }
        let selection = AppleMainExpertSelectionContext(selectedExperts: selected, expectedSourceStoreEpoch: expectedSourceEpoch, expertMentions: mentions)
        try selection.validate()
        return [.init(kind: .mainExpertSelection, id: "nola.main-expert-selection", content: try AppleJSONCodec.decoder.decode(AgentCoreJSONValue.self, from: AppleJSONCodec.encoder.encode(selection)), source: nil)]
    }

    func runCoreAgentTurn(
        sessionId: String?, input: String, conversationId: UUID?, preparedModel: IOSPreparedRunModel,
        permissionProfileOverride: String?,
        turnIdentity: IOSCanonicalAgentTurnIdentity?, userContentJSON: String?,
        attachments: [ModelInput.Attachment], contextComponents: [AgentCoreContextComponent],
        promptComposition: AgentCorePromptComposition?, owningGeneration: UInt64,
        goalInstruction: AgentCoreJSONValue? = nil, queuedMessageID: String? = nil
    ) async throws -> (text: String, completed: Bool) {
        let applicationStore = container.applicationRuntime
        let canonicalIdentity = turnIdentity ?? IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
        let canonicalConversationID = conversationId?.uuidString ?? sessionId ?? UUID().uuidString
        await agentCoreHostExecutor.acquireAgentSession(sessionId: canonicalConversationID)
        await agentCoreHostExecutor.installSkillSnapshot(enabledLocalSkillSnapshots(), sessionId: canonicalConversationID)
        defer { Task { await agentCoreHostExecutor.releaseAgentSession(sessionId: canonicalConversationID) } }

        let systemPrompt = promptComposition?.rendered ?? PromptTemplates.agentIdentity
        let mediaPayloads = IOSCoreAgentTurnRunner.buildMediaPayloads(attachments: attachments, userContentJSON: userContentJSON)
        let systemBlocks = IOSCoreAgentTurnRunner.buildSystemBlocks(from: contextComponents)
        let route = IOSCoreAgentTurnRunner.buildRoutePayload(preparedModel: preparedModel, enableThinking: showThinking)
        let deviceTools = IOSCoreAgentTurnRunner.buildDeviceToolSchemas()

        currentResponse = ""; thinking = ""; thinkingFinished = false; hostToolEvents = []
        processingState = .streaming(progress: 0.05)
        observeCommittedAssistant(conversationID: canonicalConversationID, assistantMessageID: canonicalIdentity.assistantMessageID, generation: owningGeneration)

        var pendingTextDelta = "", pendingReasoningDelta = "", lastCoalescedProgress: Double = 0.05
        var renderedCharacterCount = 0
        var streamFlushTask: Task<Void, Never>?

        @MainActor func flushPendingStreamDeltas() {
            streamFlushTask?.cancel(); streamFlushTask = nil
            guard activeGenerationId == owningGeneration else {
                pendingTextDelta.removeAll(keepingCapacity: false); pendingReasoningDelta.removeAll(keepingCapacity: false); return
            }
            if !pendingReasoningDelta.isEmpty {
                if retrievalInProgress { retrievalInProgress = false }
                thinking += pendingReasoningDelta; pendingReasoningDelta.removeAll(keepingCapacity: true)
                if thinkingFinished { thinkingFinished = false }
            }
            if !pendingTextDelta.isEmpty {
                if !thinking.isEmpty && !thinkingFinished { thinkingFinished = true }
                if retrievalInProgress { retrievalInProgress = false }
                if renderedCharacterCount < 4_000 { renderedCharacterCount += pendingTextDelta.count }
                currentResponse += pendingTextDelta; pendingTextDelta.removeAll(keepingCapacity: true)
                let nextProg = min(0.98, Double(renderedCharacterCount) / 4_000.0)
                if nextProg - lastCoalescedProgress >= 0.02 { lastCoalescedProgress = nextProg; processingState = .streaming(progress: nextProg) }
            }
        }

        @MainActor func scheduleStreamFlush() {
            guard streamFlushTask == nil else { return }
            streamFlushTask = Task { @MainActor in
                // 8ms (120Hz) micro-coalescing feeds the display-synced adaptive
                // stream pacer with near-zero latency while collapsing bursts.
                try? await Task.sleep(for: .milliseconds(8))
                if !Task.isCancelled { flushPendingStreamDeltas() }
            }
        }

        defer {
            streamFlushTask?.cancel(); streamFlushTask = nil
            activeCoreAgentTurnTask = nil; activeCoreAgentTurnPump = nil
            cancelCoreAgentInteractions()
            // Cancelling retires the live callbacks before Core seals the
            // turn. Recover its actual final state only for the same owner.
            if let owner = committedAssistantOwner, owner.generation != owningGeneration,
               owner.assistantMessageID == canonicalIdentity.assistantMessageID,
               IOSCommittedAssistantProjection.sameConversation(owner.conversationID, canonicalConversationID) {
                refreshCommittedAssistant(owner: owner)
            }
        }

        let localClient: LLMClient? = { if case .native = preparedModel.executionSource { return preparedModel.client }; return nil }()
        let callbacks = IOSCoreAgentTurnCallbacks(
            onUserMessageCommitted: { [weak self] in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                self.submissionCommitted?(); self.refreshCommittedAssistant()
            },
            onTextDelta: { [weak self] delta in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                self.replyGoesOn()
                pendingTextDelta += delta; scheduleStreamFlush()
            },
            onReasoningDelta: { [weak self] delta in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                self.replyGoesOn()
                pendingReasoningDelta += delta; scheduleStreamFlush()
            },
            onStreamReset: { [weak self] in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                streamFlushTask?.cancel(); streamFlushTask = nil
                pendingTextDelta.removeAll(keepingCapacity: false); pendingReasoningDelta.removeAll(keepingCapacity: false)
                renderedCharacterCount = 0; lastCoalescedProgress = 0.05
                if !self.currentResponse.isEmpty { self.currentResponse = "" }
                if !self.thinking.isEmpty { self.thinking = "" }
                if self.thinkingFinished { self.thinkingFinished = false }
            },
            onModelRetry: { [weak self] message in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                flushPendingStreamDeltas()
                self.modelRetry = message
            },
            onToolStarted: { [weak self] callId, name, argsPreview in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                self.replyGoesOn()
                flushPendingStreamDeltas()
                if !self.thinking.isEmpty && !self.thinkingFinished { self.thinkingFinished = true }
                self.upsertHostToolEvent(HostAgentToolEvent(id: callId, name: name, argsPreview: argsPreview, status: .running, display: name))
                let nextProg = min(0.95, Double(self.hostToolEvents.count) * 0.12)
                if nextProg - lastCoalescedProgress >= 0.02 { lastCoalescedProgress = nextProg; self.processingState = .streaming(progress: nextProg) }
            },
            onToolFinished: { [weak self] callId, name, status, summary in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                flushPendingStreamDeltas()
                let prev = self.hostToolEvents.first { $0.id == callId }
                self.upsertHostToolEvent(HostAgentToolEvent(id: callId, name: prev?.name ?? name,
                    argsPreview: prev?.argsPreview ?? "", status: status, display: prev?.display ?? name,
                    text: summary, textIsCoreSummary: true))
            },
            onJournalCommitted: { [weak self] in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                flushPendingStreamDeltas(); self.refreshCommittedAssistant()
            },
            onApprovalRequest: { [weak self] request, expiresAtMs in
                guard let self, self.activeGenerationId == owningGeneration else { return .deny }
                flushPendingStreamDeltas()
                let expiry = Task { @MainActor [weak self] in
                    let remaining = expiresAtMs - Int64(Date().timeIntervalSince1970 * 1000)
                    do { try await Task.sleep(for: .milliseconds(min(300_000, max(0, remaining)))) } catch { return }
                    if let cont = self?.coreAgentApprovalContinuations.removeValue(forKey: request.presentationID) {
                        self?.removeLocalAgentPermission(requestId: request.presentationID); cont.resume(returning: .deny)
                    }
                }
                defer { expiry.cancel() }
                return await withTaskCancellationHandler {
                    await withCheckedContinuation { continuation in
                        if Task.isCancelled || self.activeGenerationId != owningGeneration { continuation.resume(returning: .deny); return }
                        self.coreAgentApprovalContinuations[request.presentationID] = continuation
                        self.enqueueLocalAgentPermission(request)
                    }
                } onCancel: {
                    Task { @MainActor [weak self] in
                        if let cont = self?.coreAgentApprovalContinuations.removeValue(forKey: request.presentationID) {
                            self?.removeLocalAgentPermission(requestId: request.presentationID); cont.resume(returning: .deny)
                        }
                    }
                }
            },
            onUserQuestion: { [weak self] reqId, question, options in
                guard let self, self.activeGenerationId == owningGeneration else { return nil }
                flushPendingStreamDeltas()
                let prompt = V2UserQuestionPrompt(requestID: reqId, conversationID: canonicalConversationID, question: question, options: options)
                return await withTaskCancellationHandler {
                    await withCheckedContinuation { continuation in
                        if Task.isCancelled || self.activeGenerationId != owningGeneration { continuation.resume(returning: nil); return }
                        self.coreAgentUserQuestionContinuations[reqId] = continuation
                        self.enqueuePendingV2UserQuestion(prompt)
                    }
                } onCancel: {
                    Task { @MainActor [weak self] in
                        if let cont = self?.coreAgentUserQuestionContinuations.removeValue(forKey: reqId) {
                            self?.removePendingV2UserQuestion(requestID: reqId); cont.resume(returning: nil)
                        }
                    }
                }
            }
        )

        let turnTask = Task {
            try await IOSCoreAgentTurnRunner.run(
                runtime: applicationStore, conversationID: canonicalConversationID, runID: canonicalIdentity.submissionID,
                userMessageID: canonicalIdentity.userMessageID, assistantMessageID: canonicalIdentity.assistantMessageID,
                prompt: input, userContentJSON: userContentJSON, goalInstruction: goalInstruction, queuedMessageID: queuedMessageID,
                systemPrompt: systemPrompt, media: mediaPayloads,
                documents: attachments.filter { $0.text != nil }.map(\.corePayload), systemBlocks: systemBlocks,
                route: route, deviceTools: deviceTools, healthTool: IOSHealthTool(container: container),
                dataTools: IOSDataSourceTools(fetcher: container.urlFetcher, disclosesToCloud: !preparedModel.displayModel.isLocal),
                permissionProfile: permissionProfileOverride, localModelClient: localClient, hostExecutor: agentCoreHostExecutor,
                onPumpCreated: { [weak self] pump in
                    guard let self, self.activeGenerationId == owningGeneration, !Task.isCancelled else { pump.cancel(); return }
                    self.activeCoreAgentTurnPump = pump
                },
                callbacks: callbacks
            )
        }
        activeCoreAgentTurnTask = turnTask
        let result = try await withTaskCancellationHandler { try await turnTask.value } onCancel: { turnTask.cancel() }
        flushPendingStreamDeltas()
        guard owningGeneration == activeGenerationId, !Task.isCancelled, !result.cancelled else { throw CancellationError() }

        let finalText = result.finalText.trimmingCharacters(in: .whitespacesAndNewlines)
        if currentConversationId == conversationId {
            if !finalText.isEmpty { currentResponse = finalText }
            thinkingFinished = !thinking.isEmpty
        }
        processingState = .completed
        refreshCommittedAssistant()
        try? await refreshTerminalJournalWindow(conversationID: canonicalConversationID, generation: owningGeneration)
        if let conversationId {
            refreshPermissionOwnerProjection(conversationID: conversationId)
            Task { @MainActor [weak self] in await self?.autoNameConversationIfNeeded(conversationId: conversationId) }
        }
        // Preserve a partial reply but never continue the queue after it.
        return (finalText.isEmpty ? currentResponse : finalText, !result.incomplete)
    }

    func runDeviceAgentTurn(
        sessionId: String?, input: String, history: [AgentCoreMessage], conversationId: UUID?,
        preparedModel: IOSPreparedRunModel, turnIdentity: IOSCanonicalAgentTurnIdentity?,
        persistedUserText: String, userContentJSON: String?, attachments: [ModelInput.Attachment] = [],
        inputOrigin: AgentCoreInputOrigin, expectedConfigurationRevision: Int64? = nil,
        expectedParentMessageID: String? = nil, contextComponents: [AgentCoreContextComponent] = [],
        promptComposition: AgentCorePromptComposition? = nil, automationLease: IOSAutomationExecutionLease? = nil,
        automationSpec: IOSAutomationExecutionSpec? = nil, recovering: IOSExactRunInvocation? = nil,
        queuedUserAdmission: IOSQueuedUserAdmission? = nil, freshResendTarget: String? = nil,
        goalInstruction: AgentCoreJSONValue? = nil, queuedMessageID: String? = nil,
        expectedModel: ModelInfo? = nil,
        onConfirmedCompletion: (@MainActor () -> Void)? = nil
    ) async throws -> String {
        let permissionProfileOverride: String?
        if let conversationId, automationSpec == nil {
            let current = try conversationForDispatch(conversationId, expectedRevision: expectedConfigurationRevision)
            try expectedModel?.requireSameChatTarget(current.selectedModelInfo)
            // Normal interactive turns let Core resolve the authoritative live conversation / Bot permission policy.
            permissionProfileOverride = nil
        } else if conversationId == nil, let automationSpec, automationLease != nil,
                  automationSpec.permissionProfile == IOSPermissionMode.cautious.rawValue {
            permissionProfileOverride = IOSPermissionMode.cautious.rawValue
        } else {
            throw IOSConversationPermissionError()
        }
        let result = try await runCoreAgentTurn(
            sessionId: sessionId, input: input, conversationId: conversationId, preparedModel: preparedModel,
            permissionProfileOverride: permissionProfileOverride,
            turnIdentity: turnIdentity, userContentJSON: userContentJSON, attachments: attachments,
            contextComponents: contextComponents, promptComposition: promptComposition, owningGeneration: activeGenerationId,
            goalInstruction: goalInstruction, queuedMessageID: queuedMessageID
        )
        let applicationStore = container.applicationRuntime
        let canonicalConversationID = conversationId?.uuidString ?? sessionId ?? ""
        if !canonicalConversationID.isEmpty {
            let scheduler = container.scheduler
            let log = logger
            Task.detached(priority: .utility) {
                let memoryWorker = IOSCanonicalMemoryWorkerService(store: applicationStore)
                do {
                    if try !IOSConversationAccess.policy(canonicalConversationID, runtime: applicationStore).blockedContextKinds.contains(AgentCoreContextComponentKind.memory.rawValue),
                       try memoryWorker.hasClaimableJobs(conversationID: canonicalConversationID) {
                        await MainActor.run { scheduler.scheduleMemoryWorkerWake() }
                    }
                } catch {
                    log.log(.warn, "ChatManager", "Unable to inspect deferred Memory Worker queue", metadata: ["conversationId": canonicalConversationID, "error": error.localizedDescription])
                }
            }
        }
        if result.completed { onConfirmedCompletion?() }
        return result.text
    }

    func mergedUserMessageMeta(displayMessage: String?, extra: [String: String]?) -> [String: String]? {
        var meta = extra ?? [:]
        if let displayMessage, !displayMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { meta["displayText"] = displayMessage }
        return meta.isEmpty ? nil : meta
    }

    func recordPersonalIntelligenceTurn(conversationId: UUID, response: String, model: String, route: String) {
        let eventID = UUID().uuidString
        let summary = String(response.trimmingCharacters(in: .whitespacesAndNewlines).prefix(280))
        _ = container.applicationRuntime.ingestIntelligence(IntelligenceIngestRequest(
            events: [IntelligenceEvent(id: eventID, source: "conversation", kind: "turn.completed", subject: conversationId.uuidString, summary: summary.isEmpty ? "Conversation turn completed" : summary, importance: 0.35, confidence: 1, tags: ["conversation", route], dedupeKey: "conversation:\(conversationId.uuidString):\(eventID)")],
            outcomes: [IntelligenceTaskOutcome(taskType: "conversation", route: route, model: model, success: !summary.isEmpty)]
        ))
    }

    static func mergedMemoryProfile(existing: ChatMemoryProfile, newLongTermMemory: [String], newUserPreferences: [String], provenance: ChatMemoryProvenance, observedAt: Date) -> ChatMemoryProfile {
        existing.addingMemory(longTerm: newLongTermMemory, preferences: newUserPreferences, provenance: provenance, observedAt: observedAt)
    }

    func autoNameConversationIfNeeded(conversationId: UUID? = nil) async {
        guard let convId = conversationId ?? currentConversationId else { return }
        let runtime = container.applicationRuntime
        do {
            if let title = try await Task.detached(priority: .utility, operation: { try runtime.refreshFirstMessageTitle(id: convId.uuidString) }).value {
                NotificationCenter.default.post(name: .nolaConversationRenamed, object: convId, userInfo: ["title": title])
            }
        } catch {
            logger.log(.debug, "ChatManager", "Auto-name conversation failed", metadata: ["error": error.localizedDescription])
        }
    }
}

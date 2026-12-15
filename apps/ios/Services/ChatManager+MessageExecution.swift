// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Primary message processing pipeline, streaming/host journal settlement, device agent turn execution, and post-turn persistence for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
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
        expertSelectionSourceEpoch: String? = nil
    ) async throws -> String {
        if !isConversationExecution {
            guard let conversationID = ensureCurrentConversation(),
                  let session = executionForConversation(conversationID, prepareForSubmission: true) else {
                throw ChatManagerError.failedToCreateConversation("Missing conversation execution")
            }
            // The session and provider are captured before suspension. Another
            // selection never changes this request's owner or cancellation target.
            session.enableRetrieval = enableRetrieval
            session.preferredNativeAppHostId = preferredNativeAppHostId
            session.hybridDeviceToolsEnabled = hybridDeviceToolsEnabled
            session.hybridDeviceCapabilities = hybridDeviceCapabilities
            return try await session.processMessage(message, displayMessage: displayMessage,
                userMessageMeta: userMessageMeta, attachments: attachments,
                userMessageID: userMessageID, assistantMessageID: assistantMessageID,
                responseStyle: responseStyle, inputOrigin: inputOrigin, selectedExperts: selectedExperts, expertMentions: expertMentions, expertSelectionSourceEpoch: expertSelectionSourceEpoch)
        }
        if !selectedExperts.isEmpty { try AppleMainExpertSelectionContext(selectedExperts: selectedExperts).validate() }
        guard !messageInFlight, !processingState.blocksInput, deviceAgentCoordinator == nil else {
            throw DeviceAgentCoordinatorError.alreadyRunning
        }
        try validateNewMessageAdmission()
        messageInFlight = true
        defer {
            messageInFlight = false
            scheduleQueuedSuccessorIfReady()
            if remoteUIWakeRequested { wakeRemoteUIQueue() }
        }
        if remoteObservationUnresolved && observedRemoteRun == nil && remoteRunObservationError != nil {
            remoteObservationUnresolved = false
            remoteRunObservationError = nil
        }
        guard roomRemoteReplayIdentity != nil || (!remoteObservationUnresolved && observedRemoteRun == nil) else {
            throw IOSApplicationRuntimeError.rejected("The existing Host Run must be observed or resumed before another input")
        }
        // Retire the proof before any submission can reach a remote peer. A
        // failure/interrupt after this point must use normal recovery guards.
        knownUnsubmittedConversationID = nil
        remoteRunObserver.cancel()
        // Bump generation: any older streaming loop now sees a stale id and
        // aborts before persisting / mutating @Published state.
        activeGenerationId &+= 1
        let myGeneration = activeGenerationId
        if (effectiveLLMClient as? ModelService)?.currentProvider() is WebAgentProvider {
            remoteStreamGeneration = myGeneration
        }
        defer {
            if remoteStreamGeneration == myGeneration { remoteStreamGeneration = nil }
            if !roomRemotePreparationOnly, activeGenerationId == myGeneration,
               (effectiveLLMClient as? ModelService)?.currentProvider() is WebAgentProvider {
                Task { [weak self] in await self?.restoreRemoteJournalIfNeeded() }
            }
        }
        committedAssistantOwner = nil
        committedAssistantProjection = nil
        committedJournalPresentation = nil
        remoteJournalPresentationCache = IOSRemoteJournalPresentationCache()
        let resolvedUserMessageID = userMessageID ?? UUID()
        let turnIdentity = if let roomCanonicalIdentity {
            roomCanonicalIdentity
        } else if let queuedUIInput {
            queuedUIInput.identity
        } else if let remoteQueuedUIIdentity {
            remoteQueuedUIIdentity
        } else if let assistantMessageID {
            try IOSCanonicalAgentTurnIdentity(
                userMessageID: resolvedUserMessageID,
                validatingVisibleAssistantMessageID: assistantMessageID
            )
        } else {
            IOSCanonicalAgentTurnIdentity(userMessageID: resolvedUserMessageID)
        }
        var canonicalUserMessageMeta = mergedUserMessageMeta(
            displayMessage: displayMessage,
            extra: userMessageMeta
        ) ?? [:]
        canonicalUserMessageMeta["nola.canonicalMessageID"] = turnIdentity.userMessageID
        let submittedConversation = currentConversationId.flatMap { id in
            try? container.applicationRuntime.loadConversation(id: id.uuidString)
        }
        let submittedConfigurationRevision = submittedConversation?.configurationRevision
        let submittedParentMessageID = submittedConversation?.messages.last?.id

        guard let model = getCurrentModel() else {
            let error = ChatManagerError.noModelSelected
            processingState = .error(error.errorDescription ?? L10n.chatErrorUnknown)
            throw error
        }
        guard (!roomRemotePreparationOnly && roomRemoteReplayIdentity == nil) || model.isWebBackend else {
            throw IOSApplicationRuntimeError.rejected("Room remote execution cannot switch to a device model")
        }
        // Direct local and API-backed models share the same Core Agent path.
        // A Web-backed model is already executed by its remote Agent Host and
        // must not be wrapped in a second device Agent.
        if !model.isWebBackend && !IOSApplicationRuntime.isAvailable {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        let useAutomaticDeviceAgent = !model.isWebBackend
        hostToolEvents = []
        v2CompactionSummary = nil
        var enteredStreamingPhase = false
        defer {
            if !enteredStreamingPhase, activeGenerationId == myGeneration, processingState.blocksInput {
                processingState = .idle
            }
        }
        
        if model.isLocal {
            processingState = .loadingLocalModel
            logger.log(.info, "ChatManager", "Loading local model", metadata: ["model": model.name])
            
            do {
                try await ensureLocalModelLoaded()
            } catch {
                processingState = .error(L10n.format("chat.error.failed_to_load_local_model_format", error.localizedDescription))
                logger.log(.error, "ChatManager", "Failed to load local model", 
                          metadata: ["error": error.localizedDescription])
                throw error
            }
        }
        
        var generationConversationId = currentConversationId
        var canonicalRemoteTurnStore: (any ConversationRemoteTurnStore)?
        var remoteSubmissionRetired = false
        var remoteSourceAdmitted = false
        let journalProvider = (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        var journalConsumer: IOSAssistantJournalConsumer?
        if let store = container.conversationStore {
            if currentConversationId == nil {
                if let convId = startConversation() {
                    currentConversationId = convId
                    generationConversationId = convId
                } else {
                    logger.log(.warn, "ChatManager", "Failed to initialize conversation")
                }
            }
            
            if let convId = currentConversationId {
                do {
                    if let _ = try store.getConversation(conversationId: convId) {
                        if !useAutomaticDeviceAgent {
                            guard let remoteStore = store as? any ConversationRemoteTurnStore else {
                                throw IOSApplicationRuntimeError.applicationUnavailable
                            }
                            let title = try store.getConversation(conversationId: convId)?.title ?? ""
                            let existingRoomRequest = roomRemoteReplayIdentity.flatMap { identity in
                                try? remoteStore.remoteSubmissionIntent(conversationID: identity.conversation_id)
                            }
                            if existingRoomRequest == nil {
                            try remoteStore.prepareRemoteSubmission(.init(
                                sourceHostID: try requireJournalSourceHost(journalProvider),
                                clientID: try requireJournalClient(journalProvider),
                                conversationID: convId.uuidString,
                                conversationTitle: title,
                                identity: turnIdentity,
                                userText: expertMentions == nil ? message : (displayMessage ?? message),
                                userContentJSON: try? String(decoding: JSONEncoder().encode(canonicalUserMessageMeta), as: UTF8.self),
                                contextCheckpointID: nil,
                                createdAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
                            ))
                            }
                            canonicalRemoteTurnStore = remoteStore
                        }
                        generationConversationId = convId
                        logger.log(.debug, "ChatManager", useAutomaticDeviceAgent ? "Canonical Run prepared" : "User message appended", metadata: ["conversationId": convId.uuidString])
                    } else {
                        throw IOSApplicationRuntimeError.rejected("The original conversation was deleted. The captured submission is retained; create a new conversation explicitly.")
                    }
                } catch {
                    logger.log(.error, "ChatManager", "Failed to append user message", metadata: ["error": error.localizedDescription])
                    throw error
                }
            }
        }

        activeHostConversationId = model.isWebBackend ? generationConversationId?.uuidString : nil
        if model.isWebBackend, let journalProvider, let canonicalRemoteTurnStore,
           let conversationID = generationConversationId?.uuidString {
            journalConsumer = try IOSAssistantJournalConsumer(provider: journalProvider, store: canonicalRemoteTurnStore,
                conversationID: conversationID, runID: turnIdentity.submissionID, assistantID: turnIdentity.assistantMessageID)
        }
        if let conversationID = generationConversationId {
            observeCommittedAssistant(
                conversationID: conversationID.uuidString,
                assistantMessageID: turnIdentity.assistantMessageID, generation: myGeneration
            )
        }
        defer {
            if activeGenerationId == myGeneration {
                activeHostConversationId = nil
            }
        }

        // Freeze the effective model parameters after resolving/creating the
        // conversation, before preparing context or starting provider work.
        let uiParams: ModelParameters
        if let roomPreparedModel { uiParams = roomPreparedModel.parameters }
        else { uiParams = try generationParameters(for: model, conversationID: generationConversationId) }
        let resolvedResponseStyle = roomPreparedModel?.parameters.responseStyle ?? responseStyle ?? conversation()?.promptResponseStyle ?? uiParams.responseStyle
        let thinkingEnabled = uiParams.showThinking
        guard ModelParameterLimits.remoteContextTokens.contains(uiParams.maxContextLength),
              ModelParameterLimits.outputTokens.contains(uiParams.maxOutputTokens) else {
            throw NolaError.llm(.invalidInput(reason: "Invalid conversation model limits"))
        }
        let preparedRunModel: IOSPreparedRunModel?
        if let roomPreparedModel { preparedRunModel = roomPreparedModel }
        else { preparedRunModel = useAutomaticDeviceAgent
            ? try IOSPreparedRunModel.prepare(model: model, parameters: uiParams,
                resolveCloud: { try ModelSelectionManager.resolvedCloudProfileForRun($0, using: self.container.applicationRuntime, parameters: uiParams) }) : nil }

        processingState = model.isLocal ? .processingWithLocal : .processingWithCloud
        beginAgentTrace(
            conversationId: generationConversationId,
            assistantMessageID: turnIdentity.assistantMessageID
        )
        logger.log(.info, "ChatManager", "Processing message", metadata: [
            "provider": model.isLocal ? "local" : "cloud",
            "messageLength": String(message.count)
        ])
        
        // Track whether we started streaming so catch can decide how to transition UI state
        var responseBasis: Set<String> = []
        if (Int(userMessageMeta?["attachmentCount"] ?? "") ?? 0) > 0 || !attachments.isEmpty {
            responseBasis.insert("file")
        }
        latestResponseMeta = [:]

        enteredStreamingPhase = true
        do {
            var promptToSend = message
            var preparedCorePayload: CorePreparedOutboundPayload?
            var preparedPromptComposition: AgentCorePromptComposition?
            if roomRemoteReplayIdentity == nil, let ctx = effectiveContextManager, let convId = generationConversationId {
                let maxTokens = uiParams.maxContextLength
                do {
                    logger.log(.debug, "ChatManager", ">>> Building context", metadata: ["conversationId": convId.uuidString])
                    let responseStyleInstruction = PromptTemplates.agentResponseStyle(resolvedResponseStyle)
                    let customInstructions = uiParams.customSystemPrompt
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                    var userInstructionFragments: [AgentCorePromptFragment] = [
                        .init(
                            id: "ios:user-response-style",
                            layer: .responseStyle,
                            trust: .userInstruction,
                            cacheable: false,
                            content: responseStyleInstruction
                        )
                    ]
                    if !customInstructions.isEmpty {
                        userInstructionFragments.append(.init(
                            id: "ios:user-custom-instructions",
                            layer: .responseStyle,
                            trust: .userInstruction,
                            cacheable: false,
                            content: customInstructions
                        ))
                    }
                    var components: [AgentCoreContextComponent] = []
                    if let entry = roomExpertEntry {
                        guard let definitions = roomCapturedInstructions else { throw IOSApplicationRuntimeError.invalidResponse }
                        userInstructionFragments = definitions.map { .init(id: $0.component_id, layer: .responseStyle,
                            trust: .userInstruction, cacheable: false, content: $0.content) }
                        components = definitions.map {
                            return AgentCoreContextComponent(kind: .promptTemplate, id: $0.component_id,
                                content: .string($0.content), source: .init(platform: .ios, title: entry.display_name, mimeType: "text/plain"))
                        }
                        // Captured managed absence and user guidance remain exact.
                    } else {
                        if let store = container.conversationStore,
                           let conversation = try store.getConversation(conversationId: convId),
                           let templates = container.promptTemplates {
                            let template: PromptTemplate?
                            if let id = conversation.selectedPromptTemplateID {
                                template = try templates.instructionTemplate(id: id)
                            } else if let language = conversation.language {
                                template = try templates.getTemplate(for: language)
                            } else { template = nil }
                            if let template {
                                userInstructionFragments.append(.init(
                                    id: "prompt_template:\(template.id)",
                                    layer: .responseStyle,
                                    trust: .userInstruction,
                                    cacheable: false,
                                    content: template.content
                                ))
                                components.append(
                                    AgentCoreContextComponent(
                                        kind: .promptTemplate,
                                        id: "prompt_template:\(template.id)",
                                        content: .string(template.content),
                                        source: .init(platform: .ios, title: template.name)
                                    )
                                )
                            }
                        }
                    }
                    for (index, attachment) in attachments.enumerated() {
                        components.append(
                            AgentCoreContextComponent(
                                kind: .attachment,
                                id: "attachment:\(index):\(attachment.name)",
                                content: .string(attachment.name),
                                source: .init(
                                    platform: .ios,
                                    title: attachment.name,
                                    mimeType: attachment.mimeType
                                )
                            )
                        )
                    }
                    let coreTools: [AgentCoreJSONValue] = {
                        guard useAutomaticDeviceAgent else { return [] }
                        let identity = AgentCoreExpectedIdentity(
                            hostId: "ios-local",
                            clientId: Bundle.main.bundleIdentifier ?? "nola-ios",
                            sessionId: convId.uuidString
                        )
                        return (try? AgentCoreToolCatalog.prepareBoundPlan(
                            for: .deviceLocal,
                            expectedIdentity: identity,
                            isForeground: UIApplication.shared.applicationState == .active,
                            scopedGrants: agentCorePermissionBroker.scopedGrants,
                            applicationRuntime: container.applicationRuntime
                        ).schemas) ?? []
                    }()
                    let payload = try await ctx.prepareOutboundPayload(
                        for: convId,
                        maxTokens: maxTokens,
                        preserveRecentMessages: 8,
                        additionalComponents: components,
                        tools: coreTools, disclosesToCloud: !model.isLocal
                    )
                    preparedCorePayload = payload
                    var promptFragments: [AgentCorePromptFragment] = [
                        .init(
                            id: "ios:host-identity",
                            layer: .identity,
                            trust: .hostFact,
                            cacheable: true,
                            content: PromptTemplates.agentIdentity
                        )
                    ]
                    promptFragments.append(contentsOf: userInstructionFragments)
                    let composition = try AgentCorePromptComposer.compose(promptFragments)
                    preparedPromptComposition = composition
                    let coreScopedContext = payload.messages
                        .filter { message in
                            message.role == "system" && message.contextKind != .promptTemplate
                        }
                        .map(\.content)
                    let renderedSystemPrompt = ([composition.rendered] + coreScopedContext)
                        .filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                        .joined(separator: "\n\n")
                    promptToSend = try payload.providerEnvelopeJSON(
                        systemPrompt: renderedSystemPrompt,
                        userQuery: message
                    )
                    currentTokenCount = payload.metrics.totalPromptTokens
                } catch {
                    logger.log(.error, "ChatManager", "Outbound context preparation failed; request blocked", metadata: ["error": error.localizedDescription])
                    throw error
                }
            }

            logger.log(.debug, "ChatManager", ">>> Entering Core-routed chat mode", metadata: [
                "inputPreview": String(message.prefix(320)),
                "inputLength": String(message.count)
            ])

            let preparedAgentTurn = ConversationTurnInput(
                currentUserText: message,
                historySource: .prepared((preparedCorePayload?.messages ?? []).map {
                    .init(role: $0.role, content: $0.content)
                })
            )

            func recordPreparedDataSourceUsage() async {
                guard let payload = preparedCorePayload,
                      let conversationId = generationConversationId else { return }
                await effectiveContextManager?.recordPreparedDataSourceUsage(
                    payload: payload,
                    conversationId: conversationId,
                    disclosedToCloud: !model.isLocal
                )
            }

            if useAutomaticDeviceAgent {
                guard let preparedRunModel else {
                    throw NolaError.llm(.invalidInput(reason: "Run model was not prepared"))
                }
                await recordPreparedDataSourceUsage()
                return try await runDeviceAgentTurn(
                    sessionId: generationConversationId?.uuidString,
                    input: preparedAgentTurn.input,
                    history: (preparedCorePayload?.preparedContextHistory ?? []) + preparedAgentTurn.history.map { AgentCoreMessage(role: $0.role, content: $0.content) },
                    conversationId: generationConversationId,
                    preparedModel: preparedRunModel,
                    turnIdentity: turnIdentity,
                    persistedUserText: expertMentions == nil ? message : (displayMessage ?? message),
                    userContentJSON: roomExpertEntry == nil ? (try? String(
                        decoding: JSONEncoder().encode(canonicalUserMessageMeta),
                        as: UTF8.self
                    )) : nil,
                    attachments: attachments,
                    inputOrigin: inputOrigin,
                    expectedConfigurationRevision: submittedConfigurationRevision,
                    expectedParentMessageID: submittedParentMessageID,
                    contextComponents: (preparedCorePayload?.contextComponents ?? []) + (try mainExpertSelectionComponents(selectedExperts, expectedSourceEpoch: expertSelectionSourceEpoch, mentions: expertMentions)),
                    promptComposition: preparedPromptComposition,
                    queuedUserAdmission: queuedUIInput?.admission
                )
            }
            if model.isWebBackend {
            }

            await recordPreparedDataSourceUsage()

            // Use streaming API to progressively update UI (currentResponse) and expose internal reasoning via <think> blocks
            self.currentResponse = ""
            self.thinking = ""
            self.thinkingFinished = false
            self.hostToolEvents = []
            self.v2CompactionSummary = nil

            // If retrieval is enabled, mark retrievalInProgress true until the first token arrives
            if self.enableRetrieval {
                self.retrievalInProgress = true
            }

            // Load per-model parameters to decide stream display behavior
            let streamOutputEnabled = uiParams.streamOutput
            self.showThinking = thinkingEnabled

            // Build a minimal ModelInput for chat-mode streaming (providers will interpret userPrefs["message"]).
            var userPrefs: [String: String] = [
                "message": expertMentions == nil ? message : (displayMessage ?? message),
                "response_style": resolvedResponseStyle.rawValue,
            ]
            if let preparedCorePayload {
                userPrefs["prepared_core_payload"] = "true"
                userPrefs["prepared_core_payload_digest"] = preparedCorePayload.payloadDigest
                userPrefs["prepared_core_payload_json"] = promptToSend
            }
            let customSystemPrompt = uiParams.customSystemPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            if !customSystemPrompt.isEmpty,
               preparedCorePayload == nil || model.isWebBackend {
                userPrefs["custom_system_prompt"] = customSystemPrompt
            }
            if !thinkingEnabled {
                userPrefs["enable_thinking"] = "false"
            }
            if model.isWebBackend {
                // This is the committed, observed transcript parent captured
                // before optimistic staging. The local configuration revision
                // belongs to the device Store and is never a Host witness.
                userPrefs["expected_parent_message_id"] = submittedParentMessageID
                userPrefs["web_agent_max_iterations"] = "0"
                userPrefs["submission_id"] = turnIdentity.submissionID
                userPrefs["user_message_id"] = turnIdentity.userMessageID
                userPrefs["assistant_message_id"] = turnIdentity.assistantMessageID
                if let remoteQueuedUIIdentity {
                    userPrefs["queued_user_command_id"] = remoteQueuedUIIdentity.submissionID
                }
                if let convId = generationConversationId {
                    userPrefs["host_conversation_id"] = convId.uuidString
                    if let store = self.container.conversationStore,
                       let conversation = try? store.getConversation(conversationId: convId) {
                        userPrefs["execution_backend"] = conversation.executionBackend
                        userPrefs["permission_profile"] = conversation.permissionMode.rawValue
                        if let sessionID = conversation.externalExecutionSessions[conversation.executionBackend],
                           !sessionID.isEmpty {
                            userPrefs["external_session_id"] = sessionID
                        }
                    }
                }
                userPrefs["agent_mode"] = "true"
                if hybridDeviceToolsEnabled {
                    userPrefs["hybrid_device_tools_enabled"] = "true"
                    userPrefs["hybrid_device_capabilities"] = hybridDeviceCapabilities.sorted().joined(separator: ",")
                    userPrefs["hybrid_device_result_egress_enabled"] = "true"
                }
                let nativeAppHostId = preferredNativeAppHostId.trimmingCharacters(in: .whitespacesAndNewlines)
                if !nativeAppHostId.isEmpty {
                    userPrefs["native_app_host_id"] = nativeAppHostId
                }
            }

            let inputDateRange = ModelInput.DateRange(
                    start: ISO8601DateFormatter().string(from: Date().addingTimeInterval(-86400)),
                    end: ISO8601DateFormatter().string(from: Date())
            )
            func makeInput() -> ModelInput {
                return ModelInput(
                    dateRange: inputDateRange,
                    candidates: [],
                    userPrefs: userPrefs,
                    attachments: attachments, selectedExperts: selectedExperts.isEmpty ? nil : selectedExperts, expertMentions: expertMentions,
                    expertSelectionSourceEpoch: expertSelectionSourceEpoch
                )
            }
            let input = makeInput()

            logger.log(.debug, "ChatManager", ">>> Starting generateSummaryStream", metadata: [
                "messageLength": String(message.count),
                "promptLength": String(promptToSend.count),
                "model": model.name,
                "streamOutput": String(streamOutputEnabled),
                "thinkingEnabled": String(thinkingEnabled)
            ])
            var accumulated = ""
            var chunkIdx = 0
            var firstResponseLogged = false
            var webAgentThinkingOpen = false
            var emittedThinkingCharacterCount = 0
            var emittedResponseCharacterCount = 0

            logger.log(.debug, "ChatManager", ">>> Starting to iterate stream", metadata: [:])
            func upsertHostToolEvent(_ event: HostAgentToolEvent) {
                var updated = hostToolEvents
                if let index = updated.firstIndex(where: { $0.id == event.id }) {
                    updated[index] = event
                } else {
                    updated.append(event)
                }
                hostToolEvents = updated
            }

            var lastStreamProgress: Double = -1
            var sawThinkingTagInStream = false

            func consumeStreamChunk(_ chunk: String) throws {
                if myGeneration != activeGenerationId {
                    logger.log(.info, "ChatManager", "Aborting stale stream (generation superseded)", metadata: [
                        "myGen": String(myGeneration),
                        "active": String(activeGenerationId)
                    ])
                    throw CancellationError()
                }
                chunkIdx += 1
                if chunkIdx == 1 {
                    // first token arrived — retrieval (if any) completed
                    if self.retrievalInProgress {
                        self.retrievalInProgress = false
                    }
                    logger.log(.debug, "ChatManager", "Stream first chunk", metadata: [
                        "preview": String(chunk.prefix(80)),
                        "bytes": String(chunk.count)
                    ])
                }
                accumulated += chunk

                if !sawThinkingTagInStream && (chunk.contains("<think") || chunk.contains("</think") || accumulated.contains("<think")) {
                    sawThinkingTagInStream = true
                }

                if sawThinkingTagInStream {
                    let parsed = ChatThinkingParser.splitThinkingBlocks(from: accumulated)
                    if thinkingEnabled {
                        let thinkingDelta = try appendOnlyParsedDelta(
                            parsed.thinking,
                            emittedCharacterCount: &emittedThinkingCharacterCount,
                            channel: "thinking"
                        )
                        if !thinkingDelta.isEmpty {
                            thinking += thinkingDelta
                        }
                    }
                    if streamOutputEnabled {
                        let cleanedLeading = ChatTextPolicy.trimmingLeadingNewlines(from: parsed.response)
                        let responseDelta = try appendOnlyParsedDelta(
                            cleanedLeading,
                            emittedCharacterCount: &emittedResponseCharacterCount,
                            channel: "assistant"
                        )
                        if !responseDelta.isEmpty {
                            if !self.thinkingFinished { self.thinkingFinished = true }
                            currentResponse += responseDelta
                        }
                        if !firstResponseLogged, !cleanedLeading.isEmpty {
                            firstResponseLogged = true
                            logger.log(.info, "ChatManager", "First streamed response", metadata: [
                                "preview": String(cleanedLeading.prefix(20)),
                                "bytes": String(cleanedLeading.count)
                            ])
                        }
                    }
                } else if streamOutputEnabled {
                    let responseDelta: String
                    if emittedResponseCharacterCount == 0 {
                        let cleaned = ChatTextPolicy.trimmingLeadingNewlines(from: accumulated)
                        responseDelta = cleaned
                        emittedResponseCharacterCount = cleaned.count
                    } else {
                        responseDelta = chunk
                        emittedResponseCharacterCount += chunk.count
                    }
                    if !responseDelta.isEmpty {
                        if !self.thinkingFinished { self.thinkingFinished = true }
                        currentResponse += responseDelta
                        if !firstResponseLogged {
                            firstResponseLogged = true
                            logger.log(.info, "ChatManager", "First streamed response", metadata: [
                                "preview": String(responseDelta.prefix(20)),
                                "bytes": String(responseDelta.count)
                            ])
                        }
                    }
                }

                // Heuristic progress update (coalesced to avoid per-token objectWillChange churn)
                let prog = min(0.99, Double(chunkIdx) * 0.04)
                if chunkIdx == 1 || (prog - lastStreamProgress) >= 0.02 {
                    lastStreamProgress = prog
                    self.processingState = .streaming(progress: prog)
                }
            }

            if model.isWebBackend {
                guard let journalProvider else {
                    throw NolaError.llm(.invalidResponse(reason: "The selected provider does not support Agent events."))
                }
                guard let remoteStore = canonicalRemoteTurnStore, let conversationID = generationConversationId?.uuidString,
                      let intent = try remoteStore.remoteSubmissionIntent(conversationID: conversationID) else {
                    throw IOSApplicationRuntimeError.rejected("Missing prepared remote submission")
                }
                let frozenPayload: AgentCoreJSONValue
                let bound: IOSRemoteSubmissionIntent
                if let replay = roomRemoteReplayIdentity {
                    guard intent.identity == replay, let digest = intent.request_digest else {
                        throw IOSApplicationRuntimeError.rejected("Room bound request identity changed")
                    }
                    frozenPayload = try remoteStore.remoteSubmissionRequest(identity: replay, digest: digest)
                    bound = intent
                } else {
                    let sourceWitness = try remoteStore.confirmedTerminalOwner(conversationID: conversationID,
                        observedMessage: submittedConversation?.messages.last)
                    var payload = journalProvider.makeHostAgentPayload(input: input)
                    if roomRemotePreparationOnly { payload.removeValue(forKey: "expert_dispatch") }
                    do {
                        let semanticRequest = try await journalProvider.prepareHostToolPlan(
                            payload, sourceRunID: sourceWitness?.run_id,
                            sourceAssistantMessageID: sourceWitness?.assistant_message_id)
                        guard myGeneration == activeGenerationId else { throw CancellationError() }
                        frozenPayload = try JSONDecoder().decode(AgentCoreJSONValue.self,
                            from: JSONSerialization.data(withJSONObject: semanticRequest))
                        bound = try remoteStore.bindRemoteSubmissionRequest(identity: intent.identity, request: semanticRequest)
                    } catch {
                        // Nothing was dispatched to the Host yet; abandon the local prepared intent
                        // so pre-flight failures never trap the conversation in pending confirmation.
                        _ = try? remoteStore.abandonPreparedSubmission(intent.identity)
                        remoteSubmissionRetired = true
                        throw error
                    }
                }
                guard bound.phase == "bound", let digest = bound.request_digest else {
                    throw IOSApplicationRuntimeError.rejected("Remote submission is not dispatchable")
                }
                remoteSubmissionProviders[conversationID] = journalProvider
                if roomRemotePreparationOnly {
                    processingState = .idle
                    return ""
                }
                let eventStream = journalProvider.generateAgentEventStream(input: input, boundRequestDigest: digest, frozenPayload: frozenPayload)
                var sourceAdmitted = false
                var sourceDispatchError: String?
                defer {
                    if myGeneration == activeGenerationId {
                        cancelHostPermissionInteraction()
                        clearPendingV2UserQuestions()
                    }
                }
                for try await event in eventStream {
                        guard myGeneration == activeGenerationId else { throw CancellationError() }
                        switch event {
                        case .submissionReceipt(let raw):
                            let receipt = try JSONDecoder().decode(IOSSourceSubmissionReceipt.self, from: JSONEncoder().encode(raw))
                            guard receipt.identity == bound.identity, receipt.request_digest == digest else {
                                throw IOSApplicationRuntimeError.rejected("Submission receipt identity changed")
                            }
                            let accepted = try remoteStore.acceptRemoteSubmissionReceipt(receipt)
                            let alreadyAdmitted = sourceAdmitted
                            sourceAdmitted = accepted.phase == "admitted"
                            if sourceAdmitted {
                                if !alreadyAdmitted { observeRemoteAgentTasks(conversationId: conversationID) }
                                remoteSourceAdmitted = true
                                submissionCommitted?()
                                if let owner = generationConversationId {
                                    Task { @MainActor [weak self] in
                                        await self?.autoNameConversationIfNeeded(conversationId: owner)
                                    }
                                }
                                permissionOwnerProjectionRunID = nil
                                if let owner = generationConversationId { refreshPermissionOwnerProjection(conversationID: owner) }
                            }
                            if accepted.phase == "rejected" || accepted.phase == "cancelled" {
                                remoteSubmissionRetired = true
                                throw IOSApplicationRuntimeError.rejected(sourceDispatchError ?? receipt.rejection_code ?? "The original submission was cancelled before admission")
                            }
                        case .coreTurnTerminal(_, let trace):
                            if let trace {
                                agentTraceContext.adopt(trace)
                                _ = applyAgentTrace(trace)
                            }
                        case .coreTaskUpdated(let envelope):
                            guard currentConversationId == generationConversationId else { continue }
                            if webAgentTaskProjectionReducer.apply(
                                envelope,
                                expectedSessionId: envelope.sessionId,
                                expectedTurnId: envelope.turnId
                            ) == .applied {
                                agentTaskProjection = webAgentTaskProjectionReducer.projection
                            }
                        case .coreSkillRuntimeUpdated(let envelope):
                            if webAgentSkillRuntimeReducer.apply(
                                envelope,
                                expectedSessionID: envelope.sessionID,
                                expectedTurnID: envelope.turnID
                            ) == .applied {
                                applyAgentSkillRuntimeProjection(webAgentSkillRuntimeReducer.projection)
                            }
                        case .coreCapabilitiesActivated(let activation):
                            applyAgentCapabilityActivation(activation)
                        case .corePermissionProjectionUpdated, .coreMemoryRuntimeProjectionUpdated:
                            break
                        case .contextUsageUpdated(let usage):
                            guard UUID(uuidString: usage.sessionID) == generationConversationId,
                                  let journalConsumer else {
                                throw IOSApplicationRuntimeError.rejected("Context usage wakeup has no admitted owner")
                            }
                            _ = try await journalConsumer.recoverContextUsage()
                            guard myGeneration == activeGenerationId else { throw CancellationError() }
                            if let generationConversationId {
                                refreshCommittedContextUsage(conversationID: generationConversationId)
                            }
                        case .assistantJournalCommitted(let hint):
                            guard let journalConsumer else { throw IOSApplicationRuntimeError.applicationUnavailable }
                            try await journalConsumer.receiveHint(hint, terminal: false)
                            guard myGeneration == activeGenerationId else { throw CancellationError() }
                            if permissionOwnerProjectionRunID != bound.identity.submission_id, let owner = generationConversationId {
                                permissionOwnerProjectionRunID = bound.identity.submission_id
                                refreshPermissionOwnerProjection(conversationID: owner)
                            }
                            await refreshRemoteJournalPresentation(journalConsumer)
                            refreshCommittedAssistant()
                            applyCommittedJournalText()
                        case .assistantRunTerminalSealed(let hint):
                            guard let journalConsumer else { throw IOSApplicationRuntimeError.applicationUnavailable }
                            try await journalConsumer.receiveHint(hint, terminal: true)
                            guard myGeneration == activeGenerationId else { throw CancellationError() }
                            remoteObservationUnresolved = false
                            observedRemoteRun = nil
                            if let owner = generationConversationId { refreshPermissionOwnerProjection(conversationID: owner) }
                            await refreshRemoteJournalPresentation(journalConsumer, forceWindow: true)
                            refreshCommittedAssistant()
                            applyCommittedJournalText()
                        case .trace(let trace):
                            agentTraceContext.adopt(trace)
                            _ = applyAgentTrace(trace)
                        case .permissionRequest(let request, _), .delegatedPermissionRequest(let request):
                            if case .permissionRequest(_, let trace) = event {
                                agentTraceContext.adopt(trace)
                                _ = applyAgentTrace(trace)
                            }
                            guard sourceAdmitted,
                                  request.hostId == bound.identity.source_host_id,
                                  request.clientId == bound.identity.client_id,
                                  request.sessionId == bound.identity.conversation_id,
                                  request.canonicalRunID == bound.identity.submission_id,
                                  request.protocolVersion == WebAgentProvider.hostPermissionProtocolVersion,
                                  request.nonce?.isEmpty == false,
                                  let expiresAt = request.expiresAt,
                                  expiresAt >= Int64(Date().timeIntervalSince1970) else {
                                throw NolaError.llm(.invalidResponse(reason: "The host permission request did not match the paired host identity."))
                            }
                            self.retrievalInProgress = false
                            self.processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                            startHostPermissionInteraction(
                                request,
                                conversationId: generationConversationId,
                                isCurrent: { myGeneration == self.activeGenerationId },
                                send: { payload in
                                    try await journalProvider.submitHostPermissionDecision(payload)
                                },
                                onSubmitted: { [weak self] permissionDecision in
                                    guard let self else { return }
                                    if case .provideInstruction = permissionDecision { return }
                                    self.applyAgentTrace(AgentTraceAdapter.permissionResolved(
                                        requestId: request.id,
                                        toolName: request.toolName,
                                        allowed: permissionDecision.isAllowed,
                                        context: &self.agentTraceContext
                                    ))
                                }
                            )
                        case .deviceToolRequest(let request, let trace):
                            agentTraceContext.adopt(trace)
                            _ = applyAgentTrace(trace)
                            guard sourceAdmitted,
                                  request.hostId == bound.identity.source_host_id,
                                  request.clientId == bound.identity.client_id,
                                  request.sessionId == generationConversationId?.uuidString,
                                  request.protocolVersion == 1,
                                  !request.nonce.isEmpty,
                                  request.expiresAt >= Int64(Date().timeIntervalSince1970) else {
                                throw NolaError.llm(.invalidResponse(reason: "The device tool request did not match this paired host session."))
                            }
                            self.retrievalInProgress = false
                            guard let prepared = prepareHybridDeviceTool(request) else {
                                throw NolaError.llm(.invalidResponse(reason: "The paired host requested a device tool that is not enabled by the current Core plan."))
                            }
                            let displayRequest = HostAgentPermissionRequest(
                                id: request.id,
                                allowConversation: false,
                                toolName: prepared.resolvedTool.toolId,
                                argsPreview: request.argsPreview,
                                match: prepared.permission.capability.rawValue,
                                reason: NSLocalizedString(
                                    "chat.permission.hybrid.request_reason",
                                    value: "The paired host is requesting a device capability. The result will return only to this host session.",
                                    comment: "Hybrid device request reason"
                                ),
                                message: String(
                                    format: NSLocalizedString(
                                        "chat.permission.hybrid.run_format",
                                        value: "Run %@ on this device",
                                        comment: "Hybrid device request action format"
                                    ),
                                    AppleToolDisplayName.localized(prepared.resolvedTool.toolId) ?? prepared.resolvedTool.toolId
                                ),
                                nonce: request.nonce,
                                hostId: request.hostId,
                                clientId: request.clientId,
                                sessionId: request.sessionId,
                                expiresAt: request.expiresAt,
                                protocolVersion: request.protocolVersion,
                                deviceBridge: true
                            )
                            cancelHostPermissionInteraction()
                            let permissionDecision = try await hostPermissionSession.waitForDecision(
                                displayRequest,
                                conversationID: generationConversationId
                            )
                            guard myGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                            hostPermissionSession.clear(requestID: displayRequest.id)
                            let result: IOSAgentHostCallResult
                            if permissionDecision.isAllowed {
                                result = await executeHybridDeviceTool(request, prepared: prepared)
                            } else {
                                result = IOSAgentHostCallResult(
                                    callId: request.id,
                                    output: .object(["error": .string("Permission denied by user")]),
                                    isError: true
                                )
                            }
                            guard myGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                            try await journalProvider.submitDeviceToolResult(
                                deviceToolResultPayload(request: request, result: result)
                            )
                            guard myGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                            applyAgentTrace(AgentTraceAdapter.permissionResolved(
                                requestId: request.id,
                                toolName: request.toolName,
                                allowed: permissionDecision.isAllowed,
                                context: &agentTraceContext
                            ))
                        case .externalSessionStarted(let backendID, let sessionID):
                            guard let conversationID = generationConversationId,
                                  let store = self.container.conversationStore,
                                  var conversation = try store.getConversation(conversationId: conversationID),
                                  conversation.executionBackend == backendID else {
                                throw NolaError.llm(.invalidResponse(reason: "The host returned an external session for a different execution unit."))
                            }
                            conversation.externalExecutionSessions[backendID] = sessionID
                            conversation.lastActiveAt = Date()
                            try store.upsertConversation(conversation)
                        case .v2SessionStarted(let sessionId):
                            v2SessionID = sessionId.isEmpty ? conversationID : sessionId
                            self.retrievalInProgress = false
                            self.processingState = .streaming(progress: 0.05)
                            applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                        case .v2StreamReset:
                            accumulated = ""
                            webAgentThinkingOpen = false
                            if currentConversationId == generationConversationId {
                                currentResponse = ""
                                thinking = ""
                                self.thinkingFinished = false
                            }
                        case .v2TextDelta(let delta):
                            if webAgentThinkingOpen {
                                webAgentThinkingOpen = false
                            }
                            if !delta.isEmpty {
                                accumulated += delta
                                chunkIdx += 1
                                if currentConversationId == generationConversationId {
                                    self.retrievalInProgress = false
                                    self.thinkingFinished = true
                                    if streamOutputEnabled {
                                        currentResponse += delta
                                    }
                                    self.processingState = .streaming(progress: min(0.99, Double(chunkIdx) * 0.04))
                                }
                            }
                        case .v2ReasoningDelta(let delta):
                            if !delta.isEmpty {
                                if currentConversationId == generationConversationId {
                                    self.retrievalInProgress = false
                                    self.thinkingFinished = false
                                    if thinkingEnabled {
                                        thinking += delta
                                    }
                                    self.processingState = .streaming(progress: min(0.98, max(0.05, Double(chunkIdx) * 0.04)))
                                }
                            }
                        case .v2ToolStarted(let callID, let name):
                            let id = callID.isEmpty ? UUID().uuidString : callID
                            if currentConversationId == generationConversationId {
                                upsertHostToolEvent(HostAgentToolEvent(
                                    id: id,
                                    name: name,
                                    status: .running,
                                    display: name
                                ))
                                applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                                self.retrievalInProgress = false
                                self.processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                            }
                        case .v2ToolFinished(let callID, let name, let isError, let summary):
                            let id = callID.isEmpty ? UUID().uuidString : callID
                            if currentConversationId == generationConversationId {
                                upsertHostToolEvent(HostAgentToolEvent(
                                    id: id,
                                    name: name,
                                    status: isError ? .failed : .succeeded,
                                    display: summary.isEmpty ? name : summary,
                                    text: summary
                                ))
                                applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                                self.processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                            }
                        case .v2Compacted(let summary):
                            v2CompactionSummary = summary.isEmpty ? "Context compacted" : summary
                            applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                        case .v2UiSurface(let snapshot):
                            upsertV2UiSurface(snapshot)
                            applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                        case .v2PermissionRequested(let requestID, let tool, let reason, let allowSessionGrant, let preview, let target, let suggestedPrefix):
                            guard !requestID.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
                            let id = requestID
                            applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                            upsertHostToolEvent(HostAgentToolEvent(
                                id: id,
                                name: tool,
                                status: .permissionRequired,
                                display: reason.isEmpty ? tool : reason
                            ))
                            self.retrievalInProgress = false
                            self.thinkingFinished = true
                            self.processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                            let v2Request = HostAgentPermissionRequest(
                                id: id,
                                allowConversation: allowSessionGrant,
                                supportsIntervention: false,
                                toolName: tool,
                                argsPreview: preview,
                                match: target,
                                reason: reason,
                                message: reason.isEmpty ? tool : reason,
                                hostId: journalProvider.journalSourceHostID,
                                sessionId: conversationID,
                                requiresHostReview: true,
                                suggestedPrefix: suggestedPrefix
                            )
                            startHostPermissionInteraction(
                                v2Request,
                                conversationId: generationConversationId,
                                isCurrent: { myGeneration == self.activeGenerationId },
                                send: { payload in
                                    let resolution = payload["resolution"] as? [String: Any]
                                    guard resolution?["type"] as? String != "intervention" else {
                                        throw IOSApplicationRuntimeError.invalidResponse
                                    }
                                    let resolutionDecision = resolution?["decision"] as? String
                                    let decision = (payload["decision"] as? String) ?? resolutionDecision
                                    let allow = (payload["allow"] as? Bool)
                                        ?? (decision == "allow_once" || decision == "allow_conversation" || decision == "allow_always" || decision == "allow")
                                    let rememberForConversation = (payload["remember_for_conversation"] as? Bool) == true
                                    let scope = (payload["scope"] as? String)
                                        ?? (decision == "allow_always" ? "always" : ((decision == "allow_conversation" || rememberForConversation) ? "session" : "once"))
                                    try await journalProvider.v2RespondPermission(
                                        conversationID: self.v2SessionID ?? conversationID,
                                        requestID: id,
                                        allow: allow,
                                        scope: scope
                                    )
                                },
                                onSubmitted: { [weak self] permissionDecision in
                                    guard let self else { return }
                                    if case .provideInstruction = permissionDecision { return }
                                    self.applyAgentTrace(AgentTraceAdapter.permissionResolved(
                                        requestId: id,
                                        toolName: tool,
                                        allowed: permissionDecision.isAllowed,
                                        context: &self.agentTraceContext
                                    ))
                                }
                            )
                        case .v2UserQuestion(let requestID, let question, let options):
                            applyAgentTrace(AgentTraceAdapter.web(event, context: &agentTraceContext))
                            self.retrievalInProgress = false
                            self.thinkingFinished = true
                            self.enqueuePendingV2UserQuestion(V2UserQuestionPrompt(
                                requestID: requestID,
                                conversationID: self.v2SessionID ?? conversationID,
                                question: question,
                                options: options
                            ))
                            self.processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                        case .v2TurnCompleted(let sessionID, _):
                            guard sessionID == conversationID else {
                                throw IOSApplicationRuntimeError.rejected("Host completion refers to a different conversation")
                            }
                            // The admission receipt identifies this execution. Only the
                            // matching committed terminal journal can complete it.
                        case .error(let message):
                            // Keep the source failure until its durable rejection
                            // arrives; the generic receipt must not erase the
                            // configuration/parent conflict that explains it.
                            if !sourceAdmitted { sourceDispatchError = message }
                            if webAgentThinkingOpen {
                                try consumeStreamChunk("</think>\n")
                                webAgentThinkingOpen = false
                            }
                            try consumeStreamChunk(WebAgentProvider.summaryStreamErrorLine(for: message))
                            applyAgentTrace(AgentTraceAdapter.web(.error(message), context: &agentTraceContext))
                            self.processingState = .streaming(progress: min(0.98, Double(hostToolEvents.count) * 0.10))
                        }
                    }
                if !sourceAdmitted {
                    let original = try await refreshRemoteSubmission(provider: journalProvider, store: remoteStore,
                        conversationID: conversationID, cancel: false)
                    guard original?.identity == bound.identity, original?.request_digest == digest,
                          original?.phase == "admitted" else {
                        throw IOSApplicationRuntimeError.rejected("The Host has not confirmed admission of the original submission")
                    }
                    remoteSourceAdmitted = true
                    submissionCommitted?()
                }
            } else {
                throw NolaError.llm(.invalidResponse(
                    reason: "The Web Agent backend must provide the canonical Agent event stream."
                ))
            }
            
            logger.log(.debug, "ChatManager", ">>> Stream iteration completed", metadata: [
                "totalChunks": String(chunkIdx),
                "accumulatedLength": String(accumulated.count)
            ])

            let finalJournalContent: IOSJournalMessageContent?
            if model.isWebBackend {
                guard let journalConsumer, let conversationID = generationConversationId else {
                    throw IOSApplicationRuntimeError.rejected("Missing remote journal owner")
                }
                finalJournalContent = try await settledHostJournal(journalConsumer, conversationID: conversationID,
                    assistantID: turnIdentity.assistantMessageID, generation: myGeneration)
            } else {
                finalJournalContent = nil
            }
            let finalParsed = ChatThinkingParser.splitThinkingBlocks(from: accumulated)
            let journalReasoning = finalJournalContent?.reasoning ?? ""
            let finalThinking = !journalReasoning.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ? journalReasoning
                : (!finalParsed.thinking.isEmpty ? finalParsed.thinking : self.thinking)
            var finalClean = finalJournalContent?.text ?? finalParsed.response
            // Remove leading blank lines to avoid empty first line in UI while preserving intentional internal spacing
            finalClean = ChatTextPolicy.trimmingLeadingNewlines(from: finalClean)

            // If a newer generation started while the loop was wrapping up,
            // do NOT publish or persist — let the newer call own UI state.
            if myGeneration != activeGenerationId {
                logger.log(.info, "ChatManager", "Stream completed but superseded; skipping publish/persist", metadata: [
                    "myGen": String(myGeneration),
                    "active": String(activeGenerationId)
                ])
                return finalClean
            }

            // Ensure retrieval flag cleared
            self.retrievalInProgress = false

            // Publish final result and preserve any thinking content collected
            if currentConversationId == generationConversationId { self.currentResponse = finalClean }
            logger.log(.info, "ChatManager", "Final response preview", metadata: [
                "preview": String(finalClean.prefix(40)),
                "bytes": String(finalClean.count)
            ])
            if currentConversationId == generationConversationId {
                self.thinking = thinkingEnabled ? finalThinking : ""
                self.thinkingFinished = thinkingEnabled && !self.thinking.isEmpty
            }


            if let convId = generationConversationId {
                recordPersonalIntelligenceTurn(
                    conversationId: convId,
                    response: finalClean,
                    model: model.name,
                    route: model.isLocal ? "local" : "cloud"
                )
                var meta = latestResponseMeta
                meta["model"] = model.name
                if let encodedToolEvents = HostAgentToolEvent.encodeForConversationMeta(hostToolEvents) {
                    meta[HostAgentToolEvent.conversationMetaKey] = encodedToolEvents
                }
                if let encodedSources = ChatSourceReference.encodeForConversationMeta(sourceReferences) {
                    meta[ChatSourceReference.conversationMetaKey] = encodedSources
                }
                if let encodedTasks = AgentCoreTaskProjectionMeta.encode(
                        agentTaskProjection,
                        assistantMessageId: turnIdentity.visibleAssistantMessageID
                   ) {
                    meta[AgentCoreTaskProjectionMeta.conversationMetaKey] = encodedTasks
                }
                meta = AgentCoreSkillProjectionMetadata.encode(agentSkillRuntimeProjection, into: meta)
                meta.merge(
                    ChatAgentTraceMeta.values(
                        thinking: thinkingEnabled ? finalThinking : "",
                        phase: agentTraceProjection.phase
                    ),
                    uniquingKeysWith: { _, latest in latest }
                )
                if !hostToolEvents.isEmpty {
                    responseBasis.insert("tools")
                }
                if !responseBasis.isEmpty {
                    meta["nola.answerBasis"] = responseBasis.sorted().joined(separator: ",")
                }
                meta["nola.canonicalMessageID"] = turnIdentity.assistantMessageID
                latestResponseMeta = meta

                // Attempt to auto-name conversation if needed (non-blocking)
                Task.detached { [weak self] in
                    guard let self = self else { return }
                    await self.autoNameConversationIfNeeded(conversationId: convId)
                }
            }

            self.processingState = journalConsumer?.terminalResult?.value.blockedFeedback.map(ChatProcessingState.error) ?? .completed
            self.logger.log(.info, "ChatManager", "Message processing sealed", metadata: [
                "responseLength": String(finalClean.count)
            ])

            return finalClean
        } catch {
            if !remoteSubmissionRetired, myGeneration == activeGenerationId, let journalConsumer, !Task.isCancelled {
                if let provider = journalProvider, let remoteStore = canonicalRemoteTurnStore,
                   let conversationID = generationConversationId?.uuidString {
                    if let refreshed = try? await refreshRemoteSubmission(provider: provider, store: remoteStore,
                        conversationID: conversationID, cancel: false) {
                        if refreshed.phase == "admitted" {
                            remoteSourceAdmitted = true
                        }
                        remoteSubmissionRetired = refreshed.phase == "cancelled" || refreshed.phase == "rejected"
                    }
                }
                // A lost terminal notification is recovered by reading its
                // authenticated seal; an unavailable seal leaves the Run active.
                if !remoteSubmissionRetired, let owner = generationConversationId,
                   let content = try? await settledHostJournal(journalConsumer, conversationID: owner,
                       assistantID: turnIdentity.assistantMessageID, generation: myGeneration) {
                    retrievalInProgress = false
                    processingState = journalConsumer.terminalResult?.value.blockedFeedback.map(ChatProcessingState.error) ?? .completed
                    return content.text
                }
            }
            // Ensure retrieval flag, running tool events, and pending interactions are cleared on error
            self.retrievalInProgress = false
            if myGeneration == activeGenerationId {
                self.finalizeRunningHostToolEventsAsFailed()
                self.cancelHostPermissionInteraction()
                self.clearPendingV2UserQuestions()
            }
            // CancellationError from generation supersession is silent — newer
            // call owns processingState.
            if error is CancellationError && myGeneration != activeGenerationId {
                throw error
            }
            // Connection/provider failures are surfaced via the error recovery banner.
            // Never trap the composer in a permanent unresolved/streaming lockout.
            if remoteSubmissionRetired {
                remoteObservationUnresolved = false
                remoteSubmissionPending = false
                processingState = .completed
            } else if error is CancellationError {
                remoteObservationUnresolved = false
                self.processingState = .completed
            } else {
                remoteObservationUnresolved = false
                self.processingState = .error(error.localizedDescription)
            }

            // Enhanced error logging with type information
            var errorMeta: [String: String] = ["error": error.localizedDescription]
            if let nolaErr = error as? NolaError {
                errorMeta["errorType"] = "NolaError"
                errorMeta["errorDetail"] = "\(nolaErr)"
            } else if let urlErr = error as? URLError {
                errorMeta["errorType"] = "URLError"
                errorMeta["errorCode"] = "\(urlErr.code.rawValue)"
            } else {
                errorMeta["errorType"] = String(describing: type(of: error))
            }
            self.logger.log(.error, "ChatManager", ">>> Message processing failed",
                           metadata: errorMeta)
            throw error
        }
    }

    func settledHostJournal(_ consumer: IOSAssistantJournalConsumer, conversationID: UUID,
                                    assistantID: String, generation: UInt64) async throws -> IOSJournalMessageContent {
        if consumer.terminalResult == nil {
            guard try await consumer.recoverTerminal() else {
                throw IOSApplicationRuntimeError.rejected("Host stream ended without a durable terminal seal; Run remains recoverable")
            }
        }
        try Task.checkCancellation()
        guard generation == activeGenerationId else { throw CancellationError() }
        await refreshRemoteJournalPresentation(consumer, forceWindow: true)
        let owner = IOSCommittedAssistantOwner(conversationID: conversationID.uuidString,
            assistantMessageID: assistantID, generation: generation)
        guard let snapshot = try IOSCommittedAssistantProjection.load(from: container.applicationRuntime, owner: owner),
              let cursor = snapshot.journalCursor else {
            throw IOSApplicationRuntimeError.rejected("Completed Run is missing its committed assistant journal")
        }
        let content = try await committedJournalReader.read(at: cursor)
        try Task.checkCancellation()
        guard generation == activeGenerationId else { throw CancellationError() }
        remoteObservationUnresolved = false
        observedRemoteRun = nil
        refreshPermissionOwnerProjection(conversationID: conversationID)
        refreshCommittedContextUsage(conversationID: conversationID)
        refreshCommittedAssistant()
        presentJournalContent(content, generation: generation)
        return content
    }

    func appendOnlyParsedDelta(
        _ parsed: String,
        emittedCharacterCount: inout Int,
        channel: String
    ) throws -> String {
        guard parsed.count >= emittedCharacterCount else {
            throw NolaError.llm(.invalidResponse(
                reason: "The provider rewrote the already emitted \(channel) stream."
            ))
        }
        let start = parsed.index(parsed.startIndex, offsetBy: emittedCharacterCount)
        emittedCharacterCount = parsed.count
        return String(parsed[start...])
    }

    func mainExpertSelectionComponents(_ selected: [AppleMainExpertSelectionEntry], expectedSourceEpoch: String? = nil, mentions: AppleExpertMentions? = nil) throws -> [AgentCoreContextComponent] {
        guard !selected.isEmpty else { return [] }
        let selection = AppleMainExpertSelectionContext(selectedExperts: selected, expectedSourceStoreEpoch: expectedSourceEpoch, expertMentions: mentions)
        try selection.validate()
        return [.init(kind: .mainExpertSelection, id: "nola.main-expert-selection",
            content: try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONEncoder().encode(selection)), source: nil)]
    }

    /// Execute a standard interactive turn directly through Rust Core's unified `AgentEngine`
    /// (`nola_core_agent_turn_*`), eliminating Swift-side HTTP/SSE/tool-loop duplication.
    func runCoreAgentTurn(
        sessionId: String?,
        input: String,
        conversationId: UUID?,
        preparedModel: IOSPreparedRunModel,
        turnIdentity: IOSCanonicalAgentTurnIdentity?,
        userContentJSON: String?,
        attachments: [ModelInput.Attachment],
        contextComponents: [AgentCoreContextComponent],
        promptComposition: AgentCorePromptComposition?,
        owningGeneration: UInt64
    ) async throws -> String {
        let applicationStore = container.applicationRuntime
        let canonicalIdentity = turnIdentity ?? IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
        let canonicalConversationID = conversationId?.uuidString ?? sessionId ?? UUID().uuidString
        let enabledSkills = enabledLocalSkillSnapshots()
        await agentCoreHostExecutor.acquireAgentSession(sessionId: canonicalConversationID)
        await agentCoreHostExecutor.installSkillSnapshot(enabledSkills, sessionId: canonicalConversationID)
        defer {
            Task { await agentCoreHostExecutor.releaseAgentSession(sessionId: canonicalConversationID) }
        }

        let permissionMode = conversationId.flatMap {
            try? container.conversationStore?.getConversation(conversationId: $0)?.permissionMode
        } ?? .workspaceAuto
        let profileWire = permissionMode.rawValue

        let systemPrompt = promptComposition?.rendered ?? PromptTemplates.agentIdentity
        let mediaPayloads = IOSCoreAgentTurnRunner.buildMediaPayloads(
            attachments: attachments,
            userContentJSON: userContentJSON
        )
        let systemBlocks = IOSCoreAgentTurnRunner.buildSystemBlocks(from: contextComponents)
        let route = IOSCoreAgentTurnRunner.buildRoutePayload(
            preparedModel: preparedModel,
            enableThinking: self.showThinking
        )
        let deviceTools = IOSCoreAgentTurnRunner.buildDeviceToolSchemas()

        self.currentResponse = ""
        self.thinking = ""
        self.thinkingFinished = false
        self.hostToolEvents = []
        self.processingState = .streaming(progress: 0.05)
        self.observeCommittedAssistant(
            conversationID: canonicalConversationID,
            assistantMessageID: canonicalIdentity.assistantMessageID,
            generation: owningGeneration
        )

        var pendingTextDelta = ""
        var pendingReasoningDelta = ""
        var lastCoalescedProgress: Double = 0.05
        var streamFlushTask: Task<Void, Never>?

        @MainActor
        func flushPendingStreamDeltas() {
            streamFlushTask?.cancel()
            streamFlushTask = nil
            guard self.activeGenerationId == owningGeneration else {
                pendingTextDelta.removeAll(keepingCapacity: false)
                pendingReasoningDelta.removeAll(keepingCapacity: false)
                return
            }
            if !pendingReasoningDelta.isEmpty {
                if self.retrievalInProgress { self.retrievalInProgress = false }
                self.thinking += pendingReasoningDelta
                pendingReasoningDelta.removeAll(keepingCapacity: true)
                if self.thinkingFinished { self.thinkingFinished = false }
            }
            if !pendingTextDelta.isEmpty {
                if !self.thinking.isEmpty && !self.thinkingFinished {
                    self.thinkingFinished = true
                }
                if self.retrievalInProgress { self.retrievalInProgress = false }
                self.currentResponse += pendingTextDelta
                pendingTextDelta.removeAll(keepingCapacity: true)
                let nextProg = min(0.98, Double(self.currentResponse.count) / 4_000.0)
                if nextProg - lastCoalescedProgress >= 0.02 {
                    lastCoalescedProgress = nextProg
                    self.processingState = .streaming(progress: nextProg)
                }
            }
        }

        @MainActor
        func scheduleStreamFlush() {
            guard streamFlushTask == nil else { return }
            streamFlushTask = Task { @MainActor in
                try? await Task.sleep(for: .milliseconds(24))
                guard !Task.isCancelled else { return }
                flushPendingStreamDeltas()
            }
        }

        defer {
            streamFlushTask?.cancel()
            streamFlushTask = nil
            self.activeCoreAgentTurnTask = nil
            self.activeCoreAgentTurnPump = nil
            self.cancelCoreAgentInteractions()
        }

        let localClient: LLMClient? = {
            if case .native = preparedModel.executionSource { return preparedModel.client }
            return nil
        }()

        let callbacks = IOSCoreAgentTurnCallbacks(
            onUserMessageCommitted: { [weak self] in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                self.submissionCommitted?()
                self.refreshCommittedAssistant()
            },
            onTextDelta: { [weak self] delta in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                pendingTextDelta += delta
                scheduleStreamFlush()
            },
            onReasoningDelta: { [weak self] delta in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                pendingReasoningDelta += delta
                scheduleStreamFlush()
            },
            onStreamReset: { [weak self] in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                streamFlushTask?.cancel()
                streamFlushTask = nil
                pendingTextDelta.removeAll(keepingCapacity: false)
                pendingReasoningDelta.removeAll(keepingCapacity: false)
                if !self.currentResponse.isEmpty { self.currentResponse = "" }
                if !self.thinking.isEmpty { self.thinking = "" }
                if self.thinkingFinished { self.thinkingFinished = false }
            },
            onToolStarted: { [weak self] callId, name, argsPreview in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                flushPendingStreamDeltas()
                if !self.thinking.isEmpty && !self.thinkingFinished {
                    self.thinkingFinished = true
                }
                let event = HostAgentToolEvent(
                    id: callId,
                    name: name,
                    argsPreview: argsPreview,
                    status: .running,
                    display: name
                )
                if let idx = self.hostToolEvents.firstIndex(where: { $0.id == callId }) {
                    self.hostToolEvents[idx] = event
                } else {
                    self.hostToolEvents.append(event)
                }
                let nextProg = min(0.95, Double(self.hostToolEvents.count) * 0.12)
                if nextProg - lastCoalescedProgress >= 0.02 {
                    lastCoalescedProgress = nextProg
                    self.processingState = .streaming(progress: nextProg)
                }
            },
            onToolFinished: { [weak self] callId, name, isError, summary in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                flushPendingStreamDeltas()
                let status: HostAgentToolEvent.Status = isError ? .failed : .succeeded
                if let idx = self.hostToolEvents.firstIndex(where: { $0.id == callId }) {
                    let prev = self.hostToolEvents[idx]
                    self.hostToolEvents[idx] = HostAgentToolEvent(
                        id: prev.id,
                        name: prev.name,
                        argsPreview: prev.argsPreview,
                        status: status,
                        display: prev.display,
                        text: summary
                    )
                } else {
                    self.hostToolEvents.append(HostAgentToolEvent(
                        id: callId,
                        name: name,
                        status: status,
                        display: name,
                        text: summary
                    ))
                }
            },
            onJournalCommitted: { [weak self] in
                guard let self, self.activeGenerationId == owningGeneration else { return }
                flushPendingStreamDeltas()
                self.refreshCommittedAssistant()
            },
            onApprovalRequest: { [weak self] request, expiresAtMs in
                guard let self, self.activeGenerationId == owningGeneration else { return .deny }
                flushPendingStreamDeltas()
                let expiry = Task { @MainActor [weak self] in
                    let remaining = expiresAtMs - Int64(Date().timeIntervalSince1970 * 1000)
                    do { try await Task.sleep(for: .milliseconds(min(300_000, max(0, remaining)))) }
                    catch { return }
                    if let cont = self?.coreAgentApprovalContinuations.removeValue(forKey: request.presentationID) {
                        self?.removeLocalAgentPermission(requestId: request.presentationID)
                        cont.resume(returning: .deny)
                    }
                }
                defer { expiry.cancel() }
                return await withTaskCancellationHandler {
                    await withCheckedContinuation { continuation in
                        if Task.isCancelled || self.activeGenerationId != owningGeneration {
                            continuation.resume(returning: .deny)
                            return
                        }
                        self.coreAgentApprovalContinuations[request.presentationID] = continuation
                        self.enqueueLocalAgentPermission(request)
                    }
                } onCancel: {
                    Task { @MainActor [weak self] in
                        guard let self else { return }
                        if let cont = self.coreAgentApprovalContinuations.removeValue(forKey: request.presentationID) {
                            self.removeLocalAgentPermission(requestId: request.presentationID)
                            cont.resume(returning: .deny)
                        }
                    }
                }
            },
            onUserQuestion: { [weak self] reqId, question, options in
                guard let self, self.activeGenerationId == owningGeneration else { return nil }
                flushPendingStreamDeltas()
                let prompt = V2UserQuestionPrompt(
                    requestID: reqId,
                    conversationID: canonicalConversationID,
                    question: question,
                    options: options
                )
                return await withTaskCancellationHandler {
                    await withCheckedContinuation { continuation in
                        if Task.isCancelled || self.activeGenerationId != owningGeneration {
                            continuation.resume(returning: nil)
                            return
                        }
                        self.coreAgentUserQuestionContinuations[reqId] = continuation
                        self.enqueuePendingV2UserQuestion(prompt)
                    }
                } onCancel: {
                    Task { @MainActor [weak self] in
                        guard let self else { return }
                        if let cont = self.coreAgentUserQuestionContinuations.removeValue(forKey: reqId) {
                            self.removePendingV2UserQuestion(requestID: reqId)
                            cont.resume(returning: nil)
                        }
                    }
                }
            }
        )

        let turnTask = Task {
            try await IOSCoreAgentTurnRunner.run(
                runtime: applicationStore,
                conversationID: canonicalConversationID,
                runID: canonicalIdentity.submissionID,
                userMessageID: canonicalIdentity.userMessageID,
                assistantMessageID: canonicalIdentity.assistantMessageID,
                prompt: input,
                userContentJSON: userContentJSON,
                systemPrompt: systemPrompt,
                media: mediaPayloads,
                systemBlocks: systemBlocks,
                route: route,
                deviceTools: deviceTools,
                healthTool: IOSHealthTool(container: container),
                dataTools: IOSDataSourceTools(fetcher: container.urlFetcher, disclosesToCloud: !preparedModel.displayModel.isLocal),
                permissionProfile: profileWire,
                localModelClient: localClient,
                hostExecutor: agentCoreHostExecutor,
                onPumpCreated: { [weak self] pump in
                    guard let self else {
                        pump.cancel()
                        return
                    }
                    if self.activeGenerationId != owningGeneration || Task.isCancelled {
                        pump.cancel()
                        return
                    }
                    self.activeCoreAgentTurnPump = pump
                },
                callbacks: callbacks
            )
        }
        self.activeCoreAgentTurnTask = turnTask

        let result = try await withTaskCancellationHandler {
            try await turnTask.value
        } onCancel: {
            turnTask.cancel()
        }
        flushPendingStreamDeltas()

        guard owningGeneration == activeGenerationId, !Task.isCancelled else {
            throw CancellationError()
        }

        let finalText = result.finalText.trimmingCharacters(in: .whitespacesAndNewlines)
        if currentConversationId == conversationId {
            if !finalText.isEmpty {
                currentResponse = finalText
            }
            thinkingFinished = !thinking.isEmpty
        }
        processingState = .completed
        refreshCommittedAssistant()
        try? await refreshTerminalJournalWindow(
            conversationID: canonicalConversationID,
            generation: owningGeneration
        )
        if let conversationId {
            refreshPermissionOwnerProjection(conversationID: conversationId)
            Task { @MainActor [weak self] in
                await self?.autoNameConversationIfNeeded(conversationId: conversationId)
            }
        }
        return finalText.isEmpty ? currentResponse : finalText
    }

    func runDeviceAgentTurn(
        sessionId: String?,
        input: String,
        history: [AgentCoreMessage],
        conversationId: UUID?,
        preparedModel: IOSPreparedRunModel,
        turnIdentity: IOSCanonicalAgentTurnIdentity?,
        persistedUserText: String,
        userContentJSON: String?,
        attachments: [ModelInput.Attachment] = [],
        inputOrigin: AgentCoreInputOrigin,
        expectedConfigurationRevision: Int64? = nil,
        expectedParentMessageID: String? = nil,
        contextComponents: [AgentCoreContextComponent] = [],
        promptComposition: AgentCorePromptComposition? = nil,
        automationLease: IOSAutomationExecutionLease? = nil,
        automationSpec: IOSAutomationExecutionSpec? = nil,
        recovering: IOSExactRunInvocation? = nil,
        queuedUserAdmission: IOSQueuedUserAdmission? = nil,
        freshResendTarget: String? = nil
    ) async throws -> String {
        let owningGeneration = activeGenerationId
        // Unified Rust Core AgentEngine turn path (single source of truth for all cloud & local models).
        if AppleCoreAgentTurnPump.isAvailable,
           recovering == nil,
           automationLease == nil,
           automationSpec == nil,
           freshResendTarget == nil {
            return try await runCoreAgentTurn(
                sessionId: sessionId,
                input: input,
                conversationId: conversationId,
                preparedModel: preparedModel,
                turnIdentity: turnIdentity,
                userContentJSON: userContentJSON,
                attachments: attachments,
                contextComponents: contextComponents,
                promptComposition: promptComposition,
                owningGeneration: owningGeneration
            )
        }
        let automationAdmissionSource = if automationLease != nil, let conversationId {
            try container.applicationRuntime.loadConversation(id: conversationId.uuidString)
        } else { nil as IOSCanonicalConversation? }
        let mode = AgentCoreExecutionMode.deviceLocal
        let session = sessionId ?? conversationId?.uuidString ?? UUID().uuidString
        await agentCoreHostExecutor.acquireAgentSession(sessionId: session)
        defer {
            Task { await agentCoreHostExecutor.releaseAgentSession(sessionId: session) }
        }
        let enabledSkills = enabledLocalSkillSnapshots()
        await agentCoreHostExecutor.installSkillSnapshot(enabledSkills, sessionId: session)
        let identity = AgentCoreExpectedIdentity(
            hostId: "ios-local",
            clientId: Bundle.main.bundleIdentifier ?? "nola-ios",
            sessionId: session
        )
        let toolPlan = try AgentCoreToolCatalog.prepareBoundPlan(
            for: mode,
            expectedIdentity: identity,
            isForeground: UIApplication.shared.applicationState == .active,
            scopedGrants: freshResendTarget == nil ? agentCorePermissionBroker.scopedGrants : [], applicationRuntime: container.applicationRuntime,
            includeExpertTasks: try IOSExpertTaskTargetFactory.isMainContext(runtime: container.applicationRuntime,
                conversationID: conversationId?.uuidString ?? session)
        )
        let applicationStore = container.applicationRuntime
        let canonicalIdentity = turnIdentity
            ?? IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
        let canonicalConversationID = recovering?.conversationID ?? conversationId?.uuidString ?? session
        let conversationTitle = conversationId.flatMap {
            try? container.conversationStore?.getConversation(conversationId: $0)?.title
        } ?? ""
        let canonicalApplication = IOSCanonicalAgentApplication(
            store: applicationStore,
            descriptor: IOSCanonicalAgentRunDescriptor(
                conversationID: canonicalConversationID,
                conversationTitle: conversationTitle,
                identity: canonicalIdentity,
                userText: persistedUserText,
                userContentJSON: userContentJSON,
                contextCheckpointID: nil,
                automationLease: automationLease,
                automationSpec: automationSpec,
                boundRunID: recovering?.runID,
                expectedConfigurationRevision: expectedConfigurationRevision ?? automationAdmissionSource?.configurationRevision,
                expectedParentMessageID: expectedConfigurationRevision != nil
                    ? expectedParentMessageID : automationAdmissionSource?.messages.last?.id,
                queuedUserAdmission: queuedUserAdmission
            ), submissionCommitted: { [weak self, submissionCommitted] in
                submissionCommitted?()
                if let conversationId {
                    Task { @MainActor in await self?.autoNameConversationIfNeeded(conversationId: conversationId) }
                }
            }
        )
        let preparedInvocation = try preparedModel.prepareHostInvocation()
        let recoveryPreparation: (@Sendable (IOSExactRunInvocation) async throws -> Void)?
        if let frozen = recovering {
            recoveryPreparation = { current in
                guard current.hasSameFrozenInvocation(as: frozen) else { throw DeviceAgentCoordinatorError.invalidTransition }
                try await MainActor.run {
                    let revalidated = try IOSPreparedRunModel.recover(current, using: applicationStore).prepareHostInvocation()
                    guard revalidated.route == preparedInvocation.route,
                          revalidated.generation == preparedInvocation.generation,
                          revalidated.outputAdmission == preparedInvocation.outputAdmission else {
                        throw DeviceAgentCoordinatorError.invalidTransition
                    }
                }
            }
        } else { recoveryPreparation = nil }
        let turnModelClient: TextAgentModelClient
        if let profile = preparedModel.frozenModelCapability {
            turnModelClient = try TextAgentModelClient(client: preparedModel.client, frozenModelCapability:profile)
        } else { turnModelClient = TextAgentModelClient(client: preparedModel.client) }
        let coordinator = DeviceAgentCoordinator(
            modelClient: turnModelClient,
            childPermissionEvents: { [weak self] event in await self?.applyChildPermissionEvent(event) },
                childTaskStateChanged: { [weak self] in await self?.container.chatManager.recoverEmbeddedChildTasks() },
            delegationSettings: try preparedModel.mobileDelegationSettings(
                projectRoot: applicationStore.databaseURL.deletingLastPathComponent().path,
                conversationID: canonicalConversationID, using: applicationStore),
            hostExecutor: agentCoreHostExecutor,
            toolPlan: toolPlan,
            modelSupportsToolCalls: preparedModel.supportsToolCalls,
            canonicalApplication: canonicalApplication,
            preparedHostInvocation: preparedInvocation,
            recoveryPreparation: recoveryPreparation,
            hostDependencyIdentity: IOSPreparedHostInvocation.skillIdentity(enabledSkills),
            freshResendTarget: freshResendTarget,
            expertTargetConfiguration: { [weak self] material in
                guard let self else { throw IOSApplicationRuntimeError.applicationUnavailable }
                return try await self.expertTaskTargetConfiguration(material)
            }
        )
        deviceAgentCoordinator = coordinator
        defer {
            if deviceAgentCoordinator === coordinator {
                deviceAgentCoordinator = nil
                localAgentPermissionQueue.removeAll { $0.childOwner == nil }
                localAgentPermissionRequest = localAgentPermissionQueue.first
                if localAgentScopedResourceRequest?.childOwner == nil { localAgentScopedResourceRequest = nil }
                let retained = Set(localAgentPermissionQueue.map(\.presentationID))
                localAgentPermissionDecisions = localAgentPermissionDecisions.filter { retained.contains($0.key) }
            }
        }

        let composition = try promptComposition ?? AgentCorePromptComposer.compose([
            .init(
                id: "ios:host-identity",
                layer: .identity,
                trust: .hostFact,
                cacheable: true,
                content: PromptTemplates.agentIdentity
            )
        ])
        // The budgeted, origin-tagged history is the model input. The
        // submission retains typed component metadata for admission and replay.
        let effectiveHistory = freshResendTarget == nil
            ? [AgentCoreMessage(role: "system", content: composition.rendered)] + history
            : []
        let effectiveComponents: [AgentCoreContextComponent]
        if freshResendTarget != nil {
            // New Host guidance is rebuilt for this target. It is typed input,
            // never old history, resident memory, resources, or an old grant.
            effectiveComponents = [AgentCoreContextComponent(kind: .system,
                id: "ios:fresh-host-guidance", content: .string(composition.rendered),
                source: .init(platform: .ios, title: "Nola", mimeType: "text/plain"))]
                + enabledSkills.map { skill in
                    AgentCoreContextComponent(kind: .skill, id: "skill:\(skill.id)",
                        content: .string(skill.instructions),
                        source: .init(platform: .ios, title: skill.name, mimeType: "text/plain"))
                } + contextComponents
        } else { effectiveComponents = contextComponents }
        let permissionMode = conversationId.flatMap {
            try? container.conversationStore?.getConversation(conversationId: $0)?.permissionMode
        } ?? .workspaceAuto

        let runtimeConfig = AgentCoreRuntimeConfig(
                platform: .ios,
                executionMode: mode,
                model: preparedModel.modelName,
                stablePromptDigest: composition.stablePrefixSha256,
                promptFragmentIds: composition.fragmentIds,
                stablePromptFragmentDigests: composition.stableFragmentSha256,
                maxIterations: 0,
                contextWindowTokens: preparedModel.parameters.maxContextLength,
                reservedOutputTokens: preparedModel.parameters.maxOutputTokens,
                grantedCapabilities: [],
                permissionProfile: permissionMode
            )
        let stream: AsyncThrowingStream<DeviceAgentCoordinatorEvent, Error>
        if recovering != nil {
            stream = await coordinator.recoverExactRun(sessionId: session, config: runtimeConfig, inputOrigin: inputOrigin)
        } else {
            stream = await coordinator.start(sessionId: session, input: input, history: effectiveHistory,
                inputOrigin: inputOrigin, contextComponents: effectiveComponents,
                turnIdentity: canonicalIdentity, config: runtimeConfig)
        }
        var journalScope = IOSLocalJournalPublicationScope(conversationID: canonicalConversationID,
            runID: recovering?.runID ?? canonicalIdentity.submissionID)
        var authoritativeFinalContent = ""
        var receivedCommittedCompletion = false
        var canonicalBlockedFeedback: String?
        for try await event in stream {
            guard owningGeneration == activeGenerationId else { throw CancellationError() }
            switch event {
            case .snapshot(let snapshot):
                agentCoreSnapshot = snapshot
                refreshInitialLocalAssistantMetadata(snapshot, runID: journalScope.runID)
                if permissionOwnerProjectionRunID != snapshot.turnId, let owner = currentConversationId {
                    permissionOwnerProjectionRunID = snapshot.turnId
                    refreshPermissionOwnerProjection(conversationID: owner)
                }
            case .assistantJournalCommitted(let cursor):
                let content = try await consumeLocalJournalPublication(cursor, scope: &journalScope,
                    generation: owningGeneration)
                guard owningGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
                if let content, content.cursor.identity.assistant_message_id == canonicalIdentity.assistantMessageID {
                    authoritativeFinalContent = content.text
                }
                processingState = .streaming(
                    progress: min(0.98, Double(currentResponse.count) / 4_000.0)
                )
            case .coreTurnTerminal:
                refreshCommittedAssistant()
                try await refreshTerminalJournalWindow(conversationID: canonicalConversationID, generation: owningGeneration)
                if let owner = currentConversationId { refreshPermissionOwnerProjection(conversationID: owner) }
            case .taskProjectionUpdated(let projection):
                if currentConversationId == conversationId,
                   taskProjectionHasSameOwners(projection, previous: agentTaskProjection),
                   projection.revision >= agentTaskProjection.revision {
                    agentTaskProjection = projection
                }
            case .skillRuntimeProjectionUpdated(let projection):
                applyAgentSkillRuntimeProjection(projection)
            case .capabilitiesActivated(let activation):
                applyAgentCapabilityActivation(activation)
            case .trace(let trace):
                agentTraceContext.adopt(trace)
                let result = applyAgentTrace(trace)
                guard result == .applied else { continue }
                switch trace.kind {
                case .toolStarted, .toolProgress, .toolPermissionRequested,
                     .toolPermissionResolved, .toolCompleted:
                    processingState = .streaming(
                        progress: min(0.98, Double(hostToolEvents.count) * 0.10)
                    )
                default:
                    break
                }
            case .permissionRequested(let request):
                enqueueLocalAgentPermission(request)
            case .permissionResolved(let requestId, _, _):
                removeLocalAgentPermission(requestId: requestId)
            case .completed(let result):
                receivedCommittedCompletion = true
                canonicalBlockedFeedback = result.value.blockedFeedback
                queuedSuccessorReady = automationLease == nil && automationSpec == nil
                    && (result.value.kind == .answered || result.value.kind == .actionCompleted)
            }
        }
        guard owningGeneration == activeGenerationId, !Task.isCancelled else { throw CancellationError() }
        guard receivedCommittedCompletion else { throw DeviceAgentCoordinatorError.missingTransition }
        authoritativeFinalContent = authoritativeFinalContent.trimmingCharacters(in: .whitespacesAndNewlines)
        if currentConversationId == conversationId {
            currentResponse = authoritativeFinalContent
            thinkingFinished = !thinking.isEmpty
        }
        processingState = canonicalBlockedFeedback.map(ChatProcessingState.error) ?? .completed
        wakeLocalGoal()
        if let conversationId {
            refreshPermissionOwnerProjection(conversationID: conversationId)
            Task { @MainActor [weak self] in
                await self?.autoNameConversationIfNeeded(conversationId: conversationId)
            }
        }
        refreshCommittedAssistant()
        let memoryWorker = IOSCanonicalMemoryWorkerService(store: applicationStore)
        do {
            if try !IOSConversationAccess.policy(canonicalConversationID, runtime: applicationStore).blockedContextKinds.contains(AgentCoreContextComponentKind.memory.rawValue),
               try memoryWorker.hasClaimableJobs(conversationID: canonicalConversationID) {
                container.scheduler.scheduleMemoryWorkerWake()
            }
        } catch {
            logger.log(.warn, "ChatManager", "Unable to inspect deferred Memory Worker queue", metadata: [
                "conversationId": canonicalConversationID,
                "error": error.localizedDescription,
            ])
        }
        return authoritativeFinalContent
    }


    func mergedUserMessageMeta(displayMessage: String?, extra: [String: String]?) -> [String: String]? {
        var meta = extra ?? [:]
        if let displayMessage,
           !displayMessage.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
           displayMessage != "" {
            meta["displayText"] = displayMessage
        }
        return meta.isEmpty ? nil : meta
    }

    func persistAssistantMessageIfNeeded(_ text: String, modelName: String, conversationId: UUID? = nil, messageID: UUID? = nil) {
        guard let convId = conversationId ?? currentConversationId else { return }
        var meta = ["model": modelName]
        if let encodedSources = ChatSourceReference.encodeForConversationMeta(sourceReferences) {
            meta[ChatSourceReference.conversationMetaKey] = encodedSources
        }
        if let messageID,
           let encodedTasks = AgentCoreTaskProjectionMeta.encode(
                agentTaskProjection,
                assistantMessageId: messageID
           ) {
            meta[AgentCoreTaskProjectionMeta.conversationMetaKey] = encodedTasks
        }
        meta = AgentCoreSkillProjectionMetadata.encode(agentSkillRuntimeProjection, into: meta)
        let assistantMsg = ConversationMessage(
            id: messageID ?? UUID(),
            conversationId: convId,
            role: .assistant,
            text: text,
            createdAt: Date(),
            meta: meta
        )
        do {
            try appendMessageToConversation(conversationId: convId, message: assistantMsg)
        } catch {
            logger.log(.error, "ChatManager", "Failed to append assistant task acknowledgement", metadata: [
                "error": error.localizedDescription
            ])
        }

        Task.detached { [weak self] in
            guard let self = self else { return }
            await self.autoNameConversationIfNeeded(conversationId: convId)
        }
    }

    func recordPersonalIntelligenceTurn(
        conversationId: UUID,
        response: String,
        model: String,
        route: String
    ) {
        let eventID = UUID().uuidString
        let summary = String(response.trimmingCharacters(in: .whitespacesAndNewlines).prefix(280))
        let event = IntelligenceEvent(
            id: eventID,
            source: "conversation",
            kind: "turn.completed",
            subject: conversationId.uuidString,
            summary: summary.isEmpty ? "Conversation turn completed" : summary,
            importance: 0.35,
            confidence: 1,
            tags: ["conversation", route],
            dedupeKey: "conversation:\(conversationId.uuidString):\(eventID)"
        )
        _ = container.applicationRuntime.ingestIntelligence(
            IntelligenceIngestRequest(
                events: [event],
                outcomes: [
                    IntelligenceTaskOutcome(
                        taskType: "conversation",
                        route: route,
                        model: model,
                        success: !summary.isEmpty
                    )
                ]
            )
        )
    }

    static func mergedMemoryProfile(
        existing: ChatMemoryProfile,
        newLongTermMemory: [String],
        newUserPreferences: [String],
        provenance: ChatMemoryProvenance,
        observedAt: Date
    ) -> ChatMemoryProfile {
        existing.addingMemory(
            longTerm: newLongTermMemory,
            preferences: newUserPreferences,
            provenance: provenance,
            observedAt: observedAt
        )
    }

    // Keep default-titled conversations named after the first user query.
    func autoNameConversationIfNeeded(conversationId: UUID? = nil) async {
        guard let store = container.conversationStore, let convId = conversationId ?? currentConversationId else { return }
        do {
            if let local = store as? LocalConversationStore {
                if let title = try await Task.detached(priority: .utility, operation: {
                    try local.refreshFirstMessageTitle(conversationId: convId)
                }).value {
                    NotificationCenter.default.post(name: .nolaConversationRenamed, object: convId, userInfo: ["title": title])
                }
                return
            }
            if let conv = try store.getConversation(conversationId: convId) {
                if !isDefaultConversationTitle(conv.title) { return }

                let msgs = try store.getMessages(conversationId: convId, limit: 0)
                guard let title = msgs.lazy.compactMap({ $0.role == .user ? self.firstQueryTitle(from: $0.text) : nil }).first else { return }
                try store.updateConversationTitle(conversationId: convId, title: title)
                Task.detached { [weak self] in
                    await self?.updateRemoteConversationTitleIfNeeded(conversationId: convId, title: title)
                }
                logger.log(.info, "ChatManager", "Named conversation from first user query", metadata: ["conversationId": convId.uuidString])
            }
        } catch {
            logger.log(.debug, "ChatManager", "Auto-name conversation failed", metadata: ["error": error.localizedDescription])
        }
    }
    
}

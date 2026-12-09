// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Conversation lifecycle, model/backend selection, generation overrides, host pin cache, and context/memory compaction for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    func refreshCommittedContextUsage(conversationID: UUID) {
        guard currentConversationId == conversationID else { return }
        guard let usage = restoredCoreContextUsageEvidence(conversationId: conversationID) else {
            latestResponseMeta.removeValue(forKey: "contextUsedTokens")
            latestResponseMeta.removeValue(forKey: "contextPromptLimit")
            return
        }
        latestResponseMeta["contextUsedTokens"] = String(usage.usedTokens)
        latestResponseMeta["contextPromptLimit"] = String(usage.limitTokens)
    }


    /// Start a new conversation and persist it
    public func startConversation(title: String? = nil, language: String? = nil, initialParameters: ModelParameters? = nil,
                                  selectOnCreate: Bool = true) -> UUID? {
        guard let store = container.conversationStore else { return nil }
        do {
            let creationModel = try selectedModelInfo ?? ModelSelectionManager.lastSelectedModel(using: container.applicationRuntime)
            let conv: Conversation
            if let selectedModelInfo = creationModel {
                guard let configured = store as? any ConfiguredConversationCreationStore else {
                    throw ChatManagerError.failedToCreateConversation("Configured conversation creation unavailable")
                }
                conv = try configured.createConfiguredConversation(title: title, language: language, model: selectedModelInfo,
                    parameters: initialParameters ?? ModelParametersStore.shared.loadParameters(for: selectedModelInfo.id, isLocal: selectedModelInfo.isLocal))
            } else { conv = try store.createConversation(title: title, language: language) }
            newlyCreatedConversationID = conv.id
            defer { newlyCreatedConversationID = nil }
            let pendingDraftMode = draftPermissionMode
            if pendingDraftMode != .workspaceAuto {
                if let expectedRevision = conv.configurationRevision,
                   let permissionStore = store as? any ConversationPermissionStore {
                    try? permissionStore.setConversationPermission(.init(
                        conversationID: conv.id.uuidString,
                        expectedRevision: expectedRevision,
                        expectedRunID: nil,
                        expectedSourceHostID: nil,
                        profile: pendingDraftMode.rawValue,
                        updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000)
                    ))
                } else {
                    _ = try? container.applicationRuntime.patchConversationControlState(
                        conversationID: conv.id.uuidString,
                        patch: AppleConversationControlPatch(permissionProfile: pendingDraftMode.rawValue)
                    )
                }
                permissionCommittedModes[conv.id] = pendingDraftMode
            }
            if selectOnCreate {
                self.currentConversationId = conv.id
                self.currentExecutionBackend = conv.executionBackend
            } else {
                // Establish the fresh execution owner without publishing UI
                // selection; the composer must retire its draft by CAS first.
                let session = ChatManager(container: container, restorePersistedState: false, isConversationExecution: true)
                session.selectedModelInfo = conv.selectedModelInfo
                session.currentExecutionBackend = conv.executionBackend
                session.knownUnsubmittedConversationID = conv.id
                session.currentConversationId = conv.id
                if pendingDraftMode != .workspaceAuto {
                    session.permissionCommittedModes[conv.id] = pendingDraftMode
                }
                conversationExecutions[conv.id] = session
            }
            Task.detached { [weak self] in
                await self?.createRemoteConversationIfNeeded(conversation: conv)
            }
            return conv.id
        } catch {
            logger.log(.error, "ChatManager", "Failed to create conversation", metadata: ["error": error.localizedDescription])
            return nil
        }
    }

    public func appendMessageToConversation(conversationId: UUID, message: ConversationMessage) throws {
        guard let store = container.conversationStore else { return }
        var shouldSyncTitle = false
        if message.role == .user, let local = store as? LocalConversationStore {
            _ = try local.refreshFirstMessageTitle(conversationId: conversationId)
        } else if message.role == .user,
           let conversation = try? store.getConversation(conversationId: conversationId),
           isDefaultConversationTitle(conversation.title) {
            let existingUserMessages = (try? store.getMessages(conversationId: conversationId, limit: 0)) ?? []
            let hasExistingTitleCandidate = existingUserMessages.contains {
                $0.role == .user && firstQueryTitle(from: $0.text) != nil
            }
            if !hasExistingTitleCandidate, let title = firstQueryTitle(from: message.text) {
                try store.updateConversationTitle(conversationId: conversationId, title: title)
                shouldSyncTitle = true
            }
        }
        if !isRunningUnitTests,
           shouldSyncTitle,
           canAttemptRemoteChatSync(conversationId: conversationId),
           let title = firstQueryTitle(from: message.text) {
            Task.detached { [weak self] in
                await self?.updateRemoteConversationTitleIfNeeded(conversationId: conversationId, title: title)
            }
        }
        if !isRunningUnitTests, canAttemptRemoteChatSync(conversationId: message.conversationId) {
            Task.detached { [weak self] in
                await self?.appendRemoteMessageIfNeeded(message)
            }
        }
    }
    
    public func selectModel(_ model: ModelInfo, persistAsDefault: Bool = true) {
        self.selectedModelInfo = model
        updateCachedHostPinnedSHA256(for: currentConversationId, model: model)
        if case .error = processingState {
            processingState = .idle
        }
        if persistAsDefault { ModelSelectionManager.saveSelectedModel(model) }
        applyModelToContainer(model)
        if !isConversationExecution, let session = selectedExecution,
           !session.processingState.blocksInput, session.deviceAgentCoordinator == nil {
            session.selectedModelInfo = model
            session.executionClient = (container.llmClient as? ModelService)?.makeScopedClient()
                ?? ModelService(provider: container.llmClient)
        }
        logger.log(.info, "ChatManager", "Model selected", metadata: [
            "model": model.name,
            "isLocal": String(model.isLocal),
            "containerModel": container.model
        ])
    }

    public func persistSelectedModelForCurrentConversation(_ model: ModelInfo) throws {
        guard let store = container.conversationStore,
              let convId = currentConversationId else {
            return
        }
        do {
            guard let configured = store as? any ConfiguredConversationCreationStore else {
                throw ChatManagerError.failedToCreateConversation("Atomic conversation model selection unavailable")
            }
            try configured.selectConversationModel(conversationID: convId, model: model,
                initialParameters: ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal))
            updateCachedHostPinnedSHA256(for: convId, model: model)
            logger.log(.debug, "ChatManager", "Persisted conversation model selection", metadata: [
                "conversationId": convId.uuidString,
                "model": model.name
            ])
        } catch {
            logger.log(.warn, "ChatManager", "Failed to persist conversation model selection", metadata: [
                "conversationId": convId.uuidString,
                "error": error.localizedDescription
            ])
            throw error
        }
    }

    public func setConversationPromptResponseStyle(_ style: PromptResponseStyle?) throws {
        guard let store = container.conversationStore,
              let conversationID = ensureCurrentConversation() else {
            throw ChatManagerError.failedToCreateConversation("conversation store unavailable")
        }
        try store.setPromptResponseStyle(conversationId: conversationID, style: style)
    }

    public func selectExecutionBackendForCurrentConversation(
        _ backendID: String,
        availableBackendIDs: Set<String>
    ) throws {
        let normalized = try ExecutionBackendSelectionPolicy.validatedSelection(
            backendID,
            availableBackendIDs: availableBackendIDs
        )
        guard let store = container.conversationStore,
              let conversationID = currentConversationId,
              var conversation = try store.getConversation(conversationId: conversationID) else {
            return
        }
        conversation.executionBackend = normalized
        conversation.lastActiveAt = Date()
        try store.upsertConversation(conversation)
        currentExecutionBackend = normalized
    }


    func applyModelToContainer(_ model: ModelInfo) {
        guard !isConversationExecution else { return }
        container.useLocalModel = model.isLocal
        if model.isWebBackend {
            let connection = model.pairedHostConnection
            let baseURL = connection?.baseURL.absoluteString ?? ""
            let token = connection?.token ?? ""
            let upstreamId = (model.upstreamModelId ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            container.baseURLString = baseURL
            container.model = upstreamId.isEmpty ? "web-host" : upstreamId
            container.apiKey = token
            if baseURL.isEmpty || token.isEmpty {
                self.modelFallbackNotice = NSLocalizedString(
                    "chat.web_host.missing_config_notice",
                    value: "The host is not configured. Pair this device from Nola on your Mac before using host tools.",
                    comment: "Incomplete host configuration notice"
                )
                logger.log(.warn, "ChatManager", "Selected Web Host model has incomplete config", metadata: [
                    "hasBaseURL": String(!baseURL.isEmpty),
                    "hasToken": String(!token.isEmpty)
                ])
            } else {
                self.modelFallbackNotice = nil
            }
        } else if !model.isLocal {
            let configured = try? ModelSelectionManager.resolvedCloudModelForRun(model)
            let baseURL = (configured?.baseURL ?? model.baseURL ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            let upstreamId = (configured ?? model).effectiveUpstreamModelId.trimmingCharacters(in: .whitespacesAndNewlines)
            let apiKey = configured?.apiKey ?? ""

            if configured == nil || baseURL.isEmpty || upstreamId.isEmpty ||
                (apiKey.isEmpty && configured?.cloudCredential != .anonymous) {
                container.baseURLString = baseURL
                container.model = upstreamId
                container.apiKey = ""
                self.modelFallbackNotice = NSLocalizedString("chat.model.missing_config_notice", value: "Model is not fully configured: add Base URL, upstream model ID, and API Key", comment: "Incomplete selected model configuration")
                logger.log(.warn, "ChatManager", "Selected cloud model has incomplete config", metadata: [
                    "modelName": model.name,
                    "modelId": model.id,
                    "hasBaseURL": String(!baseURL.isEmpty),
                    "hasUpstreamId": String(!upstreamId.isEmpty),
                    "hasApiKey": String(!apiKey.isEmpty)
                ])
            } else {
                container.baseURLString = baseURL
                container.model = upstreamId
                container.apiKey = apiKey
                self.modelFallbackNotice = nil
            }
        } else {
            self.modelFallbackNotice = nil
        }

        container.reconfigureIfPossible(selectedModel: model)
    }
    
    public func getCurrentModel() -> ModelInfo? {
        if let roomPreparedModel { return roomPreparedModel.displayModel }
        if let currentConversationId { return conversation(for: currentConversationId)?.selectedModelInfo }
        return selectedModelInfo ?? ModelSelectionManager.getLastSelectedModel()
    }

    public func currentContextTokenLimit() -> Int {
        guard let model = getCurrentModel() else { return 4_096 }
        guard let params = try? generationParameters(for: model, conversationID: currentConversationId) else { return 4_096 }
        return max(512, params.maxContextLength)
    }

    func generationOverride(for model: ModelInfo, conversationID: UUID?) -> IOSConversationGenerationOverride {
        guard let conversationID,
              let store = container.conversationStore as? any ConversationGenerationOverrideStore else { return .init() }
        return (try? store.generationOverride(
            conversationId: conversationID,
            modelKey: IOSConversationGenerationOverride.modelKey(for: model)
        )) ?? .init()
    }

    func setGenerationOverrideForCurrentConversation(
        _ value: IOSConversationGenerationOverride,
        model: ModelInfo
    ) throws {
        guard let store = container.conversationStore as? any ConversationGenerationOverrideStore,
              let conversationID = ensureCurrentConversation() else {
            throw ChatManagerError.failedToCreateConversation("conversation store unavailable")
        }
        try store.setGenerationOverride(
            conversationId: conversationID,
            modelKey: IOSConversationGenerationOverride.modelKey(for: model),
            override: value
        )
    }

    func generationParameters(for model: ModelInfo, conversationID: UUID?) throws -> ModelParameters {
        guard let conversationID else {
            return ModelParametersStore.shared.loadParameters(for: model.id, isLocal: model.isLocal)
        }
        guard let store = container.conversationStore as? any ConversationParameterSnapshotStore else {
            throw ChatManagerError.failedToCreateConversation("Conversation parameter repository unavailable")
        }
        return try store.conversationParameters(conversationId: conversationID,
            modelKey: IOSConversationGenerationOverride.modelKey(for: model))
    }

    var resolvedAutoCompactTriggerPercent: Int {
        do {
            return try IOSChatPreferences.load().autoCompactTriggerPercent
        } catch {
            logger.log(.error, "ChatManager", "Failed to load canonical chat preferences", metadata: [
                "error": error.localizedDescription
            ])
            return Self.autoCompactTriggerPercentDefault
        }
    }

    @discardableResult
    public func ensureCurrentConversation(title: String? = nil, language: String? = nil, initialParameters: ModelParameters? = nil,
                                         selectOnCreate: Bool = true) -> UUID? {
        guard let store = container.conversationStore else { return nil }
        if let currentConversationId {
            do {
                guard try store.getConversation(conversationId: currentConversationId) != nil else {
                    logger.log(.warn, "ChatManager", "Selected conversation is missing; explicit new conversation required")
                    return nil
                }
                return currentConversationId
            } catch {
                logger.log(.error, "ChatManager", "Selected conversation could not be read", metadata: ["error": error.localizedDescription])
                return nil
            }
        }
        let convId = startConversation(title: title, language: language, initialParameters: initialParameters, selectOnCreate: selectOnCreate)
        if selectOnCreate { currentConversationId = convId }
        return convId
    }

    public static func hostPinnedSHA256(for model: ModelInfo?) -> String? {
        model?.isWebBackend == true ? model?.tlsCertificateSHA256 : nil
    }

    public func updateCachedHostPinnedSHA256(for conversationID: UUID?, model: ModelInfo?) {
        let sha = Self.hostPinnedSHA256(for: model)
        if let conversationID {
            hostPinnedSHA256Cache[conversationID] = sha
        }
        if conversationID == currentConversationId, activeConversationHostPinnedSHA256 != sha {
            activeConversationHostPinnedSHA256 = sha
        }
    }

    public func refreshCachedHostPinnedSHA256(for conversationID: UUID?) {
        let resolvedModel = conversationID.flatMap { conversation(for: $0)?.selectedModelInfo }
            ?? selectedModelInfo
        updateCachedHostPinnedSHA256(for: conversationID, model: resolvedModel)
    }

    /// Reads the cached TLS certificate SHA-256 without performing any synchronous SQLite or Rust FFI work.
    public func cachedHostPinnedSHA256(for conversationID: UUID?) -> String? {
        if let conversationID {
            if let cached = hostPinnedSHA256Cache[conversationID] {
                return cached
            }
            if let session = conversationExecutions[conversationID] {
                return Self.hostPinnedSHA256(for: session.selectedModelInfo)
            }
            if conversationID == currentConversationId {
                return activeConversationHostPinnedSHA256 ?? Self.hostPinnedSHA256(for: selectedModelInfo)
            }
        }
        return Self.hostPinnedSHA256(for: selectedModelInfo)
    }

    public func conversation(for conversationId: UUID? = nil) -> Conversation? {
        guard let store = container.conversationStore else { return nil }
        guard let resolvedId = conversationId ?? currentConversationId else { return nil }
        guard let loaded = try? store.getConversation(conversationId: resolvedId) else { return nil }
        updateCachedHostPinnedSHA256(for: resolvedId, model: loaded.selectedModelInfo)
        return loaded
    }

    @discardableResult
    public func updateConversationContext(
        promptTemplateID: UUID?,
        dataSourceOverrides: [String: Bool]?,
        for conversationId: UUID? = nil
    ) throws -> UUID {
        guard let store = container.conversationStore else {
            throw ChatManagerError.failedToCreateConversation("conversation store unavailable")
        }
        guard let convId = conversationId ?? ensureCurrentConversation() else {
            throw ChatManagerError.failedToCreateConversation("failed to initialize conversation")
        }
        try store.updateConversationMetadata(
            conversationId: convId, language: nil,
            selectedPromptTemplateID: promptTemplateID,
            dataSourceOverrides: dataSourceOverrides
        )
        if conversationId == nil {
            currentConversationId = convId
        }
        logger.log(.info, "ChatManager", "Updated conversation context", metadata: [
            "conversationId": convId.uuidString,
            "hasPromptTemplate": String(promptTemplateID != nil),
            "dataSourceOverrideCount": String(dataSourceOverrides?.count ?? 0)
        ])
        return convId
    }

    public func contextUsage(for conversationId: UUID? = nil) async -> ConversationContextUsage? {
        guard let resolvedId = conversationId ?? currentConversationId else { return nil }
        // Missing committed occupancy is unknown, not a history/summary token
        // estimate. In particular, never carry the previous Run's totals into
        // a newly admitted Run that has not published usage yet.
        var breakdown = ConversationContextUsage.withoutBreakdown()
        if let ctx = effectiveContextManager,
           let observed = restoredCoreContextUsageEvidence(conversationId: resolvedId), observed.hasCommittedTokenTotals {
            do {
                breakdown = try await ctx.estimateContextUsage(for: resolvedId, maxTokens: observed.limitTokens)
            } catch {
                logger.log(.warn, "ChatManager", "Context breakdown unavailable; committed totals are preserved", metadata: ["error": error.localizedDescription])
            }
        }
        // Re-read after the asynchronous breakdown: a newer Run or auxiliary
        // receipt may have committed while it was loading. Never publish the
        // earlier Run's occupancy or hide durable totals if the estimate fails.
        guard let exact = restoredCoreContextUsageEvidence(conversationId: resolvedId) else { return nil }
        return breakdown.replacingTokenTotals(
                usedTokens: exact.usedTokens,
                limitTokens: exact.limitTokens,
                cacheInputTokens: exact.cacheInputTokens,
                cachedInputTokens: exact.cachedInputTokens,
                cacheWriteInputTokens: exact.cacheWriteInputTokens,
                promptCacheStatus: exact.promptCacheStatus,
                cacheHitRateBps: exact.cacheHitRateBps,
                cacheReportedRequests: exact.cacheReportedRequests,
                cacheUnreportedRequests: exact.cacheUnreportedRequests,
                hasCommittedTokenTotals: exact.hasCommittedTokenTotals,
                contextIsEstimated: exact.isEstimated,
                measuredRequestID: exact.measuredRequestID,
                cacheDiagnosticRequestID: exact.cacheDiagnosticRequestID,
                cacheDiagnosticAttemptID: exact.cacheDiagnosticAttemptID
            )
    }

    func restoredCoreContextUsageEvidence(
        conversationId: UUID
    ) -> IOSContextUsageEvidence? {
        // A bounded exact-Run control read replaces full projection/history
        // scans and metadata/trace fallbacks, including after a cold reopen.
        guard let raw = try? container.applicationRuntime.executeAgentCommand(.object([
            "type": .string("load_conversation_context_usage_v1"),
            "conversation_id": .string(conversationId.uuidString),
        ])), let data = try? JSONEncoder().encode(raw),
              let usage = try? JSONDecoder().decode(IOSConversationProjectionV1.ContextUsage.self, from: data)
        else { return nil }
        return IOSContextUsageEvidence.committed(usage)
    }

    public func searchConversationRawMemory(
        _ query: String,
        for conversationId: UUID? = nil,
        limit: Int = 12
    ) async throws -> [ContextMemorySearchHit] {
        guard let ctx = effectiveContextManager else {
            throw ChatManagerError.failedToCreateConversation("context manager unavailable")
        }
        guard let resolvedId = conversationId ?? currentConversationId else {
            return []
        }
        return try await ctx.searchRawMemory(for: resolvedId, query: query, limit: limit)
    }

    public func chatMemoryProfile() -> ChatMemoryProfile {
        container.chatMemoryProfileStore.loadProfile()
    }

    @discardableResult
    public func updateContextMemoryText(
        sessionMemory: String,
        longTermMemory: String,
        userPreferences: String,
        expected: ChatMemoryProfile,
        for conversationId: UUID? = nil
    ) async throws -> ChatMemoryProfile {
        let saved = try container.chatMemoryProfileStore.saveMemoryText(
            longTermMemory: longTermMemory, userPreferences: userPreferences, expected: expected
        )
        if conversationId != nil || currentConversationId != nil || !sessionMemory.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            _ = try await updateSessionMemory(sessionMemory, for: conversationId)
        }
        return saved
    }

    @discardableResult
    public func updateSessionMemory(_ sessionMemory: String, for conversationId: UUID? = nil) async throws -> UUID {
        guard let ctx = effectiveContextManager else {
            throw ChatManagerError.failedToCreateConversation("context manager unavailable")
        }
        guard let convId = conversationId ?? ensureCurrentConversation() else {
            throw ChatManagerError.failedToCreateConversation("failed to initialize conversation")
        }
        try await ctx.updateSessionMemory(for: convId, sessionMemory: sessionMemory)
        return convId
    }

    @discardableResult
    public func updateUploadedDocuments(_ items: [UserUploadedContextItem], expected: ChatMemoryProfile) throws -> ChatMemoryProfile {
        try container.chatMemoryProfileStore.saveUploadedDocuments(items, expected: expected)
    }

    @discardableResult
    public func updateConversationKnowledge(
        knowledgePoints: String,
        wiki: String,
        for conversationId: UUID? = nil
    ) throws -> UUID {
        guard let store = container.conversationStore else {
            throw ChatManagerError.failedToCreateConversation("conversation store unavailable")
        }
        guard let convId = conversationId ?? ensureCurrentConversation() else {
            throw ChatManagerError.failedToCreateConversation("failed to initialize conversation")
        }
        guard var conversation = try store.getConversation(conversationId: convId) else {
            throw ChatManagerError.failedToCreateConversation("conversation not found")
        }
        conversation.knowledgePoints = knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines)
        conversation.wiki = wiki.trimmingCharacters(in: .whitespacesAndNewlines)
        conversation.lastActiveAt = Date()
        try store.upsertConversation(conversation)
        return convId
    }

    @discardableResult
    public func compactConversationContext(for conversationId: UUID? = nil, preserveRecentMessages: Int = 8, force: Bool = true) async throws -> (conversationID: UUID, notice: String) {
        guard let ctx = effectiveContextManager else {
            throw ChatManagerError.failedToCreateConversation("context manager unavailable")
        }
        guard let convId = conversationId ?? ensureCurrentConversation() else {
            throw ChatManagerError.failedToCreateConversation("failed to initialize conversation")
        }
        let execution = isConversationExecution ? self : ensureExecutionForConversation(convId)
        let isRemote = try container.conversationStore?.getConversation(conversationId: convId)?.selectedModelInfo?.isWebBackend == true
        if isRemote {
            guard let execution, !execution.processingState.blocksInput,
                  let provider = execution.remoteSubmissionProviders[convId.uuidString]
                    ?? (execution.effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider,
                  let store = container.conversationStore as? any ConversationRemoteTurnStore else {
                throw IOSApplicationRuntimeError.rejected("Host context maintenance is unavailable while its execution owner is unresolved")
            }
            let snapshot = try container.applicationRuntime.loadConversation(id: convId.uuidString)
            guard let owner = try store.confirmedTerminalOwner(conversationID: convId.uuidString,
                observedMessage: snapshot?.messages.last) else {
                throw IOSApplicationRuntimeError.rejected("Host context maintenance requires a confirmed conversation admission")
            }
            let receipt = try await provider.compactContext(owner: owner)
            await execution.restoreRemoteJournalIfNeeded()
            let notice = receipt.compacted
                ? String(format: NSLocalizedString("chat.context.host.compacted", value: "Host context compacted (%lld archived items).", comment: "Authoritative Host maintenance result"), Int64(receipt.context.replaced_item_count))
                : NSLocalizedString("chat.context.host.no_history", value: "No complete historical turn is available to compact on the Host.", comment: "Host maintenance had no eligible history")
            return (convId, notice)
        }
        _ = try await ctx.compactConversation(
            for: convId,
            maxTokens: currentContextTokenLimit(),
            preserveRecentMessages: preserveRecentMessages,
            force: force
        )
        return (convId, NSLocalizedString("chat.context.compact.completed", value: "Context maintenance completed.", comment: "Local context maintenance result"))
    }
    
}

enum ExecutionBackendSelectionPolicy {
    static func validatedSelection(
        _ backendID: String,
        availableBackendIDs: Set<String>
    ) throws -> String {
        let normalized = backendID.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !normalized.isEmpty, availableBackendIDs.contains(normalized) else {
            throw NolaError.llm(.invalidResponse(
                reason: "The selected execution unit is not available on the connected Host."
            ))
        }
        return normalized
    }

    /// Reconciles persisted conversation state with the latest Host catalog.
    /// A persisted available choice wins, followed by the Host preference,
    /// Nola, and finally the first available catalog entry.
    static func resolvedSelection(
        current backendID: String,
        hostPreferredBackendID: String?,
        availableBackendIDs: [String]
    ) -> String? {
        let available = availableBackendIDs.filter { !$0.isEmpty }
        guard !available.isEmpty else { return nil }
        let normalizedCurrent = backendID.trimmingCharacters(in: .whitespacesAndNewlines)
        if available.contains(normalizedCurrent) {
            return normalizedCurrent
        }
        let normalizedPreferred = hostPreferredBackendID?
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if available.contains(normalizedPreferred) {
            return normalizedPreferred
        }
        if available.contains("nola") {
            return "nola"
        }
        return available.first
    }
}


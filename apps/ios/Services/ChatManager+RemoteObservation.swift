// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    func taskProjectionHasSameOwners(_ projection: AgentCoreTaskProjection, previous: AgentCoreTaskProjection) -> Bool {
        guard Set(projection.order).count == projection.order.count, Set(projection.order) == Set(projection.tasks.keys) else { return false }
        let sessions = Set(previous.tasks.values.map(\.ownerSessionId))
        return projection.tasks.values.allSatisfy { task in
            guard task.isValid, sessions.isEmpty || sessions.contains(task.ownerSessionId) else { return false }
            guard let old = previous.tasks[task.id] else { return true }
            return old.ownerSessionId == task.ownerSessionId && old.ownerTurnId == task.ownerTurnId
        }
    }

    func refreshIdleLocalTasks() {
        guard isConversationExecution, let conversation = currentConversationId,
              selectedModelInfo?.isWebBackend != true, !messageInFlight, activeCoreAgentTurnTask == nil else { return }
        let runtime = container.applicationRuntime, logger = self.logger, conversationIDString = conversation.uuidString
        Task.detached(priority: .utility) { [weak self] in
            do {
                let consumer = "ios-task-view:\(UUID().uuidString.lowercased())"
                while try runtime.executeAgentCommand(.object([
                    "type": .string("apply_pending_task_notice"), "conversation_id": .string(conversationIDString),
                    "consumer_id": .string(consumer), "now_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)),
                ])) != .null {}
            } catch { logger.recovery("task_notice", error: error, owner: conversationIDString) }
            do {
                let read = try runtime.executeAgentCommand(.object([
                    "type": .string("load_conversation_task_projection_v1"),
                    "conversation_id": .string(conversationIDString),
                    "locale": .string(Locale.preferredLanguages.first ?? "en"),
                ]))
                guard let fields = read.objectFields, fields["conversation_id"]?.stringScalar == conversationIDString,
                      let core = fields["core_session_id"]?.stringScalar, !core.isEmpty,
                      let value = fields["task_projection"] else { throw IOSApplicationRuntimeError.invalidResponse }
                let local = try AppleJSONCodec.decoder.decode(AppleLocalTaskProjection.self, from: AppleJSONCodec.encoder.encode(value))
                let tasks = try local.ownedTasks(for: conversationIDString)
                var reducer = AgentCoreTaskProjectionReducer()
                guard reducer.restore(tasks, expectedSessionId: core) == .applied else { return }
                await MainActor.run { [weak self] in
                    guard let self, self.isConversationExecution, self.currentConversationId == conversation,
                          self.selectedModelInfo?.isWebBackend != true, !self.messageInFlight, self.activeCoreAgentTurnTask == nil,
                          self.taskProjectionHasSameOwners(tasks, previous: self.agentTaskProjection),
                          tasks.revision >= self.agentTaskProjection.revision else { return }
                    self.agentTaskProjection = tasks
                }
            } catch { logger.recovery("task_projection", error: error, owner: conversationIDString) }
        }
    }

    func taskProviderIsCurrent(_ provider: WebAgentProvider, conversationID: String) -> Bool {
        guard let pinned = remoteSubmissionProviders[conversationID], let host = provider.journalSourceHostID else { return false }
        return pinned.journalSourceHostID == host && pinned.observationClientID == provider.observationClientID
    }

    public func cancelAgentTask(_ taskId: String, parentRunID: String) {
        if !isConversationExecution { selectedExecution?.cancelAgentTask(taskId, parentRunID: parentRunID); return }
        guard let conversation = currentConversationId, agentTaskProjection.tasks[taskId]?.isValid == true else { return }
        let conversationId = conversation.uuidString, generation = activeGenerationId
        guard let provider = remoteSubmissionProviders[conversationId] else { return }
        Task { [weak self] in
            guard let self, self.currentConversationId == conversation, self.activeGenerationId == generation,
                  self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
            do {
                _ = try await provider.cancelHostTask(conversationId: conversationId, parentRunId: parentRunID, taskId: taskId)
                guard !Task.isCancelled, self.currentConversationId == conversation, self.activeGenerationId == generation,
                      self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
                self.observeRemoteAgentTasks(conversationId: conversationId)
            } catch {
                self.logger.log(.error, "ChatManager", "Failed to cancel remote Core task", metadata: ["taskId": taskId, "error": error.localizedDescription])
            }
        }
    }

    public func sendAgentTaskGuidance(_ taskId: String, parentRunID: String, message: String) {
        if !isConversationExecution { selectedExecution?.sendAgentTaskGuidance(taskId, parentRunID: parentRunID, message: message); return }
        let content = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !content.isEmpty, !parentRunID.isEmpty, let conversation = currentConversationId,
              agentTaskProjection.tasks[taskId]?.isValid == true else { return }
        let conversationId = conversation.uuidString, generation = activeGenerationId
        guard let provider = remoteSubmissionProviders[conversationId] else { return }
        Task { [weak self] in
            guard let self, self.currentConversationId == conversation, self.activeGenerationId == generation,
                  self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
            do {
                _ = try await provider.submitHostTaskGuidance(conversationId: conversationId, parentRunId: parentRunID, taskId: taskId, message: content)
                guard !Task.isCancelled, self.currentConversationId == conversation, self.activeGenerationId == generation,
                      self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
                self.observeRemoteAgentTasks(conversationId: conversationId)
            } catch {
                self.logger.log(.error, "ChatManager", "Failed to guide remote Core task", metadata: ["taskId": taskId, "error": error.localizedDescription])
            }
        }
    }

    func observeRemoteAgentTasks(conversationId: String) {
        guard currentConversationId?.uuidString.caseInsensitiveCompare(conversationId) == .orderedSame,
              let provider = remoteSubmissionProviders[conversationId], let hostID = provider.journalSourceHostID else { return }
        let generation = activeGenerationId
        remoteTaskObservation.start(conversationID: conversationId, hostID: hostID, clientID: provider.observationClientID, runGeneration: generation) { [weak self] observation in
            guard let self else { return }
            let isCurrent = {
                self.currentConversationId?.uuidString.caseInsensitiveCompare(conversationId) == .orderedSame
                    && self.activeGenerationId == generation
                    && self.taskProviderIsCurrent(provider, conversationID: conversationId)
            }
            var retryDelayNanoseconds: UInt64 = 500_000_000
            while !Task.isCancelled {
                guard isCurrent() else { break }
                do {
                    let epoch: String?
                    switch try self.container.applicationRuntime.conversationSourceOwner(conversationID: conversationId) {
                    case .remote(let sourceHost, let sourceEpoch):
                        guard sourceHost == hostID else { throw IOSApplicationRuntimeError.invalidResponse }
                        epoch = sourceEpoch
                    case .local: epoch = nil
                    case .unavailable: throw IOSApplicationRuntimeError.invalidResponse
                    }
                    if let parentRunId = self.observedRemoteRun?.run_id, epoch != nil {
                        do { try await provider.recoverHostTaskGuidance(conversationId: conversationId, parentRunId: parentRunId) }
                        catch { self.logger.log(.warn, "ChatManager", "Task guidance remains unconfirmed", metadata: ["conversationId": conversationId, "error": error.localizedDescription]) }
                    }
                    for try await event in provider.taskProjectionEvents(conversationId: conversationId, afterCursor: observation.cursor, expectedSourceStoreEpoch: epoch) {
                        guard !Task.isCancelled, isCurrent(),
                              event.conversationId.caseInsensitiveCompare(conversationId) == .orderedSame else { return }
                        guard event.cursor >= observation.cursor else { throw IOSApplicationRuntimeError.invalidResponse }
                        if let projection = event.projection {
                            guard self.taskProjectionHasSameOwners(projection, previous: self.agentTaskProjection) else {
                                throw IOSApplicationRuntimeError.rejected("Task projection owner changed")
                            }
                            if projection.revision >= self.agentTaskProjection.revision { self.agentTaskProjection = projection }
                        }
                        observation.accept(event, hostID: hostID)
                        retryDelayNanoseconds = 500_000_000
                    }
                    guard isCurrent() else { break }
                    let hasActiveTask = self.agentTaskProjection.orderedTasks.contains { !$0.state.isTerminal }
                    let hasRunningSummary = observation.latestEvent?.items?.contains { $0.kind != "todo" && ["queued", "running"].contains($0.status) } == true
                    if !hasActiveTask && !hasRunningSummary && !self.processingState.blocksInput { break }
                    try await Task.sleep(nanoseconds: retryDelayNanoseconds)
                } catch is CancellationError { break }
                catch {
                    guard isCurrent(), !Task.isCancelled else { break }
                    guard IOSRemoteTaskObservation.canRetry(error) else {
                        self.logger.log(.warn, "ChatManager", "Remote task observation ended", metadata: ["conversationId": conversationId, "error": error.localizedDescription])
                        break
                    }
                    self.logger.log(.warn, "ChatManager", "Remote task observation reconnecting", metadata: ["conversationId": conversationId, "cursor": "\(observation.cursor)", "error": error.localizedDescription])
                    try? await Task.sleep(nanoseconds: retryDelayNanoseconds)
                    retryDelayNanoseconds = min(retryDelayNanoseconds * 2, 4_000_000_000)
                }
            }
        }
    }

    private func resolveWebProvider(conversationIDs: [String?]) -> WebAgentProvider? {
        for id in conversationIDs.compactMap({ $0 }) {
            if let provider = remoteSubmissionProviders[id] { return provider }
        }
        return (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
    }

    private static func extractSurfaceID(from snapshot: AgentCoreJSONValue) -> String? {
        guard case .object(let root) = snapshot else { return nil }
        if case .string(let sid)? = root["surface_id"], !sid.isEmpty { return sid }
        if case .object(let identity)? = root["identity"], case .string(let sid)? = identity["surface_id"], !sid.isEmpty { return sid }
        return nil
    }

    func upsertV2UiSurface(_ snapshot: AgentCoreJSONValue) {
        var isDeleted = false
        if case .object(let root) = snapshot, case .string(let phase)? = root["phase"], phase.lowercased() == "deleted" { isDeleted = true }
        guard let surfaceID = Self.extractSurfaceID(from: snapshot) else {
            if !isDeleted { v2UiSurfaces.append(snapshot) }; return
        }
        if let index = v2UiSurfaces.firstIndex(where: { Self.extractSurfaceID(from: $0) == surfaceID }) {
            if isDeleted { v2UiSurfaces.remove(at: index) } else { v2UiSurfaces[index] = snapshot }
        } else if !isDeleted {
            v2UiSurfaces.append(snapshot)
        }
    }

    public func dismissV2CompactionSummary() {
        if !isConversationExecution, let selectedExecution { selectedExecution.dismissV2CompactionSummary(); return }
        v2CompactionSummary = nil
    }

    // Answers are bound to a paired host, even when a question was restored
    // from a runtime snapshot and there is no longer an open submission.
    var questionProvider: WebAgentProvider? {
        guard let owner = currentConversationId, let model = selectedModelInfo, model.isWebBackend,
              let provider = resolveWebProvider(conversationIDs: [owner.uuidString]),
              provider.matchesUIHost(baseURL: model.baseURL, certificateSHA256: model.tlsCertificateSHA256) else { return nil }
        return provider
    }

    public func respondToV2UserQuestion(requestID: String, answer: String?) async throws {
        guard let owner = isConversationExecution ? self : selectedExecution,
              let editor = owner.questionReplyEditor, editor.prompt == pendingV2UserQuestion,
              editor.prompt.requestID == requestID else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "chat.v2.question.unavailable"))
        }
        try await owner.respondToV2UserQuestion(editor, answer: answer)
    }

    func respondToV2UserQuestion(_ editor: QuestionReplyEditor, answer: String?) async throws {
        let prompt = editor.prompt
        guard isConversationExecution, let owner = currentConversationId,
              questionReplyEditor === editor, pendingV2UserQuestion == prompt, !editor.submitting,
              !prompt.conversationID.isEmpty, !prompt.requestID.isEmpty else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "chat.v2.question.unavailable"))
        }
        if let continuation = coreAgentUserQuestionContinuations.removeValue(forKey: prompt.requestID) {
            pendingV2UserQuestions.removeFirst()
            continuation.resume(returning: answer)
            return
        }
        guard let provider = questionProvider, provider.uiIntentSource == editor.source else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "chat.v2.question.unavailable"))
        }
        // Keep the FIFO head, its editor and the in-flight guard until the host
        // acknowledges this question. A late receipt cannot pop a newer card.
        let generation = activeGenerationId
        editor.submitting = true
        defer { editor.submitting = false }
        try await provider.v2RespondUserInput(conversationID: prompt.conversationID, requestID: prompt.requestID, answer: answer)
        guard generation == activeGenerationId, owner == currentConversationId,
              questionReplyEditor === editor, pendingV2UserQuestion == prompt else { return }
        pendingV2UserQuestions.removeFirst()
    }

    @discardableResult
    public func submitV2UIInteraction(conversationId: String, interaction: [String: Any]) async throws -> [String: Any] {
        if !isConversationExecution, let selectedExecution { return try await selectedExecution.submitV2UIInteraction(conversationId: conversationId, interaction: interaction) }
        let targetConversationID = conversationId.isEmpty ? (v2SessionID ?? conversationId) : conversationId
        guard let provider = resolveWebProvider(conversationIDs: [targetConversationID, conversationId, currentConversationId?.uuidString]) else {
            throw IOSApplicationRuntimeError.rejected("No paired Web Agent Host provider available")
        }
        let result = try await provider.v2SubmitUiInteraction(conversationId: targetConversationID, interaction: interaction)
        if (result["status"] as? String)?.lowercased() == "committed" {
            if let rawSnapshot = result["snapshot"], let snapshot = WebAgentProvider.coreJSONValue(from: rawSnapshot) { upsertV2UiSurface(snapshot) }
            let actionId = ((result["actionId"] as? String) ?? (result["action_id"] as? String)
                ?? ((result["receipt"] as? [String: Any])?["action_id"] as? String)
                ?? (interaction["action_id"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !actionId.isEmpty && !processingState.blocksInput && !messageInFlight {
                let summary = ((result["summary"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let followUpText = summary.isEmpty ? actionId : summary
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    do { _ = try await self.processMessage(followUpText, displayMessage: followUpText, inputOrigin: .interactiveUser) }
                    catch { self.logger.log(.warn, "ChatManager", "A2UI follow-up turn failed", metadata: ["actionId": actionId, "error": error.localizedDescription]) }
                }
            }
        }
        return result
    }

    func hydrateV2UiSurfacesIfNeeded(conversationID: UUID) async {
        if !isConversationExecution, let selectedExecution { await selectedExecution.hydrateV2UiSurfacesIfNeeded(conversationID: conversationID); return }
        guard currentConversationId == conversationID, !processingState.blocksInput else { return }
        let targetConversationID = v2SessionID ?? conversationID.uuidString
        guard let provider = resolveWebProvider(conversationIDs: [targetConversationID, conversationID.uuidString]) else { return }
        do {
            let surfaces = try await provider.v2ListUiSurfaces(conversationId: targetConversationID)
            guard currentConversationId == conversationID else { return }
            surfaces.forEach(upsertV2UiSurface)
        } catch {
            logger.log(.debug, "ChatManager", "Failed to hydrate v2 UI surfaces", metadata: ["conversationId": targetConversationID, "error": error.localizedDescription])
        }
    }

    static func coldStartConversation(from conversations: [Conversation], fallbackModel: ModelInfo?, activeRun: (UUID) -> IOSConversationProjectionV1.RunActivity?) -> Conversation? {
        let ordered = conversations.filter(\.appearsInOrdinaryHistory).sorted { $0.lastActiveAt > $1.lastActiveAt }
        let waiting = ordered.first { conv in
            guard conv.selectedModelInfo?.isWebBackend != true, let run = activeRun(conv.id), run.state == .waitingForPermission else { return false }
            return !run.runID.isEmpty
        }
        return waiting ?? ordered.first
    }

    func restoreActiveLocalRunIfNeeded() async {
        if !isConversationExecution { await selectedExecution?.restoreActiveLocalRunIfNeeded(); return }
        await discoverUnknownEffectRecovery()
        if unknownEffectRecoveryChecking || unknownEffectRecovery != nil || unknownEffectRecoveryError != nil || unknownEffectPendingConversationID != nil { return }
        await restoreRemoteJournalIfNeeded()
        guard activeCoreAgentTurnTask == nil, let conversationID = currentConversationId,
              let conversation = try? container.conversationStore?.getConversation(conversationId: conversationID),
              conversation.selectedModelInfo?.isWebBackend != true,
              let active = try? await container.applicationRuntime.hasActiveConversationRun(id: conversationID),
              !Task.isCancelled, currentConversationId == conversationID,
              activeCoreAgentTurnTask == nil, !active else { return }
        queuedSuccessorReady = true
        scheduleQueuedSuccessorIfReady()
    }

    @discardableResult
    func restoreRemoteJournalIfNeeded() async -> Bool {
        if !isConversationExecution { return await selectedExecution?.restoreRemoteJournalIfNeeded() ?? false }
        guard remoteObservationForeground, remoteStreamGeneration == nil, activeCoreAgentTurnTask == nil,
              let conversationID = currentConversationId, conversationID != knownUnsubmittedConversationID,
              let conversation = try? container.conversationStore?.getConversation(conversationId: conversationID),
              conversation.selectedModelInfo?.isWebBackend == true,
              let provider = resolveWebProvider(conversationIDs: [conversationID.uuidString]),
              let store = container.conversationStore as? any ConversationRemoteTurnStore else { return false }
        if pendingRemoteRecovery == remoteRecoveryGeneration || remoteRunObserver.isRunning { return true }
        remoteRecoveryGeneration &+= 1
        let recoveryGeneration = remoteRecoveryGeneration
        pendingRemoteRecovery = recoveryGeneration
        remoteObservationUnresolved = true
        var startedObservation = false
        defer {
            if pendingRemoteRecovery == recoveryGeneration { pendingRemoteRecovery = nil }
            if !startedObservation, recoveryGeneration == remoteRecoveryGeneration { remoteObservationUnresolved = false }
        }
        permissionHydration[conversationID, default: .init()].invalidate(forgetSuccess: true)
        refreshPermissionOwnerProjection(conversationID: conversationID)
        let fence = IOSRecoveryObservationFence(conversationID: conversationID, generation: activeGenerationId)
        do {
            struct ActiveRun: Decodable { let run_id: String; let assistant_message_id: String? }
            struct Window: Decodable { let assistant_journal_heads: [IOSAssistantJournalCursor] }
            struct Terminal: Decodable { let assistant_message_id: String }
            let raw = try store.executeRemoteJournalCommand(.object(["type": .string("active_run"), "conversation_id": .string(conversationID.uuidString)]))
            let active = try AppleJSONCodec.decoder.decode(ActiveRun?.self, from: AppleJSONCodec.encoder.encode(raw))
            let windowValue = try store.executeRemoteJournalCommand(.object([
                "type": .string("load_conversation_projection_window_v1"), "conversation_id": .string(conversationID.uuidString),
                "before_ordinal": .null, "limit": .signedInteger(32), "content_byte_limit": .signedInteger(1024),
            ]))
            let window = try AppleJSONCodec.decoder.decode(Window.self, from: AppleJSONCodec.encoder.encode(windowValue))
            var owners: [(run: String, assistant: String)] = []
            if let active, let assistant = active.assistant_message_id { owners.append((active.run_id, assistant)) }
            var observed = Set(owners.map(\.run))
            for head in window.assistant_journal_heads where observed.insert(head.identity.run_id).inserted {
                let terminalValue = try store.executeRemoteJournalCommand(.object([
                    "type": .string("canonical_run_terminal"), "conversation_id": .string(conversationID.uuidString), "run_id": .string(head.identity.run_id),
                ]))
                if let terminal = try AppleJSONCodec.decoder.decode(Terminal?.self, from: AppleJSONCodec.encoder.encode(terminalValue)) {
                    owners.append((head.identity.run_id, terminal.assistant_message_id))
                }
            }
            for owner in owners {
                try Task.checkCancellation()
                guard recoveryGeneration == remoteRecoveryGeneration,
                      fence.accepts(conversationID: currentConversationId, generation: activeGenerationId, coordinatorIsAvailable: activeCoreAgentTurnTask == nil) else { return false }
                do {
                    let consumer = try IOSAssistantJournalConsumer(provider: provider, store: store, conversationID: conversationID.uuidString, runID: owner.run, assistantID: owner.assistant)
                    try await consumer.recover()
                    guard recoveryGeneration == remoteRecoveryGeneration,
                          fence.accepts(conversationID: currentConversationId, generation: activeGenerationId, coordinatorIsAvailable: activeCoreAgentTurnTask == nil) else { return false }
                    await refreshRemoteJournalPresentation(consumer, forceWindow: true)
                } catch is CancellationError { throw CancellationError() }
                catch {
                    if IOSHostReadGate.offlineCode(error) != nil { throw error }
                    logger.log(.warn, "ChatManager", "Visible journal owner remains recoverable", metadata: ["runId": owner.run, "error": error.localizedDescription])
                }
            }
            guard fence.accepts(conversationID: currentConversationId, generation: activeGenerationId, coordinatorIsAvailable: activeCoreAgentTurnTask == nil) else { return false }
            if let active, let assistant = active.assistant_message_id {
                guard recoveryGeneration == remoteRecoveryGeneration else { return false }
                observeCommittedAssistant(conversationID: conversationID.uuidString, assistantMessageID: assistant, generation: activeGenerationId)
                refreshCommittedAssistant(); applyCommittedJournalText()
            }
        } catch is CancellationError {
            return false
        } catch {
            guard !Task.isCancelled, recoveryGeneration == remoteRecoveryGeneration, remoteObservationForeground,
                  fence.accepts(conversationID: currentConversationId, generation: activeGenerationId, coordinatorIsAvailable: activeCoreAgentTurnTask == nil) else { return false }
            if IOSHostReadGate.offlineCode(error) != nil {
                // Every owner and both observation channels require this same
                // computer. Keep the durable journal intact for the next retry.
                remoteRunObservationError = error.localizedDescription
                processingState = .error(error.localizedDescription)
                return false
            }
            logger.log(.warn, "ChatManager", "Remote journal remains recoverable", metadata: ["error": error.localizedDescription])
        }
        if recoveryGeneration == remoteRecoveryGeneration,
           fence.accepts(conversationID: currentConversationId, generation: activeGenerationId, coordinatorIsAvailable: activeCoreAgentTurnTask == nil),
           remoteObservationForeground {
            startedObservation = startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
            return startedObservation
        }
        return false
    }

    @discardableResult
    func startRemoteRunObservation(provider: WebAgentProvider, store: any ConversationRemoteTurnStore, conversationID: UUID) -> Bool {
        guard remoteObservationForeground, remoteResumeTask == nil, let host = provider.journalSourceHostID else { return false }
        remoteSubmissionProviders[conversationID.uuidString] = provider
        let generation = activeGenerationId, client = provider.observationClientID
        let isCurrent = { [weak self] in
            self?.currentConversationId == conversationID && self?.activeGenerationId == generation && self?.remoteObservationForeground == true
        }
        remoteObservationUnresolved = true; remoteRunObservationError = nil
        struct KnownRun: Decodable { let run_id: String; let assistant_message_id: String? }
        var known: KnownRun?
        do {
            let raw = try store.executeRemoteJournalCommand(.object(["type": .string("active_run"), "conversation_id": .string(conversationID.uuidString)]))
            known = try AppleJSONCodec.decoder.decode(KnownRun?.self, from: AppleJSONCodec.encoder.encode(raw))
            if let known, known.assistant_message_id?.isEmpty != false {
                throw IOSApplicationRuntimeError.rejected("Known Host Run has no durable root assistant")
            }
            if known != nil { processingState = .streaming(progress: 0) }
        } catch {
            remoteRunObservationError = error.localizedDescription; processingState = .error(error.localizedDescription); return false
        }
        var consumer: IOSAssistantJournalConsumer?
        var observingTasks = false
        remoteRunObserver.start(initial: observedRemoteRun, read: { previous in
            guard isCurrent() else { throw CancellationError() }
            if let intent = try store.remoteSubmissionIntent(conversationID: conversationID.uuidString), intent.phase != "admitted" {
                self.remoteSubmissionPending = true
                let refreshed = try await self.refreshRemoteSubmission(provider: provider, store: store, conversationID: conversationID.uuidString, cancel: false)
                guard isCurrent() else { throw CancellationError() }
                if refreshed?.phase == "admitted", let identity = refreshed?.identity {
                    known = KnownRun(run_id: identity.submission_id, assistant_message_id: identity.assistant_message_id)
                    self.remoteSubmissionPending = false
                } else if refreshed?.phase == "cancelled" || refreshed?.phase == "rejected" {
                    self.remoteSubmissionPending = false; return nil
                } else {
                    let message = NSLocalizedString("chat.host.waiting_submission_confirmation", value: "Waiting for the Host to confirm the original submission. You may cancel it without resending.", comment: "Host has not yet confirmed the original submission")
                    throw NSError(domain: "Nola.RemoteSubmission", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
                }
            }
            let result = try await provider.observeRun(.init(conversation: conversationID.uuidString, host: host, client: client, run: previous, expectedRunID: known?.run_id, assistantID: known?.assistant_message_id))
            if let known, previous == nil {
                guard result?.run_id == known.run_id, result?.assistant_message_id == known.assistant_message_id else {
                    throw IOSApplicationRuntimeError.rejected("Known Host Run disappeared or changed identity")
                }
            }
            guard isCurrent(), !Task.isCancelled else { throw CancellationError() }
            try result?.validate(conversation: conversationID.uuidString, client: client, previous: previous)
            if !observingTasks {
                self.observeRemoteAgentTasks(conversationId: conversationID.uuidString)
                observingTasks = true
            }
            if let result {
                guard let receipt = result.submission_receipt else { throw IOSApplicationRuntimeError.rejected("Observed Run has no registered source submission receipt") }
                guard receipt.identity.source_host_id == host, receipt.identity.client_id == client,
                      receipt.identity.conversation_id == result.conversation_id, receipt.identity.submission_id == result.run_id,
                      receipt.identity.assistant_message_id == result.assistant_message_id, receipt.phase == "admitted",
                      receipt.admission?.identity == result.admission.identity else {
                    throw IOSApplicationRuntimeError.rejected("Observed submission receipt owner changed")
                }
                if try store.remoteSubmissionIntent(conversationID: conversationID.uuidString) != nil {
                    _ = try store.acceptRemoteSubmissionReceipt(receipt)
                } else if try !store.hasRemoteCanonicalRun(conversationID: conversationID.uuidString, runID: result.run_id) {
                    try store.adoptObservedRemoteRun(receipt)
                }
            }
            return result
        }, receive: { [weak self] observation in
            guard let self, isCurrent() else { throw CancellationError() }
            self.observedRemoteRun = observation; self.remoteObservationUnresolved = true
            if self.permissionObservedIdentity != observation.submission_receipt?.identity || self.permissionObservedRecovery != observation.recovery {
                self.permissionObservedIdentity = observation.submission_receipt?.identity
                self.permissionObservedRecovery = observation.recovery
                self.refreshPermissionOwnerProjection(conversationID: conversationID)
            }
            self.activeHostConversationId = conversationID.uuidString
            if consumer == nil {
                consumer = try IOSAssistantJournalConsumer(provider: provider, store: store, conversationID: conversationID.uuidString, runID: observation.run_id, assistantID: observation.assistant_message_id)
            }
            guard let consumer else { return }
            try await consumer.recover(contextUsage: observation.context_usage)
            guard isCurrent() else { throw CancellationError() }
            self.refreshCommittedContextUsage(conversationID: conversationID)
            await self.refreshRemoteJournalPresentation(consumer, forceWindow: true)
            self.observeCommittedAssistant(conversationID: conversationID.uuidString, assistantMessageID: observation.assistant_message_id, generation: generation)
            self.refreshCommittedAssistant(); self.applyCommittedJournalText()
            let permissions = try observation.permissionRequests(host: host, client: client, now: Int64(Date().timeIntervalSince1970))
            if !permissions.isEmpty {
                for request in permissions {
                    self.startHostPermissionInteraction(request, conversationId: conversationID, isCurrent: isCurrent, send: { try await provider.submitHostPermissionDecision($0) }, onSubmitted: { _ in })
                }
            } else if self.pendingHostPermissionConversationId == conversationID {
                self.cancelHostPermissionInteraction()
            }
            self.remoteRunNeedsResume = observation.recovery == "resume_required"
            if observation.recovery != "terminal", !self.processingState.blocksInput { self.processingState = .streaming(progress: 0.05) }
            if observation.recovery == "terminal" {
                guard consumer.terminalStatus == observation.status else { throw IOSApplicationRuntimeError.rejected("Run terminal publication is not yet received") }
                self.remoteObservationUnresolved = !observation.can_submit; self.observedRemoteRun = nil
                if observation.can_submit {
                    self.processingState = consumer.terminalResult?.value.blockedFeedback.map(ChatProcessingState.error) ?? .completed
                    self.refreshPermissionOwnerProjection(conversationID: conversationID)
                    if let result = consumer.terminalResult, result.value.kind == .answered || result.value.kind == .actionCompleted { self.wakeRemoteUIQueue() }
                } else {
                    Task { [weak self] in
                        guard let self, isCurrent() else { return }
                        self.startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
                    }
                }
            }
        }, idle: { [weak self] in
            guard let self, isCurrent() else { return }
            do {
                let local = try store.executeRemoteJournalCommand(.object(["type": .string("active_run"), "conversation_id": .string(conversationID.uuidString)]))
                guard case .null = local else { throw IOSApplicationRuntimeError.rejected("The local Run still needs authoritative Host recovery") }
            } catch {
                self.remoteObservationUnresolved = true; self.remoteRunObservationError = error.localizedDescription; self.processingState = .error(error.localizedDescription); return
            }
            self.remoteObservationUnresolved = false; self.observedRemoteRun = nil; self.remoteRunNeedsResume = false
            self.processingState = .completed; self.refreshPermissionOwnerProjection(conversationID: conversationID); self.wakeRemoteUIQueue()
        }, failed: { [weak self] error in
            guard let self, isCurrent() else { return }
            self.remoteObservationUnresolved = false; self.remoteRunObservationError = error.localizedDescription; self.processingState = .error(error.localizedDescription)
        })
        return true
    }

    public func dismissErrorRecovery() {
        if !isConversationExecution { selectedExecution?.dismissErrorRecovery(); return }
        remoteObservationUnresolved = false; remoteRunObservationError = nil; clearHostPermissionSubmissionError()
        if case .error = processingState { processingState = .idle }
    }

    public func clearHostPermissionSubmissionError() {
        if !isConversationExecution { selectedExecution?.clearHostPermissionSubmissionError(); return }
        hostPermissionSession.dismissSubmissionError(); hostPermissionSubmissionError = nil
    }

    public func retryRemoteRunObservation() {
        if !isConversationExecution { selectedExecution?.retryRemoteRunObservation(); return }
        permissionObservedIdentity = nil; permissionObservedRecovery = nil
        guard let owner = currentConversationId else { return }
        // A successful manual reconnect also supersedes the permission
        // owner's short negative cache. Surfaces must not block the run.
        permissionHydration[owner] = nil
        Task { [weak self] in await self?.hydrateV2UiSurfacesIfNeeded(conversationID: owner) }
        Task { [weak self] in
            guard let self, self.currentConversationId == owner else { return }
            await self.restoreRemoteJournalIfNeeded()
        }
    }

    func refreshRemoteSubmission(provider: WebAgentProvider, store: any ConversationRemoteTurnStore, conversationID: String, cancel: Bool, expectedIdentity: IOSRemoteSubmissionIdentity? = nil) async throws -> IOSRemoteSubmissionIntent? {
        guard let intent = try store.remoteSubmissionIntent(conversationID: conversationID) else { return nil }
        guard !cancel || expectedIdentity == intent.identity else { throw IOSApplicationRuntimeError.rejected("Cancellation submission changed before dispatch") }
        guard intent.identity.source_host_id == provider.journalSourceHostID, intent.identity.client_id == provider.observationClientID else {
            throw IOSApplicationRuntimeError.rejected("Pending submission belongs to a different paired Host")
        }
        guard let digest = intent.request_digest else { return cancel ? try store.abandonPreparedSubmission(intent.identity) : intent }
        guard let receipt = try await provider.submissionReceipt(identity: intent.identity, digest: digest, cancel: cancel) else {
            return cancel ? try store.abandonPreparedSubmission(intent.identity) : intent
        }
        let accepted = try store.acceptRemoteSubmissionReceipt(receipt)
        if cancel, accepted.phase == "admitted" { try await provider.cancelHostGeneration(identity: intent.identity) }
        return accepted
    }

    public func cancelPendingRemoteSubmission() {
        if !isConversationExecution { selectedExecution?.cancelPendingRemoteSubmission(); return }
        guard let conversationID = currentConversationId, let store = container.conversationStore as? any ConversationRemoteTurnStore,
              let intent = try? store.remoteSubmissionIntent(conversationID: conversationID.uuidString) else {
            remoteSubmissionPending = false; remoteObservationUnresolved = false; remoteRunObservationError = nil; return
        }
        guard let provider = resolveWebProvider(conversationIDs: [conversationID.uuidString]) else {
            _ = try? store.abandonPreparedSubmission(intent.identity)
            remoteSubmissionPending = false; remoteObservationUnresolved = false; remoteRunObservationError = nil
            if case .error = processingState { processingState = .idle }
            return
        }
        Task { [weak self] in
            guard let self else { return }
            do {
                let result = try await self.refreshRemoteSubmission(provider: provider, store: store, conversationID: conversationID.uuidString, cancel: true, expectedIdentity: intent.identity)
                guard self.currentConversationId == conversationID else { return }
                if result == nil || ["cancelled", "rejected", "admitted"].contains(result?.phase ?? "") {
                    self.remoteSubmissionPending = false; self.remoteObservationUnresolved = false; self.remoteRunObservationError = nil
                    if result?.phase != "admitted" { self.processingState = .idle }
                }
                await self.restoreRemoteJournalIfNeeded()
            } catch {
                guard self.currentConversationId == conversationID else { return }
                if self.observedRemoteRun == nil, (try? store.abandonPreparedSubmission(intent.identity)) != nil {
                    self.remoteSubmissionPending = false; self.remoteObservationUnresolved = false; self.remoteRunObservationError = nil
                    if case .error = self.processingState { self.processingState = .idle }
                } else {
                    self.remoteRunObservationError = error.localizedDescription
                }
            }
        }
    }

    public func resumeObservedRemoteRun() {
        if !isConversationExecution { selectedExecution?.resumeObservedRemoteRun(); return }
        guard remoteResumeTask == nil, let run = observedRemoteRun, remoteRunNeedsResume,
              run.recovery == "resume_required", run.worker.state == "absent",
              let conversationID = currentConversationId, run.conversation_id == conversationID.uuidString,
              let provider = resolveWebProvider(conversationIDs: [conversationID.uuidString]),
              let store = container.conversationStore as? any ConversationRemoteTurnStore else { return }
        let generation = activeGenerationId
        remoteRunObserver.cancel(); remoteRunNeedsResume = false
        observeRemoteAgentTasks(conversationId: conversationID.uuidString)
        let resumeID = UUID(); remoteResumeID = resumeID
        remoteResumeTask = Task { [weak self] in
            guard let self else { return }
            defer {
                if self.remoteResumeID == resumeID {
                    self.remoteResumeTask = nil; self.remoteResumeID = nil
                    if self.currentConversationId == conversationID, self.activeGenerationId == generation {
                        self.startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
                    }
                }
            }
            do {
                let consumer = try IOSAssistantJournalConsumer(provider: provider, store: store, conversationID: run.conversation_id, runID: run.run_id, assistantID: run.assistant_message_id)
                for try await event in provider.resumeObservedRun(run) {
                    guard self.remoteResumeID == resumeID, self.currentConversationId == conversationID, self.activeGenerationId == generation else { throw CancellationError() }
                    switch event {
                    case .assistantJournalCommitted(let raw): try await consumer.receiveHint(raw, terminal: false)
                    case .assistantRunTerminalSealed(let raw): try await consumer.receiveHint(raw, terminal: true)
                    case .permissionRequest(let request, _), .delegatedPermissionRequest(let request):
                        guard request.hostId == provider.journalSourceHostID, request.clientId == provider.observationClientID,
                              request.sessionId == run.conversation_id, request.canonicalRunID == run.run_id,
                              request.protocolVersion == WebAgentProvider.hostPermissionProtocolVersion,
                              request.nonce?.isEmpty == false, let expiry = request.expiresAt,
                              expiry >= Int64(Date().timeIntervalSince1970) else {
                            throw IOSApplicationRuntimeError.rejected("Resumed permission owner mismatch")
                        }
                        self.startHostPermissionInteraction(
                            request, conversationId: conversationID,
                            isCurrent: { self.remoteResumeID == resumeID && self.currentConversationId == conversationID && self.activeGenerationId == generation },
                            send: { try await provider.submitHostPermissionDecision($0) }, onSubmitted: { _ in }
                        )
                    case .error(let message): throw IOSApplicationRuntimeError.rejected(message)
                    default: break
                    }
                    guard self.remoteResumeID == resumeID, self.currentConversationId == conversationID, self.activeGenerationId == generation else { throw CancellationError() }
                    await self.refreshRemoteJournalPresentation(consumer, forceWindow: consumer.terminalStatus != nil)
                }
            } catch {
                if self.remoteResumeID == resumeID, self.currentConversationId == conversationID, self.activeGenerationId == generation {
                    self.remoteRunObservationError = error.localizedDescription
                }
            }
        }
    }
}

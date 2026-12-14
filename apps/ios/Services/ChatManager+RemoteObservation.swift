// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Remote run observation, cold-start/active run restoration, embedded child recovery, and V2 UI/question handling for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    func taskProjectionHasSameOwners(_ projection: AgentCoreTaskProjection,
        previous: AgentCoreTaskProjection) -> Bool {
        guard Set(projection.order).count == projection.order.count,
              Set(projection.order) == Set(projection.tasks.keys) else { return false }
        let sessions = Set(previous.tasks.values.map(\.ownerSessionId))
        return projection.tasks.values.allSatisfy { task in
            guard task.isValid, sessions.isEmpty || sessions.contains(task.ownerSessionId) else { return false }
            guard let old = previous.tasks[task.id] else { return true }
            return old.ownerSessionId == task.ownerSessionId && old.ownerTurnId == task.ownerTurnId
        }
    }

    /// Cold/idle observation consumes only Core's receipt-backed terminal
    /// inbox. An active coordinator delivers the same events through its driver.
    func refreshIdleLocalTasks() {
        guard isConversationExecution, let conversation = currentConversationId,
              selectedModelInfo?.isWebBackend != true,
              !messageInFlight, deviceAgentCoordinator == nil else { return }
        let runtime = container.applicationRuntime
        let logger = self.logger
        let conversationID = conversation
        let conversationIDString = conversation.uuidString
        Task.detached(priority: .utility) { [weak self] in
            do {
                let consumer = "ios-task-view:\(UUID().uuidString.lowercased())"
                while try runtime.executeAgentCommand(.object([
                    "type": .string("apply_pending_task_notice"), "conversation_id": .string(conversationIDString),
                    "consumer_id": .string(consumer), "now_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000)),
                ])) != .null {}
            } catch {
                logger.log(.warn, "ChatManager", "Task notice delivery remains pending; inspection is still read-only")
            }
            // Delivery can require an executable parent Host. Reading already
            // committed task facts must remain available when that Host is unavailable.
            do {
                // A newly-created conversation has no execution checkpoint yet.
                guard let read = try? runtime.executeAgentCommand(.object([
                    "type": .string("load_conversation_task_projection_v1"), "conversation_id": .string(conversationIDString),
                ])), let fields = read.objectFields, let core = fields["core_session_id"]?.stringScalar,
                      let value = fields["task_projection"] else { return }
                let tasks = try JSONDecoder().decode(AgentCoreTaskProjection.self, from: JSONEncoder().encode(value))
                var reducer = AgentCoreTaskProjectionReducer()
                guard reducer.restore(tasks, expectedSessionId: core) == .applied else { return }
                await MainActor.run { [weak self] in
                    guard let self,
                          self.isConversationExecution,
                          self.currentConversationId == conversationID,
                          self.selectedModelInfo?.isWebBackend != true,
                          !self.messageInFlight,
                          self.deviceAgentCoordinator == nil,
                          self.taskProjectionHasSameOwners(tasks, previous: self.agentTaskProjection),
                          tasks.revision >= self.agentTaskProjection.revision else { return }
                    self.agentTaskProjection = tasks
                }
            } catch {
                logger.log(.warn, "ChatManager", "Local task result observation remains pending",
                    metadata: ["error": error.localizedDescription])
            }
        }
    }

    func taskProviderIsCurrent(_ provider: WebAgentProvider, conversationID: String) -> Bool {
        guard let pinned = remoteSubmissionProviders[conversationID],
              let host = provider.journalSourceHostID else { return false }
        return pinned.journalSourceHostID == host && pinned.observationClientID == provider.observationClientID
    }

    public func cancelAgentTask(_ taskId: String, parentRunID: String) {
        if !isConversationExecution { selectedExecution?.cancelAgentTask(taskId, parentRunID: parentRunID); return }
        guard let conversation = currentConversationId, agentTaskProjection.tasks[taskId]?.isValid == true else { return }
        let conversationId = conversation.uuidString
        let generation = activeGenerationId
        if let provider = remoteSubmissionProviders[conversationId] {
            Task { [weak self] in
                guard let self, self.currentConversationId == conversation, self.activeGenerationId == generation,
                      self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
                do {
                    _ = try await provider.cancelHostTask(conversationId: conversationId, parentRunId: parentRunID, taskId: taskId)
                    guard !Task.isCancelled, self.currentConversationId == conversation, self.activeGenerationId == generation,
                          self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
                    // A durable cancellation request is not child termination.
                    // The owner-scoped journal subscription supplies task state.
                    self.observeRemoteAgentTasks(conversationId: conversationId)
                } catch {
                    self.logger.log(.error, "ChatManager", "Failed to cancel remote Core task",
                        metadata: ["taskId": taskId, "error": error.localizedDescription])
                }
            }
            return
        }
        // An unpinned cold remote session must recover its Host owner first.
        let saved = try? container.conversationStore?.getConversation(conversationId: conversation)
        guard saved?.selectedModelInfo?.isWebBackend != true,
              observedRemoteRun == nil, !remoteObservationUnresolved,
              let coordinator = deviceAgentCoordinator else { return }
        Task { [weak self] in
            guard let self, self.currentConversationId == conversation, self.activeGenerationId == generation,
                  self.deviceAgentCoordinator === coordinator else { return }
            do { try await coordinator.cancelTask(taskId) }
            catch { self.logger.log(.error, "ChatManager", "Failed to cancel Core task",
                metadata: ["taskId": taskId, "error": error.localizedDescription]) }
        }
    }

    public func sendAgentTaskGuidance(_ taskId: String, parentRunID: String, message: String) {
        if !isConversationExecution { selectedExecution?.sendAgentTaskGuidance(taskId, parentRunID: parentRunID, message: message); return }
        let content = message.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !content.isEmpty, let conversation = currentConversationId,
              agentTaskProjection.tasks[taskId]?.isValid == true else { return }
        let conversationId = conversation.uuidString
        let generation = activeGenerationId
        if let provider = remoteSubmissionProviders[conversationId] {
            guard !parentRunID.isEmpty else { return }
            Task { [weak self] in
                guard let self, self.currentConversationId == conversation, self.activeGenerationId == generation,
                      self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
                do {
                    _ = try await provider.submitHostTaskGuidance(
                        conversationId: conversationId, parentRunId: parentRunID, taskId: taskId, message: content)
                    guard !Task.isCancelled, self.currentConversationId == conversation, self.activeGenerationId == generation,
                          self.taskProviderIsCurrent(provider, conversationID: conversationId) else { return }
                    self.observeRemoteAgentTasks(conversationId: conversationId)
                } catch {
                    self.logger.log(.error, "ChatManager", "Failed to guide remote Core task",
                        metadata: ["taskId": taskId, "error": error.localizedDescription])
                }
            }
            return
        }
        let saved = try? container.conversationStore?.getConversation(conversationId: conversation)
        guard saved?.selectedModelInfo?.isWebBackend != true,
              observedRemoteRun == nil, !remoteObservationUnresolved,
              let coordinator = deviceAgentCoordinator else { return }
        Task { [weak self] in
            guard let self, self.currentConversationId == conversation, self.activeGenerationId == generation,
                  self.deviceAgentCoordinator === coordinator else { return }
            do { try await coordinator.sendTaskGuidance(taskId, content: content) }
            catch { self.logger.log(.error, "ChatManager", "Failed to guide Core task",
                metadata: ["taskId": taskId, "error": error.localizedDescription]) }
        }
    }

    func observeRemoteAgentTasks(conversationId: String) {
        guard currentConversationId?.uuidString == conversationId,
              let provider = remoteSubmissionProviders[conversationId], let hostID = provider.journalSourceHostID else { return }
        let generation = activeGenerationId
        // A same-conversation submission may have a new lifecycle generation.
        // Retain its cursor, but replace the captured owner fence before attaching.
        remoteTaskObservation.start(conversationID: conversationId, hostID: hostID,
            clientID: provider.observationClientID, runGeneration: generation) { [weak self] observation in
            guard let self else { return }
            let isCurrent = {
                self.currentConversationId?.uuidString == conversationId && self.activeGenerationId == generation
                    && self.taskProviderIsCurrent(provider, conversationID: conversationId)
            }
            var retryDelayNanoseconds: UInt64 = 500_000_000
            while !Task.isCancelled {
                guard isCurrent() else { break }
                if let parentRunId = self.observedRemoteRun?.run_id {
                    do { try await provider.recoverHostTaskGuidance(conversationId: conversationId, parentRunId: parentRunId) }
                    catch { self.logger.log(.warn, "ChatManager", "Task guidance remains unconfirmed",
                        metadata: ["conversationId": conversationId, "error": error.localizedDescription]) }
                }
                let stream = provider.taskProjectionEvents(conversationId: conversationId, afterCursor: observation.cursor)
                do {
                    for try await event in stream {
                        guard !Task.isCancelled, isCurrent(), event.conversationId == conversationId else { return }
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
                    let hasRunningSummary = observation.latestEvent?.items?.contains { $0.kind == "subagent" && $0.status == "running" } == true
                    if !hasActiveTask && !hasRunningSummary && !self.processingState.blocksInput { break }
                    // A short response (for example a removed Host session) must not spin.
                    try await Task.sleep(nanoseconds: retryDelayNanoseconds)
                } catch is CancellationError { break }
                catch {
                    guard isCurrent() else { break }
                    guard !Task.isCancelled else { break }
                    guard IOSRemoteTaskObservation.canRetry(error) else {
                        self.logger.log(.warn, "ChatManager", "Remote task observation ended", metadata: [
                            "conversationId": conversationId, "error": error.localizedDescription,
                        ])
                        break
                    }
                    self.logger.log(.warn, "ChatManager", "Remote task observation reconnecting", metadata: [
                        "conversationId": conversationId, "cursor": String(observation.cursor),
                        "error": error.localizedDescription,
                    ])
                    try? await Task.sleep(nanoseconds: retryDelayNanoseconds)
                    retryDelayNanoseconds = min(retryDelayNanoseconds * 2, 4_000_000_000)
                }
            }
        }
    }

    func upsertV2UiSurface(_ snapshot: AgentCoreJSONValue) {
        var surfaceID: String?
        var isDeleted = false
        if case .object(let root) = snapshot {
            if case .string(let phase)? = root["phase"], phase.lowercased() == "deleted" {
                isDeleted = true
            }
            if case .string(let sid)? = root["surface_id"], !sid.isEmpty {
                surfaceID = sid
            } else if case .object(let identity)? = root["identity"],
                      case .string(let sid)? = identity["surface_id"],
                      !sid.isEmpty {
                surfaceID = sid
            }
        }
        guard let surfaceID else {
            if !isDeleted { v2UiSurfaces.append(snapshot) }
            return
        }
        if let index = v2UiSurfaces.firstIndex(where: { existing in
            if case .object(let root) = existing {
                if case .string(let sid)? = root["surface_id"], sid == surfaceID {
                    return true
                }
                if case .object(let identity)? = root["identity"],
                   case .string(let sid)? = identity["surface_id"],
                   sid == surfaceID {
                    return true
                }
            }
            return false
        }) {
            if isDeleted {
                v2UiSurfaces.remove(at: index)
            } else {
                v2UiSurfaces[index] = snapshot
            }
        } else if !isDeleted {
            v2UiSurfaces.append(snapshot)
        }
    }

    public func dismissV2CompactionSummary() {
        if !isConversationExecution, let selectedExecution {
            selectedExecution.dismissV2CompactionSummary()
            return
        }
        v2CompactionSummary = nil
    }

    public func respondToV2UserQuestion(requestID: String, answer: String?) async throws {
        if !isConversationExecution, let selectedExecution {
            try await selectedExecution.respondToV2UserQuestion(requestID: requestID, answer: answer)
            return
        }
        if let continuation = coreAgentUserQuestionContinuations.removeValue(forKey: requestID) {
            removePendingV2UserQuestion(requestID: requestID)
            continuation.resume(returning: answer)
            return
        }
        let existingIndex = pendingV2UserQuestions.firstIndex(where: { $0.requestID == requestID })
        let existingPrompt = existingIndex.map { pendingV2UserQuestions[$0] }
        let fallbackConversationID = existingPrompt?.conversationID
            ?? currentConversationId?.uuidString
        let targetConversationID = v2SessionID ?? fallbackConversationID
        guard let targetConversationID, !targetConversationID.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("No active conversation for user question")
        }
        let provider = remoteSubmissionProviders[targetConversationID]
            ?? fallbackConversationID.flatMap { remoteSubmissionProviders[$0] }
            ?? currentConversationId.flatMap { remoteSubmissionProviders[$0.uuidString] }
            ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        guard let provider else {
            throw IOSApplicationRuntimeError.rejected("No paired Web Agent Host provider available")
        }
        let requestGeneration = activeGenerationId
        removePendingV2UserQuestion(requestID: requestID)
        do {
            try await provider.v2RespondUserInput(
                conversationID: targetConversationID,
                requestID: requestID,
                answer: answer
            )
        } catch {
            if activeGenerationId == requestGeneration,
               let existingPrompt,
               !pendingV2UserQuestions.contains(where: { $0.requestID == requestID }) {
                let insertIndex = min(existingIndex ?? 0, pendingV2UserQuestions.count)
                pendingV2UserQuestions.insert(existingPrompt, at: insertIndex)
            }
            throw error
        }
    }

    @discardableResult
    public func submitV2UIInteraction(conversationId: String, interaction: [String: Any]) async throws -> [String: Any] {
        if !isConversationExecution, let selectedExecution {
            return try await selectedExecution.submitV2UIInteraction(
                conversationId: conversationId,
                interaction: interaction
            )
        }
        let targetConversationID = conversationId.isEmpty ? (v2SessionID ?? conversationId) : conversationId
        let provider = remoteSubmissionProviders[targetConversationID]
            ?? remoteSubmissionProviders[conversationId]
            ?? currentConversationId.flatMap { remoteSubmissionProviders[$0.uuidString] }
            ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        guard let provider else {
            throw IOSApplicationRuntimeError.rejected("No paired Web Agent Host provider available")
        }
        let result = try await provider.v2SubmitUiInteraction(
            conversationId: targetConversationID,
            interaction: interaction
        )
        let status = (result["status"] as? String)?.lowercased()
        if status == "committed" {
            if let rawSnapshot = result["snapshot"],
               let snapshot = WebAgentProvider.coreJSONValue(from: rawSnapshot) {
                upsertV2UiSurface(snapshot)
            }
            let actionId = ((result["actionId"] as? String)
                ?? (result["action_id"] as? String)
                ?? ((result["receipt"] as? [String: Any])?["action_id"] as? String)
                ?? (interaction["action_id"] as? String)
                ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
            if !actionId.isEmpty && !processingState.blocksInput && !messageInFlight {
                let summary = ((result["summary"] as? String) ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
                let followUpText = summary.isEmpty ? actionId : summary
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    do {
                        _ = try await self.processMessage(
                            followUpText,
                            displayMessage: followUpText,
                            inputOrigin: .interactiveUser
                        )
                    } catch {
                        self.logger.log(.warn, "ChatManager", "A2UI follow-up turn failed", metadata: [
                            "actionId": actionId,
                            "error": error.localizedDescription,
                        ])
                    }
                }
            }
        }
        return result
    }

    func hydrateV2UiSurfacesIfNeeded(conversationID: UUID) async {
        if !isConversationExecution, let selectedExecution {
            await selectedExecution.hydrateV2UiSurfacesIfNeeded(conversationID: conversationID)
            return
        }
        guard currentConversationId == conversationID else { return }
        guard !processingState.blocksInput else { return }
        let targetConversationID = v2SessionID ?? conversationID.uuidString
        let provider = remoteSubmissionProviders[targetConversationID]
            ?? remoteSubmissionProviders[conversationID.uuidString]
            ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        guard let provider else { return }
        do {
            let surfaces = try await provider.v2ListUiSurfaces(conversationId: targetConversationID)
            guard currentConversationId == conversationID else { return }
            for surface in surfaces {
                upsertV2UiSurface(surface)
            }
        } catch {
            logger.log(.debug, "ChatManager", "Failed to hydrate v2 UI surfaces", metadata: [
                "conversationId": targetConversationID,
                "error": error.localizedDescription,
            ])
        }
    }


    /// Core supplies due work and the next lease/retry wake. This owns only
    /// native executors and a timer; it does not choose task states or claims.
    func recoverEmbeddedChildTasks() async {
        guard !isConversationExecution else { return }
        guard !inspectingEmbeddedChildWake else { embeddedChildWakeRequested = true; return }
        inspectingEmbeddedChildWake = true
        defer {
            inspectingEmbeddedChildWake = false
            if embeddedChildWakeRequested {
                embeddedChildWakeRequested = false
                Task { [weak self] in await self?.recoverEmbeddedChildTasks() }
            }
        }
        embeddedChildWakeTask?.cancel()
        embeddedChildWakeTask = nil
        let runtime = container.applicationRuntime
        do {
            let now = Int64(Date().timeIntervalSince1970 * 1_000)
            let plan = try await Task.detached {
                try runtime.executeAgentCommand(.object(["type": .string("load_mobile_task_wake_plan"), "now_ms": .signedInteger(now)]))
            }.value
            guard let fields = plan.objectFields, case .array(let candidates)? = fields["candidates"] else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            for candidate in candidates {
                do { try await recoverEmbeddedChild(candidate, runtime: runtime) }
                catch { logger.log(.warn, "ChatManager", "Embedded task recovery remains unconfirmed", metadata: ["error": error.localizedDescription]) }
            }
            let after = candidates.isEmpty ? plan : try await Task.detached {
                try runtime.executeAgentCommand(.object(["type": .string("load_mobile_task_wake_plan"),
                    "now_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1_000))]))
            }.value
            guard let afterFields = after.objectFields else { throw IOSApplicationRuntimeError.invalidResponse }
            for execution in conversationExecutions.values { execution.refreshIdleLocalTasks() }
            if let next = Self.embeddedInteger(afterFields["next_wake_at_ms"]) {
                let delay = max(0, next - Int64(Date().timeIntervalSince1970 * 1_000))
                embeddedChildWakeTask = Task { [weak self] in
                    do { try await Task.sleep(for: .milliseconds(delay)) } catch { return }
                    await self?.recoverEmbeddedChildTasks()
                }
            }
        } catch { logger.log(.warn, "ChatManager", "Embedded task wake plan unavailable", metadata: ["error": error.localizedDescription]) }
    }

    static func embeddedInteger(_ value: AgentCoreJSONValue?) -> Int64? {
        guard let value, let data = try? JSONEncoder().encode(value) else { return nil }
        return try? JSONDecoder().decode(Int64.self, from: data)
    }

    func recoverEmbeddedChild(_ candidate: AgentCoreJSONValue, runtime: IOSApplicationRuntime) async throws {
        guard let fields = candidate.objectFields, let taskID = fields["task_id"]?.stringScalar,
              let parent = fields["parent_conversation_id"]?.stringScalar,
              let child = fields["child_conversation_id"]?.stringScalar,
              let parentUUID = UUID(uuidString: parent),
              let owner = ensureExecutionForConversation(parentUUID),
              let invocationValue = fields["parent_invocation"], let exactFields = invocationValue.objectFields,
              let runID = exactFields["run_id"]?.stringScalar,
              let assistant = exactFields["assistant_message_id"]?.stringScalar,
              let config = fields["parent_config"]?.objectFields else { throw IOSApplicationRuntimeError.invalidResponse }
        let frozen = try IOSCanonicalAgentApplication.decodeExactRunInvocation(invocationValue,
            conversationID: parent, runID: runID, assistantMessageID: assistant)
        let host: IOSLocalTaskHost
        if let existing = embeddedChildHosts[runID] { host = existing }
        else {
            let model = try IOSPreparedRunModel.recover(frozen, using: runtime)
            let invocation = try model.prepareHostInvocation()
            guard let coreSessionID = frozen.coreSessionID else { throw IOSApplicationRuntimeError.invalidResponse }
            let policy = try AgentCoreToolCatalog.prepareBoundPlan(for: .deviceLocal,
                expectedIdentity: .init(hostId: "ios-local", clientId: Bundle.main.bundleIdentifier ?? "nola-ios", sessionId: coreSessionID),
                isForeground: UIApplication.shared.applicationState == .active,
                scopedGrants: agentCorePermissionBroker.scopedGrants, applicationRuntime: runtime,
                includeExpertTasks: try IOSExpertTaskTargetFactory.isMainContext(runtime: runtime, conversationID: parent))
            // Child authority/config remains the Core-admitted frozen candidate.
            // This small native transport config never starts a parent Run.
            let transport = AgentCoreRuntimeConfig(hostId: "ios-local", model: model.modelName,
                contextWindowTokens: Self.embeddedInteger(frozen.contextBudget.objectFields?["context_window_tokens"]).flatMap(Int.init(exactly:)),
                reservedOutputTokens: Self.embeddedInteger(frozen.contextBudget.objectFields?["reserved_output_tokens"]).flatMap(Int.init(exactly:)) ?? 0,
                grantedCapabilities: [])
            guard let dependencies = config["turn_identity"]?.objectFields?["host_dependencies"] else {
                throw IOSApplicationRuntimeError.rejected("Frozen child Host dependencies are unavailable")
            }
            _ = try IOSPreparedHostInvocation.decodeSkillIdentity(dependencies)
            host = IOSLocalTaskHost(store: runtime, modelClient: TextAgentModelClient(client: model.client),
                invocation: invocation, toolPlan: policy, hostExecutor: owner.agentCoreHostExecutor, config: transport,
                childPermissionEvents: { [weak owner] event in await owner?.applyChildPermissionEvent(event) },
                stateChanged: { [weak self] in await self?.recoverEmbeddedChildTasks() }, dependencies: dependencies,
                expertTargetConfiguration: { [weak self] material in
                    guard let self else { throw IOSApplicationRuntimeError.applicationUnavailable }
                    return try await self.expertTaskTargetConfiguration(material)
                })
            embeddedChildHosts[runID] = host
        }
        try await host.wake(.object(["task": .object(["id": .string(taskID),
            "owner_session_id": .string(parent), "child_session_id": .string(child)])]))
    }

    static func coldStartConversation(
        from conversations: [Conversation],
        fallbackModel: ModelInfo?,
        activeRun: (UUID) -> IOSConversationProjectionV1.RunActivity?
    ) -> Conversation? {
        let ordered = conversations.filter(\.appearsInOrdinaryHistory).sorted { $0.lastActiveAt > $1.lastActiveAt }
        let waiting = ordered.first { conversation in
            let model = conversation.selectedModelInfo
            guard model?.isWebBackend != true,
                  let run = activeRun(conversation.id),
                  run.state == .waitingForPermission else { return false }
            return !run.runID.isEmpty
        }
        return waiting ?? ordered.first
    }

    /// Reattaches the UI to the exact durable local Run after process death.
    /// Core decides recovery eligibility and successor work; selecting the
    /// conversation never creates a replacement turn.
    func restoreActiveLocalRunIfNeeded() async {
        if !isConversationExecution { await selectedExecution?.restoreActiveLocalRunIfNeeded(); return }
        await discoverUnknownEffectRecovery()
        if unknownEffectRecoveryChecking || unknownEffectRecovery != nil || unknownEffectRecoveryError != nil
            || unknownEffectPendingConversationID != nil { return }
        await restoreRemoteJournalIfNeeded()
        guard deviceAgentCoordinator == nil,
              let conversationID = currentConversationId,
              let conversation = try? container.conversationStore?.getConversation(conversationId: conversationID),
              conversation.selectedModelInfo?.isWebBackend != true,
              let projection = try? container.applicationRuntime.loadConversationProjectionV1(
                id: conversationID.uuidString
              ) else { return }
        if projection.activeRun == nil {
            // A prior process may have ACKed a UI input into the checkpoint.
            // Use the same Core successor admission before checking external FIFO.
            queuedSuccessorReady = true
            scheduleQueuedSuccessorIfReady()
            return
        }
        guard let runID = projection.activeRun?.runID,
              let canonicalIdentity = try? IOSCanonicalAgentApplication.recoveryIdentity(
                store: container.applicationRuntime, conversationID: conversationID.uuidString,
                expectedRunID: runID) else { return }
        let recoveryFence = IOSRecoveryObservationFence(conversationID: conversationID,
            generation: activeGenerationId)
        let session = conversationID.uuidString
        do {
            let application = IOSCanonicalAgentApplication(
                store: container.applicationRuntime,
                descriptor: .init(conversationID: session, conversationTitle: conversation.title ?? "",
                    identity: canonicalIdentity, userText: "", userContentJSON: nil, contextCheckpointID: nil))
            let frozen = try application.loadExactRunInvocation()
            guard let coreSession = frozen.coreSessionID else { throw DeviceAgentCoordinatorError.invalidTransition }
            let recoveryRuntime = container.applicationRuntime
            let restoredModel = try IOSPreparedRunModel.recover(frozen, using: recoveryRuntime)
            let restoredInvocation = try restoredModel.prepareHostInvocation()
            let identity = AgentCoreExpectedIdentity(hostId: "ios-local",
                clientId: Bundle.main.bundleIdentifier ?? "nola-ios", sessionId: coreSession)
            let toolPlan = try AgentCoreToolCatalog.prepareBoundPlan(
                for: .deviceLocal,
                expectedIdentity: identity,
                isForeground: UIApplication.shared.applicationState == .active,
                scopedGrants: agentCorePermissionBroker.scopedGrants, applicationRuntime: recoveryRuntime,
                includeExpertTasks: try IOSExpertTaskTargetFactory.isMainContext(runtime: recoveryRuntime, conversationID: frozen.conversationID)
            )
            let frozenSkillIdentity = try application.loadFrozenSkillIdentity(frozen)
            let enabledSkills = try IOSPreparedHostInvocation.decodeSkillIdentity(frozenSkillIdentity)
            await agentCoreHostExecutor.acquireAgentSession(sessionId: coreSession)
            defer { Task { await agentCoreHostExecutor.releaseAgentSession(sessionId: coreSession) } }
            guard recoveryFence.accepts(conversationID: currentConversationId,
                generation: activeGenerationId, coordinatorIsAvailable: deviceAgentCoordinator == nil) else { return }
            await agentCoreHostExecutor.installSkillSnapshot(enabledSkills, sessionId: coreSession)
            guard recoveryFence.accepts(conversationID: currentConversationId,
                generation: activeGenerationId, coordinatorIsAvailable: deviceAgentCoordinator == nil) else { return }
            let restoredModelClient: TextAgentModelClient
            if let capability = restoredModel.frozenModelCapability {
                restoredModelClient = try TextAgentModelClient(client: restoredModel.client, frozenModelCapability: capability)
            } else {
                restoredModelClient = TextAgentModelClient(client: restoredModel.client)
            }
            let coordinator = DeviceAgentCoordinator(
                modelClient: restoredModelClient,
                childPermissionEvents: { [weak self] event in await self?.applyChildPermissionEvent(event) },
                childTaskStateChanged: { [weak self] in await self?.container.chatManager.recoverEmbeddedChildTasks() },
                delegationSettings: try restoredModel.mobileDelegationSettings(
                    projectRoot: container.applicationRuntime.databaseURL.deletingLastPathComponent().path,
                    conversationID: frozen.conversationID, using: recoveryRuntime),
                hostExecutor: agentCoreHostExecutor,
                toolPlan: toolPlan,
                modelSupportsToolCalls: restoredModel.supportsToolCalls,
                canonicalApplication: application,
                preparedHostInvocation: restoredInvocation,
                recoveryPreparation: { current in
                    guard current.hasSameFrozenInvocation(as: frozen) else { throw DeviceAgentCoordinatorError.invalidTransition }
                    try await MainActor.run {
                        let revalidated = try IOSPreparedRunModel.recover(current, using: recoveryRuntime).prepareHostInvocation()
                        guard revalidated.route == restoredInvocation.route,
                              revalidated.generation == restoredInvocation.generation,
                              revalidated.outputAdmission == restoredInvocation.outputAdmission else {
                            throw DeviceAgentCoordinatorError.invalidTransition
                        }
                    }
                },
                hostDependencyIdentity: frozenSkillIdentity,
                expertTargetConfiguration: { [weak self] material in
                guard let self else { throw IOSApplicationRuntimeError.applicationUnavailable }
                return try await self.expertTaskTargetConfiguration(material)
            }
            )
            beginAgentTrace(conversationId: conversationID,
                assistantMessageID: canonicalIdentity.assistantMessageID)
            deviceAgentCoordinator = coordinator
            processingState = .streaming(progress: 0)
            observeCommittedAssistant(
                conversationID: session, assistantMessageID: canonicalIdentity.assistantMessageID,
                generation: recoveryFence.generation
            )
            let recoveryOwner = committedAssistantOwner
            defer {
                if deviceAgentCoordinator === coordinator { deviceAgentCoordinator = nil }
                if currentConversationId == conversationID,
                   activeGenerationId == recoveryFence.generation,
                   processingState.blocksInput {
                    processingState = .idle
                }
            }
            let stream = await coordinator.recoverExactRun(
                sessionId: coreSession,
                config: AgentCoreRuntimeConfig(
                    platform: .ios,
                    executionMode: .deviceLocal,
                    model: restoredModel.modelName,
                    maxIterations: 0,
                    contextWindowTokens: restoredModel.parameters.maxContextLength,
                    reservedOutputTokens: restoredModel.parameters.maxOutputTokens,
                    permissionProfile: conversation.permissionMode
                )
            )
            var journalScope = IOSLocalJournalPublicationScope(conversationID: session, runID: frozen.runID)
            for try await event in stream {
                guard deviceAgentCoordinator === coordinator,
                      committedAssistantOwner == recoveryOwner,
                      recoveryOwner?.generation == activeGenerationId else { return }
                try await applyRecoveredDeviceAgentEvent(event, conversationID: session,
                    journalScope: &journalScope, generation: recoveryFence.generation)
            }
            Task { [weak self] in self?.wakeLocalGoal() }
        } catch {
            if !(error is CancellationError), currentConversationId == conversationID,
               activeGenerationId == recoveryFence.generation {
                processingState = .error(error.localizedDescription)
                if error as? IOSCanonicalAgentApplicationError == .recoveryDecisionRequired {
                    // The recovery driver has retired before this catch. Core
                    // may have classified a vanished worker after our initial
                    // inspection, so observe its decision again now. This only
                    // presents the existing user-controlled recovery surface.
                    await discoverUnknownEffectRecovery()
                }
            }
            logger.log(.warn, "ChatManager", "Could not restore active local Run", metadata: [
                "conversationId": session,
                "error": error.localizedDescription,
            ])
        }
    }

    @discardableResult
    func restoreRemoteJournalIfNeeded() async -> Bool {
        if !isConversationExecution { return await selectedExecution?.restoreRemoteJournalIfNeeded() ?? false }
        guard remoteObservationForeground, remoteStreamGeneration == nil,
              deviceAgentCoordinator == nil, let conversationID = currentConversationId,
              conversationID != knownUnsubmittedConversationID,
              let conversation = try? container.conversationStore?.getConversation(conversationId: conversationID),
              conversation.selectedModelInfo?.isWebBackend == true,
              let provider = remoteSubmissionProviders[conversationID.uuidString]
                ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider,
              let store = container.conversationStore as? any ConversationRemoteTurnStore else { return false }
        remoteRecoveryGeneration &+= 1
        let recoveryGeneration = remoteRecoveryGeneration
        remoteObservationUnresolved = true
        var startedObservation = false
        defer {
            if !startedObservation, recoveryGeneration == remoteRecoveryGeneration {
                remoteObservationUnresolved = false
            }
        }
        // A foreground/reconnect boundary can resume an ACK read that failed
        // after the configuration commit; unchanged observer ticks cannot.
        permissionHydration[conversationID, default: .init()].invalidate(forgetSuccess: true)
        refreshPermissionOwnerProjection(conversationID: conversationID)
        let fence = IOSRecoveryObservationFence(conversationID: conversationID, generation: activeGenerationId)
        do {
            struct ActiveRun: Decodable { let run_id: String; let assistant_message_id: String? }
            let raw = try store.executeRemoteJournalCommand(.object([
                "type": .string("active_run"), "conversation_id": .string(conversationID.uuidString),
            ]))
            let active = try JSONDecoder().decode(ActiveRun?.self, from: JSONEncoder().encode(raw))
            struct Window: Decodable { let assistant_journal_heads: [IOSAssistantJournalCursor] }
            struct Terminal: Decodable { let assistant_message_id: String }
            let windowValue = try store.executeRemoteJournalCommand(.object([
                "type": .string("load_conversation_projection_window_v1"),
                "conversation_id": .string(conversationID.uuidString),
                "before_ordinal": .null, "limit": .signedInteger(32), "content_byte_limit": .signedInteger(1024),
            ]))
            let window = try JSONDecoder().decode(Window.self, from: JSONEncoder().encode(windowValue))
            var owners: [(run: String, assistant: String)] = []
            if let active, let assistant = active.assistant_message_id { owners.append((active.run_id, assistant)) }
            var observed = Set(owners.map(\.run))
            for head in window.assistant_journal_heads where observed.insert(head.identity.run_id).inserted {
                let terminalValue = try store.executeRemoteJournalCommand(.object([
                    "type": .string("canonical_run_terminal"), "conversation_id": .string(conversationID.uuidString),
                    "run_id": .string(head.identity.run_id),
                ]))
                if let terminal = try JSONDecoder().decode(Terminal?.self, from: JSONEncoder().encode(terminalValue)) {
                    owners.append((head.identity.run_id, terminal.assistant_message_id))
                }
            }
            for owner in owners {
                try Task.checkCancellation()
                guard recoveryGeneration == remoteRecoveryGeneration else { return false }
                guard fence.accepts(conversationID: currentConversationId, generation: activeGenerationId,
                                    coordinatorIsAvailable: deviceAgentCoordinator == nil) else { return false }
                do {
                    let consumer = try IOSAssistantJournalConsumer(provider: provider, store: store,
                        conversationID: conversationID.uuidString, runID: owner.run, assistantID: owner.assistant)
                    try await consumer.recover()
                    guard recoveryGeneration == remoteRecoveryGeneration else { return false }
                    guard fence.accepts(conversationID: currentConversationId, generation: activeGenerationId,
                                        coordinatorIsAvailable: deviceAgentCoordinator == nil) else { return false }
                    await refreshRemoteJournalPresentation(consumer, forceWindow: true)
                } catch is CancellationError {
                    throw CancellationError()
                } catch {
                    // A visible window may contain Runs from another execution
                    // Host. Never relabel them or block independent owner recovery.
                    logger.log(.warn, "ChatManager", "Visible journal owner remains recoverable",
                               metadata: ["runId": owner.run, "error": error.localizedDescription])
                }
            }
            guard fence.accepts(conversationID: currentConversationId, generation: activeGenerationId,
                                coordinatorIsAvailable: deviceAgentCoordinator == nil) else { return false }
            if let active, let assistant = active.assistant_message_id {
                guard recoveryGeneration == remoteRecoveryGeneration else { return false }
                observeCommittedAssistant(conversationID: conversationID.uuidString, assistantMessageID: assistant, generation: activeGenerationId)
                refreshCommittedAssistant()
                applyCommittedJournalText()
            }
        } catch {
            logger.log(.warn, "ChatManager", "Remote journal remains recoverable", metadata: ["error": error.localizedDescription])
        }
        if recoveryGeneration == remoteRecoveryGeneration,
           fence.accepts(conversationID: currentConversationId, generation: activeGenerationId,
                         coordinatorIsAvailable: deviceAgentCoordinator == nil), remoteObservationForeground {
            startedObservation = startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
            return startedObservation
        }
        return false
    }

    @discardableResult
    func startRemoteRunObservation(provider: WebAgentProvider,
        store: any ConversationRemoteTurnStore, conversationID: UUID) -> Bool {
        guard remoteObservationForeground, remoteResumeTask == nil,
              let host = provider.journalSourceHostID else { return false }
        remoteSubmissionProviders[conversationID.uuidString] = provider
        // Terminal conversations have no active Run observation to deliver.
        // Task ownership is independently authenticated by the paired source.
        observeRemoteAgentTasks(conversationId: conversationID.uuidString)
        let generation = activeGenerationId
        let client = provider.observationClientID
        let isCurrent = { [weak self] in
            self?.currentConversationId == conversationID && self?.activeGenerationId == generation
                && self?.remoteObservationForeground == true
        }
        remoteObservationUnresolved = true
        remoteRunObservationError = nil
        processingState = .streaming(progress: 0)
        struct KnownRun: Decodable { let run_id: String; let assistant_message_id: String? }
        var known: KnownRun?
        do {
            let raw = try store.executeRemoteJournalCommand(.object([
                "type": .string("active_run"), "conversation_id": .string(conversationID.uuidString),
            ]))
            known = try JSONDecoder().decode(KnownRun?.self, from: JSONEncoder().encode(raw))
            if let known, known.assistant_message_id?.isEmpty != false {
                throw IOSApplicationRuntimeError.rejected("Known Host Run has no durable root assistant")
            }
        } catch {
            remoteRunObservationError = error.localizedDescription
            processingState = .error(error.localizedDescription)
            return false
        }
        var consumer: IOSAssistantJournalConsumer?
        remoteRunObserver.start(initial: observedRemoteRun, read: { previous in
            guard isCurrent() else { throw CancellationError() }
            if let intent = try store.remoteSubmissionIntent(conversationID: conversationID.uuidString), intent.phase != "admitted" {
                self.remoteSubmissionPending = true
                let refreshed = try await self.refreshRemoteSubmission(provider: provider, store: store,
                    conversationID: conversationID.uuidString, cancel: false)
                guard isCurrent() else { throw CancellationError() }
                if refreshed?.phase == "admitted", let identity = refreshed?.identity {
                    known = KnownRun(run_id: identity.submission_id, assistant_message_id: identity.assistant_message_id)
                    self.remoteSubmissionPending = false
                } else if refreshed?.phase == "cancelled" || refreshed?.phase == "rejected" {
                    self.remoteSubmissionPending = false
                    return nil
                } else {
                    let message = NSLocalizedString(
                        "chat.host.waiting_submission_confirmation",
                        value: "Waiting for the Host to confirm the original submission. You may cancel it without resending.",
                        comment: "Host has not yet confirmed the original submission"
                    )
                    throw NSError(domain: "Nola.RemoteSubmission", code: 1, userInfo: [NSLocalizedDescriptionKey: message])
                }
            }
            let result = try await provider.observeRun(.init(conversation: conversationID.uuidString,
                host: host, client: client, run: previous,
                expectedRunID: known?.run_id, assistantID: known?.assistant_message_id))
            if let known, previous == nil {
                guard result?.run_id == known.run_id, result?.assistant_message_id == known.assistant_message_id else {
                    throw IOSApplicationRuntimeError.rejected("Known Host Run disappeared or changed identity")
                }
            }
            try result?.validate(conversation: conversationID.uuidString, client: client, previous: previous)
            if let result {
                guard let receipt = result.submission_receipt else {
                    throw IOSApplicationRuntimeError.rejected("Observed Run has no registered source submission receipt")
                }
                guard receipt.identity.source_host_id == host, receipt.identity.client_id == client,
                      receipt.identity.conversation_id == result.conversation_id,
                      receipt.identity.submission_id == result.run_id,
                      receipt.identity.assistant_message_id == result.assistant_message_id,
                      receipt.phase == "admitted", receipt.admission?.identity == result.admission.identity else {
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
            self.observedRemoteRun = observation
            self.remoteObservationUnresolved = true
            if self.permissionObservedIdentity != observation.submission_receipt?.identity ||
                self.permissionObservedRecovery != observation.recovery {
                self.permissionObservedIdentity = observation.submission_receipt?.identity
                self.permissionObservedRecovery = observation.recovery
                self.refreshPermissionOwnerProjection(conversationID: conversationID)
            }
            self.activeHostConversationId = conversationID.uuidString
            if consumer == nil {
                consumer = try IOSAssistantJournalConsumer(provider: provider, store: store,
                    conversationID: conversationID.uuidString, runID: observation.run_id,
                    assistantID: observation.assistant_message_id)
            }
            guard let consumer else { return }
            try await consumer.recover(contextUsage: observation.context_usage)
            guard isCurrent() else { throw CancellationError() }
            self.refreshCommittedContextUsage(conversationID: conversationID)
            await self.refreshRemoteJournalPresentation(consumer, forceWindow: true)
            self.observeCommittedAssistant(conversationID: conversationID.uuidString,
                assistantMessageID: observation.assistant_message_id, generation: generation)
            self.refreshCommittedAssistant()
            self.applyCommittedJournalText()
            let permissions = try observation.permissionRequests(host: host, client: client,
                now: Int64(Date().timeIntervalSince1970))
            if !permissions.isEmpty {
                for request in permissions {
                    self.startHostPermissionInteraction(request, conversationId: conversationID,
                        isCurrent: isCurrent, send: { try await provider.submitHostPermissionDecision($0) },
                        onSubmitted: { _ in })
                }
            } else if self.pendingHostPermissionConversationId == conversationID {
                self.cancelHostPermissionInteraction()
            }
            self.remoteRunNeedsResume = observation.recovery == "resume_required"
            if observation.recovery == "terminal" {
                guard consumer.terminalStatus == observation.status else {
                    throw IOSApplicationRuntimeError.rejected("Run terminal publication is not yet received")
                }
                self.remoteObservationUnresolved = !observation.can_submit
                self.observedRemoteRun = nil
                if observation.can_submit {
                    self.processingState = consumer.terminalResult?.value.blockedFeedback.map(ChatProcessingState.error) ?? .completed
                    self.refreshPermissionOwnerProjection(conversationID: conversationID)
                    if let result = consumer.terminalResult,
                       result.value.kind == .answered || result.value.kind == .actionCompleted {
                        self.wakeRemoteUIQueue()
                    }
                }
                else {
                    // This exact Run is sealed, but another admitted Run may
                    // now own the conversation. Discover it without new input.
                    Task { [weak self] in
                        guard let self, isCurrent() else { return }
                        self.startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
                    }
                }
            }
        }, idle: { [weak self] in
            guard let self, isCurrent() else { return }
            do {
                let local = try store.executeRemoteJournalCommand(.object([
                    "type": .string("active_run"), "conversation_id": .string(conversationID.uuidString),
                ]))
                guard case .null = local else {
                    throw IOSApplicationRuntimeError.rejected("The local Run still needs authoritative Host recovery")
                }
            } catch {
                self.remoteObservationUnresolved = true
                self.remoteRunObservationError = error.localizedDescription
                self.processingState = .error(error.localizedDescription)
                return
            }
            self.remoteObservationUnresolved = false
            self.observedRemoteRun = nil
            self.remoteRunNeedsResume = false
            self.processingState = .completed
            self.refreshPermissionOwnerProjection(conversationID: conversationID)
            self.wakeRemoteUIQueue()
        }, failed: { [weak self] error in
            guard let self, isCurrent() else { return }
            self.remoteObservationUnresolved = false
            self.remoteRunObservationError = error.localizedDescription
            self.processingState = .error(error.localizedDescription)
        })
        return true
    }

    public func dismissErrorRecovery() {
        if !isConversationExecution { selectedExecution?.dismissErrorRecovery(); return }
        remoteObservationUnresolved = false
        remoteRunObservationError = nil
        clearHostPermissionSubmissionError()
        if case .error = processingState {
            processingState = .idle
        }
    }

    public func clearHostPermissionSubmissionError() {
        if !isConversationExecution { selectedExecution?.clearHostPermissionSubmissionError(); return }
        hostPermissionSession.dismissSubmissionError()
        hostPermissionSubmissionError = nil
    }

    public func retryRemoteRunObservation() {
        if !isConversationExecution { selectedExecution?.retryRemoteRunObservation(); return }
        permissionObservedIdentity = nil
        permissionObservedRecovery = nil
        if let owner = currentConversationId { permissionHydration[owner, default: .init()].invalidate(forgetSuccess: true) }
        Task { [weak self] in await self?.restoreRemoteJournalIfNeeded() }
    }

    func refreshRemoteSubmission(provider: WebAgentProvider, store: any ConversationRemoteTurnStore,
        conversationID: String, cancel: Bool,
        expectedIdentity: IOSRemoteSubmissionIdentity? = nil) async throws -> IOSRemoteSubmissionIntent? {
        guard let intent = try store.remoteSubmissionIntent(conversationID: conversationID) else { return nil }
        guard !cancel || expectedIdentity == intent.identity else {
            throw IOSApplicationRuntimeError.rejected("Cancellation submission changed before dispatch")
        }
        guard intent.identity.source_host_id == provider.journalSourceHostID,
              intent.identity.client_id == provider.observationClientID else {
            throw IOSApplicationRuntimeError.rejected("Pending submission belongs to a different paired Host")
        }
        guard let digest = intent.request_digest else {
            return cancel ? try store.abandonPreparedSubmission(intent.identity) : intent
        }
        guard let receipt = try await provider.submissionReceipt(identity: intent.identity, digest: digest, cancel: cancel) else {
            return cancel ? try store.abandonPreparedSubmission(intent.identity) : intent
        }
        let accepted = try store.acceptRemoteSubmissionReceipt(receipt)
        if cancel, accepted.phase == "admitted" {
            try await provider.cancelHostGeneration(identity: intent.identity)
        }
        return accepted
    }

    public func cancelPendingRemoteSubmission() {
        if !isConversationExecution { selectedExecution?.cancelPendingRemoteSubmission(); return }
        guard let conversationID = currentConversationId,
              let store = container.conversationStore as? any ConversationRemoteTurnStore else {
            remoteSubmissionPending = false
            remoteObservationUnresolved = false
            remoteRunObservationError = nil
            return
        }
        guard let intent = try? store.remoteSubmissionIntent(conversationID: conversationID.uuidString) else {
            remoteSubmissionPending = false
            remoteObservationUnresolved = false
            remoteRunObservationError = nil
            return
        }
        let provider = remoteSubmissionProviders[conversationID.uuidString]
            ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        guard let provider else {
            _ = try? store.abandonPreparedSubmission(intent.identity)
            remoteSubmissionPending = false
            remoteObservationUnresolved = false
            remoteRunObservationError = nil
            if case .error = processingState { processingState = .idle }
            return
        }
        Task { [weak self] in
            guard let self else { return }
            do {
                let result = try await self.refreshRemoteSubmission(provider: provider, store: store,
                    conversationID: conversationID.uuidString, cancel: true, expectedIdentity: intent.identity)
                guard self.currentConversationId == conversationID else { return }
                if result == nil || result?.phase == "cancelled" || result?.phase == "rejected" || result?.phase == "admitted" {
                    self.remoteSubmissionPending = false
                    self.remoteObservationUnresolved = false
                    self.remoteRunObservationError = nil
                    if result?.phase != "admitted" {
                        self.processingState = .idle
                    }
                }
                await self.restoreRemoteJournalIfNeeded()
            } catch {
                guard self.currentConversationId == conversationID else { return }
                // If the host is unreachable or changed and there is no active run, allow abandoning the local prepared intent.
                if self.observedRemoteRun == nil,
                   (try? store.abandonPreparedSubmission(intent.identity)) != nil {
                    self.remoteSubmissionPending = false
                    self.remoteObservationUnresolved = false
                    self.remoteRunObservationError = nil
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
              let provider = remoteSubmissionProviders[conversationID.uuidString]
                ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider,
              let store = container.conversationStore as? any ConversationRemoteTurnStore else { return }
        let generation = activeGenerationId
        remoteRunObserver.cancel()
        remoteRunNeedsResume = false
        observeRemoteAgentTasks(conversationId: conversationID.uuidString)
        let resumeID = UUID()
        remoteResumeID = resumeID
        remoteResumeTask = Task { [weak self] in
            guard let self else { return }
            defer {
                if self.remoteResumeID == resumeID {
                    self.remoteResumeTask = nil
                    self.remoteResumeID = nil
                    if self.currentConversationId == conversationID, self.activeGenerationId == generation {
                        self.startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
                    }
                }
            }
            do {
                let consumer = try IOSAssistantJournalConsumer(provider: provider, store: store,
                    conversationID: run.conversation_id, runID: run.run_id, assistantID: run.assistant_message_id)
                for try await event in provider.resumeObservedRun(run) {
                    guard self.remoteResumeID == resumeID, self.currentConversationId == conversationID,
                          self.activeGenerationId == generation else { throw CancellationError() }
                    switch event {
                    case .assistantJournalCommitted(let raw): try await consumer.receiveHint(raw, terminal: false)
                    case .assistantRunTerminalSealed(let raw): try await consumer.receiveHint(raw, terminal: true)
                    case .permissionRequest(let request, _), .delegatedPermissionRequest(let request):
                        guard request.hostId == provider.journalSourceHostID,
                              request.clientId == provider.observationClientID, request.sessionId == run.conversation_id,
                              request.canonicalRunID == run.run_id,
                              request.protocolVersion == WebAgentProvider.hostPermissionProtocolVersion,
                              request.nonce?.isEmpty == false, let expiry = request.expiresAt,
                              expiry >= Int64(Date().timeIntervalSince1970) else {
                            throw IOSApplicationRuntimeError.rejected("Resumed permission owner mismatch")
                        }
                        self.startHostPermissionInteraction(request, conversationId: conversationID,
                            isCurrent: { self.remoteResumeID == resumeID && self.currentConversationId == conversationID && self.activeGenerationId == generation },
                            send: { try await provider.submitHostPermissionDecision($0) }, onSubmitted: { _ in })
                    case .error(let message): throw IOSApplicationRuntimeError.rejected(message)
                    default: break
                    }
                    guard self.remoteResumeID == resumeID, self.currentConversationId == conversationID,
                          self.activeGenerationId == generation else { throw CancellationError() }
                    await self.refreshRemoteJournalPresentation(consumer, forceWindow: consumer.terminalStatus != nil)
                }
                // EOF only triggers another exact observation; it never closes the Run.
            } catch {
                if self.remoteResumeID == resumeID, self.currentConversationId == conversationID, self.activeGenerationId == generation {
                    self.remoteRunObservationError = error.localizedDescription
                }
                // Includes 409: observe the winner instead of submitting new input.
            }
        }
    }

    func applyRecoveredDeviceAgentEvent(_ event: DeviceAgentCoordinatorEvent, conversationID: String,
        journalScope: inout IOSLocalJournalPublicationScope, generation: UInt64) async throws {
        switch event {
        case .snapshot(let snapshot):
            agentCoreSnapshot = snapshot
            refreshInitialLocalAssistantMetadata(snapshot, runID: journalScope.runID)
            if permissionOwnerProjectionRunID != snapshot.turnId, let owner = currentConversationId {
                permissionOwnerProjectionRunID = snapshot.turnId
                refreshPermissionOwnerProjection(conversationID: owner)
            }
        case .assistantJournalCommitted(let cursor):
            _ = try await consumeLocalJournalPublication(cursor, scope: &journalScope, generation: generation)
        case .coreTurnTerminal:
            refreshCommittedAssistant()
            try await refreshTerminalJournalWindow(conversationID: conversationID, generation: generation)
            if let owner = currentConversationId { refreshPermissionOwnerProjection(conversationID: owner) }
        case .taskProjectionUpdated(let projection):
            if let selected = currentConversationId,
               IOSCommittedAssistantProjection.sameConversation(selected.uuidString, conversationID),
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
            _ = applyAgentTrace(trace)
        case .permissionRequested(let request):
            enqueueLocalAgentPermission(request)
        case .permissionResolved(let requestID, _, _):
            removeLocalAgentPermission(requestId: requestID)
        case .completed:
            processingState = .completed
        }
    }

}

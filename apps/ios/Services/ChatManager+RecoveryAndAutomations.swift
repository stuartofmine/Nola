// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Pending memory workers, unknown-effect recovery workflow, and scheduled automation execution for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    /// Processes Core-authored memory jobs without blocking the visible reply.
    @discardableResult
    public func processPendingMemoryWorkers(
        sessionId: String? = nil,
        maximumJobCount: Int = 2
    ) async throws -> Int {
        try await processPendingMemoryWorkerReport(
            sessionId: sessionId,
            maximumJobCount: maximumJobCount
        ).completed
    }

    func processPendingMemoryWorkerReport(
        sessionId: String? = nil,
        maximumJobCount: Int = 2
    ) async throws -> IOSMemoryWorkerRunReport {
        guard maximumJobCount > 0 else { return IOSMemoryWorkerRunReport() }
        let requestedSessionId = sessionId?.trimmingCharacters(in: .whitespacesAndNewlines)
        let modelClient = TextAgentModelClient(client: effectiveLLMClient)
        guard let applicationStore = IOSApplicationRuntime.shared else {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        guard let selectedModel = selectedModelInfo ?? ModelSelectionManager.getLastSelectedModel() else {
            throw ChatManagerError.noModelSelected
        }
        let memoryCoreConfig: (String) -> AgentCoreJSONValue = { sessionID in
            .object([
                "session_id": .string(sessionID),
                "model": .string(selectedModel.id),
                "context_window": .object([
                    "context_window_tokens": .number(Double(self.currentContextTokenLimit())),
                    "reserved_output_tokens": .number(16_384),
                ]),
            ])
        }
        let memoryWorker = IOSCanonicalMemoryWorkerService(store: applicationStore)
        if let requestedSessionId, !requestedSessionId.isEmpty {
            guard try !IOSConversationAccess.policy(requestedSessionId, runtime: applicationStore).blockedContextKinds.contains(AgentCoreContextComponentKind.memory.rawValue) else {
                return IOSMemoryWorkerRunReport()
            }
            return try await memoryWorker.runReport(
                conversationID: requestedSessionId,
                coreConfig: memoryCoreConfig(requestedSessionId),
                modelClient: modelClient,
                maximumJobCount: maximumJobCount
            )
        }

        var sessionIds = try applicationStore.listConversations().map(\.id)
        if let currentSessionId = currentConversationId?.uuidString,
           !sessionIds.contains(currentSessionId) {
            sessionIds.insert(currentSessionId, at: 0)
        }
        return try await processClaimableMemoryWorkerSessions(
            conversationIDs: sessionIds,
            maximumJobCount: maximumJobCount
        ) { persistedSessionId, remainingJobCount in
            guard try !IOSConversationAccess.policy(persistedSessionId, runtime: applicationStore).blockedContextKinds.contains(AgentCoreContextComponentKind.memory.rawValue) else { return IOSMemoryWorkerRunReport() }
            return try await memoryWorker.runReport(
                conversationID: persistedSessionId,
                coreConfig: memoryCoreConfig(persistedSessionId),
                modelClient: modelClient,
                maximumJobCount: remainingJobCount
            )
        }
    }

    /// Cold-start/selection discovery observes only. It never submits a decision
    /// or presents a modal. All synchronous FFI/file-lock scopes finish on a worker.
    func discoverUnknownEffectRecovery() async {
        if !isConversationExecution {
            guard let selection = currentConversationId else { return }
            let runtime = container.applicationRuntime
            do {
                let pending = try await Task.detached { try runtime.pendingUnknownEffectRecovery(conversationID: selection.uuidString) }.value
                guard currentConversationId == selection else { return }
                if let pending, let owner = UUID(uuidString: pending.decision.conversation_id), owner != selection {
                    unknownEffectPendingConversationID = owner
                    return
                }
            } catch {
                // Child discovery presents local errors. Do not authorize from a
                // failed global intent lookup or redirect a remote conversation.
            }
            await selectedExecution?.discoverUnknownEffectRecovery()
            return
        }
        guard !unknownEffectRecoveryChecking, let conversationID = currentConversationId,
              (try? requireLocalRecoveryOwner(conversationID)) != nil else { return }
        unknownEffectRecoveryChecking = true
        unknownEffectRecoveryError = nil
        unknownEffectPendingConversationID = nil
        defer { unknownEffectRecoveryChecking = false }
        let generation = activeGenerationId
        let runtime = container.applicationRuntime
        do {
            let pending = try await Task.detached { try runtime.pendingUnknownEffectRecovery(conversationID: conversationID.uuidString) }.value
            guard generation == activeGenerationId, currentConversationId == conversationID else { return }
            if let pending {
                guard let pendingConversation = UUID(uuidString: pending.decision.conversation_id) else {
                    throw IOSApplicationRuntimeError.invalidResponse
                }
                if pendingConversation != conversationID {
                    unknownEffectPendingConversationID = pendingConversation
                    return
                }
                guard pending.decision.conversation_id == conversationID.uuidString,
                      let userID = UUID(uuidString: pending.decision.run_id) else { return }
                let identity = IOSCanonicalAgentTurnIdentity(userMessageID: userID)
                guard identity.submissionID == pending.decision.run_id else { return }
                unknownEffectRecovery = .init(conversationID: conversationID, inspectionID: UUID(),
                    runID: pending.decision.run_id, assistantMessageID: identity.assistantMessageID,
                    attemptIDs: pending.decision.targets.map(\.attempt_id), canRetry: false, canKeepBlocked: false, phase: .outcomePending)
                return
            }
            let run = try await Task.detached {
                try runtime.loadConversationProjectionWindowV1(id: conversationID.uuidString,
                    beforeOrdinal: nil, limit: 1, contentByteLimit: 1_024).projection.activeRun
            }.value
            guard generation == activeGenerationId, currentConversationId == conversationID else { return }
            guard let run, let userID = UUID(uuidString: run.runID) else {
                if unknownEffectRecovery?.phase != .blocked { unknownEffectRecovery = nil }
                return
            }
            let identity = IOSCanonicalAgentTurnIdentity(userMessageID: userID)
            guard identity.submissionID == run.runID else { return }
            try await inspectUnknownEffects(conversationID: conversationID, runID: run.runID,
                assistantMessageID: identity.assistantMessageID)
        } catch {
            guard generation == activeGenerationId else { return }
            unknownEffectRecoveryError = NSLocalizedString("chat.recovery.check_failed",
                value: "Unable to check the previous operation. Try checking again; nothing was retried.", comment: "Recovery discovery failure")
        }
    }

    /// Navigation only, deliberately separate from risk authorization or resume.
    func openPendingRecoveryConversation(_ conversationID: UUID) async throws {
        guard !isConversationExecution else { throw DeviceAgentCoordinatorError.invalidTransition }
        let runtime = container.applicationRuntime
        let pending = try await Task.detached { try runtime.pendingUnknownEffectRecovery(conversationID: conversationID.uuidString) }.value
        guard pending?.decision.conversation_id == conversationID.uuidString else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        currentConversationId = conversationID
    }

    /// Explicit local A08 owner. Remote mirrors must use their source Host's
    /// control protocol and are deliberately rejected at this boundary.
    func requireLocalRecoveryOwner(_ conversationID: UUID) throws {
        guard isConversationExecution, currentConversationId == conversationID,
              deviceAgentCoordinator == nil, !messageInFlight,
              observedRemoteRun == nil, !remoteObservationUnresolved,
              let conversation = try container.conversationStore?.getConversation(conversationId: conversationID),
              conversation.selectedModelInfo?.isWebBackend != true else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
    }

    func inspectUnknownEffects(conversationID: UUID, runID: String, assistantMessageID: String) async throws {
        if !isConversationExecution {
            guard let owner = executionForConversation(conversationID) else { throw DeviceAgentCoordinatorError.invalidTransition }
            try await owner.inspectUnknownEffects(conversationID: conversationID, runID: runID, assistantMessageID: assistantMessageID)
            return
        }
        try requireLocalRecoveryOwner(conversationID)
        let generation = activeGenerationId
        let runtime = container.applicationRuntime
        let inspection = try await Task.detached {
            try runtime.inspectUnknownEffectRecovery(conversationID: conversationID.uuidString,
                runID: runID, assistantMessageID: assistantMessageID)
        }.value
        guard generation == activeGenerationId else { throw DeviceAgentCoordinatorError.invalidTransition }
        try requireLocalRecoveryOwner(conversationID)
        frozenUnknownEffectInspection = inspection
        unknownEffectRecovery = inspection.map {
            .init(conversationID: conversationID, inspectionID: UUID(), runID: $0.run_id, assistantMessageID: $0.assistant_message_id,
                  attemptIDs: $0.targets.map(\.attempt_id), canRetry: $0.retry_allowed, canKeepBlocked: $0.independent_pending_effects == 0,
                  phase: .inspected)
        }
    }

    /// The view must capture this exact presentation in its confirmation closure.
    /// A stale click may not authorize the currently selected/newer Run.
    func confirmUnknownEffectRecovery(_ presented: IOSUnknownEffectRecoveryPresentation,
        choice: IOSUnknownEffectRecoveryDecision.Choice.Kind, attemptID: String? = nil,
        reason: String) async throws {
        if !isConversationExecution {
            guard let owner = executionForConversation(presented.conversationID) else { throw DeviceAgentCoordinatorError.invalidTransition }
            try await owner.confirmUnknownEffectRecovery(presented, choice: choice, attemptID: attemptID, reason: reason)
            return
        }
        try requireLocalRecoveryOwner(presented.conversationID)
        guard unknownEffectRecovery?.acceptsConfirmation(presented) == true,
              let inspection = frozenUnknownEffectInspection,
              inspection.run_id == presented.runID, inspection.assistant_message_id == presented.assistantMessageID else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        let target = attemptID.flatMap { id in inspection.targets.first { $0.attempt_id == id } }
        guard (choice == .authorizeRiskRetry && target != nil)
                || (choice == .keepUnknownBlocked && attemptID == nil) else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        let decision = try inspection.confirmed(choice: choice, reason: reason, target: target)
        let generation = activeGenerationId
        setUnknownRecoveryPhase(.outcomePending, owner: presented)
        // The Application pending envelope is durable before any transport call.
        let reply: IOSUnknownEffectRecoveryReply
        do {
            let runtime = container.applicationRuntime
            let requestID = UUID().uuidString.lowercased()
            reply = try await Task.detached {
                try runtime.resolveUnknownEffectRecovery(decision, requestID: requestID)
            }.value
        } catch {
            do {
                let runtime = container.applicationRuntime
                let hasNoPending = try await Task.detached { try runtime.pendingUnknownEffectRecovery(conversationID: presented.conversationID.uuidString) == nil }.value
                if hasNoPending, generation == activeGenerationId {
                    frozenUnknownEffectInspection = nil
                    setUnknownRecoveryPhase(.rejected, owner: presented)
                }
            } catch { /* Unreadable intent is still uncertain, never rejection evidence. */ }
            throw error
        }
        guard generation == activeGenerationId else { throw DeviceAgentCoordinatorError.invalidTransition }
        try requireLocalRecoveryOwner(presented.conversationID)
        try await consumeUnknownRecoveryReply(reply, owner: presented)
    }

    /// May be called after relaunch; uses the stored input verbatim. No new time,
    /// authorization, or resolution is generated by this retry action.
    func recoverPendingUnknownEffectRecovery(conversationID: UUID, runID: String,
                                            assistantMessageID: String) async throws {
        if !isConversationExecution {
            guard let owner = executionForConversation(conversationID) else { throw DeviceAgentCoordinatorError.invalidTransition }
            try await owner.recoverPendingUnknownEffectRecovery(conversationID: conversationID,
                runID: runID, assistantMessageID: assistantMessageID)
            return
        }
        try requireLocalRecoveryOwner(conversationID)
        let runtime = container.applicationRuntime
        let generation = activeGenerationId
        let storedPending = try await Task.detached { try runtime.pendingUnknownEffectRecovery(conversationID: conversationID.uuidString) }.value
        guard let pending = storedPending,
              pending.decision.conversation_id == conversationID.uuidString, pending.decision.run_id == runID,
              let userID = UUID(uuidString: runID),
              IOSCanonicalAgentTurnIdentity(userMessageID: userID).assistantMessageID == assistantMessageID else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        let owner = IOSUnknownEffectRecoveryPresentation(conversationID: conversationID, inspectionID: UUID(), runID: runID,
            assistantMessageID: assistantMessageID, attemptIDs: pending.decision.targets.map(\.attempt_id),
            canRetry: false, canKeepBlocked: false, phase: .outcomePending)
        unknownEffectRecovery = owner
        let reply = try await Task.detached { try runtime.recoverPendingUnknownEffectRecovery(pending) }.value
        guard generation == activeGenerationId else { throw DeviceAgentCoordinatorError.invalidTransition }
        try requireLocalRecoveryOwner(conversationID)
        try await consumeUnknownRecoveryReply(reply, owner: owner)
    }

    func setUnknownRecoveryPhase(_ phase: IOSUnknownEffectRecoveryPresentation.Phase,
                                         owner: IOSUnknownEffectRecoveryPresentation) {
        unknownEffectRecovery = .init(conversationID: owner.conversationID, inspectionID: owner.inspectionID, runID: owner.runID,
            assistantMessageID: owner.assistantMessageID, attemptIDs: owner.attemptIDs,
            canRetry: owner.canRetry, canKeepBlocked: owner.canKeepBlocked, phase: phase)
    }

    func consumeUnknownRecoveryReply(_ reply: IOSUnknownEffectRecoveryReply,
                                            owner: IOSUnknownEffectRecoveryPresentation) async throws {
        guard reply.outcome != .rejected, reply.outcome != .conflict else {
            frozenUnknownEffectInspection = nil
            setUnknownRecoveryPhase(.rejected, owner: owner)
            return
        }
        let identity = try IOSCanonicalAgentTurnIdentity(recoveringSubmissionID: owner.runID,
            assistantMessageID: owner.assistantMessageID)
        let application = IOSCanonicalAgentApplication(store: container.applicationRuntime,
            descriptor: .init(conversationID: owner.conversationID.uuidString, conversationTitle: "",
                identity: identity, userText: "", userContentJSON: nil, contextCheckpointID: nil, boundRunID: owner.runID))
        let generation = activeGenerationId
        let frozen = try await Task.detached { try application.loadExactRunInvocation() }.value
        guard generation == activeGenerationId else { throw DeviceAgentCoordinatorError.invalidTransition }
        guard let sessionID = frozen.coreSessionID else { throw DeviceAgentCoordinatorError.invalidTransition }
        frozenUnknownEffectInspection = nil
        if reply.outcome == .unknownPreservedBlocked {
            let terminal = try await Task.detached { try application.committedTerminalSeal(coreSessionID: sessionID) }.value
            guard generation == activeGenerationId, let seal = terminal,
                  seal.result.value.kind == .blocked else { throw DeviceAgentCoordinatorError.invalidTransition }
            setUnknownRecoveryPhase(.blocked, owner: owner)
            return
        }
        setUnknownRecoveryPhase(.retryAuthorized, owner: owner)
        let model = try IOSPreparedRunModel.recover(frozen, using: container.applicationRuntime)
        observeCommittedAssistant(conversationID: owner.conversationID.uuidString,
            assistantMessageID: owner.assistantMessageID, generation: activeGenerationId)
        messageInFlight = true
        defer {
            messageInFlight = false
            scheduleQueuedSuccessorIfReady()
        }
        _ = try await runDeviceAgentTurn(sessionId: sessionID, input: "", history: [],
            conversationId: owner.conversationID, preparedModel: model, turnIdentity: identity,
            persistedUserText: "", userContentJSON: nil, inputOrigin: .systemRecovery, recovering: frozen)
        unknownEffectRecovery = nil
    }

    func automationExecution(for conversationID: String) -> ChatManager {
        if let worker = automationExecutions[conversationID] { return worker }
        let worker = ChatManager(container: container, restorePersistedState: false, isConversationExecution: true)
        automationExecutions[conversationID] = worker
        return worker
    }

    /// Restores the bound invocation; never calls Begin or samples a replacement model.
    func resumeScheduledAction(execution: IOSAutomationExecutionIdentity,
                               binding: IOSAutomationExecutionBinding) async throws -> String {
        if !isConversationExecution {
            let worker = automationExecution(for: execution.conversationID)
            defer { if worker.deviceAgentCoordinator == nil { automationExecutions[execution.conversationID] = nil } }
            return try await worker.resumeScheduledAction(execution: execution, binding: binding)
        }
        guard deviceAgentCoordinator == nil,
              binding.conversationID == execution.conversationID,
              binding.submissionID == execution.submissionID else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        let identity = IOSCanonicalAgentTurnIdentity(automation: execution)
        let application = IOSCanonicalAgentApplication(store: container.applicationRuntime,
            descriptor: .init(conversationID: execution.conversationID, conversationTitle: "",
                identity: identity, userText: "", userContentJSON: nil, contextCheckpointID: nil,
                boundRunID: binding.runID))
        let frozen = try application.loadExactRunInvocation()
        guard frozen.invocationConfigDigest == binding.invocationConfigDigest,
              let coreSessionID = frozen.coreSessionID else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        let model = try IOSPreparedRunModel.recover(frozen, using: container.applicationRuntime)
        return try await runDeviceAgentTurn(sessionId: coreSessionID, input: "", history: [],
            conversationId: nil, preparedModel: model, turnIdentity: identity,
            persistedUserText: "", userContentJSON: nil, inputOrigin: .scheduledAction,
            recovering: frozen)
    }

    func processScheduledAction(
        _ prompt: String,
        execution: IOSAutomationExecutionIdentity,
        lease: IOSAutomationExecutionLease,
        spec: IOSAutomationExecutionSpec,
        referenceComponents: [AgentCoreContextComponent]
    ) async throws -> String {
        if !isConversationExecution {
            let worker = automationExecution(for: execution.conversationID)
            defer { if worker.deviceAgentCoordinator == nil { automationExecutions[execution.conversationID] = nil } }
            return try await worker.processScheduledAction(prompt, execution: execution,
                lease: lease, spec: spec, referenceComponents: referenceComponents)
        }
        guard IOSApplicationRuntime.isAvailable else {
            throw AgentCoreRuntimeError.libraryUnavailable
        }
        guard deviceAgentCoordinator == nil else {
            throw DeviceAgentCoordinatorError.alreadyRunning
        }
        guard spec.prompt == prompt, spec.executionScope == .deviceLocal(hostID: AgentCoreRuntimeConfig.localHostID),
              spec.permissionProfile == "cautious",
              spec.skillRefs.isEmpty,
              Set(spec.contextRefs.map(\.id)) == Set(referenceComponents.map(\.id)),
              spec.contextRefs.allSatisfy({ $0.kind == "web_source" }),
              referenceComponents.allSatisfy({ $0.kind == .document && $0.source?.authorization == "available" }) else {
            throw AgentCoreRuntimeError.core("Scheduled action input does not match its authorized execution definition")
        }
        let store = container.applicationRuntime
        let selected: ModelInfo?
        if spec.modelSelection == "use_current_default_at_admission" {
            selected = try ModelSelectionManager.lastSelectedModel(using: store)
        } else {
            selected = try ModelSelectionManager.availableModels(using: store).first { $0.id == spec.modelSelection }
        }
        guard let model = selected else { throw ChatManagerError.noModelSelected }
        guard !model.isWebBackend else {
            throw NolaError.llm(.notConfigured)
        }
        beginAgentTrace(conversationId: nil, assistantMessageID: nil)
        currentResponse = ""
        thinking = ""
        thinkingFinished = false
        hostToolEvents = []
        let parameters = try generationParameters(for: model, conversationID: nil)
        let preparedModel = try IOSPreparedRunModel.prepare(model: model, parameters: parameters,
            resolveCloud: { try ModelSelectionManager.resolvedCloudProfileForRun($0, using: self.container.applicationRuntime, parameters: parameters) })
        return try await runDeviceAgentTurn(
            sessionId: execution.conversationID,
            input: prompt,
            history: [],
            conversationId: nil,
            preparedModel: preparedModel,
            turnIdentity: IOSCanonicalAgentTurnIdentity(automation: execution),
            persistedUserText: prompt,
            userContentJSON: nil,
            inputOrigin: .scheduledAction,
            contextComponents: referenceComponents,
            automationLease: lease,
            automationSpec: spec
        )
    }

}

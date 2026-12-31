// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Turns that run without this chat, and scheduled automation execution for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    /// A turn that runs in this chat although this chat did not start it, for example a scheduled task.
    /// Core runs it and keeps its reply. The chat shows the reply as it grows, and Stop reaches the turn by its identity.
    func followLocalRun() {
        if !isConversationExecution { selectedExecution?.followLocalRun(); return }
        guard localRunFollower == nil, !messageInFlight, activeCoreAgentTurnTask == nil,
              selectedModelInfo?.isWebBackend != true, let conversation = currentConversationId else { return }
        let runtime = container.applicationRuntime, owner = conversation.uuidString
        localRunFollower = Task { [weak self] in
            defer { self?.localRunFollower = nil }
            guard let run = try? await runtime.activeLocalRun(conversationID: owner), let self, !Task.isCancelled,
                  self.currentConversationId == conversation, !self.messageInFlight, self.activeCoreAgentTurnTask == nil else { return }
            self.activeGenerationId &+= 1
            let generation = self.activeGenerationId
            self.followedLocalRun = run
            self.currentResponse = ""; self.thinking = ""; self.thinkingFinished = false; self.hostToolEvents = []
            self.processingState = .streaming(progress: 0)
            self.observeCommittedAssistant(conversationID: owner, assistantMessageID: run.assistant_message_id, generation: generation)
            var shown: [IOSAssistantJournalCursor]?
            var running = true, failure: String?
            while running, !Task.isCancelled, generation == self.activeGenerationId {
                do {
                    // Read before its last text, so that nothing is missed at the end.
                    let next = try await runtime.activeLocalRun(conversationID: owner)?.run_id == run.run_id
                    let heads = try await runtime.localRunHeads(conversationID: owner, runID: run.run_id)
                    guard generation == self.activeGenerationId else { break }
                    if shown == nil || !next { try await self.refreshTerminalJournalWindow(conversationID: owner, generation: generation) }
                    if heads != shown {
                        shown = heads
                        self.refreshCommittedAssistant(); self.refreshJournalPresentations(heads)
                    }
                    running = next
                } catch { failure = error.localizedDescription; break }
                if running { try? await Task.sleep(for: .milliseconds(120)) }
            }
            self.followedLocalRun = nil
            guard generation == self.activeGenerationId else { return }
            self.refreshCommittedAssistant()
            if let failure { self.processingState = .error(failure); return }
            self.processingState = .completed
            self.refreshPermissionOwnerProjection(conversationID: conversation)
            self.queuedSuccessorReady = true
            self.scheduleQueuedSuccessorIfReady()
        }
    }

    func automationExecution(for conversationID: String) -> ChatManager {
        if let worker = automationExecutions[conversationID] { return worker }
        let worker = ChatManager(container: container, restorePersistedState: false, isConversationExecution: true)
        automationExecutions[conversationID] = worker
        return worker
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
            defer { if worker.activeCoreAgentTurnTask == nil { automationExecutions[execution.conversationID] = nil } }
            return try await worker.processScheduledAction(prompt, execution: execution,
                lease: lease, spec: spec, referenceComponents: referenceComponents)
        }
        guard IOSApplicationRuntime.isAvailable else {
            throw AgentCoreRuntimeError.libraryUnavailable
        }
        guard activeCoreAgentTurnTask == nil else {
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
        let preparedModel = try IOSPreparedRunModel.prepare(model: model, parameters: parameters, using: store)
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

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Local goal execution, inspector progress, task recovery, UI surfaces/interactions, and queued UI admission for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    func uiProvider(conversationID: UUID) throws -> WebAgentProvider? {
        guard let conversation = try container.conversationStore?.getConversation(conversationId: conversationID) else {
            throw IOSApplicationRuntimeError.rejected("Conversation is unavailable")
        }
        guard let model = conversation.selectedModelInfo, model.isWebBackend else { return nil }
        guard let execution = ensureExecutionForConversation(conversationID),
              let provider = execution.remoteSubmissionProviders[conversationID.uuidString]
                ?? (execution.effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider,
              provider.matchesUIHost(baseURL: model.baseURL, certificateSHA256: model.tlsCertificateSHA256) else {
            throw IOSApplicationRuntimeError.rejected(NSLocalizedString("chat.host.reconnect_bound", value: "Reconnect to the Host bound to this conversation.", comment: "Reconnect bound host"))
        }
        return provider
    }

    struct ExpertRoomSource: Sendable {
        let owner: UUID?
        let provider: WebAgentProvider
        let epoch: String?
    }

    func expertRoomSource(owner: UUID?) throws -> ExpertRoomSource? {
        let provider: WebAgentProvider?
        if let owner { provider = try uiProvider(conversationID: owner) }
        else if getCurrentModel()?.isWebBackend == true {
            guard let value = (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider else {
                throw IOSApplicationRuntimeError.rejected("Reconnect the selected Host before choosing an expert.")
            }
            provider = value
        } else { provider = nil }
        guard let provider else { return nil }
        let epoch: String?
        if let owner {
            epoch = try uiSourceEpoch(conversationID: owner, provider: provider)
            if epoch == nil, let canonical = try container.applicationRuntime.loadConversation(id: owner.uuidString), !canonical.messages.isEmpty {
                throw IOSApplicationRuntimeError.rejected("This conversation belongs to local history. Open a new Host conversation to choose its experts.")
            }
        } else { epoch = nil }
        return .init(owner: owner, provider: provider, epoch: epoch)
    }

    func matchesExpertRoomSource(_ source: ExpertRoomSource) throws -> Bool {
        guard let current = try expertRoomSource(owner: source.owner) else { return false }
        return current.owner == source.owner && current.provider.sameExpertConnection(as: source.provider)
            && (current.epoch == nil || current.epoch == source.epoch)
    }

    func scopedExpertHistoryCommand<T: Decodable & Sendable>(owner: UUID, source: ExpertRoomSource, command: [String: AgentCoreJSONValue]) async throws -> T {
        func validateSource() throws {
            guard source.owner == owner, currentConversationId == owner, let epoch = source.epoch,
                  case .remote(let host, let canonicalEpoch) = try container.applicationRuntime.conversationSourceOwner(conversationID: owner.uuidString),
                  host == source.provider.journalSourceHostID, epoch == canonicalEpoch,
                  try matchesExpertRoomSource(source) else { throw IOSApplicationRuntimeError.invalidResponse }
        }
        try validateSource()
        let response = try await source.provider.expertRooms(command: .object(command), expectedEpoch: source.epoch)
        try validateSource()
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(response.result))
    }

    /// A paired address is transport configuration; Core owns the durable source.
    func uiSourceEpoch(conversationID: UUID, provider: WebAgentProvider) throws -> String? {
        switch try container.applicationRuntime.conversationSourceOwner(conversationID: conversationID.uuidString) {
        case .local:
            // Before the first remote admission there is no source-owned UI to observe.
            return nil
        case .remote(let hostID, let epoch):
            guard provider.journalSourceHostID == hostID else {
                throw IOSApplicationRuntimeError.rejected(NSLocalizedString("chat.host.reconnect_bound", value: "Reconnect to the Host bound to this conversation.", comment: "Reconnect bound host"))
            }
            return epoch
        case .unavailable:
            throw IOSApplicationRuntimeError.rejected(NSLocalizedString("chat.host.source_unavailable", value: "Unable to verify the source Host for this conversation.", comment: "Source host unavailable"))
        }
    }

    func controlConversationGoal(conversationID: String, control: AppleGoalControl?) async throws -> Bool {
        guard let owner = UUID(uuidString: conversationID) else { throw IOSApplicationRuntimeError.invalidResponse }
        if let provider = try uiProvider(conversationID: owner) {
            return try await provider.controlConversationGoal(conversationID: conversationID, control: control)
        }
        guard let execution = ensureExecutionForConversation(owner) else { throw IOSApplicationRuntimeError.invalidResponse }
        return try await execution.controlLocalGoal(control)
    }

    func discardConversationGoalControl(conversationID: String) async throws {
        guard let owner = UUID(uuidString: conversationID) else { throw IOSApplicationRuntimeError.invalidResponse }
        if let provider = try uiProvider(conversationID: owner) {
            try await provider.discardConversationGoalControl(conversationID: conversationID)
            return
        }
        guard let execution = ensureExecutionForConversation(owner) else { throw IOSApplicationRuntimeError.invalidResponse }
        execution.discardLocalGoalControl()
    }


    func enabledLocalSkillSnapshots() -> [IOSAgentSkillSnapshot] {
        container.chatMemoryProfileStore.loadProfile().uploadedSkills.filter(\.enabled).map {
            IOSAgentSkillSnapshot(id: $0.id.uuidString, name: $0.name, summary: $0.description,
                instructions: $0.content, version: $0.version, requiredTools: $0.requiredTools ?? [],
                validationSteps: $0.validationSteps ?? [], packageReference: $0.packageReference)
        }
    }

    func expertTaskTargetConfiguration(_ material: AppleExpertPeerMaterial<AgentCoreJSONValue>) async throws -> AgentCoreJSONValue {
        try await IOSExpertTaskTargetFactory.configuration(material: material, runtime: container.applicationRuntime,
            skills: enabledLocalSkillSnapshots(), hostExecutor: agentCoreHostExecutor)
    }

    func prepareLocalGoalHostConfiguration(owner: UUID, session: String,
        model: IOSPreparedRunModel, invocation: IOSPreparedHostInvocation) async throws -> AgentCoreJSONValue {
        let runtime = container.applicationRuntime
        let plan = try AgentCoreToolCatalog.prepareBoundPlan(for: .deviceLocal,
            expectedIdentity: .init(hostId: "ios-local", clientId: Bundle.main.bundleIdentifier ?? "nola-ios", sessionId: session),
            isForeground: UIApplication.shared.applicationState == .active,
            scopedGrants: agentCorePermissionBroker.scopedGrants, applicationRuntime: runtime,
            includeExpertTasks: try IOSExpertTaskTargetFactory.isMainContext(runtime: runtime, conversationID: owner.uuidString))
        let application = IOSCanonicalAgentApplication(store: runtime,
            descriptor: .init(conversationID: owner.uuidString, conversationTitle: "",
                identity: .init(userMessageID: UUID()), userText: "", userContentJSON: nil, contextCheckpointID: nil))
        let client: TextAgentModelClient
        if let capability = model.frozenModelCapability {
            client = try TextAgentModelClient(client: model.client, frozenModelCapability: capability)
        } else { client = TextAgentModelClient(client: model.client) }
        let coordinator = DeviceAgentCoordinator(modelClient: client,
            delegationSettings: try model.mobileDelegationSettings(
                projectRoot: runtime.databaseURL.deletingLastPathComponent().path,
                conversationID: owner.uuidString, using: runtime),
            hostExecutor: agentCoreHostExecutor, toolPlan: plan, modelSupportsToolCalls: model.supportsToolCalls,
            canonicalApplication: application, preparedHostInvocation: invocation,
            hostDependencyIdentity: IOSPreparedHostInvocation.skillIdentity(enabledLocalSkillSnapshots()),
            expertTargetConfiguration: { [weak self] material in
                guard let self else { throw IOSApplicationRuntimeError.applicationUnavailable }
                return try await self.expertTaskTargetConfiguration(material)
            })
        let policy = try container.conversationStore?.getConversation(conversationId: owner)?.permissionMode ?? .workspaceAuto
        return try await coordinator.prepareHostConfiguration(sessionID: session,
            config: .init(platform: .ios, executionMode: .deviceLocal, hostId: "ios-local", model: model.modelName,
                maxIterations: 0, contextWindowTokens: model.parameters.maxContextLength,
                reservedOutputTokens: model.parameters.maxOutputTokens, grantedCapabilities: [], permissionProfile: policy))
    }

    /// Core performs one cooperative scheduling step. All model/permission
    /// execution uses the same exact Run recovery path as ordinary cold starts.
    func stepLocalGoal(_ control: AppleGoalControl? = nil, hostAvailable: Bool = true) async throws -> AgentCoreJSONValue {
        guard isConversationExecution, let owner = currentConversationId else { throw IOSApplicationRuntimeError.invalidResponse }
        let state = try? container.applicationRuntime.executeAgentCommand(.object([
            "type": .string("load_host_execution_state"), "conversation_id": .string(owner.uuidString)]))
        let host = state?.objectFields?["configuration"]?.objectFields?["host_catalog"]?.objectFields?["host_id"]?.stringScalar ?? "ios-local"
        guard ["ios-device", "ios-local"].contains(host) else { throw IOSApplicationRuntimeError.rejected("Goal belongs to another execution Host") }
        var selectedModel: AgentCoreJSONValue = .null
        var startConfiguration: AgentCoreJSONValue = .null
        if control?.action == .start || control?.action == .resume {
            let storedConversation = try container.conversationStore?.getConversation(conversationId: owner)
            let lastSelected = ((try? ModelSelectionManager.lastSelectedModel(using: container.applicationRuntime))
                ?? ModelSelectionManager.getLastSelectedModel()).flatMap { $0.isWebBackend ? nil : $0 }
            let fallbackModel = try lastSelected
                ?? ModelSelectionManager.availableModels(using: container.applicationRuntime).first(where: { !$0.isWebBackend })
            let resolvedModel = storedConversation?.selectedModelInfo ?? selectedModelInfo ?? fallbackModel
            if let model = resolvedModel {
                let parameters = try generationParameters(for: model, conversationID: owner)
                let prepared = try IOSPreparedRunModel.prepare(model: model, parameters: parameters,
                    resolveCloud: { try ModelSelectionManager.resolvedCloudProfileForRun($0, using: self.container.applicationRuntime, parameters: parameters) })
                let current = try prepared.prepareHostInvocation()
                let modelFields: [String: AgentCoreJSONValue] = [
                    "primary": current.route,
                    "generation": current.generation,
                    "output_admission": current.outputAdmission,
                ]
                selectedModel = .object(modelFields)
                if control?.action == .start {
                    let session = state?.objectFields?["configuration"]?.objectFields?["session_id"]?.stringScalar ?? owner.uuidString
                    startConfiguration = try await prepareLocalGoalHostConfiguration(owner: owner, session: session,
                        model: prepared, invocation: current)
                }
            } else if control?.action == .start {
                throw IOSApplicationRuntimeError.invalidResponse
            }
        }
        var fields: [String: AgentCoreJSONValue] = ["type": .string("step_goal"),
            "conversation_id": .string(owner.uuidString), "source_host_id": .string(host), "control": .null, "host_available": .bool(hostAvailable), "selected_model": selectedModel,
            "start_configuration": startConfiguration]
        if let control {
            try control.validate()
            let intent: AgentCoreJSONValue = .object(["conversation_id": .string(owner.uuidString),
                "operation_id": .string(control.operationId), "action": .string(control.action.rawValue),
                "expected_goal_id": control.expectedGoalId.map(AgentCoreJSONValue.string) ?? .null,
                "expected_control_token": control.expectedControlToken.map(AgentCoreJSONValue.string) ?? .null,
                "objective": .string(control.objective ?? ""),
                "constraints": .array((control.constraints ?? []).map(AgentCoreJSONValue.string)),
                "wake_at_epoch_ms": control.wakeAtEpochMs.map(AgentCoreJSONValue.signedInteger) ?? .null])
            fields["control"] = try container.applicationRuntime.executeAgentCommand(.object(["type": .string("prepare_goal_control_intent"), "input": intent]))
        }
        let result = try container.applicationRuntime.executeAgentCommand(.object(fields))
        if let error = result.objectFields?["error"]?.stringScalar { throw IOSApplicationRuntimeError.rejected(error) }
        return result
    }

    func controlLocalGoal(_ control: AppleGoalControl?) async throws -> Bool {
        guard UIApplication.shared.applicationState == .active else { throw CancellationError() }
        let result = try await stepLocalGoal(control)
        if result.objectFields?["interrupted_run_id"]?.stringScalar != nil {
            await deviceAgentCoordinator?.cancel(reason: "cancelled_by_user")
        }
        wakeLocalGoal(initial: result)
        return true
    }

    func discardLocalGoalControl() {
        localGoalDriver?.cancel()
        localGoalDriver = nil
    }

    func wakeLocalGoal(initial: AgentCoreJSONValue? = nil) {
        guard isConversationExecution, localGoalDriver == nil, remoteObservationForeground,
              UIApplication.shared.applicationState == .active, let owner = currentConversationId else { return }
        localGoalDriver = Task { [weak self] in
            guard let self else { return }
            defer { self.localGoalDriver = nil }
            do {
                var result: AgentCoreJSONValue
                if let initial { result = initial } else { result = try await self.stepLocalGoal() }
                while !Task.isCancelled, self.currentConversationId == owner,
                      self.remoteObservationForeground, UIApplication.shared.applicationState == .active {
                    let instruction = result.objectFields?["instruction"]?.objectFields
                    if instruction?["type"] == .string("execute_run") || instruction?["type"] == .string("needs_user"),
                       let run = instruction?["run_id"]?.stringScalar {
                        guard self.deviceAgentCoordinator == nil else { return }
                        await self.restoreActiveLocalRunIfNeeded()
                        let next = try await self.stepLocalGoal()
                        if next.objectFields?["instruction"]?.objectFields?["run_id"]?.stringScalar == run { return }
                        result = next
                    } else if instruction?["type"] == .string("wait"),
                              let wake = Self.embeddedInteger(instruction?["wake_at_epoch_ms"]) {
                        let delay = max(250, wake - Int64(Date().timeIntervalSince1970 * 1000))
                        try await Task.sleep(for: .milliseconds(delay))
                        guard self.remoteObservationForeground, UIApplication.shared.applicationState == .active else { return }
                        result = try await self.stepLocalGoal()
                    } else { return }
                }
            } catch {
                if self.currentConversationId == owner { self.processingState = .error(error.localizedDescription) }
            }
        }
    }


    func loadConversationProgress(conversationID: String) async throws -> IOSInspectorProgressSnapshot {
        guard let owner = UUID(uuidString: conversationID) else { throw IOSApplicationRuntimeError.invalidResponse }
        if let provider = try uiProvider(conversationID: owner) {
            return try await provider.conversationProgress(conversationID: conversationID)
        }
        let runtime = container.applicationRuntime
        return try await Task.detached {
            var session = try runtime.executeAgentCommand(.object([
                "type": .string("load_session_projection"), "conversation_id": .string(conversationID)]))
            let observation = try runtime.executeAgentCommand(.object([
                "type": .string("load_goal_control_observation"), "conversation_id": .string(conversationID)]))
            session = try IOSInspectorProgressSnapshot.applyingGoalObservation(observation, to: session)
            let plan = try runtime.executeAgentCommand(.object([
                "type": .string("conversation_plan"), "command": .object([
                    "type": .string("get"), "conversation_id": .string(conversationID)])]))
            let decoder = JSONDecoder()
            return IOSInspectorProgressSnapshot(supportsGoalControl: true,
                facts: try decoder.decode(IOSInspectorProgressFacts?.self, from: JSONEncoder().encode(session)),
                plan: try decoder.decode(IOSInspectorProgressFacts.Plan?.self, from: JSONEncoder().encode(plan)))
        }.value
    }

    /// This user operation stays on the original parent source; child messages remain read-only.
    func inspectTaskRecovery(_ destination: AppleTaskChildDestination) throws
        -> (IOSUnknownEffectRecoveryInspection?, IOSPendingUnknownEffectRecovery?) {
        guard destination.hasValidIdentity, let parent = UUID(uuidString: destination.parentConversationID),
              try uiProvider(conversationID: parent) == nil else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "task.recovery.source_host"))
        }
        let owner = AppleOwnedTaskRecoveryOwner(parent_conversation_id: destination.parentConversationID,
            parent_run_id: destination.parentRunID, task_id: destination.taskID)
        let inspection = try container.applicationRuntime.inspectOwnedTaskRecovery(owner)
        guard inspection == nil || inspection?.conversation_id == destination.childConversationID else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let pending = try container.applicationRuntime.pendingOwnedTaskRecovery(owner)
        return (inspection, pending)
    }

    func resolveTaskRecovery(_ destination: AppleTaskChildDestination,
                             inspection: IOSUnknownEffectRecoveryInspection?,
                             pending: IOSPendingUnknownEffectRecovery?, reason: String) throws -> IOSUnknownEffectRecoveryReply {
        // Recheck the original source and Core ownership before any saved intent is recovered.
        let current = try inspectTaskRecovery(destination)
        if let pending {
            guard current.1 == pending else { throw IOSApplicationRuntimeError.invalidResponse }
            return try container.applicationRuntime.recoverPendingUnknownEffectRecovery(pending)
        }
        guard let inspection, current.0 == inspection, current.1 == nil else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        return try container.applicationRuntime.resolveOwnedTaskRecovery(
            AppleOwnedTaskRecoveryOwner(parent_conversation_id: destination.parentConversationID,
                parent_run_id: destination.parentRunID, task_id: destination.taskID),
            decision: inspection.confirmed(choice: .keepUnknownBlocked, reason: reason))
    }

    /// Read-only child inspection keeps the parent's live execution and composer untouched.
    func loadTaskChildWindow(_ destination: AppleTaskChildDestination, beforeOrdinal: Int64?) async throws
        -> (window: IOSConversationProjectionWindowV1, messages: [ChatMessage]) {
        guard destination.hasValidIdentity,
              let parentID = UUID(uuidString: destination.parentConversationID) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let query = AppleTaskChildWindowRequest(destination: destination, beforeOrdinal: beforeOrdinal,
            limit: 30, contentByteLimit: 65536)
        let provider = try uiProvider(conversationID: parentID)
        let window: IOSConversationProjectionWindowV1
        if let provider {
            window = try await provider.taskChildWindow(query)
        } else {
            guard case .object(var fields) = try JSONDecoder().decode(AgentCoreJSONValue.self,
                from: JSONEncoder().encode(query)) else { throw IOSApplicationRuntimeError.invalidResponse }
            fields["type"] = .string("load_task_child_conversation_window")
            let result = try container.applicationRuntime.executeAgentCommand(.object(fields))
            window = try JSONDecoder().decode(IOSConversationProjectionWindowV1.self,
                from: JSONEncoder().encode(result))
        }
        guard window.projection.conversationID == destination.childConversationID,
              window.projection.executionOwnership == .taskChild(destination) else {
            throw IOSApplicationRuntimeError.rejected("Task result belongs to a different parent or task")
        }
        var messages = IOSConversationProjectionPresenter.messages(from: window.projection)
        for cursor in window.assistantJournalHeads {
            try Task.checkCancellation()
            guard cursor.identity.conversation_id == destination.childConversationID else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            let content: IOSJournalMessageContent
            if let provider { content = try await provider.taskChildJournalContent(at: cursor) }
            else {
                let reader = IOSAssistantJournalReader(store: container.applicationRuntime)
                content = try await reader.read(at: cursor)
            }
            ChatMessageDraftReducer.applyJournalContent(content, in: &messages,
                conversationID: destination.childConversationID)
        }
        return (window, messages)
    }

    func loadUISurfaces(conversationID: UUID) async throws -> [AppleUISnapshot<AgentCoreJSONValue>] {
        if let provider = try uiProvider(conversationID: conversationID) {
            guard let epoch = try uiSourceEpoch(conversationID: conversationID, provider: provider) else { return [] }
            return try await provider.listUISurfaces(conversationID: conversationID.uuidString, expectedSourceStoreEpoch: epoch)
        }
        let runtime = container.applicationRuntime
        return try await Task.detached { try runtime.listUISurfaces(conversationID: conversationID.uuidString) }.value
    }

    func previewUISurface(_ input: AppleUIPreviewInput<AgentCoreJSONValue>) async throws -> AppleUIPreviewResult<AgentCoreJSONValue> {
        guard let conversationID = UUID(uuidString: input.identity.owner.conversation_id) else { throw IOSApplicationRuntimeError.invalidResponse }
        if let provider = try uiProvider(conversationID: conversationID) { return try await provider.previewUISurface(input) }
        let runtime = container.applicationRuntime
        return try await Task.detached { try runtime.previewUISurface(input) }.value
    }

    func readUISurfaceChanges(identity: AppleUISurfaceIdentity, baseRevision: UInt64?) async throws -> AppleUISurfaceUpdate<AgentCoreJSONValue> {
        guard let conversationID = UUID(uuidString: identity.owner.conversation_id) else { throw IOSApplicationRuntimeError.invalidResponse }
        if let provider = try uiProvider(conversationID: conversationID) {
            return try await provider.readUISurfaceChanges(identity: identity, baseRevision: baseRevision)
        }
        let runtime = container.applicationRuntime
        return try await Task.detached { try runtime.readUISurfaceChanges(identity: identity, baseRevision: baseRevision) }.value
    }

    func readUISurfaceRevision(_ reference: AppleUISurfaceReference) async throws -> AppleUISnapshot<AgentCoreJSONValue>? {
        guard let conversationID = UUID(uuidString: reference.identity.owner.conversation_id) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        if let provider = try uiProvider(conversationID: conversationID) {
            return try await provider.readUISurfaceRevision(reference)
        }
        let runtime = container.applicationRuntime
        return try await Task.detached {
            try runtime.readUISurfaceRevision(identity: reference.identity, revision: reference.revision)
        }.value
    }

    var uiIntentJournal: AppleUIIntentJournal<AgentCoreJSONValue> {
        let runtime = container.applicationRuntime
        return AppleUIIntentJournal(read: { key in
            try runtime.productSetting(key: key).map { ($0.valueJSON, $0.revision) }
        }, write: { key, json, revision in
            _ = try runtime.putProductSettingChecked(key: key, valueJSON: json, expectedRevision: revision,
                updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000))
        })
    }

    func uiIntentSource(identity: AppleUISurfaceIdentity) throws -> AppleUIIntentSource {
        guard let conversation = UUID(uuidString: identity.owner.conversation_id) else { throw IOSApplicationRuntimeError.invalidResponse }
        if let provider = try uiProvider(conversationID: conversation) { return provider.uiIntentSource }
        return AppleUIIntentSource(hostID: nil, address: container.applicationRuntime.databaseURL.path, certificate: nil, clientID: nil)
    }

    func pendingUIInteraction(identity: AppleUISurfaceIdentity) throws -> AppleUISubmission<AgentCoreJSONValue>? {
        try uiIntentJournal.pending(identity: identity, source: uiIntentSource(identity: identity))
    }

    func submitUIInteraction(_ input: AppleUISubmission<AgentCoreJSONValue>) async -> AppleUISubmissionOutcome<AgentCoreJSONValue> {
        do {
            let source = try uiIntentSource(identity: input.interaction.identity)
            let journal = uiIntentJournal
            try journal.stage(input, source: source)
            let outcome = await deliverUIInteraction(input, source: source)
            switch outcome {
            case .committed, .rejected: try journal.retire(input, source: source)
            case .unknown: break
            }
            return outcome
        } catch { return .unknown(error.localizedDescription) }
    }

    func deliverUIInteraction(_ input: AppleUISubmission<AgentCoreJSONValue>, source: AppleUIIntentSource) async -> AppleUISubmissionOutcome<AgentCoreJSONValue> {
        guard let conversationID = UUID(uuidString: input.interaction.identity.owner.conversation_id) else {
            return .rejected("Invalid conversation identity")
        }
        var localCommandStarted = false
        do {
            guard try uiIntentSource(identity: input.interaction.identity) == source else {
                return .unknown(NSLocalizedString("a2ui.intent.source_changed", value: "Conversation source changed. Connect to the original Host to check the submission.", comment: "UI interaction source changed"))
            }
            if let provider = try uiProvider(conversationID: conversationID) {
                let outcome = await provider.submitUIInteraction(input)
                if case .committed(let receipt) = outcome, receipt.queued_submission_id != nil {
                    let execution = ensureExecutionForConversation(conversationID)
                    execution?.remoteUIWakeSuppressed = false
                    execution?.wakeRemoteUIQueue()
                }
                return outcome
            }
            localCommandStarted = true
            let runtime = container.applicationRuntime
            let receipt = try await Task.detached { try runtime.submitUIInteraction(input) }.value
            if let commandID = receipt.queued_submission_id {
                dispatchQueuedUIInput(conversationID: conversationID, commandID: commandID)
            }
            return .committed(receipt)
        } catch IOSApplicationRuntimeError.rejected(let message) { return localCommandStarted ? .rejected(message) : .unknown(message) }
        catch IOSApplicationRuntimeError.revisionConflict {
            return .rejected(NSLocalizedString("a2ui.form.updated", value: "Form updated. Confirm again before submitting.", comment: "Form updated revision conflict"))
        }
        catch { return .unknown(error.localizedDescription) }
    }


    func cancelRejectedUIQueue() {
        if !isConversationExecution { selectedExecution?.cancelRejectedUIQueue(); return }
        guard let pending = rejectedUIQueue, pending.conversationID == currentConversationId else { return }
        Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                guard try self.uiProvider(conversationID: pending.conversationID)?.uiIntentSource == pending.provider.uiIntentSource,
                      try self.uiSourceEpoch(conversationID: pending.conversationID, provider: pending.provider) == pending.sourceStoreEpoch else {
                    throw IOSApplicationRuntimeError.rejected("The original queued form Host changed")
                }
                try await pending.provider.cancelQueuedUIInput(conversationID: pending.conversationID.uuidString,
                    expectedSourceStoreEpoch: pending.sourceStoreEpoch, commandID: pending.receipt.identity.submission_id, requestDigest: pending.receipt.request_digest)
                guard self.rejectedUIQueue?.receipt.identity == pending.receipt.identity,
                      self.rejectedUIQueue?.receipt.request_digest == pending.receipt.request_digest else { return }
                self.rejectedUIQueue = nil
                self.remoteUIWakeSuppressed = false
                if self.currentConversationId == pending.conversationID,
                   (try? self.uiProvider(conversationID: pending.conversationID)?.uiIntentSource) == pending.provider.uiIntentSource {
                    self.remoteRunObservationError = nil
                    self.wakeRemoteUIQueue()
                }
            } catch {
                if self.currentConversationId == pending.conversationID,
                   self.rejectedUIQueue?.receipt.identity == pending.receipt.identity,
                   self.rejectedUIQueue?.receipt.request_digest == pending.receipt.request_digest {
                    self.remoteRunObservationError = error.localizedDescription
                }
            }
        }
    }

    func wakeRemoteUIQueue() {
        guard !remoteUIWakeSuppressed else { return }
        remoteUIWakeRequested = true
        guard isConversationExecution, !messageInFlight, remoteUIWakeTask == nil, remoteObservationForeground,
              let conversationID = currentConversationId else { return }
        remoteUIWakeTask = Task { @MainActor [weak self] in
            guard let self else { return }
            self.remoteUIWakeRequested = false
            defer {
                self.remoteUIWakeTask = nil
                if self.remoteUIWakeRequested { self.wakeRemoteUIQueue() }
            }
            do {
                var dispatchOwner: (IOSRemoteSubmissionIdentity, String)?
                while !Task.isCancelled && !self.remoteUIWakeSuppressed && self.remoteObservationForeground && self.currentConversationId == conversationID {
                    guard !self.messageInFlight, !self.processingState.blocksInput,
                          !self.remoteObservationUnresolved, self.observedRemoteRun == nil,
                          self.deviceAgentCoordinator == nil,
                          let store = self.container.conversationStore as? any ConversationRemoteTurnStore,
                          let conversation = try self.container.conversationStore?.getConversation(conversationId: conversationID),
                          conversation.executionBackend == "nola",
                          let provider = try self.uiProvider(conversationID: conversationID) else { return }
                    if let pending = try store.remoteSubmissionIntent(conversationID: conversationID.uuidString),
                       pending.phase == "prepared" || pending.phase == "bound" { return }
                    guard let sourceEpoch = try self.uiSourceEpoch(conversationID: conversationID, provider: provider) else { return }
                    let queue = try await provider.idleUIQueueHead(conversationID: conversationID.uuidString, expectedSourceStoreEpoch: sourceEpoch)
                    guard try self.uiSourceEpoch(conversationID: conversationID, provider: provider) == sourceEpoch else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    guard let head = queue.head,
                          head.kind == "user_input", head.user_message_id == "ui:\(head.command_id):user" else { return }
                    if let dispatch = queue.dispatch {
                        if let owner = dispatchOwner {
                            guard owner.0 == dispatch.identity, owner.1 == dispatch.request_digest else { throw IOSApplicationRuntimeError.invalidResponse }
                        } else { dispatchOwner = (dispatch.identity, dispatch.request_digest) }
                        guard let observed = try await provider.submissionReceipt(identity: dispatch.identity,
                            digest: dispatch.request_digest, cancel: false) else {
                            throw IOSApplicationRuntimeError.rejected("The original form dispatch receipt is unavailable")
                        }
                        guard !Task.isCancelled, self.currentConversationId == conversationID,
                              !self.remoteUIWakeSuppressed, self.remoteObservationForeground,
                              try self.uiProvider(conversationID: conversationID)?.uiIntentSource == provider.uiIntentSource else { return }
                        switch observed.phase {
                        case "admitted":
                            try store.adoptObservedRemoteRun(observed)
                            self.startRemoteRunObservation(provider: provider, store: store, conversationID: conversationID)
                            return
                        case "rejected", "cancelled":
                            self.rejectedUIQueue = (conversationID, provider, sourceEpoch, observed)
                            self.remoteUIWakeSuppressed = true
                            self.remoteRunObservationError = NSLocalizedString("a2ui.queue.not_executed", value: "The form action was not executed because the original request was rejected or cancelled.", comment: "Queued UI action rejected")
                            return
                        case "prepared":
                            try await Task.sleep(nanoseconds: 1_000_000_000)
                            continue
                        default: throw IOSApplicationRuntimeError.invalidResponse
                        }
                    }
                    guard dispatchOwner == nil else { throw IOSApplicationRuntimeError.invalidResponse }
                    let now = Int64(Date().timeIntervalSince1970 * 1_000)
                    if let until = head.lease_until_ms, until > now {
                        try await Task.sleep(nanoseconds: UInt64(min(until - now, 30_000)) * 1_000_000)
                        continue
                    }
                    try Task.checkCancellation()
                    guard !self.remoteUIWakeSuppressed, self.remoteObservationForeground, self.currentConversationId == conversationID,
                          try self.uiProvider(conversationID: conversationID)?.uiIntentSource == provider.uiIntentSource,
                          ((self.effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider)?.uiIntentSource == provider.uiIntentSource else { return }
                    self.remoteQueuedUIIdentity = .init(queuedSubmissionID: head.command_id,
                        userMessageID: "ui:\(head.command_id):user")
                    defer { self.remoteQueuedUIIdentity = nil }
                    guard let text = head.submission_text, !text.isEmpty else { throw IOSApplicationRuntimeError.invalidResponse }
                    _ = try await self.processMessage(text, inputOrigin: .interactiveUser)
                    return
                }
            } catch is CancellationError { }
            catch {
                self.logger.log(.warn, "ChatManager", "Remote UI queue remains pending", metadata: ["error": error.localizedDescription])
            }
        }
    }


    /// Finish the current owner before admitting another Run. The canonical
    /// checkpoint is the queue; this task is only a foreground wake-up.
    func scheduleQueuedSuccessorIfReady() {
        guard isConversationExecution, queuedSuccessorReady, queuedSuccessorTask == nil,
              !messageInFlight, deviceAgentCoordinator == nil,
              let conversationID = currentConversationId else { return }
        queuedSuccessorTask = Task { [weak self] in
            guard let self else { return }
            defer { self.queuedSuccessorTask = nil }
            do {
                while self.queuedSuccessorReady && !Task.isCancelled {
                    guard self.currentConversationId == conversationID,
                          !self.messageInFlight, self.deviceAgentCoordinator == nil else { return }
                    self.queuedSuccessorReady = false
                    let runtime = self.container.applicationRuntime
                    let accepted = try runtime.executeAgentCommand(.object([
                        "type": .string("promote_queued_assistant_turn"),
                        "input": .object(["conversation_id": .string(conversationID.uuidString),
                            "created_at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))])]))
                    if accepted == .null {
                        // An action can arrive after the predecessor's last
                        // boundary poll. It remains in the external FIFO, not
                        // the checkpoint successor queue just inspected.
                        let head = try runtime.executeAgentCommand(.object([
                            "type": .string("peek_agent_command"),
                            "session_id": .string(conversationID.uuidString)]))
                        guard case .object(let headFields) = head,
                              headFields["kind"] == .string("user_input"),
                              case .string(let commandID)? = headFields["command_id"] else { return }
                        try await self.processQueuedUIInput(commandID: commandID)
                        continue
                    }
                    guard case .object(let fields) = accepted,
                          case .object(let begin)? = fields["begin"],
                          begin["conversation_id"] == .string(conversationID.uuidString),
                          case .string(let runID)? = begin["run_id"],
                          case .string(let userID)? = begin["user_message_id"],
                          begin["assistant_message_id"] == .string("\(runID):assistant") else {
                        throw DeviceAgentCoordinatorError.invalidTransition
                    }
                    let identity = IOSCanonicalAgentTurnIdentity(queuedSubmissionID: runID, userMessageID: userID)
                    let application = IOSCanonicalAgentApplication(store: runtime,
                        descriptor: .init(conversationID: conversationID.uuidString, conversationTitle: "",
                            identity: identity, userText: "", userContentJSON: nil, contextCheckpointID: nil,
                            boundRunID: runID))
                    let frozen = try application.loadExactRunInvocation()
                    guard let sessionID = frozen.coreSessionID else { throw DeviceAgentCoordinatorError.invalidTransition }
                    let prepared = try IOSPreparedRunModel.recover(frozen, using: runtime)
                    self.activeGenerationId &+= 1
                    self.observeCommittedAssistant(conversationID: conversationID.uuidString,
                        assistantMessageID: identity.assistantMessageID, generation: self.activeGenerationId)
                    try Task.checkCancellation()
                    self.messageInFlight = true
                    do {
                        _ = try await self.runDeviceAgentTurn(sessionId: sessionID, input: "", history: [],
                            conversationId: conversationID, preparedModel: prepared, turnIdentity: identity,
                            persistedUserText: "", userContentJSON: nil, inputOrigin: .interactiveUser, recovering: frozen)
                        self.messageInFlight = false
                    } catch {
                        self.messageInFlight = false
                        throw error
                    }
                }
            } catch {
                // Admission may already be committed. Preserve that exact Run;
                // never retry it as a fresh composer submission.
                self.logger.log(.warn, "ChatManager", "Queued successor requires recovery",
                    metadata: ["conversationId": conversationID.uuidString, "error": error.localizedDescription])
                self.processingState = .error(error.localizedDescription)
            }
        }
    }


    /// Dispatch is owned by the conversation execution, not the selected page.
    func dispatchQueuedUIInput(conversationID: UUID, commandID: String) {
        guard let execution = ensureExecutionForConversation(conversationID) else { return }
        Task { [weak execution] in
            guard let execution else { return }
            do { try await execution.processQueuedUIInput(commandID: commandID) }
            catch {
                execution.logger.log(.error, "ChatManager", "Queued UI input dispatch failed",
                    metadata: ["error": error.localizedDescription])
                execution.processingState = .error(error.localizedDescription)
            }
        }
    }

    func processQueuedUIInput(commandID: String) async throws {
        guard isConversationExecution, let conversationID = currentConversationId,
              !messageInFlight, !processingState.blocksInput, deviceAgentCoordinator == nil,
              getCurrentModel()?.isWebBackend != true else { return }
        let runtime = container.applicationRuntime
        let projection = try runtime.loadConversationProjectionV1(id: conversationID.uuidString)
        guard projection.activeRun == nil else { return } // Active owner consumes its boundary queue.
        let head = try runtime.executeAgentCommand(.object([
            "type": .string("peek_agent_command"), "session_id": .string(conversationID.uuidString)]))
        guard case .object(let fields) = head, fields["command_id"] == .string(commandID) else { return }
        let now = Int64(Date().timeIntervalSince1970 * 1_000)
        let leaseOwner = "ios-ui:\(UUID().uuidString.lowercased())"
        let claimed = try runtime.executeAgentCommand(.object([
            "type": .string("claim_next_agent_command"), "session_id": .string(conversationID.uuidString),
            "lease_owner": .string(leaseOwner), "now_ms": .signedInteger(now),
            "lease_until_ms": .signedInteger(now + 300_000)]))
        guard claimed != .null else { return }
        // Release only this dispatcher's lease on decode/admission failure or
        // after completion. A consumed command makes this an idempotent no-op.
        defer {
            if case .object(let leaseFields) = claimed,
               leaseFields["session_id"] == .string(conversationID.uuidString),
               leaseFields["lease_owner"] == .string(leaseOwner),
               case .string(let claimedID)? = leaseFields["command_id"] {
                _ = try? runtime.executeAgentCommand(.object([
                    "type": .string("release_agent_command_lease"),
                    "session_id": .string(conversationID.uuidString),
                    "command_id": .string(claimedID), "lease_owner": .string(leaseOwner)]))
            }
        }

        struct Lease: Decodable {
            let session_id: String; let command_id: String; let lease_owner: String
            let delivery_attempt: Int64; let payload_json: String
        }
        let lease = try JSONDecoder().decode(Lease.self, from: JSONEncoder().encode(claimed))
        let envelope = try JSONDecoder().decode(AppleUIQueuedSubmission.self, from: Data(lease.payload_json.utf8))
        guard lease.session_id == conversationID.uuidString, lease.command_id == commandID,
              lease.lease_owner == leaseOwner, lease.delivery_attempt > 0 else {
            throw IOSApplicationRuntimeError.rejected("Invalid queued UI input identity")
        }
        let item = try envelope.item(commandID: commandID)
        queuedUIInput = (.init(commandID: commandID, leaseOwner: leaseOwner, deliveryAttempt: lease.delivery_attempt),
            .init(queuedSubmissionID: commandID, userMessageID: item.id))
        defer { queuedUIInput = nil }
        _ = try await processMessage(item.action.summary, inputOrigin: .interactiveUser)
    }

    /// Core is authoritative after cancellation, errors, and cold recovery.
    /// Check before optimistic UI staging and again at the execution boundary.
    func validateNewMessageAdmission() throws {
        if !isConversationExecution {
            try selectedExecution?.validateNewMessageAdmission()
            return
        }
        guard let conversationID = currentConversationId,
              selectedModelInfo?.isWebBackend != true else { return }
        try Self.validateLocalRunAdmission(runtime: container.applicationRuntime, conversationID: conversationID.uuidString)
    }

    static func validateLocalRunAdmission(runtime: IOSApplicationRuntime, conversationID: String) throws {
        let active = try runtime.executeAgentCommand(.object([
            "type": .string("active_run"), "conversation_id": .string(conversationID)
        ]))
        guard active != .null else { return }
        guard let conversation = UUID(uuidString: conversationID), let run = active.objectFields?["run_id"]?.stringScalar else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        throw IOSLocalRunAdmissionError.blocked(conversation: conversation, run: run)
    }

    func handleBlockedLocalRun(conversationID: UUID, runID: String) async throws {
        guard currentConversationId == conversationID else { return }
        if !isConversationExecution {
            guard let execution = selectedExecution else { throw DeviceAgentCoordinatorError.invalidTransition }
            try await execution.handleBlockedLocalRun(conversationID: conversationID, runID: runID)
            return
        }
        let store = container.applicationRuntime
        let active = try store.executeAgentCommand(.object([
            "type": .string("active_run"), "conversation_id": .string(conversationID.uuidString)
        ]))
        guard let fields = active.objectFields, fields["run_id"]?.stringScalar == runID else { return }
        if deviceAgentCoordinator != nil {
            guard processingState.blocksInput, let owner = committedAssistantOwner,
                  owner.assistantMessageID == fields["assistant_message_id"]?.stringScalar,
                  owner.conversationID == conversationID.uuidString else {
                throw DeviceAgentCoordinatorError.invalidTransition
            }
            cancelCurrentGeneration()
            return
        }
        try requireLocalRecoveryOwner(conversationID)
        guard try store.pendingUnknownEffectRecovery(conversationID: conversationID.uuidString) == nil,
              fields["kind"]?.stringScalar == "conversation",
              let assistant = fields["assistant_message_id"]?.stringScalar,
              let digest = fields["invocation_config_digest"]?.stringScalar else {
            throw DeviceAgentCoordinatorError.invalidTransition
        }
        let operation = IOSCanonicalCancellationOperation(conversationID: conversationID.uuidString,
            runID: runID, assistantMessageID: assistant, invocationConfigDigest: digest,
            cancellationID: UUID().uuidString, transitionID: UUID().uuidString,
            committedAtMs: Int64(Date().timeIntervalSince1970 * 1000), reason: "cancelled_by_user")
        _ = try store.executeAgentCommand(operation.commandRequiringForegroundOwner)
        try Self.validateLocalRunAdmission(runtime: store, conversationID: conversationID.uuidString)
        processingState = .idle
    }

}

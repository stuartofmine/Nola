// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Host/local permission configuration, permission interactions, and hybrid device tool execution for ChatManager.
//
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

extension ChatManager {
    func readPermissionConfigurationOwner(conversationID: UUID, execution: ChatManager) throws -> IOSPermissionConfigurationOwner {
        guard let store = container.conversationStore as? any ConversationRemoteTurnStore else {
            if execution.permissionConfigurationOwner != .unknown { execution.permissionConfigurationOwner = .unknown }
            throw IOSApplicationRuntimeError.rejected("The canonical permission owner is unavailable")
        }
        let provider = execution.remoteSubmissionProviders[conversationID.uuidString]
            ?? (execution.effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        do {
            let intent = try store.remoteSubmissionIntent(conversationID: conversationID.uuidString)
            let knownRun = execution.observedRemoteRun?.run_id
                ?? (intent?.phase == "admitted" ? intent?.identity.submission_id : nil)
                ?? execution.agentCoreSnapshot?.turnId
            let facts = try IOSPermissionConfigurationOwner.read(conversationID: conversationID.uuidString,
                hostID: provider?.journalSourceHostID, clientID: provider?.observationClientID,
                unresolvedRunID: knownRun, sourceUnconfirmed: execution.remoteObservationUnresolved ||
                    intent?.phase == "prepared" || intent?.phase == "bound",
                execute: store.executeRemoteJournalCommand)
            if case .remote(let identity) = facts, let observed = execution.observedRemoteRun {
                guard observed.run_id == identity.submission_id,
                      observed.submission_receipt?.identity == identity,
                      observed.submission_receipt?.phase == "admitted" else { throw IOSApplicationRuntimeError.invalidResponse }
            }
            if let conversation = try container.conversationStore?.getConversation(conversationId: conversationID) {
                permissionCommittedModes[conversationID] = conversation.permissionMode
                execution.permissionCommittedModes[conversationID] = conversation.permissionMode
            }
            if execution.permissionConfigurationOwner != facts { execution.permissionConfigurationOwner = facts }
            return facts
        } catch {
            if execution.permissionConfigurationOwner != .unknown { execution.permissionConfigurationOwner = .unknown }
            throw error
        }
    }

    func refreshPermissionOwnerProjection(conversationID: UUID) {
        guard let facts = try? readPermissionConfigurationOwner(conversationID: conversationID, execution: self),
              case .remote(let identity) = facts,
              let provider = remoteSubmissionProviders[conversationID.uuidString]
                ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider else { return }
        guard let requestID = permissionHydration[conversationID, default: .init()].begin(identity) else { return }
        Task { @MainActor [weak self] in
            guard let self else { return }
            var offline = false
            defer {
                self.permissionHydration[conversationID, default: .init()].finish(
                    identity, request: requestID, succeeded: false, offline: offline)
            }
            do {
                let saved = try await provider.permissionConfiguration(owner: identity)
                guard self.permissionConfigurationOwner == .remote(identity),
                      self.permissionHydration[conversationID, default: .init()].finish(identity, request: requestID, succeeded: true) else { return }
                self.remotePermissionConfigurations[conversationID] = saved
                self.remotePermissionCommitRevisions[conversationID] = saved.configuration_revision
                guard let mode = self.permissionCommittedModes[conversationID] else { return }
                self.observeRemotePermissionPolicy(conversationID: conversationID, execution: self,
                    provider: provider, identity: identity, saved: saved, mode: mode)
            } catch {
                // Throttle automatic reads only. Never infer permission from a failed request.
                offline = (error as? URLError).map { $0.code != .cancelled } ?? false
            }
        }
    }

    func permissionConfigurationStatus(conversationID: UUID?) -> String {
        guard let owner = conversationID else { return "saved" }
        let execution = executionForConversation(owner) ?? self
        guard let mode = execution.permissionCommittedModes[owner] ?? permissionCommittedModes[owner] else { return "checking" }
        switch execution.permissionConfigurationOwner {
        case .unknown: return "checking"
        case .inactive: return "saved"
        case .remote(let identity):
            guard let remote = execution.remotePermissionConfigurations[owner] ?? remotePermissionConfigurations[owner],
                  remote.active_run_id == nil || remote.active_run_id == identity.submission_id else { return "checking" }
            guard remote.configuration_revision >= (remotePermissionCommitRevisions[owner] ?? remote.configuration_revision) else { return "checking" }
            switch remote.state {
            case .inactive: return "saved"
            case .pending: return "pending"
            case .active: return "active"
            }
        case .local(let runID):
            guard execution.agentCoreSnapshot?.turnId == runID else { return "pending" }
        }
        let currentRun = execution.agentCoreSnapshot?.turnId
        let targetRevision = permissionConfigurationRunIDs[owner].flatMap {
            $0 == currentRun ? permissionConfigurationRevisions[owner] : nil
        }
        guard let snapshot = execution.agentCoreSnapshot,
              snapshot.sessionId.flatMap(UUID.init(uuidString:)) == owner,
              let policy = snapshot.permissions?.activePolicy,
              policy.runID == snapshot.turnId, policy.profile == mode,
              policy.configurationRevision >= (targetRevision ?? 0) else { return "pending" }
        return "active"
    }

    public func resolveHostPermissionRequest(requestId: String, _ decision: HostAgentPermissionDecision) {
        if !isConversationExecution, let selectedExecution {
            selectedExecution.resolveHostPermissionRequest(requestId: requestId, decision); return
        }
        hostPermissionSession.resolve(requestID: requestId, decision: decision)
    }

    /// Captured when a card is rendered, not resolved through mutable selection
    /// when a delayed tap arrives. A replacement request with the same ID is
    /// still a different authorization question and is rejected.
    func permissionDecisionHandler(
        localRequest: IOSAgentPermissionRequest?, hostRequest: HostAgentPermissionRequest?
    ) -> (String, HostAgentPermissionDecision) -> Void {
        { [weak self] requestID, decision in
            guard let self, self.isConversationExecution else { return }
            if let localRequest, localRequest.presentationID == requestID,
               self.localAgentPermissionRequest == localRequest {
                switch decision {
                case .allowOnce: self.resolveLocalAgentPermission(requestId: requestID, .allowOnce)
                case .allowConversation: self.resolveLocalAgentPermission(requestId: requestID, .allowConversation)
                case .allowAlways:
                    self.resolveLocalAgentPermission(
                        requestId: requestID,
                        AgentCorePermissionDecision(rawValue: "allow_always") ?? .allowConversation
                    )
                case .deny, .returnToComposer: self.resolveLocalAgentPermission(requestId: requestID, .deny)
                case .provideInstruction(let instruction):
                    self.provideLocalAgentPermissionInstruction(requestId: requestID, instruction)
                }
            } else if let hostRequest, hostRequest.id == requestID,
                      self.pendingHostPermissionRequest == hostRequest {
                self.resolveHostPermissionRequest(requestId: requestID, decision)
            }
        }
    }

    static func hostPermissionDecisionPayload(
        for request: HostAgentPermissionRequest,
        decision: HostAgentPermissionDecision
    ) -> [String: Any] {
        IOSHostPermissionSession.decisionPayload(for: request, decision: decision)
    }

    static func hostPermissionDecisionPayload(for request: HostAgentPermissionRequest, allow: Bool) -> [String: Any] {
        hostPermissionDecisionPayload(for: request, decision: allow ? .allowOnce : .deny)
    }

    static func canResumeHostPermission(permissionResumeCount: Int, maxPermissionResumes: Int) -> Bool {
        maxPermissionResumes <= 0 || permissionResumeCount < maxPermissionResumes
    }

    func isHostPermissionResumeConversationAvailable(_ conversationId: UUID?) -> Bool {
        guard let conversationId else {
            return true
        }
        guard let store = container.conversationStore else {
            return true
        }
        return (try? store.getConversation(conversationId: conversationId)) != nil
    }

    func markHostPermissionResumeUnavailable() {
        currentResponse = ""
        thinking = ""
        thinkingFinished = true
        processingState = .error(
            NSLocalizedString(
                "chat.agent.permission_resume_failed",
                value: "The conversation is no longer available, so the authorized host tool run could not resume.",
                comment: "Host tool permission resume unavailable message"
            )
        )
    }

    /// Starting a replacement ask cancels only the old interaction. The SSE consumer
    /// never awaits HTTP delivery, so a lost acknowledgement cannot hide its successor.
    @discardableResult
    func startHostPermissionInteraction(
        _ request: HostAgentPermissionRequest,
        conversationId: UUID?,
        isCurrent: @escaping () -> Bool,
        send: @escaping ([String: Any]) async throws -> Void,
        onSubmitted: @escaping (HostAgentPermissionDecision) -> Void = { _ in }
    ) -> Task<Void, Never> {
        hostPermissionSession.start(
            request,
            conversationID: conversationId,
            isCurrent: isCurrent,
            send: send,
            onSubmitted: onSubmitted
        ) { [weak self] request, error in
            self?.logger.log(
                .warn,
                "ChatManager",
                "Permission response failed; waiting for retry",
                metadata: ["requestId": request.id, "error": error.localizedDescription]
            )
        }
    }

    func cancelHostPermissionInteraction(requestId: String? = nil) {
        hostPermissionSession.cancel(requestID: requestId)
    }

    func submitHostPermissionInteraction(
        _ request: HostAgentPermissionRequest,
        conversationId: UUID?,
        isCurrent: () -> Bool,
        send: ([String: Any]) async throws -> Void
    ) async throws -> HostAgentPermissionDecision {
        try await hostPermissionSession.submit(
            request,
            conversationID: conversationId,
            isCurrent: isCurrent,
            send: send
        ) { [weak self] request, error in
            self?.logger.log(
                .warn,
                "ChatManager",
                "Permission response failed; waiting for retry",
                metadata: ["requestId": request.id, "error": error.localizedDescription]
            )
        }
    }


    public func setPermissionModeForCurrentConversation(_ mode: IOSPermissionMode) async throws {
        guard let conversationID = currentConversationId else {
            draftPermissionMode = mode
            return
        }
        guard let store = container.conversationStore,
              let conversation = try store.getConversation(conversationId: conversationID) else {
            throw IOSApplicationRuntimeError.rejected("Select a conversation before editing permissions")
        }
        let execution = executionForConversation(conversationID) ?? self
        execution.permissionHydration[conversationID, default: .init()].invalidate()
        let policyOwner = try readPermissionConfigurationOwner(conversationID: conversationID, execution: execution)
        if case .remote(let identity) = policyOwner {
                guard let provider = execution.remoteSubmissionProviders[conversationID.uuidString]
                    ?? (execution.effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider,
                      provider.journalSourceHostID == identity.source_host_id,
                      provider.observationClientID == identity.client_id else {
                    throw IOSApplicationRuntimeError.rejected("The active Host permission owner must be reconnected before saving")
                }
                let baseline = try await provider.permissionConfiguration(owner: identity)
                guard try readPermissionConfigurationOwner(conversationID: conversationID, execution: execution) == policyOwner else {
                    throw IOSApplicationRuntimeError.rejected("The permission Run owner changed before saving")
                }
                let saved = if baseline.permission_profile == mode { baseline } else {
                    try await provider.permissionConfiguration(owner: identity,
                        expectedRevision: baseline.configuration_revision, profile: mode)
                }
                remotePermissionCommitRevisions[conversationID] = saved.configuration_revision
                remotePermissionConfigurations[conversationID] = saved
                execution.remotePermissionCommitRevisions[conversationID] = saved.configuration_revision
                execution.remotePermissionConfigurations[conversationID] = saved
                execution.permissionHydration[conversationID, default: .init()].confirm(identity)
                observeRemotePermissionPolicy(conversationID: conversationID, execution: execution,
                    provider: provider, identity: identity, saved: saved, mode: mode)
        } else if let provider = (execution.remoteSubmissionProviders[conversationID.uuidString]
            ?? (execution.effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider) {
            _ = try await provider.patchConversationControlState(
                conversationID: conversationID.uuidString,
                patch: AppleConversationControlPatch(permissionProfile: mode.rawValue)
            )
        }
        guard try readPermissionConfigurationOwner(conversationID: conversationID, execution: execution) == policyOwner else {
            throw IOSApplicationRuntimeError.rejected("The permission Run owner changed before the local mirror save")
        }
        if let expectedRevision = conversation.configurationRevision,
           let permissionStore = store as? any ConversationPermissionStore {
            let sourceHostID: String?
            if case .remote(let identity) = policyOwner { sourceHostID = identity.source_host_id }
            else { sourceHostID = nil }
            try permissionStore.setConversationPermission(.init(conversationID: conversationID.uuidString,
                expectedRevision: expectedRevision, expectedRunID: policyOwner.runID, expectedSourceHostID: sourceHostID,
                profile: mode.rawValue, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1000)))
            guard let committed = try store.getConversation(conversationId: conversationID),
                  committed.permissionMode == mode, let revision = committed.configurationRevision else {
                throw IOSApplicationRuntimeError.rejected("Permission save was not confirmed; your selection is retained")
            }
            permissionConfigurationRevisions[conversationID] = revision
            permissionCommittedModes[conversationID] = committed.permissionMode
            execution.permissionCommittedModes[conversationID] = committed.permissionMode
            permissionConfigurationRunIDs[conversationID] = policyOwner.runID
        } else {
            _ = try container.applicationRuntime.patchConversationControlState(
                conversationID: conversationID.uuidString,
                patch: AppleConversationControlPatch(permissionProfile: mode.rawValue)
            )
            permissionCommittedModes[conversationID] = mode
            execution.permissionCommittedModes[conversationID] = mode
            permissionConfigurationRunIDs[conversationID] = policyOwner.runID
        }
        if let coordinator = executionForConversation(conversationID)?.deviceAgentCoordinator {
            do { try await coordinator.refreshPermissionPolicy() }
            catch {
                logger.log(.warn, "ChatManager", "Permissions saved; the active Run has not confirmed the update", metadata: [
                    "conversationId": conversationID.uuidString, "error": error.localizedDescription,
                ])
            }
        }
    }

    func observeRemotePermissionPolicy(conversationID: UUID, execution: ChatManager,
                                               provider: WebAgentProvider, identity: IOSRemoteSubmissionIdentity,
                                               saved: IOSRemotePermissionConfiguration, mode: IOSPermissionMode) {
        permissionPolicyObservationTasks[conversationID]?.cancel()
        // Source ACK remains observable when a later, independent mirror save fails.
        permissionPolicyObservationTasks[conversationID] = Task { @MainActor [weak self, weak execution] in
            guard let self, let execution else { return }
            var observed = saved
            while !Task.isCancelled,
                  execution.permissionConfigurationOwner == .remote(identity),
                  execution.remotePermissionCommitRevisions[conversationID] == saved.configuration_revision,
                  observed.active_run_id == identity.submission_id,
                  observed.state == .pending {
                do {
                    try await Task.sleep(for: .milliseconds(750))
                    let next = try await provider.permissionConfiguration(owner: identity, minimumPolicyRevision: saved.configuration_revision)
                    guard !Task.isCancelled,
                          execution.permissionConfigurationOwner == .remote(identity),
                          execution.remotePermissionCommitRevisions[conversationID] == saved.configuration_revision else { return }
                    observed = next
                    self.remotePermissionConfigurations[conversationID] = next
                    execution.remotePermissionConfigurations[conversationID] = next
                } catch { return }
            }
        }
    }


    func applyChildPermissionEvent(_ event: IOSChildPermissionEvent) async {
        switch event {
        case .requested(let request, let coordinator):
            guard let fresh = try? await coordinator.currentPermissionRequest(requestId: request.requestId),
                  fresh.childOwner == request.childOwner, fresh.presentationID == request.presentationID else { return }
            guard isConversationExecution, let owner = request.childOwner,
                  owner.parentConversationID == currentConversationId?.uuidString,
                  childPermissionCoordinators[owner] == nil || childPermissionCoordinators[owner] === coordinator else { return }
            childPermissionCoordinators[owner] = coordinator
            enqueueLocalAgentPermission(fresh)
        case .removed(let owner, let coreRequestID, let coordinator):
            guard childPermissionCoordinators[owner] === coordinator,
                  let request = localAgentPermissionQueue.first(where: { $0.childOwner == owner && $0.requestId == coreRequestID }) else { return }
            removeLocalAgentPermission(requestId: request.presentationID)
            if localAgentScopedResourceRequest?.presentationID == request.presentationID { localAgentScopedResourceRequest = nil }
            if !localAgentPermissionQueue.contains(where: { $0.childOwner == owner }) {
                childPermissionCoordinators.removeValue(forKey: owner)
            }
        }
    }

    func permissionCoordinator(for request: IOSAgentPermissionRequest) -> DeviceAgentCoordinator? {
        if let owner = request.childOwner { return childPermissionCoordinators[owner] }
        return deviceAgentCoordinator
    }

    func ownsPermission(_ request: IOSAgentPermissionRequest, coordinator: DeviceAgentCoordinator) -> Bool {
        permissionCoordinator(for: request) === coordinator
            && localAgentPermissionRequest?.presentationID == request.presentationID
    }

    public func provideLocalAgentPermissionInstruction(requestId: String, _ instruction: String) {
        if !isConversationExecution { selectedExecution?.provideLocalAgentPermissionInstruction(requestId: requestId, instruction); return }
        guard let request = localAgentPermissionRequest, request.presentationID == requestId,
              case .provideInstruction(let text)? = HostAgentPermissionDecision.validatedInstruction(instruction, requestID: request.requestId, existing: request.permissionInstructions),
              let coordinator = permissionCoordinator(for: request) else { return }
        Task { [weak self] in
            do {
                try await coordinator.providePermissionInstruction(requestId: request.requestId, instruction: text)
                guard let self, self.permissionCoordinator(for: request) === coordinator else { return }
                self.removeLocalAgentPermission(requestId: request.presentationID)
            } catch { self?.logger.log(.warn, "ChatManager", "Permission instruction failed", metadata: ["error": error.localizedDescription]) }
        }
    }

    public func resolveLocalAgentPermission(requestId: String, _ decision: AgentCorePermissionDecision) {
        if !isConversationExecution { selectedExecution?.resolveLocalAgentPermission(requestId: requestId, decision); return }
        if let continuation = coreAgentApprovalContinuations.removeValue(forKey: requestId) {
            if pendingHostPermissionRequest == nil { hostPermissionSubmissionError = nil }
            removeLocalAgentPermission(requestId: requestId)
            continuation.resume(returning: decision)
            return
        }
        guard let request = localAgentPermissionRequest, request.presentationID == requestId,
              let coordinator = permissionCoordinator(for: request) else { return }
        localAgentPermissionDecisions[request.presentationID] = decision
        if pendingHostPermissionRequest == nil { hostPermissionSubmissionError = nil }
        Task { [weak self] in
            guard let self, self.ownsPermission(request, coordinator: coordinator) else { return }
            if decision == .deny {
                await self.dispatchLocalAgentPermission(request: request, decision: .deny, grant: nil, coordinator: coordinator)
                return
            }
            do {
                let fresh = try await coordinator.currentPermissionRequest(requestId: request.requestId)
                guard self.ownsPermission(request, coordinator: coordinator), fresh.childOwner == request.childOwner else { return }
                let outcome = await self.agentCorePermissionBroker.resolve(fresh, userApproved: true)
                guard self.ownsPermission(request, coordinator: coordinator) else { return }
                await self.applyLocalAgentPermissionOutcome(outcome, request: fresh, coordinator: coordinator)
            } catch {
                // A stale/unknown receiver is not a denial. Keep the pending
                // question available for exact recovery rather than inventing consent.
                if self.ownsPermission(request, coordinator: coordinator), self.pendingHostPermissionRequest == nil {
                    self.hostPermissionSubmissionError = error.localizedDescription
                }
                self.logger.log(.warn, "ChatManager", "Permission refresh failed", metadata: ["error": error.localizedDescription])
            }
        }
    }

    public func resolveLocalAgentScopedResource(url: URL?, request: IOSAgentPermissionRequest) {
        if !isConversationExecution { selectedExecution?.resolveLocalAgentScopedResource(url: url, request: request); return }
        guard localAgentScopedResourceRequest == request else { return }
        if let continuation = bridgeScopedResourceContinuation {
            let outcome = agentCorePermissionBroker.scopedResourceWasSelected(for: request, url: url)
            bridgeScopedResourceContinuation = nil
            localAgentScopedResourceRequest = nil
            if case .scopedResourceGranted(_, let grant) = outcome { continuation.resume(returning: grant) }
            else { continuation.resume(returning: nil) }
            return
        }
        guard let coordinator = permissionCoordinator(for: request) else { return }
        Task { [weak self] in
            guard let self, self.ownsPermission(request, coordinator: coordinator) else { return }
            do {
                let fresh = try await coordinator.currentPermissionRequest(requestId: request.requestId)
                guard self.ownsPermission(request, coordinator: coordinator), fresh.childOwner == request.childOwner,
                      self.localAgentScopedResourceRequest == request else { return }
                let outcome = self.agentCorePermissionBroker.scopedResourceWasSelected(for: fresh, url: url)
                await self.applyLocalAgentPermissionOutcome(outcome, request: fresh, coordinator: coordinator)
            } catch { self.logger.log(.warn, "ChatManager", "Permission scope refresh failed", metadata: ["error": error.localizedDescription]) }
        }
    }

    struct PreparedHybridDeviceTool {
        let plan: AgentCorePreparedToolPlan
        let resolvedTool: AgentCoreResolvedTool
        let permission: IOSAgentPermissionRequest
    }

    func prepareHybridDeviceTool(_ request: HostDeviceToolRequest) -> PreparedHybridDeviceTool? {
        let identity = AgentCoreExpectedIdentity(
            hostId: request.hostId,
            clientId: request.clientId,
            sessionId: request.sessionId
        )
        let resultEgressAuthorization = IOSAgentResultEgressAuthorization.explicitUserApproval(
            identity: identity,
            userApproved: hybridDeviceToolsEnabled
        )
        guard let plan = try? AgentCoreToolCatalog.prepareBoundPlan(
            for: .hybrid,
            expectedIdentity: identity,
            isForeground: UIApplication.shared.applicationState == .active,
            allowedCapabilities: hybridDeviceCapabilities,
            resultEgressAuthorization: resultEgressAuthorization,
            scopedGrants: agentCorePermissionBroker.scopedGrants
        ),
        let resolved = plan.resolvedTool(
            id: request.toolName,
            route: "device",
            hostId: request.hostId,
            clientId: request.clientId,
            sessionId: request.sessionId
        ),
        let permission = IOSAgentPermissionRequest(
            requestId: request.id,
            allowConversation: false,
            callId: request.id,
            resolvedTool: resolved,
            plan: plan,
            rationale: "Requested by paired host \(request.hostId)",
            scope: request.argsPreview
        ) else { return nil }
        return PreparedHybridDeviceTool(plan: plan, resolvedTool: resolved, permission: permission)
    }

    func executeHybridDeviceTool(
        _ request: HostDeviceToolRequest,
        prepared: PreparedHybridDeviceTool
    ) async -> IOSAgentHostCallResult {
        let permission = prepared.permission
        let outcome = await agentCorePermissionBroker.resolve(permission, userApproved: true)
        let grant: AgentCoreJSONValue?
        switch outcome {
        case .decision(_, let decision):
            guard decision != .deny else {
                return IOSAgentHostCallResult(
                    callId: request.id,
                    output: .object(["error": .string("System permission denied")]),
                    isError: true
                )
            }
            grant = nil
        case .scopedResourceGranted(_, let value):
            grant = value
        case .requiresScopedResource:
            localAgentScopedResourceRequest = permission
            grant = await withCheckedContinuation { continuation in
                bridgeScopedResourceContinuation = continuation
            }
            guard grant != nil else {
                return IOSAgentHostCallResult(
                    callId: request.id,
                    output: .object(["error": .string("No document was selected")]),
                    isError: true
                )
            }
        case .unavailable(_, let reason):
            return IOSAgentHostCallResult(
                callId: request.id,
                output: .object(["error": .string(reason)]),
                isError: true
            )
        }
        return await agentCoreHostExecutor.executeBridge(
            callId: request.id,
            arguments: request.arguments,
            grant: grant,
            resolvedTool: prepared.resolvedTool,
            plan: prepared.plan
        )
    }

    func deviceToolResultPayload(
        request: HostDeviceToolRequest,
        result: IOSAgentHostCallResult
    ) -> [String: Any] {
        let output: Any = (try? JSONEncoder().encode(result.output))
            .flatMap { try? JSONSerialization.jsonObject(with: $0) } ?? NSNull()
        return [
            "protocol_version": request.protocolVersion,
            "nonce": request.nonce,
            "request_id": request.id,
            "host_id": request.hostId,
            "client_id": request.clientId,
            "session_id": request.sessionId,
            "tool_name": request.toolName,
            "output": output,
            "error": result.isError,
        ]
    }

    func applyLocalAgentPermissionOutcome(_ outcome: IOSAgentPermissionOutcome,
        request: IOSAgentPermissionRequest, coordinator: DeviceAgentCoordinator) async {
        guard ownsPermission(request, coordinator: coordinator) else { return }
        switch outcome {
        case .decision(let requestID, let decision):
            guard requestID == request.requestId else { return }
            await dispatchLocalAgentPermission(request: request,
                decision: decision == .deny ? .deny : (localAgentPermissionDecisions[request.presentationID] ?? .deny),
                grant: nil, coordinator: coordinator)
        case .scopedResourceGranted(let requestID, let grant):
            guard requestID == request.requestId else { return }
            await dispatchLocalAgentPermission(request: request,
                decision: localAgentPermissionDecisions[request.presentationID] ?? .deny, grant: grant, coordinator: coordinator)
        case .requiresScopedResource: localAgentScopedResourceRequest = request
        case .unavailable(_, let reason):
            hostPermissionSubmissionError = reason
            logger.log(.warn, "ChatManager", "Local agent capability unavailable", metadata: ["reason": reason])
            // Broker unavailability is not a user denial and must remain retryable.
        }
    }

    func dispatchLocalAgentPermission(request: IOSAgentPermissionRequest,
        decision: AgentCorePermissionDecision, grant: AgentCoreJSONValue?, coordinator: DeviceAgentCoordinator) async {
        guard ownsPermission(request, coordinator: coordinator) else { return }
        hostPermissionSubmissionError = nil
        do {
            try await coordinator.resolvePermission(requestId: request.requestId, decision: decision, grant: grant)
            guard permissionCoordinator(for: request) === coordinator else { return }
            removeLocalAgentPermission(requestId: request.presentationID)
            if localAgentScopedResourceRequest?.presentationID == request.presentationID { localAgentScopedResourceRequest = nil }
        } catch {
            guard permissionCoordinator(for: request) === coordinator else { return }
            hostPermissionSubmissionError = error.localizedDescription
            logger.log(.warn, "ChatManager", "Device agent permission resolution failed", metadata: ["error": error.localizedDescription])
        }
    }

    func enqueueLocalAgentPermission(_ request: IOSAgentPermissionRequest) {
        guard !localAgentPermissionQueue.contains(where: { $0.presentationID == request.presentationID }) else { return }
        localAgentPermissionQueue.append(request)
        if localAgentPermissionRequest == nil { localAgentPermissionRequest = request }
    }

    func removeLocalAgentPermission(requestId: String) {
        localAgentPermissionDecisions.removeValue(forKey: requestId)
        localAgentPermissionQueue.removeAll { $0.presentationID == requestId }
        if localAgentPermissionRequest?.presentationID == requestId { localAgentPermissionRequest = localAgentPermissionQueue.first }
    }

}

enum HostPermissionPresentationPolicy {
    static func shouldPresent(
        pendingConversationID: UUID?,
        currentConversationID: UUID?
    ) -> Bool {
        pendingConversationID == currentConversationID
    }
}


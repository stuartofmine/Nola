// SPDX-License-Identifier: AGPL-3.0-only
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


    public func setPermissionModeForCurrentConversation(_ mode: ApplePermissionMode) async throws {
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
            let saved = try await provider.patchConversationControlState(
                conversationID: conversationID.uuidString,
                patch: AppleConversationControlPatch(permissionProfile: mode.rawValue)
            )
            guard AppleRemoteHostAPI.sameOwner(saved.conversationID, conversationID.uuidString),
                  saved.control.permissionProfile == mode.rawValue else { throw IOSConversationPermissionError() }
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
            let saved = try container.applicationRuntime.patchConversationControlState(
                conversationID: conversationID.uuidString,
                patch: AppleConversationControlPatch(permissionProfile: mode.rawValue)
            )
            guard AppleRemoteHostAPI.sameOwner(saved.conversationID, conversationID.uuidString),
                  saved.control.permissionProfile == mode.rawValue else { throw IOSConversationPermissionError() }
            permissionCommittedModes[conversationID] = mode
            execution.permissionCommittedModes[conversationID] = mode
            permissionConfigurationRunIDs[conversationID] = policyOwner.runID
        }
    }

    func observeRemotePermissionPolicy(conversationID: UUID, execution: ChatManager,
                                               provider: WebAgentProvider, identity: IOSRemoteSubmissionIdentity,
                                               saved: IOSRemotePermissionConfiguration, mode: ApplePermissionMode) {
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


    public func provideLocalAgentPermissionInstruction(requestId: String, _ instruction: String) {
        if !isConversationExecution { selectedExecution?.provideLocalAgentPermissionInstruction(requestId: requestId, instruction); return }
        _ = (requestId, instruction)
    }

    public func resolveLocalAgentPermission(requestId: String, _ decision: AgentCorePermissionDecision) {
        if !isConversationExecution { selectedExecution?.resolveLocalAgentPermission(requestId: requestId, decision); return }
        if let continuation = coreAgentApprovalContinuations.removeValue(forKey: requestId) {
            if pendingHostPermissionRequest == nil { hostPermissionSubmissionError = nil }
            removeLocalAgentPermission(requestId: requestId)
            continuation.resume(returning: decision)
            return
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
    }

    /// A device source grant is local to the verified host and this submission.
    /// Re-read the persisted switch at each boundary, including after OS reads.
    func sourceEgress(model: ModelInfo, identity: AgentCoreExpectedIdentity) -> IOSAgentResultEgressAuthorization? {
        guard !Task.isCancelled, hybridDeviceToolsEnabled, hybridDeviceCapabilities.contains("data_sources"),
              UIApplication.shared.applicationState == .active,
              let host = identity.hostId, let session = identity.sessionId,
              let owner = currentConversationId, UUID(uuidString: session) == owner,
              let settings = try? IOSHybridCapabilitySettings.load(store: container.applicationRuntime),
              settings.allowsDataSources(for: model, hostID: host) else { return nil }
        return .explicitUserApproval(identity: identity, userApproved: true)
    }

    func advertiseDeviceSources(in payload: inout [String: Any], model: ModelInfo,
                                identity: AgentCoreExpectedIdentity) throws -> [String: Set<String>] {
        guard let host = identity.hostId, let client = identity.clientId, let owner = identity.sessionId,
              payload["expected_host_id"] as? String == host, payload["client_id"] as? String == client,
              let session = payload["conversationId"] as? String, AppleRemoteHostAPI.sameOwner(session, owner),
              sourceEgress(model: model, identity: identity) != nil
        else { return [:] }
        let adapter = IOSDataSourceTools(fetcher: container.urlFetcher, model: model.coreName,
                                         health: IOSHealthTool(container: container), hostID: host)
        let tools = try adapter.schemas(owner: session, runtime: container.applicationRuntime)
        guard !tools.isEmpty else { return [:] }
        var offered: [String: Set<String>] = [:]
        for tool in tools {
            guard let name = tool["name"] as? String, let ids = tool["source_ids"] as? [String],
                  !ids.isEmpty, offered[name] == nil else { throw IOSApplicationRuntimeError.invalidResponse }
            offered[name] = Set(ids)
        }
        var bridge = payload["device_bridge"] as? [String: Any] ?? [:]
        let legacy = bridge["tools"] as? [[String: Any]] ?? []
        bridge["protocol_version"] = 1
        bridge["host_id"] = host
        bridge["client_id"] = client
        bridge["session_id"] = session
        bridge["allow_result_egress"] = true
        bridge["tools"] = legacy + tools.map { tool in
            var row = tool
            row["allow_result_egress"] = true
            return row
        }
        payload["device_bridge"] = bridge
        return offered
    }

    func sourceToolResult(_ request: HostDeviceToolRequest, model: ModelInfo, offeredIDs: Set<String>, approved: Bool) async -> [String: Any] {
        let identity = AgentCoreExpectedIdentity(hostId: request.hostId, clientId: request.clientId, sessionId: request.sessionId)
        var payload: [String: Any] = [
            "protocol_version": request.protocolVersion, "nonce": request.nonce, "request_id": request.id,
            "host_id": request.hostId, "client_id": request.clientId, "session_id": request.sessionId,
            "conversation_id": request.sessionId, "tool_name": request.toolName, "ok": false,
            "result": [String: Any](),
            "error_code": "permission_denied", "error": String(localized: "permission.denied")
        ]
        guard approved, request.isCurrent, let tool = IOSDataSourceTools.Tool(rawValue: request.toolName),
              let grant = sourceEgress(model: model, identity: identity),
              let args = try? request.arguments.foundationValue() else { return payload }
        let adapter = IOSDataSourceTools(fetcher: container.urlFetcher, model: model.coreName,
                                         health: IOSHealthTool(container: container), hostID: request.hostId, offeredIDs: offeredIDs)
        let reply = await adapter.respond(tool, owner: request.sessionId, runtime: container.applicationRuntime, arguments: args)
        guard request.isCurrent, grant.expiresAtMs > Int64(Date().timeIntervalSince1970 * 1_000),
              sourceEgress(model: model, identity: identity) != nil else { return payload }
        guard reply["is_error"] as? Bool == false, let output = reply["output"] as? [String: Any] else {
            payload["error_code"] = reply["error_code"] as? String ?? "source_unavailable"
            payload["error"] = reply["error"] as? String ?? String(localized: "data_sources.inline.unavailable.title")
            return payload
        }
        payload["ok"] = true
        payload["result"] = output
        payload.removeValue(forKey: "error_code")
        payload.removeValue(forKey: "error")
        return payload
    }

    struct PreparedHybridDeviceTool {
        let plan: AgentCorePreparedToolPlan
        let resolvedTool: AgentCoreResolvedTool
        let permission: IOSAgentPermissionRequest
    }

    func prepareHybridDeviceTool(_ request: HostDeviceToolRequest) -> PreparedHybridDeviceTool? {
        if let reader = IOSDataSourceTools.Tool(rawValue: request.toolName) {
            guard reader == .calendar, !hybridDeviceCapabilities.contains("data_sources"),
                  hybridDeviceCapabilities.contains("calendar") else { return nil }
        }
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
            allowedCapabilities: hybridDeviceCapabilities.subtracting(["data_sources"]),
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


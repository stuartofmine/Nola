// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatManager logic in the iOS service layer.
// - Interfaces:
//   - ChatManagerError
//   - ChatProcessingState
//   - ChatManager
// - APIs:
//   - none
//
//
//  ChatManager.swift
//  Nola
//
//

import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Owns submission preparation and process-local Run jobs for the application,
/// independently of any ChatView instance or current selection.
@MainActor final class SendConversationTurnUseCase {
    struct Prepared {
        let conversationID: UUID
        let identity: IOSCanonicalAgentTurnIdentity
        let execution: ChatManager
        let draft: ConversationComposerDraftStore.Submission
        let configurationRevision: Int64?
    }
    struct Input {
        let prompt: String
        let displayText: String
        let metadata: [String: String]?
        let attachments: [ModelInput.Attachment]
        let responseStyle: PromptResponseStyle
        let retrievalEnabled: Bool
        let preferredHostID: String
        let hybridToolsEnabled: Bool
        let hybridCapabilities: Set<String>
        var selectedExperts: [AppleMainExpertSelectionEntry] = []
        var expertMentions: AppleExpertMentions? = nil
        var expertSelectionSourceEpoch: String? = nil
    }
    private unowned let workspace: ChatManager
    private var runs: [UUID: (identity: UUID, task: Task<Void, Never>)] = [:]
    init(workspace: ChatManager) { self.workspace = workspace }

    func prepare(initialParameters: ModelParameters?,
                 drafts: inout ConversationComposerDraftStore) throws -> Prepared {
        try workspace.reconcileCommittedDraftSubmissions()
        try drafts.validateForSubmission()
        switch (workspace.currentConversationId, drafts.selected) {
        case (.some(let selected), .conversation(let draftOwner)) where selected == draftOwner: break
        case (.none, .unsent(_)): break
        default:
            throw IOSApplicationRuntimeError.rejected("Conversation selection changed. Your original draft is retained; reopen its conversation before sending.")
        }
        guard let conversationID = workspace.ensureCurrentConversation(
            language: nil, initialParameters: initialParameters, selectOnCreate: false) else {
            throw ChatManagerError.failedToCreateConversation("The conversation could not be opened. Your draft is retained.")
        }
        guard runs[conversationID] == nil,
              let execution = workspace.executionForConversation(conversationID, prepareForSubmission: true),
              execution.canBeginNewMessage else { throw DeviceAgentCoordinatorError.alreadyRunning }
        let identity = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
        let configurationRevision = workspace.conversation(for: conversationID)?.configurationRevision
        let submittedDraft = try drafts.prepareSubmission(to: conversationID, identity: identity,
            configurationRevision: configurationRevision)
        workspace.currentConversationId = conversationID
        execution.prepareAgentTrace(conversationId: conversationID, canonicalAssistantMessageID: identity.assistantMessageID)
        execution.thinking = ""
        execution.thinkingFinished = false
        execution.currentResponse = ""
        execution.hostToolEvents = []
        execution.sourceReferences = []
        return Prepared(conversationID: conversationID, identity: identity, execution: execution,
            draft: submittedDraft, configurationRevision: configurationRevision)
    }

    func start(_ prepared: Prepared, input: Input, observers: [AnyCancellable],
               completed: @escaping @MainActor (Result<String, Error>) async -> Void) {
        let owner = prepared.conversationID
        guard runs[owner] == nil else { return }
        let identity = prepared.identity.visibleAssistantMessageID
        let execution = prepared.execution
        execution.beginSubmissionAttempt()
        let submittedDraft = prepared.draft
        execution.enableRetrieval = input.retrievalEnabled
        execution.preferredNativeAppHostId = input.preferredHostID
        execution.hybridDeviceToolsEnabled = input.hybridToolsEnabled
        execution.hybridDeviceCapabilities = input.hybridCapabilities
        let task = Task { [self] in
            execution.submissionCommitted = { try? submittedDraft.committed() }
            defer {
                execution.submissionCommitted = nil
                observers.forEach { $0.cancel() }
                if runs[owner]?.identity == identity { runs[owner] = nil }
                // A failed transport can still have committed the original
                // request. Query that identity; never redispatch it here.
                try? workspace.reconcileCommittedDraftSubmissions()
            }
            let result: Result<String, Error>
            do {
                guard let current = workspace.conversation(for: owner),
                      current.configurationRevision == prepared.configurationRevision else {
                    throw IOSApplicationRuntimeError.rejected("Conversation configuration changed before submission; the captured draft is retained")
                }
                result = .success(try await execution.processMessage(input.prompt,
                    displayMessage: input.displayText, userMessageMeta: input.metadata,
                    attachments: input.attachments, userMessageID: prepared.identity.visibleUserMessageID,
                    assistantMessageID: identity, responseStyle: input.responseStyle, selectedExperts: input.selectedExperts, expertMentions: input.expertMentions, expertSelectionSourceEpoch: input.expertSelectionSourceEpoch))
            } catch {
                execution.recordSubmissionFailure(error)
                result = .failure(error)
            }
            await completed(result)
        }
        runs[owner] = (identity, task)
    }

    func cancel(conversationID: UUID) {
        let submission = runs[conversationID]?.task
        let editedResend = workspace.editedResendTask(for: conversationID)
        guard let execution = workspace.executionForConversation(conversationID) else {
            submission?.cancel()
            editedResend?.cancel()
            return
        }
        // Cancelling the consumer first detaches its native stream and retires
        // the execution permit before Core can persist the user interrupt.
        execution.cancelCurrentGeneration(retireSubmission: {
            submission?.cancel()
            editedResend?.cancel()
        })
    }
}

@MainActor enum IOSConversationRunConfiguration {
    static func localProvider(model: ModelInfo, parameters: ModelParameters,
        availableModels: [LMModel]? = nil,
        generation: ((LocalProviderGenerationRequest) async throws -> AsyncThrowingStream<String, Error>)? = nil) throws -> LocalProvider {
        guard model.isLocal else { throw NolaError.llm(.invalidInput(reason: "Expected a local model")) }
        let catalogName = ModelDownloader.ModelType(rawValue: model.id)?.mlxModelName
        guard let selected = (availableModels ?? MLXService.availableModels).first(where: {
            $0.id == model.id || $0.name == model.id || (catalogName != nil && $0.name == catalogName)
        }) else { throw NolaError.llm(.invalidInput(reason: "The selected local model is unavailable")) }
        return try LocalProvider(model: selected, parameters: parameters, generation: generation)
    }

    static func directCloudProviderConfig(
        model: ModelInfo,
        parameters: ModelParameters,
        reasoningSelection: AgentCoreJSONValue? = nil,
        reasoningTier: String = "balanced"
    ) throws -> OpenAIProvider.Config {
        guard !model.isLocal, !model.isWebBackend,
              let baseURL = model.baseURL.flatMap(URL.init(string:)) else {
            throw NolaError.llm(.notConfigured)
        }
        let apiKey = model.apiKey ?? ""
        guard !apiKey.isEmpty || model.cloudCredential == .anonymous else {
            throw NolaError.llm(.notConfigured)
        }
        guard model.wireProtocol == nil
            || model.wireProtocol == .chatCompletions
            || model.wireProtocol == .responses
            || model.wireProtocol == .anthropic else {
            throw NolaError.llm(.invalidInput(reason: "This iOS provider does not support the selected model's wire protocol."))
        }
        let stopSequences = parameters.stopSequences
            .split(whereSeparator: \.isNewline)
            .map(String.init)
        var configuration = OpenAIProvider.Config(
            baseURL: baseURL,
            apiKey: apiKey,
            model: model.effectiveUpstreamModelId,
            wireProtocol: model.wireProtocol ?? .chatCompletions,
            executionCapabilities: model.executionCapabilities ?? .init(),
            temperature: parameters.temperature,
            topP: parameters.topP,
            maxCompletionTokens: parameters.maxOutputTokens,
            presencePenalty: parameters.presencePenalty,
            frequencyPenalty: parameters.frequencyPenalty,
            seed: parameters.seed,
            stopSequences: stopSequences
        )
        configuration.reasoningSelection = reasoningSelection
        configuration.reasoningTier = reasoningTier
        try OpenAIProvider.validateGenerationConfiguration(configuration)
        return configuration
    }
}

@MainActor

public final class ChatManager: ObservableObject {
    lazy var submissionUseCase = SendConversationTurnUseCase(workspace: self)

    func reconcileCommittedDraftSubmissions() throws {
        guard let store = container.conversationStore else { return }
        let repository = FileConversationDraftRepository.scoped(to: container.applicationRuntime)
        for ticket in try repository.pendingSubmissions() {
            let messages = try store.getMessages(conversationId: ticket.conversationID, limit: 0)
            if messages.contains(where: { $0.id == ticket.userMessageID && $0.role == .user }) {
                try repository.commitSubmission(ticket)
            }
        }
    }
    public nonisolated static let autoCompactTriggerPercentDefault = 85
    public nonisolated static let autoCompactTriggerPercentRange = 50...95

    static func localAgentModePrompt(for prompt: String) -> String {
        """
        [Nola Agent Mode]
        \(PromptTemplates.complexAgentMode)

        [iOS Local Boundary]
        This iOS-only Agent mode may use explicitly listed device tools after user approval. Device file tools are limited to user-selected files, and clipboard tools require foreground approval. Shell commands, process execution, and computer control are unavailable on the device. Host-side tools are available only through a connected Nola Web host.
        It must not claim it executed code or used unavailable tools.

        [User Request]
        \(prompt)
        """
    }

    @Published public var processingState: ChatProcessingState = .idle
    /// Process-local submission feedback, owned by this Context's execution.
    /// Canonical journal refreshes must not erase a pre-admission failure.
    @Published internal(set) var submissionFailure: String?

    func beginSubmissionAttempt() { submissionFailure = nil }

    nonisolated static func mainExpertRejection(_ error: Error) -> AppleMainExpertDispatchRejection? {
        if let value = error as? AppleMainExpertDispatchRejection { return value }
        if case .rejected(let code)? = error as? IOSApplicationRuntimeError { return .init(rawValue: code) }
        if case .llm(.invalidInput(let code))? = error as? NolaError { return .init(rawValue: code) }
        return nil
    }

    func confirmsUnadmittedMainSelection(_ error: Error, prepared: SendConversationTurnUseCase.Prepared) throws -> Bool {
        guard Self.mainExpertRejection(error)?.permitsDraftRestore == true,
              let conversation = try container.applicationRuntime.loadConversation(id: prepared.conversationID.uuidString) else { return false }
        return !conversation.messages.contains { $0.id == prepared.identity.userMessageID && $0.role == "user" }
    }

    func recordSubmissionFailure(_ error: Error) {
        guard !(error is CancellationError) else { return }
        submissionFailure = Self.mainExpertRejection(error)?.localizedDescription ?? error.localizedDescription
    }
    @Published public var currentResponse: String = ""
    @Published public var thinking: String = ""
    @Published public var showThinking: Bool = true
    /// True when the model thinking stream is fully finished.
    @Published public var thinkingFinished: Bool = false
    @Published public var hostToolEvents: [HostAgentToolEvent] = []
    @Published public var sourceReferences: [ChatSourceReference] = []
    /// A read-only bounded query result, never reconstructed from trace/tokens.
    @Published internal(set) var committedAssistantProjection: IOSCommittedAssistantProjection?
    @Published internal(set) var committedAssistantJournalContent: IOSJournalMessageContent?
    @Published internal(set) var committedJournalPresentation: IOSCommittedJournalPresentation?
    var remoteJournalPresentationCache = IOSRemoteJournalPresentationCache()
    @Published public internal(set) var agentTraceProjection = AgentRunProjection()
    @Published public internal(set) var latestResponseMeta: [String: String] = [:]
    @Published public internal(set) var hostPermissionSubmissionError: String?
    @Published public internal(set) var submittingHostPermissionRequestID: String?
    @Published internal(set) var unknownEffectRecovery: IOSUnknownEffectRecoveryPresentation?
    @Published internal(set) var unknownEffectRecoveryError: String?
    @Published internal(set) var unknownEffectRecoveryChecking = false
    @Published internal(set) var unknownEffectPendingConversationID: UUID?
    var frozenUnknownEffectInspection: IOSUnknownEffectRecoveryInspection?
    public struct V2UserQuestionPrompt: Identifiable, Equatable, Sendable {
        public let requestID: String
        public let conversationID: String
        public let question: String
        public let options: [String]
        public var id: String { requestID }

        public init(requestID: String, conversationID: String, question: String, options: [String] = []) {
            self.requestID = requestID
            self.conversationID = conversationID
            self.question = question
            self.options = options
        }
    }

    @Published public var pendingHostPermissionRequest: HostAgentPermissionRequest?
    @Published public var pendingV2UserQuestions: [V2UserQuestionPrompt] = []
    public var pendingV2UserQuestion: V2UserQuestionPrompt? {
        pendingV2UserQuestions.first
    }
    @Published public internal(set) var v2UiSurfaces: [AgentCoreJSONValue] = []
    @Published public internal(set) var v2SessionID: String?
    @Published public internal(set) var v2CompactionSummary: String?

    func enqueuePendingV2UserQuestion(_ prompt: V2UserQuestionPrompt) {
        if let index = pendingV2UserQuestions.firstIndex(where: { $0.requestID == prompt.requestID }) {
            pendingV2UserQuestions[index] = prompt
        } else {
            pendingV2UserQuestions.append(prompt)
        }
    }

    func removePendingV2UserQuestion(requestID: String) {
        pendingV2UserQuestions.removeAll { $0.requestID == requestID }
    }

    func clearPendingV2UserQuestions() {
        pendingV2UserQuestions.removeAll()
    }
    /// Conversation that owns the suspended Host permission request. Keeping
    /// this separate from the request wire payload prevents a request from
    /// appearing in, or being resolved from, another conversation after the
    /// user switches the sidebar selection.
    @Published public internal(set) var pendingHostPermissionConversationId: UUID?
    public var hybridDeviceToolsEnabled = false
    public var hybridDeviceCapabilities: Set<String> = []
    @Published public internal(set) var agentCoreSnapshot: AgentCoreSnapshot?
    @Published internal(set) var runtimeSnapshotByConversation: [String: AppleConversationRuntimeSnapshot] = [:]

    func runtimeSnapshot(for conversationID: String?) -> AppleConversationRuntimeSnapshot? {
        guard let conversationID = conversationID?.trimmingCharacters(in: .whitespacesAndNewlines),
              !conversationID.isEmpty else { return nil }
        return runtimeSnapshotByConversation[conversationID]
            ?? runtimeSnapshotByConversation[conversationID.lowercased()]
    }

    func runtimeSnapshot(for conversationID: UUID?) -> AppleConversationRuntimeSnapshot? {
        runtimeSnapshot(for: conversationID?.uuidString)
    }

    func runtimePhase(for conversationID: String?) -> AppleConversationPhase {
        runtimeSnapshot(for: conversationID)?.phase ?? .idle
    }

    func runtimePhase(for conversationID: UUID?) -> AppleConversationPhase {
        runtimePhase(for: conversationID?.uuidString)
    }

    func runtimePendingInteractions(for conversationID: String?) -> [AppleRuntimePendingInteraction] {
        runtimeSnapshot(for: conversationID)?.pendingInteractions ?? []
    }

    func runtimePendingInteractions(for conversationID: UUID?) -> [AppleRuntimePendingInteraction] {
        runtimePendingInteractions(for: conversationID?.uuidString)
    }

    func runtimeLiveTurn(for conversationID: String?) -> AppleLiveTurnSnapshot? {
        runtimeSnapshot(for: conversationID)?.liveTurn
    }

    func runtimeLiveTurn(for conversationID: UUID?) -> AppleLiveTurnSnapshot? {
        runtimeLiveTurn(for: conversationID?.uuidString)
    }

    func recordRuntimeSnapshot(_ snapshot: AppleConversationRuntimeSnapshot, for conversationID: UUID? = nil) {
        let rawKey = (conversationID?.uuidString ?? snapshot.conversationID)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawKey.isEmpty else { return }
        runtimeSnapshotByConversation[rawKey] = snapshot
        runtimeSnapshotByConversation[rawKey.lowercased()] = snapshot

        guard let currentID = currentConversationId,
              currentID.uuidString.caseInsensitiveCompare(rawKey) == .orderedSame else {
            return
        }
        guard !processingState.blocksInput else { return }

        if snapshot.phase == .waitingInteraction || !snapshot.pendingInteractions.isEmpty {
            for interaction in snapshot.pendingQuestions {
                let question = interaction.question?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                guard !question.isEmpty else { continue }
                enqueuePendingV2UserQuestion(
                    V2UserQuestionPrompt(
                        requestID: interaction.requestID,
                        conversationID: interaction.conversationID,
                        question: question,
                        options: interaction.options ?? []
                    )
                )
            }
            if pendingHostPermissionRequest == nil,
               let approval = snapshot.pendingApprovals.first {
                pendingHostPermissionRequest = HostAgentPermissionRequest(
                    id: approval.requestID,
                    allowConversation: approval.allowSessionGrant ?? true,
                    toolName: approval.toolName ?? "",
                    argsPreview: approval.targetPreview ?? approval.targetKey ?? "",
                    reason: approval.reason ?? "",
                    sessionId: approval.conversationID,
                    canonicalRunID: approval.runId,
                    expiresAt: approval.expiresAtMs,
                    suggestedPrefix: approval.suggestedPrefix
                )
                pendingHostPermissionConversationId = currentID
            }
        } else if snapshot.phase == .running {
            if selectedModelInfo?.isWebBackend == true {
                remoteRunNeedsResume = true
            }
        } else if snapshot.phase == .idle {
            pendingV2UserQuestions.removeAll {
                $0.conversationID.caseInsensitiveCompare(rawKey) == .orderedSame
            }
        }
    }
    @Published var permissionConfigurationRevisions: [UUID: Int64] = [:]
    @Published internal(set) var remotePermissionConfigurations: [UUID: IOSRemotePermissionConfiguration] = [:]
    var permissionPolicyObservationTasks: [UUID: Task<Void, Never>] = [:]
    var remotePermissionCommitRevisions: [UUID: Int64] = [:]
    var permissionConfigurationRunIDs: [UUID: String] = [:]
    @Published internal(set) var permissionConfigurationOwner: IOSPermissionConfigurationOwner = .unknown
    var permissionOwnerProjectionRunID: String?
    var permissionCommittedModes: [UUID: IOSPermissionMode] = [:]
    public var draftPermissionMode: IOSPermissionMode = .workspaceAuto
    var permissionObservedIdentity: IOSRemoteSubmissionIdentity?
    var permissionObservedRecovery: String?
    var permissionHydration: [UUID: IOSPermissionHydrationState] = [:]
    var activeCoreAgentTurnPump: AppleCoreAgentTurnPump?
    var activeCoreAgentTurnTask: Task<IOSCoreAgentTurnResult, Error>?
    var coreAgentApprovalContinuations: [String: CheckedContinuation<AgentCorePermissionDecision, Never>] = [:]
    var coreAgentUserQuestionContinuations: [String: CheckedContinuation<String?, Never>] = [:]

    func cancelCoreAgentInteractions() {
        if !coreAgentApprovalContinuations.isEmpty {
            let pending = coreAgentApprovalContinuations
            coreAgentApprovalContinuations.removeAll()
            for (requestId, continuation) in pending {
                removeLocalAgentPermission(requestId: requestId)
                continuation.resume(returning: .deny)
            }
        }
        if !coreAgentUserQuestionContinuations.isEmpty {
            let pending = coreAgentUserQuestionContinuations
            coreAgentUserQuestionContinuations.removeAll()
            for (requestId, continuation) in pending {
                removePendingV2UserQuestion(requestID: requestId)
                continuation.resume(returning: nil)
            }
        }
    }

    func finalizeRunningHostToolEventsAsFailed() {
        guard hostToolEvents.contains(where: { $0.status == .running }) else { return }
        hostToolEvents = hostToolEvents.map { event in
            guard event.status == .running else { return event }
            return HostAgentToolEvent(
                id: event.id,
                name: event.name,
                argsPreview: event.argsPreview,
                status: .failed,
                display: event.display,
                text: event.text
            )
        }
    }


    private func endTrackedBackgroundTask() {
        let taskID = backgroundTaskLock.withLock { current -> UIBackgroundTaskIdentifier in
            let previous = current
            current = .invalid
            return previous
        }
        if taskID != .invalid {
            UIApplication.shared.endBackgroundTask(taskID)
        }
    }

    func beginBackgroundGraceWindow() {
        cancelBackgroundGraceWindow()
        let generation = backgroundLifecycleGeneration
        let lock = backgroundTaskLock
        let taskID = UIApplication.shared.beginBackgroundTask(withName: "nola.chat.backgroundGrace") { [weak self, lock] in
            let expiredTaskID = lock.withLock { current -> UIBackgroundTaskIdentifier in
                let previous = current
                current = .invalid
                return previous
            }
            if expiredTaskID != .invalid {
                MainActor.assumeIsolated {
                    UIApplication.shared.endBackgroundTask(expiredTaskID)
                }
            }
            Task { @MainActor in
                await self?.finishBackgroundGraceTeardown(expectedGeneration: generation)
            }
        }
        backgroundTaskLock.withLock { $0 = taskID }
        backgroundGraceTask = Task { @MainActor [weak self] in
            do {
                try await Task.sleep(for: .seconds(20))
            } catch {
                return
            }
            guard let self, !Task.isCancelled else { return }
            await self.finishBackgroundGraceTeardown(expectedGeneration: generation)
        }
    }

    func cancelBackgroundGraceWindow() {
        backgroundLifecycleGeneration &+= 1
        backgroundGraceTask?.cancel()
        backgroundGraceTask = nil
        endTrackedBackgroundTask()
    }

    func finishBackgroundGraceTeardown(expectedGeneration: UInt64? = nil) async {
        let generation = expectedGeneration ?? backgroundLifecycleGeneration
        guard generation == backgroundLifecycleGeneration else {
            endTrackedBackgroundTask()
            return
        }
        backgroundGraceTask?.cancel()
        backgroundGraceTask = nil
        remoteObservationForeground = false
        await pauseLocalGoalForLifecycle()
        guard generation == backgroundLifecycleGeneration else {
            return
        }
        remoteRunObserver.cancel()
        remoteTaskObservation.cancel()
        remoteResumeTask?.cancel()
        remoteRecoveryGeneration &+= 1
        endTrackedBackgroundTask()
    }

    func retireObserversAndTasks() {
        cancelBackgroundGraceWindow()
        localGoalDriver?.cancel()
        localGoalDriver = nil
        remoteRunObserver.cancel()
        remoteTaskObservation.cancel()
        remoteResumeTask?.cancel()
        remoteResumeTask = nil
        remoteUIWakeTask?.cancel()
        remoteUIWakeTask = nil
        remoteLifecycleSubscriptions.removeAll()
        remoteRecoveryGeneration &+= 1
    }

    func retireForConversationDeletion() {
        activeGenerationId &+= 1
        bridgeScopedResourceContinuation?.resume(returning: nil)
        bridgeScopedResourceContinuation = nil
        cancelHostPermissionInteraction()
        clearPendingV2UserQuestions()
        v2CompactionSummary = nil
        localAgentPermissionRequest = nil
        localAgentScopedResourceRequest = nil
        localAgentPermissionQueue.removeAll()
        localAgentPermissionDecisions.removeAll()
        retrievalInProgress = false
        if let coordinator = deviceAgentCoordinator {
            deviceAgentCoordinator = nil
            Task { await coordinator.cancel(reason: "conversation_deleted") }
        }
        processingState = .idle
        retireObserversAndTasks()
    }

    func pauseLocalGoalForLifecycle() async {
        guard isConversationExecution, let owner = currentConversationId, localGoalDriver != nil else { return }
        do {
            let result = try await stepLocalGoal(hostAvailable: false)
            if result.objectFields?["interrupted_run_id"]?.stringScalar != nil {
                await deviceAgentCoordinator?.cancel(reason: "cancelled_by_user")
            }
        } catch {
            // A pending Run remains owned and recoverable. Never report a
            // successful stop solely because this process is backgrounding.
            logger.log(.warn, "ChatManager", "Goal lifecycle pause remains unconfirmed")
        }
    }


    /// Transport replica state is intentionally not published. Full Core
    /// snapshots can be large and must not invalidate the entire SwiftUI chat
    /// hierarchy; views observe only derived presentation projections.
    @Published public internal(set) var agentTaskProjection = AgentCoreTaskProjection()
    @Published public internal(set) var agentSkillRuntimeProjection = AgentCoreSkillRuntimeProjection()
    @Published public internal(set) var localAgentPermissionRequest: IOSAgentPermissionRequest?
    @Published public internal(set) var localAgentScopedResourceRequest: IOSAgentPermissionRequest?
    var localAgentPermissionQueue: [IOSAgentPermissionRequest] = []
    var childPermissionCoordinators: [IOSChildPermissionOwner: DeviceAgentCoordinator] = [:]
    var embeddedChildHosts: [String: IOSLocalTaskHost] = [:]
    var embeddedChildWakeTask: Task<Void, Never>?
    var inspectingEmbeddedChildWake = false
    var embeddedChildWakeRequested = false
    /// Estimated token count for the current response (progressively updated during streaming)
    @Published public var currentTokenCount: Int = 0
    @Published public var selectedModelInfo: ModelInfo?
    @Published public internal(set) var activeConversationHostPinnedSHA256: String? = nil
    var hostPinnedSHA256Cache: [UUID: String?] = [:]
    @Published public var currentConversationId: UUID? {
        didSet {
            guard currentConversationId != oldValue else { return }
            if !isConversationExecution {
                selectConversationExecution()
                return
            }
            // Selection retires observation, not execution. The admitted Run
            // must still commit into its original conversation in background;
            // only a new submission or explicit cancellation supersedes it.
            remoteRunObserver.cancel()
            remoteTaskObservation.cancel()
            // Task revisions and Core session owners belong to this selection,
            // not to the ChatManager's lifetime or the previously selected Run.
            agentTaskProjection = AgentCoreTaskProjection()
            webAgentTaskProjectionReducer = AgentCoreTaskProjectionReducer()
            remoteResumeTask?.cancel()
            remoteResumeTask = nil
            remoteResumeID = nil
            remoteRecoveryGeneration &+= 1
            observedRemoteRun = nil
            permissionConfigurationOwner = .unknown
            remoteRunNeedsResume = false
            remoteSubmissionPending = false
            let selectedConversation = currentConversationId.flatMap {
                try? container.conversationStore?.getConversation(conversationId: $0)
            }
            updateCachedHostPinnedSHA256(
                for: currentConversationId,
                model: selectedConversation?.selectedModelInfo ?? selectedModelInfo
            )
            remoteObservationUnresolved = currentConversationId != nil
                && selectedConversation?.selectedModelInfo?.isWebBackend == true
                && currentConversationId != knownUnsubmittedConversationID
            let selectedID = currentConversationId
            Task { [weak self] in
                guard let self, self.currentConversationId == selectedID else { return }
                if let selectedID, self.selectedModelInfo?.isWebBackend != true {
                    self.refreshPermissionOwnerProjection(conversationID: selectedID)
                    self.refreshIdleLocalTasks()
                }
                await self.restoreActiveLocalRunIfNeeded()
            }
        }
    }
    @Published public internal(set) var currentExecutionBackend: String = "nola"
    @Published public var preferredNativeAppHostId: String = ""
    /// Optional warning text shown when model configuration is incomplete.
    @Published public var modelFallbackNotice: String? = nil
    /// When true, request upstream gateway to perform web retrieval before answering
    @Published public var enableRetrieval: Bool = false
    /// True while the client requested retrieval and we're waiting for the first token
    @Published public var retrievalInProgress: Bool = false
    /// Backup of last deleted conversation for possible undo (keeps Conversation metadata and messages)
    @Published public var lastDeletedConversationBackup: (conversation: Conversation, messages: [ConversationMessage], deletedAt: Date)?
    
    var inPlaceExpertWorkspaces: [UUID: IOSRoomSubmissionWorkspace] = [:]
    var editedResendJobs: [UUID: Task<Void, Never>] = [:]
    func editedResendTask(for conversationID: UUID) -> Task<Void, Never>? {
        editedResendJobs[conversationID]
    }
    let container: ServiceContainer
    var submissionCommitted: (@Sendable () -> Void)?
    let isConversationExecution: Bool
    // Stable canonical owners, independent of selected tab and UUID-only UI models.
    var automationExecutions: [String: ChatManager] = [:]
    var executionClient: LLMClient?
    var messageInFlight = false
    var remoteQueuedUIIdentity: IOSCanonicalAgentTurnIdentity?
    var remoteUIWakeTask: Task<Void, Never>?
    var remoteUIWakeRequested = false
    var remoteUIWakeSuppressed = false
    var rejectedUIQueue: (conversationID: UUID, provider: WebAgentProvider, sourceStoreEpoch: String, receipt: IOSSourceSubmissionReceipt)?
    var canCancelRejectedUIQueue: Bool {
        if !isConversationExecution { return selectedExecution?.canCancelRejectedUIQueue ?? false }
        return rejectedUIQueue?.conversationID == currentConversationId
    }

    var queuedUIInput: (admission: IOSQueuedUserAdmission, identity: IOSCanonicalAgentTurnIdentity)?
    var queuedSuccessorReady = false
    var queuedSuccessorTask: Task<Void, Never>?


    var effectiveLLMClient: LLMClient { executionClient ?? container.llmClient }
    var executionContextManager: ContextManager?
    var effectiveContextManager: ContextManager? {
        guard isConversationExecution else { return container.contextManager }
        if executionContextManager == nil, let store = container.conversationStore {
            let context = DefaultContextManager(store: store, profileStore: container.chatMemoryProfileStore)
            context.localJSONStorage = container.contextManager?.localJSONStorage
            executionContextManager = context
        }
        executionContextManager?.urlFetcher = container.urlFetcher
        executionContextManager?.dataSources = container.dataSources
        executionContextManager?.llmClient = effectiveLLMClient
        return executionContextManager
    }
    var conversationExecutions: [UUID: ChatManager] = [:]
    var conversationExecutionAccessOrder: [UUID] = []
    private static let maxCachedConversationExecutions = 16

    private func touchConversationExecution(_ conversationID: UUID) {
        if let idx = conversationExecutionAccessOrder.firstIndex(of: conversationID) {
            conversationExecutionAccessOrder.remove(at: idx)
        }
        conversationExecutionAccessOrder.append(conversationID)
    }

    private func evictIdleConversationExecutionsIfNeeded() {
        guard !isConversationExecution,
              conversationExecutions.count > Self.maxCachedConversationExecutions else { return }
        var remaining: [UUID] = []
        remaining.reserveCapacity(conversationExecutionAccessOrder.count)
        for id in conversationExecutionAccessOrder {
            if conversationExecutions.count <= Self.maxCachedConversationExecutions {
                remaining.append(id)
                continue
            }
            guard id != currentConversationId,
                  let session = conversationExecutions[id],
                  !session.messageInFlight,
                  !session.processingState.blocksInput,
                  session.deviceAgentCoordinator == nil,
                  session.activeCoreAgentTurnTask == nil,
                  session.activeCoreAgentTurnPump == nil,
                  session.observedRemoteRun == nil,
                  session.pendingHostPermissionRequest == nil,
                  session.localAgentPermissionRequest == nil,
                  session.pendingV2UserQuestions.isEmpty else {
                remaining.append(id)
                continue
            }
            conversationExecutions.removeValue(forKey: id)
        }
        conversationExecutionAccessOrder = remaining
    }
    /// Creation provenance is valid only within this process and until the
    /// first submission. An empty restored transcript is NOT proof of no Run.
    var newlyCreatedConversationID: UUID?
    var knownUnsubmittedConversationID: UUID?
    var selectedExecutionSubscriptions = Set<AnyCancellable>()
    var selectedExecution: ChatManager? {
        currentConversationId.flatMap { conversationExecutions[$0] }
    }
    var canBeginNewMessage: Bool {
        if !isConversationExecution { return unknownEffectPendingConversationID == nil && (selectedExecution?.canBeginNewMessage ?? true) }
        return !messageInFlight && !processingState.blocksInput && deviceAgentCoordinator == nil
            && !remoteObservationUnresolved && observedRemoteRun == nil
            && !unknownEffectRecoveryChecking
            && (unknownEffectRecovery == nil || unknownEffectRecovery?.phase == .blocked || unknownEffectRecovery?.phase == .rejected)
    }
    func executionForConversation(_ conversationID: UUID, prepareForSubmission: Bool = false) -> ChatManager? {
        if isConversationExecution { return currentConversationId == conversationID ? self : nil }
        guard let session = conversationExecutions[conversationID] else { return nil }
        touchConversationExecution(conversationID)
        if prepareForSubmission, currentConversationId == conversationID, !session.processingState.blocksInput,
           session.deviceAgentCoordinator == nil, session.selectedModelInfo != selectedModelInfo {
            session.selectedModelInfo = selectedModelInfo
            session.executionClient = (container.llmClient as? ModelService)?.makeScopedClient()
                ?? ModelService(provider: container.llmClient)
        }
        return session
    }

    /// Opens a canonical execution owner without changing navigation or another owner's provider.
    func ensureExecutionForConversation(_ conversationID: UUID) -> ChatManager? {
        if isConversationExecution { return currentConversationId == conversationID ? self : nil }
        if let existing = conversationExecutions[conversationID] {
            touchConversationExecution(conversationID)
            return existing
        }
        guard let conversation = conversation(for: conversationID) else { return nil }
        let session = ChatManager(container: container, restorePersistedState: false, isConversationExecution: true)
        session.selectedModelInfo = conversation.selectedModelInfo
        updateCachedHostPinnedSHA256(for: conversationID, model: conversation.selectedModelInfo)
        session.currentExecutionBackend = conversation.executionBackend
        session.executionClient = ModelService(provider: PlaceholderLocalProvider.shared)
        do {
            guard let model = conversation.selectedModelInfo else { throw NolaError.llm(.notConfigured) }
            if model.isWebBackend {
                guard let connection = model.pairedHostConnection else { throw NolaError.llm(.notConfigured) }
                let config = WebAgentProvider.Config(
                    baseURL: connection.baseURL, token: connection.token, model: model.effectiveUpstreamModelId,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256,
                    expectedHostId: connection.hostID)
                session.executionClient = (container.llmClient as? ModelService)?.makeScopedWebAgentClient(config: config)
                    ?? ModelService(provider: WebAgentProvider(config: config))
            } else {
                let parameters = try generationParameters(for: model, conversationID: conversationID)
                if model.isLocal {
                    session.executionClient = ModelService(provider: try IOSConversationRunConfiguration.localProvider(
                        model: model, parameters: parameters))
                } else {
                    let resolved = try ModelSelectionManager.resolvedCloudProfileForRun(model, using: container.applicationRuntime, parameters: parameters)
                    var configuration = try IOSConversationRunConfiguration.directCloudProviderConfig(model: resolved.model, parameters: parameters,
                        reasoningSelection: resolved.reasoningSelection, reasoningTier: resolved.reasoningTier)
                    configuration.reasoningSummarySupported = resolved.reasoningSummarySupported
                    session.executionClient = ModelService(provider: OpenAIProvider(config: configuration))
                }
            }
        } catch {
            session.modelFallbackNotice = error.localizedDescription
        }
        conversationExecutions[conversationID] = session
        touchConversationExecution(conversationID)
        evictIdleConversationExecutionsIfNeeded()
        if newlyCreatedConversationID == conversationID { session.knownUnsubmittedConversationID = conversationID }
        session.currentConversationId = conversationID
        return session
    }
    let logger = Logger.shared
    var roomPreparedModel: IOSPreparedRunModel?
    var roomExpertEntry: AppleExpertMessageEntry<AgentCoreJSONValue>?
    var roomCapturedInstructions: [AppleExpertPromptDefinition<AgentCoreJSONValue>]?
    var roomCanonicalIdentity: IOSCanonicalAgentTurnIdentity?
    var roomRemotePreparationOnly = false
    var roomRemoteReplayIdentity: IOSRemoteSubmissionIdentity?


    /// Monotonically incremented each time `processMessage` is invoked. Older
    /// in-flight stream loops compare against this and bail out without
    /// publishing UI state or persisting the assistant message, preventing
    /// the "two streams writing to currentResponse + double-saved reply"
    /// race when the user sends a new message before the previous one
    /// finishes streaming.
    var activeGenerationId: UInt64 = 0
    var committedAssistantOwner: IOSCommittedAssistantOwner?
    lazy var committedJournalReader = IOSAssistantJournalReader(store: container.applicationRuntime)
    var committedJournalReadTask: Task<Void, Never>?
    var pendingJournalCursors: [IOSAssistantJournalIdentity: IOSAssistantJournalCursor] = [:]
    let hostPermissionSession = IOSHostPermissionSession()
    var bridgeScopedResourceContinuation: CheckedContinuation<AgentCoreJSONValue?, Never>?
    /// Pending UI choice only. Core owns and persists conversation-level permission rules.
    var localAgentPermissionDecisions: [String: AgentCorePermissionDecision] = [:]
    var deviceAgentCoordinator: DeviceAgentCoordinator?
    var activeHostConversationId: String?
    var remoteSubmissionProviders: [String: WebAgentProvider] = [:]
    let remoteTaskObservation = IOSRemoteTaskObservation()
    let remoteRunObserver = IOSRemoteRunObserver()
    var remoteResumeTask: Task<Void, Never>?
    var remoteResumeID: UUID?
    var remoteStreamGeneration: UInt64?
    var remoteRecoveryGeneration: UInt64 = 0
    var observedRemoteRun: IOSRunObservation?
    var remoteObservationUnresolved = false
    var localGoalDriver: Task<Void, Never>?
    var remoteObservationForeground = true
    var remoteLifecycleSubscriptions = Set<AnyCancellable>()
    var backgroundGraceTask: Task<Void, Never>?
    var backgroundLifecycleGeneration: UInt64 = 0
    let backgroundTaskLock = OSAllocatedUnfairLock<UIBackgroundTaskIdentifier>(initialState: .invalid)

    deinit {
        let taskID = backgroundTaskLock.withLock { current -> UIBackgroundTaskIdentifier in
            let previous = current
            current = .invalid
            return previous
        }
        if taskID != .invalid {
            Task { @MainActor in
                UIApplication.shared.endBackgroundTask(taskID)
            }
        }
    }
    @Published public internal(set) var remoteRunNeedsResume = false
    @Published public internal(set) var remoteRunObservationError: String?
    @Published public internal(set) var remoteSubmissionPending = false
    var agentTraceReducer = AgentTraceReducer()
    var agentTraceContext = AgentTraceContext(conversationId: "")
    var webAgentTaskProjectionReducer = AgentCoreTaskProjectionReducer()
    var webAgentSkillRuntimeReducer = AgentCoreSkillRuntimeProjectionReducer()
    let agentCoreHostExecutor: IOSAgentHostExecutor
    let agentCorePermissionBroker = IOSAgentPermissionBroker()

    /// Each session owns its reducer, transports, permission continuations and
    /// generation fence. Selection changes only which published values we observe.
    func selectConversationExecution() {
        selectedExecutionSubscriptions.removeAll()
        guard let id = currentConversationId else {
            unknownEffectRecovery = nil
            unknownEffectRecoveryError = nil
            unknownEffectRecoveryChecking = false
            unknownEffectPendingConversationID = nil
            processingState = .idle
            currentResponse = ""
            thinking = ""
            hostToolEvents = []
            pendingHostPermissionRequest = nil
            pendingHostPermissionConversationId = nil
            pendingV2UserQuestions = []
            v2UiSurfaces = []
            v2SessionID = nil
            v2CompactionSummary = nil
            localAgentPermissionRequest = nil
            localAgentScopedResourceRequest = nil
            committedAssistantProjection = nil
            committedAssistantJournalContent = nil
            committedJournalPresentation = nil
            agentTraceProjection = AgentRunProjection()
            agentTaskProjection = AgentCoreTaskProjection()
            agentSkillRuntimeProjection = AgentCoreSkillRuntimeProjection()
            agentCoreSnapshot = nil
            permissionConfigurationOwner = .inactive
            latestResponseMeta = [:]
            currentTokenCount = 0
            retrievalInProgress = false
            thinkingFinished = false
            sourceReferences = []
            hostPermissionSubmissionError = nil
            submittingHostPermissionRequestID = nil
            modelFallbackNotice = nil
            remoteRunNeedsResume = false
            remoteSubmissionPending = false
            remoteRunObservationError = nil
            activeConversationHostPinnedSHA256 = Self.hostPinnedSHA256(for: selectedModelInfo)
            return
        }
        guard let session = ensureExecutionForConversation(id) else { return }
        selectedModelInfo = session.selectedModelInfo
        updateCachedHostPinnedSHA256(for: id, model: session.selectedModelInfo)
        if let model = session.selectedModelInfo { applyModelToContainer(model) }
        session.$unknownEffectRecovery.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.unknownEffectRecovery = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$unknownEffectRecoveryError.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.unknownEffectRecoveryError = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$unknownEffectRecoveryChecking.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.unknownEffectRecoveryChecking = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$unknownEffectPendingConversationID.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.unknownEffectPendingConversationID = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$processingState.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.processingState != value { self.processingState = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$permissionConfigurationOwner.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.permissionConfigurationOwner != value { self.permissionConfigurationOwner = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$remotePermissionConfigurations.sink { [weak self, weak session] values in
            guard let self, let session, self.selectedExecution === session else { return }
            self.remotePermissionConfigurations = values
        }.store(in: &selectedExecutionSubscriptions)
        session.$currentResponse.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.currentResponse != value { self.currentResponse = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$thinking.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.thinking != value { self.thinking = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$showThinking.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.showThinking != value { self.showThinking = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$thinkingFinished.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.thinkingFinished != value { self.thinkingFinished = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$hostToolEvents.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.hostToolEvents = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$sourceReferences.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.sourceReferences = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$committedAssistantProjection.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.committedAssistantProjection = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$committedAssistantJournalContent.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.committedAssistantJournalContent = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$committedJournalPresentation.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.committedJournalPresentation = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$agentTraceProjection.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.agentTraceProjection = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$latestResponseMeta.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.latestResponseMeta = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$submittingHostPermissionRequestID.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.submittingHostPermissionRequestID = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$hostPermissionSubmissionError.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.hostPermissionSubmissionError = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$pendingHostPermissionRequest.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.pendingHostPermissionRequest = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$pendingHostPermissionConversationId.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.pendingHostPermissionConversationId = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$agentCoreSnapshot.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.agentCoreSnapshot = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$agentTaskProjection.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.agentTaskProjection = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$agentSkillRuntimeProjection.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.agentSkillRuntimeProjection = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$localAgentPermissionRequest.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.localAgentPermissionRequest = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$localAgentScopedResourceRequest.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.localAgentScopedResourceRequest = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$currentTokenCount.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.currentTokenCount != value { self.currentTokenCount = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$modelFallbackNotice.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.modelFallbackNotice != value { self.modelFallbackNotice = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$retrievalInProgress.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.retrievalInProgress != value { self.retrievalInProgress = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$remoteRunNeedsResume.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.remoteRunNeedsResume != value { self.remoteRunNeedsResume = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$remoteRunObservationError.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.remoteRunObservationError != value { self.remoteRunObservationError = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$remoteSubmissionPending.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            if self.remoteSubmissionPending != value { self.remoteSubmissionPending = value }
        }.store(in: &selectedExecutionSubscriptions)
        session.$pendingV2UserQuestions.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.pendingV2UserQuestions = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$v2UiSurfaces.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.v2UiSurfaces = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$v2CompactionSummary.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.v2CompactionSummary = value
        }.store(in: &selectedExecutionSubscriptions)
        session.$v2SessionID.sink { [weak self, weak session] value in
            guard let self, let session, self.selectedExecution === session else { return }
            self.v2SessionID = value
        }.store(in: &selectedExecutionSubscriptions)
        if session.selectedModelInfo?.isWebBackend != true {
            session.refreshPermissionOwnerProjection(conversationID: id)
        } else {
            Task { [weak session] in
                await session?.hydrateV2UiSurfacesIfNeeded(conversationID: id)
            }
        }
    }

    func isDefaultConversationTitle(_ title: String?) -> Bool {
        let normalized = (title ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
        return normalized.isEmpty
            || normalized == L10n.chatConversationDefaultTitle
            || normalized == L10n.chatConversationRecoveredTitle
            || IOSConversationTitlePresentationPolicy.defaultPlaceholderTitles.contains(normalized)
    }

    func firstQueryTitle(from message: String) -> String? {
        let title = ChatTextPolicy.normalizedConversationTitle(from: message)
        return title.isEmpty ? nil : title
    }

    var isRunningUnitTests: Bool {
        NSClassFromString("XCTestCase") != nil || NSClassFromString("XCTest.XCTestCase") != nil
    }


    var cancellationInFlight = false

    /// Persist the exact native interrupt before a UI epoch change can detach
    /// the stream and retire its physical execution permit.
    static func cancelNativeBeforeRetiringObservation(_ coordinator: DeviceAgentCoordinator,
        isCurrent: () -> Bool, retireObservation: () -> Void) async -> Bool {
        guard isCurrent() else { return false }
        await coordinator.cancel(reason: "cancelled_by_user")
        guard isCurrent() else { return false }
        retireObservation()
        return true
    }

    public func cancelCurrentGeneration(retireSubmission: (() -> Void)? = nil) {
        if !isConversationExecution { selectedExecution?.cancelCurrentGeneration(retireSubmission: retireSubmission); return }
        queuedSuccessorReady = false
        queuedSuccessorTask?.cancel()
        remoteUIWakeSuppressed = true
        remoteUIWakeRequested = false
        // The normal cancellation path owns an already-dispatched request.
        if !messageInFlight { remoteUIWakeTask?.cancel() }
        guard processingState.blocksInput, !cancellationInFlight else { return }
        cancellationInFlight = true
        let hostConversationId = activeHostConversationId
        let modelService = effectiveLLMClient as? ModelService
        let webProvider = hostConversationId.flatMap { remoteSubmissionProviders[$0] }
            ?? modelService?.currentProvider() as? WebAgentProvider
        let usesWebHost = webProvider != nil
        let remoteStore = container.conversationStore as? any ConversationRemoteTurnStore
        let pendingIntent = hostConversationId.flatMap { try? remoteStore?.remoteSubmissionIntent(conversationID: $0) }
        let cancellationReceipt = observedRemoteRun?.submission_receipt
        let cancellationIdentity = pendingIntent?.identity ?? cancellationReceipt?.identity
        let requestedGeneration = activeGenerationId
        let requestedOwner = committedAssistantOwner
        let requestedConversation = currentConversationId
        var cancelledGeneration = requestedGeneration
        func retireObservation() {
            remoteRunObserver.cancel()
            remoteResumeTask?.cancel()
            remoteStreamGeneration = nil
            activeHostConversationId = nil
            activeGenerationId &+= 1
            cancelledGeneration = activeGenerationId
            if let owner = committedAssistantOwner {
                committedAssistantOwner = IOSCommittedAssistantOwner(
                    conversationID: owner.conversationID, assistantMessageID: owner.assistantMessageID,
                    generation: cancelledGeneration)
            }
            cancelHostPermissionInteraction()
            cancelCoreAgentInteractions()
            clearPendingV2UserQuestions()
            finalizeRunningHostToolEventsAsFailed()
            bridgeScopedResourceContinuation?.resume(returning: nil)
            bridgeScopedResourceContinuation = nil
            localAgentPermissionRequest = nil
            localAgentScopedResourceRequest = nil
            localAgentPermissionQueue.removeAll()
            localAgentPermissionDecisions.removeAll()
            if retrievalInProgress { retrievalInProgress = false }
            thinkingFinished = true
            // Detaching observation is not a committed Run terminal state.
            processingState = .streaming(progress: 0)
        }
        if activeCoreAgentTurnTask != nil || activeCoreAgentTurnPump != nil {
            activeCoreAgentTurnPump?.cancel()
            activeCoreAgentTurnPump = nil
            activeCoreAgentTurnTask?.cancel()
            activeCoreAgentTurnTask = nil
            retireObservation()
            processingState = .idle
            retireSubmission?()
            cancellationInFlight = false
            return
        }
        let deviceCoordinator = deviceAgentCoordinator
        if !usesWebHost && deviceCoordinator == nil {
            retireObservation()
            processingState = .idle
            retireSubmission?()
            cancellationInFlight = false
            return
        }
        if usesWebHost { retireObservation() }
        let trimmed = currentResponse.trimmingCharacters(in: .whitespacesAndNewlines)
        if usesWebHost { retireSubmission?() }
        Task {
            defer { cancellationInFlight = false }
            if !usesWebHost, let deviceCoordinator {
                guard await Self.cancelNativeBeforeRetiringObservation(deviceCoordinator, isCurrent: {
                    activeGenerationId == requestedGeneration && committedAssistantOwner == requestedOwner
                        && currentConversationId == requestedConversation
                }, retireObservation: {
                    retireObservation()
                    retireSubmission?()
                }) else { return }
            }
            var remoteCancelError: Error?
            if let webProvider, let hostConversationId, let cancellationIdentity,
               cancellationIdentity.conversation_id == hostConversationId {
                do {
                    if let pendingIntent, pendingIntent.phase != "admitted", let remoteStore {
                        _ = try await refreshRemoteSubmission(provider: webProvider, store: remoteStore,
                            conversationID: hostConversationId, cancel: true, expectedIdentity: cancellationIdentity)
                    } else {
                        try await webProvider.cancelHostGeneration(identity: cancellationIdentity)
                    }
                } catch {
                    remoteCancelError = error
                    logger.log(.warn, "ChatManager", "Web Host cancellation request failed", metadata: ["error": error.localizedDescription])
                }
            }
            if usesWebHost { await deviceCoordinator?.cancel(reason: "cancelled_by_user") }
            if !usesWebHost {
                do {
                    guard let deviceCoordinator else {
                        throw DeviceAgentCoordinatorError.cancellationOutcomeUnconfirmed
                    }
                    try await deviceCoordinator.waitForCancellation()
                    try validateNewMessageAdmission()
                    guard activeGenerationId == cancelledGeneration else { return }
                    currentResponse = trimmed.isEmpty
                        ? NSLocalizedString("chat.generation.cancelled", value: "Generation stopped.", comment: "Generation cancellation message")
                        : ChatTextPolicy.trimmingTrailingWhitespaceAndNewlines(from: currentResponse) + NSLocalizedString("chat.generation.cancelled_suffix", value: "\n\n(Generation stopped)", comment: "Generation cancellation suffix")
                    processingState = .completed
                } catch {
                    guard activeGenerationId == cancelledGeneration else { return }
                    processingState = .error(IOSLocalRunAdmissionError.activeRun.localizedDescription)
                    logger.log(.error, "ChatManager", "Cancellation remains unresolved", metadata: ["error": error.localizedDescription])
                    await discoverUnknownEffectRecovery()
                }
            }
            if activeGenerationId == cancelledGeneration {
                refreshCommittedAssistant()
                if usesWebHost {
                    let startedObservation = await restoreRemoteJournalIfNeeded()
                    if activeGenerationId == cancelledGeneration, !startedObservation, processingState.blocksInput {
                        if let remoteCancelError {
                            remoteRunObservationError = remoteCancelError.localizedDescription
                            processingState = .error(remoteCancelError.localizedDescription)
                        } else {
                            processingState = .completed
                        }
                    }
                }
            }
        }
    }


    public convenience init(container: ServiceContainer, restorePersistedState: Bool = true) {
        self.init(container: container, restorePersistedState: restorePersistedState, isConversationExecution: false)
    }

    init(container: ServiceContainer, restorePersistedState: Bool, isConversationExecution: Bool) {
        self.container = container
        self.agentCoreHostExecutor = IOSAgentHostExecutor(applicationRuntime: container.applicationRuntime)
        self.isConversationExecution = isConversationExecution
        if isConversationExecution {
            // Freeze the actual provider, not the app-wide mutable facade.
            self.executionClient = (container.llmClient as? ModelService)?.makeScopedClient()
                ?? ModelService(provider: container.llmClient)
        }
        if !isConversationExecution {
            NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)
                .sink { [weak self] _ in
                    Task { @MainActor in
                        guard let self else { return }
                        self.cancelBackgroundGraceWindow()
                        self.remoteObservationForeground = true
                        self.wakeLocalGoal()
                        await self.recoverEmbeddedChildTasks()
                        await self.restoreRemoteJournalIfNeeded()
                        self.wakeRemoteUIQueue()
                    }
                }.store(in: &remoteLifecycleSubscriptions)
            NotificationCenter.default.publisher(for: UIApplication.willEnterForegroundNotification)
                .sink { [weak self] _ in
                    Task { @MainActor in
                        self?.cancelBackgroundGraceWindow()
                    }
                }.store(in: &remoteLifecycleSubscriptions)
            NotificationCenter.default.publisher(for: UIApplication.didEnterBackgroundNotification)
                .sink { [weak self] _ in
                    Task { @MainActor in
                        self?.beginBackgroundGraceWindow()
                    }
                }.store(in: &remoteLifecycleSubscriptions)
        }
        hostPermissionSession.onStateChange = { [weak self] state in
            self?.pendingHostPermissionRequest = state.request
            self?.pendingHostPermissionConversationId = state.conversationID
            self?.hostPermissionSubmissionError = state.submissionError
            self?.submittingHostPermissionRequestID = state.isSubmitting ? state.request?.id : nil
        }
        guard restorePersistedState else { return }
        // Load the last selected model.
        self.selectedModelInfo = ModelSelectionManager.getLastSelectedModel()
        self.activeConversationHostPinnedSHA256 = Self.hostPinnedSHA256(for: self.selectedModelInfo)
        // Apply selection to container so model config takes effect after relaunch.
        if let last = self.selectedModelInfo {
            applyModelToContainer(last)
        }
        // Try to restore the last active conversation if storage is available.
        let startupConversations: [Conversation]
        if let store = container.conversationStore {
            do {
                let convs = try store.getAllConversations()
                startupConversations = convs
                // Fast cold-launch selection using lightweight metadata only; defer
                // N+1 FFI projection-window inspection to the async startup Task.
                let restored = Self.coldStartConversation(
                    from: convs,
                    fallbackModel: selectedModelInfo,
                    activeRun: { _ in nil }
                )
                if let restored {
                    self.currentConversationId = restored.id
                    self.currentExecutionBackend = restored.executionBackend
                    self.selectedModelInfo = restored.selectedModelInfo
                    self.modelFallbackNotice = restored.modelUnavailableReason
                    if let conversationModel = restored.selectedModelInfo {
                        self.selectedModelInfo = conversationModel
                        applyModelToContainer(conversationModel)
                    }
                    logger.log(.info, "ChatManager", "Restored startup conversation", metadata: [
                        "conversationId": restored.id.uuidString,
                    ])
                }
            } catch {
                startupConversations = []
                logger.log(.debug, "ChatManager", "No conversation restored", metadata: ["error": error.localizedDescription])
            }
        } else {
            startupConversations = []
        }

        let initialConversationId = self.currentConversationId
        let localCandidateIDs = startupConversations
            .filter { $0.appearsInOrdinaryHistory && $0.selectedModelInfo?.isWebBackend != true }
            .sorted { $0.lastActiveAt > $1.lastActiveAt }
            .map(\.id)

        // Local-only mode: keep startup behavior deterministic.
        Task { [weak self] in
            guard let self else { return }
            if !localCandidateIDs.isEmpty {
                let runtime = self.container.applicationRuntime
                let waitingConversationID = await Task.detached(priority: .userInitiated) { () -> UUID? in
                    for conversationID in localCandidateIDs {
                        if let run = try? runtime.loadConversationProjectionWindowV1(
                            id: conversationID.uuidString,
                            beforeOrdinal: nil,
                            limit: 1,
                            contentByteLimit: 1_024
                        ).projection.activeRun,
                           run.state == .waitingForPermission,
                           !run.runID.isEmpty {
                            return conversationID
                        }
                    }
                    return nil
                }.value
                if let waitingConversationID,
                   self.currentConversationId == initialConversationId,
                   waitingConversationID != self.currentConversationId,
                   let waitingConversation = startupConversations.first(where: { $0.id == waitingConversationID }) {
                    self.currentConversationId = waitingConversation.id
                    self.currentExecutionBackend = waitingConversation.executionBackend
                    self.selectedModelInfo = waitingConversation.selectedModelInfo
                    self.modelFallbackNotice = waitingConversation.modelUnavailableReason
                    if let conversationModel = waitingConversation.selectedModelInfo {
                        applyModelToContainer(conversationModel)
                    }
                    self.logger.log(.info, "ChatManager", "Refined startup conversation to active permission wait", metadata: [
                        "conversationId": waitingConversation.id.uuidString,
                    ])
                }
            }
            await self.recoverEmbeddedChildTasks()
            await self.restoreActiveLocalRunIfNeeded()
            await self.syncConversationsFromBackend()
        }
    }


    public func reset() {
        if !isConversationExecution { selectedExecution?.reset() }
        currentResponse = ""
        processingState = .idle
        currentTokenCount = 0
        if currentConversationId == nil {
            activeConversationHostPinnedSHA256 = Self.hostPinnedSHA256(for: selectedModelInfo)
        }
    }

    public func cancelAllActiveTurns() {
        if let currentId = currentConversationId {
            submissionUseCase.cancel(conversationID: currentId)
        }
        cancelCurrentGeneration()
        let activeIDs = Array(conversationExecutions.keys)
        for conversationID in activeIDs {
            submissionUseCase.cancel(conversationID: conversationID)
            editedResendJobs.removeValue(forKey: conversationID)?.cancel()
            if let execution = conversationExecutions.removeValue(forKey: conversationID) {
                execution.cancelCurrentGeneration()
                execution.retireForConversationDeletion()
            }
        }
        for (_, task) in editedResendJobs {
            task.cancel()
        }
        editedResendJobs.removeAll()
    }

    /// Clear a conversation and keep a backup for possible undo within a short window.
    /// If conversationId is nil, will clear currentConversationId if any.
    public func clearConversation(_ conversationId: UUID? = nil) async throws {
        guard let store = container.conversationStore else {
            // no persistent store; just clear in-memory id
            await MainActor.run {
                self.currentConversationId = nil
                self.lastDeletedConversationBackup = nil
            }
            return
        }

        let cid = conversationId ?? currentConversationId
        guard let convId = cid else {
            return
        }

        do {
            // Fetch conversation and messages for backup
            if let conv = try store.getConversation(conversationId: convId) {
                let msgs = try store.getMessages(conversationId: convId, limit: 0)
                // store backup
                await MainActor.run {
                    self.lastDeletedConversationBackup = (conversation: conv, messages: msgs, deletedAt: Date())
                }
            }

            // perform deletion
            try store.deleteConversation(conversationId: convId)
            // Only retire the session after canonical deletion succeeds. An
            // active Run rejected by Store keeps its execution and observers.
            submissionUseCase.cancel(conversationID: convId)
            editedResendJobs.removeValue(forKey: convId)?.cancel()
            if let execution = conversationExecutions.removeValue(forKey: convId) {
                execution.retireForConversationDeletion()
            }
            Task.detached { [weak self] in
                await self?.deleteRemoteConversationIfNeeded(conversationId: convId)
            }
            await MainActor.run {
                self.hostPinnedSHA256Cache.removeValue(forKey: convId)
                if self.currentConversationId == convId {
                    self.currentConversationId = nil
                }
            }

            logger.log(.info, "ChatManager", "Cleared conversation", metadata: ["conversationId": convId.uuidString])
        } catch {
            logger.log(.error, "ChatManager", "Failed to clear conversation", metadata: ["error": error.localizedDescription])
            throw error
        }
    }

    /// Undo the last clear if within 5 minutes. Restores conversation metadata and messages (with a new conversation id).
    public func undoClearConversation() async throws {
        guard let store = container.conversationStore else { throw ChatManagerError.failedToCreateConversation("no store") }
        guard let backup = lastDeletedConversationBackup else { throw ChatManagerError.failedToCreateConversation("no backup available") }

        // limit undo window to 5 minutes
        if Date().timeIntervalSince(backup.deletedAt) > 300 {
            // expire backup
            await MainActor.run { self.lastDeletedConversationBackup = nil }
            throw ChatManagerError.failedToCreateConversation("undo window expired")
        }

        // create new conversation preserving title/language/persistence flag
        let conv = try store.createConversation(title: backup.conversation.title, language: backup.conversation.language)
        let restoredConversation = Conversation(
            id: conv.id,
            title: backup.conversation.title,
            createdAt: conv.createdAt,
            lastActiveAt: backup.conversation.lastActiveAt,
            language: backup.conversation.language,
            sessionMemory: backup.conversation.sessionMemory,
            lastCompactedAt: backup.conversation.lastCompactedAt,
            selectedPromptTemplateID: backup.conversation.selectedPromptTemplateID,
            dataSourceOverrides: backup.conversation.dataSourceOverrides,
            selectedModelInfo: backup.conversation.selectedModelInfo,
            persistenceEnabled: backup.conversation.persistenceEnabled
        )
        try store.upsertConversation(restoredConversation)

        // Restore finalized history through the explicit import contract.
        try store.importMessages(
            conversationId: conv.id,
            messages: backup.messages.map { original in
                ConversationMessage(
                    conversationId: conv.id,
                    role: original.role,
                    text: original.text,
                    createdAt: original.createdAt,
                    meta: original.meta
                )
            },
            source: .backupRestore
        )

        await MainActor.run {
            self.currentConversationId = conv.id
            self.lastDeletedConversationBackup = nil
        }

        logger.log(.info, "ChatManager", "Undo clear conversation succeeded", metadata: ["restoredConversationId": conv.id.uuidString])
    }

    // MARK: - Local-only sync stubs

    public func syncNow() {}

    func syncConversationsFromBackend() async {}

    func createRemoteConversationIfNeeded(conversation: Conversation) async { _ = conversation }

    func appendRemoteMessageIfNeeded(_ message: ConversationMessage) async { _ = message }

    func updateRemoteConversationTitleIfNeeded(conversationId: UUID, title: String) async {
        _ = (conversationId, title)
    }

    func deleteRemoteConversationIfNeeded(conversationId: UUID) async { _ = conversationId }

    func canAttemptRemoteChatSync(conversationId: UUID? = nil) -> Bool {
        _ = conversationId
        return false
    }

    func parseISODate(_ raw: String?) -> Date? {
        guard let raw, !raw.isEmpty else { return nil }
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let d = iso.date(from: raw) {
            return d
        }
        let fallback = ISO8601DateFormatter()
        fallback.formatOptions = [.withInternetDateTime]
        return fallback.date(from: raw)
    }
    
    public func getStateDescription() -> String {
        if retrievalInProgress {
            return L10n.chatRetrievalInProgress
        }
        switch processingState {
        case .idle:
            return L10n.chatStateIdle
        case .loadingLocalModel:
            return L10n.chatStateLoadingLocal
        case .processingWithLocal:
            return L10n.chatStateProcessingLocal
        case .processingWithCloud:
            return L10n.chatStateProcessingCloud
        case .streaming(let progress):
            return String(format: L10n.chatStateStreamingFormat, Int(progress * 100))
        case .error(let message):
            return String(format: L10n.chatStateErrorFormat, message)
        case .completed:
            return L10n.chatStateCompleted
        }
    }
    
    public func getStateIcon() -> String {
        if retrievalInProgress {
            return "magnifyingglass"
        }
        switch processingState {
        case .idle:
            return "checkmark.circle"
        case .loadingLocalModel, .processingWithLocal, .processingWithCloud, .streaming:
            // Use a more widely-available symbol to avoid missing symbol issues
            return "hourglass"
        case .error:
            return "exclamationmark.circle.fill"
        case .completed:
            return "checkmark.circle.fill"
        }
    }
    
    public func getStateColor() -> Color {
        if retrievalInProgress {
            return Color.purple
        }
        switch processingState {
        case .idle:
            return .gray
        case .loadingLocalModel, .processingWithLocal, .processingWithCloud, .streaming:
            return .blue
        case .error:
            return .red
        case .completed:
            return .green
        }
    }
    
    // MARK: - Private Methods
    
    func ensureLocalModelLoaded() async throws {
        // Log current selection and container flags for diagnostics
        let lastSelected = self.selectedModelInfo ?? ModelSelectionManager.getLastSelectedModel()
        logger.log(.debug, "ChatManager", "ensureLocalModelLoaded start", metadata: ["selected": lastSelected?.id ?? "(none)", "useLocalModel": String(container.useLocalModel)])

        // Determine desired LMModel for the selected model id (if any)
        var desiredLMModel: LMModel? = nil
        if let sel = lastSelected, sel.isLocal {
            if let mtype = ModelDownloader.ModelType(rawValue: sel.id), let mlxName = mtype.mlxModelName {
                desiredLMModel = MLXService.availableModels.first { $0.name == mlxName }
            }
            if desiredLMModel == nil {
                desiredLMModel = MLXService.availableModels.first { $0.id == sel.id || $0.name == sel.id }
            }
        }

        guard let desiredLMModel else {
            throw NSError(
                domain: "Nola.LocalModel",
                code: 2,
                userInfo: [NSLocalizedDescriptionKey: NSLocalizedString("model.local.unavailable.error", value: "The selected local model is unavailable.", comment: "Selected local model cannot be resolved")]
            )
        }

        guard MLXService.shared.isRunning(desiredLMModel) else {
            throw NSError(
                domain: "Nola.LocalModel",
                code: 1,
                userInfo: [
                    NSLocalizedDescriptionKey: NSLocalizedString(
                        "model.local.not_started.error",
                        value: "Start the selected local model in Model Center before chatting.",
                        comment: "Local model is selected but its runtime is stopped"
                    )
                ]
            )
        }

        // Determine model-specific parameters (preferring per-conversation overrides) and apply them when switching to a local provider
        let params: ModelParameters
        if let selected = lastSelected {
            params = (try? generationParameters(for: selected, conversationID: currentConversationId))
                ?? ModelParametersStore.shared.loadParameters(for: selected.id, isLocal: selected.isLocal)
        } else {
            params = ModelParametersStore.shared.loadParameters(for: "default", isLocal: true)
        }
        guard ModelParameterLimits.outputTokens.contains(params.maxOutputTokens) else {
            throw NolaError.llm(.invalidInput(reason: "Invalid model output token limit"))
        }
        // Apply showThinking setting to ChatManager
        self.showThinking = params.showThinking

        if isConversationExecution {
            executionClient = ModelService(provider: try LocalProvider(model: desiredLMModel, parameters: params))
            return
        }

        // If we have a ModelService, switch to local provider with desired model and parameters.
        if let modelService = effectiveLLMClient as? ModelService {
            if !container.useLocalModel {
                // Apply the explicit local selection together with the mode change.
                container.useLocalModel = true
                container.reconfigureIfPossible(selectedModel: getCurrentModel())
            }
            // Directly apply the desired model and full per-conversation parameters.
            let activeService = (container.llmClient as? ModelService) ?? modelService
            try activeService.useLocalProvider(model: desiredLMModel, parameters: params)
        } else {
            // Replace client with a ModelService backed by a LocalProvider using desired model and params
            container.llmClient = ModelService(provider: try LocalProvider(model: desiredLMModel, parameters: params))
        }

        logger.log(
            .info,
            "ChatManager",
            "Local model initialized",
            metadata: ["appliedModel": desiredLMModel.id]
        )
    }
}

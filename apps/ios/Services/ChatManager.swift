// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Combine
import os
import SwiftUI
import UIKit
import UniformTypeIdentifiers

nonisolated struct IOSChatModelChanged: LocalizedError {
    var errorDescription: String? { String(localized: "Model route changed") }
}

nonisolated extension ModelInfo {
    func requireSameChatTarget(_ current: ModelInfo?) throws {
        guard let current, isWebBackend == current.isWebBackend else { throw IOSChatModelChanged() }
        if isWebBackend {
            guard baseURL == current.baseURL, tlsCertificateSHA256 == current.tlsCertificateSHA256 else { throw IOSChatModelChanged() }
        } else if id != current.id || isLocal != current.isLocal || baseURL != current.baseURL
            || effectiveUpstreamModelId != current.effectiveUpstreamModelId || cloudCredential != current.cloudCredential {
            throw IOSChatModelChanged()
        }
    }
}

@MainActor final class SendConversationTurnUseCase {
    struct Prepared {
        let conversationID: UUID
        let identity: IOSCanonicalAgentTurnIdentity
        let execution: ChatManager
        let draft: ConversationComposerDraftStore.Submission
        let configurationRevision: Int64?
        let expectedModel: ModelInfo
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
        var queuedMessageID: String? = nil
    }
    private unowned let workspace: ChatManager
    private var runs: [UUID: (identity: UUID, runID: String, task: Task<Void, Never>)] = [:]
    init(workspace: ChatManager) { self.workspace = workspace }

    func prepare(initialParameters: ModelParameters?, drafts: inout ConversationComposerDraftStore, expectedModel: ModelInfo) throws -> Prepared {
        try workspace.reconcileCommittedDraftSubmissions()
        try drafts.validateForSubmission()
        switch (workspace.currentConversationId, drafts.selected) {
        case (.some(let selected), .conversation(let draftOwner)) where selected == draftOwner: break
        case (.none, .unsent(_)): break
        default:
            throw IOSApplicationRuntimeError.rejected("Conversation selection changed. Your original draft is retained; reopen its conversation before sending.")
        }
        if workspace.currentConversationId == nil { try expectedModel.requireSameChatTarget(workspace.selectedModelInfo) }
        guard let conversationID = workspace.currentConversationId ??
                workspace.startConversation(initialParameters: initialParameters, selectOnCreate: false) else {
            throw IOSApplicationRuntimeError.rejected(String(localized: "chat.history.create_failed"))
        }
        let configuration = try workspace.conversationForSubmission(conversationID)
        try expectedModel.requireSameChatTarget(configuration.selectedModelInfo)
        guard runs[conversationID] == nil,
              let execution = workspace.executionForConversation(conversationID, prepareForSubmission: true),
              execution.canBeginNewMessage else { throw DeviceAgentCoordinatorError.alreadyRunning }
        let identity = IOSCanonicalAgentTurnIdentity(userMessageID: UUID())
        let configurationRevision = configuration.configurationRevision
        let submittedDraft = try drafts.prepareSubmission(to: conversationID, identity: identity, configurationRevision: configurationRevision)
        workspace.currentConversationId = conversationID
        execution.prepareAgentTrace(conversationId: conversationID, canonicalAssistantMessageID: identity.assistantMessageID)
        execution.thinking = ""; execution.thinkingFinished = false; execution.currentResponse = ""
        execution.hostToolEvents = []; execution.sourceReferences = []
        return Prepared(conversationID: conversationID, identity: identity, execution: execution, draft: submittedDraft,
                        configurationRevision: configurationRevision, expectedModel: expectedModel)
    }

    func submittedRunID(for conversationID: UUID) -> String? { runs[conversationID]?.runID }

    func start(_ prepared: Prepared, input: Input, observers: [AnyCancellable],
               onCommit: (@MainActor @Sendable () -> Void)? = nil,
               onSettled: (@MainActor (Bool) -> Void)? = nil,
               completed: @escaping @MainActor (Result<String, Error>) async -> Void) {
        let owner = prepared.conversationID
        guard runs[owner] == nil else { return }
        let identity = prepared.identity.visibleAssistantMessageID, execution = prepared.execution, submittedDraft = prepared.draft
        execution.beginSubmissionAttempt()
        execution.enableRetrieval = input.retrievalEnabled
        execution.preferredNativeAppHostId = input.preferredHostID
        execution.hybridDeviceToolsEnabled = input.hybridToolsEnabled
        execution.hybridDeviceCapabilities = input.hybridCapabilities
        let task = Task { [self] in
            var completedNormally = false
            execution.submissionCommitted = {
                try? submittedDraft.committed()
                onCommit?()
            }
            defer {
                execution.submissionCommitted = nil
                observers.forEach { $0.cancel() }
                if runs[owner]?.identity == identity { runs[owner] = nil }
                try? workspace.reconcileCommittedDraftSubmissions()
                // The final UI update can suspend after the stream has ended.
                // Hand off only once this submission has released its owner.
                onSettled?(completedNormally && !Task.isCancelled)
            }
            let result: Result<String, Error>
            do {
                let current = try workspace.conversationForSubmission(owner)
                try prepared.expectedModel.requireSameChatTarget(current.selectedModelInfo)
                guard current.configurationRevision == prepared.configurationRevision else {
                    throw IOSConversationPermissionError()
                }
                result = .success(try await execution.processMessage(
                    input.prompt, displayMessage: input.displayText, userMessageMeta: input.metadata,
                    attachments: input.attachments, userMessageID: prepared.identity.visibleUserMessageID,
                    assistantMessageID: identity, responseStyle: input.responseStyle,
                    selectedExperts: input.selectedExperts, expertMentions: input.expertMentions,
                    expertSelectionSourceEpoch: input.expertSelectionSourceEpoch,
                    queuedMessageID: input.queuedMessageID,
                    expectedModel: prepared.expectedModel,
                    onConfirmedCompletion: { completedNormally = true }
                ))
            } catch {
                execution.recordSubmissionFailure(error)
                result = .failure(error)
            }
            await completed(result)
        }
        runs[owner] = (identity, prepared.identity.submissionID, task)
    }

    func cancel(conversationID: UUID) {
        let submission = runs[conversationID]?.task, editedResend = workspace.editedResendTask(for: conversationID)
        guard let execution = workspace.executionForConversation(conversationID) else {
            submission?.cancel(); editedResend?.cancel(); return
        }
        execution.cancelCurrentGeneration { submission?.cancel(); editedResend?.cancel() }
    }
}

@MainActor enum IOSConversationRunConfiguration {
    static func localProvider(
        model: ModelInfo, parameters: ModelParameters, availableModels: [LMModel]? = nil,
        generation: ((LocalProviderGenerationRequest) async throws -> AsyncThrowingStream<String, Error>)? = nil
    ) throws -> LocalProvider {
        guard model.isLocal else { throw NolaError.llm(.invalidInput(reason: "Expected a local model")) }
        let catalogName = ModelDownloader.ModelType(rawValue: model.id)?.mlxModelName
        guard let selected = (availableModels ?? MLXService.availableModels).first(where: {
            $0.id == model.id || $0.name == model.id || (catalogName != nil && $0.name == catalogName)
        }) else { throw NolaError.llm(.invalidInput(reason: "The selected local model is unavailable")) }
        return try LocalProvider(model: selected, parameters: parameters, generation: generation)
    }

    static func directCloudProviderConfig(profile: IOSResolvedCloudRunProfile, parameters: ModelParameters) throws -> OpenAIProvider.Config {
        let model = profile.model
        guard !model.isLocal, !model.isWebBackend, let baseURL = model.baseURL.flatMap(URL.init(string:)) else {
            throw NolaError.llm(.notConfigured)
        }
        let apiKey = model.apiKey ?? ""
        if let plan = profile.chatGPTPlan {
            guard plan.account == baseURL.absoluteString, model.id == "\(plan.account)/\(plan.model)",
                  model.apiKey == nil, model.cloudCredential == nil else { throw IOSChatGPTPlanError.unavailable }
        } else {
            guard !model.isChatGPTPlan, !apiKey.isEmpty || model.cloudCredential == .anonymous else {
                throw NolaError.llm(.notConfigured)
            }
        }
        guard model.wireProtocol == nil || [.chatCompletions, .responses, .anthropic, .gemini].contains(model.wireProtocol) else {
            throw NolaError.llm(.invalidInput(reason: "This iOS provider does not support the selected model's wire protocol."))
        }
        var configuration = OpenAIProvider.Config(
            baseURL: baseURL, apiKey: apiKey, model: model.effectiveUpstreamModelId,
            wireProtocol: model.wireProtocol ?? .chatCompletions,
            executionCapabilities: profile.chatGPTPlan?.capabilities ?? model.executionCapabilities ?? .init(),
            temperature: parameters.temperature, topP: parameters.topP, maxCompletionTokens: parameters.maxOutputTokens,
            presencePenalty: parameters.presencePenalty, frequencyPenalty: parameters.frequencyPenalty,
            seed: parameters.seed, stopSequences: parameters.stopSequences.split(whereSeparator: \.isNewline).map(String.init)
        )
        configuration.reasoningSelection = profile.reasoningSelection
        configuration.reasoningTier = profile.reasoningTier
        configuration.reasoningSummarySupported = profile.reasoningSummarySupported
        try OpenAIProvider.validateGenerationConfiguration(configuration)
        return configuration
    }
}

@MainActor
public final class ChatManager: ObservableObject {
    let inspectorDisplayCache = AppleInspectorDisplayCache<IOSInspectorDisplayEntry>()
    public nonisolated static let autoCompactTriggerPercentDefault = CorePresentationPolicy.autoCompactDefault
    public nonisolated static let autoCompactTriggerPercentRange = CorePresentationPolicy.autoCompactRange
    private static let maxCachedConversationExecutions = 16

    public struct V2UserQuestionPrompt: Identifiable, Equatable, Sendable {
        public let requestID: String
        public let conversationID: String
        public let question: String
        public let options: [String]
        public var id: String { requestID }
        public init(requestID: String, conversationID: String, question: String, options: [String] = []) {
            self.requestID = requestID; self.conversationID = conversationID; self.question = question; self.options = options
        }
    }

    /// Editor state belongs to one exact pending request, not to the visible
    /// screen. Leaving the conversation must not discard an unsubmitted reply.
    @MainActor final class QuestionReplyEditor: ObservableObject {
        let prompt: V2UserQuestionPrompt
        let source: AppleUIIntentSource?
        @Published var text = ""
        @Published var submitting = false
        @Published var error: String?

        init(prompt: V2UserQuestionPrompt, source: AppleUIIntentSource?) {
            self.prompt = prompt
            self.source = source
        }
    }

    lazy var submissionUseCase = SendConversationTurnUseCase(workspace: self)
    @Published public var processingState: ChatProcessingState = .idle
    @Published var submissionFailure: String?
    @Published public var currentResponse: String = ""
    @Published public var thinking: String = ""
    @Published public var showThinking: Bool = true
    @Published public var thinkingFinished: Bool = false
    @Published public var hostToolEvents: [HostAgentToolEvent] = []
    @Published public var sourceReferences: [ChatSourceReference] = []
    @Published var committedAssistantProjection: IOSCommittedAssistantProjection?
    @Published var committedAssistantJournalContent: IOSJournalMessageContent?
    @Published var committedAssistantJournalBatch: [IOSJournalMessageContent] = []
    @Published var committedJournalPresentation: IOSCommittedJournalPresentation?
    var remoteJournalPresentationCache = IOSRemoteJournalPresentationCache()
    @Published public internal(set) var agentTraceProjection = AgentRunProjection()
    @Published public internal(set) var latestResponseMeta: [String: String] = [:]
    @Published public internal(set) var hostPermissionSubmissionError: String?
    @Published public internal(set) var submittingHostPermissionRequestID: String?
    @Published var unknownEffectRecovery: IOSUnknownEffectRecoveryPresentation?
    @Published var unknownEffectRecoveryError: String?
    @Published var unknownEffectRecoveryChecking = false
    @Published var unknownEffectPendingConversationID: UUID?
    var frozenUnknownEffectInspection: IOSUnknownEffectRecoveryInspection?
    @Published public var pendingHostPermissionRequest: HostAgentPermissionRequest?
    private(set) var questionReplyEditor: QuestionReplyEditor?
    @Published public var pendingV2UserQuestions: [V2UserQuestionPrompt] = [] {
        didSet {
            if isConversationExecution, oldValue.first != pendingV2UserQuestions.first {
                questionReplyEditor = pendingV2UserQuestions.first.map {
                    QuestionReplyEditor(prompt: $0, source: questionProvider?.uiIntentSource)
                }
            }
        }
    }
    public var pendingV2UserQuestion: V2UserQuestionPrompt? { pendingV2UserQuestions.first }
    @Published public internal(set) var v2UiSurfaces: [AgentCoreJSONValue] = []
    @Published public internal(set) var v2SessionID: String?
    @Published public internal(set) var v2CompactionSummary: String?
    @Published public internal(set) var pendingHostPermissionConversationId: UUID?
    public var hybridDeviceToolsEnabled = false
    public var hybridDeviceCapabilities: Set<String> = []
    @Published public internal(set) var agentCoreSnapshot: AgentCoreSnapshot?
    @Published var runtimeSnapshotByConversation: [String: AppleConversationRuntimeSnapshot] = [:]
    @Published var permissionConfigurationRevisions: [UUID: Int64] = [:]
    @Published var remotePermissionConfigurations: [UUID: IOSRemotePermissionConfiguration] = [:]
    var permissionPolicyObservationTasks: [UUID: Task<Void, Never>] = [:]
    var remotePermissionCommitRevisions: [UUID: Int64] = [:]
    var permissionConfigurationRunIDs: [UUID: String] = [:]
    @Published var permissionConfigurationOwner: IOSPermissionConfigurationOwner = .unknown
    var permissionOwnerProjectionRunID: String?
    var permissionCommittedModes: [UUID: IOSPermissionMode] = [:]
    var draftPermissionSelection: IOSPermissionMode?
    /// Chosen for this draft, or else the default from Permissions & Data.
    public var draftPermissionMode: IOSPermissionMode {
        get { draftPermissionSelection ?? container.applicationRuntime.defaultPermissionMode() }
        set { draftPermissionSelection = newValue }
    }
    var permissionObservedIdentity: IOSRemoteSubmissionIdentity?
    var permissionObservedRecovery: String?
    var permissionHydration: [UUID: IOSPermissionHydrationState] = [:]
    var activeCoreAgentTurnPump: AppleCoreAgentTurnPump?
    var activeCoreAgentTurnTask: Task<IOSCoreAgentTurnResult, Error>?
    var coreAgentApprovalContinuations: [String: CheckedContinuation<AgentCorePermissionDecision, Never>] = [:]
    var coreAgentUserQuestionContinuations: [String: CheckedContinuation<String?, Never>] = [:]
    @Published public internal(set) var agentTaskProjection = AgentCoreTaskProjection()
    @Published public internal(set) var localAgentPermissionRequest: IOSAgentPermissionRequest?
    @Published public internal(set) var localAgentScopedResourceRequest: IOSAgentPermissionRequest?
    var localAgentPermissionQueue: [IOSAgentPermissionRequest] = []
    @Published public var currentTokenCount: Int = 0
    @Published public var selectedModelInfo: ModelInfo?
    @Published public internal(set) var activeConversationHostPinnedSHA256: String? = nil
    var hostPinnedSHA256Cache: [UUID: String?] = [:]
    @Published public internal(set) var currentExecutionBackend: String = "nola"
    @Published public var preferredNativeAppHostId: String = ""
    @Published public var modelFallbackNotice: String? = nil
    @Published public var enableRetrieval: Bool = false
    @Published public var retrievalInProgress: Bool = false
    /// Why the live reply waits, in the words of Core. Gone as soon as it goes on.
    @Published var modelRetry: String?
    var inPlaceExpertWorkspaces: [UUID: IOSRoomSubmissionWorkspace] = [:]
    var editedResendJobs: [UUID: Task<Void, Never>] = [:]
    let container: ServiceContainer
    var submissionCommitted: (@MainActor @Sendable () -> Void)? {
        didSet {
            if submissionCommitted == nil { wakeDeferredLocalGoalIfReady() }
        }
    }
    let isConversationExecution: Bool
    var automationExecutions: [String: ChatManager] = [:]
    var executionClient: LLMClient?
    var messageInFlight = false
    var remoteQueuedUIIdentity: IOSCanonicalAgentTurnIdentity?
    var remoteUIWakeTask: Task<Void, Never>?
    var remoteUIWakeRequested = false
    var remoteUIWakeSuppressed = false
    var rejectedUIQueue: (conversationID: UUID, provider: WebAgentProvider, sourceStoreEpoch: String, receipt: IOSSourceSubmissionReceipt)?
    var queuedUIInput: (admission: IOSQueuedUserAdmission, identity: IOSCanonicalAgentTurnIdentity)?
    var queuedSuccessorReady = false
    var queuedSuccessorTask: Task<Void, Never>?
    var executionContextManager: ContextManager?
    var conversationExecutions: [UUID: ChatManager] = [:]
    var conversationExecutionAccessOrder: [UUID] = []
    var newlyCreatedConversationID: UUID?
    var knownUnsubmittedConversationID: UUID?
    var selectedExecutionSubscriptions = Set<AnyCancellable>()
    let logger = Logger.shared
    var roomPreparedModel: IOSPreparedRunModel?
    var roomExpertEntry: AppleExpertMessageEntry<AgentCoreJSONValue>?
    var roomCapturedInstructions: [AppleExpertPromptDefinition<AgentCoreJSONValue>]?
    var roomCanonicalIdentity: IOSCanonicalAgentTurnIdentity?
    var roomRemotePreparationOnly = false
    var roomRemoteReplayIdentity: IOSRemoteSubmissionIdentity?
    var activeGenerationId: UInt64 = 0
    var committedAssistantOwner: IOSCommittedAssistantOwner?
    lazy var committedJournalReader = IOSAssistantJournalReader(store: container.applicationRuntime)
    var committedJournalReadTask: Task<Void, Never>?
    var pendingJournalCursors: [IOSAssistantJournalIdentity: IOSAssistantJournalCursor] = [:]
    let hostPermissionSession = IOSHostPermissionSession()
    var bridgeScopedResourceContinuation: CheckedContinuation<AgentCoreJSONValue?, Never>?
    var localAgentPermissionDecisions: [String: AgentCorePermissionDecision] = [:]
    var activeHostConversationId: String?
    var remoteSubmissionProviders: [String: WebAgentProvider] = [:]
    let remoteTaskObservation = IOSRemoteTaskObservation()
    let remoteRunObserver = IOSRemoteRunObserver()
    var remoteResumeTask: Task<Void, Never>?
    var remoteResumeID: UUID?
    var remoteStreamGeneration: UInt64?
    var remoteRecoveryGeneration: UInt64 = 0
    var pendingRemoteRecovery: UInt64?
    var observedRemoteRun: IOSRunObservation?
    @Published var remoteObservationUnresolved = false
    weak var localGoalWorkspace: ChatManager?
    var localGoalDriver: Task<Void, Never>?
    var localGoalDriverID: UUID?
    var localGoalWakeRequested = false
    var localGoalRunID: String?
    var remoteObservationForeground = true
    var remoteLifecycleSubscriptions = Set<AnyCancellable>()
    var backgroundGraceTask: Task<Void, Never>?
    var backgroundLifecycleGeneration: UInt64 = 0
    let backgroundTaskLock = OSAllocatedUnfairLock<UIBackgroundTaskIdentifier>(initialState: .invalid)
    @Published public internal(set) var remoteRunNeedsResume = false
    @Published public internal(set) var remoteRunObservationError: String?
    @Published public internal(set) var remoteSubmissionPending = false
    var agentTraceReducer = AgentTraceReducer()
    var agentTraceContext = AgentTraceContext(conversationId: "")
    var webAgentTaskProjectionReducer = AgentCoreTaskProjectionReducer()
    let agentCoreHostExecutor: IOSAgentHostExecutor
    let agentCorePermissionBroker = IOSAgentPermissionBroker()
    var cancellationInFlight = false

    @Published public var currentConversationId: UUID? {
        didSet {
            guard currentConversationId != oldValue else { return }
            if !isConversationExecution {
                // An unsent draft's choice belongs to its first conversation.
                if currentConversationId != nil { draftPermissionSelection = nil }
                if let oldValue { conversationExecutions[oldValue]?.discardLocalGoalControl() }
                selectConversationExecution()
                return
            }
            remoteRunObserver.cancel(); remoteTaskObservation.cancel()
            agentTaskProjection = AgentCoreTaskProjection()
            webAgentTaskProjectionReducer = AgentCoreTaskProjectionReducer()
            remoteResumeTask?.cancel(); remoteResumeTask = nil; remoteResumeID = nil
            remoteRecoveryGeneration &+= 1
            observedRemoteRun = nil; permissionConfigurationOwner = .unknown
            remoteRunNeedsResume = false; remoteSubmissionPending = false
            let selectedConversation = currentConversationId.flatMap { try? container.conversationStore?.getConversation(conversationId: $0) }
            updateCachedHostPinnedSHA256(for: currentConversationId, model: selectedConversation?.selectedModelInfo ?? selectedModelInfo)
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

    deinit {
        let taskID = backgroundTaskLock.withLock { current -> UIBackgroundTaskIdentifier in
            let previous = current; current = .invalid; return previous
        }
        if taskID != .invalid { Task { @MainActor in UIApplication.shared.endBackgroundTask(taskID) } }
    }

    func reconcileCommittedDraftSubmissions() throws {
        guard let store = container.conversationStore else { return }
        let repository = FileConversationDraftRepository.scoped(to: container.applicationRuntime)
        for ticket in try repository.pendingSubmissions() {
            if try store.getMessages(conversationId: ticket.conversationID, limit: 0).contains(where: { $0.id == ticket.userMessageID && $0.role == .user }) {
                try repository.commitSubmission(ticket)
            }
        }
    }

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
        // A stale queued item is reported with a reload action in its queue.
        guard !(error is CancellationError), !(error is IOSStaleQueuedMessage) else { return }
        submissionFailure = Self.mainExpertRejection(error)?.localizedDescription ?? error.localizedDescription
    }

    func enqueuePendingV2UserQuestion(_ prompt: V2UserQuestionPrompt) {
        if let index = pendingV2UserQuestions.firstIndex(where: { $0.requestID == prompt.requestID }) {
            pendingV2UserQuestions[index] = prompt
        } else {
            pendingV2UserQuestions.append(prompt)
        }
    }

    func removePendingV2UserQuestion(requestID: String) { pendingV2UserQuestions.removeAll { $0.requestID == requestID } }
    func clearPendingV2UserQuestions() { pendingV2UserQuestions.removeAll() }

    func runtimeSnapshot(for conversationID: String?) -> AppleConversationRuntimeSnapshot? {
        guard let id = conversationID?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty else { return nil }
        return runtimeSnapshotByConversation[id] ?? runtimeSnapshotByConversation[id.lowercased()]
    }
    func runtimeSnapshot(for conversationID: UUID?) -> AppleConversationRuntimeSnapshot? { runtimeSnapshot(for: conversationID?.uuidString) }
    func runtimePhase(for conversationID: String?) -> AppleConversationPhase { runtimeSnapshot(for: conversationID)?.phase ?? .idle }
    func runtimePhase(for conversationID: UUID?) -> AppleConversationPhase { runtimePhase(for: conversationID?.uuidString) }
    func runtimePendingInteractions(for conversationID: String?) -> [AppleRuntimePendingInteraction] { runtimeSnapshot(for: conversationID)?.pendingInteractions ?? [] }
    func runtimePendingInteractions(for conversationID: UUID?) -> [AppleRuntimePendingInteraction] { runtimePendingInteractions(for: conversationID?.uuidString) }
    func runtimeLiveTurn(for conversationID: String?) -> AppleLiveTurnSnapshot? { runtimeSnapshot(for: conversationID)?.liveTurn }
    func runtimeLiveTurn(for conversationID: UUID?) -> AppleLiveTurnSnapshot? { runtimeLiveTurn(for: conversationID?.uuidString) }

    func recordRuntimeSnapshot(_ snapshot: AppleConversationRuntimeSnapshot, for conversationID: UUID? = nil) {
        let rawKey = (conversationID?.uuidString ?? snapshot.conversationID).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !rawKey.isEmpty else { return }
        runtimeSnapshotByConversation[rawKey.lowercased()] = snapshot
        guard let currentID = currentConversationId, currentID.uuidString.caseInsensitiveCompare(rawKey) == .orderedSame, !processingState.blocksInput else { return }

        let pendingInteractions = snapshot.pendingInteractions.filter {
            AppleRemoteHostAPI.sameOwner($0.conversationID, snapshot.conversationID)
        }
        let head = pendingInteractions.first
        // Restored questions must be routed through the same execution as live
        // stream events. Preserve full FIFO order instead of truncating to 1.
        if let owner = isConversationExecution ? self : selectedExecution, owner.currentConversationId == currentID {
            let questions: [V2UserQuestionPrompt] = pendingInteractions.compactMap { item in
                guard item.kind == "user_question",
                      let question = item.question?.trimmingCharacters(in: .whitespacesAndNewlines),
                      !question.isEmpty else { return nil }
                return V2UserQuestionPrompt(
                    requestID: item.requestID,
                    conversationID: item.conversationID,
                    question: question,
                    options: item.options ?? []
                )
            }
            if !questions.isEmpty {
                if owner.pendingV2UserQuestions != questions { owner.pendingV2UserQuestions = questions }
            } else if !owner.pendingV2UserQuestions.isEmpty {
                owner.clearPendingV2UserQuestions()
            }
        }
        let targetOwner = (isConversationExecution ? self : selectedExecution) ?? self
        let headApproval = pendingInteractions.first(where: { $0.kind == "approval" })
        if pendingHostPermissionConversationId == currentID && pendingHostPermissionRequest?.id != headApproval?.requestID {
            cancelHostPermissionInteraction()
        }
        if let approval = headApproval {
            if targetOwner.pendingHostPermissionRequest?.id != approval.requestID {
                let tool = approval.toolName ?? ""
                let command = AppleToolDisplayName.isCommand(tool)
                let review = approval.approvalArgumentsText
                let restoredRequest = HostAgentPermissionRequest(
                    id: approval.requestID, allowConversation: approval.allowSessionGrant == true,
                    toolName: tool, argsPreview: command ? (review ?? "") : (approval.targetPreview ?? review ?? ""),
                    reason: approval.reason ?? "", sessionId: approval.conversationID,
                    canonicalRunID: approval.runId, expiresAt: approval.expiresAtMs, requiresHostReview: true,
                    suggestedPrefix: approval.suggestedPrefix
                )
                let remoteID = approval.conversationID
                let activeModel = targetOwner.selectedModelInfo ?? selectedModelInfo
                Task { @MainActor [weak targetOwner] in
                    guard let targetOwner, targetOwner.currentConversationId == currentID,
                          let model = activeModel, model.isWebBackend,
                          let connection = model.pairedHostConnection else { return }
                    let config = WebAgentProvider.Config(
                        baseURL: connection.baseURL,
                        token: connection.token,
                        model: model.effectiveUpstreamModelId,
                        pinnedCertificateSHA256: model.tlsCertificateSHA256,
                        expectedHostId: connection.hostID
                    )
                    let provider = WebAgentProvider(config: config)
                    _ = targetOwner.startHostPermissionInteraction(
                        restoredRequest,
                        conversationId: currentID,
                        isCurrent: { [weak targetOwner] in targetOwner?.currentConversationId == currentID },
                        send: { payload in
                            var body = payload
                            if body["session_id"] == nil { body["session_id"] = remoteID }
                            try await provider.submitHostPermissionDecision(body)
                        }
                    )
                }
            }
        } else if head == nil && snapshot.phase == .running {
            if selectedModelInfo?.isWebBackend == true { remoteRunNeedsResume = true }
        }
    }

    func cancelCoreAgentInteractions() {
        if !coreAgentApprovalContinuations.isEmpty {
            let pending = coreAgentApprovalContinuations; coreAgentApprovalContinuations.removeAll()
            for (requestId, continuation) in pending { removeLocalAgentPermission(requestId: requestId); continuation.resume(returning: .deny) }
        }
        if !coreAgentUserQuestionContinuations.isEmpty {
            let pending = coreAgentUserQuestionContinuations; coreAgentUserQuestionContinuations.removeAll()
            for (requestId, continuation) in pending { removePendingV2UserQuestion(requestID: requestId); continuation.resume(returning: nil) }
        }
    }

    private func endTrackedBackgroundTask() {
        let taskID = backgroundTaskLock.withLock { current -> UIBackgroundTaskIdentifier in
            let previous = current; current = .invalid; return previous
        }
        if taskID != .invalid { UIApplication.shared.endBackgroundTask(taskID) }
    }

    func beginBackgroundGraceWindow() {
        cancelBackgroundGraceWindow()
        let generation = backgroundLifecycleGeneration, lock = backgroundTaskLock
        let taskID = UIApplication.shared.beginBackgroundTask(withName: "nola.chat.backgroundGrace") { [weak self, lock] in
            let expiredTaskID = lock.withLock { current -> UIBackgroundTaskIdentifier in
                let previous = current; current = .invalid; return previous
            }
            if expiredTaskID != .invalid { MainActor.assumeIsolated { UIApplication.shared.endBackgroundTask(expiredTaskID) } }
            Task { @MainActor in await self?.finishBackgroundGraceTeardown(expectedGeneration: generation) }
        }
        backgroundTaskLock.withLock { $0 = taskID }
        backgroundGraceTask = Task { @MainActor [weak self] in
            do { try await Task.sleep(for: .seconds(20)) } catch { return }
            guard let self, !Task.isCancelled else { return }
            await self.finishBackgroundGraceTeardown(expectedGeneration: generation)
        }
    }

    func cancelBackgroundGraceWindow() {
        backgroundLifecycleGeneration &+= 1
        backgroundGraceTask?.cancel(); backgroundGraceTask = nil
        endTrackedBackgroundTask()
    }

    func finishBackgroundGraceTeardown(expectedGeneration: UInt64? = nil) async {
        let generation = expectedGeneration ?? backgroundLifecycleGeneration
        guard generation == backgroundLifecycleGeneration else { endTrackedBackgroundTask(); return }
        backgroundGraceTask?.cancel(); backgroundGraceTask = nil
        remoteObservationForeground = false
        for session in conversationExecutions.values {
            session.remoteObservationForeground = false
            session.remoteRunObserver.cancel()
            session.remoteTaskObservation.cancel()
            session.remoteResumeTask?.cancel()
            session.remoteRecoveryGeneration &+= 1
        }
        await pauseLocalGoalForLifecycle()
        guard generation == backgroundLifecycleGeneration else { return }
        remoteRunObserver.cancel(); remoteTaskObservation.cancel(); remoteResumeTask?.cancel()
        remoteRecoveryGeneration &+= 1
        endTrackedBackgroundTask()
    }

    func retireObserversAndTasks() {
        cancelBackgroundGraceWindow()
        localGoalDriverID = nil
        localGoalDriver?.cancel(); localGoalDriver = nil
        localGoalWakeRequested = false
        localGoalRunID = nil
        remoteRunObserver.cancel(); remoteTaskObservation.cancel()
        remoteResumeTask?.cancel(); remoteResumeTask = nil
        remoteUIWakeTask?.cancel(); remoteUIWakeTask = nil
        remoteLifecycleSubscriptions.removeAll()
        remoteRecoveryGeneration &+= 1
    }

    func retireForConversationDeletion() {
        activeGenerationId &+= 1
        cancelCoreAgentInteractions()
        bridgeScopedResourceContinuation?.resume(returning: nil); bridgeScopedResourceContinuation = nil
        cancelHostPermissionInteraction(); clearPendingV2UserQuestions()
        v2CompactionSummary = nil; localAgentPermissionRequest = nil; localAgentScopedResourceRequest = nil
        localAgentPermissionQueue.removeAll(); localAgentPermissionDecisions.removeAll()
        retrievalInProgress = false
        activeCoreAgentTurnPump?.cancel(); activeCoreAgentTurnPump = nil
        activeCoreAgentTurnTask?.cancel(); activeCoreAgentTurnTask = nil
        processingState = .idle
        retireObserversAndTasks()
    }

    func editedResendTask(for conversationID: UUID) -> Task<Void, Never>? { editedResendJobs[conversationID] }

    var canCancelRejectedUIQueue: Bool {
        isConversationExecution ? rejectedUIQueue?.conversationID == currentConversationId : (selectedExecution?.canCancelRejectedUIQueue ?? false)
    }
    var effectiveLLMClient: LLMClient { executionClient ?? container.llmClient }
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

    private func touchConversationExecution(_ conversationID: UUID) {
        if let idx = conversationExecutionAccessOrder.firstIndex(of: conversationID) { conversationExecutionAccessOrder.remove(at: idx) }
        conversationExecutionAccessOrder.append(conversationID)
    }

    private func evictIdleConversationExecutionsIfNeeded() {
        guard !isConversationExecution, conversationExecutions.count > Self.maxCachedConversationExecutions else { return }
        var remaining: [UUID] = []
        remaining.reserveCapacity(conversationExecutionAccessOrder.count)
        for id in conversationExecutionAccessOrder {
            if conversationExecutions.count <= Self.maxCachedConversationExecutions { remaining.append(id); continue }
            guard id != currentConversationId, let session = conversationExecutions[id],
                  !session.messageInFlight, !session.processingState.blocksInput,
                  session.activeCoreAgentTurnTask == nil, session.activeCoreAgentTurnPump == nil,
                  session.observedRemoteRun == nil, session.pendingHostPermissionRequest == nil,
                  session.localAgentPermissionRequest == nil, session.pendingV2UserQuestions.isEmpty else {
                remaining.append(id); continue
            }
            conversationExecutions.removeValue(forKey: id)
        }
        conversationExecutionAccessOrder = remaining
    }

    var selectedExecution: ChatManager? { currentConversationId.flatMap { conversationExecutions[$0] } }

    var canBeginNewMessage: Bool {
        if !isConversationExecution { return unknownEffectPendingConversationID == nil && (selectedExecution?.canBeginNewMessage ?? true) }
        return !messageInFlight && !processingState.blocksInput && activeCoreAgentTurnTask == nil && activeCoreAgentTurnPump == nil
            && !remoteObservationUnresolved && observedRemoteRun == nil && !unknownEffectRecoveryChecking
            && (unknownEffectRecovery == nil || unknownEffectRecovery?.phase == .blocked || unknownEffectRecovery?.phase == .rejected)
    }

    func executionForConversation(_ conversationID: UUID, prepareForSubmission: Bool = false) -> ChatManager? {
        if isConversationExecution { return currentConversationId == conversationID ? self : nil }
        guard let session = conversationExecutions[conversationID] else { return nil }
        touchConversationExecution(conversationID)
        if prepareForSubmission, currentConversationId == conversationID, !session.processingState.blocksInput,
           session.activeCoreAgentTurnTask == nil, session.selectedModelInfo != selectedModelInfo {
            session.selectedModelInfo = selectedModelInfo
            session.executionClient = (container.llmClient as? ModelService)?.makeScopedClient() ?? ModelService(provider: container.llmClient)
        }
        return session
    }

    func ensureExecutionForConversation(_ conversationID: UUID) -> ChatManager? {
        if isConversationExecution { return currentConversationId == conversationID ? self : nil }
        if let existing = conversationExecutions[conversationID] { touchConversationExecution(conversationID); return existing }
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
                let config = WebAgentProvider.Config(baseURL: connection.baseURL, token: connection.token, model: model.effectiveUpstreamModelId, pinnedCertificateSHA256: model.tlsCertificateSHA256, expectedHostId: connection.hostID)
                session.executionClient = (container.llmClient as? ModelService)?.makeScopedWebAgentClient(config: config) ?? ModelService(provider: WebAgentProvider(config: config))
            } else {
                let parameters = try generationParameters(for: model, conversationID: conversationID)
                if model.isLocal {
                    session.executionClient = ModelService(provider: try IOSConversationRunConfiguration.localProvider(model: model, parameters: parameters))
                } else {
                    let resolved = try ModelSelectionManager.resolvedCloudProfileForRun(model, using: container.applicationRuntime, parameters: parameters)
                    let configuration = try IOSConversationRunConfiguration.directCloudProviderConfig(profile: resolved, parameters: parameters)
                    session.executionClient = ModelService(provider: OpenAIProvider(config: configuration, application: container.applicationRuntime))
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

    func selectConversationExecution() {
        selectedExecutionSubscriptions.removeAll()
        guard let id = currentConversationId else {
            unknownEffectRecovery = nil; unknownEffectRecoveryError = nil; unknownEffectRecoveryChecking = false; unknownEffectPendingConversationID = nil
            processingState = .idle; currentResponse = ""; thinking = ""; hostToolEvents = []
            pendingHostPermissionRequest = nil; pendingHostPermissionConversationId = nil
            pendingV2UserQuestions = []; v2UiSurfaces = []; v2SessionID = nil; v2CompactionSummary = nil
            localAgentPermissionRequest = nil; localAgentScopedResourceRequest = nil
            committedAssistantProjection = nil; committedAssistantJournalContent = nil; committedAssistantJournalBatch = []; committedJournalPresentation = nil
            agentTraceProjection = AgentRunProjection(); agentTaskProjection = AgentCoreTaskProjection()
            agentCoreSnapshot = nil; permissionConfigurationOwner = .inactive; latestResponseMeta = [:]
            currentTokenCount = 0; retrievalInProgress = false; modelRetry = nil; thinkingFinished = false; sourceReferences = []
            hostPermissionSubmissionError = nil; submittingHostPermissionRequestID = nil; modelFallbackNotice = nil
            remoteObservationUnresolved = false
            remoteRunNeedsResume = false; remoteSubmissionPending = false; remoteRunObservationError = nil
            activeConversationHostPinnedSHA256 = Self.hostPinnedSHA256(for: selectedModelInfo)
            return
        }
        guard let session = ensureExecutionForConversation(id) else { return }
        selectedModelInfo = session.selectedModelInfo
        session.localGoalWorkspace = self
        session.remoteObservationForeground = remoteObservationForeground
        session.wakeLocalGoal(owner: id)
        updateCachedHostPinnedSHA256(for: id, model: session.selectedModelInfo)
        if let model = session.selectedModelInfo {
            applyModelToContainer(model)
            // Reopening a cached conversation after sign-out or key rotation
            // must not restore an obsolete scoped client or discard the error.
            if !model.isLocal, !model.isWebBackend, !session.processingState.blocksInput,
               session.activeCoreAgentTurnTask == nil {
                session.modelFallbackNotice = modelFallbackNotice
                session.executionClient = (container.llmClient as? ModelService)?.makeScopedClient()
                    ?? ModelService(provider: container.llmClient)
            }
        }

        func bind<T>(_ publisher: Published<T>.Publisher, to keyPath: ReferenceWritableKeyPath<ChatManager, T>) {
            publisher.sink { [weak self, weak session] value in
                guard let self, let session, self.selectedExecution === session else { return }
                self[keyPath: keyPath] = value
            }.store(in: &selectedExecutionSubscriptions)
        }
        func bindEq<T: Equatable>(_ publisher: Published<T>.Publisher, to keyPath: ReferenceWritableKeyPath<ChatManager, T>) {
            publisher.sink { [weak self, weak session] value in
                guard let self, let session, self.selectedExecution === session else { return }
                if self[keyPath: keyPath] != value { self[keyPath: keyPath] = value }
            }.store(in: &selectedExecutionSubscriptions)
        }

        bind(session.$unknownEffectRecovery, to: \.unknownEffectRecovery)
        bind(session.$unknownEffectRecoveryError, to: \.unknownEffectRecoveryError)
        bind(session.$unknownEffectRecoveryChecking, to: \.unknownEffectRecoveryChecking)
        bind(session.$unknownEffectPendingConversationID, to: \.unknownEffectPendingConversationID)
        bindEq(session.$processingState, to: \.processingState)
        bindEq(session.$permissionConfigurationOwner, to: \.permissionConfigurationOwner)
        bind(session.$remotePermissionConfigurations, to: \.remotePermissionConfigurations)
        bindEq(session.$currentResponse, to: \.currentResponse)
        bindEq(session.$thinking, to: \.thinking)
        bindEq(session.$showThinking, to: \.showThinking)
        bindEq(session.$thinkingFinished, to: \.thinkingFinished)
        bind(session.$hostToolEvents, to: \.hostToolEvents)
        bind(session.$sourceReferences, to: \.sourceReferences)
        bind(session.$committedAssistantProjection, to: \.committedAssistantProjection)
        bind(session.$committedAssistantJournalContent, to: \.committedAssistantJournalContent)
        bind(session.$committedAssistantJournalBatch, to: \.committedAssistantJournalBatch)
        bind(session.$committedJournalPresentation, to: \.committedJournalPresentation)
        bind(session.$agentTraceProjection, to: \.agentTraceProjection)
        bind(session.$latestResponseMeta, to: \.latestResponseMeta)
        bind(session.$submittingHostPermissionRequestID, to: \.submittingHostPermissionRequestID)
        bind(session.$hostPermissionSubmissionError, to: \.hostPermissionSubmissionError)
        bind(session.$pendingHostPermissionRequest, to: \.pendingHostPermissionRequest)
        bind(session.$pendingHostPermissionConversationId, to: \.pendingHostPermissionConversationId)
        bind(session.$agentCoreSnapshot, to: \.agentCoreSnapshot)
        bind(session.$agentTaskProjection, to: \.agentTaskProjection)
        bind(session.$localAgentPermissionRequest, to: \.localAgentPermissionRequest)
        bind(session.$localAgentScopedResourceRequest, to: \.localAgentScopedResourceRequest)
        bindEq(session.$currentTokenCount, to: \.currentTokenCount)
        bindEq(session.$modelFallbackNotice, to: \.modelFallbackNotice)
        bindEq(session.$retrievalInProgress, to: \.retrievalInProgress)
        bindEq(session.$modelRetry, to: \.modelRetry)
        bindEq(session.$remoteRunNeedsResume, to: \.remoteRunNeedsResume)
        bindEq(session.$remoteRunObservationError, to: \.remoteRunObservationError)
        bindEq(session.$remoteObservationUnresolved, to: \.remoteObservationUnresolved)
        bindEq(session.$remoteSubmissionPending, to: \.remoteSubmissionPending)
        bind(session.$pendingV2UserQuestions, to: \.pendingV2UserQuestions)
        bind(session.$v2UiSurfaces, to: \.v2UiSurfaces)
        bind(session.$v2CompactionSummary, to: \.v2CompactionSummary)
        bind(session.$v2SessionID, to: \.v2SessionID)

        if session.selectedModelInfo?.isWebBackend != true {
            session.refreshPermissionOwnerProjection(conversationID: id)
        } else {
            Task { [weak session] in await session?.hydrateV2UiSurfacesIfNeeded(conversationID: id) }
        }
    }

    public func cancelCurrentGeneration(retireSubmission: (() -> Void)? = nil) {
        if !isConversationExecution { selectedExecution?.cancelCurrentGeneration(retireSubmission: retireSubmission); return }
        queuedSuccessorReady = false; queuedSuccessorTask?.cancel()
        remoteUIWakeSuppressed = true; remoteUIWakeRequested = false
        if !messageInFlight { remoteUIWakeTask?.cancel() }
        guard processingState.blocksInput, !cancellationInFlight else { return }
        cancellationInFlight = true
        let hostConversationId = activeHostConversationId
        let webProvider = hostConversationId.flatMap { remoteSubmissionProviders[$0] } ?? (effectiveLLMClient as? ModelService)?.currentProvider() as? WebAgentProvider
        let remoteStore = container.conversationStore as? any ConversationRemoteTurnStore
        let pendingIntent = hostConversationId.flatMap { try? remoteStore?.remoteSubmissionIntent(conversationID: $0) }
        let cancellationIdentity = pendingIntent?.identity ?? observedRemoteRun?.submission_receipt?.identity
        var cancelledGeneration = activeGenerationId

        func retireObservation() {
            remoteRunObserver.cancel(); remoteResumeTask?.cancel(); remoteStreamGeneration = nil; activeHostConversationId = nil
            activeGenerationId &+= 1; cancelledGeneration = activeGenerationId
            if let owner = committedAssistantOwner {
                committedAssistantOwner = IOSCommittedAssistantOwner(conversationID: owner.conversationID, assistantMessageID: owner.assistantMessageID, generation: cancelledGeneration)
            }
            cancelHostPermissionInteraction(); cancelCoreAgentInteractions(); clearPendingV2UserQuestions()
            // Cancellation is a request, not a failed tool result. Preserve
            // the call until Core publishes its terminal journal record.
            bridgeScopedResourceContinuation?.resume(returning: nil); bridgeScopedResourceContinuation = nil
            localAgentPermissionRequest = nil; localAgentScopedResourceRequest = nil
            localAgentPermissionQueue.removeAll(); localAgentPermissionDecisions.removeAll()
            if retrievalInProgress { retrievalInProgress = false }
            thinkingFinished = true
            processingState = .streaming(progress: 0)
        }

        if activeCoreAgentTurnTask != nil || activeCoreAgentTurnPump != nil {
            activeCoreAgentTurnPump?.cancel(); activeCoreAgentTurnPump = nil
            activeCoreAgentTurnTask?.cancel(); activeCoreAgentTurnTask = nil
            retireObservation(); processingState = .idle; retireSubmission?(); cancellationInFlight = false
            return
        }
        if webProvider == nil {
            retireObservation(); processingState = .idle; retireSubmission?(); cancellationInFlight = false
            return
        }
        retireObservation()
        retireSubmission?()
        Task {
            defer { cancellationInFlight = false }
            var remoteCancelError: Error?
            if let webProvider, let hostConversationId, let cancellationIdentity, cancellationIdentity.conversation_id == hostConversationId {
                do {
                    if let pendingIntent, pendingIntent.phase != "admitted", let remoteStore {
                        _ = try await refreshRemoteSubmission(provider: webProvider, store: remoteStore, conversationID: hostConversationId, cancel: true, expectedIdentity: cancellationIdentity)
                    } else {
                        try await webProvider.cancelHostGeneration(identity: cancellationIdentity)
                    }
                } catch {
                    remoteCancelError = error
                    logger.log(.warn, "ChatManager", "Web Host cancellation request failed", metadata: ["error": error.localizedDescription])
                }
            }
            if activeGenerationId == cancelledGeneration {
                refreshCommittedAssistant()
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

    public convenience init(container: ServiceContainer, restorePersistedState: Bool = true) {
        self.init(container: container, restorePersistedState: restorePersistedState, isConversationExecution: false)
    }

    init(container: ServiceContainer, restorePersistedState: Bool, isConversationExecution: Bool) {
        self.container = container
        self.agentCoreHostExecutor = IOSAgentHostExecutor(applicationRuntime: container.applicationRuntime)
        self.isConversationExecution = isConversationExecution
        if isConversationExecution {
            self.executionClient = (container.llmClient as? ModelService)?.makeScopedClient() ?? ModelService(provider: container.llmClient)
        } else {
            NotificationCenter.default.publisher(for: UIApplication.didBecomeActiveNotification)
                .sink { [weak self] _ in
                    Task { @MainActor in
                        guard let self else { return }
                        self.cancelBackgroundGraceWindow(); self.remoteObservationForeground = true
                        for session in self.conversationExecutions.values { session.remoteObservationForeground = true }
                        if let owner = self.currentConversationId { self.selectedExecution?.wakeLocalGoal(owner: owner) }
                        await self.restoreRemoteJournalIfNeeded(); self.wakeRemoteUIQueue()
                    }
                }.store(in: &remoteLifecycleSubscriptions)
            NotificationCenter.default.publisher(for: UIApplication.willEnterForegroundNotification)
                .sink { [weak self] _ in Task { @MainActor in self?.cancelBackgroundGraceWindow() } }.store(in: &remoteLifecycleSubscriptions)
            NotificationCenter.default.publisher(for: UIApplication.didEnterBackgroundNotification)
                .sink { [weak self] _ in Task { @MainActor in self?.beginBackgroundGraceWindow() } }.store(in: &remoteLifecycleSubscriptions)
        }
        hostPermissionSession.onStateChange = { [weak self] state in
            self?.pendingHostPermissionRequest = state.request
            self?.pendingHostPermissionConversationId = state.conversationID
            self?.hostPermissionSubmissionError = state.submissionError
            self?.submittingHostPermissionRequestID = state.isSubmitting ? state.request?.id : nil
        }
        guard restorePersistedState else { return }
        self.selectedModelInfo = try? ModelSelectionManager.lastSelectedModel(using: container.applicationRuntime)
        self.activeConversationHostPinnedSHA256 = Self.hostPinnedSHA256(for: self.selectedModelInfo)

        var startupConversations: [Conversation] = []
        if let store = container.conversationStore {
            do {
                startupConversations = try store.getAllConversations()
                if let restored = Self.coldStartConversation(from: startupConversations, fallbackModel: selectedModelInfo, activeRun: { _ in nil }) {
                    applyRestoredStartupConversation(restored, message: "Restored startup conversation")
                }
            } catch {
                logger.log(.debug, "ChatManager", "No conversation restored", metadata: ["error": error.localizedDescription])
            }
        }

        if currentConversationId == nil, let selectedModelInfo { applyModelToContainer(selectedModelInfo) }
        let initialConversationId = self.currentConversationId
        let localCandidateIDs = startupConversations
            .filter { $0.appearsInOrdinaryHistory && $0.selectedModelInfo?.isWebBackend != true }
            .sorted { $0.lastActiveAt > $1.lastActiveAt }
            .map(\.id)

        Task { [weak self] in
            guard let self else { return }
            if !localCandidateIDs.isEmpty {
                let runtime = self.container.applicationRuntime
                let waitingID = await Task.detached(priority: .userInitiated) { () -> UUID? in
                    for conversationID in localCandidateIDs {
                        if let run = try? runtime.loadConversationProjectionWindowV1(id: conversationID.uuidString, beforeOrdinal: nil, limit: 1, contentByteLimit: 1_024).projection.activeRun,
                           run.state == .waitingForPermission, !run.runID.isEmpty {
                            return conversationID
                        }
                    }
                    return nil
                }.value
                if let waitingID, self.currentConversationId == initialConversationId, waitingID != self.currentConversationId,
                   let waitingConversation = startupConversations.first(where: { $0.id == waitingID }) {
                    self.applyRestoredStartupConversation(waitingConversation, message: "Refined startup conversation to active permission wait")
                }
            }
            await self.restoreActiveLocalRunIfNeeded()
        }
    }

    private func applyRestoredStartupConversation(_ conversation: Conversation, message: String) {
        currentConversationId = conversation.id
        currentExecutionBackend = conversation.executionBackend
        // Assigning the ID already installed the scoped execution and its provider.
        if selectedExecution == nil {
            selectedModelInfo = conversation.selectedModelInfo
            if let model = selectedModelInfo { applyModelToContainer(model) }
        }
        if let reason = conversation.modelUnavailableReason { modelFallbackNotice = reason }
        logger.log(.info, "ChatManager", message, metadata: ["conversationId": conversation.id.uuidString])
    }

    public func reset() {
        if !isConversationExecution { selectedExecution?.reset() }
        currentResponse = ""; processingState = .idle; currentTokenCount = 0
        if currentConversationId == nil { activeConversationHostPinnedSHA256 = Self.hostPinnedSHA256(for: selectedModelInfo) }
    }

    public func cancelAllActiveTurns() {
        if let currentId = currentConversationId { submissionUseCase.cancel(conversationID: currentId) }
        cancelCurrentGeneration()
        for conversationID in Array(conversationExecutions.keys) {
            submissionUseCase.cancel(conversationID: conversationID)
            editedResendJobs.removeValue(forKey: conversationID)?.cancel()
            if let execution = conversationExecutions.removeValue(forKey: conversationID) {
                execution.cancelCurrentGeneration()
                execution.retireForConversationDeletion()
            }
        }
        editedResendJobs.values.forEach { $0.cancel() }
        editedResendJobs.removeAll()
    }

    public func clearConversation(_ conversationId: UUID? = nil) async throws {
        guard let store = container.conversationStore else { currentConversationId = nil; return }
        guard let convId = conversationId ?? currentConversationId else { return }
        do {
            // Cancel and retire active execution BEFORE deleting SQLite rows so no in-flight turn
            // or pending interaction holds locks or writes orphaned journal events.
            submissionUseCase.cancel(conversationID: convId)
            editedResendJobs.removeValue(forKey: convId)?.cancel()
            conversationExecutions.removeValue(forKey: convId)?.retireForConversationDeletion()
            conversationExecutionAccessOrder.removeAll { $0 == convId }
            permissionPolicyObservationTasks.removeValue(forKey: convId)?.cancel()
            permissionConfigurationRevisions.removeValue(forKey: convId)
            permissionCommittedModes.removeValue(forKey: convId)
            runtimeSnapshotByConversation.removeValue(forKey: convId.uuidString.lowercased())
            inspectorDisplayCache[convId.uuidString] = nil
            hostPinnedSHA256Cache.removeValue(forKey: convId)
            try store.deleteConversation(conversationId: convId)
            if currentConversationId == convId { currentConversationId = nil }
            logger.log(.info, "ChatManager", "Cleared conversation", metadata: ["conversationId": convId.uuidString])
        } catch {
            logger.log(.error, "ChatManager", "Failed to clear conversation", metadata: ["error": error.localizedDescription])
            throw error
        }
    }

    public func getStateDescription() -> String {
        if retrievalInProgress { return L10n.chatRetrievalInProgress }
        switch processingState {
        case .idle: return L10n.chatStateIdle
        case .loadingLocalModel: return L10n.chatStateLoadingLocal
        case .processingWithLocal: return L10n.chatStateProcessingLocal
        case .processingWithCloud: return L10n.chatStateProcessingCloud
        case .streaming(let progress): return String(format: L10n.chatStateStreamingFormat, Int(progress * 100))
        case .error(let message): return String(format: L10n.chatStateErrorFormat, message)
        case .completed: return L10n.chatStateCompleted
        }
    }

    public func getStateIcon() -> String {
        if retrievalInProgress { return "magnifyingglass" }
        switch processingState {
        case .idle: return "checkmark.circle"
        case .loadingLocalModel, .processingWithLocal, .processingWithCloud, .streaming: return "hourglass"
        case .error: return "exclamationmark.circle.fill"
        case .completed: return "checkmark.circle.fill"
        }
    }

    public func getStateColor() -> Color {
        if retrievalInProgress { return Color.purple }
        switch processingState {
        case .idle: return .gray
        case .loadingLocalModel, .processingWithLocal, .processingWithCloud, .streaming: return .blue
        case .error: return .red
        case .completed: return .green
        }
    }

    func ensureLocalModelLoaded() async throws {
        let lastSelected = selectedModelInfo ?? ModelSelectionManager.getLastSelectedModel()
        logger.log(.debug, "ChatManager", "ensureLocalModelLoaded start", metadata: ["selected": lastSelected?.id ?? "(none)", "useLocalModel": String(container.useLocalModel)])
        var desiredLMModel: LMModel? = nil
        if let sel = lastSelected, sel.isLocal {
            if let mlxName = ModelDownloader.ModelType(rawValue: sel.id)?.mlxModelName {
                desiredLMModel = MLXService.availableModels.first { $0.name == mlxName }
            }
            if desiredLMModel == nil { desiredLMModel = MLXService.availableModels.first { $0.id == sel.id || $0.name == sel.id } }
        }
        guard let desiredLMModel else {
            throw NSError(domain: "Nola.LocalModel", code: 2, userInfo: [NSLocalizedDescriptionKey: NSLocalizedString("model.local.unavailable.error", value: "The selected local model is unavailable.", comment: "Selected local model cannot be resolved")])
        }
        guard MLXService.shared.isRunning(desiredLMModel) else {
            throw NSError(domain: "Nola.LocalModel", code: 1, userInfo: [NSLocalizedDescriptionKey: NSLocalizedString("model.local.not_started.error", value: "Start the selected local model in Model Center before chatting.", comment: "Local model is selected but its runtime is stopped")])
        }
        let params: ModelParameters
        if let selected = lastSelected {
            params = (try? generationParameters(for: selected, conversationID: currentConversationId)) ?? ModelParametersStore.shared.loadParameters(for: selected.id, isLocal: selected.isLocal)
        } else {
            params = ModelParametersStore.shared.loadParameters(for: "default", isLocal: true)
        }
        guard ModelParameterLimits.outputTokens.contains(params.maxOutputTokens) else {
            throw NolaError.llm(.invalidInput(reason: "Invalid model output token limit"))
        }
        showThinking = params.showThinking
        if isConversationExecution {
            executionClient = ModelService(provider: try LocalProvider(model: desiredLMModel, parameters: params))
            return
        }
        if let modelService = effectiveLLMClient as? ModelService {
            if !container.useLocalModel {
                container.useLocalModel = true
                container.reconfigureIfPossible(selectedModel: getCurrentModel())
            }
            try ((container.llmClient as? ModelService) ?? modelService).useLocalProvider(model: desiredLMModel, parameters: params)
        } else {
            container.llmClient = ModelService(provider: try LocalProvider(model: desiredLMModel, parameters: params))
        }
        logger.log(.info, "ChatManager", "Local model initialized", metadata: ["appliedModel": desiredLMModel.id])
    }
}

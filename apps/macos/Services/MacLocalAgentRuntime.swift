// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Defines the Mac local-agent process boundary and maps its event stream into native chat events.

import Foundation
import Darwin
import Observation

/// Signals read-only Plan Mode to Rust Core (`nola-engine::EffectivePolicy` +
/// `kv["plan_mode:{session_id}"]`), which is the authoritative enforcer of
/// Plan Mode tool restrictions without client-side deny-lists or prompt injection.
nonisolated enum MacPlanModePolicy {
    static let contextComponentKind = "plan_mode"
    static let contextComponentID = "nola-mac-plan-mode"

    static var coreContextComponent: MacCoreContextComponent {
        MacCoreContextComponent(
            kind: contextComponentKind,
            id: contextComponentID,
            content: "",
            source: .init(platform: "macos", title: String(localized: "Plan mode"))
        )
    }
}

/// What one run needs from this app. Core knows the chat itself: its permissions, folder rules, Skills and MCP servers.
nonisolated struct MacLocalAgentRunRequest: Sendable {
    let conversationID: String
    var goalControl: AppleGoalControl?
    var goalWakeID: String?
    var isGoalRequest: Bool { goalControl != nil || goalWakeID != nil }
    let submissionID: String
    let queuedUserCommandID: String?
    let userMessageID: String
    let assistantMessageID: String
    let prompt: String
    let contextComponents: [MacCoreContextComponent]
    let sourceTools: MacDeviceDataSources?
    let projectURL: URL
    let attachments: [MacPreparedAttachment]
    let modelID: String?
    /// Canonical profile identity, never the upstream model name.
    let modelProfileID: String?
    let siwcProfile: MacSiwcProfileSelection?
    let localModelEndpoint: MacMLXOpenAIService.Endpoint?
    let endpoint: String?
    let apiKey: String?
    let contextWindowTokens: Int?
    let modelTestMode: Bool
    let reasoningConfiguration: MacReasoningConfiguration?
    let reasoningPreference: String
    let reasoningTier: String?
    let modelParameters: ModelParameters?
    let modelExecutionCapabilities: MacModelExecutionCapabilities?
    let wireProtocol: MacModelWireProtocol?
    let executionBackend: String
    /// Nil leaves the decision to the setting that Core keeps.
    let memoryEnabled: Bool?
    /// Only for a run outside a saved chat. Otherwise the chat has its own mode in Core.
    let permissionMode: ApplePermissionMode?
    let isPlanMode: Bool
    let appEnvironment: MacAppEnvironment
    let applicationPort: MacApplicationPort
    var submissionTicket: MacRunSubmissionTicket?
    var submissionAccepted: (@MainActor @Sendable () async -> Void)?
    var automationLease: MacAutomationExecutionLease?

    init(
        conversationID: String, submissionID: String = UUID().uuidString, queuedUserCommandID: String? = nil,
        userMessageID: String = UUID().uuidString, assistantMessageID: String? = nil,
        prompt: String, contextComponents: [MacCoreContextComponent] = [], sourceTools: MacDeviceDataSources? = nil, projectURL: URL, attachments: [MacPreparedAttachment] = [],
        modelID: String? = nil, modelProfileID: String? = nil, siwcProfile: MacSiwcProfileSelection? = nil,
        localModelEndpoint: MacMLXOpenAIService.Endpoint? = nil, endpoint: String? = nil, apiKey: String? = nil,
        contextWindowTokens: Int? = nil, modelTestMode: Bool = false, reasoningConfiguration: MacReasoningConfiguration? = nil,
        reasoningPreference: String = "automatic", reasoningTier: String? = nil, modelParameters: ModelParameters? = nil,
        modelExecutionCapabilities: MacModelExecutionCapabilities? = nil, wireProtocol: MacModelWireProtocol? = nil,
        executionBackend: String = "nola", memoryEnabled: Bool? = nil, permissionMode: ApplePermissionMode? = nil,
        isPlanMode: Bool = false, appEnvironment: MacAppEnvironment = .shared, applicationPort: MacApplicationPort = .shared,
        submissionTicket: MacRunSubmissionTicket? = nil, submissionAccepted: (@MainActor @Sendable () async -> Void)? = nil
    ) {
        self.conversationID = conversationID; self.submissionID = submissionID
        self.queuedUserCommandID = queuedUserCommandID; self.userMessageID = userMessageID
        self.assistantMessageID = assistantMessageID ?? "\(submissionID):assistant"
        self.prompt = prompt; self.contextComponents = contextComponents; self.sourceTools = sourceTools
        self.projectURL = projectURL; self.attachments = attachments
        self.modelID = modelID; self.modelProfileID = modelProfileID; self.siwcProfile = siwcProfile
        self.localModelEndpoint = localModelEndpoint; self.endpoint = endpoint; self.apiKey = apiKey
        self.contextWindowTokens = contextWindowTokens; self.modelTestMode = modelTestMode
        self.reasoningConfiguration = reasoningConfiguration; self.reasoningPreference = reasoningPreference
        self.reasoningTier = reasoningTier; self.modelParameters = modelParameters
        self.modelExecutionCapabilities = modelExecutionCapabilities; self.wireProtocol = wireProtocol
        self.executionBackend = executionBackend; self.memoryEnabled = memoryEnabled
        self.permissionMode = permissionMode; self.isPlanMode = isPlanMode
        self.appEnvironment = appEnvironment; self.applicationPort = applicationPort
        self.submissionTicket = submissionTicket; self.submissionAccepted = submissionAccepted
    }
}

nonisolated enum MacLocalAgentContractError: LocalizedError, Equatable, Sendable {
    case visibleAssistantIdentityMismatch(canonicalID: String, expected: String, actual: String)

    var errorDescription: String? {
        switch self {
        case let .visibleAssistantIdentityMismatch(canonicalID, expected, actual):
            return "UI identity contract violation for \(canonicalID): expected \(expected), received \(actual)."
        }
    }
}

nonisolated enum MacAgentHostTransportDisposition: Equatable {
    case accepted
    case duplicate
}

/// Enforces Host journal identity before an event reaches presentation code.
/// UI reducers must never be responsible for repairing duplicate, reordered,
/// or cross-Run transport frames.
nonisolated struct MacAgentHostTransportGate {
    private let expectedTransportRunKey: String
    private let assistantMessageID: String
    private var acceptedTransportRunKey: String?
    private var lastSequenceByTraceID: [String: UInt64] = [:]
    private var eventIDs: Set<String> = []

    init(runID: String, assistantMessageID: String) {
        self.expectedTransportRunKey = Self.normalizedRunKey(runID)
        self.assistantMessageID = assistantMessageID
    }

    private static func normalizedRunKey(_ runID: String) -> String {
        let normalized = runID.lowercased()
        return normalized.hasPrefix("run_")
            ? String(normalized.dropFirst(4))
            : normalized
    }

    mutating func accept(_ event: MacLocalAgentEvent) throws -> MacAgentHostTransportDisposition {
        guard let trace = event.trace else { return .accepted }
        guard trace.schemaVersion == 1 else {
            throw MacLocalAgentRuntimeError.protocolViolation(
                "Unsupported Agent Host trace schema \(trace.schemaVersion)."
            )
        }
        let transportRunKey = Self.normalizedRunKey(trace.runID)
        guard !transportRunKey.isEmpty else {
            throw MacLocalAgentRuntimeError.protocolViolation(
                "Agent Host event \(trace.eventID) has an empty Run identity."
            )
        }
        guard transportRunKey == expectedTransportRunKey else {
            throw MacLocalAgentRuntimeError.protocolViolation(
                "Agent Host event \(trace.eventID) belongs to Run \(trace.runID), expected \(expectedTransportRunKey)."
            )
        }
        if let acceptedTransportRunKey, transportRunKey != acceptedTransportRunKey {
            throw MacLocalAgentRuntimeError.protocolViolation(
                "Agent Host changed Run identity inside one transport stream."
            )
        }
        if let messageID = trace.messageID, messageID != assistantMessageID {
            throw MacLocalAgentRuntimeError.protocolViolation(
                "Agent Host event \(trace.eventID) belongs to message \(messageID), expected \(assistantMessageID)."
            )
        }
        if eventIDs.contains(trace.eventID) { return .duplicate }
        let lastSequence = lastSequenceByTraceID[trace.traceID] ?? 0
        guard trace.sequence > lastSequence else {
            throw MacLocalAgentRuntimeError.protocolViolation(
                "Agent Host event sequence moved backward from \(lastSequence) to \(trace.sequence)."
            )
        }
        acceptedTransportRunKey = transportRunKey
        lastSequenceByTraceID[trace.traceID] = trace.sequence
        eventIDs.insert(trace.eventID)
        return .accepted
    }
}

nonisolated struct MacRemoteUserInputOption: Hashable, Sendable {
    let id: String
    let label: String
    let detail: String
}

nonisolated struct MacRemoteUserInputQuestion: Identifiable, Hashable, Sendable {
    let id: String
    let prompt: String
    let options: [MacRemoteUserInputOption]
    let allowsFreeform: Bool
    let required: Bool
    let maxTextCharacters: Int
}

nonisolated struct MacUserInputAnswer: Hashable, Sendable {
    let questionID: String
    let optionID: String?
    let text: String?
    var object: [String: Any] {
        let value: [String: Any] = if let optionID {
            ["type": "option", "option_id": optionID]
        } else {
            ["type": "text", "text": text ?? ""]
        }
        return ["question_id": questionID, "value": value]
    }
}

nonisolated struct MacUserInputWaitReceipt: Sendable {
    let disposition: String
    let resumePolicy: String?
    let wait: MacRemoteUserInputRequest
}

nonisolated struct MacUserInputSubmissionIntent: Sendable {
    let commandID: String
    let request: MacRemoteUserInputRequest
    let answers: [MacUserInputAnswer]
    let decline: Bool

    func matches(request: MacRemoteUserInputRequest, answers: [MacUserInputAnswer], decline: Bool) -> Bool {
        self.request == request && self.answers == answers && self.decline == decline
    }
}

nonisolated struct MacRemoteUserInputRequest: Identifiable, Hashable, Sendable {
    static func live(_ id: String, conversation: String, run: String?, prompt: String, options: [String]) -> Self {
        let question = MacRemoteUserInputQuestion(
            id: id, prompt: prompt,
            options: options.enumerated().map { MacRemoteUserInputOption(id: "opt-\($0)", label: $1, detail: "") },
            allowsFreeform: true, required: true, maxTextCharacters: 4096
        )
        return Self(id: id, conversationID: conversation, runID: run ?? conversation,
                    sessionID: conversation, revision: 1, schemaDigest: "", state: "open", questions: [question])
    }

    let id: String
    let conversationID: String
    let runID: String
    let sessionID: String
    let revision: UInt64
    let schemaDigest: String
    let state: String
    let questions: [MacRemoteUserInputQuestion]
    var header: String { String(localized: "Answer questions") }
    var question: String { questions.map(\.prompt).joined(separator: "\n") }
    var isOpen: Bool { state == "open" }

    init(
        id: String,
        conversationID: String,
        runID: String,
        sessionID: String,
        revision: UInt64,
        schemaDigest: String,
        state: String,
        questions: [MacRemoteUserInputQuestion]
    ) {
        self.id = id
        self.conversationID = conversationID
        self.runID = runID
        self.sessionID = sessionID
        self.revision = revision
        self.schemaDigest = schemaDigest
        self.state = state
        self.questions = questions
    }

    init?(object: [String: Any]) {
        guard let conversationID = object["conversation_id"] as? String, !conversationID.isEmpty,
              let runID = object["run_id"] as? String, !runID.isEmpty,
              let wait = object["wait"] as? [String: Any],
              let id = wait["wait_id"] as? String, !id.isEmpty,
              let sessionID = wait["core_session_id"] as? String, !sessionID.isEmpty,
              let revision = wait["revision"] as? NSNumber, revision.uint64Value > 0,
              let digest = wait["response_schema_digest"] as? String, digest.count == 64,
              let stateObject = wait["state"] as? [String: Any],
              let state = stateObject["type"] as? String, ["open", "resolved", "withdrawn"].contains(state),
              let questionSet = wait["question_set"] as? [String: Any],
              let rawQuestions = questionSet["questions"] as? [[String: Any]], !rawQuestions.isEmpty else { return nil }
        var questions: [MacRemoteUserInputQuestion] = []
        for raw in rawQuestions {
            guard let questionID = raw["id"] as? String, !questionID.isEmpty,
                  let prompt = raw["prompt"] as? String, !prompt.isEmpty,
                  let rawOptions = raw["options"] as? [[String: Any]],
                  let allowsFreeform = raw["allow_freeform"] as? Bool,
                  let required = raw["required"] as? Bool,
                  let maxCharacters = raw["max_text_chars"] as? Int, maxCharacters > 0 else { return nil }
            let options = rawOptions.compactMap { option -> MacRemoteUserInputOption? in
                guard let optionID = option["id"] as? String, !optionID.isEmpty,
                      let label = option["label"] as? String, !label.isEmpty else { return nil }
                return MacRemoteUserInputOption(id: optionID, label: label, detail: option["description"] as? String ?? "")
            }
            guard options.count == rawOptions.count, Set(options.map(\.id)).count == options.count else { return nil }
            questions.append(.init(id: questionID, prompt: prompt, options: options,
                                   allowsFreeform: allowsFreeform, required: required, maxTextCharacters: maxCharacters))
        }
        guard Set(questions.map(\.id)).count == questions.count else { return nil }
        self.id = id
        self.conversationID = conversationID
        self.runID = runID
        self.sessionID = sessionID
        self.revision = revision.uint64Value
        self.schemaDigest = digest
        self.state = state
        self.questions = questions
    }
}

nonisolated enum MacV2StreamEvent: Sendable, Equatable {
    case sessionStarted(sessionID: String, model: String)
    case streamReset
    case modelRetry(message: String)
    case textDelta(String)
    case reasoningDelta(String)
    case toolStarted(callID: String, name: String, arguments: String?)
    case toolFinished(callID: String, name: String, isError: Bool, summary: String, cancelled: Bool)
    case compacted(summary: String)
    case uiSurface(snapshotJSON: String)
    case expertReply(expertName: String, content: String)
    case permissionRequested(requestID: String, tool: String, reason: String, argumentsJSON: String)
    case userQuestion(requestID: String, question: String, options: [String])
    case permissionResolved(requestID: String)
    case userQuestionResolved(requestID: String)
    case turnCompleted(sessionID: String, finalText: String, cancelled: Bool = false, incomplete: Bool = false)
    case turnFailed(message: String)
    case turnCancelled(reason: String?)
}

nonisolated struct MacLocalAgentEvent: Sendable {
    enum Kind: Sendable, Equatable {
        case toolStarted
        case toolFinished
        case planUpdated
        case permissionRequested
        case userInputRequested
        case status
        case finished
        case failed
        case cancelled
    }

    let kind: Kind
    let text: String
    let title: String?
    let detail: String?
    let isError: Bool
    let terminalReason: String?
    let eventID: String
    let toolCallID: String?
    let permissionRequest: MacRemotePermissionRequest?
    let userInputRequest: MacRemoteUserInputRequest?
    let coreTurnTerminal: MacCoreTurnTerminalEnvelope?
    let assistantJournalCursor: MacAssistantJournalCursor?
    let assistantRunTerminalSealDigest: String?
    let contextUsedTokens: Int?
    let contextWindowTokens: Int?
    let contextPromptLimit: Int?
    private(set) var artifactURLs: [URL]
    let trace: MacAgentTraceEnvelope?
    let v2Event: MacV2StreamEvent?
    private(set) var canonicalRunID: String? = nil
    private(set) var remoteSubmissionIntent: MacRemoteSubmissionIntent? = nil

    init(
        kind: Kind, text: String = "", title: String? = nil, detail: String? = nil, isError: Bool = false,
        terminalReason: String? = nil, eventID: String = UUID().uuidString, toolCallID: String? = nil,
        permissionRequest: MacRemotePermissionRequest? = nil, userInputRequest: MacRemoteUserInputRequest? = nil,
        coreTurnTerminal: MacCoreTurnTerminalEnvelope? = nil,
        assistantJournalCursor: MacAssistantJournalCursor? = nil, assistantRunTerminalSealDigest: String? = nil,
        contextUsedTokens: Int? = nil, contextWindowTokens: Int? = nil, contextPromptLimit: Int? = nil,
        artifactURLs: [URL] = [], trace: MacAgentTraceEnvelope? = nil, v2Event: MacV2StreamEvent? = nil
    ) {
        self.kind = kind; self.text = text; self.title = title; self.detail = detail; self.isError = isError
        self.terminalReason = terminalReason; self.eventID = eventID; self.toolCallID = toolCallID
        self.permissionRequest = permissionRequest; self.userInputRequest = userInputRequest
        self.coreTurnTerminal = coreTurnTerminal; self.assistantJournalCursor = assistantJournalCursor
        self.assistantRunTerminalSealDigest = assistantRunTerminalSealDigest; self.contextUsedTokens = contextUsedTokens
        self.contextWindowTokens = contextWindowTokens; self.contextPromptLimit = contextPromptLimit
        self.artifactURLs = artifactURLs; self.trace = trace; self.v2Event = v2Event
    }

    /// The run itself is over. Its process may still have something to clean up.
    var isTerminal: Bool { kind == .finished || kind == .failed || kind == .cancelled }

    func bindingCanonicalRun(_ runID: String?) -> Self {
        var event = self
        event.canonicalRunID = runID
        return event
    }

    func bindingSubmissionIntent(_ intent: MacRemoteSubmissionIntent?) -> Self {
        var event = self
        event.remoteSubmissionIntent = intent
        return event
    }

    func addingArtifactURLs(_ urls: [URL]) -> MacLocalAgentEvent {
        var event = self
        event.artifactURLs = Array(NSOrderedSet(array: artifactURLs + urls)).compactMap { $0 as? URL }
        return event
    }
}

nonisolated struct MacActivePermissionPolicy: Codable, Sendable, Equatable {
    let runID: String
    let configurationRevision: Int64
    let profile: ApplePermissionMode

    enum CodingKeys: String, CodingKey {
        case runID = "run_id"
        case configurationRevision = "configuration_revision"
        case profile
    }
}

nonisolated private struct MacComputerBridgeRequest {
    let id: String
    let sessionID: String
    let conversationID: String?
    let runID: String?
    let toolName: String
    let arguments: [String: Any]
}

nonisolated enum MacAgentArtifactPayload {
    static func decode(_ object: [String: Any]) -> [URL] {
        guard (object["sensitive"] as? Bool) != true else { return [] }
        let meta = object["meta"] as? [String: Any] ?? [:]
        var paths: [String] = []
        for key in ["screenshot_path", "download_path", "artifact_path", "output_path"] {
            if let path = meta[key] as? String {
                paths.append(path)
            }
        }
        if let download = meta["download"] as? [String: Any],
           let path = download["path"] as? String {
            paths.append(path)
        }
        for key in ["artifact_paths", "output_paths", "generated_files"] {
            if let values = meta[key] as? [String] {
                paths.append(contentsOf: values)
            }
        }

        func collectArtifacts(_ value: Any?) {
            if let path = value as? String {
                paths.append(path)
                return
            }
            if let values = value as? [Any] {
                values.forEach(collectArtifacts)
                return
            }
            guard let artifact = value as? [String: Any] else { return }
            for key in ["path", "uri", "url", "artifact_path", "output_path"] {
                if let path = artifact[key] as? String {
                    paths.append(path)
                }
            }
        }

        // Agent Host protocol events wrap canonical tool output inside the
        // trace envelope.
        if let trace = object["trace"] as? [String: Any],
           let payload = trace["payload"] as? [String: Any] {
            collectArtifacts(payload["artifacts"])
            if let result = payload["result"] as? [String: Any] {
                collectArtifacts(result["artifacts"])
            }
        }

        var seen: Set<String> = []
        return paths.compactMap { rawPath in
            let raw = rawPath.trimmingCharacters(in: .whitespacesAndNewlines)
            let path = raw.hasPrefix("file://")
                ? (URL(string: raw)?.path ?? raw)
                : raw
            guard path.hasPrefix("/"),
                  !path.contains("\0"),
                  !path.contains("/../") else {
                return nil
            }
            let url = URL(fileURLWithPath: path).standardizedFileURL
            guard seen.insert(url.path).inserted else { return nil }
            return url
        }
    }
}

nonisolated struct MacHostSubmissionDecision: Decodable, Equatable, Sendable {
    enum Kind: String, Decodable, Sendable { case admitted = "submission_admitted", rejected = "submission_rejected" }
    let type: Kind
    let conversation_id: String
    let run_id: String
    let assistant_message_id: String
    let code: String?
    let message: String?

    static func decode(_ line: String, conversationID: String, runID: String,
                       assistantMessageID: String) throws -> Self? {
        let data = Data(line.utf8)
        guard line.contains("submission_"),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let kind = object["type"] as? String,
              Kind(rawValue: kind) != nil else { return nil }
        let decision = try JSONDecoder().decode(Self.self, from: data)
        guard decision.conversation_id == conversationID, decision.run_id == runID,
              decision.assistant_message_id == assistantMessageID else {
            throw MacLocalAgentRuntimeError.protocolViolation("Host submission decision has a different owner.")
        }
        if decision.type == .rejected {
            guard let code = decision.code, !code.isEmpty,
                  let message = decision.message, !message.isEmpty else {
                throw MacLocalAgentRuntimeError.protocolViolation("Host submission rejection is missing its reason.")
            }
        }
        return decision
    }
}

nonisolated enum MacLocalAgentRuntimeError: LocalizedError {
    case executableUnavailable, alreadyRunning
    case launchFailed(String), processFailed(Int32, String), protocolViolation(String), submissionRejected(code: String, message: String)

    var errorDescription: String? {
        switch self {
        case .executableUnavailable:
            return String(localized: "The local agent runtime is part of Nola for Mac. Rebuild the Mac target or configure NOLA_AGENT_HOST_PATH.")
        case .alreadyRunning:
            return String(localized: "This conversation already has an active local run.")
        case .launchFailed(let detail):
            return String(format: String(localized: "The local agent could not start: %@"), detail)
        case .processFailed(let code, let detail):
            let trimmed = detail.trimmingCharacters(in: .whitespacesAndNewlines)
            let header = String(format: String(localized: "The local agent exited with status %d."), code)
            return trimmed.isEmpty ? header : header + "\n" + String(trimmed.prefix(4_000))
        case .protocolViolation(let detail):
            return String(localized: "The Agent Host returned an invalid event stream.") + "\n" + detail
        case .submissionRejected(_, let message):
            return message
        }
    }
}

nonisolated enum MacAgentHostExecutableLocator {
    static func resolve(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        bundle: Bundle = .main,
        fileManager: FileManager = .default
    ) -> URL? {
        let configured = environment["NOLA_AGENT_HOST_PATH"]?.trimmingCharacters(in: .whitespacesAndNewlines)
        let candidates: [URL?] = [
            configured.flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) },
            bundle.url(forAuxiliaryExecutable: "nola-runtime"),
            bundle.bundleURL.appendingPathComponent("Contents/MacOS/nola-runtime", isDirectory: false),
        ]
        return candidates.compactMap { $0 }.first { fileManager.isExecutableFile(atPath: $0.path) }
    }
}

@MainActor
@Observable
final class MacExecutionBackendCatalogStore {
    static let shared = MacExecutionBackendCatalogStore()

    static let storageKey = "nola.mac.external_backends.catalog.v2"
    private static let updatedAtStorageKey = "nola.mac.external_backends.catalog.updated_at.v1"
    private static let usageUpdatedAtStorageKey = "nola.mac.external_backends.catalog.usage_updated_at.v1"
    private static let catalogTTL: TimeInterval = 600
    private static let usageTTL: TimeInterval = 180
    static let defaultNolaBackend = MacRemoteExecutionBackend(
        id: "nola",
        displayName: "Nola",
        availability: "available",
        version: nil,
        diagnostic: nil
    )

    var backends: [MacRemoteExecutionBackend]
    var isLoading = false
    var lastUpdatedAt: Date?
    var lastError: String?

    var hasExternalBackends: Bool {
        backends.contains(where: { $0.id != "nola" })
    }

    @ObservationIgnored private var lastUsageUpdatedAt: Date?
    @ObservationIgnored private var inFlightTask: Task<[MacRemoteExecutionBackend], Error>?
    @ObservationIgnored private var inFlightIncludesUsage = false
    @ObservationIgnored private var inFlightForceRefresh = false
    @ObservationIgnored private var inFlightGeneration: UInt64 = 0

    init() {
        let defaults = UserDefaults.standard
        if let data = defaults.data(forKey: Self.storageKey),
           let decoded = try? JSONDecoder().decode([MacRemoteExecutionBackend].self, from: data),
           !decoded.isEmpty {
            self.backends = decoded
            let updatedTS = defaults.double(forKey: Self.updatedAtStorageKey)
            if updatedTS > 0 {
                self.lastUpdatedAt = Date(timeIntervalSince1970: updatedTS)
            }
            let usageTS = defaults.double(forKey: Self.usageUpdatedAtStorageKey)
            if usageTS > 0 {
                self.lastUsageUpdatedAt = Date(timeIntervalSince1970: usageTS)
            }
        } else {
            self.backends = [Self.defaultNolaBackend]
        }
    }

    @discardableResult
    func refresh(forceRefresh: Bool = false, withUsage: Bool = false) async -> [MacRemoteExecutionBackend] {
        let now = Date()
        if !forceRefresh, hasExternalBackends {
            let catalogFresh = lastUpdatedAt.map { now.timeIntervalSince($0) < Self.catalogTTL } ?? false
            let usageFresh = lastUsageUpdatedAt.map { now.timeIntervalSince($0) < Self.usageTTL } ?? false
            if catalogFresh && (!withUsage || usageFresh) {
                return backends
            }
        }

        if let existing = inFlightTask {
            let satisfiesUsage = !withUsage || inFlightIncludesUsage
            let satisfiesForce = !forceRefresh || inFlightForceRefresh
            if satisfiesUsage && satisfiesForce {
                return (try? await existing.value) ?? backends
            }
            existing.cancel()
            inFlightTask = nil
        }

        inFlightGeneration &+= 1
        let generation = inFlightGeneration
        inFlightIncludesUsage = withUsage
        inFlightForceRefresh = forceRefresh
        isLoading = true
        lastError = nil

        let task = Task.detached(priority: .utility) {
            try await MacLocalExecutionBackendCatalog.fetchUncached(
                forceRefresh: forceRefresh,
                withUsage: withUsage
            )
        }
        inFlightTask = task

        do {
            let fetched = try await task.value
            guard generation == inFlightGeneration else { return backends }
            inFlightTask = nil
            isLoading = false
            if !fetched.isEmpty {
                let merged: [MacRemoteExecutionBackend]
                if withUsage {
                    merged = fetched
                } else {
                    let existingUsageByID = Dictionary(
                        backends.compactMap { backend in
                            backend.usageQuota.map { (backend.id, $0) }
                        },
                        uniquingKeysWith: { _, latest in latest }
                    )
                    merged = fetched.map { backend in
                        if backend.usageQuota == nil, let preserved = existingUsageByID[backend.id] {
                            return backend.withUsageQuota(preserved)
                        }
                        return backend
                    }
                }
                backends = merged
                let refreshedAt = Date()
                lastUpdatedAt = refreshedAt
                if withUsage {
                    lastUsageUpdatedAt = refreshedAt
                }
                persistCatalog(merged, updatedAt: refreshedAt, updatedUsage: withUsage)
            }
            lastError = nil
            return backends
        } catch is CancellationError {
            if generation == inFlightGeneration {
                inFlightTask = nil
                isLoading = false
            }
            return backends
        } catch {
            if generation == inFlightGeneration {
                inFlightTask = nil
                isLoading = false
                lastError = error.localizedDescription
            }
            return backends
        }
    }

    private func persistCatalog(
        _ catalog: [MacRemoteExecutionBackend],
        updatedAt: Date,
        updatedUsage: Bool
    ) {
        guard !catalog.isEmpty,
              let data = try? JSONEncoder().encode(catalog) else { return }
        let defaults = UserDefaults.standard
        defaults.set(data, forKey: Self.storageKey)
        defaults.set(updatedAt.timeIntervalSince1970, forKey: Self.updatedAtStorageKey)
        if updatedUsage {
            defaults.set(updatedAt.timeIntervalSince1970, forKey: Self.usageUpdatedAtStorageKey)
        }
    }
}

nonisolated enum MacLocalExecutionBackendCatalog {
    static func fetch(
        forceRefresh: Bool = false,
        withUsage: Bool = false
    ) async throws -> [MacRemoteExecutionBackend] {
        try Task.checkCancellation()
        return await MacExecutionBackendCatalogStore.shared.refresh(
            forceRefresh: forceRefresh,
            withUsage: withUsage
        )
    }

    fileprivate static func fetchUncached(
        forceRefresh: Bool = false,
        withUsage: Bool = true
    ) async throws -> [MacRemoteExecutionBackend] {
        try Task.checkCancellation()
        if let coreBackends = fetchViaApplicationPort(forceRefresh: forceRefresh, withUsage: withUsage), !coreBackends.isEmpty {
            return coreBackends
        }
        try Task.checkCancellation()
        guard let executableURL = MacAgentHostExecutableLocator.resolve() else {
            throw MacLocalAgentRuntimeError.executableUnavailable
        }
        let appEnvironment = MacAppEnvironment.shared
        let projectURL = appEnvironment.scratchWorkspaceURL
        var environment = appEnvironment.processEnvironment(projectURL: projectURL)
        for (key, value) in appEnvironment.launchAgentEnvironment(projectURL: projectURL) { environment[key] = value }
        do {
            let data = try await MacAgentHostRuntime.executeCapture(
                executableURL: executableURL, currentDirectoryURL: projectURL,
                arguments: withUsage ? ["--list-execution-backends", "--with-usage"] : ["--list-execution-backends"],
                environment: environment
            )
            return try AppleJSONCodec.decoder.decode([MacRemoteExecutionBackend].self, from: data)
        } catch MacLocalAgentRuntimeError.processFailed(_, let detail) {
            throw MacLocalAgentRuntimeError.launchFailed(String(detail.prefix(1_000)))
        }
    }

    private static func fetchViaApplicationPort(
        forceRefresh: Bool,
        withUsage: Bool
    ) -> [MacRemoteExecutionBackend]? {
        struct ListResponse: Decodable {
            let backends: [MacRemoteExecutionBackend]
            private enum CodingKeys: String, CodingKey { case backends }
            init(from decoder: Decoder) throws {
                let container = try decoder.container(keyedBy: CodingKeys.self)
                self.backends = try container.decodeIfPresent([MacRemoteExecutionBackend].self, forKey: .backends) ?? []
            }
        }
        let commandPayload: [String: Any] = [
            "type": "execution_backends_list",
            "with_usage": withUsage,
            "refresh": forceRefresh,
        ]
        if let commandData = try? JSONSerialization.data(withJSONObject: commandPayload),
           let responseData = try? MacApplicationPort.shared.executeRawCommand(commandData) {
            let decoder = JSONDecoder()
            if let wrapped = try? decoder.decode(ListResponse.self, from: responseData), !wrapped.backends.isEmpty {
                return wrapped.backends
            }
            if let direct = try? decoder.decode([MacRemoteExecutionBackend].self, from: responseData), !direct.isEmpty {
                return direct
            }
        }
        return try? MacApplicationPort.shared.executionBackendsList(withUsage: withUsage)
    }
}

protocol MacLocalAgentRuntime: Actor {
    func run(_ request: MacLocalAgentRunRequest) -> AsyncThrowingStream<MacLocalAgentEvent, Error>
    func cancel(conversationID: String)
    func sendGuidance(conversationID: String, runID: String, input: String) async throws -> CoreSlashCommandResult
    func sendGoalControl(conversationID: String, control: AppleGoalControl) async throws -> Bool
    func resolvePermission(conversationID: String, request: MacRemotePermissionRequest, allow: Bool, scope: MacPermissionGrantScope) async throws
    func respondUserInput(conversationID: String, requestID: String, answer: String?) async throws
    func deleteSession(id: String) async throws
}

/// Starts Core for a run, passes its events on, and writes the person's decisions back to it.
actor MacAgentHostRuntime: MacLocalAgentRuntime {
    static let shared = MacAgentHostRuntime()
    private let credentialStore: MacAppleChatConfigurationStore

    init(credentialStore: MacAppleChatConfigurationStore = .shared) {
        self.credentialStore = credentialStore
    }

    /// Everything that belongs to one process. It ends with the process.
    private nonisolated final class ActiveRun {
        let runID: String
        let assistantMessageID: String
        let port: MacApplicationPort
        let session: MacLocalAgentProcessSession
        var input: FileHandle?
        // A turn may wait for more than one answer, so each request keeps its own place.
        var pendingPermissions: [String: MacRemotePermissionRequest] = [:]
        var cancellationRequested = false
        var cancellationEscalation: Task<Void, Never>?
        var process: Process { session.process }

        init(_ request: MacLocalAgentRunRequest, session: MacLocalAgentProcessSession) {
            runID = request.submissionID
            assistantMessageID = request.assistantMessageID
            port = request.applicationPort
            self.session = session
            input = session.input
        }
    }

    private struct GoalControlWaiter {
        let owner: String
        let operation: String
        let continuation: AsyncThrowingStream<Void, Error>.Continuation
    }
    private struct GuidanceWaiter {
        let owner: String
        let runID: String
        let continuation: AsyncThrowingStream<CoreSlashCommandResult, Error>.Continuation
    }
    private struct GuidanceReceipt: Decodable {
        let type: String
        let request_id: String
        let conversation_id: String
        let run_id: String
        let result: CoreSlashCommandResult
    }

    private var runs: [String: ActiveRun] = [:]
    private var startingConversations: Set<String> = []
    private var cancelledWhileStarting: Set<String> = []
    private var goalControlWaiters: [String: GoalControlWaiter] = [:]
    private var guidanceWaiters: [String: GuidanceWaiter] = [:]
    private static let controlWriteQueue = DispatchQueue(label: "ai.nola.macos.agent-control-writer", qos: .userInitiated)

    func run(_ request: MacLocalAgentRunRequest) -> AsyncThrowingStream<MacLocalAgentEvent, Error> {
        AsyncThrowingStream { continuation in
            let task = Task {
                do { try await self.start(request, continuation: continuation) }
                catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }

    private func liveRun(_ conversationID: String) -> ActiveRun? {
        guard let run = runs[conversationID], run.process.isRunning else { return nil }
        return run
    }

    private static func signalProcessGroup(pid: Int32, signal: Int32) {
        guard pid > 0 else { return }
        let pgid = Darwin.getpgid(pid)
        if pgid > 0, pgid != Darwin.getpgrp() {
            _ = Darwin.kill(-pgid, signal)
        }
    }

    func cancel(conversationID: String) {
        guard let run = runs[conversationID] else {
            if startingConversations.contains(conversationID) { cancelledWhileStarting.insert(conversationID) }
            return
        }
        guard run.process.isRunning, !run.cancellationRequested else { return }
        run.cancellationRequested = true
        if let input = run.input {
            run.input = nil
            let frame = try? Self.controlFrame(["type": "cancel", "conversation_id": conversationID])
            Self.controlWriteQueue.async {
                if let frame { try? input.write(contentsOf: frame) }
                try? input.close()
            }
        }
        Self.signalProcessGroup(pid: run.process.processIdentifier, signal: SIGINT)
        run.process.interrupt()
        // Core also learns it directly. A run whose process has to be killed then still ends as stopped, not as failed.
        if let stop = try? MacRunCancellationRequest(conversationID: conversationID, expectedRunID: run.runID,
            assistantMessageID: run.assistantMessageID, cancellationID: UUID().uuidString,
            requestedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)) {
            let port = run.port
            Task.detached(priority: .userInitiated) { _ = try? port.requestRunCancellation(stop) }
        }
        run.cancellationEscalation = Task {
            do { try await Task.sleep(for: .seconds(5)) } catch { return }
            guard !Task.isCancelled, self.runs[conversationID] === run, run.process.isRunning else { return }
            let pid = run.process.processIdentifier
            Self.signalProcessGroup(pid: pid, signal: SIGKILL)
            if pid > 0 { _ = Darwin.kill(pid, SIGKILL) }
        }
    }

    private func recoverTaskGuidance(conversationID: String, run: ActiveRun) async throws {
        let (port, runID) = (run.port, run.runID)
        try await AppleTaskGuidanceOutbox.shared.recover(
            hostId: "local-store:" + port.databaseURL.standardizedFileURL.path,
            conversationId: conversationID,
            parentRunId: runID
        ) { path, payload in
            try port.taskGuidanceTransport(path: path, payload: payload, conversationID: conversationID, parentRunID: runID)
        }
    }

    /// Answers to `sendGuidance` and `sendGoalControl` share the output with the events.
    private func consumeControlReply(_ line: String, conversationID: String) -> Bool {
        if line.contains("slash_command_result"),
           let receipt = try? JSONDecoder().decode(GuidanceReceipt.self, from: Data(line.utf8)),
           receipt.type == "slash_command_result" {
            if let waiter = guidanceWaiters[receipt.request_id], waiter.owner == conversationID,
               receipt.conversation_id == conversationID, receipt.run_id == waiter.runID, receipt.result.command == "/guide" {
                waiter.continuation.yield(receipt.result)
                waiter.continuation.finish()
            }
            return true
        }
        guard line.contains("goal_control_result"),
              let frame = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
              frame["type"] as? String == "goal_control_result" else { return false }
        if let id = frame["request_id"] as? String, let waiter = goalControlWaiters[id], waiter.owner == conversationID {
            if frame["ok"] as? Bool == true, frame["session_id"] as? String == waiter.owner,
               frame["operationId"] as? String == waiter.operation {
                waiter.continuation.finish()
            } else {
                waiter.continuation.finish(throwing: AppleGoalControlOutbox.Failure.invalidResponse)
            }
        }
        return true
    }

    func sendGuidance(conversationID: String, runID: String, input: String) async throws -> CoreSlashCommandResult {
        guard let run = liveRun(conversationID), run.runID == runID, let pipe = run.input else {
            throw ComposerCommand.GuidanceUnavailable()
        }
        let requestID = UUID().uuidString
        let (stream, continuation) = AsyncThrowingStream<CoreSlashCommandResult, Error>.makeStream()
        guidanceWaiters[requestID] = .init(owner: conversationID, runID: runID, continuation: continuation)
        let deadline = Task {
            try await Task.sleep(for: .seconds(10))
            continuation.finish(throwing: ComposerCommand.GuidanceUnavailable())
        }
        defer {
            deadline.cancel()
            guidanceWaiters.removeValue(forKey: requestID)
        }
        try await Self.write(["type": "slash_command_execute", "conversation_id": conversationID,
            "run_id": runID, "request_id": requestID, "input": input, "locale": ComposerCommand.locale], to: pipe)
        for try await result in stream { return result }
        throw ComposerCommand.GuidanceUnavailable()
    }

    func sendGoalControl(conversationID: String, control: AppleGoalControl) async throws -> Bool {
        try control.validate()
        guard let input = liveRun(conversationID)?.input else { return false }
        let value = try JSONSerialization.jsonObject(with: JSONEncoder().encode(control))
        let requestID = UUID().uuidString
        let (responses, continuation) = AsyncThrowingStream<Void, Error>.makeStream()
        goalControlWaiters[requestID] = .init(owner: conversationID, operation: control.operationId, continuation: continuation)
        let deadline = Task {
            try await Task.sleep(for: .seconds(10))
            continuation.finish(throwing: AppleGoalControlOutbox.Failure.invalidResponse)
        }
        defer {
            deadline.cancel()
            goalControlWaiters.removeValue(forKey: requestID)
        }
        try await Self.write(["type": "goal_control", "session_id": conversationID,
            "request_id": requestID, "payload": value], to: input)
        for try await _ in responses { }
        try Task.checkCancellation()
        return true
    }

    private static func controlFrame(_ payload: [String: Any]) throws -> Data {
        var data = try JSONSerialization.data(withJSONObject: payload, options: [.sortedKeys])
        data.append(0x0A)
        return data
    }

    private static func write(_ payload: [String: Any], to input: FileHandle) async throws {
        try await write(controlFrame(payload), to: input)
    }

    /// A full pipe blocks the writer, so this never happens on the actor.
    private static func write(_ data: Data, to input: FileHandle) async throws {
        try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<Void, Error>) in
            controlWriteQueue.async {
                do {
                    try input.write(contentsOf: data)
                    continuation.resume()
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    func respondUserInput(conversationID: String, requestID: String, answer: String?) async throws {
        guard let input = liveRun(conversationID)?.input else {
            throw NSError(domain: "NolaMac.AgentHost.UserInput", code: 2, userInfo: [
                NSLocalizedDescriptionKey: String(localized: "The agent input channel is no longer active.")])
        }
        var payload: [String: Any] = ["type": "user_input_response", "request_id": requestID]
        if let answer { payload["answer"] = answer } else { payload["cancelled"] = true }
        try await Self.write(payload, to: input)
    }

    private static func permissionError(_ code: Int, _ message: String) -> NSError {
        NSError(domain: "NolaMac.AgentHost.Permission", code: code, userInfo: [NSLocalizedDescriptionKey: message])
    }

    func resolvePermission(conversationID: String, request: MacRemotePermissionRequest, allow: Bool,
                           scope: MacPermissionGrantScope = .once) async throws {
        guard request.sessionID == conversationID else {
            throw Self.permissionError(1, String(localized: "The permission request belongs to a different conversation."))
        }
        guard let run = liveRun(conversationID), let input = run.input else {
            throw Self.permissionError(2, String(localized: "The agent permission input channel is no longer active."))
        }
        guard run.pendingPermissions[request.id] == request else {
            throw Self.permissionError(5, String(localized: "The permission request is no longer pending."))
        }
        let (decision, grant): (String, String) = switch scope {
        case _ where !allow: ("deny", "once")
        case .once: ("allow_once", "once")
        case .conversation: ("allow_session", "session")
        case .always: ("allow_always", "always")
        }
        try await Self.write(["type": "permission_response", "request_id": request.id, "allow": allow,
            "decision": decision, "scope": grant], to: input)
        run.pendingPermissions.removeValue(forKey: request.id)
    }

    func deleteSession(id: String) async throws {
        guard runs[id] == nil, startingConversations.insert(id).inserted else {
            throw MacLocalAgentRuntimeError.alreadyRunning
        }
        defer { startingConversations.remove(id) }
        do {
            _ = try await runCapture(arguments: ["session", "delete", id, "--json"])
        } catch {
            // Conversations created remotely, via Apple chat, or restored from backup may
            // have no local CLI session row; treat "not found" as idempotently deleted.
            if !error.localizedDescription.localizedCaseInsensitiveContains("not found") {
                throw error
            }
        }
    }

    private func start(
        _ request: MacLocalAgentRunRequest,
        continuation: AsyncThrowingStream<MacLocalAgentEvent, Error>.Continuation
    ) async throws {
        let conversationID = request.conversationID
        let runStartedAt = ContinuousClock.now
        let ticket = request.submissionTicket
        if let ticket {
            guard ticket.identity.conversationID == conversationID,
                  ticket.identity.submissionID == request.submissionID else {
                throw MacRunSubmissionTicket.SubmissionError.identityMismatch
            }
        }
        try ticket?.checkPreparation()
        func milliseconds(from start: ContinuousClock.Instant, to end: ContinuousClock.Instant) -> String {
            let components = start.duration(to: end).components
            return String(components.seconds * 1_000 + components.attoseconds / 1_000_000_000_000_000)
        }
        guard runs[conversationID] == nil, startingConversations.insert(conversationID).inserted else {
            throw MacLocalAgentRuntimeError.alreadyRunning
        }
        defer {
            startingConversations.remove(conversationID)
            cancelledWhileStarting.remove(conversationID)
        }
        guard let executableURL = locateExecutable() else {
            throw MacLocalAgentRuntimeError.executableUnavailable
        }
        let tracksDeliverables = !Self.isUnsafeDeliverableRoot(request.projectURL)
        let initialDeliverables = tracksDeliverables ? Self.deliverableSnapshot(at: request.projectURL) : [:]
        let deliverablesReadyAt = ContinuousClock.now
        let chromeConfiguration = startBrowserBridge(for: request)
        let chromeReadyAt = ContinuousClock.now

        // Resolve the running local instance once for both wire surfaces. An
        // unavailable local model must fail, not silently become a cloud route.
        let localEndpoint = try resolvedLocalEndpoint(for: request)
        let tools = MacExecutionBackendPolicy.requiresNolaModel(request.executionBackend)
            ? try await request.sourceTools?.advertise() ?? [] : []
        let initialRequestData = try self.initialRequestData(for: request, localEndpoint: localEndpoint, tools: tools)
        let requestReadyAt = ContinuousClock.now

        var environment = runtimeEnvironment(projectURL: request.projectURL, appEnvironment: request.appEnvironment)
        environment["NOLA_DB_PATH"] = request.applicationPort.databaseURL.path
        environment["NOLA_MODELS_ROOT"] = FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("models", isDirectory: true).path
        if let chromeConfiguration {
            chromeConfiguration.apply(to: &environment)
        } else {
            for key in ["NOLA_NATIVE_BROWSER_SERVER_URL", "NOLA_NATIVE_BROWSER_TOKEN"] { environment.removeValue(forKey: key) }
        }

        let process = Process()
        let outputPipe = Pipe()
        let errorPipe = Pipe()
        let inputPipe = Pipe()
        process.executableURL = executableURL
        process.currentDirectoryURL = request.projectURL
        process.arguments = arguments(for: request, localEndpoint: localEndpoint)
        process.environment = environment
        try Task.checkCancellation()

        let processSession = MacLocalAgentProcessSession(process: process, inputPipe: inputPipe,
            outputPipe: outputPipe, errorPipe: errorPipe)
        do {
            // Last thing before the launch: the key and the local model may have changed since the message was sent.
            try MacLocalAgentCredentialGate.check(request, localEndpoint: localEndpoint, store: credentialStore)
            try processSession.launch(ticket: ticket)
        } catch {
            throw MacLocalAgentRuntimeError.launchFailed(error.localizedDescription)
        }
        // Register the owned launch before any post-launch throwing operation
        // or actor suspension. A failed initial write must remain cancellable
        // and must pass through the same cleanup as a later transport failure.
        let run = ActiveRun(request, session: processSession)
        runs[conversationID] = run
        let outputHandle = processSession.output
        let errorHandle = processSession.error
        let stderrTask = Task.detached {
            var retainedLines: [String] = []
            var retainedBytes = 0
            do {
                for try await line in Self.lineStream(from: errorHandle) {
                    Logger.shared.log(
                        line,
                        level: .debug,
                        category: "MacAgentHostProcess",
                        metadata: ["conversation": String(conversationID.prefix(12))]
                    )
                    let lineBytes = line.utf8.count + 1
                    if retainedBytes + lineBytes <= 64 * 1_024 {
                        retainedLines.append(line)
                        retainedBytes += lineBytes
                    }
                }
            } catch {}
            return retainedLines.joined(separator: "\n")
                .trimmingCharacters(in: .whitespacesAndNewlines)
        }

        var receivedTerminalEvent = false
        var submissionAdmitted = false
        var didLogFirstEvent = false
        var transportGate = MacAgentHostTransportGate(runID: run.runID, assistantMessageID: run.assistantMessageID)
        var undecodedOutput: [String] = []
        // Start the independent pipe reader before writing the request. A Host
        // may emit output while consuming a large stdin frame; waiting until
        // after write would let both pipe buffers fill and deadlock each other.
        let outputLines = Self.lineStream(from: outputHandle)
        do {
            try processSession.writeInitialRequest(initialRequestData)
            if cancelledWhileStarting.remove(conversationID) != nil { cancel(conversationID: conversationID) }
            let processReadyAt = ContinuousClock.now
            for try await line in outputLines {
                guard !Task.isCancelled else { break }
                if consumeControlReply(line, conversationID: conversationID) { continue }
                if let decision = try MacHostSubmissionDecision.decode(line, conversationID: conversationID,
                    runID: run.runID, assistantMessageID: run.assistantMessageID) {
                    switch decision.type {
                    case .admitted:
                        guard !submissionAdmitted else { continue }
                        guard ticket?.markAccepted() != false else {
                            throw MacLocalAgentRuntimeError.protocolViolation("Host admitted a closed submission.")
                        }
                        submissionAdmitted = true
                        await request.submissionAccepted?()
                        do { try await recoverTaskGuidance(conversationID: conversationID, run: run) }
                        catch {
                            continuation.yield(MacLocalAgentEvent(kind: .status,
                                title: String(localized: "Task guidance", table: "Chat"),
                                detail: error.localizedDescription, isError: true).bindingCanonicalRun(run.runID))
                        }
                    case .rejected:
                        guard !submissionAdmitted, ticket?.rejectBeforeAdmission() != false else {
                            throw MacLocalAgentRuntimeError.protocolViolation("Host rejected an already admitted submission.")
                        }
                        throw MacLocalAgentRuntimeError.submissionRejected(code: decision.code!, message: decision.message!)
                    }
                    continue
                }
                let bridge = Self.decodeComputerBridgeRequest(line)
                if let bridgeRequest = bridge, MacDeviceSourceTool(rawValue: bridgeRequest.toolName) != nil {
                    guard bridgeRequest.sessionID == conversationID, bridgeRequest.conversationID == conversationID,
                          bridgeRequest.runID == request.submissionID, !bridgeRequest.id.isEmpty,
                          let input = run.input else { throw MacApplicationPortError.invalidResponse }
                    let arguments = try MacCanonicalJSONValue(foundationValue: bridgeRequest.arguments)
                    var reply: [String: Any] = ["type": "device_tool_result", "request_id": bridgeRequest.id,
                                               "session_id": conversationID]
                    do {
                        guard let adapter = request.sourceTools else { throw MacApplicationPortError.invalidResponse }
                        let output = try await adapter.read(name: bridgeRequest.toolName, arguments: arguments)
                        reply["output"] = try output.foundationValue()
                        reply["is_error"] = false
                    } catch {
                        reply["is_error"] = true
                        reply["error_code"] = "source_unavailable"
                        reply["error"] = String(localized: "Unavailable")
                    }
                    try Task.checkCancellation()
                    guard runs[conversationID]?.runID == run.runID else { throw CancellationError() }
                    var data = try JSONSerialization.data(withJSONObject: reply)
                    data.append(0x0A)
                    try await Self.write(data, to: input)
                    continue
                }
                if let bridgeRequest = bridge, bridgeRequest.sessionID == conversationID {
                    var response = await MacComputerUseService.responseData(requestID: bridgeRequest.id,
                        toolName: bridgeRequest.toolName, arguments: bridgeRequest.arguments)
                    response.append(0x0A)
                    if let input = run.input { try await Self.write(response, to: input) }
                    continue
                }
                guard var event = Self.decode(line: line, conversationID: conversationID) else {
                    let diagnostic = line.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !diagnostic.isEmpty {
                        undecodedOutput.append(String(diagnostic.prefix(2_000)))
                        if undecodedOutput.count > 8 { undecodedOutput.removeFirst() }
                    }
                    continue
                }
                if let eventRunID = event.canonicalRunID, eventRunID != run.runID {
                    throw MacLocalAgentRuntimeError.protocolViolation(
                        "The Agent Host event belongs to a different canonical Run."
                    )
                }
                if try transportGate.accept(event) == .duplicate { continue }
                // Unscoped diagnostics/control frames are owned by this
                // exact transport; never make UI infer the current Run.
                event = event.bindingCanonicalRun(run.runID)
                if !didLogFirstEvent {
                    didLogFirstEvent = true
                    Logger.shared.log(
                        "Agent Host first protocol event",
                        level: .info,
                        category: "MacAgentHost",
                        metadata: [
                            "conversation": String(conversationID.prefix(12)),
                            "backend": request.executionBackend,
                            "event": String(describing: event.kind),
                            "latency_ms": milliseconds(from: runStartedAt, to: .now),
                            "deliverables_ms": milliseconds(from: runStartedAt, to: deliverablesReadyAt),
                            "chrome_ms": milliseconds(from: deliverablesReadyAt, to: chromeReadyAt),
                            "request_encode_ms": milliseconds(from: chromeReadyAt, to: requestReadyAt),
                            "process_launch_ms": milliseconds(from: requestReadyAt, to: processReadyAt),
                            "process_to_event_ms": milliseconds(from: processReadyAt, to: .now),
                        ]
                    )
                }
                if event.kind == .permissionRequested, let permission = event.permissionRequest {
                    run.pendingPermissions[permission.id] = permission
                }
                if event.isTerminal {
                    // The semantic Run is complete, but the Runtime Supervisor owns
                    // process cleanup and the session lock. Keep draining until normal
                    // EOF; presentation must not kill the Host from a terminal UI event.
                    receivedTerminalEvent = true
                    if tracksDeliverables {
                        event = event.addingArtifactURLs(
                            Self.changedDeliverables(at: request.projectURL, comparedWith: initialDeliverables))
                    }
                }
                continuation.yield(event)
            }
        } catch {
            await processSession.shutdownAndDrain()
            stderrTask.cancel()
            _ = await stderrTask.value
            release(run, conversationID: conversationID)
            throw error
        }

        let termination = await processSession.waitForExit()
        let cancellationWasRequested = run.cancellationRequested
        stderrTask.cancel()
        let stderr = await stderrTask.value
        release(run, conversationID: conversationID)

        if !receivedTerminalEvent {
            if cancellationWasRequested { throw CancellationError() }
            if termination.signaled {
                throw MacLocalAgentRuntimeError.processFailed(
                    termination.status,
                    String(
                        format: String(localized: "The local agent was terminated by macOS (signal %d). Rebuild the Mac app so its embedded Agent Host is signed correctly."),
                        termination.status
                    )
                )
            }
            guard termination.status == 0 else {
                let diagnostic = [stderr, undecodedOutput.joined(separator: "\n")]
                    .filter { !$0.isEmpty }
                    .joined(separator: "\n")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                throw MacLocalAgentRuntimeError.processFailed(termination.status, diagnostic)
            }
            // A Goal may have nothing to do right now. Its state is in Core.
            guard request.isGoalRequest else {
                throw MacLocalAgentRuntimeError.launchFailed(
                    String(localized: "The agent host exited without a terminal event.")
                )
            }
        }
        continuation.finish()
    }

    /// Browser transport is an optional capability, not chat admission.
    /// Its own tool call must report unavailability.
    private func startBrowserBridge(for request: MacLocalAgentRunRequest) -> MacChromeMessagingConfiguration? {
        let configurationURL = request.appEnvironment.supportRoot
            .appendingPathComponent("Chrome", isDirectory: true)
            .appendingPathComponent("native_browser_host.json")
        do {
            return try MacChromeMessagingService.shared.ensureStarted(
                configuration: .loadOrCreate(fileURL: configurationURL, port: MacChromeMessagingConfiguration.runtimePort()))
        } catch {
            Logger.shared.log("Browser bridge unavailable; continuing conversation",
                level: .warn, category: "MacChromeBridge",
                metadata: ["error": error.localizedDescription])
            return nil
        }
    }

    private func release(_ run: ActiveRun, conversationID: String) {
        run.session.releaseResources()
        run.cancellationEscalation?.cancel()
        guard runs[conversationID] === run else { return }
        runs.removeValue(forKey: conversationID)
        for waiter in guidanceWaiters.values where waiter.owner == conversationID {
            waiter.continuation.finish(throwing: ComposerCommand.GuidanceUnavailable())
        }
        for waiter in goalControlWaiters.values where waiter.owner == conversationID {
            waiter.continuation.finish(throwing: AppleGoalControlOutbox.Failure.invalidResponse)
        }
    }

    private static let deliverableExtensions: Set<String> = [
        "docx", "xlsx", "pptx", "pdf", "csv", "tsv",
        "png", "jpg", "jpeg", "gif", "svg", "zip"
    ]

    private static let unsafeDeliverableRootPaths: Set<String> = [
        "/", "/System", "/Library", "/Users", "/Applications",
        "/private", "/var", "/usr", "/bin", "/sbin"
    ]

    private static let skippedDeliverableDirectoryNames: Set<String> = [
        ".git", "node_modules", "target", ".build", "DerivedData"
    ]

    private static let maxDeliverableVisitedEntries = 500

    private static func isUnsafeDeliverableRoot(_ root: URL) -> Bool {
        let rawPath = root.standardizedFileURL.path
        let normalized = rawPath.count > 1 && rawPath.hasSuffix("/")
            ? String(rawPath.dropLast())
            : rawPath
        return normalized.isEmpty || unsafeDeliverableRootPaths.contains(normalized)
    }

    private static func deliverableSnapshot(at root: URL) -> [String: String] {
        guard !isUnsafeDeliverableRoot(root) else { return [:] }
        let keys: Set<URLResourceKey> = [
            .isRegularFileKey, .isDirectoryKey, .contentModificationDateKey, .fileSizeKey
        ]
        guard let enumerator = FileManager.default.enumerator(
            at: root,
            includingPropertiesForKeys: Array(keys),
            options: [.skipsHiddenFiles, .skipsPackageDescendants]
        ) else { return [:] }

        var snapshot: [String: String] = [:]
        var visited = 0
        while let url = enumerator.nextObject() as? URL, visited < maxDeliverableVisitedEntries {
            visited += 1
            if skippedDeliverableDirectoryNames.contains(url.lastPathComponent) {
                enumerator.skipDescendants()
                continue
            }
            guard deliverableExtensions.contains(url.pathExtension.lowercased()),
                  let values = try? url.resourceValues(forKeys: keys),
                  values.isRegularFile == true else { continue }
            let modified = values.contentModificationDate?.timeIntervalSince1970 ?? 0
            snapshot[url.standardizedFileURL.path] = "\(values.fileSize ?? 0):\(modified)"
        }
        return snapshot
    }

    private static func changedDeliverables(
        at root: URL,
        comparedWith baseline: [String: String]
    ) -> [URL] {
        guard !isUnsafeDeliverableRoot(root) else { return [] }
        return deliverableSnapshot(at: root).compactMap { path, signature in
            guard baseline[path] != signature else { return nil }
            return URL(fileURLWithPath: path).standardizedFileURL
        }
        .sorted { $0.path < $1.path }
    }

    private func resolvedLocalEndpoint(for request: MacLocalAgentRunRequest) throws -> MacMLXOpenAIService.Endpoint? {
        guard MacExecutionBackendPolicy.requiresNolaModel(request.executionBackend),
              request.wireProtocol != .siwcResponses else { return nil }
        return try MacLocalModelEndpointSelection.resolve(modelID: request.modelID, captured: request.localModelEndpoint) {
            try MacMLXOpenAIService.shared.endpoint(for: $0)
        }
    }

    private func arguments(for request: MacLocalAgentRunRequest, localEndpoint: MacMLXOpenAIService.Endpoint?) -> [String] {
        var arguments = ["run", "--json", "--host-request-stdin", "--session", request.conversationID,
                         "--project", request.projectURL.path]
        if request.modelTestMode { arguments.append("--no-skills") }
        guard request.wireProtocol != .siwcResponses else { return arguments }
        if request.executionBackend == "nola", let endpoint = localEndpoint?.baseURL ?? request.endpoint, !endpoint.isEmpty {
            arguments += ["--endpoint", endpoint]
        }
        // Keys go through stdin only; argv is visible to process inspection and diagnostics.
        if let modelID = localEndpoint?.modelID ?? request.modelID, !modelID.isEmpty {
            arguments += ["--model", modelID]
        }
        return arguments
    }

    /// The reasoning choice in the form that this model takes. Core decides it.
    private func reasoningSelection(for request: MacLocalAgentRunRequest, outputLimit: Int, supportsReasoning: Bool) throws -> Any? {
        let requested: MacCanonicalJSONValue
        if request.reasoningTier != nil {
            requested = .null
        } else {
            let selection = request.reasoningConfiguration?.selection(request.reasoningPreference)
            guard request.reasoningPreference == "automatic" || selection != nil else {
                throw MacApplicationPortError.rejected("The reasoning preference has no declared transport selection.")
            }
            requested = try selection.map { try MacCanonicalJSONValue(foundationValue: $0) } ?? .null
        }
        let resolved = try request.applicationPort.resolveReasoning(
            declaration: request.reasoningConfiguration,
            wireProtocol: request.wireProtocol ?? .chatCompletions,
            outputLimit: outputLimit,
            supportsReasoning: supportsReasoning,
            requested: requested,
            tier: request.reasoningTier
        )
        return resolved == .null ? nil : try JSONSerialization.jsonObject(with: JSONEncoder().encode(resolved))
    }

    private func initialRequestData(for request: MacLocalAgentRunRequest, localEndpoint: MacMLXOpenAIService.Endpoint?,
                                    tools: [MacCanonicalJSONValue]) throws -> Data {
        let usesNolaModel = MacExecutionBackendPolicy.requiresNolaModel(request.executionBackend)
        let remoteCapabilities = usesNolaModel && localEndpoint == nil ? request.modelExecutionCapabilities : nil
        // Mac's canonical run command loads history itself. Share the same
        // captured-current-turn rule as iOS without injecting duplicate history.
        let turnInput = ConversationTurnInput(currentUserText: request.prompt, historySource: .coreManaged)
        var payload: [String: Any] = [
            "prompt": turnInput.input,
            "plan_mode": request.isPlanMode,
            "submission_id": request.submissionID,
            "user_message_id": request.userMessageID,
            "assistant_message_id": request.assistantMessageID,
            "execution_backend": request.executionBackend,
            "vision_input": remoteCapabilities?.imageInput ?? true,
            "attachments": try request.attachments.map { try $0.payload(local: true, environment: request.appEnvironment) },
            "locale": ComposerCommand.locale,
        ]
        if !tools.isEmpty { payload["device_tools"] = try tools.map { try $0.foundationValue() } }
        try MacRemoteContextPayload.apply(request.contextComponents, to: &payload)
        if let mode = request.permissionMode { payload["permission_profile"] = mode.rawValue }
        if let enabled = request.memoryEnabled { payload["memory_enabled"] = enabled }
        if let commandID = request.queuedUserCommandID { payload["queued_user_command_id"] = commandID }
        if let control = request.goalControl {
            payload["goal_control"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(control))
        }
        if let goalID = request.goalWakeID { payload["goal_wake_id"] = goalID }
        if let lease = request.automationLease {
            payload["automation_execution_lease"] = try JSONSerialization.jsonObject(with: JSONEncoder().encode(lease))
        }
        if let contextWindowTokens = request.contextWindowTokens
            ?? request.modelParameters?.maxContextLength
            ?? localEndpoint?.contextWindowTokens {
            payload["context_window_tokens"] = contextWindowTokens
        }
        if usesNolaModel {
            try addModel(to: &payload, request: request, localEndpoint: localEndpoint, capabilities: remoteCapabilities)
        } else {
            if let modelID = request.modelID, !modelID.isEmpty { payload["execution_model"] = modelID }
            let effort = request.reasoningPreference.trimmingCharacters(in: .whitespacesAndNewlines)
            if !effort.isEmpty, effort != "automatic" { payload["reasoning_effort"] = effort }
        }
        return try Self.controlFrame(payload)
    }

    private func addModel(to payload: inout [String: Any], request: MacLocalAgentRunRequest,
                          localEndpoint: MacMLXOpenAIService.Endpoint?, capabilities: MacModelExecutionCapabilities?) throws {
        // Only the endpoint's explicit wire contract chooses the route. Legacy
        // reasoning metadata must not silently switch a Chat endpoint to Responses.
        payload["model_protocol"] = (request.wireProtocol ?? .chatCompletions).rawValue
        if let profileID = request.modelProfileID, !profileID.isEmpty {
            payload["model_profile_id"] = profileID
            let parts = profileID.split(separator: ":", maxSplits: 2)
            if parts.first == "conn", parts.count >= 2 { payload["connection_id"] = String(parts[1]) }
        }
        if let apiKey = (localEndpoint?.apiKey ?? request.apiKey)?.trimmingCharacters(in: .whitespacesAndNewlines), !apiKey.isEmpty {
            payload["api_key"] = apiKey
        }
        if let capabilities {
            var flags = [
                "native_tool_calls": capabilities.toolCalls,
                "vision_input": capabilities.imageInput,
                "reasoning": capabilities.reasoning,
                "sampling_parameters": capabilities.samplingParameters,
                "sampling_requires_no_reasoning": capabilities.samplingRequiresNoReasoning,
                // The Host decodes public reasoning output independently of
                // whether this model supports requesting reasoning generation.
                "stream_reasoning": true,
            ]
            flags["native_pdf_input"] = capabilities.nativePdfInput
            payload["model_capabilities"] = flags
        }
        let outputLimit = request.modelParameters?.maxOutputTokens
            ?? request.reasoningConfiguration?.outputLimit ?? ModelParameters().maxOutputTokens
        if let tier = request.reasoningTier { payload["reasoning_tier"] = tier }
        if let selection = try reasoningSelection(for: request, outputLimit: outputLimit,
                                                  supportsReasoning: capabilities?.reasoning ?? false) {
            payload["reasoning_selection"] = selection
            payload["max_output_tokens"] = outputLimit
        }
        var options: [String: Any] = [:]
        if localEndpoint == nil, (request.wireProtocol ?? .chatCompletions) == .chatCompletions,
           let field = capabilities?.chatOutputTokenField, field != .auto {
            options["chatOutputTokenField"] = field.rawValue
        }
        guard let parameters = request.modelParameters else {
            if !options.isEmpty { payload["generation_options"] = options }
            return
        }
        payload["max_output_tokens"] = parameters.maxOutputTokens
        // A local runtime keeps startup defaults for its lifetime. Always send the
        // resolved values, even when they happen to equal the UI defaults.
        let includeSampling = localEndpoint != nil || capabilities?.samplingParameters != false
        if includeSampling {
            payload["temperature"] = parameters.temperature
            payload["top_p"] = parameters.topP
        }
        if parameters.presencePenalty != 0 { options["presence_penalty"] = parameters.presencePenalty }
        if parameters.frequencyPenalty != 0 { options["frequency_penalty"] = parameters.frequencyPenalty }
        if let seed = parameters.seed { options["seed"] = seed }
        let stop = parameters.stopSequences.components(separatedBy: .newlines).filter { !$0.isEmpty }
        if !stop.isEmpty { options["stop"] = stop }
        if let topK = parameters.topK, includeSampling {
            payload["top_k"] = topK
            options["top_k"] = topK
        }
        if let penalty = parameters.repetitionPenalty { options["repetition_penalty"] = penalty }
        payload["generation_options"] = options
    }

    private final class CaptureTerminationGate: @unchecked Sendable {
        private let lock = NSLock()
        private var terminationStatus: Int32?
        private var continuation: CheckedContinuation<Int32, Never>?

        func finish(status: Int32) {
            let pending: CheckedContinuation<Int32, Never>?
            lock.lock()
            if terminationStatus == nil {
                terminationStatus = status
                pending = continuation
                continuation = nil
            } else {
                pending = nil
            }
            lock.unlock()
            pending?.resume(returning: status)
        }

        func wait() async -> Int32 {
            await withCheckedContinuation { cont in
                let completedStatus: Int32?
                lock.lock()
                if let status = terminationStatus {
                    completedStatus = status
                } else {
                    continuation = cont
                    completedStatus = nil
                }
                lock.unlock()
                if let status = completedStatus {
                    cont.resume(returning: status)
                }
            }
        }
    }

    nonisolated static func executeCapture(
        executableURL: URL,
        currentDirectoryURL: URL,
        arguments: [String],
        environment: [String: String],
        input: Data? = nil
    ) async throws -> Data {
        try Task.checkCancellation()
        let process = Process()
        let outputPipe = Pipe()
        let errorPipe = Pipe()
        let inputPipe = input.map { _ in Pipe() }
        process.executableURL = executableURL
        process.currentDirectoryURL = currentDirectoryURL
        process.arguments = arguments
        process.standardOutput = outputPipe
        process.standardError = errorPipe
        if let inputPipe {
            process.standardInput = inputPipe
        } else {
            process.standardInput = FileHandle.nullDevice
        }
        process.environment = environment

        let terminationGate = CaptureTerminationGate()
        process.terminationHandler = { terminated in
            terminationGate.finish(status: terminated.terminationStatus)
        }

        do {
            try await Task.detached(priority: .userInitiated) {
                try process.run()
            }.value
            try? outputPipe.fileHandleForWriting.close()
            try? errorPipe.fileHandleForWriting.close()
            try? inputPipe?.fileHandleForReading.close()
        } catch {
            process.terminationHandler = nil
            try? outputPipe.fileHandleForWriting.close()
            try? errorPipe.fileHandleForWriting.close()
            try? outputPipe.fileHandleForReading.close()
            try? errorPipe.fileHandleForReading.close()
            try? inputPipe?.fileHandleForReading.close()
            try? inputPipe?.fileHandleForWriting.close()
            throw MacLocalAgentRuntimeError.launchFailed(error.localizedDescription)
        }

        let outputHandle = outputPipe.fileHandleForReading
        let errorHandle = errorPipe.fileHandleForReading
        let outputTask = Task.detached(priority: .userInitiated) {
            defer { try? outputHandle.close() }
            return try outputHandle.readToEnd() ?? Data()
        }
        let errorTask = Task.detached(priority: .userInitiated) {
            defer { try? errorHandle.close() }
            return try errorHandle.readToEnd() ?? Data()
        }
        let inputTask: Task<Void, Never>? = input.flatMap { payload in
            guard let writeHandle = inputPipe?.fileHandleForWriting else { return nil }
            return Task.detached(priority: .userInitiated) {
                defer { try? writeHandle.close() }
                try? writeHandle.write(contentsOf: payload)
            }
        }

        let terminationStatus = await withTaskCancellationHandler {
            await terminationGate.wait()
        } onCancel: {
            if process.isRunning {
                process.terminate()
            }
        }
        await inputTask?.value
        let output = try await outputTask.value
        let errorData = try await errorTask.value
        if Task.isCancelled {
            throw CancellationError()
        }
        guard terminationStatus == 0 else {
            throw MacLocalAgentRuntimeError.processFailed(
                terminationStatus,
                String(decoding: errorData, as: UTF8.self)
                    .trimmingCharacters(in: .whitespacesAndNewlines)
            )
        }
        return output
    }

    func runCapture(arguments: [String], input: Data? = nil) async throws -> Data {
        guard let executableURL = locateExecutable() else {
            throw MacLocalAgentRuntimeError.executableUnavailable
        }
        let projectURL = MacAppEnvironment.shared.scratchWorkspaceURL
        return try await Self.executeCapture(
            executableURL: executableURL,
            currentDirectoryURL: projectURL,
            arguments: arguments,
            environment: runtimeEnvironment(projectURL: projectURL),
            input: input
        )
    }

    private func runtimeEnvironment(projectURL: URL, appEnvironment: MacAppEnvironment = .shared) -> [String: String] {
        var environment = appEnvironment.processEnvironment(projectURL: projectURL)
        for (key, value) in appEnvironment.launchAgentEnvironment(projectURL: projectURL) {
            environment[key] = value
        }
        // Core keeps the permissions of a chat. What this app was started with never replaces them.
        environment.removeValue(forKey: "NOLA_PERMISSION_PROFILE")
        environment["NO_COLOR"] = "1"
        return environment
    }

    private func locateExecutable() -> URL? {
        MacAgentHostExecutableLocator.resolve()
    }

    /// Events that this version does not know give nil, so a newer Core never breaks a reply.
    static func decode(line: String, conversationID: String = "local") -> MacLocalAgentEvent? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any] else {
            let text = line.trimmingCharacters(in: .whitespacesAndNewlines)
            return text.isEmpty ? nil : MacLocalAgentEvent(kind: .status, text: text)
        }
        let event = decode(object: object, conversationID: conversationID)
        guard let runID = object["canonical_run_id"] as? String,
              !runID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return event }
        if let boundRunID = event?.canonicalRunID, boundRunID != runID {
            return protocolFailure("Conflicting canonical Run identities in Host event.",
                                   conversationID: conversationID, eventID: nil)
        }
        return event?.bindingCanonicalRun(runID)
    }

    // Keep large typed envelope temporaries in separate, non-inlined frames.
    // The monolithic decoder exceeded cooperative executor thread stacks.
    @inline(never)
    private static func decode(object: [String: Any], conversationID: String) -> MacLocalAgentEvent? {
        let type = object["type"] as? String ?? "unknown"
        if let v2Event = decodeV2LocalEvent(object: object, type: type, conversationID: conversationID) {
            return v2Event
        }
        switch type {
        case "assistant_run_terminal_committed_v1":
            guard object["session_id"] as? String == conversationID,
                  let sourceHostID = object["source_host_id"] as? String,
                  !sourceHostID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let runID = object["run_id"] as? String,
                  !runID.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let digest = object["seal_digest"] as? String, digest.utf8.count == 64,
                  digest.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else {
                return protocolFailure("Invalid assistant Run terminal notification.", conversationID: conversationID, eventID: nil)
            }
            return MacLocalAgentEvent(kind: .status, assistantRunTerminalSealDigest: digest).bindingCanonicalRun(runID)
        case "assistant_journal_committed_v1":
            guard let notification = try? JSONDecoder().decode(MacAssistantJournalNotification.self,
                      from: JSONSerialization.data(withJSONObject: object)),
                  !notification.source_host_id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  notification.session_id == conversationID,
                  notification.through.identity.conversation_id == conversationID else {
                return protocolFailure("Invalid assistant journal notification.", conversationID: conversationID, eventID: nil)
            }
            return MacLocalAgentEvent(kind: .status, assistantJournalCursor: notification.through)
                .bindingCanonicalRun(notification.through.identity.run_id)
        case "turn_completed", "turn_failed", "turn_cancelled":
            return decodeCoreTurnTerminal(object: object, conversationID: conversationID, type: type)
        case "context_usage":
            return decodeContextUsage(object: object, conversationID: conversationID)
        default:
            return decodeTraceEvent(object: object, conversationID: conversationID)
        }
    }

    static func decodeV2StreamEvent(
        object: [String: Any],
        type: String,
        conversationID: String,
        hostID: String = "local",
        clientID: String = "nola-macos",
        runID: String? = nil
    ) -> MacLocalAgentEvent? {
        guard let payload = AppleV2StreamEventPayload.decode(object, defaultConversationID: conversationID) else { return nil }
        switch payload {
        case .sessionStarted(let sessionID, let model):
            return MacLocalAgentEvent(kind: .status, title: "session_started", detail: sessionID, v2Event: .sessionStarted(sessionID: sessionID, model: model))
        case .streamReset:
            return MacLocalAgentEvent(kind: .status, title: "stream_reset", v2Event: .streamReset)
        case .modelRetry(let message):
            return MacLocalAgentEvent(kind: .status, title: "status_notice", v2Event: .modelRetry(message: message))
        case .textDelta(let delta):
            return MacLocalAgentEvent(kind: .status, text: delta, detail: "v2_text_delta", v2Event: .textDelta(delta))
        case .reasoningDelta(let delta):
            return MacLocalAgentEvent(kind: .status, text: delta, detail: "v2_reasoning_delta", v2Event: .reasoningDelta(delta))
        case .toolStarted(let rawCallID, let name, let arguments):
            let callID = rawCallID.isEmpty ? UUID().uuidString : rawCallID
            return MacLocalAgentEvent(kind: .toolStarted, title: name, toolCallID: callID, v2Event: .toolStarted(callID: callID, name: name, arguments: arguments))
        case .toolFinished(let rawCallID, let name, let isError, let summary, let cancelled):
            let callID = rawCallID.isEmpty ? UUID().uuidString : rawCallID
            return MacLocalAgentEvent(kind: .toolFinished, text: summary, title: name, detail: summary, isError: isError, toolCallID: callID, v2Event: .toolFinished(callID: callID, name: name, isError: isError, summary: summary, cancelled: cancelled))
        case .compacted(let summary):
            return MacLocalAgentEvent(kind: .status, text: summary, title: "compacted", detail: summary, v2Event: .compacted(summary: summary))
        case .uiSurface(let snapshotObject):
            let snapshotJSON = jsonString(snapshotObject) ?? "{}"
            let phase = (snapshotObject as? [String: Any])?["phase"] as? String
            return MacLocalAgentEvent(kind: .status, text: snapshotJSON, title: "ui_surface", detail: phase, v2Event: .uiSurface(snapshotJSON: snapshotJSON))
        case .expertReply(let expertName, let content):
            return MacLocalAgentEvent(kind: .status, text: content, title: expertName, detail: content, v2Event: .expertReply(expertName: expertName, content: content))
        case .permissionRequested(let rawRequestID, let tool, let reason, let allowSessionGrant, let arguments, _, let target, let suggestedPrefix):
            let requestID = rawRequestID.isEmpty ? UUID().uuidString : rawRequestID
            let argsJSON = jsonString(arguments) ?? ""
            let request = MacRemotePermissionRequest(
                id: requestID, allowConversation: allowSessionGrant,
                nonce: "v2-\(requestID)", hostID: hostID, clientID: clientID,
                sessionID: conversationID, toolName: tool, arguments: argsJSON,
                callID: requestID, reason: reason, message: reason.isEmpty ? "Allow \(tool)?" : reason,
                suggestedPrefix: suggestedPrefix, targetPreview: target
            )
            return MacLocalAgentEvent(kind: .permissionRequested, text: reason, title: tool, detail: reason, toolCallID: requestID, permissionRequest: request, v2Event: .permissionRequested(requestID: requestID, tool: tool, reason: reason, argumentsJSON: argsJSON))
        case .permissionResolved(let id):
            return MacLocalAgentEvent(kind: .status, v2Event: .permissionResolved(requestID: id))
        case .userQuestionResolved(let id):
            return MacLocalAgentEvent(kind: .status, text: "", v2Event: .userQuestionResolved(requestID: id))
        case .userQuestion(let requestID, let questionText, let rawOptions):
            let userInput = MacRemoteUserInputRequest.live(
                requestID, conversation: conversationID, run: runID, prompt: questionText, options: rawOptions
            )
            return MacLocalAgentEvent(kind: .userInputRequested, text: questionText, title: "user_question", detail: rawOptions.joined(separator: ", "), userInputRequest: userInput, v2Event: .userQuestion(requestID: requestID, question: questionText, options: rawOptions))
        case .turnCompleted(let sessionID, let finalText, let cancelled, let incomplete):
            return MacLocalAgentEvent(kind: .finished, text: finalText, detail: "v2_turn_completed",
                v2Event: .turnCompleted(sessionID: sessionID, finalText: finalText, cancelled: cancelled, incomplete: incomplete))
        }
    }

    private static func decodeV2LocalEvent(
        object: [String: Any], type: String, conversationID: String
    ) -> MacLocalAgentEvent? {
        switch type {
        case "error" where object["protocol_version"] == nil,
             "turn_failed" where object["protocol_version"] == nil:
            let message = optionalString(in: object, keys: ["message", "error", "detail", "reason"])
                ?? String(localized: "Response failed", table: "Chat")
            return MacLocalAgentEvent(
                kind: .failed, text: message, title: type, detail: message,
                isError: true, terminalReason: message, v2Event: .turnFailed(message: message)
            )
        case "turn_cancelled" where object["protocol_version"] == nil:
            let reason = optionalString(in: object, keys: ["reason", "message", "detail"])
            return MacLocalAgentEvent(
                kind: .cancelled, title: "turn_cancelled", detail: reason,
                terminalReason: reason, v2Event: .turnCancelled(reason: reason)
            )
        default:
            return decodeV2StreamEvent(object: object, type: type, conversationID: conversationID)
        }
    }

    @inline(never)
    private static func decodeCoreTurnTerminal(object: [String: Any], conversationID: String, type: String) -> MacLocalAgentEvent? {
        func unsignedInteger(_ value: Any?) -> UInt64? {
            guard let value = value as? NSNumber,
                  CFGetTypeID(value) != CFBooleanGetTypeID(),
                  value.doubleValue.isFinite, value.doubleValue >= 0,
                  value.doubleValue.rounded(.towardZero) == value.doubleValue,
                  value.doubleValue < 18_446_744_073_709_551_616 else { return nil }
            return value.uint64Value
        }
        let status: MacCoreTurnTerminalEnvelope.Status = switch type {
        case "turn_failed": .failed
        case "turn_cancelled": .cancelled
        default: .completed
        }
        guard object["session_id"] as? String == conversationID,
              let turnID = optionalString(in: object, keys: ["turn_id"]),
              let cursor = unsignedInteger(object["cursor"]),
              let revision = unsignedInteger(object["revision"]),
              let terminal = MacCoreTurnTerminalEnvelope.validated(
            sessionID: conversationID,
            turnID: turnID,
            cursor: cursor,
            revision: revision,
            status: status,
            reason: optionalString(in: object, keys: ["reason", "error"])
              ) else {
            return protocolFailure(
                "The Agent Host emitted an invalid Core Turn terminal event.",
                conversationID: conversationID,
                eventID: type
            )
        }
        return MacLocalAgentEvent(
            kind: status == .failed ? .failed : (status == .cancelled ? .cancelled : .finished),
            detail: terminal.reason,
            isError: status == .failed,
            terminalReason: terminal.reason,
            eventID: "core-turn:\(cursor):\(turnID)",
            coreTurnTerminal: terminal
        )
    }

    @inline(never)
    private static func decodeContextUsage(object: [String: Any], conversationID: String) -> MacLocalAgentEvent? {
        let trace = MacAgentTraceEnvelope.decode(object["trace"])
        if let trace, trace.conversationID != conversationID {
            return protocolFailure("The Agent Host context usage belongs to a different conversation.", conversationID: conversationID, eventID: trace.eventID)
        }
        guard let data = try? JSONSerialization.data(withJSONObject: object),
              let usage = try? AppleJSONCodec.decoder.decode(MacAgentTraceUsage.self, from: data),
              usage.usedTokens >= 0, usage.contextWindowTokens > 0, usage.promptTokenLimit > 0,
              usage.promptTokenLimit <= usage.contextWindowTokens else {
            return protocolFailure("The Agent Host emitted invalid context usage.", conversationID: conversationID, eventID: optionalString(in: object, keys: ["event_id", "eventId", "id"]))
        }
        return MacLocalAgentEvent(
            kind: .status, text: "", title: nil, detail: nil, isError: false,
            eventID: "context-usage:\(usage.usedTokens):\(usage.contextWindowTokens)",
            contextUsedTokens: usage.usedTokens, contextWindowTokens: usage.contextWindowTokens,
            contextPromptLimit: usage.promptTokenLimit, trace: trace
        )
    }

    @inline(never)
    private static func decodeTraceEvent(object: [String: Any], conversationID: String) -> MacLocalAgentEvent? {
        guard let trace = MacAgentTraceEnvelope.decode(object["trace"]) else { return nil }
        guard trace.conversationID == conversationID else {
            return protocolFailure("The Agent Host event belongs to a different conversation.", conversationID: conversationID, eventID: trace.eventID)
        }
        let kind: MacLocalAgentEvent.Kind = switch trace.kind {
        case "tool.started": .toolStarted
        case "tool.completed": .toolFinished
        case "plan.updated": .planUpdated
        default: .status
        }
        let artifactURLs = Array(NSOrderedSet(array: MacAgentArtifactPayload.decode(object))).compactMap { $0 as? URL }
        return MacLocalAgentEvent(
            kind: kind,
            text: trace.payload.summary ?? trace.payload.detail ?? trace.payload.result?.displayString ?? "",
            title: trace.payload.toolName ?? (trace.kind == "tool.progress" ? trace.payload.summary : nil),
            detail: trace.payload.detail ?? trace.payload.summary ?? trace.payload.arguments?.displayString ?? trace.payload.result?.displayString,
            isError: trace.isError, terminalReason: trace.payload.reason, eventID: trace.eventID,
            toolCallID: trace.payload.callID ?? trace.spanID,
            contextUsedTokens: trace.payload.usage?.usedTokens, contextWindowTokens: trace.payload.usage?.contextWindowTokens,
            contextPromptLimit: trace.payload.usage?.promptTokenLimit, artifactURLs: artifactURLs, trace: trace
        )
    }

    private static func decodeComputerBridgeRequest(_ line: String) -> MacComputerBridgeRequest? {
        guard line.contains("device_tool_request"),
              let object = try? JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
              object["type"] as? String == "device_tool_request",
              let id = object["request_id"] as? String,
              let sessionID = object["session_id"] as? String,
              let toolName = object["tool_name"] as? String else { return nil }
        if MacDeviceSourceTool(rawValue: toolName) != nil {
            guard object["arguments"] is [String: Any], object["capability"] as? String == "data_sources",
                  object["read_only"] as? Bool == true else { return nil }
        }
        return MacComputerBridgeRequest(
            id: id,
            sessionID: sessionID,
            conversationID: object["conversation_id"] as? String,
            runID: object["run_id"] as? String,
            toolName: toolName,
            arguments: object["arguments"] as? [String: Any] ?? [:]
        )
    }

    /// `FileHandle.AsyncBytes.lines` can stop delivering after an initial burst
    /// from a long-lived child process. Native tool requests share stdout with
    /// ordinary Agent Host events, so frame the single stream explicitly.
    private static func lineStream(from handle: FileHandle) -> AsyncThrowingStream<String, Error> {
        // Each stream owns a duplicate descriptor and an event-driven reader.
        // Detached polling readers can accumulate across many sequential Host
        // runs and delay protocol delivery under a full XCTest bundle.
        let descriptor = Darwin.dup(handle.fileDescriptor)
        if descriptor >= 0 {
            let flags = Darwin.fcntl(descriptor, F_GETFL)
            if flags >= 0 {
                _ = Darwin.fcntl(descriptor, F_SETFL, flags | O_NONBLOCK)
            }
        }
        return AsyncThrowingStream { continuation in
            guard descriptor >= 0 else {
                continuation.finish(
                    throwing: POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                )
                return
            }
            let queue = DispatchQueue(
                label: "com.gaojc.Nola.agent-host-pipe.\(descriptor)",
                qos: .utility
            )
            let source = DispatchSource.makeReadSource(
                fileDescriptor: descriptor,
                queue: queue
            )
            var pending = Data()
            source.setEventHandler {
                var buffer = [UInt8](repeating: 0, count: 64 * 1_024)
                while true {
                    let count = buffer.withUnsafeMutableBytes { bytes in
                        Darwin.read(descriptor, bytes.baseAddress, bytes.count)
                    }
                    if count == 0 {
                        if !pending.isEmpty {
                            continuation.yield(String(decoding: pending, as: UTF8.self))
                            pending.removeAll()
                        }
                        source.cancel()
                        return
                    }
                    if count < 0 {
                        if errno == EINTR { continue }
                        if errno == EAGAIN || errno == EWOULDBLOCK { return }
                        if errno != EBADF && errno != EINVAL {
                            continuation.finish(
                                throwing: POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
                            )
                        }
                        source.cancel()
                        return
                    }
                    pending.append(buffer, count: count)
                    while let newline = pending.firstIndex(of: 0x0A) {
                        let line = pending[..<newline]
                        pending.removeSubrange(...newline)
                        continuation.yield(String(decoding: line, as: UTF8.self))
                    }
                    if !pending.isEmpty,
                       (try? JSONSerialization.jsonObject(with: pending)) is [String: Any] {
                        continuation.yield(String(decoding: pending, as: UTF8.self))
                        pending.removeAll(keepingCapacity: true)
                    }
                }
            }
            source.setCancelHandler {
                Darwin.close(descriptor)
                continuation.finish()
            }
            source.resume()
            continuation.onTermination = { _ in
                source.cancel()
                try? handle.close()
            }
        }
    }

    private static func protocolFailure(
        _ message: String,
        conversationID: String,
        eventID: String?
    ) -> MacLocalAgentEvent {
        MacLocalAgentEvent(
            kind: .failed,
            text: message,
            title: String(localized: "Agent Host protocol error"),
            detail: message,
            isError: true,
            terminalReason: "protocol_error",
            eventID: eventID ?? "protocol-error:\(conversationID)"
        )
    }

    private static func optionalString(in object: [String: Any], keys: [String]) -> String? {
        for key in keys {
            if let value = object[key] as? String, !value.isEmpty { return value }
            if let value = object[key],
               JSONSerialization.isValidJSONObject(value),
               let data = try? JSONSerialization.data(withJSONObject: value),
               let text = String(data: data, encoding: .utf8) {
                return text
            }
        }
        return nil
    }

    private static func jsonString(_ value: Any?) -> String? {
        guard let value, JSONSerialization.isValidJSONObject(value),
              let data = try? JSONSerialization.data(withJSONObject: value, options: [.sortedKeys]) else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ModelService logic in the iOS LLM integration layer.
// - Interfaces:
//   - ModelService
// - APIs:
//   - none
//
//
//  ModelService.swift
//  Nola
//
//  A thin facade that centralizes model provider selection (local vs remote)
//  and exposes a unified LLMClient interface used across the app.
//

import Foundation

public final class ModelService: LLMClient {
    // Current active provider (delegates actual work)
    private let providerLock = NSLock()
    private var installedProvider: LLMClient
    private var installedProviderRevision: UInt64 = 0
    private var provider: LLMClient {
        get {
            providerLock.lock()
            defer { providerLock.unlock() }
            return installedProvider
        }
        set {
            providerLock.lock()
            defer { providerLock.unlock() }
            installedProvider = newValue
            installedProviderRevision &+= 1
        }
    }
    private var activeTasks: [UUID: Task<Void, Never>] = [:]
    public init(provider: LLMClient) {
        self.installedProvider = provider
    }

    /// Freeze the provider for one execution owner.
    func makeScopedClient() -> ModelService {
        providerLock.lock()
        defer { providerLock.unlock() }
        return ModelService(provider: installedProvider)
    }

    func makeScopedWebAgentClient(config: WebAgentProvider.Config) -> ModelService {
        let scoped = makeScopedClient()
        scoped.provider = WebAgentProvider(config: config)
        return scoped
    }

    func hostAgentSettings(config: WebAgentProvider.Config, retry: Bool = false) async throws -> WebAgentProvider.HostAgentSettings {
        let owner = makeScopedWebAgentClient(config: config)
        guard let host = owner.currentProvider() as? WebAgentProvider else {
            throw IOSApplicationRuntimeError.rejected("Host provider is unavailable")
        }
        return try await host.hostAgentSettings(retry: retry)
    }

    /// A caller may construct LLMSummaryInvocation through the LLMClient
    /// facade. Capture the actual provider instead of wrapping this service's
    /// already-ledgered generateSummary in a second physical Attempt.
    func captureAuxiliaryProvider() -> (provider: LLMClient, revision: UInt64) {
        providerLock.lock()
        defer { providerLock.unlock() }
        return (installedProvider, installedProviderRevision)
    }

    /// Capture the provider and revision together. Background work must never
    /// consult the currently selected chat provider between attempts.
    public func summaryInvocation(ownerID: String, operationID: UUID = UUID(),
                                  scope: LLMAuxiliaryInvocationScope? = nil, scenario: LLMAuxiliaryInvocationScenario = .eventSummary) -> LLMSummaryInvocation {
        providerLock.lock()
        defer { providerLock.unlock() }
        return LLMSummaryInvocation(ownerID: ownerID, operationID: operationID,
            configurationRevision: installedProviderRevision, provider: installedProvider, scope: scope, scenario: scenario)
    }

    // MARK: - LLMClient
    public func generateSummary(input: ModelInput, timeout: TimeInterval?) async throws -> ModelOutput {
        try Task.checkCancellation()
        return try await summaryInvocation(ownerID: "local-account").generate(input: input, timeout: timeout)
    }

    // MARK: - Configuration helpers
    public func useLocalProvider(
        model: LMModel? = nil,
        maxTokens: Int = 512,
        temperature: Float = Float(ModelParameters.localDefaults.temperature),
        topP: Float = Float(ModelParameters.localDefaults.topP),
        topK: Int? = nil,
        enableThinking: Bool = true
    ) {
        // If running on Simulator, avoid initializing MLX/local provider which can crash.
        let isSimulator = ProcessInfo.processInfo.environment["SIMULATOR_DEVICE_NAME"] != nil
        if isSimulator {
            Logger.shared.log(.warn, "ModelService", NSLocalizedString("autogen.ModelService.e09bb0e6", comment: "AUTOGEN: Simulator detected — using placeholder local provider instead of MLX"))
            self.provider = PlaceholderLocalProvider.shared
            return
        }

        let local = LocalProvider(model: model, maxTokens: maxTokens, temperature: temperature, topP: topP, topK: topK, enableThinking: enableThinking)
        self.provider = local
    }

    func useLocalProvider(model: LMModel, parameters: ModelParameters) throws {
        // If running on Simulator, avoid initializing MLX/local provider which can crash.
        let isSimulator = ProcessInfo.processInfo.environment["SIMULATOR_DEVICE_NAME"] != nil
        if isSimulator {
            Logger.shared.log(.warn, "ModelService", NSLocalizedString("autogen.ModelService.e09bb0e6", comment: "AUTOGEN: Simulator detected — using placeholder local provider instead of MLX"))
            self.provider = PlaceholderLocalProvider.shared
            return
        }

        let local = try LocalProvider(model: model, parameters: parameters)
        self.provider = local
    }

    public func usePlaceholderProvider() {
        self.provider = PlaceholderLocalProvider.shared
    }

    func useOpenAIProvider(config: OpenAIProvider.Config, application: IOSApplicationRuntime?) throws {
        try OpenAIProvider.validateGenerationConfiguration(config)
        let openai = OpenAIProvider(config: config, application: application)
        self.provider = openai
        // Installing a prepared provider must not publish credentials. Cloud
        // secrets/profile references belong to IOSCloudCredentialOwner.
    }

    public func useWebAgentProvider(config: WebAgentProvider.Config) {
        self.provider = WebAgentProvider(config: config)
    }

    // Expose the underlying provider for diagnostics (read-only)
    public func currentProvider() -> LLMClient {
        return provider
    }

    // MARK: - Streaming support
    public func generateSummaryStream(input: ModelInput) -> AsyncThrowingStream<String, Error> {
        let providerName = String(describing: type(of: provider))
        let start = Date()
        let stream = provider.generateSummaryStream(input: input)
        let taskID = UUID()

        return AsyncThrowingStream { continuation in
            providerLock.lock()
            let task = Task { [weak self] in
                defer {
                    self?.removeActiveTask(id: taskID)
                }
                do {
                    for try await chunk in stream {
                        if Task.isCancelled {
                            break
                        }
                        continuation.yield(chunk)
                    }
                    let duration = Date().timeIntervalSince(start)
                    let est = Telemetry.estimateTokens(from: "")
                    Telemetry.recordInference(provider: providerName, duration: duration, estimatedTokens: est, success: true, error: nil)
                    continuation.finish()
                } catch {
                    let duration = Date().timeIntervalSince(start)
                    Telemetry.recordInference(provider: providerName, duration: duration, estimatedTokens: 0, success: false, error: error)
                    continuation.finish(throwing: error)
                }
            }
            activeTasks[taskID] = task
            providerLock.unlock()
            continuation.onTermination = { @Sendable _ in
                task.cancel()
            }
        }
    }

    private func removeActiveTask(id: UUID) {
        providerLock.lock()
        defer { providerLock.unlock() }
        activeTasks.removeValue(forKey: id)
    }

    public func chat(message: String, systemPrompt: String?, enableThinking: Bool, timeout: TimeInterval?) async throws -> String {
        // Delegate to underlying provider so provider-specific handling (systemPrompt/enableThinking)
        return try await provider.chat(message: message, systemPrompt: systemPrompt, enableThinking: enableThinking, timeout: timeout)
    }

    // Cancel any active streaming/inference tasks
    public func cancelAllRequests() {
        providerLock.lock()
        let tasks = Array(activeTasks.values)
        activeTasks.removeAll()
        providerLock.unlock()
        for t in tasks {
            t.cancel()
        }
    }
}

extension ModelService: LLMEventStreamingClient {
    public var supportsNativeEventStream: Bool {
        (provider as? LLMEventStreamingClient)?.supportsNativeEventStream == true
    }

    public func generateEventStream(input: ModelInput) -> AsyncThrowingStream<LLMStreamEvent, Error> {
        guard let eventProvider = provider as? LLMEventStreamingClient,
              eventProvider.supportsNativeEventStream else {
            return AsyncThrowingStream { continuation in
                continuation.finish(throwing: NolaError.llm(.invalidResponse(
                    reason: "The active provider does not support typed Agent streaming."
                )))
            }
        }
        return eventProvider.generateEventStream(input: input)
    }
}

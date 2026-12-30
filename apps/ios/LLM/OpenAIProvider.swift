// SPDX-License-Identifier: AGPL-3.0-only

// iOS supplies the admitted model and prompt. Rust owns provider HTTP, streaming and retries.
import Foundation

nonisolated public enum ModelWireProtocol: String, Codable, Hashable, Sendable {
    case chatCompletions = "chat_completions"
    case responses
    case anthropic
    case gemini
}

nonisolated public enum ChatOutputTokenField: String, Codable, CaseIterable, Sendable {
    case auto
    case maxTokens = "max_tokens"
    case maxCompletionTokens = "max_completion_tokens"

    func requestKey(baseURL: URL) -> String {
        switch self {
        case .maxTokens: "max_tokens"
        case .maxCompletionTokens: "max_completion_tokens"
        case .auto: baseURL.host?.lowercased() == "api.openai.com" ? "max_completion_tokens" : "max_tokens"
        }
    }
}

/// Missing model execution metadata never grants optional capabilities.
nonisolated public struct ModelExecutionCapabilities: Codable, Hashable, Sendable {
    public var toolCalls: Bool = false
    public var imageInput: Bool = false
    public var imageGeneration: Bool = false
    public var videoGeneration: Bool = false
    public var reasoning: Bool = false
    public var samplingParameters: Bool = false
    public var samplingRequiresNoReasoning: Bool = false
    public var chatOutputTokenField: ChatOutputTokenField? = nil

    private enum CodingKeys: String, CodingKey {
        case toolCalls, imageInput, imageGeneration, videoGeneration, reasoning, samplingParameters, samplingRequiresNoReasoning, chatOutputTokenField
        case image_generation, video_generation
    }

    public init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        toolCalls = try fields.decodeIfPresent(Bool.self, forKey: .toolCalls) ?? false
        imageInput = try fields.decodeIfPresent(Bool.self, forKey: .imageInput) ?? false
        let imgGenCamel = try fields.decodeIfPresent(Bool.self, forKey: .imageGeneration)
        let imgGenSnake = try fields.decodeIfPresent(Bool.self, forKey: .image_generation)
        imageGeneration = imgGenCamel ?? imgGenSnake ?? false
        let vidGenCamel = try fields.decodeIfPresent(Bool.self, forKey: .videoGeneration)
        let vidGenSnake = try fields.decodeIfPresent(Bool.self, forKey: .video_generation)
        videoGeneration = vidGenCamel ?? vidGenSnake ?? false
        reasoning = try fields.decodeIfPresent(Bool.self, forKey: .reasoning) ?? false
        samplingParameters = try fields.decodeIfPresent(Bool.self, forKey: .samplingParameters) ?? false
        samplingRequiresNoReasoning = fields.contains(.samplingRequiresNoReasoning)
            ? try fields.decode(Bool.self, forKey: .samplingRequiresNoReasoning) : false
        chatOutputTokenField = fields.contains(.chatOutputTokenField)
            ? try fields.decode(ChatOutputTokenField.self, forKey: .chatOutputTokenField) : nil
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(toolCalls, forKey: .toolCalls)
        try container.encode(imageInput, forKey: .imageInput)
        try container.encode(imageGeneration, forKey: .imageGeneration)
        try container.encode(videoGeneration, forKey: .videoGeneration)
        try container.encode(reasoning, forKey: .reasoning)
        try container.encode(samplingParameters, forKey: .samplingParameters)
        try container.encode(samplingRequiresNoReasoning, forKey: .samplingRequiresNoReasoning)
        try container.encodeIfPresent(chatOutputTokenField, forKey: .chatOutputTokenField)
    }

    public init(
        toolCalls: Bool = false,
        imageInput: Bool = false,
        imageGeneration: Bool = false,
        videoGeneration: Bool = false,
        reasoning: Bool = false,
        samplingParameters: Bool = false,
        samplingRequiresNoReasoning: Bool = false,
        chatOutputTokenField: ChatOutputTokenField? = nil
    ) {
        self.toolCalls = toolCalls
        self.imageInput = imageInput
        self.imageGeneration = imageGeneration
        self.videoGeneration = videoGeneration
        self.reasoning = reasoning
        self.samplingParameters = samplingParameters
        self.samplingRequiresNoReasoning = samplingRequiresNoReasoning
        self.chatOutputTokenField = chatOutputTokenField
    }
}

public final class OpenAIProvider: LLMClient, AgentPromptCacheIdentityClient, LLMAgentCapabilityProviding {
    public struct Config: Codable, Equatable {
        public var baseURL: URL
        public var apiKey: String
        public var model: String
        public var wireProtocol: ModelWireProtocol
        public var executionCapabilities: ModelExecutionCapabilities
        public var temperature: Double
        public var topP: Double
        public var maxCompletionTokens: Int
        public var presencePenalty: Double
        public var frequencyPenalty: Double
        public var seed: Int?
        public var stopSequences: [String]
        public var promptCacheEnabled: Bool?
        public var promptCacheKey: String?
        public var promptCacheKeyPrefix: String?
        var reasoningSelection: AgentCoreJSONValue? = nil
        var reasoningTier: String = "balanced"
        public var reasoningSummarySupported: Bool?

        private enum CodingKeys: String, CodingKey {
            case baseURL
            case apiKey
            case model
            case wireProtocol
            case executionCapabilities
            case temperature
            case topP
            case maxCompletionTokens
            case presencePenalty
            case frequencyPenalty
            case seed
            case stopSequences
            case promptCacheEnabled
            case promptCacheKey
            case promptCacheKeyPrefix
            case reasoningSelection, reasoningTier
            case reasoningSummarySupported
        }

        public init(
            baseURL: URL,
            apiKey: String,
            model: String,
            wireProtocol: ModelWireProtocol = .chatCompletions,
            executionCapabilities: ModelExecutionCapabilities = .init(),
            temperature: Double = ModelParameters.webAlignedCloudDefaults.temperature,
            topP: Double = ModelParameters.webAlignedCloudDefaults.topP,
            maxCompletionTokens: Int = ModelParameters.webAlignedCloudDefaults.maxOutputTokens,
            presencePenalty: Double = ModelParameters.webAlignedCloudDefaults.presencePenalty,
            frequencyPenalty: Double = ModelParameters.webAlignedCloudDefaults.frequencyPenalty,
            seed: Int? = nil,
            stopSequences: [String] = [],
            promptCacheEnabled: Bool? = nil,
            promptCacheKey: String? = nil,
            promptCacheKeyPrefix: String? = nil,
            reasoningSummarySupported: Bool? = nil
        ) {
            self.baseURL = baseURL
            self.apiKey = apiKey
            self.model = model
            self.wireProtocol = wireProtocol
            self.executionCapabilities = executionCapabilities
            self.temperature = temperature
            self.topP = topP
            self.maxCompletionTokens = maxCompletionTokens
            self.presencePenalty = presencePenalty
            self.frequencyPenalty = frequencyPenalty
            self.seed = seed
            self.stopSequences = stopSequences
            self.promptCacheEnabled = promptCacheEnabled
            self.promptCacheKey = promptCacheKey
            self.promptCacheKeyPrefix = promptCacheKeyPrefix
            self.reasoningSummarySupported = reasoningSummarySupported
        }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            baseURL = try c.decode(URL.self, forKey: .baseURL)
            apiKey = try c.decode(String.self, forKey: .apiKey)
            model = try c.decode(String.self, forKey: .model)
            wireProtocol = try c.decodeIfPresent(ModelWireProtocol.self, forKey: .wireProtocol) ?? .chatCompletions
            executionCapabilities = try c.decodeIfPresent(ModelExecutionCapabilities.self, forKey: .executionCapabilities) ?? .init()
            temperature = try c.decodeIfPresent(Double.self, forKey: .temperature) ?? ModelParameters.webAlignedCloudDefaults.temperature
            topP = try c.decodeIfPresent(Double.self, forKey: .topP) ?? ModelParameters.webAlignedCloudDefaults.topP
            maxCompletionTokens = try c.decodeIfPresent(Int.self, forKey: .maxCompletionTokens) ?? ModelParameters.webAlignedCloudDefaults.maxOutputTokens
            presencePenalty = try c.decodeIfPresent(Double.self, forKey: .presencePenalty) ?? ModelParameters.webAlignedCloudDefaults.presencePenalty
            frequencyPenalty = try c.decodeIfPresent(Double.self, forKey: .frequencyPenalty) ?? ModelParameters.webAlignedCloudDefaults.frequencyPenalty
            seed = try c.decodeIfPresent(Int.self, forKey: .seed)
            stopSequences = try c.decodeIfPresent([String].self, forKey: .stopSequences) ?? []
            promptCacheEnabled = try c.decodeIfPresent(Bool.self, forKey: .promptCacheEnabled)
            promptCacheKey = try c.decodeIfPresent(String.self, forKey: .promptCacheKey)
            promptCacheKeyPrefix = try c.decodeIfPresent(String.self, forKey: .promptCacheKeyPrefix)
            reasoningSelection = try c.decodeIfPresent(AgentCoreJSONValue.self, forKey: .reasoningSelection)
            reasoningTier = try c.decodeIfPresent(String.self, forKey: .reasoningTier) ?? "balanced"
            reasoningSummarySupported = try c.decodeIfPresent(Bool.self, forKey: .reasoningSummarySupported)
        }
    }

    private let config: Config
    private let application: (any CoreModelStreamSource)?
    public var auxiliaryModelIdentity: String? { effectiveModel }
    public var auxiliaryConfigurationIdentity: Data {
        // Only a SHA256 of these bytes enters the canonical operation. The
        // credential and endpoint query never enter receipts or diagnostics.
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return (try? encoder.encode(config)) ?? Data()
    }
    public var agentCapabilities: LLMAgentCapabilities {
        return .init(visionInput: config.executionCapabilities.imageInput,
            maxOutputTokens: config.maxCompletionTokens, nativeToolCalls: config.executionCapabilities.toolCalls,
            reasoning: config.executionCapabilities.reasoning,
            promptCache: effectivePromptCacheEnabled, streamText: true,
            streamReasoning: true,
            streamToolCalls: config.executionCapabilities.toolCalls)
    }

    private var effectivePromptCacheEnabled: Bool {
        config.promptCacheEnabled ?? (config.baseURL.host?.lowercased() == "api.openai.com")
    }

    init(config: Config, application: (any CoreModelStreamSource)?) {
        self.config = config
        self.application = application
    }

    nonisolated deinit {}

    private var effectiveModel: String { config.model }

    public func generateSummary(input: ModelInput, timeout: TimeInterval?) async throws -> ModelOutput {
        try await generateSummaryReceipt(input: input, timeout: timeout).output
    }

    private func buildCoreRemotePayload(input: ModelInput) throws -> [String: Any] {
        try Self.validateGenerationConfiguration(config)
        guard !effectiveModel.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw NolaError.llm(.notConfigured)
        }
        let protocolName: String = switch config.wireProtocol {
        case .chatCompletions: "openai_chat"
        case .responses: "openai_responses"
        case .anthropic: "anthropic"
        case .gemini: "gemini"
        }
        let enableThinking = input.userPrefs["enable_thinking"] != "false"
        var messages: [[String: Any]] = []
        var preparedTools: [Any]? = nil
        var preparedParallelToolCalls: Bool? = nil
        var preparedToolChoice: Any? = nil

        if input.userPrefs["prepared_core_payload"] == "true" {
            guard let json = input.userPrefs["prepared_core_payload_json"],
                  let request = try JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
                  let history = request["messages"] as? [[String: Any]], !history.isEmpty else {
                throw NolaError.llm(.invalidInput(reason: "Invalid prepared model request"))
            }
            if let system = request["system_prompt"] as? String, !system.isEmpty {
                messages.append(["role": "system", "content": system])
            }
            messages.append(contentsOf: history)
            preparedTools = request["tools"] as? [Any]
            preparedParallelToolCalls = request["parallel_tool_calls"] as? Bool
            preparedToolChoice = request["tool_choice"]
        } else {
            let prompt = try buildPrompt(for: input)
            if !prompt.system.isEmpty {
                messages.append(["role": "system", "content": prompt.system])
            }
            messages.append(["role": "user", "content": prompt.userContent])
        }
        var payload: [String: Any] = [
            "protocol": protocolName,
            "endpoint": config.baseURL.absoluteString,
            "model": effectiveModel,
            "max_output_tokens": config.maxCompletionTokens,
            "stream": true,
            "messages": messages,
            "capabilities": [
                "toolCalls": config.executionCapabilities.toolCalls,
                "imageInput": config.executionCapabilities.imageInput,
                "reasoning": config.executionCapabilities.reasoning,
                "samplingParameters": config.executionCapabilities.samplingParameters,
                "streamReasoning": true,
                "supportsReasoningSummary": config.reasoningSummarySupported == true,
            ],
        ]
        if config.baseURL.scheme == "chatgpt-plan" {
            guard application != nil, config.apiKey.isEmpty else { throw NolaError.llm(.notConfigured) }
        } else {
            payload["api_key"] = config.apiKey
        }
        var generation: [String: Any] = ["enableThinking": enableThinking]
        if let field = config.executionCapabilities.chatOutputTokenField, field != .auto {
            generation["chatOutputTokenField"] = field.rawValue
        }
        if config.executionCapabilities.samplingParameters {
            generation["seed"] = config.seed
            if !config.stopSequences.isEmpty { generation["stop"] = config.stopSequences }
            if config.presencePenalty != 0 { generation["presencePenalty"] = config.presencePenalty }
            if config.frequencyPenalty != 0 { generation["frequencyPenalty"] = config.frequencyPenalty }
            payload["temperature"] = config.temperature
            payload["top_p"] = config.topP
        }
        if enableThinking && config.executionCapabilities.reasoning {
            let fields = config.reasoningSelection?.objectFields
            if fields?["kind"] == .string("budget"), let tokens = fields?["tokens"] {
                generation["thinkingBudget"] = try JSONDecoder().decode(UInt.self, from: JSONEncoder().encode(tokens))
            } else if let explicitEffort = fields?["value"]?.stringScalar ?? config.reasoningSelection?.stringScalar,
                      !explicitEffort.isEmpty,
                      explicitEffort.caseInsensitiveCompare("automatic") != .orderedSame {
                payload["reasoning_effort"] = explicitEffort
            }
        } else if (config.wireProtocol == .anthropic || config.wireProtocol == .gemini) && config.executionCapabilities.reasoning {
            payload["reasoning_effort"] = "none"
        }
        payload["generation"] = generation
        if effectivePromptCacheEnabled {
            payload["stable_prompt_digest"] = input.userPrefs["stable_prompt_digest"]
            payload["prompt_cache_key"] = config.promptCacheKey
            payload["prompt_cache_key_prefix"] = config.promptCacheKeyPrefix
        }
        if !input.attachments.isEmpty {
            payload["attachments"] = input.attachments.map(\.corePayload)
        }
        if let preparedTools, !preparedTools.isEmpty {
            payload["tools"] = preparedTools
            payload["parallel_tool_calls"] = preparedParallelToolCalls
            payload["tool_choice"] = preparedToolChoice
        }
        if let json = input.providerContinuationJSON {
            payload["provider_continuation"] = try JSONSerialization.jsonObject(with: Data(json.utf8))
        }
        return payload
    }

    static func validateGenerationConfiguration(_ config: Config) throws {
        guard ModelParameterLimits.outputTokens.contains(config.maxCompletionTokens),
              config.temperature.isFinite, (0...2).contains(config.temperature),
              config.topP.isFinite, (0...1).contains(config.topP),
              config.presencePenalty.isFinite, (-2...2).contains(config.presencePenalty),
              config.frequencyPenalty.isFinite, (-2...2).contains(config.frequencyPenalty),
              config.stopSequences.count <= 16,
              config.stopSequences.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 2048 }) else {
            throw NolaError.llm(.invalidInput(reason: "Invalid model generation parameters"))
        }
        let execution = config.executionCapabilities
        guard !execution.samplingRequiresNoReasoning || config.reasoningSelection?.objectFields?["value"] == .string("none") else {
            throw NolaError.llm(.invalidInput(reason: "Conditional sampling requires explicit reasoning effort none"))
        }
        if !execution.samplingParameters && (
            config.temperature != 0.7 || config.topP != 0.9 ||
            config.presencePenalty != 0 || config.frequencyPenalty != 0 ||
            config.seed != nil || !config.stopSequences.isEmpty
        ) {
            throw NolaError.llm(.invalidInput(reason: "This model does not declare sampling parameter support"))
        }
        try validateProtocolParameters(
            config.wireProtocol, presencePenalty: config.presencePenalty, frequencyPenalty: config.frequencyPenalty,
            seed: config.seed, hasStopSequences: !config.stopSequences.isEmpty
        )
    }

    /// Protocol restrictions can be checked before credentials and reasoning are resolved.
    nonisolated static func validateProtocolParameters(
        _ wireProtocol: ModelWireProtocol, presencePenalty: Double, frequencyPenalty: Double,
        seed: Int?, hasStopSequences: Bool
    ) throws {
        let hasPenaltyOrSeed = presencePenalty != 0 || frequencyPenalty != 0 || seed != nil
        if wireProtocol == .responses && (hasPenaltyOrSeed || hasStopSequences) {
            throw NolaError.llm(.invalidInput(reason: "Unsupported Responses model parameters"))
        }
        if wireProtocol == .anthropic && hasPenaltyOrSeed {
            throw NolaError.llm(.invalidInput(reason: "Unsupported Anthropic model parameters"))
        }
    }

    private func buildPrompt(for input: ModelInput) throws -> (system: String, userContent: String) {
        if input.userPrefs["purpose"] == "context_maintenance" {
            guard let system = input.userPrefs["custom_system_prompt"], let text = input.userPrefs["message"] else {
                throw NolaError.invalidInput(reason: "Context maintenance requires Core instructions and source")
            }
            return (system, text)
        }
        if input.candidates.isEmpty, let message = input.userPrefs["message"] {
            let style = PromptResponseStyle(rawValue: input.userPrefs["response_style"] ?? "") ?? .casual
            return (try PromptTemplates.chatSystem(responseStyle: style,
                customSystemPrompt: input.userPrefs["custom_system_prompt"]), message)
        }
        let json = String(decoding: try JSONEncoder().encode(input), as: UTF8.self)
        return (PromptTemplates.summarizationSystem, PromptTemplates.summarizationUserPrefix + json)
    }

    private func directInput(_ message: String, system: String, thinking: Bool, digest: String? = nil) throws -> ModelInput {
        let envelope: [String: Any] = ["system_prompt": system, "messages": [["role": "user", "content": message]]]
        var prefs = [
            "prepared_core_payload": "true",
            "prepared_core_payload_json": String(decoding: try JSONSerialization.data(withJSONObject: envelope), as: UTF8.self),
            "enable_thinking": String(thinking)
        ]
        prefs["stable_prompt_digest"] = digest
        return ModelInput(dateRange: .init(start: "", end: ""), candidates: [], userPrefs: prefs)
    }

    private struct Reply {
        var text = ""
        var finishReason: String?
        var hasToolCalls = false
        var usage: AgentCoreJSONValue = .object(["coverage": .string("unknown"), "provider_raw": .null, "normalized": .null])

        mutating func accept(_ event: LLMStreamEvent) {
            switch event {
            case .streamReset: self = Reply()
            case .textDelta(let delta): text += delta
            case .completed(let reason): finishReason = reason
            case .toolCallDelta: hasToolCalls = true
            case .usage(let value):
                guard let input = value.promptTokens, input >= 0, let output = value.completionTokens, output >= 0 else { return }
                func cached(_ count: Int?) -> AgentCoreJSONValue {
                    guard let count, (0...input).contains(count) else { return .null }
                    return .unsignedInteger(UInt64(count))
                }
                usage = .object([
                    "coverage": .string("known"), "provider_raw": value.providerRawUsage ?? .null,
                    "normalized": .object([
                        "input_tokens": .unsignedInteger(UInt64(input)), "output_tokens": .unsignedInteger(UInt64(output)),
                        "cached_input_tokens": cached(value.cachedInputTokens),
                        "cache_write_input_tokens": cached(value.cacheWriteInputTokens)
                    ])
                ])
            default: break
            }
        }
    }

    private func collect(_ input: ModelInput, timeout: TimeInterval?, into reply: inout Reply) async throws {
        for try await event in events(input, timeout: timeout) { reply.accept(event) }
        try Task.checkCancellation()
    }

    func generateRoomRouting(inputJSON: String, system: String) async throws -> (AgentCoreJSONValue, AgentCoreJSONValue) {
        var reply = Reply()
        do {
            let input = try directInput(inputJSON, system: system, thinking: false)
            try await collect(input, timeout: 60, into: &reply)
            return (try JSONDecoder().decode(AgentCoreJSONValue.self, from: Data(reply.text.utf8)), reply.usage)
        } catch { throw LLMSummaryPhysicalFailure(underlying: error, usage: reply.usage) }
    }

    public func generateSummaryReceipt(input: ModelInput, timeout: TimeInterval?) async throws -> LLMSummaryPhysicalReceipt {
        var reply = Reply()
        do {
            try await collect(input, timeout: timeout, into: &reply)
            let output = try LLMResponseValidator.summary(reply.text, input: input)
            return LLMSummaryPhysicalReceipt(output: output, finishReason: reply.finishReason,
                hasToolCalls: reply.hasToolCalls, usage: reply.usage)
        } catch { throw LLMSummaryPhysicalFailure(underlying: error, usage: reply.usage) }
    }

    private func answer(_ input: ModelInput, timeout: TimeInterval?) async throws -> String {
        var reply = Reply()
        try await collect(input, timeout: timeout, into: &reply)
        return reply.text
    }

    public func chat(message: String, systemPrompt: String?, enableThinking: Bool, timeout: TimeInterval?) async throws -> String {
        try await answer(directInput(message, system: systemPrompt ?? PromptTemplates.chatSystem,
            thinking: enableThinking), timeout: timeout)
    }

    public func chatAgentTurn(message: String, systemPrompt: String, enableThinking: Bool, stablePrefixSHA256: String) async throws -> String {
        try await answer(directInput(message, system: systemPrompt, thinking: enableThinking, digest: stablePrefixSHA256), timeout: 60)
    }

    public func generateSummaryStream(input: ModelInput) -> AsyncThrowingStream<String, Error> {
        let stream = events(input)
        return AsyncThrowingStream { continuation in
            let task = Task {
                do {
                    var emitted = false
                    for try await event in stream {
                        if case .streamReset = event, emitted {
                            // A text-only consumer cannot retract already displayed output.
                            throw NolaError.llm(.network(URLError(.networkConnectionLost)))
                        }
                        if case .textDelta(let delta) = event {
                            continuation.yield(delta)
                            emitted = true
                        }
                    }
                    continuation.finish()
                } catch { continuation.finish(throwing: error) }
            }
            continuation.onTermination = { _ in task.cancel() }
        }
    }
}

extension OpenAIProvider: LLMControlledEventStreamingClient {
    public var supportsNativeEventStream: Bool { true }

    public func generateEventStream(input: ModelInput) -> AsyncThrowingStream<LLMStreamEvent, Error> {
        events(input)
    }

    public func generateControlledEventStream(input: ModelInput) -> LLMControlledEventStream {
        let producer = LLMStreamProducerControl()
        return LLMControlledEventStream(events: events(input, producer: producer), producer: producer)
    }

    private func events(_ input: ModelInput, timeout: TimeInterval? = nil,
                        producer: LLMStreamProducerControl? = nil) -> AsyncThrowingStream<LLMStreamEvent, Error> {
        do {
            guard CoreRemoteLlmStreamClient.isAvailable else { throw NolaError.llm(.notConfigured) }
            var payload = try buildCoreRemotePayload(input: input)
            payload["locale"] = ComposerCommand.locale
            if let timeout, timeout.isFinite { payload["timeout_secs"] = Int(min(900, max(10, timeout.rounded(.up)))) }
            return CoreRemoteLlmStreamClient.stream(payload: payload, application: application, producer: producer)
        } catch {
            return AsyncThrowingStream { $0.finish(throwing: error) }
        }
    }
}

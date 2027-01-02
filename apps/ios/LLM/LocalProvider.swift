// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// The on-device model as one run uses it. The run owns its values; only the loaded weights are shared.
struct LocalProvider {
    private let model: LMModel
    private let parameters: ModelParameters

    init(model: LMModel, parameters: ModelParameters) throws {
        let sampling = LocalSamplingSettings(parameters: parameters)
        guard ModelParameterLimits.outputTokens.contains(parameters.maxOutputTokens),
              ModelParameterLimits.remoteContextTokens.contains(parameters.maxContextLength),
              parameters.temperature.isFinite, (0...2).contains(parameters.temperature),
              parameters.topP.isFinite, (0...1).contains(parameters.topP),
              (1...1_000_000).contains(sampling.topK),
              sampling.repetitionPenalty.isFinite, (0.8...1.4).contains(sampling.repetitionPenalty),
              parameters.presencePenalty.isFinite, (-2...2).contains(parameters.presencePenalty),
              parameters.frequencyPenalty.isFinite, (-2...2).contains(parameters.frequencyPenalty) else {
            throw NolaError.llm(.invalidInput(reason: "Invalid local Run generation parameters"))
        }
        guard parameters.stopSequences.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw NolaError.llm(.invalidInput(reason: "The local model runtime does not support stop sequences"))
        }
        self.model = model
        self.parameters = parameters
    }

    /// Both texts go as they are: Core has already written what the model is told.
    func answer(_ prompt: String, systemPrompt: String? = nil) async throws -> AsyncThrowingStream<String, Error> {
        try await MLXService.shared.generate(
            prompt: prompt, systemPrompt: systemPrompt.flatMap { $0.isEmpty ? nil : $0 }, model: model,
            temperature: Float(parameters.temperature), maxTokens: parameters.maxOutputTokens,
            topP: Float(parameters.topP), topK: parameters.topK, enableThinking: parameters.showThinking,
            repetitionPenalty: Float(LocalSamplingSettings(parameters: parameters).repetitionPenalty),
            maxContextTokens: parameters.maxContextLength, seed: parameters.seed,
            presencePenalty: Float(parameters.presencePenalty), frequencyPenalty: Float(parameters.frequencyPenalty)
        )
    }
}

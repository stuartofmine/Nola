// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// The model of one new run: what the phone shows, how Core finds it, and the on-device model when the phone itself answers.
/// The route can hold the key of the model: never save or log it.
@MainActor
struct IOSPreparedRunModel {
    let model: ModelInfo
    let route: [String: Any]
    var local: LocalProvider? = nil

    static func prepare(model: ModelInfo, parameters: ModelParameters, using store: IOSApplicationRuntime) throws -> IOSPreparedRunModel {
        guard ModelParameterLimits.remoteContextTokens.contains(parameters.maxContextLength),
              ModelParameterLimits.outputTokens.contains(parameters.maxOutputTokens), !model.isWebBackend else {
            throw NolaError.llm(.invalidInput(reason: "Invalid local-host Run model configuration"))
        }
        guard model.isLocal else { return .init(model: model, route: try ModelSelectionManager.cloudRoute(for: model, using: store)) }
        return .init(model: model, route: [
            "mode": "local_host", "model": model.id,
            "context_window": parameters.maxContextLength, "max_output_tokens": parameters.maxOutputTokens,
        ], local: try LocalProvider(model: try localModel(named: model.id), parameters: parameters))
    }

    static func localModel(named id: String) throws -> LMModel {
        let name = ModelDownloader.ModelType(rawValue: id)?.mlxModelName
        guard let model = MLXService.availableModels.first(where: { $0.id == id || $0.name == id || (name != nil && $0.name == name) }) else {
            throw IOSApplicationRuntimeError.rejected(
                NSLocalizedString("model.local.unavailable.error", value: "The selected local model is unavailable.", comment: "Selected local model cannot be resolved"))
        }
        return model
    }
}

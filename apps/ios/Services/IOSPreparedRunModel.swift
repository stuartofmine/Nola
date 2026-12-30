import Foundation

/// In-memory owner for one new Run. This is not a durable recovery binding.
@MainActor
struct IOSPreparedRunModel {
    /// Process-local execution provenance, not a persistence DTO. HTTP config
    /// contains credentials and query contents: never serialize or log it.
    enum ExecutionSource {
        case http(configuration: OpenAIProvider.Config, profile: IOSResolvedCloudRunProfile)
        /// Catalog selection only; this is not a weights/content identity.
        case native(logicalModelID: String, catalogIdentity: LocalProvider.ModelIdentity)
    }

    let client: LLMClient
    let parameters: ModelParameters
    let modelName: String
    let supportsToolCalls: Bool
    // Retain the exact source revision/credential reference used to construct
    // the client. This in-memory source is not yet a durable Host binding.
    let executionSource: ExecutionSource

    var cloudProfile: IOSResolvedCloudRunProfile? {
        if case .http(_, let profile) = executionSource { return profile }
        return nil
    }

    var displayModel: ModelInfo {
        switch executionSource {
        case .http(_, let profile): profile.model
        case .native(let id, _): ModelInfo(id: id, name: id, source: "local", isLocal: true)
        }
    }

    static func prepare(model: ModelInfo, parameters: ModelParameters, using store: IOSApplicationRuntime) throws -> IOSPreparedRunModel {
        guard ModelParameterLimits.remoteContextTokens.contains(parameters.maxContextLength),
              ModelParameterLimits.outputTokens.contains(parameters.maxOutputTokens),
              !model.isWebBackend else {
            throw NolaError.llm(.invalidInput(reason: "Invalid local-host Run model configuration"))
        }
        if model.isLocal {
            let client = try IOSConversationRunConfiguration.localProvider(model: model, parameters: parameters)
            return IOSPreparedRunModel(client: client, parameters: parameters, modelName: model.id, supportsToolCalls: true,
                executionSource: .native(logicalModelID: model.id, catalogIdentity: client.resolvedModelIdentity))
        }
        let resolved = try ModelSelectionManager.resolvedCloudProfileForRun(model, using: store, parameters: parameters)
        guard resolved.profileID == model.id, resolved.model.id == resolved.profileID, resolved.revision > 0 else {
            throw NolaError.llm(.invalidInput(reason: "Invalid cloud model profile admission identity"))
        }
        let configuration = try IOSConversationRunConfiguration.directCloudProviderConfig(profile: resolved, parameters: parameters)
        return IOSPreparedRunModel(client: OpenAIProvider(config: configuration, application: resolved.application), parameters: parameters,
            modelName: configuration.model, supportsToolCalls: configuration.executionCapabilities.toolCalls,
            executionSource: .http(configuration: configuration, profile: resolved))
    }
}

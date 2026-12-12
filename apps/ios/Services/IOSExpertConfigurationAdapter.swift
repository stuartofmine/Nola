// SPDX-License-Identifier: Apache-2.0
import Foundation

extension AppleExpertConfigurationDraft {
    nonisolated init(defaults: AgentCoreJSONValue) throws {
        guard case .object(let fields) = defaults else { throw IOSApplicationRuntimeError.invalidResponse }
        let model: String?, template: String?, effort: String?
        switch fields["modelSelectionID"] {
        case .string(let value): model = value
        case .none, .null: model = nil
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
        switch fields["selectedPromptTemplateID"] {
        case .string(let value): template = value
        case .none, .null: template = nil
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
        switch fields["expertReasoningEffort"] {
        case .string(let value): effort = value
        case .none, .null: effort = nil
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
        let systemPrompt: String?
        switch fields["systemPrompt"] {
        case .string(let value): systemPrompt = value
        case .none, .null: systemPrompt = nil
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
        let allowedTools: [String]
        switch fields["allowedTools"] {
        case .array(let items):
            allowedTools = items.compactMap { if case .string(let s) = $0 { return s } else { return nil } }
        case .none, .null:
            allowedTools = []
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
        let subagentCallable: Bool
        switch fields["subagentCallable"] {
        case .bool(let flag): subagentCallable = flag
        case .none, .null: subagentCallable = true
        default: throw IOSApplicationRuntimeError.invalidResponse
        }
        self.init(
            modelID: model,
            templateID: template,
            reasoningEffort: effort,
            systemPrompt: systemPrompt,
            allowedTools: allowedTools,
            subagentCallable: subagentCallable
        )
        if case .array(let ids) = fields["toolsetIds"] {
            toolsetIDs = ids.compactMap { if case .string(let id) = $0 { return id } else { return nil } }
        }
        if let binding = fields["expertExecutor"], binding != .null {
            executor = try JSONDecoder().decode(AppleExpertExecutor.self, from: JSONEncoder().encode(binding))
        }
    }

    nonisolated func hasSelectedModelOverride(in defaults: AgentCoreJSONValue) -> Bool {
        guard !modelID.isEmpty, case .object(let fields) = defaults,
              case .object(let models) = fields["modelOverrides"],
              case .object(let overrides) = models[modelID] else { return false }
        return !overrides.isEmpty
    }

    nonisolated func applying(to defaults: AgentCoreJSONValue, removingModelOverrides: Set<String> = []) throws -> AgentCoreJSONValue {
        guard case .object(let fields) = defaults else { throw IOSApplicationRuntimeError.invalidResponse }
        var updated = try applying(
            to: fields,
            originalSelection: try Self(defaults: defaults),
            makeString: { .string($0) },
            makeStringArray: { .array($0.map(AgentCoreJSONValue.string)) },
            makeBool: { .bool($0) }
        )
        if !removingModelOverrides.isEmpty, case .object(let models) = updated["modelOverrides"] {
            let remaining = models.filter { !removingModelOverrides.contains($0.key) }
            updated["modelOverrides"] = remaining.isEmpty ? nil : .object(remaining)
        }
        return .object(updated)
    }
}

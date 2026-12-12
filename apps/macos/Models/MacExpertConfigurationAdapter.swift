// SPDX-License-Identifier: Apache-2.0
import Foundation

extension AppleExpertConfigurationDraft {
    nonisolated init(defaults: MacCanonicalJSONValue) throws {
        guard case .object(let fields) = defaults else { throw MacApplicationPortError.invalidResponse }
        let model: String?, template: String?, effort: String?
        switch fields["modelSelectionID"] {
        case .string(let id): model = id
        case .none, .null: model = nil
        default: throw MacApplicationPortError.invalidResponse
        }
        switch fields["selectedPromptTemplateID"] {
        case .string(let id): template = id
        case .none, .null: template = nil
        default: throw MacApplicationPortError.invalidResponse
        }
        switch fields["expertReasoningEffort"] {
        case .string(let value): effort = value
        case .none, .null: effort = nil
        default: throw MacApplicationPortError.invalidResponse
        }
        let systemPrompt: String?
        switch fields["systemPrompt"] {
        case .string(let value): systemPrompt = value
        case .none, .null: systemPrompt = nil
        default: throw MacApplicationPortError.invalidResponse
        }
        let allowedTools: [String]
        switch fields["allowedTools"] {
        case .array(let items):
            allowedTools = items.compactMap { if case .string(let s) = $0 { return s } else { return nil } }
        case .none, .null:
            allowedTools = []
        default: throw MacApplicationPortError.invalidResponse
        }
        let subagentCallable: Bool
        switch fields["subagentCallable"] {
        case .bool(let flag): subagentCallable = flag
        case .none, .null: subagentCallable = true
        default: throw MacApplicationPortError.invalidResponse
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

    nonisolated func applying(to defaults: MacCanonicalJSONValue) throws -> MacCanonicalJSONValue {
        guard case .object(let fields) = defaults else { throw MacApplicationPortError.invalidResponse }
        let original = try Self(defaults: defaults)
        return .object(try applying(
            to: fields,
            originalSelection: original,
            makeString: { .string($0) },
            makeStringArray: { .array($0.map(MacCanonicalJSONValue.string)) },
            makeBool: { .bool($0) }
        ))
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

nonisolated struct AppleExpertExecutor: Hashable, Codable, Sendable {
    let backend: String
    var model: String? = nil
    var model_provider: String? = nil

    static func backendKey(_ id: String) -> String { NolaExternalAgent.find(id)?.id ?? id }
}

nonisolated struct AppleExpertExecutorModel: Decodable, Hashable, Sendable {
    let id: String
    let display_name: String
    let provider_id: String?
}

nonisolated struct AppleExpertExecutorOption: Identifiable, Sendable {
    let id: String
    let name: String
    let available: Bool
    let models: [AppleExpertExecutorModel]

    var key: String { AppleExpertExecutor.backendKey(id) }
    func label(_ model: AppleExpertExecutorModel) -> String {
        guard key == "codex", let provider = model.provider_id else { return model.display_name }
        return model.display_name + " · " + provider
    }

    func selection(_ model: AppleExpertExecutorModel) -> AppleExpertExecutor {
        .init(backend: key, model: model.id, model_provider: key == "codex" ? model.provider_id : nil)
    }
}

struct AppleExpertExecutorControls: View {
    @Binding var selected: AppleExpertExecutor?
    let catalog: [AppleExpertExecutorOption]
    let executorLabel: LocalizedStringKey
    let modelLabel: LocalizedStringKey
    let defaultLabel: LocalizedStringKey

    var body: some View {
        if !catalog.isEmpty || selected != nil {
            Picker(executorLabel, selection: Binding(get: { selected?.backend ?? "" }, set: { id in
                if selected?.backend != id { selected = id.isEmpty ? nil : .init(backend: id) }
            })) {
                Text("Nola").tag("")
                ForEach(catalog) { item in Text(item.name).tag(item.key).disabled(!item.available) }
                if let selected, !catalog.contains(where: { $0.key == selected.backend }) {
                    Text(verbatim: selected.backend).tag(selected.backend).disabled(true)
                }
            }.accessibilityIdentifier("experts.executor")
            if let binding = selected {
                let entry = catalog.first { $0.key == binding.backend }
                let choices = entry?.models ?? []
                Picker(modelLabel, selection: $selected) {
                    Text(defaultLabel).tag(AppleExpertExecutor?.some(.init(backend: binding.backend)))
                    if let entry {
                        ForEach(choices, id: \.self) { model in
                            Text(entry.label(model))
                                .tag(Optional(entry.selection(model)))
                        }
                    }
                    if binding != .init(backend: binding.backend), !choices.contains(where: { entry?.selection($0) == binding }) {
                        Text(verbatim: [binding.model, binding.model_provider].compactMap { $0 }.joined(separator: " · "))
                            .tag(Optional(binding)).disabled(true)
                    }
                }.accessibilityIdentifier("experts.executor.model")
            }
        }
    }
}

/// Canonical selectable tool suite catalog shared across iOS and macOS expert editors.
nonisolated struct AppleExpertToolOption: Identifiable, Hashable, Sendable {
    let id: String
    let fallbackLabel: String
    let systemImage: String

    func displayName() -> String {
        AppleToolDisplayName.localized(id) ?? fallbackLabel
    }
}

nonisolated enum AppleExpertToolCatalog {
    static let standardTools: [AppleExpertToolOption] = [
        .init(id: "web_search", fallbackLabel: "Web Search", systemImage: "globe"),
        .init(id: "web_fetch", fallbackLabel: "Web Fetch", systemImage: "safari"),
        .init(id: "read_file", fallbackLabel: "Read File", systemImage: "doc.text"),
        .init(id: "write_file", fallbackLabel: "Write File", systemImage: "square.and.pencil"),
        .init(id: "edit_file", fallbackLabel: "Edit File", systemImage: "pencil.line"),
        .init(id: "grep", fallbackLabel: "Text Search", systemImage: "magnifyingglass"),
        .init(id: "codebase_search", fallbackLabel: "Code Search", systemImage: "chevron.left.forwardslash.chevron.right"),
        .init(id: "git", fallbackLabel: "Git", systemImage: "arrow.triangle.branch"),
        .init(id: "bash", fallbackLabel: "Run Shell", systemImage: "terminal"),
        .init(id: "memory_search", fallbackLabel: "Memory Search", systemImage: "brain"),
        .init(id: "skill_load", fallbackLabel: "Load Skill", systemImage: "sparkles"),
    ]

    static func mergedOptions(including extras: [String]) -> [AppleExpertToolOption] {
        var seen = Set(standardTools.map(\.id))
        var out = standardTools
        for raw in extras {
            let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty, seen.insert(trimmed).inserted else { continue }
            out.append(.init(id: trimmed, fallbackLabel: trimmed, systemImage: "wrench.and.screwdriver"))
        }
        return out
    }
}

/// Editable expert configuration (selectors, materialized prompt, tool suite, and subagent flag).
/// Platform adapters retain the exact original JSON representation for unknown keys.
nonisolated struct AppleExpertConfigurationDraft: Equatable, Sendable {
    var executor: AppleExpertExecutor?
    var modelID: String
    var templateID: String
    var reasoningEffort: String
    var systemPrompt: String
    var toolsetIDs: [String] = []
    var allowedTools: [String]
    var subagentCallable: Bool

    init(
        modelID: String? = nil,
        templateID: String? = nil,
        reasoningEffort: String? = nil,
        systemPrompt: String? = nil,
        allowedTools: [String] = [],
        subagentCallable: Bool = true
    ) {
        self.modelID = modelID ?? ""
        self.templateID = templateID ?? ""
        self.reasoningEffort = reasoningEffort ?? "automatic"
        self.systemPrompt = systemPrompt ?? ""
        self.allowedTools = allowedTools
        self.subagentCallable = subagentCallable
    }

    mutating func toggleTool(_ toolID: String) {
        if let idx = allowedTools.firstIndex(of: toolID) {
            allowedTools.remove(at: idx)
        } else {
            allowedTools.append(toolID)
        }
    }

    func applying<JSON: Codable>(
        to original: [String: JSON],
        originalSelection: Self,
        makeString: (String) -> JSON,
        makeStringArray: ([String]) -> JSON,
        makeBool: (Bool) -> JSON
    ) throws -> [String: JSON] {
        var fields = original
        for (key, selected, previous) in [
            ("modelSelectionID", modelID, originalSelection.modelID),
            ("selectedPromptTemplateID", templateID, originalSelection.templateID)
        ] where selected != previous {
            if selected.isEmpty { fields.removeValue(forKey: key) }
            else { fields[key] = makeString(selected) }
        }
        if reasoningEffort != originalSelection.reasoningEffort {
            if reasoningEffort == "automatic" { fields.removeValue(forKey: "expertReasoningEffort") }
            else { fields["expertReasoningEffort"] = makeString(reasoningEffort) }
        }
        if executor != nil { fields.removeValue(forKey: "expertReasoningEffort") }
        if executor != originalSelection.executor {
            fields["expertExecutor"] = try executor.map { try JSONDecoder().decode(JSON.self, from: JSONEncoder().encode($0)) }
        }
        if systemPrompt != originalSelection.systemPrompt {
            let trimmed = systemPrompt.trimmingCharacters(in: .whitespacesAndNewlines)
            if trimmed.isEmpty { fields.removeValue(forKey: "systemPrompt") }
            else { fields["systemPrompt"] = makeString(systemPrompt) }
        }
        if toolsetIDs != originalSelection.toolsetIDs {
            fields["toolsetIds"] = makeStringArray(toolsetIDs)
        }
        if allowedTools != originalSelection.allowedTools {
            if allowedTools.isEmpty { fields.removeValue(forKey: "allowedTools") }
            else { fields["allowedTools"] = makeStringArray(allowedTools) }
        }
        if subagentCallable != originalSelection.subagentCallable {
            fields["subagentCallable"] = makeBool(subagentCallable)
        }
        return fields
    }
}

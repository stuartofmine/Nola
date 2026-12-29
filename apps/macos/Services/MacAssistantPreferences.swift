// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Defines the single global storage contract for macOS assistant preferences.

import Foundation

nonisolated enum MacProductSettingKeys {
    static let memoryEnabled = "assistant.memory.enabled"
    static let userPreferences = "assistant.user_preferences"
    static let retrievalEnabled = "assistant.retrieval.enabled"
    static let contextLimit = "assistant.context_limit"
    static let sendShortcut = "assistant.send_shortcut"
    static let defaultExecutionBackend = "assistant.default_execution_backend"
    static let defaultPermissionProfile = "assistant.default_permission_profile"
    static let defaultReasoningEffort = "assistant.default_reasoning_effort"
    static let defaultResponseStyle = "assistant.default_response_style"
    static let autoCompactTriggerPercent = AppleDirectoryPreferences.compaction.key
    static let hooksEnabled = "assistant.hooks.enabled"
    static let pluginHooksEnabled = "assistant.hooks.plugin_enabled"
    static let externalAgentMcpBridgeEnabled = "assistant.external_agent.mcp_bridge_enabled"
    static let conversationAutoArchiveDays = AppleDirectoryPreferences.days.key
    static let groupConversationsByWorkspace = AppleDirectoryPreferences.grouped.key
    static let defaultWorkspacePath = "assistant.default_workspace_path"
    static let initialSection = "app.initial_section"
    static let hiddenBuiltInSkills = "skill.builtin.hidden"
    static let promptTemplates = "prompt.templates"
    static let defaultPromptTemplate = "prompt.default_template"
    static let connectedHostConfiguration = "connected_host.configuration"
    static let backedUpKeys = [
        memoryEnabled,
        userPreferences,
        retrievalEnabled,
        contextLimit,
        sendShortcut,
        defaultExecutionBackend,
        defaultPermissionProfile,
        defaultReasoningEffort,
        defaultResponseStyle,
        autoCompactTriggerPercent,
        hooksEnabled,
        pluginHooksEnabled,
        externalAgentMcpBridgeEnabled,
        conversationAutoArchiveDays,
        groupConversationsByWorkspace,
        AppleDirectoryPreferences.order.key,
        defaultWorkspacePath,
        initialSection,
        hiddenBuiltInSkills,
        promptTemplates,
        defaultPromptTemplate,
        connectedHostConfiguration,
    ]
}

/// Settings and sidebar observe the same projection for the active app store.
/// Alternate databases (including restoration previews) own their own controls.
@MainActor
final class MacConversationPreferences {
    static let shared = MacConversationPreferences(store: MacApplicationPort.shared)
    let store: MacApplicationPort
    let days = ApplePreferenceControl(AppleDirectoryPreferences.days, normalize: { CorePresentationPolicy.archiveDays($0) })
    let grouped = ApplePreferenceControl(AppleDirectoryPreferences.grouped)
    let compaction = ApplePreferenceControl(
        AppleDirectoryPreferences.compaction, normalize: { CorePresentationPolicy.effectiveCompactionPercent($0) }
    )
    let order: ApplePreferenceControl<[String]>

    init(store: MacApplicationPort) {
        self.store = store
        let fallback = store === MacApplicationPort.shared
            ? UserDefaults.standard.stringArray(forKey: "nola.mac.sidebar.workspaceOrder.v1") ?? []
            : []
        order = ApplePreferenceControl(AppleDirectoryPreference(key: AppleDirectoryPreferences.order.key, fallback: fallback))
    }

    var readFailed: Bool { days.readFailed || grouped.readFailed || order.readFailed }

    private var reading: Task<Void, Never>?
    func refresh(includeCompaction: Bool = false) async {
        if let reading {
            await reading.value
        } else {
            let read = Task {
                await days.refresh(from: store)
                await grouped.refresh(from: store)
                await order.refresh(from: store)
            }
            reading = read
            await read.value
            reading = nil
        }
        if includeCompaction { await compaction.refresh(from: store) }
    }
}

enum MacAssistantPreferences {
    nonisolated private struct Setting<Value: Codable>: Codable {
        let schemaVersion: Int
        let value: Value
    }

    static var userPreferences: String {
        userPreferences(in: MacApplicationPort.shared)
    }

    static var retrievalEnabled: Bool {
        retrievalEnabled(in: MacApplicationPort.shared)
    }

    static var memoryEnabled: Bool {
        memoryEnabled(in: MacApplicationPort.shared)
    }

    nonisolated static func memoryEnabled(in store: MacApplicationPort) -> Bool {
        value(for: MacProductSettingKeys.memoryEnabled, default: false, in: store)
    }

    static func setMemoryEnabled(_ enabled: Bool, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(enabled, for: MacProductSettingKeys.memoryEnabled, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var contextLimit: Int {
        contextLimit(in: MacApplicationPort.shared)
    }

    static func userPreferences(in store: MacApplicationPort) -> String {
        value(for: MacProductSettingKeys.userPreferences, default: "", in: store)
    }

    static func setUserPreferences(_ value: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(value, for: MacProductSettingKeys.userPreferences, in: store)
    }

    nonisolated static func retrievalEnabled(in store: MacApplicationPort) -> Bool {
        value(for: MacProductSettingKeys.retrievalEnabled, default: true, in: store)
    }

    static func setRetrievalEnabled(_ enabled: Bool, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(enabled, for: MacProductSettingKeys.retrievalEnabled, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static func contextLimit(in store: MacApplicationPort) -> Int {
        max(16_384, value(for: MacProductSettingKeys.contextLimit, default: appleCoreDefaultContextWindowTokens, in: store))
    }

    static func setContextLimit(_ limit: Int, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(min(max(limit, 16_384), 2_000_000), for: MacProductSettingKeys.contextLimit, in: store)
    }

    static var sendShortcut: String {
        value(for: MacProductSettingKeys.sendShortcut, default: "enter", in: MacApplicationPort.shared)
    }

    static func setSendShortcut(_ shortcut: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        let normalized = shortcut == "cmd_enter" ? "cmd_enter" : "enter"
        set(normalized, for: MacProductSettingKeys.sendShortcut, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var defaultExecutionBackend: String {
        value(for: MacProductSettingKeys.defaultExecutionBackend, default: "nola", in: MacApplicationPort.shared)
    }

    static func setDefaultExecutionBackend(_ backend: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(backend.isEmpty ? "nola" : backend, for: MacProductSettingKeys.defaultExecutionBackend, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var defaultPermissionProfile: String {
        value(for: MacProductSettingKeys.defaultPermissionProfile, default: "cautious", in: MacApplicationPort.shared)
    }

    static func setDefaultPermissionProfile(_ profile: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        let normalized: String
        switch profile.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "cautious": normalized = "cautious"
        case "workspace_auto": normalized = "workspace_auto"
        case "allow_all": normalized = "allow_all"
        default: normalized = "cautious"
        }
        set(normalized, for: MacProductSettingKeys.defaultPermissionProfile, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var defaultReasoningEffort: String {
        value(for: MacProductSettingKeys.defaultReasoningEffort, default: "automatic", in: MacApplicationPort.shared)
    }

    static func setDefaultReasoningEffort(_ effort: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(effort.isEmpty ? "automatic" : effort, for: MacProductSettingKeys.defaultReasoningEffort, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var defaultResponseStyle: String {
        value(for: MacProductSettingKeys.defaultResponseStyle, default: "balanced", in: MacApplicationPort.shared)
    }

    static func setDefaultResponseStyle(_ style: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        let normalized = ["concise", "balanced", "detailed"].contains(style) ? style : "balanced"
        set(normalized, for: MacProductSettingKeys.defaultResponseStyle, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var hooksEnabled: Bool {
        value(for: MacProductSettingKeys.hooksEnabled, default: false, in: MacApplicationPort.shared)
    }

    static func setHooksEnabled(_ enabled: Bool, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(enabled, for: MacProductSettingKeys.hooksEnabled, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var pluginHooksEnabled: Bool {
        value(for: MacProductSettingKeys.pluginHooksEnabled, default: false, in: MacApplicationPort.shared)
    }

    static func setPluginHooksEnabled(_ enabled: Bool, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(enabled, for: MacProductSettingKeys.pluginHooksEnabled, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var externalAgentMcpBridgeEnabled: Bool {
        value(for: MacProductSettingKeys.externalAgentMcpBridgeEnabled, default: true, in: MacApplicationPort.shared)
    }

    static func setExternalAgentMcpBridgeEnabled(_ enabled: Bool, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(enabled, for: MacProductSettingKeys.externalAgentMcpBridgeEnabled, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var defaultWorkspacePath: String {
        value(for: MacProductSettingKeys.defaultWorkspacePath, default: "", in: MacApplicationPort.shared)
    }

    static func setDefaultWorkspacePath(_ path: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(path.trimmingCharacters(in: .whitespacesAndNewlines), for: MacProductSettingKeys.defaultWorkspacePath, in: store)
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    static var initialSection: String {
        value(for: MacProductSettingKeys.initialSection, default: "chat", in: MacApplicationPort.shared)
    }

    static func setInitialSection(_ section: String, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(section.isEmpty ? "chat" : section, for: MacProductSettingKeys.initialSection, in: store)
    }

    /// The models and effort chosen for one external agent. Core owns them, so
    /// Web, phones, Bots and the command line start from the same choice.
    nonisolated struct ExternalAgentDefaults: Codable, Sendable {
        var modelID: String?
        var enabledModelIDs: [String]?
        var reasoningEffort: String?

        private enum CodingKeys: String, CodingKey {
            case modelID = "default_model_id", enabledModelIDs = "enabled_model_ids", reasoningEffort = "default_reasoning_effort"
        }
    }

    nonisolated private struct AssistantDefaults: Decodable, Sendable {
        let externalAgents: [String: ExternalAgentDefaults]
        private enum CodingKeys: String, CodingKey { case externalAgents = "external_agents" }
    }

    private static var externalAgents: [String: ExternalAgentDefaults]?

    private static func externalAgentDefaults(for backendID: String) -> ExternalAgentDefaults? {
        if externalAgents == nil {
            do {
                let saved: AssistantDefaults = try MacApplicationPort.shared.executeCommand(AppleDynamicRPCCommand(type: "assistant_defaults"))
                externalAgents = saved.externalAgents
                moveExternalAgentsToCore(known: saved.externalAgents)
            } catch {
                Logger.shared.log(.error, "MacAssistantPreferences", "Failed to read external agent choices", metadata: ["error": error.localizedDescription])
            }
        }
        return externalAgents?[backendID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()]
    }

    /// Core keeps the default among the enabled models. Its answer replaces the
    /// local copy. An empty value clears that choice; a missing one keeps it.
    static func setExternalAgentDefaults(_ choice: ExternalAgentDefaults, for backendID: String) {
        let id = backendID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !id.isEmpty else { return }
        do {
            let saved: AssistantDefaults = try MacApplicationPort.shared.executeCommand(
                AppleDynamicRPCCommand(type: "assistant_defaults_set", ["external_agents": [id: choice]])
            )
            externalAgents = saved.externalAgents
        } catch {
            Logger.shared.log(.error, "MacAssistantPreferences", "Failed to save external agent choices", metadata: [
                "backend": id, "error": error.localizedDescription,
            ])
        }
        NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
    }

    /// Earlier versions kept these in UserDefaults. Hand them to Core once,
    /// unless something was already chosen there.
    private static func moveExternalAgentsToCore(known: [String: ExternalAgentDefaults]) {
        let defaults = UserDefaults.standard, prefix = "nola.mac.external_backend."
        for agent in NolaExternalAgent.all {
            let keys = ["model", "enabled_models", "reasoning_effort"].map { "\(prefix)\($0).\(agent.id)" }
            let choice = ExternalAgentDefaults(
                modelID: defaults.string(forKey: keys[0]), enabledModelIDs: defaults.stringArray(forKey: keys[1]),
                reasoningEffort: defaults.string(forKey: keys[2])
            )
            guard choice.modelID != nil || choice.enabledModelIDs != nil || choice.reasoningEffort != nil else { continue }
            if known[agent.id] == nil {
                guard let saved: AssistantDefaults = try? MacApplicationPort.shared.executeCommand(
                    AppleDynamicRPCCommand(type: "assistant_defaults_set", ["external_agents": [agent.id: choice]])
                ) else { continue }
                externalAgents = saved.externalAgents
            }
            for key in keys { defaults.removeObject(forKey: key) }
        }
    }

    static func enabledExternalModelIDs(for backendID: String) -> [String] {
        externalAgentDefaults(for: backendID)?.enabledModelIDs ?? []
    }

    static func preferredExternalModelID(for backendID: String) -> String? {
        externalAgentDefaults(for: backendID)?.modelID
    }

    static func preferredExternalReasoningEffort(for backendID: String) -> String? {
        externalAgentDefaults(for: backendID)?.reasoningEffort
    }

    nonisolated private final class Cache: @unchecked Sendable {
        private let lock = NSLock()
        private var entries: [String: String?] = [:]
        private var observer: NSObjectProtocol?

        init() {
            observer = NotificationCenter.default.addObserver(
                forName: .nolaMacPersistentDataDidChange,
                object: nil,
                queue: nil
            ) { [weak self] _ in
                self?.invalidateAll()
            }
        }

        deinit {
            if let observer { NotificationCenter.default.removeObserver(observer) }
        }

        func get(_ key: String) -> String?? {
            lock.lock()
            defer { lock.unlock() }
            return entries[key]
        }

        func set(_ valueJSON: String?, for key: String) {
            lock.lock()
            defer { lock.unlock() }
            entries[key] = valueJSON
        }

        func invalidateAll() {
            lock.lock()
            defer { lock.unlock() }
            entries.removeAll()
        }
    }

    nonisolated private static let sharedCache = Cache()

    static func invalidateCache() {
        sharedCache.invalidateAll()
        externalAgents = nil
    }

    nonisolated private static func value<Value: Codable>(
        for key: String,
        default defaultValue: Value,
        in store: MacApplicationPort
    ) -> Value {
        let isShared = store === MacApplicationPort.shared
        let rawJSON: String?
        if isShared, let cached = sharedCache.get(key) {
            rawJSON = cached
        } else {
            do {
                let setting = try store.productSetting(key: key)
                rawJSON = setting?.valueJSON
                if isShared {
                    sharedCache.set(rawJSON, for: key)
                }
            } catch {
                return defaultValue
            }
        }
        guard let rawJSON,
              let data = rawJSON.data(using: .utf8) else { return defaultValue }
        let decoder = JSONDecoder()
        if let decoded = try? decoder.decode(Setting<Value>.self, from: data),
           decoded.schemaVersion == 1 {
            return decoded.value
        }
        if let bare = try? decoder.decode(Value.self, from: data) {
            return bare
        }
        return defaultValue
    }

    private static func set<Value: Codable>(
        _ value: Value,
        for key: String,
        in store: MacApplicationPort
    ) {
        let valueJSON: String
        do {
            let data = try JSONEncoder().encode(Setting(schemaVersion: 1, value: value))
            guard let encoded = String(data: data, encoding: .utf8) else {
                Logger.shared.log(.error, "MacAssistantPreferences", "Failed to encode preference as UTF-8", metadata: ["key": key])
                return
            }
            valueJSON = encoded
        } catch {
            Logger.shared.log(.error, "MacAssistantPreferences", "Failed to encode preference", metadata: [
                "key": key,
                "error": error.localizedDescription,
            ])
            return
        }
        do {
            _ = try store.putProductSetting(
                key: key,
                valueJSON: valueJSON,
                updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
            )
            if store === MacApplicationPort.shared {
                sharedCache.set(valueJSON, for: key)
            }
        } catch {
            Logger.shared.log(.error, "MacAssistantPreferences", "Failed to persist preference", metadata: [
                "key": key,
                "error": error.localizedDescription,
            ])
        }
    }
}

struct MacCommandHook: Codable, Equatable, Identifiable, Sendable {
    var event: String
    var matcher: String = "*"
    var command: String
    var timeoutMs: Int = 10_000
    var failClosed: Bool = false

    var id: String { "\(event)|\(matcher)|\(command)" }

    enum CodingKeys: String, CodingKey {
        case event, matcher, command
        case timeoutMs = "timeout_ms"
        case failClosed = "fail_closed"
    }

    init(event: String, matcher: String = "*", command: String, timeoutMs: Int = 10_000, failClosed: Bool = false) {
        self.event = event
        self.matcher = matcher.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "*" : matcher.trimmingCharacters(in: .whitespacesAndNewlines)
        self.command = command.trimmingCharacters(in: .whitespacesAndNewlines)
        self.timeoutMs = min(max(timeoutMs, 500), 120_000)
        self.failClosed = failClosed
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        event = try c.decode(String.self, forKey: .event)
        matcher = (try c.decodeIfPresent(String.self, forKey: .matcher) ?? "*").trimmingCharacters(in: .whitespacesAndNewlines)
        if matcher.isEmpty { matcher = "*" }
        command = try c.decode(String.self, forKey: .command).trimmingCharacters(in: .whitespacesAndNewlines)
        timeoutMs = min(max(try c.decodeIfPresent(Int.self, forKey: .timeoutMs) ?? 10_000, 500), 120_000)
        failClosed = try c.decodeIfPresent(Bool.self, forKey: .failClosed) ?? false
    }
}

enum MacHooksStore {
    static let validEvents = ["PreToolUse", "PostToolUse", "SessionStart", "Stop"]

    static var hooksFileURL: URL {
        MacAppEnvironment.shared.runtimeHome
            .appendingPathComponent(".nola", isDirectory: true)
            .appendingPathComponent("hooks.json", isDirectory: false)
    }

    static func loadUserHooks() -> [MacCommandHook] {
        guard let data = try? Data(contentsOf: hooksFileURL) else { return [] }
        return (try? parseHooks(from: data)) ?? []
    }

    static func parseHooks(from data: Data) throws -> [MacCommandHook] {
        struct Wrapper: Decodable { let hooks: [MacCommandHook] }
        let decoded: [MacCommandHook]
        if let arr = try? JSONDecoder().decode([MacCommandHook].self, from: data) {
            decoded = arr
        } else if let wrapped = try? JSONDecoder().decode(Wrapper.self, from: data) {
            decoded = wrapped.hooks
        } else {
            throw NSError(domain: "MacHooksStore", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "Invalid hooks JSON: expected an array or {\"hooks\": [...]}"
            ])
        }
        return try validate(decoded)
    }

    static func validate(_ hooks: [MacCommandHook]) throws -> [MacCommandHook] {
        guard hooks.count <= 100 else {
            throw NSError(domain: "MacHooksStore", code: 2, userInfo: [
                NSLocalizedDescriptionKey: "Too many hooks (maximum 100)"
            ])
        }
        var out: [MacCommandHook] = []
        for h in hooks {
            guard validEvents.contains(h.event) else {
                throw NSError(domain: "MacHooksStore", code: 3, userInfo: [
                    NSLocalizedDescriptionKey: "Unsupported hook event: \(h.event)"
                ])
            }
            guard !h.command.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw NSError(domain: "MacHooksStore", code: 4, userInfo: [
                    NSLocalizedDescriptionKey: "Hook command must not be empty"
                ])
            }
            out.append(MacCommandHook(event: h.event, matcher: h.matcher, command: h.command, timeoutMs: h.timeoutMs, failClosed: h.failClosed))
        }
        return out
    }

    static func saveUserHooks(_ hooks: [MacCommandHook]) throws {
        let validated = try validate(hooks)
        let dir = hooksFileURL.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        var data = try encoder.encode(validated)
        data.append(0x0A)
        try data.write(to: hooksFileURL, options: .atomic)
    }

    static func importUserHooks(from data: Data) throws -> [MacCommandHook] {
        let imported = try parseHooks(from: data)
        var merged = loadUserHooks()
        for h in imported where !merged.contains(where: { $0.event == h.event && $0.matcher == h.matcher && $0.command == h.command }) {
            merged.append(h)
        }
        try saveUserHooks(merged)
        return merged
    }
}

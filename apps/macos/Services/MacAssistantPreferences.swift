// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Defines the single global storage contract for macOS assistant preferences.

import Foundation

struct MacStructuredMemoryRecord: Codable, Equatable, Identifiable {
    let id: String
    var namespace: String
    var scope: String
    var kind: String
    var content: String
    var confidence: Double
    var provenanceKind: String
    var sourceReference: String?
    var observedAt: Date?
    var createdAt: Date
    var updatedAt: Date
    var retention: String
    var expiresAt: Date?
    var supersedes: [String]
    var tags: [String]
    var contentHash: String?
    var previousVersionID: String?
}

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
    static let autoCompactTriggerPercent = "assistant.auto_compact_trigger_percent"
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
        defaultWorkspacePath,
        initialSection,
        hiddenBuiltInSkills,
        promptTemplates,
        defaultPromptTemplate,
        connectedHostConfiguration,
    ]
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

    static var autoCompactTriggerPercent: Int {
        min(max(value(for: MacProductSettingKeys.autoCompactTriggerPercent, default: 85, in: MacApplicationPort.shared), 50), 92)
    }

    static func setAutoCompactTriggerPercent(_ percent: Int, in store: MacApplicationPort = MacApplicationPort.shared) {
        set(min(max(percent, 50), 92), for: MacProductSettingKeys.autoCompactTriggerPercent, in: store)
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

    nonisolated private final class Cache: @unchecked Sendable {
        private let lock = NSLock()
        private var entries: [String: String?] = [:]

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
    }

    nonisolated private static let sharedCache = Cache()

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
              let data = rawJSON.data(using: .utf8),
              let decoded = try? JSONDecoder().decode(Setting<Value>.self, from: data),
              decoded.schemaVersion == 1 else { return defaultValue }
        return decoded.value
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

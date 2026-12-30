// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Shared Core subagent & tiered model routing config and product-setting bridge for macOS and iOS.

import Foundation

nonisolated public struct SubagentRoutingConfig: Codable, Equatable, Sendable {
    public static let settingKey = "chat.subagent_routing"

    public var defaultSubagentModel: String?
    public var fastModel: String?
    public var strongModel: String?

    public init(
        defaultSubagentModel: String? = nil,
        fastModel: String? = nil,
        strongModel: String? = nil
    ) {
        self.defaultSubagentModel = Self.normalizedSlot(defaultSubagentModel)
        self.fastModel = Self.normalizedSlot(fastModel)
        self.strongModel = Self.normalizedSlot(strongModel)
    }

    public static func normalizedSlot(_ raw: String?) -> String? {
        guard let trimmed = raw?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }

    public var normalized: SubagentRoutingConfig {
        SubagentRoutingConfig(
            defaultSubagentModel: defaultSubagentModel,
            fastModel: fastModel,
            strongModel: strongModel
        )
    }

    public var hasAnyConfiguredSlot: Bool {
        defaultSubagentModel != nil || fastModel != nil || strongModel != nil
    }

    public var configuredSlotCount: Int {
        [defaultSubagentModel, fastModel, strongModel].compactMap { $0 }.count
    }

    enum CodingKeys: String, CodingKey, CaseIterable, Sendable {
        case defaultSubagentModel = "default_subagent_model"
        case fastModel = "fast_model"
        case strongModel = "strong_model"
    }

    private enum LegacyCodingKeys: String, CodingKey {
        case defaultSubagentModel
        case fastModel
        case strongModel
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let legacy = try decoder.container(keyedBy: LegacyCodingKeys.self)
        let rawDefault = try container.decodeIfPresent(String.self, forKey: .defaultSubagentModel)
            ?? legacy.decodeIfPresent(String.self, forKey: .defaultSubagentModel)
        let rawFast = try container.decodeIfPresent(String.self, forKey: .fastModel)
            ?? legacy.decodeIfPresent(String.self, forKey: .fastModel)
        let rawStrong = try container.decodeIfPresent(String.self, forKey: .strongModel)
            ?? legacy.decodeIfPresent(String.self, forKey: .strongModel)
        self.defaultSubagentModel = Self.normalizedSlot(rawDefault)
        self.fastModel = Self.normalizedSlot(rawFast)
        self.strongModel = Self.normalizedSlot(rawStrong)
    }

    public func encode(to encoder: Encoder) throws {
        try Update(config: self, slots: Set(CodingKeys.allCases)).encode(to: encoder)
    }

    // Core merges the supplied slots in one transaction. Omitted keys preserve
    // another editor’s changes, while an explicit null restores chat inheritance.
    nonisolated struct Update: Encodable, Sendable {
        let config: SubagentRoutingConfig
        let slots: Set<CodingKeys>

        func encode(to encoder: Encoder) throws {
            var container = encoder.container(keyedBy: CodingKeys.self)
            let clean = config.normalized
            for slot in slots {
                switch slot {
                case .defaultSubagentModel: try container.encode(clean.defaultSubagentModel, forKey: slot)
                case .fastModel: try container.encode(clean.fastModel, forKey: slot)
                case .strongModel: try container.encode(clean.strongModel, forKey: slot)
                }
            }
        }
    }
}

nonisolated public func appleTaskRoutingPillText(
    executionBackend: String?,
    resolvedModel: String?
) -> String? {
    let backendID = executionBackend?.trimmingCharacters(in: .whitespacesAndNewlines)
    let backend = backendID.map { NolaExternalAgent.find($0)?.name ?? $0 }
    let model = resolvedModel?.trimmingCharacters(in: .whitespacesAndNewlines)
    var parts: [String] = []
    if let backend, !backend.isEmpty {
        parts.append(backend)
    }
    if let model, !model.isEmpty {
        let isDuplicate = backend.map { $0.caseInsensitiveCompare(model) == .orderedSame } ?? false
        if !isDuplicate {
            parts.append(model)
        }
    }
    return parts.isEmpty ? nil : parts.joined(separator: " · ")
}

nonisolated extension AppleApplicationCommandExecutor {
    func loadSubagentRoutingConfig() throws -> SubagentRoutingConfig {
        guard let setting = try productSetting(key: SubagentRoutingConfig.settingKey) else {
            return SubagentRoutingConfig()
        }
        let trimmed = setting.valueJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "null" else {
            return SubagentRoutingConfig()
        }
        return try JSONDecoder().decode(SubagentRoutingConfig.self, from: Data(trimmed.utf8))
    }

    @discardableResult
    func saveSubagentRoutingConfig(
        _ config: SubagentRoutingConfig,
        slots: Set<SubagentRoutingConfig.CodingKeys> = Set(SubagentRoutingConfig.CodingKeys.allCases),
        updatedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)
    ) throws -> AppleCanonicalProductSetting {
        let data = try JSONEncoder().encode(SubagentRoutingConfig.Update(config: config, slots: slots))
        let valueJSON = String(decoding: data, as: UTF8.self)
        return try putProductSetting(
            key: SubagentRoutingConfig.settingKey,
            valueJSON: valueJSON,
            updatedAtMs: updatedAtMs
        )
    }

    func loadMediaModelSlot(key: String, field: String) throws -> String? {
        guard let setting = try productSetting(key: key) else { return nil }
        let trimmed = setting.valueJSON.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, trimmed != "null", let data = trimmed.data(using: .utf8) else { return nil }
        if let raw = try? JSONDecoder().decode(String.self, from: data) {
            return SubagentRoutingConfig.normalizedSlot(raw)
        }
        if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
           let val = obj[field] as? String {
            return SubagentRoutingConfig.normalizedSlot(val)
        }
        return nil
    }

    func loadDefaultImageModel() throws -> String? {
        try loadMediaModelSlot(key: "chat.default_image_model", field: "default_image_model")
    }

    func loadDefaultVideoModel() throws -> String? {
        try loadMediaModelSlot(key: "chat.default_video_model", field: "default_video_model")
    }

    @discardableResult
    func saveDefaultImageModel(
        _ value: String?,
        updatedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)
    ) throws -> AppleCanonicalProductSetting {
        let payload: [String: Any] = ["default_image_model": SubagentRoutingConfig.normalizedSlot(value) ?? NSNull()]
        let data = try JSONSerialization.data(withJSONObject: payload)
        return try putProductSetting(
            key: "chat.default_image_model",
            valueJSON: String(decoding: data, as: UTF8.self),
            updatedAtMs: updatedAtMs
        )
    }

    @discardableResult
    func saveDefaultVideoModel(
        _ value: String?,
        updatedAtMs: Int64 = Int64(Date().timeIntervalSince1970 * 1_000)
    ) throws -> AppleCanonicalProductSetting {
        let payload: [String: Any] = ["default_video_model": SubagentRoutingConfig.normalizedSlot(value) ?? NSNull()]
        let data = try JSONSerialization.data(withJSONObject: payload)
        return try putProductSetting(
            key: "chat.default_video_model",
            valueJSON: String(decoding: data, as: UTF8.self),
            updatedAtMs: updatedAtMs
        )
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// View of a single Core setting. The revision belongs to the value actually
/// displayed, including absence. Never obtain a fresh revision just to save
/// an edit that was made against an older value.
nonisolated struct AppleDirectoryPreference<Value: Codable & Sendable>: Sendable {
    struct Snapshot: Sendable {
        let value: Value
        let revision: Int64?
    }

    private struct Wrapped: Codable {
        let schemaVersion: Int
        let value: Value
    }

    let key: String
    let fallback: Value

    private func decode(_ stored: AppleCanonicalProductSetting) throws -> Snapshot {
        let data = Data(stored.valueJSON.utf8)
        let decoder = JSONDecoder()
        if let wrapped = try? decoder.decode(Wrapped.self, from: data) {
            guard wrapped.schemaVersion == 1 else { throw CocoaError(.coderReadCorrupt) }
            return Snapshot(value: wrapped.value, revision: stored.revision)
        }
        return try Snapshot(value: decoder.decode(Value.self, from: data), revision: stored.revision)
    }

    func read(from store: any AppleApplicationCommandExecutor) throws -> Snapshot {
        guard let current = try store.productSetting(key: key) else {
            return Snapshot(value: fallback, revision: nil)
        }
        return try decode(current)
    }

    func save(_ value: Value, replacing original: Snapshot, in store: any AppleApplicationCommandExecutor) throws -> Snapshot {
        let encoded = try JSONEncoder().encode(value)
        let stored = try store.putProductSettingChecked(
            key: key, valueJSON: String(decoding: encoded, as: UTF8.self),
            expectedRevision: original.revision, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000)
        )
        return try decode(stored)
    }
}

nonisolated enum AppleDirectoryPreferences {
    static let days = AppleDirectoryPreference(key: "conversations.auto_archive_days", fallback: CorePresentationPolicy.autoArchiveDefault)
    static let grouped = AppleDirectoryPreference(key: "conversations.group_by_workspace", fallback: false)
    static let order = AppleDirectoryPreference(key: "conversations.workspace_order", fallback: [String]())
    static let compaction = AppleDirectoryPreference(key: "assistant.auto_compact_trigger_percent", fallback: CorePresentationPolicy.autoCompactDefault)
}

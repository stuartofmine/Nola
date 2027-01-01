// SPDX-License-Identifier: AGPL-3.0-only
// Presentation facts for the Host-owned chat model resolver; no selection policy.
import Foundation

@MainActor
struct MacChatModelCatalog {
    struct Entry {
        let option: MacChatModelOption
        let candidate: MacChatModelCandidate
        let sourceName: String
        var executionCapabilityStatus: MacModelExecutionCapabilityStatus? = nil
    }
    let entries: [Entry]
    var candidates: [MacChatModelCandidate] { entries.map(\.candidate) }

    nonisolated static func fetchProfiles(application: MacApplicationPort = .shared) throws -> [MacCanonicalModelProfile] {
        try application.prepare()
        return try application.listModelProfiles()
    }

    static func load(application: MacApplicationPort = .shared) throws -> Self {
        let profiles = try fetchProfiles(application: application)
        return try build(from: profiles, application: application)
    }

    static func build(from profiles: [MacCanonicalModelProfile], application: MacApplicationPort = .shared) throws -> Self {
        let remote = MacAppleChatConfigurationStore(applicationPort: application)
        let endpoints = try remote.endpointSnapshot(from: profiles, includeCredentials: false).endpoints
        let configuredModels = remote.configuredModels(from: profiles)
        let automaticOrder = configuredModels.map(\.profileID)
        let onlyMedia = Set(profiles.filter { $0.onlyMedia == true }.map(\.id))
        let capabilityStatuses = Dictionary(uniqueKeysWithValues: configuredModels.map {
            ($0.profileID, $0.executionCapabilityStatus)
        })
        var entries = endpoints.flatMap { endpoint in
            let normalizedSource = Self.normalizedSourceName(endpoint.name)
            return endpoint.models.map { model in
                Entry(option: MacChatModelOption(source: .configured, modelID: model.modelName,
                    displayName: Self.formattedDisplayName(modelName: model.displayName, sourceName: normalizedSource),
                    configurationID: model.id),
                    candidate: MacChatModelCandidate(profileID: model.id,
                        allowedForChat: model.capabilities.contains(.chat) && !onlyMedia.contains(model.id),
                        availability: endpoint.isEnabled && model.isEnabled ? .available : .disabled),
                    sourceName: normalizedSource,
                    executionCapabilityStatus: capabilityStatuses[model.id])
            }
        }
        let existingIDs = Set(entries.map { $0.candidate.profileID })
        entries += configuredModels.filter { !existingIDs.contains($0.profileID) }.map { model in
            let normalizedSource = Self.normalizedSourceName(model.endpointName)
            return Entry(option: MacChatModelOption(source: .configured, modelID: model.modelName,
                displayName: Self.formattedDisplayName(modelName: model.displayName, sourceName: normalizedSource),
                configurationID: model.profileID),
                candidate: MacChatModelCandidate(profileID: model.profileID,
                    allowedForChat: model.capabilities.contains(.chat) && !onlyMedia.contains(model.profileID), availability: .available),
                sourceName: normalizedSource, executionCapabilityStatus: model.executionCapabilityStatus)
        }
        let automaticRank = Dictionary(
            automaticOrder.enumerated().map { ($1, $0) },
            uniquingKeysWith: { first, _ in first }
        )
        entries.sort {
            (automaticRank[$0.candidate.profileID] ?? Int.max)
                < (automaticRank[$1.candidate.profileID] ?? Int.max)
        }
        let local = application === MacApplicationPort.shared
            ? MacLocalModelConfigurationStore.shared
            : MacLocalModelConfigurationStore(applicationPort: application)
        let stored = Dictionary(uniqueKeysWithValues: profiles.map { ($0.id, $0) })
        entries += MacLocalModelProfile.available.map { profile in
            Entry(option: MacChatModelOption(source: .local, modelID: profile.id,
                displayName: profile.displayName),
                candidate: MacChatModelCandidate(profileID: profile.id,
                    availability: stored[profile.id]?.enabled == false ? .disabled
                        : (local.isReady(profile) ? .available : .notInstalled)),
                sourceName: String(localized: "This Mac"))
        }
        let known = Set(entries.map { $0.candidate.profileID })
        entries += profiles.filter { !known.contains($0.id) && $0.deletedAtMs == nil }.map { profile in
            Entry(option: MacChatModelOption(source: .local, modelID: profile.id,
                displayName: profile.displayName),
                candidate: MacChatModelCandidate(profileID: profile.id, availability: .unsupportedRuntime),
                sourceName: profile.provider)
        }
        return Self(entries: entries)
    }

    private static func normalizedSourceName(_ raw: String) -> String {
        let stripped = raw
            .replacingOccurrences(of: " (Sign in with ChatGPT)", with: "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return stripped.isEmpty ? raw : stripped
    }

    private static func formattedDisplayName(modelName: String, sourceName: String) -> String {
        let normalized = normalizedSourceName(sourceName)
        if normalized.caseInsensitiveCompare("ChatGPT") == .orderedSame {
            return modelName
        }
        return "\(modelName) · \(normalized)"
    }
}

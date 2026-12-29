// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ContextManager logic in the iOS service layer.
// - Interfaces:
//   - PromptSegment
//   - UserMCPServer
//   - UserUploadedContextItem
//   - ChatMemoryProfile
//   - ChatMemoryProfileStoreError
//   - ChatMemoryProfileStore
//   - CanonicalChatMemoryProfileStore
//   - ConversationContextUsage
// - APIs:
//   - none
//
//
//  ContextManager.swift
//  Nola
//

import Foundation

nonisolated public struct PromptSegment { public let role, content: String }

nonisolated public struct UserMCPServer: Codable, Equatable, Identifiable, Sendable {
    public var id: UUID
    public var name, endpoint, description: String
    public var enabled: Bool
    public var serverID, availability, protocolVersion: String?
    public var tools, resources, resourceTemplates, prompts: [String]?

    public init(id: UUID = UUID(), name: String, endpoint: String, description: String = "", enabled: Bool = true,
                serverID: String? = nil, availability: String? = nil, protocolVersion: String? = nil,
                tools: [String]? = nil, resources: [String]? = nil, resourceTemplates: [String]? = nil, prompts: [String]? = nil) {
        self.id = id; self.name = name; self.endpoint = endpoint; self.description = description; self.enabled = enabled
        self.serverID = serverID; self.availability = availability; self.protocolVersion = protocolVersion
        self.tools = tools; self.resources = resources; self.resourceTemplates = resourceTemplates; self.prompts = prompts
    }
}

nonisolated public struct UserUploadedContextItem: Codable, Equatable, Identifiable, Sendable {
    public var id: UUID
    public var name, content, description: String
    public var enabled: Bool
    public var version, packageReference: String?
    public var requiredTools, validationSteps: [String]?

    fileprivate enum CodingKeys: String, CodingKey, CaseIterable {
        case id, name, content, description, enabled, version, requiredTools, validationSteps, packageReference
    }

    public init(id: UUID = UUID(), name: String, content: String, description: String = "", enabled: Bool = true,
                version: String? = nil, requiredTools: [String]? = nil, validationSteps: [String]? = nil, packageReference: String? = nil) {
        self.id = id; self.name = name; self.content = content; self.description = description; self.enabled = enabled
        self.version = version; self.requiredTools = requiredTools; self.validationSteps = validationSteps; self.packageReference = packageReference
    }
}

nonisolated public enum ChatMemoryNamespace: String, Codable, Equatable { case longTerm = "long_term", userPreferences = "user_preferences" }
nonisolated public enum ChatMemoryRecordKind: String, Codable, Equatable { case semantic, procedural }
nonisolated public enum ChatMemoryRetention: String, Codable, Equatable { case durable, session, ephemeral }

nonisolated public struct ChatMemoryProvenance: Codable, Equatable {
    public var source: String
    public var sourceID, model, route: String?
    public var conversationID, messageID: UUID?
    public init(source: String, sourceID: String? = nil, conversationID: UUID? = nil, messageID: UUID? = nil, model: String? = nil, route: String? = nil) {
        self.source = source; self.sourceID = sourceID; self.conversationID = conversationID; self.messageID = messageID; self.model = model; self.route = route
    }
}

nonisolated public struct ChatMemoryRecord: Codable, Equatable, Identifiable {
    public var id, text: String
    public var owner: CoreMemoryOwner
    public var namespace: ChatMemoryNamespace
    public var kind: ChatMemoryRecordKind
    public var confidence: Double?
    public var provenance: ChatMemoryProvenance
    public var observedAt: Date?
    public var retention: ChatMemoryRetention
    public var supersedes: [String]
    public var sensitivity: String?

    public init(id: String, owner: CoreMemoryOwner = .localProfile, namespace: ChatMemoryNamespace, kind: ChatMemoryRecordKind, text: String,
                confidence: Double? = nil, provenance: ChatMemoryProvenance, observedAt: Date? = nil,
                retention: ChatMemoryRetention = .durable, supersedes: [String] = [], sensitivity: String? = nil) {
        self.id = id; self.owner = owner; self.namespace = namespace; self.kind = kind; self.text = text; self.confidence = confidence
        self.provenance = provenance; self.observedAt = observedAt; self.retention = retention; self.supersedes = supersedes; self.sensitivity = sensitivity
    }
}

nonisolated public struct ChatMemoryProfile: Codable, Equatable {
    var canonicalMemorySnapshot: [IOSCanonicalMemoryRecord]? = []
    var uploadedDocumentRevision: Int64?
    var uploadedDocumentsReadable = false
    public var longTermMemory, userPreferences: String
    public var memoryRecords: [ChatMemoryRecord]
    public var mcpServers: [UserMCPServer]
    public var uploadedSkills, uploadedDocuments: [UserUploadedContextItem]

    public init(longTermMemory: String = "", userPreferences: String = "", memoryRecords: [ChatMemoryRecord] = [],
                mcpServers: [UserMCPServer] = [], uploadedSkills: [UserUploadedContextItem] = [], uploadedDocuments: [UserUploadedContextItem] = []) {
        self.longTermMemory = longTermMemory; self.userPreferences = userPreferences
        self.memoryRecords = Self.normalizedRecords(memoryRecords)
        self.mcpServers = mcpServers; self.uploadedSkills = uploadedSkills; self.uploadedDocuments = uploadedDocuments
    }

    public static let empty = ChatMemoryProfile()
    private enum CodingKeys: String, CodingKey { case longTermMemory, userPreferences, memoryRecords, mcpServers, uploadedSkills, uploadedDocuments }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        longTermMemory = try c.decode(String.self, forKey: .longTermMemory); userPreferences = try c.decode(String.self, forKey: .userPreferences)
        memoryRecords = Self.normalizedRecords(try c.decode([ChatMemoryRecord].self, forKey: .memoryRecords))
        mcpServers = try c.decode([UserMCPServer].self, forKey: .mcpServers)
        uploadedSkills = try c.decode([UserUploadedContextItem].self, forKey: .uploadedSkills)
        uploadedDocuments = try c.decode([UserUploadedContextItem].self, forKey: .uploadedDocuments)
    }

    public var activeMemoryRecords: [ChatMemoryRecord] {
        let superseded = Set(memoryRecords.flatMap(\.supersedes))
        return memoryRecords.filter { !superseded.contains($0.id) }
    }

    private func withMetadataPreserved(_ result: ChatMemoryProfile) -> ChatMemoryProfile {
        var copy = result
        copy.canonicalMemorySnapshot = canonicalMemorySnapshot
        copy.uploadedDocumentRevision = uploadedDocumentRevision
        copy.uploadedDocumentsReadable = uploadedDocumentsReadable
        return copy
    }

    public func addingMemory(longTerm additions: [String], preferences preferenceAdditions: [String], provenance: ChatMemoryProvenance, observedAt: Date) -> ChatMemoryProfile {
        var records = memoryRecords, recordKeys = Set(records.map(Self.logicalKey))
        func append(_ values: [String], namespace: ChatMemoryNamespace, kind: ChatMemoryRecordKind, confidence: Double) {
            for value in values {
                let text = value.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !text.isEmpty, recordKeys.insert(Self.logicalKey(namespace: namespace, kind: kind, text: text)).inserted else { continue }
                records.append(ChatMemoryRecord(id: "memory:\(UUID().uuidString)", namespace: namespace, kind: kind, text: text, confidence: confidence, provenance: provenance, observedAt: observedAt, retention: .durable))
            }
        }
        append(additions, namespace: .longTerm, kind: .semantic, confidence: 0.76)
        append(preferenceAdditions, namespace: .userPreferences, kind: .procedural, confidence: 0.8)
        return withMetadataPreserved(ChatMemoryProfile(
            longTermMemory: Self.mergedMemoryText(existing: longTermMemory, additions: additions),
            userPreferences: Self.mergedMemoryText(existing: userPreferences, additions: preferenceAdditions),
            memoryRecords: records, mcpServers: mcpServers, uploadedSkills: uploadedSkills, uploadedDocuments: uploadedDocuments
        ))
    }

    public func replacingMemoryText(longTermMemory newLongTermMemory: String, userPreferences newUserPreferences: String,
                                    mcpServers: [UserMCPServer], uploadedSkills: [UserUploadedContextItem], uploadedDocuments: [UserUploadedContextItem],
                                    provenance: ChatMemoryProvenance, observedAt: Date) -> ChatMemoryProfile {
        var reconciled: [ChatMemoryRecord] = []
        func append(_ value: String, namespace: ChatMemoryNamespace, kind: ChatMemoryRecordKind) {
            var lines = Self.memoryLines(value)
            // An entry can have several lines. It stays one record while all of them are still there.
            for record in memoryRecords where record.namespace == namespace {
                var remaining = lines
                let parts = Self.memoryLines(record.text)
                guard !parts.isEmpty, parts.allSatisfy({ part in
                    guard let index = remaining.firstIndex(of: part) else { return false }
                    remaining.remove(at: index)
                    return true
                }) else { continue }
                lines = remaining
                reconciled.append(record)
            }
            for text in lines {
                reconciled.append(ChatMemoryRecord(id: "memory:\(UUID().uuidString)", namespace: namespace, kind: kind, text: text, confidence: nil, provenance: provenance, observedAt: observedAt, retention: .durable))
            }
        }
        append(newLongTermMemory, namespace: .longTerm, kind: .semantic)
        append(newUserPreferences, namespace: .userPreferences, kind: .procedural)
        return withMetadataPreserved(ChatMemoryProfile(
            longTermMemory: newLongTermMemory, userPreferences: newUserPreferences, memoryRecords: reconciled,
            mcpServers: mcpServers, uploadedSkills: uploadedSkills, uploadedDocuments: uploadedDocuments
        ))
    }

    private static func normalizedRecords(_ existing: [ChatMemoryRecord]) -> [ChatMemoryRecord] {
        var records: [ChatMemoryRecord] = [], keys = Set<String>()
        for record in existing {
            let text = record.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !record.id.isEmpty, !text.isEmpty, keys.insert(logicalKey(namespace: record.namespace, kind: record.kind, text: text)).inserted else { continue }
            var normalized = record
            normalized.text = text
            normalized.confidence = normalized.confidence.flatMap { $0.isFinite ? min(1, max(0, $0)) : nil }
            normalized.supersedes = Array(Set(normalized.supersedes.filter { !$0.isEmpty })).sorted()
            records.append(normalized)
        }
        return records
    }

    private static func memoryLines(_ value: String) -> [String] {
        value.split(separator: "\n", omittingEmptySubsequences: true).map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
    }

    private static func logicalKey(_ record: ChatMemoryRecord) -> String { logicalKey(namespace: record.namespace, kind: record.kind, text: record.text) }
    private static func logicalKey(namespace: ChatMemoryNamespace, kind: ChatMemoryRecordKind, text: String) -> String {
        "\(namespace.rawValue)|\(kind.rawValue)|\(text.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())"
    }

    private static func mergedMemoryText(existing: String, additions: [String]) -> String {
        var lines = memoryLines(existing), seen = Set(lines.map { $0.lowercased() })
        for addition in additions {
            let normalized = addition.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !normalized.isEmpty, seen.insert(normalized.lowercased()).inserted else { continue }
            lines.append(normalized)
        }
        return lines.joined(separator: "\n")
    }
}

nonisolated public enum ChatMemoryProfileStoreError: LocalizedError {
    case textTooLong(field: String, maxCharacters: Int)
    public var errorDescription: String? {
        switch self {
        case .textTooLong(let field, let maxCharacters):
            String(format: NSLocalizedString("context.error.text_too_long", value: "%@ cannot exceed %d characters.", comment: "Context memory field length limit error"), field, maxCharacters)
        }
    }
}

nonisolated public protocol ChatMemoryProfileStore: AnyObject {
    func loadProfile() -> ChatMemoryProfile
    @discardableResult
    func saveMemoryText(longTermMemory: String, userPreferences: String, expected: ChatMemoryProfile) throws -> ChatMemoryProfile
    @discardableResult
    func saveUploadedDocuments(_ items: [UserUploadedContextItem], expected: ChatMemoryProfile) throws -> ChatMemoryProfile
}

nonisolated protocol ChatSkillEditingStore: AnyObject, Sendable {
    func loadSkillEditor(id: UUID) throws -> AppleCanonicalSkillEditor
    func saveSkill(_ item: UserUploadedContextItem, expected: AppleCanonicalSkillEditor?) throws -> AppleCanonicalSkillEditor
    func setSkillEnabled(_ enabled: Bool, expected: AppleCanonicalSkillEditor) throws -> AppleCanonicalSkillEditor
    func deleteSkill(expected: AppleCanonicalSkillEditor) throws -> Bool
}

nonisolated struct ChatCapabilityLibrarySnapshot: Sendable {
    let uploadedSkills: [UserUploadedContextItem]
    let mcpServers: [UserMCPServer]
    /// Core's translations of built-in summaries, for display only.
    var shownSkillSummaries: [UUID: String] = [:]

    func skillSummary(_ item: UserUploadedContextItem) -> String {
        shownSkillSummaries[item.id] ?? item.description
    }

    static let empty = ChatCapabilityLibrarySnapshot(uploadedSkills: [], mcpServers: [])
}

nonisolated protocol ChatCapabilityLibraryStore: AnyObject, Sendable {
    func loadCapabilityLibrary() throws -> ChatCapabilityLibrarySnapshot
}

nonisolated protocol ChatMCPEditingStore: AnyObject, Sendable {
    func loadMCPEditor(id: UUID) throws -> IOSCanonicalMCPServer
    func saveMCP(_ item: UserMCPServer, expected: IOSCanonicalMCPServer?) throws -> IOSCanonicalMCPServer
    func setMCPEnabled(_ enabled: Bool, expected: IOSCanonicalMCPServer) throws -> IOSCanonicalMCPServer
    func deleteMCP(expected: IOSCanonicalMCPServer) throws -> Bool
}

nonisolated public final class CanonicalChatMemoryProfileStore: ChatMemoryProfileStore, ChatSkillEditingStore, ChatMCPEditingStore, ChatCapabilityLibraryStore, @unchecked Sendable {
    private struct StoredDocument: Decodable {
        let item: UserUploadedContextItem
        init(from decoder: Decoder) throws {
            _ = try AgentCoreResourceStrictDecoding.fields(decoder, allowed: Set(UserUploadedContextItem.CodingKeys.allCases.map(\.rawValue)))
            item = try UserUploadedContextItem(from: decoder)
        }
    }

    private let queue: DispatchQueue
    private let uploadedDocumentsKey = "assistant.uploaded_documents"
    private let maxCharacters = 6_000
    private let applicationRuntime: IOSApplicationRuntime

    public convenience init() {
        guard let store = IOSApplicationRuntime.shared else { preconditionFailure("Nola Application runtime is unavailable") }
        self.init(applicationRuntime: store)
    }

    init(applicationRuntime: IOSApplicationRuntime) {
        self.queue = DispatchQueue(label: "com.nola.chat.memoryProfile")
        self.applicationRuntime = applicationRuntime
    }

    public func loadProfile() -> ChatMemoryProfile {
        queue.sync {
            canonicalProjection()
        }
    }

    func loadCapabilityLibrary() throws -> ChatCapabilityLibrarySnapshot {
        try queue.sync {
            var shownSummaries: [UUID: String] = [:]
            let skills = try applicationRuntime.listSkills().compactMap { record -> UserUploadedContextItem? in
                if let item = record.uploadedContextItem {
                    if record.localized != nil { shownSummaries[item.id] = record.displaySummary }
                    return item
                }
                if record.source == .builtIn {
                    return nil
                }
                throw IOSApplicationRuntimeError.rejected("Cannot decode Skill: \(record.id)")
            }
            let servers = try applicationRuntime.listMCPServers().map { record in
                guard let item = record.userMCPServer else {
                    throw IOSApplicationRuntimeError.rejected("Cannot decode MCP configuration: \(record.id)")
                }
                return item
            }
            return ChatCapabilityLibrarySnapshot(uploadedSkills: skills, mcpServers: servers, shownSkillSummaries: shownSummaries)
        }
    }

    func loadMCPEditor(id: UUID) throws -> IOSCanonicalMCPServer {
        try queue.sync {
            guard let record = try applicationRuntime.listMCPServers().first(where: { $0.id == id.uuidString.lowercased() }) else {
                throw IOSApplicationRuntimeError.rejected("MCP server is missing or deleted")
            }
            return record
        }
    }

    @discardableResult
    func saveMCP(_ item: UserMCPServer, expected: IOSCanonicalMCPServer?) throws -> IOSCanonicalMCPServer {
        try queue.sync {
            guard !item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  let url = URL(string: item.endpoint), ["http", "https"].contains(url.scheme?.lowercased() ?? ""),
                  url.host != nil, let proposed = item.canonicalMCPServer else {
                throw IOSApplicationRuntimeError.rejected("Invalid MCP server configuration")
            }
            guard let expected else { return try applicationRuntime.createMCPServer(proposed) }
            guard var configuration = try JSONSerialization.jsonObject(with: Data(expected.configurationJSON.utf8)) as? [String: Any] else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            configuration["name"] = item.name
            configuration["url"] = item.endpoint
            configuration["endpoint"] = item.endpoint
            configuration["description"] = item.description
            configuration["enabled"] = expected.enabled
            let data = try JSONSerialization.data(withJSONObject: configuration, options: [.sortedKeys])
            let input = IOSCanonicalMCPServer(id: proposed.id, displayName: item.name, enabled: expected.enabled,
                configurationJSON: String(decoding: data, as: UTF8.self), revision: expected.revision,
                createdAtMs: expected.createdAtMs, updatedAtMs: proposed.updatedAtMs, deletedAtMs: nil)
            return try applicationRuntime.configureMCPServer(input, expected: expected)
        }
    }

    @discardableResult
    func setMCPEnabled(_ enabled: Bool, expected: IOSCanonicalMCPServer) throws -> IOSCanonicalMCPServer {
        try queue.sync {
            let input = IOSCanonicalMCPServer(id: expected.id, displayName: expected.displayName, enabled: enabled,
                configurationJSON: expected.configurationJSON, revision: expected.revision,
                createdAtMs: expected.createdAtMs, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000), deletedAtMs: nil)
            return try applicationRuntime.configureMCPServer(input, expected: expected)
        }
    }

    @discardableResult
    func deleteMCP(expected: IOSCanonicalMCPServer) throws -> Bool {
        try queue.sync {
            try applicationRuntime.deleteMCPServer(expected: expected, deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
        }
    }

    func loadSkillEditor(id: UUID) throws -> AppleCanonicalSkillEditor {
        try queue.sync {
            guard let snapshot = try applicationRuntime.skillEditor(id: id.uuidString.lowercased()),
                  snapshot.record.deletedAtMs == nil else {
                throw IOSApplicationRuntimeError.rejected("Skill is missing or deleted")
            }
            return snapshot
        }
    }

    @discardableResult
    func saveSkill(_ item: UserUploadedContextItem, expected: AppleCanonicalSkillEditor?) throws -> AppleCanonicalSkillEditor {
        try queue.sync {
            guard !item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                  !item.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
                throw IOSApplicationRuntimeError.rejected("Skill name and instructions are required")
            }
            let limit = IOSGitHubSkillPackages.sourceURL(reference: expected?.record.instructionsRef) == nil ? maxCharacters * 8 : 200_000
            guard item.content.count <= limit else {
                throw ChatMemoryProfileStoreError.textTooLong(field: "Skill", maxCharacters: limit)
            }
            let proposed = item.canonicalSkill
            guard let expected else { return try applicationRuntime.createUserSkill(proposed) }
            let current = expected.record
            let input = AppleCanonicalSkill(
                id: proposed.id, source: current.source,
                version: proposed.instructionsText == current.instructionsText ? current.version : UUID().uuidString,
                displayName: proposed.displayName, summary: proposed.summary, category: current.category,
                instructionsRef: current.instructionsRef,
                instructionsText: proposed.instructionsText, requiredTools: current.requiredTools,
                defaultMode: current.defaultMode, enabled: current.enabled,
                createdAtMs: current.createdAtMs, updatedAtMs: proposed.updatedAtMs, deletedAtMs: nil
            )
            return try applicationRuntime.configureUserSkill(input, expected: expected)
        }
    }

    @discardableResult
    func setSkillEnabled(_ enabled: Bool, expected: AppleCanonicalSkillEditor) throws -> AppleCanonicalSkillEditor {
        try queue.sync {
            try applicationRuntime.setSkillEnabled(enabled, expected: expected,
                updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
        }
    }

    @discardableResult
    func deleteSkill(expected: AppleCanonicalSkillEditor) throws -> Bool {
        try queue.sync {
            try applicationRuntime.deleteUserSkill(expected: expected,
                deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
        }
    }

    @discardableResult
    public func saveMemoryText(longTermMemory: String, userPreferences: String, expected profile: ChatMemoryProfile) throws -> ChatMemoryProfile {
        try queue.sync {
            guard let expected = profile.canonicalMemorySnapshot else {
                throw IOSApplicationRuntimeError.rejected("Reload the memory profile before saving")
            }
            // A memory editor has no authority to replace capability or document collections.
            let memoryOnly = ChatMemoryProfile(
                longTermMemory: profile.longTermMemory,
                userPreferences: profile.userPreferences,
                memoryRecords: profile.memoryRecords
            ).replacingMemoryText(
                longTermMemory: longTermMemory,
                userPreferences: userPreferences,
                mcpServers: [],
                uploadedSkills: [],
                uploadedDocuments: [],
                provenance: ChatMemoryProvenance(source: "manual_profile_edit"),
                observedAt: Date()
            )
            let normalized = try Self.validated(memoryOnly, maxCharacters: maxCharacters)
            // A record the user left alone goes back as it is, whoever wrote it.
            let originals = Dictionary(expected.map { ($0.id, $0) }, uniquingKeysWith: { first, _ in first })
            var desired = try normalized.memoryRecords.map { record in
                if let original = originals[record.id], original.record.content.trimmingCharacters(in: .whitespacesAndNewlines) == record.text {
                    return IOSCanonicalMemoryCandidate(record: original.record, quality: nil, proposedAtMs: original.updatedAtMs)
                }
                guard let candidate = record.canonicalRecord else {
                    throw IOSApplicationRuntimeError.rejected("Invalid memory record: \(record.id)")
                }
                return candidate
            }
            // This editor cannot delete namespaces it does not project.
            desired += expected.filter { $0.chatMemoryRecord == nil }.map {
                IOSCanonicalMemoryCandidate(record: $0.record, quality: nil, proposedAtMs: $0.updatedAtMs)
            }
            let committed = try applicationRuntime.replaceMemories(expected: expected, candidates: desired,
                deletedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
            // A memory receipt is not a refresh of unrelated capability collections.
            var result = profile
            result.memoryRecords = committed.compactMap(\.chatMemoryRecord)
            result.longTermMemory = result.memoryRecords.filter { $0.namespace == .longTerm }.map(\.text).joined(separator: "\n")
            result.userPreferences = result.memoryRecords.filter { $0.namespace == .userPreferences }.map(\.text).joined(separator: "\n")
            result.canonicalMemorySnapshot = committed
            return result
        }
    }

    @discardableResult
    public func saveUploadedDocuments(_ items: [UserUploadedContextItem], expected: ChatMemoryProfile) throws -> ChatMemoryProfile {
        try queue.sync {
            guard expected.uploadedDocumentsReadable else {
                throw IOSApplicationRuntimeError.rejected(String(localized: "chat.context.documents.read_error"))
            }
            if let blank = items.first(where: { $0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) {
                throw IOSApplicationRuntimeError.rejected(String(format: String(localized: "chat.context.documents.blank"), blank.name))
            }
            let normalized = Self.normalizeUploadedItems(items)
            for item in normalized where item.content.count > maxCharacters * 8 {
                throw ChatMemoryProfileStoreError.textTooLong(field: item.name, maxCharacters: maxCharacters * 8)
            }
            let valueJSON = String(decoding: try AppleJSONCodec.encoder.encode(normalized), as: UTF8.self)
            let saved: IOSCanonicalProductSetting
            do {
                saved = try applicationRuntime.putProductSettingChecked(key: uploadedDocumentsKey, valueJSON: valueJSON,
                    expectedRevision: expected.uploadedDocumentRevision, updatedAtMs: Int64(Date().timeIntervalSince1970 * 1_000))
            } catch IOSApplicationRuntimeError.rejected(let detail) where detail.contains("product_setting_revision_conflict") {
                throw IOSApplicationRuntimeError.rejected(String(localized: "chat.context.documents.conflict"))
            }
            var result = expected
            result.uploadedDocuments = normalized
            result.uploadedDocumentRevision = saved.revision
            return result
        }
    }

    private func canonicalProjection() -> ChatMemoryProfile {
        let canonicalMemories = try? applicationRuntime.listMemories()
        let records = canonicalMemories?.compactMap(\.chatMemoryRecord) ?? []
        let longTerm = records.filter { $0.namespace == .longTerm }.map(\.text).joined(separator: "\n")
        let preferences = records.filter { $0.namespace == .userPreferences }.map(\.text).joined(separator: "\n")
        let skills = (try? applicationRuntime.listSkills().compactMap(\.uploadedContextItem)) ?? []
        let servers = (try? applicationRuntime.listMCPServers().compactMap(\.userMCPServer)) ?? []
        var result = ChatMemoryProfile(longTermMemory: longTerm, userPreferences: preferences, memoryRecords: records,
            mcpServers: servers, uploadedSkills: skills)
        do {
            if let setting = try applicationRuntime.productSetting(key: uploadedDocumentsKey) {
                result.uploadedDocuments = try AppleJSONCodec.decoder.decode([StoredDocument].self, from: Data(setting.valueJSON.utf8)).map(\.item)
                result.uploadedDocumentRevision = setting.revision
            }
            result.uploadedDocumentsReadable = true
        } catch {
            result.uploadedDocumentsReadable = false
        }
        result.canonicalMemorySnapshot = canonicalMemories
        return result
    }

    private static func normalized(_ profile: ChatMemoryProfile) -> ChatMemoryProfile {
        ChatMemoryProfile(
            longTermMemory: profile.longTermMemory.trimmingCharacters(in: .whitespacesAndNewlines),
            userPreferences: profile.userPreferences.trimmingCharacters(in: .whitespacesAndNewlines),
            memoryRecords: profile.memoryRecords,
            mcpServers: profile.mcpServers.filter { !$0.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.map {
                let n = $0.name.trimmingCharacters(in: .whitespacesAndNewlines)
                return UserMCPServer(id: $0.id, name: n.isEmpty ? "MCP Server" : n, endpoint: $0.endpoint.trimmingCharacters(in: .whitespacesAndNewlines), description: $0.description.trimmingCharacters(in: .whitespacesAndNewlines), enabled: $0.enabled)
            },
            uploadedSkills: normalizeUploadedItems(profile.uploadedSkills),
            uploadedDocuments: normalizeUploadedItems(profile.uploadedDocuments)
        )
    }

    private static func validated(_ profile: ChatMemoryProfile, maxCharacters: Int) throws -> ChatMemoryProfile {
        let normalized = normalized(profile)
        if normalized.longTermMemory.count > maxCharacters {
            throw ChatMemoryProfileStoreError.textTooLong(field: NSLocalizedString("context.field.long_term_memory", value: "Long-term memory", comment: ""), maxCharacters: maxCharacters)
        }
        if normalized.userPreferences.count > maxCharacters {
            throw ChatMemoryProfileStoreError.textTooLong(field: NSLocalizedString("context.field.user_preferences", value: "User preferences", comment: ""), maxCharacters: maxCharacters)
        }
        if normalized.memoryRecords.contains(where: { $0.text.count > maxCharacters }) {
            throw ChatMemoryProfileStoreError.textTooLong(field: NSLocalizedString("context.field.memory_record", value: "Memory record", comment: ""), maxCharacters: maxCharacters)
        }
        for item in normalized.uploadedSkills {
            let limit = item.packageReference == nil ? maxCharacters * 8 : 200_000
            if item.content.count > limit {
                throw ChatMemoryProfileStoreError.textTooLong(field: String(format: NSLocalizedString("context.field.skill_named", value: "Skill: %@", comment: ""), item.name), maxCharacters: limit)
            }
        }
        for item in normalized.uploadedDocuments where item.content.count > maxCharacters * 8 {
            throw ChatMemoryProfileStoreError.textTooLong(field: String(format: NSLocalizedString("context.field.document_named", value: "Document: %@", comment: ""), item.name), maxCharacters: maxCharacters * 8)
        }
        return normalized
    }

    private static func normalizeUploadedItems(_ items: [UserUploadedContextItem]) -> [UserUploadedContextItem] {
        items.filter { !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.map { item in
            var result = item
            let name = item.name.trimmingCharacters(in: .whitespacesAndNewlines)
            result.name = name.isEmpty ? "Uploaded Context" : name
            result.description = item.description.trimmingCharacters(in: .whitespacesAndNewlines)
            return result
        }
    }
}

nonisolated public struct ConversationContextUsage {
    nonisolated public struct ContextSuggestion: Identifiable, Equatable {
        nonisolated public enum Severity: String, Codable {
            case high, medium, low, info
            var priority: Int { switch self { case .high: 3; case .medium: 2; case .low: 1; case .info: 0 } }
        }
        public var id: String { "\(severity.rawValue)-\(title)-\(detail)" }
        public let severity: Severity
        public let title, detail: String
        public let estimatedSavingsTokens: Int
    }

    public let estimatedTokenLimit, totalTokens, percentage, activeMessageTokens, sessionMemoryTokens, longTermMemoryTokens, userPreferencesTokens, mcpServersTokens, uploadedSkillsTokens, uploadedDocumentsTokens, supplementalTokens, activeMessageCount, archivedMessageCount: Int
    public let sessionMemory, longTermMemory, userPreferences, coreAction: String
    public let mcpServers: [UserMCPServer]
    public let uploadedSkills, uploadedDocuments: [UserUploadedContextItem]
    public let lastCompactedAt: Date?
    public let suggestionDetails: [ContextSuggestion]
    public let suggestions: [String]
    public var cacheInputTokens, cachedInputTokens, cacheWriteInputTokens: Int?
    public var promptCacheStatus, measuredRequestID, cacheDiagnosticRequestID, cacheDiagnosticAttemptID: String?
    public var cacheHitRateBps: UInt16?
    public var cacheReportedRequests, cacheUnreportedRequests: UInt64?
    public var hasCommittedTokenTotals = false
    // The Core receipt and any local diagnostics describe different things.
    // Only the receipt can divide the current prompt into component tokens.
    var coreBreakdown: IOSConversationProjectionV1.ContextBreakdown? = nil
    public var hasEstimatedBreakdown = true
    public var contextIsEstimated = false

    public static func withoutBreakdown() -> Self {
        var value = Self(estimatedTokenLimit: 0, totalTokens: 0, percentage: 0, activeMessageTokens: 0, sessionMemoryTokens: 0, longTermMemoryTokens: 0,
            userPreferencesTokens: 0, mcpServersTokens: 0, uploadedSkillsTokens: 0, uploadedDocumentsTokens: 0, supplementalTokens: 0,
            activeMessageCount: 0, archivedMessageCount: 0, sessionMemory: "", longTermMemory: "", userPreferences: "", coreAction: "none",
            mcpServers: [], uploadedSkills: [], uploadedDocuments: [], lastCompactedAt: nil, suggestionDetails: [], suggestions: [])
        value.hasEstimatedBreakdown = false
        return value
    }

    public func replacingTokenTotals(
        usedTokens: Int, limitTokens: Int, cacheInputTokens: Int? = nil, cachedInputTokens: Int? = nil, cacheWriteInputTokens: Int? = nil,
        promptCacheStatus: String? = nil, cacheHitRateBps: UInt16? = nil, cacheReportedRequests: UInt64? = nil, cacheUnreportedRequests: UInt64? = nil,
        hasCommittedTokenTotals: Bool = true, contextIsEstimated: Bool = false, measuredRequestID: String? = nil,
        cacheDiagnosticRequestID: String? = nil, cacheDiagnosticAttemptID: String? = nil
    ) -> ConversationContextUsage {
        let safeUsed = max(0, usedTokens), safeLimit = max(0, limitTokens)
        var result = ConversationContextUsage(
            estimatedTokenLimit: safeLimit, totalTokens: safeUsed,
            percentage: safeLimit > 0 ? Int(min(100, (Double(safeUsed) / Double(safeLimit) * 100).rounded())) : 0,
            activeMessageTokens: activeMessageTokens, sessionMemoryTokens: sessionMemoryTokens, longTermMemoryTokens: longTermMemoryTokens,
            userPreferencesTokens: userPreferencesTokens, mcpServersTokens: mcpServersTokens, uploadedSkillsTokens: uploadedSkillsTokens,
            uploadedDocumentsTokens: uploadedDocumentsTokens, supplementalTokens: supplementalTokens, activeMessageCount: activeMessageCount,
            archivedMessageCount: archivedMessageCount, sessionMemory: sessionMemory, longTermMemory: longTermMemory,
            userPreferences: userPreferences, coreAction: coreAction, mcpServers: mcpServers, uploadedSkills: uploadedSkills,
            uploadedDocuments: uploadedDocuments, lastCompactedAt: lastCompactedAt, suggestionDetails: suggestionDetails, suggestions: suggestions
        )
        result.cacheInputTokens = cacheInputTokens; result.cachedInputTokens = cachedInputTokens; result.cacheWriteInputTokens = cacheWriteInputTokens
        result.promptCacheStatus = promptCacheStatus; result.contextIsEstimated = contextIsEstimated; result.measuredRequestID = measuredRequestID
        result.cacheDiagnosticRequestID = cacheDiagnosticRequestID; result.cacheDiagnosticAttemptID = cacheDiagnosticAttemptID
        result.cacheHitRateBps = cacheHitRateBps; result.cacheReportedRequests = cacheReportedRequests; result.cacheUnreportedRequests = cacheUnreportedRequests
        result.hasCommittedTokenTotals = hasCommittedTokenTotals && safeLimit > 0; result.hasEstimatedBreakdown = hasEstimatedBreakdown
        return result
    }
}

nonisolated public struct ContextMemorySearchHit: Identifiable, Equatable, Sendable {
    nonisolated public enum Source: String, Sendable { case sessionMemory = "session_memory", compactSnapshot = "compact_snapshot", archivedMessage = "archived_message" }
    public var id: String { "\(source.rawValue)-\(referenceID)" }
    public let source: Source
    public let sourceLabel, preview, referenceID: String
    public let score: Int
    public let createdAt: Date?
}

public typealias ContextManager = DefaultContextManager

public final class DefaultContextManager {
    private let store: ConversationStore
    private let profileStore: ChatMemoryProfileStore
    // Optional LLM client; set by ServiceContainer after LLM is initialized
    public var llmClient: LLMClient?
    // Optional URL fetcher for conversation-scoped data sources (injected by ServiceContainer)
    public var urlFetcher: URLFetcherService?
    // Optional snapshot of other data sources (injected by ServiceContainer)
    public var dataSources: [DataSource]?
    // Optional local storage for scheduled-action run outputs (injected by ServiceContainer)
    public var localJSONStorage: LocalJSONStorage?

    init(store: ConversationStore, profileStore: ChatMemoryProfileStore) {
        self.store = store
        self.profileStore = profileStore
    }

    @discardableResult
    public func saveUploadedDocuments(_ items: [UserUploadedContextItem], expected: ChatMemoryProfile) throws -> ChatMemoryProfile {
        try profileStore.saveUploadedDocuments(items, expected: expected)
    }

    func recordPreparedDataSourceUsage(
        payload: CorePreparedOutboundPayload,
        conversationId: UUID,
        disclosedToCloud: Bool
    ) async {
        guard let fetcher = urlFetcher else { return }
        for sourceID in payload.usedDataSourceIDs {
            let title = fetcher.sources.first(where: { $0.id == sourceID })?.name ?? sourceID.uuidString
            fetcher.recordUsage(URLDataSourceUsageRecord(
                sourceID: sourceID,
                sourceTitle: title,
                consumer: "chat",
                purpose: "conversation_context",
                conversationID: conversationId,
                disclosedToCloud: disclosedToCloud
            ))
        }
    }
    
    nonisolated private static func contextInput(
        activeMessages: [ConversationMessage],
        components: [AgentCoreContextComponent],
        tools: [AgentCoreJSONValue],
        budget: AgentCoreContextPrepareBudget,
        mode: AgentCoreContextPrepareMode,
        existingSummary: String?
    ) -> AgentCoreContextPrepareInput {
        AgentCoreContextPrepareInput(messages: activeMessages.map {
            AgentCoreContextPrepareMessage(id: $0.canonicalMessageID, role: $0.role.rawValue, content: $0.text,
                ephemeral: $0.meta?["ephemeral"] == "true", nolaEphemeral: $0.meta?["_nola_ephemeral"] == "true")
        }, tools: tools, platform: .ios, components: components,
            budget: budget, mode: mode, existingSummary: existingSummary)
    }

    private func archivedMessageIDs(in conversation: Conversation) -> Set<String> {
        Set(conversation.compactedMemoryEntries.flatMap(\.archivedMessageIDs))
    }


    private func uploadedItemsSummary(_ items: [UserUploadedContextItem]) -> String {
        items
            .filter { $0.enabled && !$0.content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
            .map { item in
                "## \(item.name)\n\(item.content.trimmingCharacters(in: .whitespacesAndNewlines))"
            }
            .joined(separator: "\n\n")
    }

    private func summarizeMaintenance(plan: IOSContextMaintenancePlan, conversation: Conversation,
                                      store: LocalConversationStore) async throws -> String {
        guard let client = llmClient, let archive = plan.output.archiveRequest,
              let instructions = plan.instructions, let window = plan.input.budget.contextWindowTokens else {
            throw ContextOutboundPreparationError.coreUnavailable
        }
        let captured=(client as? ModelService)?.captureAuxiliaryProvider()
        var provider:LLMClient = captured?.provider ?? client
        if let remote=provider as? WebAgentProvider {provider=try await remote.freezeAuxiliaryModel()}
        let profile: IOSCanonicalModelProfile? = try conversation.selectedModelInfo.flatMap { selected in
            let value = try store.executeRemoteJournalCommand(.object(["type": .string("model"), "command": .object(["type": .string("get_profile"), "id": .string(selected.id)])]))
            return try AppleJSONCodec.decoder.decode(IOSCanonicalModelProfile?.self, from: AppleJSONCodec.encoder.encode(value))
        }
        if let physical = provider as? OpenAIProvider, let profile {
            guard profile.modelName == physical.auxiliaryModelIdentity else { throw ContextOutboundPreparationError.coreUnavailable }
        }
        let frozenRevision = profile.map { UInt64(max(0, $0.revision)) } ?? captured?.revision ?? 0
        func field(_ object: [String: AgentCoreJSONValue], _ key: String) -> String? {
            if case .string(let value)? = object[key] { return value }; return nil
        }
        func step(_ value: [String: AgentCoreJSONValue]) throws -> [String: AgentCoreJSONValue] {
            guard case .object(let result) = try store.executeRemoteJournalCommand(.object(["type": .string("step_compaction_summary"), "step": .object(value)])) else {
                throw ContextOutboundPreparationError.coreUnavailable
            }
            return result
        }
        var source = try AppleJSONCodec.decoder.decode([AgentCoreJSONValue].self, from: AppleJSONCodec.encoder.encode(archive.messages))
        if let previous = archive.existingSummary, !previous.isEmpty {
            source.insert(.object(["role": .string("assistant"), "content": .string(previous)]), at: 0)
        }
        var stage: [String: AgentCoreJSONValue]
        do {
            stage = try step(["type": .string("start"), "messages": .array(source),
                "context_window_tokens": .signedInteger(Int64(window)),
                "output_tokens": .signedInteger(Int64(plan.output.metrics.reservedOutputTokens)),
                "target_tokens": .signedInteger(Int64(archive.targetSummaryTokens)), "instructions": .string(instructions)])
        } catch IOSApplicationRuntimeError.rejected {
            // A pure plan can refuse an insufficient summary window. Nothing
            // was sent to a model or committed; retain the original context.
            throw ContextOutboundPreparationError.cannotFit
        }
        var correction = ""
        var rewrites = 0
        while true {
            try Task.checkCancellation()
            if provider is LocalProvider, let service=client as? ModelService,
               service.captureAuxiliaryProvider().revision != captured?.revision {throw ContextOutboundPreparationError.coreUnavailable}
            guard field(stage, "action") == "request", let state = stage["state"],
                  case .array(let messages)? = stage["messages"],
                  case .object(let system)? = messages.first,
                  case .object(let user)? = messages.last,
                  let systemText = field(system, "content"), let sourceText = field(user, "content"),
                  let target = stage["target_tokens"] else { throw ContextOutboundPreparationError.coreUnavailable }
            let input = ModelInput(dateRange: .init(start: "", end: ""), candidates: [], userPrefs: [
                "purpose": "context_maintenance", "custom_system_prompt": systemText + correction,
                "message": sourceText, "enable_thinking": "false"
            ])
            let invocation = LLMSummaryInvocation(ownerID: conversation.id.uuidString, configurationRevision:frozenRevision, provider: provider,
                scope: .conversation(conversation.id), scenario: .contextSummary)
            let receipt: LLMSummaryPhysicalReceipt
            do {
                receipt = try await store.bindAuxiliaryInvocation(invocation).generateReceipt(input: input, timeout: 30)
            } catch {
                let failure = (error as? LLMSummaryPhysicalFailure)?.underlying ?? error
                if case NolaError.llm(.providerFailure(let code, _, _)) = failure, code == "context_length_exceeded" {
                    stage = try step(["type": .string("split"), "state": state]); correction = ""; rewrites = 0; continue
                }
                throw error
            }
            try Task.checkCancellation()
            let summary = receipt.output.explain ?? receipt.output.items.map { $0.text }.joined(separator: "\n")
            let reason = receipt.finishReason ?? "unknown"
            let normalizedReason = reason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
            let outputLimited = ["length", "max_tokens", "max_output_tokens", "token_limit"].contains(normalizedReason)
            guard case .object(let decision) = try store.executeRemoteJournalCommand(.object([
                "type": .string("evaluate_compaction_maintenance"), "facts": .object([
                    "summary": .string(summary), "target_tokens": target,
                    "output_limited": .bool(outputLimited), "has_tool_calls": .bool(receipt.hasToolCalls ?? true),
                    "completed": .bool(["stop", "end_turn", "completed"].contains(reason)), "cancelled": .bool(false),
                    "continuation_count": .signedInteger(0), "rewrite_count": .signedInteger(Int64(rewrites)),
                    "can_continue": .bool(false), "can_rewrite": .bool(true)
                ])
            ])) else { throw ContextOutboundPreparationError.coreUnavailable }
            switch field(decision, "action") {
            case "rewrite":
                guard let instruction = field(decision, "instructions") else { throw ContextOutboundPreparationError.coreUnavailable }
                correction = "\n\n" + instruction; rewrites += 1
            case "accept":
                stage = try step(["type": .string("accept"), "state": state, "summary": .string(summary)])
                if field(stage, "action") == "complete", let result = field(stage, "summary") { return result }
                correction = ""; rewrites = 0
            default:
                throw NolaError.invalidInput(reason: field(decision, "code") ?? "Context maintenance response was not confirmed complete")
            }
        }
    }

    /// Durable memory remains evidence, not a user instruction component.
    static func durableMemoryComponent(id: String, content: String,
        source: AgentCoreContextComponentSource? = nil) -> AgentCoreContextComponent {
        AgentCoreContextComponent(kind: .memory, id: id, content: .string(content), source: source)
    }

    private func coreComponents(
        conversation: Conversation,
        profile: ChatMemoryProfile,
        access: IOSConversationAccess.Policy?
    ) async throws -> [AgentCoreContextComponent] {
        guard PersonalIntelligenceCore.isMemorySelectionAvailable else {
            throw ContextOutboundPreparationError.coreUnavailable
        }
        var components: [AgentCoreContextComponent] = []

        func append(_ kind: AgentCoreContextComponentKind, _ id: String, _ value: String) {
            let content = value.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !content.isEmpty else { return }
            components.append(
                AgentCoreContextComponent(
                    kind: kind,
                    id: id,
                    content: .string(content),
                    source: .init(platform: .ios)
                )
            )
        }

        if access?.blockedContextKinds.contains(AgentCoreContextComponentKind.memory.rawValue) != true, PersonalIntelligenceCore.isMemorySelectionAvailable {
            let records = profile.activeMemoryRecords.map { memory in
                let provenanceKind: CoreMemoryProvenanceKind = switch memory.provenance.source {
                case "manual_profile_edit": .explicitUser; case "assistant_memory_tool": .agentInference; default: .other
                }
                let retention: CoreMemoryRetention = memory.retention == .durable ? .permanent : .session
                return CoreMemoryRecord(
                    id: memory.id, owner: memory.owner, namespace: .personal, scope: .global,
                    kind: memory.kind == .procedural ? .preference : .reference, content: memory.text,
                    tags: [memory.namespace.rawValue, memory.kind.rawValue], confidence: memory.confidence ?? 0.6,
                    importance: 0.5, sensitivity: memory.sensitivity, retention: retention, supersedes: memory.supersedes,
                    provenance: CoreMemoryProvenance(
                        kind: provenanceKind, source: memory.provenance.sourceID ?? "nola://memory/\(memory.id)",
                        sessionID: memory.provenance.conversationID?.uuidString, turnID: memory.provenance.messageID?.uuidString,
                        observedAt: memory.observedAt.map { AppleJSONCodec.iso8601String(from: $0) }
                    )
                )
            }
            guard let plan = PersonalIntelligenceCore.selectMemories(CoreMemorySelectionInput(
                policy: CoreMemoryPolicy(longTermEnabled: true, automaticExtractionEnabled: true, searchLimit: 20, minimumConfidence: 0.5, maximumAgeDays: 365),
                records: records, mode: .residentProfile, allowedNamespaces: [.personal], includeSessionRetention: false,
                now: AppleJSONCodec.iso8601String(from: Date()), maximumInputTokens: 1_024, tokenAccounting: .coreEstimate
            )) else { throw ContextOutboundPreparationError.coreUnavailable }
            for memory in plan.selected {
                let content = memory.requiresCurrentStateVerification
                    ? memory.record.content + "\n\n[Verify mutable current state before relying on this memory.]"
                    : memory.record.content
                components.append(Self.durableMemoryComponent(
                    id: "profile:memory:\(memory.record.id)", content: content,
                    source: .init(platform: .ios, uri: memory.record.provenance.source, title: "Long-term memory", observedAt: memory.record.provenance.observedAt, authorization: "internal")
                ))
            }
        }
        if access?.blockedContextKinds.contains(AgentCoreContextComponentKind.sessionMemory.rawValue) != true { append(.sessionMemory, "conversation:\(conversation.id.uuidString):session_memory", conversation.sessionMemory) }
        for item in profile.uploadedSkills where item.enabled {
            let declaredSummary = item.description.trimmingCharacters(in: .whitespacesAndNewlines)
            let summary = declaredSummary.isEmpty
                ? "User-provided instructions for \(item.name). Load this Skill before answering requests that refer to it."
                : declaredSummary
            let metadata: [String: Any] = [
                "schema_version": 1,
                "type": "available_skill",
                "name": item.name,
                "description": String(summary.prefix(512)),
                "invocation": [
                    "tool": "skill_invoke",
                    "arguments": ["skill": item.name]
                ],
                "usage_contract": "This entry is metadata, not the Skill instructions. If this Skill is selected, call invocation.tool with invocation.arguments before answering. Use the returned invoked_skill instructions for the task, and do not claim the Skill was used unless that call succeeds."
            ]
            if let data = try? JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys]),
               let encoded = String(data: data, encoding: .utf8) {
                append(.skill, "skill:\(item.id)", encoded)
            }
        }
        for item in profile.uploadedDocuments where item.enabled && access?.blockedContextKinds.contains(AgentCoreContextComponentKind.document.rawValue) != true {
            append(.document, "document:\(item.id)", item.content)
        }
        // Personal data is retrieved only through the current turn's scoped tools.
        if let language = conversation.language {
            append(.system, "conversation:\(conversation.id.uuidString):language", "Conversation language: \(language)")
        }
        return components
    }

    private func history(for id: UUID) async throws -> [ConversationMessage] {
        guard let local = store as? LocalConversationStore else {
            return try store.getMessages(conversationId: id, limit: 0)
        }
        return try await Self.history(in: local, for: id)
    }

    // Paging, decoding and token accounting can be substantial for an imported
    // conversation. Keep the original task so cancellation reaches each page.
    @concurrent
    nonisolated private static func history(in store: LocalConversationStore, for id: UUID) async throws -> [ConversationMessage] {
        try store.getMessages(conversationId: id, limit: 0)
    }

    @concurrent
    nonisolated private static func prepareContext(
        activeMessages: [ConversationMessage], components: [AgentCoreContextComponent],
        tools: [AgentCoreJSONValue], budget: AgentCoreContextPrepareBudget, existingSummary: String
    ) async throws -> AgentCoreContextPrepareResponse? {
        try Task.checkCancellation()
        let response = AgentCoreContextEngine.contextPrepare(contextInput(
            activeMessages: activeMessages, components: components, tools: tools, budget: budget,
            mode: .normal, existingSummary: existingSummary
        ))
        try Task.checkCancellation()
        return response
    }

    private func buildOutboundPayload(
        for conversationId: UUID,
        budget: AgentCoreContextPrepareBudget,
        additionalComponents: [AgentCoreContextComponent],
        tools: [AgentCoreJSONValue], disclosesToCloud: Bool? = nil
    ) async throws -> CorePreparedOutboundPayload {
        let messages = try await history(for: conversationId)
        guard let conversation = try store.getConversation(conversationId: conversationId) else {
            throw ContextOutboundPreparationError.cannotFit
        }
        let profile = profileStore.loadProfile()
        let access = try (store as? LocalConversationStore)?.conversationAccess(for: conversation.id)
        let components = try await coreComponents(
            conversation: conversation,
            profile: profile,
            access: access
        ) + additionalComponents
        let archivedMessageIDs = archivedMessageIDs(in: conversation)
        let activeMessages = messages.filter { !archivedMessageIDs.contains($0.canonicalMessageID) }
        guard let prepared = try await Self.prepareContext(
            activeMessages: activeMessages,
            components: components,
            tools: tools,
            budget: budget,
            existingSummary: access?.blockedContextKinds.contains(AgentCoreContextComponentKind.sessionMemory.rawValue) == true ? "" : conversation.sessionMemory
        ) else {
            throw ContextOutboundPreparationError.coreUnavailable
        }
        return try CorePreparedOutboundPayload(
            response: prepared,
            contextComponents: components
        )
    }

    public func prepareOutboundPayload(
        for conversationId: UUID,
        maxTokens: Int,
        reservedOutputTokens: Int? = nil,
        preserveRecentMessages: Int = 8,
        additionalComponents: [AgentCoreContextComponent],
        tools: [AgentCoreJSONValue], disclosesToCloud: Bool? = nil
    ) async throws -> CorePreparedOutboundPayload {
        let budget = AgentCoreContextPrepareBudget(contextWindowTokens: maxTokens,
            reservedOutputTokens: reservedOutputTokens, keepRecentMessages: preserveRecentMessages)
        do {
            return try await buildOutboundPayload(
                for: conversationId,
                budget: budget,
                additionalComponents: additionalComponents,
                tools: tools, disclosesToCloud: disclosesToCloud
            )
        } catch ContextOutboundPreparationError.summaryStillRequired {
            _ = try await compactConversationCore(
                for: conversationId,
                budget: budget,
                force: false,
                additionalComponents: additionalComponents,
                tools: tools, disclosesToCloud: disclosesToCloud
            )
            return try await buildOutboundPayload(
                for: conversationId,
                budget: budget,
                additionalComponents: additionalComponents,
                tools: tools, disclosesToCloud: disclosesToCloud
            )
        }
    }

    private func buildContextSuggestionDetails(
        percentage: Int, totalTokens: Int, tokenLimit: Int, activeMessageTokens: Int, activeMessageCount: Int,
        sessionMemoryTokens: Int, longTermMemoryTokens: Int, userPreferencesTokens: Int, mcpServersTokens: Int,
        uploadedSkillsTokens: Int, uploadedDocumentsTokens: Int, supplementalTokens: Int, archivedMessageCount: Int
    ) -> [ConversationContextUsage.ContextSuggestion] {
        let safeTotal = max(1, totalTokens)
        let uploadedTokens = uploadedSkillsTokens + uploadedDocumentsTokens
        let activeShare = Int(round((Double(activeMessageTokens) / Double(safeTotal)) * 100.0))
        let supplementalShare = Int(round((Double(supplementalTokens) / Double(safeTotal)) * 100.0))
        var suggestions: [ConversationContextUsage.ContextSuggestion] = [], seenTitles = Set<String>()
        func loc(_ key: String, _ fallback: String) -> String { NSLocalizedString(key, value: fallback, comment: "") }
        func add(_ severity: ConversationContextUsage.ContextSuggestion.Severity, _ title: String, _ detail: String, _ savings: Int) {
            guard seenTitles.insert(title).inserted else { return }
            suggestions.append(.init(severity: severity, title: title, detail: detail, estimatedSavingsTokens: max(0, savings)))
        }
        if percentage >= 90 {
            add(.high, loc("context.suggestion.near_limit.title", "Context near limit"),
                String(format: loc("context.suggestion.near_limit.detail", "Currently around %d/%d tokens. Compact first before continuing long-chain reasoning."), totalTokens, tokenLimit),
                max(1_500, Int(Double(activeMessageTokens) * 0.35)))
        } else if percentage >= 75 {
            add(.medium, loc("context.suggestion.high_watermark.title", "Context usage is high"),
                String(format: loc("context.suggestion.high_watermark.detail", "Currently around %d/%d tokens. Compact early to avoid truncation on upcoming requests."), totalTokens, tokenLimit),
                max(1_000, Int(Double(activeMessageTokens) * 0.28)))
        }
        if activeMessageTokens >= 4_000 && activeShare >= 45 {
            add(.medium, loc("context.suggestion.active_messages.title", "Active messages using high share"),
                String(format: loc("context.suggestion.active_messages.detail", "Active messages account for about %d%% of context (%d messages). Consider folding earlier turns."), activeShare, activeMessageCount),
                max(900, Int(Double(activeMessageTokens) * 0.25)))
        }
        if sessionMemoryTokens >= 5_000 {
            add(.medium, loc("context.suggestion.session_memory.title", "Session memory is long"),
                loc("context.suggestion.session_memory.detail", "Remove completed stages and duplicate constraints; keep facts, decisions, and open items."),
                max(500, Int(Double(sessionMemoryTokens) * 0.2)))
        }
        if uploadedTokens >= 4_000 {
            add(.medium, loc("context.suggestion.uploaded_context.title", "Uploaded skills/documents using high share"),
                loc("context.suggestion.uploaded_context.detail", "Enable only the items needed for the current task and disable the rest."),
                max(600, Int(Double(uploadedTokens) * 0.35)))
        }
        if longTermMemoryTokens >= 2_000 {
            add(.low, loc("context.suggestion.long_term_memory.title", "Long-term memory can be trimmed"),
                loc("context.suggestion.long_term_memory.detail", "Keep only stable cross-session facts and avoid saving one-off goals to long-term memory."),
                max(200, Int(Double(longTermMemoryTokens) * 0.15)))
        }
        if userPreferencesTokens >= 1_500 {
            add(.low, loc("context.suggestion.user_preferences.title", "User preferences can be simplified"),
                loc("context.suggestion.user_preferences.detail", "Keep a few stable output style rules; place temporary preferences in the current conversation."),
                max(150, Int(Double(userPreferencesTokens) * 0.2)))
        }
        if mcpServersTokens >= 2_500 {
            add(.low, loc("context.suggestion.mcp_servers.title", "MCP descriptions are verbose"),
                loc("context.suggestion.mcp_servers.detail", "Shorten endpoint descriptions to keep only the key details needed for tool calls."),
                max(200, Int(Double(mcpServersTokens) * 0.2)))
        }
        if supplementalTokens >= 3_000 && supplementalShare >= 20 {
            add(.info, loc("context.suggestion.supplemental.title", "Supplemental system context share is high"),
                String(format: loc("context.suggestion.supplemental.detail", "Supplemental context accounts for about %d%%. Narrow data source injection scope if needed."), supplementalShare), 0)
        }
        if archivedMessageCount > 0 {
            add(.info, loc("context.suggestion.archived_messages.title", "Earlier messages folded"),
                String(format: loc("context.suggestion.archived_messages.detail", "%d earlier messages have been removed from model context while remaining in local history."), archivedMessageCount), 0)
        }
        if suggestions.isEmpty && percentage <= 55 {
            add(.info, loc("context.suggestion.healthy.title", "Context status is healthy"),
                loc("context.suggestion.healthy.detail", "No compaction needed right now; continue your current workflow."), 0)
        }
        return suggestions.sorted { $0.severity.priority != $1.severity.priority ? $0.severity.priority > $1.severity.priority : $0.estimatedSavingsTokens > $1.estimatedSavingsTokens }
    }

    nonisolated private static func memoryQueryTerms(_ query: String) -> [String] {
        let normalized = query
            .lowercased()
            .split(whereSeparator: { $0.isWhitespace })
            .map { String($0) }
            .filter { !$0.isEmpty }
        return Array(Set(normalized)).sorted { $0.count > $1.count }
    }

    nonisolated private static func memoryMatchScore(text: String, query: String, terms: [String]) -> Int {
        let candidate = text.lowercased()
        guard !candidate.isEmpty else { return 0 }
        var score = 0
        if !query.isEmpty, candidate.contains(query) {
            score += 8
        }
        for term in terms where term.count >= 2 {
            var start = candidate.startIndex
            for _ in 0..<3 {
                guard let range = candidate.range(of: term, range: start..<candidate.endIndex),
                      range.upperBound > start else { break }
                score += 2
                start = range.upperBound
            }
        }
        return max(0, score)
    }

    nonisolated private static func memoryPreview(text: String, query: String, terms: [String], maxChars: Int = 220) -> String {
        let source = text
            .replacingOccurrences(of: "\n", with: " ")
            .replacingOccurrences(of: "\t", with: " ")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !source.isEmpty else { return "" }
        // Search in the displayed string. A UTF-16 offset in a lowercased
        // copy cannot be used as a Character offset after emoji or case folding.
        var pivot = query.isEmpty ? nil : source.range(of: query, options: .caseInsensitive)?.lowerBound
        if pivot == nil {
            for term in terms where term.count >= 2 {
                if let hit = source.range(of: term, options: .caseInsensitive) {
                    pivot = hit.lowerBound
                    break
                }
            }
        }
        let start = source.index(pivot ?? source.startIndex, offsetBy: -(maxChars / 2),
                                 limitedBy: source.startIndex) ?? source.startIndex
        let end = source.index(start, offsetBy: maxChars, limitedBy: source.endIndex) ?? source.endIndex
        return (start > source.startIndex ? "…" : "") + String(source[start..<end]) + (end < source.endIndex ? "…" : "")
    }

    public func searchRawMemory(for conversationId: UUID, query: String, limit: Int = 12) async throws -> [ContextMemorySearchHit] {
        guard let local = store as? LocalConversationStore else {
            return try Self.searchRawMemory(store: store, conversationId: conversationId, query: query, limit: limit)
        }
        let worker = Task.detached(priority: .userInitiated) {
            try Self.searchRawMemory(store: local, conversationId: conversationId, query: query, limit: limit)
        }
        return try await withTaskCancellationHandler(operation: { try await worker.value }, onCancel: { worker.cancel() })
    }

    nonisolated private static func searchRawMemory(
        store: ConversationStore, conversationId: UUID, query: String, limit: Int
    ) throws -> [ContextMemorySearchHit] {
        try Task.checkCancellation()
        guard let conversation = try store.getConversation(conversationId: conversationId) else { return [] }
        let normalized = query.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let terms = memoryQueryTerms(normalized), hasQuery = !normalized.isEmpty, safeLimit = max(1, min(limit, 50))
        var hits: [ContextMemorySearchHit] = []
        func appendHit(_ source: ContextMemorySearchHit.Source, label: String, text: String, at: Date?, score: Int, ref: String) {
            let preview = memoryPreview(text: text, query: normalized, terms: terms)
            guard !preview.isEmpty else { return }
            hits.append(.init(source: source, sourceLabel: label, preview: preview, referenceID: ref, score: max(0, score), createdAt: at))
        }
        let sessionText = conversation.sessionMemory.trimmingCharacters(in: .whitespacesAndNewlines)
        let sessionScore = hasQuery ? memoryMatchScore(text: sessionText, query: normalized, terms: terms) : 0
        if !sessionText.isEmpty && (sessionScore > 0 || !hasQuery) {
            appendHit(.sessionMemory, label: String(localized: "chat.context.session.header"), text: sessionText, at: conversation.lastCompactedAt ?? conversation.lastActiveAt, score: sessionScore, ref: conversation.id.uuidString)
        }
        for entry in conversation.compactedMemoryEntries.reversed() {
            try Task.checkCancellation()
            let combined = [entry.summary, entry.rawExcerpt].map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }.joined(separator: "\n")
            guard !combined.isEmpty else { continue }
            let score = hasQuery ? memoryMatchScore(text: combined, query: normalized, terms: terms) : 0
            if score > 0 || !hasQuery {
                appendHit(.compactSnapshot, label: NSLocalizedString("context.search.source.compact_snapshot", value: "Compact snapshot", comment: ""), text: combined, at: entry.createdAt, score: score, ref: entry.id.uuidString)
            }
        }
        let archivedIDs = Set(conversation.compactedMemoryEntries.flatMap(\.archivedMessageIDs))
        let messages: [ConversationMessage]
        if archivedIDs.isEmpty || !hasQuery {
            messages = []
        } else if let local = store as? LocalConversationStore {
            messages = try local.readMessages(conversationID: conversationId, limit: 0, matching: archivedIDs)
        } else {
            messages = try store.getMessages(conversationId: conversationId, limit: 0)
                .filter { archivedIDs.contains($0.canonicalMessageID) }
        }
        for msg in messages {
            try Task.checkCancellation()
            let content = msg.text.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !content.isEmpty else { continue }
            let score = hasQuery ? memoryMatchScore(text: content, query: normalized, terms: terms) : 0
            if score > 0 {
                appendHit(.archivedMessage, label: NSLocalizedString("context.search.source.archived_message", value: "Folded message", comment: ""), text: content, at: msg.createdAt, score: score, ref: msg.id.uuidString)
            }
        }
        return Array(hits.sorted { $0.score != $1.score ? $0.score > $1.score : ($0.createdAt ?? .distantPast) > ($1.createdAt ?? .distantPast) }.prefix(safeLimit))
    }

    public func estimateContextUsage(for conversationId: UUID, maxTokens: Int) async throws -> ConversationContextUsage {
        let messages = try await history(for: conversationId)
        guard let conversation = try store.getConversation(conversationId: conversationId) else {
            return ConversationContextUsage(estimatedTokenLimit: maxTokens, totalTokens: 0, percentage: 0, activeMessageTokens: 0, sessionMemoryTokens: 0, longTermMemoryTokens: 0,
                userPreferencesTokens: 0, mcpServersTokens: 0, uploadedSkillsTokens: 0, uploadedDocumentsTokens: 0, supplementalTokens: 0,
                activeMessageCount: 0, archivedMessageCount: 0, sessionMemory: "", longTermMemory: "", userPreferences: "", coreAction: "ready",
                mcpServers: [], uploadedSkills: [], uploadedDocuments: [], lastCompactedAt: nil, suggestionDetails: [], suggestions: [])
        }
        let profile = profileStore.loadProfile()
        let archivedIDs = archivedMessageIDs(in: conversation)
        let activeMessages = messages.filter { !archivedIDs.contains($0.canonicalMessageID) }
        let archivedCount = messages.count - activeMessages.count
        let access = try (store as? LocalConversationStore)?.conversationAccess(for: conversation.id)
        let usageComponents = try await coreComponents(conversation: conversation, profile: profile, access: access)
        guard let prepared = try await Self.prepareContext(
            activeMessages: activeMessages, components: usageComponents, tools: [],
            budget: AgentCoreContextPrepareBudget(contextWindowTokens: maxTokens),
            existingSummary: access?.blockedContextKinds.contains(AgentCoreContextComponentKind.sessionMemory.rawValue) == true ? "" : conversation.sessionMemory
        ) else { throw ContextOutboundPreparationError.coreUnavailable }
        func componentTokens(_ kinds: Set<AgentCoreContextComponentKind>) -> Int {
            prepared.componentMetrics.filter { kinds.contains($0.kind) }.reduce(0) { $0 + $1.usedTokens }
        }
        let activeMessageTokens = max(0, prepared.metrics.messageTokens - prepared.componentMetrics.reduce(0) { $0 + $1.usedTokens })
        let sessionTokens = componentTokens([.sessionMemory]), longTermTokens = componentTokens([.memory]), prefTokens = componentTokens([.userPreference])
        let mcpTokens = componentTokens([.mcp]), skillTokens = componentTokens([.skill]), docTokens = componentTokens([.document])
        let suppTokens = componentTokens([.system, .promptTemplate, .personalIntelligence, .attachment, .webRetrieval, .platformData])
        let totalTokens = prepared.metrics.totalPromptTokens, tokenLimit = prepared.metrics.promptTokenLimit
        let percentage = tokenLimit > 0 ? min(100, Int((Double(totalTokens) / Double(tokenLimit)) * 100.0)) : 0
        let suggestionDetails = buildContextSuggestionDetails(
            percentage: percentage, totalTokens: totalTokens, tokenLimit: tokenLimit, activeMessageTokens: activeMessageTokens, activeMessageCount: activeMessages.count,
            sessionMemoryTokens: sessionTokens, longTermMemoryTokens: longTermTokens, userPreferencesTokens: prefTokens, mcpServersTokens: mcpTokens,
            uploadedSkillsTokens: skillTokens, uploadedDocumentsTokens: docTokens, supplementalTokens: suppTokens, archivedMessageCount: archivedCount
        )
        let suggestions = suggestionDetails.map { d -> String in
            let t = d.title.trimmingCharacters(in: .whitespacesAndNewlines), b = d.detail.trimmingCharacters(in: .whitespacesAndNewlines)
            return t.isEmpty ? b : (b.isEmpty ? t : "\(t)：\(b)")
        }
        return ConversationContextUsage(
            estimatedTokenLimit: tokenLimit, totalTokens: totalTokens, percentage: percentage, activeMessageTokens: activeMessageTokens,
            sessionMemoryTokens: sessionTokens, longTermMemoryTokens: longTermTokens, userPreferencesTokens: prefTokens, mcpServersTokens: mcpTokens,
            uploadedSkillsTokens: skillTokens, uploadedDocumentsTokens: docTokens, supplementalTokens: suppTokens,
            activeMessageCount: activeMessages.count, archivedMessageCount: archivedCount, sessionMemory: conversation.sessionMemory,
            longTermMemory: profile.longTermMemory, userPreferences: profile.userPreferences, coreAction: prepared.action,
            mcpServers: profile.mcpServers, uploadedSkills: profile.uploadedSkills, uploadedDocuments: profile.uploadedDocuments,
            lastCompactedAt: conversation.lastCompactedAt, suggestionDetails: suggestionDetails, suggestions: suggestions
        )
    }

    public func updateSessionMemory(for conversationId: UUID, sessionMemory: String) async throws {
        try Task.checkCancellation()
        guard let contextStore = store as? ConversationContextStore else { throw ContextOutboundPreparationError.coreUnavailable }
        let source = try contextStore.prepareContextCompaction(conversationId: conversationId)
        try contextStore.replaceContextSummary(source: source, summary: sessionMemory)
    }

    public func compactConversation(for conversationId: UUID, maxTokens: Int, preserveRecentMessages: Int = 8, force: Bool = true) async throws -> ConversationContextUsage {
        try await compactConversationCore(
            for: conversationId,
            budget: AgentCoreContextPrepareBudget(contextWindowTokens: maxTokens, keepRecentMessages: preserveRecentMessages),
            force: force,
            additionalComponents: [],
            tools: []
        )
    }

    private func compactConversationCore(
        for conversationId: UUID,
        budget: AgentCoreContextPrepareBudget,
        force: Bool,
        additionalComponents: [AgentCoreContextComponent],
        tools: [AgentCoreJSONValue], disclosesToCloud: Bool? = nil
    ) async throws -> ConversationContextUsage {
        try Task.checkCancellation()
        guard let contextStore = store as? LocalConversationStore else { throw ContextOutboundPreparationError.coreUnavailable }
        guard let maxTokens = budget.contextWindowTokens else { throw ContextOutboundPreparationError.cannotFit }
        let source = try contextStore.prepareContextCompaction(conversationId: conversationId)
        guard let conversation = try store.getConversation(conversationId: conversationId) else {
            return try await estimateContextUsage(for: conversationId, maxTokens: maxTokens)
        }

        let allMessages = try await history(for: conversationId)
        let archivedMessageIDs = archivedMessageIDs(in: conversation)
        let activeMessages = allMessages.filter { !archivedMessageIDs.contains($0.canonicalMessageID) }
        let profile = profileStore.loadProfile()
        let access = try contextStore.conversationAccess(for: conversation.id)
        let components = try await coreComponents(
            conversation: conversation,
            profile: profile,
            access: access
        ) + additionalComponents
        func maintenanceInput(_ messages: [ConversationMessage], summary: String?) -> AgentCoreContextPrepareInput {
            Self.contextInput(activeMessages: messages, components: components, tools: tools, budget: budget,
                         mode: force ? .forceSummary : .normal,
                         existingSummary: summary)
        }
        let plan = try contextStore.prepareContextMaintenance(source: source,
            input: maintenanceInput(activeMessages, summary: access.blockedContextKinds.contains(AgentCoreContextComponentKind.sessionMemory.rawValue) ? "" : conversation.sessionMemory))
        let prepared = plan.output
        if prepared.action == "ready" {
            return try await estimateContextUsage(for: conversationId, maxTokens: maxTokens)
        }
        if prepared.action == "cannot_fit" {
            throw ContextOutboundPreparationError.cannotFit
        }
        guard prepared.action == "summary_required", let request = prepared.archiveRequest else {
            throw ContextOutboundPreparationError.invalidCoreAction(prepared.action)
        }

        let activeIDs = Set(activeMessages.map(\.canonicalMessageID))
        let selected = Set(request.messageIds)
        guard !selected.isEmpty, selected.count == request.messageIds.count, selected.isSubset(of: activeIDs) else {
            throw ContextOutboundPreparationError.cannotFit
        }

        let summary = try await summarizeMaintenance(plan: plan, conversation: conversation, store: contextStore)
        try Task.checkCancellation()
        let validatedSource = try contextStore.prepareContextCompaction(conversationId: conversationId)
        guard let current = try store.getConversation(conversationId: conversationId) else {
            throw ContextOutboundPreparationError.cannotFit
        }
        let existingArchivedIDs = self.archivedMessageIDs(in: current)
        let currentMessages = try await history(for: conversationId)
            .filter { !existingArchivedIDs.contains($0.canonicalMessageID) }
        try contextStore.commitContextMaintenance(plan: plan, validatedSource: validatedSource,
            currentInput: maintenanceInput(currentMessages, summary: try contextStore.conversationAccess(for: conversationId).blockedContextKinds.contains(AgentCoreContextComponentKind.sessionMemory.rawValue) ? "" : current.sessionMemory), summary: summary)

        return try await estimateContextUsage(for: conversationId, maxTokens: maxTokens)
    }
}

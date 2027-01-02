// SPDX-License-Identifier: AGPL-3.0-only
// The memories, documents, Skills and MCP servers of this person, as the pages of the app edit them. Core keeps them.
import Foundation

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

nonisolated public struct CoreMemoryOwner: Codable, Equatable, Sendable {
    public let kind: String
    public let profileID: String
    public let workspaceID: String?
    public let conversationID: String?
    public let turnID: String?

    public static let localProfile = CoreMemoryOwner(kind: "profile", profileID: "local", workspaceID: nil, conversationID: nil, turnID: nil)

    public init(kind: String, profileID: String, workspaceID: String? = nil, conversationID: String? = nil, turnID: String? = nil) {
        self.kind = kind
        self.profileID = profileID
        self.workspaceID = workspaceID
        self.conversationID = conversationID
        self.turnID = turnID
    }

    enum CodingKeys: String, CodingKey {
        case kind
        case profileID = "profile_id"
        case id
        case workspaceID = "workspace_id"
        case conversationID = "conversation_id"
        case turnID = "turn_id"
    }

    public init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self.kind = try container.decode(String.self, forKey: .kind)
        if let profileID = try container.decodeIfPresent(String.self, forKey: .profileID) {
            self.profileID = profileID
        } else if let legacyID = try container.decodeIfPresent(String.self, forKey: .id) {
            self.profileID = legacyID
        } else {
            throw DecodingError.keyNotFound(
                CodingKeys.profileID,
                DecodingError.Context(codingPath: container.codingPath, debugDescription: "Missing 'profile_id' or 'id' in CoreMemoryOwner")
            )
        }
        self.workspaceID = try container.decodeIfPresent(String.self, forKey: .workspaceID)
        self.conversationID = try container.decodeIfPresent(String.self, forKey: .conversationID)
        self.turnID = try container.decodeIfPresent(String.self, forKey: .turnID)
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.container(keyedBy: CodingKeys.self)
        try container.encode(kind, forKey: .kind)
        try container.encode(profileID, forKey: .profileID)
        try container.encodeIfPresent(workspaceID, forKey: .workspaceID)
        try container.encodeIfPresent(conversationID, forKey: .conversationID)
        try container.encodeIfPresent(turnID, forKey: .turnID)
    }
}

nonisolated public enum ChatMemoryNamespace: String, Codable, Equatable, Sendable { case longTerm = "long_term", userPreferences = "user_preferences" }
nonisolated public enum ChatMemoryRecordKind: String, Codable, Equatable, Sendable { case semantic, procedural }
nonisolated public enum ChatMemoryRetention: String, Codable, Equatable, Sendable { case durable, session, ephemeral }

nonisolated public struct ChatMemoryProvenance: Codable, Equatable, Sendable {
    public var source: String
    public var sourceID, model, route: String?
    public var conversationID, messageID: UUID?
    public init(source: String, sourceID: String? = nil, conversationID: UUID? = nil, messageID: UUID? = nil, model: String? = nil, route: String? = nil) {
        self.source = source; self.sourceID = sourceID; self.conversationID = conversationID; self.messageID = messageID; self.model = model; self.route = route
    }
}

nonisolated public struct ChatMemoryRecord: Codable, Equatable, Identifiable, Sendable {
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

nonisolated public struct ChatMemoryProfile: Codable, Equatable, Sendable {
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
    var skillLabels: [UUID: (title: String, summary: String)] = [:]
    var mcpStates: [UUID: AppleMCPServerState] = [:]

    func skillTitle(_ item: UserUploadedContextItem) -> String {
        skillLabels[item.id]?.title ?? item.name
    }

    func skillSummary(_ item: UserUploadedContextItem) -> String {
        skillLabels[item.id]?.summary ?? item.description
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

    private struct MemoryProfileMutex: @unchecked Sendable {
        private let lock = NSRecursiveLock()
        nonisolated func sync<T>(_ body: () throws -> T) rethrows -> T {
            lock.lock()
            defer { lock.unlock() }
            return try body()
        }
    }

    private let queue: MemoryProfileMutex
    private let uploadedDocumentsKey = "assistant.uploaded_documents"
    private let maxCharacters = 6_000
    private let applicationRuntime: IOSApplicationRuntime

    public convenience init() {
        guard let store = IOSApplicationRuntime.shared else { preconditionFailure("Nola Application runtime is unavailable") }
        self.init(applicationRuntime: store)
    }

    init(applicationRuntime: IOSApplicationRuntime) {
        self.queue = MemoryProfileMutex()
        self.applicationRuntime = applicationRuntime
    }

    public func loadProfile() -> ChatMemoryProfile {
        queue.sync {
            canonicalProjection()
        }
    }

    func loadCapabilityLibrary() throws -> ChatCapabilityLibrarySnapshot {
        try queue.sync {
            var labels: [UUID: (title: String, summary: String)] = [:]
            let skills = try applicationRuntime.listSkills().compactMap { record -> UserUploadedContextItem? in
                if let item = record.uploadedContextItem {
                    if record.localized != nil { labels[item.id] = (record.displayTitle, record.displaySummary) }
                    return item
                }
                if record.source == .builtIn {
                    return nil
                }
                throw IOSApplicationRuntimeError.rejected("Cannot decode Skill: \(record.id)")
            }
            var states: [UUID: AppleMCPServerState] = [:]
            let servers = try applicationRuntime.listMCPServers().map { record in
                guard let item = record.userMCPServer else {
                    throw IOSApplicationRuntimeError.rejected("Cannot decode MCP configuration: \(record.id)")
                }
                states[item.id] = record.state
                return item
            }
            return ChatCapabilityLibrarySnapshot(uploadedSkills: skills, mcpServers: servers, skillLabels: labels, mcpStates: states)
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
            let limit = GitHubSkillSource.url(expected?.record.instructionsRef) == nil ? maxCharacters * 8 : 200_000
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

/// What the last request of a chat used, as Core measured it.
nonisolated public struct ConversationContextUsage {
    public let estimatedTokenLimit, totalTokens: Int
    public var percentage: Int {
        estimatedTokenLimit > 0 ? Int(min(100, (Double(totalTokens) / Double(estimatedTokenLimit) * 100).rounded())) : 0
    }
    public var cacheInputTokens, cachedInputTokens, cacheWriteInputTokens: Int?
    public var promptCacheStatus, cacheDiagnosticRequestID, cacheDiagnosticAttemptID: String?
    public var cacheHitRateBps: UInt16?
    public var cacheReportedRequests, cacheUnreportedRequests: UInt64?
    public var hasCommittedTokenTotals = false
    public var contextIsEstimated = false
    var contextWindowTokens: Int? = nil
    var coreBreakdown: IOSConversationProjectionV1.ContextBreakdown? = nil
}

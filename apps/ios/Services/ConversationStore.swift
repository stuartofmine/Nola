// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

nonisolated public enum ChatRole: String, Codable, Sendable { case user, assistant, system }

nonisolated public struct CompactedMemoryEntry: Identifiable, Codable, Equatable, Sendable {
    public let id: UUID
    public let createdAt: Date
    public let summary, rawExcerpt: String
    public let archivedMessageIDs: [String]
    public let archiveID, archiveDigest, payloadDigest: String?

    public init(id: UUID = UUID(), createdAt: Date = Date(), summary: String, rawExcerpt: String, archivedMessageIDs: [String], archiveID: String? = nil, archiveDigest: String? = nil, payloadDigest: String? = nil) {
        self.id = id; self.createdAt = createdAt; self.summary = summary; self.rawExcerpt = rawExcerpt
        self.archivedMessageIDs = archivedMessageIDs; self.archiveID = archiveID; self.archiveDigest = archiveDigest; self.payloadDigest = payloadDigest
    }
}

nonisolated public struct ConversationAgentRoomOwner: Equatable, Sendable {
    public let roomID, participantID, agentID: String

    static func read(_ value: Any) throws -> Self {
        guard let fields = value as? [String: Any], Set(fields.keys) == ["room_id", "participant_id", "agent_id"],
              let room = fields["room_id"] as? String, UUID(uuidString: room) != nil,
              let participant = fields["participant_id"] as? String, UUID(uuidString: participant) != nil,
              let agent = fields["agent_id"] as? String, !agent.isEmpty else {
            throw IOSApplicationRuntimeError.rejected("Invalid canonical room ownership")
        }
        return Self(roomID: room, participantID: participant, agentID: agent)
    }
}

nonisolated public struct Conversation: Identifiable, Codable, Sendable {
    public let id: UUID
    public var title, language, modelSelectionID, modelUnavailableReason: String?
    public var createdAt, lastActiveAt: Date
    public var sessionMemory, knowledgePoints, wiki, executionBackend: String
    public var lastCompactedAt: Date?
    public var selectedPromptTemplateID: UUID?
    public var dataSourceOverrides: [String: Bool]
    public var selectedModelInfo: ModelInfo?
    var botIdentity: AppleBotReplyIdentity? = nil
    var botModelOverride: String? = nil
    var botReasoningEffort: String? = nil
    var botEnabled: Bool? = nil
    public var configurationRevision: Int64? = nil
    public fileprivate(set) var agentRoomOwner: ConversationAgentRoomOwner? = nil
    public var appearsInOrdinaryHistory: Bool { agentRoomOwner == nil }
    public var promptResponseStyle: PromptResponseStyle? = nil
    public var externalExecutionSessions: [String: String]
    public var persistenceEnabled: Bool
    public var permissionMode: ApplePermissionMode
    public var compactedMemoryEntries: [CompactedMemoryEntry]

    public init(id: UUID = UUID(), title: String? = nil, createdAt: Date = Date(), lastActiveAt: Date = Date(), language: String? = nil, sessionMemory: String = "", knowledgePoints: String = "", wiki: String = "", lastCompactedAt: Date? = nil, selectedPromptTemplateID: UUID? = nil, dataSourceOverrides: [String: Bool] = [:], selectedModelInfo: ModelInfo? = nil, executionBackend: String = "nola", externalExecutionSessions: [String: String] = [:], persistenceEnabled: Bool = true, permissionMode: ApplePermissionMode = .workspaceAuto, compactedMemoryEntries: [CompactedMemoryEntry] = []) {
        self.id = id; self.title = title; self.createdAt = createdAt; self.lastActiveAt = lastActiveAt; self.language = language
        self.sessionMemory = sessionMemory; self.knowledgePoints = knowledgePoints; self.wiki = wiki; self.lastCompactedAt = lastCompactedAt
        self.selectedPromptTemplateID = selectedPromptTemplateID; self.dataSourceOverrides = dataSourceOverrides
        self.selectedModelInfo = selectedModelInfo; self.executionBackend = executionBackend
        self.externalExecutionSessions = externalExecutionSessions; self.persistenceEnabled = persistenceEnabled
        self.permissionMode = permissionMode; self.compactedMemoryEntries = compactedMemoryEntries
    }

    private enum CodingKeys: String, CodingKey {
        case id, title, createdAt, lastActiveAt, language, sessionMemory, knowledgePoints, wiki, lastCompactedAt
        case selectedPromptTemplateID, dataSourceOverrides, modelSelectionID, promptResponseStyle, executionBackend
        case externalExecutionSessions, configurationRevision, persistenceEnabled, permissionMode, compactedMemoryEntries
    }

    public init(from decoder: Decoder) throws {
        let v = try decoder.container(keyedBy: CodingKeys.self)
        id = try v.decode(UUID.self, forKey: .id)
        title = try v.decodeIfPresent(String.self, forKey: .title)
        createdAt = try v.decode(Date.self, forKey: .createdAt)
        lastActiveAt = try v.decode(Date.self, forKey: .lastActiveAt)
        language = try v.decodeIfPresent(String.self, forKey: .language)
        sessionMemory = try v.decode(String.self, forKey: .sessionMemory)
        knowledgePoints = try v.decode(String.self, forKey: .knowledgePoints)
        wiki = try v.decode(String.self, forKey: .wiki)
        lastCompactedAt = try v.decodeIfPresent(Date.self, forKey: .lastCompactedAt)
        selectedPromptTemplateID = try v.decodeIfPresent(UUID.self, forKey: .selectedPromptTemplateID)
        dataSourceOverrides = try v.decode([String: Bool].self, forKey: .dataSourceOverrides)
        selectedModelInfo = nil
        modelSelectionID = try v.decodeIfPresent(String.self, forKey: .modelSelectionID)
        configurationRevision = try v.decodeIfPresent(Int64.self, forKey: .configurationRevision)
        promptResponseStyle = try v.decodeIfPresent(PromptResponseStyle.self, forKey: .promptResponseStyle)
        executionBackend = try v.decode(String.self, forKey: .executionBackend)
        externalExecutionSessions = try v.decode([String: String].self, forKey: .externalExecutionSessions)
        persistenceEnabled = try v.decode(Bool.self, forKey: .persistenceEnabled)
        permissionMode = v.contains(.permissionMode) ? try v.decode(ApplePermissionMode.self, forKey: .permissionMode) : .workspaceAuto
        compactedMemoryEntries = try v.decode([CompactedMemoryEntry].self, forKey: .compactedMemoryEntries)
    }
}

nonisolated public struct ConversationMessage: Identifiable, Codable, Sendable {
    var canonicalMessageID: String { meta?["nola.canonicalMessageID"] ?? id.uuidString }
    public let id, conversationId: UUID
    public let role: ChatRole
    public let text: String
    public let createdAt: Date
    public let meta: [String: String]?

    public init(id: UUID = UUID(), conversationId: UUID, role: ChatRole, text: String, createdAt: Date = Date(), meta: [String: String]? = nil) {
        self.id = id; self.conversationId = conversationId; self.role = role; self.text = text; self.createdAt = createdAt; self.meta = meta
    }
}

protocol ConversationContextStore {
    func prepareContextCompaction(conversationId: UUID) throws -> IOSContextCompactionSource
    func replaceContextSummary(source: IOSContextCompactionSource, summary: String) throws
}

nonisolated public enum ConversationMessageImportSource: String, Codable {
    case backupRestore = "backup_restore", remoteSync = "remote_sync", externalArchive = "external_archive"
}

nonisolated protocol ConversationPermissionStore: AnyObject {
    func setConversationPermission(_ command: SetConversationPermissionCommand) throws
}

/// The two texts that a person keeps with a chat.
nonisolated public struct ConversationNotes: Equatable, Sendable {
    public var points, wiki: String
    public init(points: String, wiki: String) { self.points = points; self.wiki = wiki }
    var fields: [String: Any] { ["keyPointsMarkdown": points, "wikiMarkdown": wiki] }
}

/// What Core holds after a save. `refused`: an edited text had also changed elsewhere, and the edit was not saved.
nonisolated public struct SavedConversationNotes: Equatable, Sendable { public let notes: ConversationNotes; public let refused: Bool }

nonisolated public protocol ConversationStore: AnyObject {
    func getMessages(conversationId: UUID, limit: Int) throws -> [ConversationMessage]
    func getConversation(conversationId: UUID) throws -> Conversation?
    func createConversation(title: String?, language: String?) throws -> Conversation
    func deleteConversation(conversationId: UUID) throws
    func exportConversation(conversationId: UUID) throws -> Data
    func getAllConversations() throws -> [Conversation]
    func updateConversationTitle(conversationId: UUID, title: String) throws
    func setPromptResponseStyle(conversationId: UUID, style: PromptResponseStyle?) throws
    func updateConversationMetadata(conversationId: UUID, language: String?, selectedPromptTemplateID: UUID?, dataSourceOverrides: [String: Bool]?) throws
    func updateConversationConfiguration(_ conversation: Conversation) throws
    /// Saves notes that were edited from `base`. Core refuses an edit of a text that changed elsewhere since.
    func saveConversationNotes(conversationId: UUID, _ notes: ConversationNotes, from base: ConversationNotes) throws -> SavedConversationNotes
    func upsertMessages(conversationId: UUID, messages: [ConversationMessage]) throws
    func importMessages(conversationId: UUID, messages: [ConversationMessage], source: ConversationMessageImportSource) throws
}

nonisolated extension ModelInfo {
    /// What Core is told about the model of a turn. Core decides what that model may read.
    var coreName: String? { isWebBackend ? nil : IOSConversationGenerationOverride.modelKey(for: self) }
}

nonisolated struct IOSConversationGenerationOverride: Equatable, Sendable {
    var maxContextLength, maxOutputTokens: Int?
    static func modelKey(for model: ModelInfo) -> String { model.isWebBackend ? "execution-host" : "\(model.isLocal ? "local" : "configured"):\(model.id)" }
    func applying(to defaults: ModelParameters) -> ModelParameters {
        var result = defaults
        if let maxContextLength { result.maxContextLength = maxContextLength }
        if let maxOutputTokens { result.maxOutputTokens = maxOutputTokens }
        return result
    }
    var isEmpty: Bool { maxContextLength == nil && maxOutputTokens == nil }
}

nonisolated protocol ConversationGenerationOverrideStore: AnyObject {
    func generationOverride(conversationId: UUID, modelKey: String) throws -> IOSConversationGenerationOverride
    func setGenerationOverride(conversationId: UUID, modelKey: String, override: IOSConversationGenerationOverride) throws
    func setGenerationOverride(conversationId: UUID, modelKey: String, override: IOSConversationGenerationOverride, expectedBaseline: IOSConversationGenerationOverride) throws
}

nonisolated struct IOSHostBotBinding: Sendable {
    let conversationID: UUID
    let identity: AppleBotReplyIdentity
    let permission: ApplePermissionMode
    let modelOverride: String?
}

nonisolated protocol ConfiguredConversationCreationStore: AnyObject, Sendable {
    func attachHostBot(_ binding: IOSHostBotBinding, model: ModelInfo, parameters: ModelParameters, recovering: Bool) throws
    func createConversation(title: String?, language: String?, permission: ApplePermissionMode?) throws -> Conversation
    func createConfiguredConversation(title: String?, language: String?, model: ModelInfo, parameters: ModelParameters, permission: ApplePermissionMode?) throws -> Conversation
    func selectConversationModel(conversationID: UUID, model: ModelInfo, initialParameters: ModelParameters) throws
}

nonisolated struct IOSConversationPermissionError: LocalizedError {
    var errorDescription: String? { String(localized: "chat.permission_state.unavailable") }
}

extension IOSApplicationRuntime {
    /// What a chat without a mode of its own uses.
    func defaultPermissionMode() -> ApplePermissionMode {
        (try? AppleDirectoryPreference(key: "assistant.default_permission_profile", fallback: ApplePermissionMode.workspaceAuto).read(from: self).value) ?? .workspaceAuto
    }

    func effectivePermissions(for owner: String) throws -> ApplePermissionMode {
        guard let control: AppleConversationControlState = try? executeQuery(
            AppleDynamicRPCCommand(type: "conversation_control_get", ["conversation_id": owner])
        ), let mode = ApplePermissionMode(rawValue: control.permissionProfile) else {
            throw IOSConversationPermissionError()
        }
        return mode
    }
}

nonisolated private struct ConversationStoreMutex: @unchecked Sendable {
    private let lock = NSRecursiveLock()
    nonisolated func sync<T>(execute body: () throws -> T) rethrows -> T {
        lock.lock()
        defer { lock.unlock() }
        return try body()
    }
}

nonisolated final class LocalConversationStore: Sendable, ConversationPermissionStore, ConversationStore, ConversationProjectionStore, ConfiguredConversationCreationStore,
    ConversationRemoteTurnStore, ConversationGenerationOverrideStore, ConversationParameterSnapshotStore, ConversationContextStore {
    private let queue = ConversationStoreMutex()
    private let applicationRuntime: IOSApplicationRuntime

    init(applicationRuntime: IOSApplicationRuntime? = IOSApplicationRuntime.shared) throws {
        guard let applicationRuntime else { throw IOSApplicationRuntimeError.applicationUnavailable }
        self.applicationRuntime = applicationRuntime
    }

    private func requireHeader(_ id: UUID, includeSourceOverrides: Bool = false) throws -> IOSCanonicalConversation {
        guard let stored = try applicationRuntime.loadConversationHeader(id: id.uuidString, includeSourceOverrides: includeSourceOverrides) else {
            throw IOSApplicationRuntimeError.rejected("Conversation not found")
        }
        return stored
    }

    func conversationAccess(for owner: UUID) throws -> IOSConversationAccess.Policy { try IOSConversationAccess.policy(owner.uuidString, runtime: applicationRuntime) }
    func allowedSystemSources(for owner: UUID) throws -> Set<String> { try IOSConversationAccess.systemSources(owner.uuidString, runtime: applicationRuntime).allowed }

    public func createConversation(title: String?, language: String?) throws -> Conversation {
        try createConversation(title: title, language: language, permission: .workspaceAuto)
    }

    func createConversation(title: String?, language: String?, permission: ApplePermissionMode?) throws -> Conversation {
        try queue.sync {
            let now = Date()
            let conversation = Conversation(title: title, createdAt: now, lastActiveAt: now, language: language,
                                            persistenceEnabled: true, permissionMode: permission ?? applicationRuntime.defaultPermissionMode())
            return try create(conversation, settings: settingsJSON(conversation, initialPermission: permission), permission: permission)
        }
    }

    public func getMessages(conversationId: UUID, limit: Int = 100) throws -> [ConversationMessage] {
        try readMessages(conversationID: conversationId, limit: limit, matching: nil)
    }

    func readMessages(conversationID: UUID, limit: Int, matching ids: Set<String>?) throws -> [ConversationMessage] {
        if ids?.isEmpty == true { return [] }
        var remaining = ids
        var pages: [[ConversationMessage]] = []
        var count = 0
        try applicationRuntime.readConversationWindows(
            id: conversationID.uuidString, pageSize: limit > 0 ? min(limit, 128) : 128
        ) { page in
            let rows = page.projection.messages.compactMap { message -> ConversationMessage? in
                if remaining != nil, remaining?.remove(message.messageID) == nil { return nil }
                return domainMessage(message, conversationID: conversationID)
            }
            pages.append(rows)
            count += rows.count
            return remaining?.isEmpty != true && (limit <= 0 || count < limit)
        }
        let sorted = pages.reversed().flatMap { $0 }
        return limit > 0 && sorted.count > limit ? Array(sorted.suffix(limit)) : sorted
    }

    func createConfiguredConversation(title: String?, language: String?, model: ModelInfo, parameters: ModelParameters,
                                      permission: ApplePermissionMode?) throws -> Conversation {
        try createConfiguredConversation(title: title, language: language, model: model, parameters: parameters,
                                        permission: permission, hostBot: nil)
    }

    func attachHostBot(_ binding: IOSHostBotBinding, model: ModelInfo, parameters: ModelParameters, recovering: Bool = false) throws {
        guard model.isWebBackend else { throw AppleRemoteHostClientError.invalidURL }
        // A local insert may already have committed before a failed read-back.
        // Only a retry with the same remote receipt may reuse it. Never rewrite
        // the existing conversation or borrow a matching UUID from another host.
        if recovering, try queue.sync(execute: {
            guard let header = try applicationRuntime.loadConversationHeader(id: binding.conversationID.uuidString)
            else { return false }
            let fields = try IOSConversationSettingsObject.decode(header.settingsJSON)
            let expected = try hostBinding(model)
            guard (fields["botId"] as? String) == binding.identity.id,
                  let stored = fields["executionHostBinding"] as? [String: Any],
                  NSDictionary(dictionary: stored).isEqual(to: expected) else {
                throw URLError(.badServerResponse)
            }
            return true
        }) { return }
        _ = try createConfiguredConversation(title: binding.identity.name, language: nil, model: model,
                                             parameters: parameters, permission: binding.permission, hostBot: binding)
    }

    private func createConfiguredConversation(title: String?, language: String?, model: ModelInfo,
                                              parameters: ModelParameters, permission: ApplePermissionMode?,
                                              hostBot: IOSHostBotBinding?) throws -> Conversation {
        try queue.sync {
            let now = Date()
            var conversation = Conversation(id: hostBot?.conversationID ?? UUID(), title: title, createdAt: now,
                                            lastActiveAt: now, language: language, persistenceEnabled: true,
                                            permissionMode: permission ?? applicationRuntime.defaultPermissionMode())
            conversation.selectedModelInfo = model.redactedForPersistence
            let key = IOSConversationGenerationOverride.modelKey(for: model)
            let initial = try settingsJSON(conversation, initialPermission: permission)
            var fields = try IOSConversationSettingsObject.decode(ConversationParameterSnapshot.updating(initial, modelKey: key, parameters: parameters, defaults: modelDefaults(for: key)))
            if let hostBot {
                fields["botId"] = hostBot.identity.id
                fields["botName"] = hostBot.identity.name
                fields["botAvatarColor"] = hostBot.identity.avatarColor
                fields["botAvatarImage"] = hostBot.identity.avatarImage
                fields["botModelOverride"] = hostBot.modelOverride
                fields["permissionProfile"] = hostBot.permission.rawValue
            }
            if model.isWebBackend { fields["executionHostBinding"] = try hostBinding(model) }
            else { fields["modelSelectionID"] = key }
            let json = String(decoding: try JSONSerialization.data(withJSONObject: fields, options: [.sortedKeys]), as: UTF8.self)
            return try create(conversation, settings: json, permission: permission)
        }
    }

    private func create(_ conversation: Conversation, settings: String, permission: ApplePermissionMode?) throws -> Conversation {
        let id = conversation.id.uuidString
        try applicationRuntime.createConversation(id: id, title: conversation.title ?? "", settingsJSON: settings, createdAtMs: conversation.createdAt.millisecondsSince1970, updatedAtMs: conversation.lastActiveAt.millisecondsSince1970)
        guard let created = try applicationRuntime.loadConversationHeader(id: id) else { throw IOSApplicationRuntimeError.rejected("Created conversation is unavailable") }
        let committed = try domainConversation(created)
        guard committed.id == conversation.id, permission == nil || committed.permissionMode == permission else {
            throw IOSConversationPermissionError()
        }
        return committed
    }

    func loadConversationProjection(conversationId: UUID) throws -> IOSConversationProjectionV1 {
        try queue.sync { try applicationRuntime.loadConversationProjectionV1(id: conversationId.uuidString) }
    }

    func selectConversationModel(conversationID: UUID, model: ModelInfo, initialParameters: ModelParameters) throws {
        try queue.sync {
            let stored = try requireHeader(conversationID)
            let key = IOSConversationGenerationOverride.modelKey(for: model)
            let defaults = try modelDefaults(for: key)
            var fields = try IOSConversationSettingsObject.decode(stored.settingsJSON)
            if (model.isWebBackend && fields["clientHostParameters"] != nil) || (fields["modelOverrides"] as? [String: Any])?[key] != nil {
                _ = try ConversationParameterSnapshot.read(stored.settingsJSON, modelKey: key, defaults: defaults)
            } else {
                guard fields["modelOverrides"] == nil || fields["modelOverrides"] is [String: Any] else { throw IOSApplicationRuntimeError.rejected("Invalid conversation parameters") }
                fields = try IOSConversationSettingsObject.decode(ConversationParameterSnapshot.updating(stored.settingsJSON, modelKey: key, parameters: initialParameters, defaults: defaults))
            }
            guard let revision = stored.configurationRevision else { throw IOSApplicationRuntimeError.rejected("Missing configuration revision") }
            func wire(_ fields: [String: Any]) throws -> [String: AgentCoreJSONValue] {
                try AppleJSONCodec.decoder.decode([String: AgentCoreJSONValue].self, from: JSONSerialization.data(withJSONObject: fields))
            }
            let parameters = model.isWebBackend ? fields["clientHostParameters"] as? [String: Any] : (fields["modelOverrides"] as? [String: Any])?[key] as? [String: Any]
            guard let parameters else { throw IOSApplicationRuntimeError.rejected("Missing selected model parameters") }
            let presentation = (fields["clientModelPresentation"] as? [String: Any])?[key] as? [String: Any] ?? [:]
            let selection: SelectConversationExecutionCommand<AgentCoreJSONValue>.Selection = model.isWebBackend
                ? .host(binding: try wire(hostBinding(model)), parameters: try wire(parameters), presentation: try wire(presentation))
                : .model(id: key, parameters: try wire(parameters), presentation: try wire(presentation))
            try applicationRuntime.selectConversationExecution(.init(input: .init(conversation_id: conversationID.uuidString, expected_revision: revision, selection: selection, updated_at_ms: Int64(Date().timeIntervalSince1970 * 1000)))).requireCommitted()
        }
    }

    func loadConversationProjectionWindow(conversationId: UUID, beforeOrdinal: Int64?, limit: Int, contentByteLimit: Int) throws -> IOSConversationProjectionWindowV1 {
        try queue.sync { try applicationRuntime.loadConversationProjectionWindowV1(id: conversationId.uuidString, beforeOrdinal: beforeOrdinal, limit: limit, contentByteLimit: contentByteLimit) }
    }

    func prepareRemoteSubmission(_ descriptor: IOSRemoteConversationTurnDescriptor) throws {
        try queue.sync { try IOSCanonicalRemoteConversationCommands.prepare(store: applicationRuntime, descriptor: descriptor) }
    }

    func executeRemoteJournalCommand(_ command: AgentCoreJSONValue) throws -> AgentCoreJSONValue {
        try queue.sync { try applicationRuntime.executeAgentCommand(command) }
    }

    @MainActor func bindAuxiliaryInvocation(_ invocation: LLMSummaryInvocation) -> LLMSummaryInvocation { invocation.usingLedger(applicationRuntime) }

    public func getConversation(conversationId: UUID) throws -> Conversation? {
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversationHeader(id: conversationId.uuidString, includeSourceOverrides: true) else { return nil }
            var conversation = try domainConversation(stored)
            // A resolved default is a read-time value. Leave modelSelectionID
            // empty so opening the conversation never pins the current account.
            guard conversation.selectedModelInfo == nil, conversation.modelSelectionID == nil,
                  conversation.executionBackend.isEmpty || conversation.executionBackend == "nola" else { return conversation }
            do {
                if conversation.botIdentity != nil {
                    let models = try ModelSelectionManager.availableModels(using: applicationRuntime)
                    conversation.selectedModelInfo = ModelSelectionManager.initialBotModel(
                        conversation.botModelOverride, from: models, using: applicationRuntime)
                    if conversation.selectedModelInfo == nil && conversation.botModelOverride != nil {
                        conversation.modelUnavailableReason = AppleBotText(Locale.current)("missingModel")
                    }
                } else {
                    conversation.selectedModelInfo = try ModelSelectionManager.defaultChatModel(using: applicationRuntime)
                }
            } catch {
                // History must remain readable if the default is unavailable.
                conversation.modelUnavailableReason = String(localized: "chat.model.unavailable_notice")
            }
            return conversation
        }
    }

    func generationOverride(conversationId: UUID, modelKey: String) throws -> IOSConversationGenerationOverride {
        try queue.sync { IOSConversationGenerationOverrides.read(try requireHeader(conversationId).settingsJSON, modelKey: modelKey) }
    }

    func conversationParameters(conversationId: UUID, modelKey: String) throws -> ModelParameters {
        try queue.sync { try ConversationParameterSnapshot.read(try requireHeader(conversationId).settingsJSON, modelKey: modelKey, defaults: modelDefaults(for: modelKey)) }
    }

    func setGenerationOverride(conversationId: UUID, modelKey: String, override value: IOSConversationGenerationOverride) throws {
        try updateGenerationOverride(conversationId: conversationId, modelKey: modelKey, value: value, expectedBaseline: nil)
    }

    func setGenerationOverride(conversationId: UUID, modelKey: String, override value: IOSConversationGenerationOverride, expectedBaseline: IOSConversationGenerationOverride) throws {
        try updateGenerationOverride(conversationId: conversationId, modelKey: modelKey, value: value, expectedBaseline: expectedBaseline)
    }

    private func updateGenerationOverride(conversationId: UUID, modelKey: String, value: IOSConversationGenerationOverride, expectedBaseline: IOSConversationGenerationOverride?) throws {
        try queue.sync {
            let stored = try requireHeader(conversationId)
            if let expectedBaseline, IOSConversationGenerationOverrides.read(stored.settingsJSON, modelKey: modelKey) != expectedBaseline {
                throw IOSApplicationRuntimeError.rejected(String(localized: "This draft changed in another window. Your local edits are kept; copy them before reopening the draft."))
            }
            let patch = try IOSConversationGenerationOverrides.patch(modelKey: modelKey, override: value)
            try patchConfiguration(stored: stored, patchJSON: patch)
        }
    }

    public func deleteConversation(conversationId: UUID) throws {
        try queue.sync { _ = try applicationRuntime.deleteConversation(id: conversationId.uuidString) }
        try FileConversationDraftRepository.scoped(to: applicationRuntime).remove(.conversation(conversationId))
    }

    public func updateConversationTitle(conversationId: UUID, title: String) throws {
        try queue.sync { try applicationRuntime.renameConversation(id: conversationId.uuidString, title: title, updatedAtMs: Date().millisecondsSince1970) }
    }

    func setSourceSelection(owner: UUID, source: String, allowed: Bool, model: String? = nil) throws {
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversationHeader(id: owner.uuidString) else { throw IOSApplicationRuntimeError.invalidResponse }
            if UUID(uuidString: source) != nil {
                try applicationRuntime.setDataSourceOverride(conversationID: stored.id, sourceID: source, value: allowed ? .enabled : .disabled, updatedAtMs: Date().millisecondsSince1970, model: model)
            } else {
                _ = try IOSConversationAccess.systemSources(stored.id, runtime: applicationRuntime, change: (source, allowed))
            }
        }
    }

    public func updateConversationMetadata(conversationId: UUID, language: String?, selectedPromptTemplateID: UUID?, dataSourceOverrides: [String: Bool]?) throws {
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversationHeader(id: conversationId.uuidString, includeSourceOverrides: true) else {
                throw NSError(domain: "LocalConversationStore", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.format("conversation_store.error.conversation_not_found_format", conversationId.uuidString)])
            }
            var conv = try domainConversation(stored)
            if let lang = language { conv.language = lang }
            if let tid = selectedPromptTemplateID { conv.selectedPromptTemplateID = tid }
            else if dataSourceOverrides != nil || language == nil { conv.selectedPromptTemplateID = nil }
            if let dataSourceOverrides {
                let now = Date().millisecondsSince1970
                for source in try applicationRuntime.listDataSources() {
                    let desired: IOSCanonicalDataSourceOverride = dataSourceOverrides[source.id].map { $0 ? .enabled : .disabled } ?? .inherit
                    if try applicationRuntime.dataSourceOverride(conversationID: conversationId.uuidString, sourceID: source.id) != desired {
                        try applicationRuntime.setDataSourceOverride(conversationID: conversationId.uuidString, sourceID: source.id, value: desired, updatedAtMs: now)
                    }
                }
                conv.dataSourceOverrides = dataSourceOverrides
            }
            conv.lastActiveAt = Date()
            try patchConfiguration(stored: stored, conversation: conv)
        }
    }

    func prepareContextMaintenance(source: IOSContextCompactionSource, input: AgentCoreContextPrepareInput) throws -> IOSContextMaintenancePlan {
        try queue.sync { try applicationRuntime.prepareContextMaintenance(source: source, input: input) }
    }

    func commitContextMaintenance(plan: IOSContextMaintenancePlan, validatedSource: IOSContextCompactionSource, currentInput: AgentCoreContextPrepareInput, summary: String) throws {
        try queue.sync { try applicationRuntime.commitContextMaintenance(plan: plan, validatedSource: validatedSource, currentInput: currentInput, summary: summary) }
    }

    func prepareContextCompaction(conversationId: UUID) throws -> IOSContextCompactionSource {
        try queue.sync { try applicationRuntime.prepareContextCompaction(conversationID: conversationId.uuidString) }
    }

    func replaceContextSummary(source: IOSContextCompactionSource, summary: String) throws {
        try queue.sync { try applicationRuntime.replaceContextSummary(source: source, summary: summary) }
    }

    func setConversationPermission(_ command: SetConversationPermissionCommand) throws {
        try queue.sync { try applicationRuntime.setConversationPermission(command).requireCommitted() }
    }

    public func updateConversationConfiguration(_ conversation: Conversation) throws {
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversationHeader(id: conversation.id.uuidString),
                  conversation.configurationRevision == stored.configurationRevision else {
                throw IOSApplicationRuntimeError.rejected("Conversation configuration changed; your edit is retained")
            }
            try patchConfiguration(stored: stored, conversation: conversation)
        }
    }

    public func saveConversationNotes(conversationId: UUID, _ notes: ConversationNotes, from base: ConversationNotes) throws -> SavedConversationNotes {
        try queue.sync {
            let patch: [String: Any] = ["knowledge": notes.fields.merging(["base": base.fields]) { $1 }]
            let result = try applicationRuntime.patchConversationConfiguration(
                id: conversationId.uuidString, expectedRevision: nil,
                patchJSON: String(decoding: JSONSerialization.data(withJSONObject: patch, options: [.sortedKeys]), as: UTF8.self),
                updatedAtMs: Date().millisecondsSince1970)
            if result.status != .conflict { try result.requireCommitted() }
            guard let stored = try applicationRuntime.loadConversationHeader(id: conversationId.uuidString) else {
                throw IOSApplicationRuntimeError.rejected("Conversation is unavailable.")
            }
            let now = try domainConversation(stored)
            return .init(notes: .init(points: now.knowledgePoints, wiki: now.wiki), refused: result.status == .conflict)
        }
    }

    public func setPromptResponseStyle(conversationId: UUID, style: PromptResponseStyle?) throws {
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversationHeader(id: conversationId.uuidString) else {
                throw IOSApplicationRuntimeError.rejected("Conversation not found: \(conversationId)")
            }
            try patchConfiguration(stored: stored, patchJSON: String(decoding: JSONSerialization.data(withJSONObject: ["promptResponseStyle": style.map { $0.rawValue as Any } ?? NSNull()]), as: UTF8.self))
        }
    }

    public func upsertMessages(conversationId: UUID, messages: [ConversationMessage]) throws {
        guard !messages.isEmpty else { return }
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversation(id: conversationId.uuidString) else { return }
            let existing = stored.messages.compactMap { domainMessage($0, conversationID: conversationId) }
            let existingIDs = Set(existing.map(\.id))
            let remoteIDs = Set(existing.compactMap { $0.meta?["remoteMessageId"] })
            let additions = messages.filter { !existingIDs.contains($0.id) && $0.meta?["remoteMessageId"].map { !remoteIDs.contains($0) } != false }
            guard !additions.isEmpty else { return }
            let start = stored.messages.count + 1
            try applicationRuntime.importConversationTranscript(
                importID: "remote-sync:\(conversationId.uuidString):\(stored.messages.count)",
                source: ConversationMessageImportSource.remoteSync.rawValue,
                conversationID: conversationId.uuidString,
                expectedMessageCount: stored.messages.count,
                messages: additions.enumerated().map { canonicalMessage($0.element, ordinal: Int64(start + $0.offset)) },
                importedAtMs: additions.map(\.createdAt).max()?.millisecondsSince1970 ?? Date().millisecondsSince1970
            )
        }
    }

    public func importMessages(conversationId: UUID, messages: [ConversationMessage], source: ConversationMessageImportSource) throws {
        guard !messages.isEmpty else { return }
        try queue.sync {
            guard let stored = try applicationRuntime.loadConversation(id: conversationId.uuidString) else {
                throw NSError(domain: "LocalConversationStore", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.format("conversation_store.error.conversation_not_found_format", conversationId.uuidString)])
            }
            let start = stored.messages.count + 1
            try applicationRuntime.importConversationTranscript(
                importID: "\(source.rawValue):\(conversationId.uuidString):\(stored.messages.count)",
                source: source.rawValue,
                conversationID: conversationId.uuidString,
                expectedMessageCount: stored.messages.count,
                messages: messages.enumerated().map { canonicalMessage($0.element, ordinal: Int64(start + $0.offset)) },
                importedAtMs: messages.map(\.createdAt).max()?.millisecondsSince1970 ?? Date().millisecondsSince1970
            )
        }
    }

    public func exportConversation(conversationId: UUID) throws -> Data {
        let payload: [String: Any] = ["conversation": try getConversation(conversationId: conversationId) as Any, "messages": try getMessages(conversationId: conversationId, limit: 0)]
        return try JSONSerialization.data(withJSONObject: payload.mapValues { encodableToJson($0) }, options: [.prettyPrinted, .sortedKeys])
    }

    public func getAllConversations() throws -> [Conversation] {
        try queue.sync {
            try applicationRuntime.listConversations().compactMap { summary in
                guard let stored = try applicationRuntime.loadConversationHeader(id: summary.id, includeSourceOverrides: true) else { return nil }
                return try domainConversation(stored)
            }
        }
    }

    private func patchConfiguration(stored: IOSCanonicalConversation, patchJSON: String) throws {
        guard let revision = stored.configurationRevision else { throw IOSApplicationRuntimeError.rejected("Missing configuration revision") }
        try applicationRuntime.patchConversationConfiguration(id: stored.id, expectedRevision: revision, patchJSON: patchJSON, updatedAtMs: Date().millisecondsSince1970).requireCommitted()
    }

    private func patchConfiguration(stored: IOSCanonicalConversation, conversation: Conversation) throws {
        let current = try domainConversation(stored)
        guard current.permissionMode == conversation.permissionMode else {
            throw IOSApplicationRuntimeError.rejected("Use the owner-bound permission command to change permissions")
        }
        let canonicalSourceIDs = Set(try applicationRuntime.listDataSources().map(\.id))
        func fields(_ value: Conversation) -> [String: Any] {
            [
                "language": value.language as Any? ?? NSNull(),
                "selectedPromptTemplateID": value.selectedPromptTemplateID?.uuidString as Any? ?? NSNull(),
                "dataSourceOverrides": value.dataSourceOverrides.filter { !canonicalSourceIDs.contains($0.key) },
                "executionBackend": value.executionBackend, "externalExecutionSessions": value.externalExecutionSessions,
                "persistenceEnabled": value.persistenceEnabled, "promptResponseStyle": value.promptResponseStyle?.rawValue as Any? ?? NSNull()
            ]
        }
        let before = fields(current), after = fields(conversation)
        var changed = after.filter { !NSDictionary(dictionary: ["v": $0.value]).isEqual(to: ["v": before[$0.key] ?? NSNull()]) }
        if changed["dataSourceOverrides"] != nil {
            let previous = before["dataSourceOverrides"] as? [String: Bool] ?? [:]
            let desired = after["dataSourceOverrides"] as? [String: Bool] ?? [:]
            var updates = desired.mapValues { $0 as Any }
            for key in previous.keys where desired[key] == nil { updates[key] = NSNull() }
            changed["dataSourceOverrides"] = updates
        }
        guard !changed.isEmpty else { return }
        try patchConfiguration(stored: stored, patchJSON: String(decoding: JSONSerialization.data(withJSONObject: changed, options: [.sortedKeys]), as: UTF8.self))
    }

    private func settingsJSON(_ conversation: Conversation, existingJSON: String? = nil, initialPermission: ApplePermissionMode? = nil) throws -> String {
        var settings = conversation
        if !settings.dataSourceOverrides.isEmpty {
            let canonicalIDs = Set(try applicationRuntime.listDataSources().map(\.id))
            settings.dataSourceOverrides = settings.dataSourceOverrides.filter { !canonicalIDs.contains($0.key) }
        }
        let encoded = try AppleJSONCodec.iso8601Encoder.encode(IOSConversationSettings(settings))
        var merged = try IOSConversationSettingsObject.decode(existingJSON)
        for key in IOSConversationSettings.ownedKeys { merged.removeValue(forKey: key) }
        merged.merge(try IOSConversationSettingsObject.decode(String(decoding: encoded, as: UTF8.self))) { _, new in new }
        if existingJSON == nil {
            merged["titleSource"] = (conversation.title ?? "").isEmpty ? "automatic" : "user"
            if let identity = conversation.modelSelectionID { merged["modelSelectionID"] = identity }
        }
        merged["promptResponseStyle"] = settings.promptResponseStyle.map { $0.rawValue as Any } ?? NSNull()
        merged.removeValue(forKey: "permissionMode")
        // Only a deliberate draft choice seeds a new conversation. Metadata
        // edits preserve an inherited profile and never write a UI fallback.
        if let initialPermission { merged["permissionModeRawValue"] = initialPermission.rawValue }
        merged.removeValue(forKey: "knowledgePoints"); merged.removeValue(forKey: "wiki")
        merged["knowledge"] = ["keyPointsMarkdown": settings.knowledgePoints, "wikiMarkdown": settings.wiki, "updatedAt": NSNull()]
        return String(decoding: try JSONSerialization.data(withJSONObject: merged, options: [.sortedKeys]), as: UTF8.self)
    }

    private func permissionMode(for owner: String, fields: [String: Any]) throws -> ApplePermissionMode {
        // Match Core's stored_permission precedence for conversation settings.
        // A missing profile inherits Core's default. A malformed value must block dispatch.
        for key in ["permissionModeRawValue", "permissionProfile", "permission_profile"] {
            guard let value = fields[key], !(value is NSNull) else { continue }
            guard let raw = value as? String else { throw IOSConversationPermissionError() }
            if raw.isEmpty { continue }
            guard let mode = ApplePermissionMode(rawValue: raw.trimmingCharacters(in: .whitespacesAndNewlines)) else {
                throw IOSConversationPermissionError()
            }
            return mode
        }
        return try applicationRuntime.effectivePermissions(for: owner)
    }

    private func domainConversation(_ stored: IOSCanonicalConversation) throws -> Conversation {
        let fields = try IOSConversationSettingsObject.decode(stored.settingsJSON)
        var conversation = Conversation(id: UUID(uuidString: stored.id) ?? UUID(), title: stored.title, createdAt: Date(millisecondsSince1970: stored.createdAtMs), lastActiveAt: Date(millisecondsSince1970: stored.updatedAtMs))
        conversation.permissionMode = try permissionMode(for: stored.id, fields: fields)
        if let owner = fields["agentRoomOwner"], !(owner is NSNull) { conversation.agentRoomOwner = try ConversationAgentRoomOwner.read(owner) }
        conversation.sessionMemory = fields["sessionMemory"] as? String ?? ""
        if let date = fields["lastCompactedAt"] as? String { conversation.lastCompactedAt = AppleJSONCodec.parseISO8601Date(date) }
        if let entries = fields["compactedMemoryEntries"] as? [Any] {
            conversation.compactedMemoryEntries = try AppleJSONCodec.iso8601Decoder.decode([CompactedMemoryEntry].self, from: JSONSerialization.data(withJSONObject: entries))
        }
        if let language = fields["language"] as? String { conversation.language = language }
        if let template = fields["selectedPromptTemplateID"] as? String { conversation.selectedPromptTemplateID = UUID(uuidString: template) }
        if let backend = fields["executionBackend"] as? String { conversation.executionBackend = backend }
        if let sessions = fields["externalExecutionSessions"] as? [String: String] { conversation.externalExecutionSessions = sessions }
        if let enabled = fields["persistenceEnabled"] as? Bool { conversation.persistenceEnabled = enabled }
        if let overrides = fields["dataSourceOverrides"] as? [String: Bool] { conversation.dataSourceOverrides = overrides }
        conversation.selectedModelInfo = nil
        conversation.modelSelectionID = fields["modelSelectionID"] as? String
        if let rawBotID = (fields["botId"] as? String) ?? (fields["bot_id"] as? String) {
            let trimmedBotID = rawBotID.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedBotID.isEmpty {
                let rawBotName = ((fields["botName"] as? String) ?? (fields["bot_name"] as? String) ?? "Bot")
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                let botColor = (fields["botAvatarColor"] as? String) ?? (fields["bot_avatar_color"] as? String)
                let botImage = (fields["botAvatarImage"] as? String) ?? (fields["bot_avatar_image"] as? String)
                conversation.botIdentity = AppleBotReplyIdentity(
                    id: trimmedBotID,
                    name: rawBotName.isEmpty ? "Bot" : rawBotName,
                    avatarColor: botColor,
                    avatarImage: botImage
                )
                let override = (fields["botModelOverride"] as? String)
                    ?? (fields["model_override"] as? String)
                    ?? (fields["selectedModelId"] as? String)
                let trimmedOverride = override?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                conversation.botModelOverride = trimmedOverride.isEmpty ? nil : trimmedOverride
                let rawEffort = (fields["botReasoningEffort"] as? String)
                    ?? (fields["bot_reasoning_effort"] as? String)
                    ?? (fields["reasoningEffort"] as? String)
                let trimmedEffort = rawEffort?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                conversation.botReasoningEffort = trimmedEffort.isEmpty ? nil : trimmedEffort
                if let enabled = (fields["botEnabled"] as? Bool) ?? (fields["bot_enabled"] as? Bool) {
                    conversation.botEnabled = enabled
                }
            }
        }
        conversation.configurationRevision = stored.configurationRevision
        if let knowledge = fields["knowledge"] as? [String: Any] {
            conversation.knowledgePoints = knowledge["keyPointsMarkdown"] as? String ?? conversation.knowledgePoints
            conversation.wiki = knowledge["wikiMarkdown"] as? String ?? conversation.wiki
        }
        if let identity = fields["modelSelectionID"] as? String {
            let parts = identity.split(separator: ":", maxSplits: 1).map(String.init)
            if parts.count == 2, ["configured", "local"].contains(parts[0]),
               let profile = try applicationRuntime.modelProfile(id: parts[1]),
               profile.runtime == (parts[0] == "local" ? "mlx" : "remote") {
                conversation.selectedModelInfo = ModelSelectionManager.modelInfo(from: profile)
            }
            if conversation.selectedModelInfo == nil {
                conversation.modelUnavailableReason = NSLocalizedString(
                    "chat.model.unavailable_notice",
                    value: "The conversation's selected model is unavailable. Select a model to continue; history is preserved.",
                    comment: "Shown when a conversation's persisted model is no longer configured"
                )
            }
        } else if let binding = fields["executionHostBinding"] as? [String: Any], let baseURL = binding["baseURL"] as? String {
            let hostDisplay = IOSPairedHostRoster.profile(forBaseURL: baseURL)?.computerName
                .trimmingCharacters(in: .whitespacesAndNewlines)
            let fallbackName = NSLocalizedString("chat.model.web_backend", value: "Remote Host", comment: "Web host model name")
            let name = (hostDisplay?.isEmpty == false ? hostDisplay! : fallbackName)
            conversation.selectedModelInfo = ModelInfo(id: "web-backend:local-host", name: name, source: "web", isLocal: false, baseURL: baseURL, tlsCertificateSHA256: binding["tlsCertificateSHA256"] as? String)
        }
        conversation.promptResponseStyle = (fields["promptResponseStyle"] as? String).flatMap(PromptResponseStyle.init(rawValue:))
        let overrides: [String: IOSCanonicalDataSourceOverride]
        if let bundled = stored.sourceOverrides {
            overrides = bundled
        } else {
            var values: [String: IOSCanonicalDataSourceOverride] = [:]
            for source in try applicationRuntime.listDataSources() {
                values[source.id] = try applicationRuntime.dataSourceOverride(conversationID: stored.id, sourceID: source.id)
            }
            overrides = values
        }
        for (id, override) in overrides {
            switch override {
            case .inherit: conversation.dataSourceOverrides.removeValue(forKey: id)
            case .enabled: conversation.dataSourceOverrides[id] = true
            case .disabled: conversation.dataSourceOverrides[id] = false
            }
        }
        return conversation
    }

    private func modelDefaults(for key: String) throws -> ModelParameters? {
        guard key != "execution-host" else { return nil }
        let parts = key.split(separator: ":", maxSplits: 1)
        guard parts.count == 2, parts[0] == "local" || parts[0] == "configured",
              let profile = try applicationRuntime.modelProfile(id: String(parts[1])),
              profile.runtime == (parts[0] == "local" ? "mlx" : "remote"),
              ModelSelectionManager.modelInfo(from: profile) != nil else {
            throw IOSApplicationRuntimeError.rejected("Selected model profile is unavailable")
        }
        return try ModelParameters.decodeProfile(profile.parametersJSON, inheriting: .defaults(isLocal: profile.runtime == "mlx"))
    }

    private func hostBinding(_ model: ModelInfo) throws -> [String: Any] {
        guard let baseURL = model.baseURL, let url = URLComponents(string: baseURL),
              ["http", "https"].contains(url.scheme ?? ""), url.host != nil,
              url.user == nil, url.password == nil, url.query == nil, url.fragment == nil else {
            throw IOSApplicationRuntimeError.rejected("Invalid execution Host connection")
        }
        var binding: [String: Any] = ["baseURL": baseURL]
        if let pin = model.tlsCertificateSHA256 { binding["tlsCertificateSHA256"] = pin }
        return binding
    }

    private func canonicalMessage(_ message: ConversationMessage, ordinal: Int64) -> IOSCanonicalConversationMessage {
        let canonicalID = message.canonicalMessageID
        let ts = message.createdAt.millisecondsSince1970
        return IOSCanonicalConversationMessage(
            id: canonicalID, runID: nil, role: message.role.rawValue, status: "completed", ordinal: ordinal, createdAtMs: ts, completedAtMs: ts,
            parts: [IOSCanonicalConversationPart(
                id: "\(canonicalID):text", kind: "text", ordinal: 1, state: "completed", contentText: message.text,
                contentJSON: message.meta.flatMap { try? String(decoding: AppleJSONCodec.encoder.encode($0), as: UTF8.self) },
                createdAtMs: ts, updatedAtMs: ts
            )]
        )
    }

    private func domainMessage(_ stored: IOSCanonicalConversationMessage, conversationID: UUID) -> ConversationMessage? {
        guard let role = ChatRole(rawValue: stored.role) else { return nil }
        let part = stored.parts.first(where: { $0.kind == "text" }) ?? stored.parts.first
        var meta = part?.contentJSON.flatMap { try? AppleJSONCodec.decoder.decode([String: String].self, from: Data($0.utf8)) } ?? [:]
        meta["nola.canonicalMessageID"] = stored.id
        return ConversationMessage(id: UUID(uuidString: stored.id) ?? IOSCanonicalMessageIdentity.stableUUID(for: stored.id), conversationId: conversationID, role: role, text: part?.contentText ?? "", createdAt: Date(millisecondsSince1970: stored.createdAtMs), meta: meta)
    }

    private func domainMessage(_ projected: IOSConversationProjectionV1.Message, conversationID: UUID) -> ConversationMessage? {
        let role: ChatRole
        switch projected.role { case .user: role = .user; case .assistant: role = .assistant; case .system: return nil }
        let text = projected.parts.compactMap { part -> String? in
            switch part {
            case .text(let value): return value.isDisclosed ? value.markdown : nil
            case .uiAction(let value): return value.summary
            case .historical(_, _, let projection): return projection.timelineText
            default: return nil
            }
        }.joined(separator: "\n\n")
        return ConversationMessage(id: UUID(uuidString: projected.messageID) ?? IOSCanonicalMessageIdentity.stableUUID(for: projected.messageID), conversationId: conversationID, role: role, text: text, createdAt: Date(millisecondsSince1970: projected.createdAtMs), meta: ["nola.canonicalMessageID": projected.messageID])
    }

    private func encodableToJson(_ v: Any) -> Any {
        guard let enc = v as? Encodable else { return "<not_encodable>" }
        do { return try JSONSerialization.jsonObject(with: AppleJSONCodec.iso8601Encoder.encode(AnyEncodable(enc)), options: []) }
        catch { return "<encoding_error>" }
    }
}

nonisolated enum IOSConversationSettingsObject {
    // A new, unbound draft can select permissions before there is a Host
    // session. Core mirrors a later permission PATCH into both spellings.
    // Never replay that mirror, a Bot policy or an inherited default.
    static func initialHostPermission(_ tail: IOSCanonicalConversation, confirmed: Conversation) throws -> ApplePermissionMode? {
        guard tail.messages.isEmpty, confirmed.botIdentity == nil else { return nil }
        let settings = try decode(tail.settingsJSON)
        guard settings["permissionProfile"] == nil, settings["permission_profile"] == nil,
              let raw = settings["permissionModeRawValue"] as? String, !raw.isEmpty else { return nil }
        guard ApplePermissionMode(rawValue: raw.trimmingCharacters(in: .whitespacesAndNewlines)) == confirmed.permissionMode else {
            throw IOSConversationPermissionError()
        }
        return confirmed.permissionMode
    }

    static func decode(_ json: String?) throws -> [String: Any] {
        guard let json else { return [:] }
        guard let object = try JSONSerialization.jsonObject(with: Data(json.utf8), options: [.fragmentsAllowed]) as? [String: Any] else {
            throw IOSApplicationRuntimeError.rejected("Conversation settings must be a JSON object")
        }
        return object
    }
}

nonisolated enum IOSConversationGenerationOverrides {
    static func read(_ json: String?, modelKey: String) -> IOSConversationGenerationOverride {
        guard let fields = try? IOSConversationSettingsObject.decode(json),
              let models = fields["modelOverrides"] as? [String: Any],
              let model = models[modelKey] as? [String: Any] else { return .init() }
        return .init(maxContextLength: model["maxContextLength"] as? Int, maxOutputTokens: model["maxOutputTokens"] as? Int)
    }

    static func patch(modelKey: String, override value: IOSConversationGenerationOverride) throws -> String {
        guard !modelKey.isEmpty else { throw IOSApplicationRuntimeError.rejected("Model key is required") }
        if let limit = value.maxContextLength, !ModelParameterLimits.remoteContextTokens.contains(limit) { throw IOSApplicationRuntimeError.rejected("Invalid context window") }
        if let limit = value.maxOutputTokens, !ModelParameterLimits.outputTokens.contains(limit) { throw IOSApplicationRuntimeError.rejected("Invalid output token limit") }
        // Core applies a JSON merge patch. Only an explicit null clears a limit.
        let limits: [String: Any] = [
            "maxContextLength": value.maxContextLength.map { $0 as Any } ?? NSNull(),
            "maxOutputTokens": value.maxOutputTokens.map { $0 as Any } ?? NSNull()
        ]
        let patch = ["modelOverrides": [modelKey: limits]]
        return String(decoding: try JSONSerialization.data(withJSONObject: patch, options: [.sortedKeys]), as: UTF8.self)
    }
}

nonisolated private struct IOSConversationSettings: Encodable {
    static let ownedKeys = ["version", "language", "sessionMemory", "knowledgePoints", "wiki", "lastCompactedAt", "selectedPromptTemplateID", "dataSourceOverrides", "selectedModelInfo", "executionBackend", "externalExecutionSessions", "persistenceEnabled", "permissionMode", "compactedMemoryEntries", "promptResponseStyle"]
    let version = 1
    let language: String?
    let sessionMemory, knowledgePoints, wiki, executionBackend: String
    let lastCompactedAt: Date?
    let selectedPromptTemplateID: UUID?
    let dataSourceOverrides: [String: Bool]
    let promptResponseStyle: PromptResponseStyle?
    let externalExecutionSessions: [String: String]
    let persistenceEnabled: Bool
    let permissionMode: ApplePermissionMode?
    let compactedMemoryEntries: [CompactedMemoryEntry]

    init(_ c: Conversation) {
        language = c.language; sessionMemory = c.sessionMemory; knowledgePoints = c.knowledgePoints; wiki = c.wiki
        lastCompactedAt = c.lastCompactedAt; selectedPromptTemplateID = c.selectedPromptTemplateID
        dataSourceOverrides = c.dataSourceOverrides; promptResponseStyle = c.promptResponseStyle
        executionBackend = c.executionBackend; externalExecutionSessions = c.externalExecutionSessions
        persistenceEnabled = c.persistenceEnabled; permissionMode = c.permissionMode; compactedMemoryEntries = c.compactedMemoryEntries
    }
}

nonisolated private extension Date {
    var millisecondsSince1970: Int64 { Int64((timeIntervalSince1970 * 1_000).rounded()) }
    init(millisecondsSince1970: Int64) { self.init(timeIntervalSince1970: TimeInterval(millisecondsSince1970) / 1_000) }
}

nonisolated private struct AnyEncodable: Encodable {
    private let _encode: (Encoder) throws -> Void
    init(_ enc: Encodable) { _encode = enc.encode }
    func encode(to encoder: Encoder) throws { try _encode(encoder) }
}

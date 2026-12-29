// SPDX-License-Identifier: AGPL-3.0-only
// A single Core snapshot supplies Today; no client-side permission discovery.
import Foundation

nonisolated struct IOSConversationDirectoryEntry: Identifiable, Sendable {
    let id: UUID
    let title: String
    let lastActiveAt: Date
    let knowledgePoints: String
    let wiki: String
    var sourceID: String? = nil
    var revision: Int64 = 0
    var shelf = AppleConversationShelf()
    var configurationRevision: Int64?
    var hostBaseURL: String?
    var hostCertificate: String?
    var workspaceRoot: String? = nil
    var createdAt: Date? = nil
    var lastUserMessageAt: Date? = nil
    var botId: String? = nil
    var botName: String? = nil
    var botAvatarColor: String? = nil
    var botAvatarImage: String? = nil
    var canonicalID: String { sourceID ?? id.uuidString }

    var hasKeyPoints: Bool { knowledgePoints.contains { !$0.isWhitespace } }
    var hasWiki: Bool { wiki.contains { !$0.isWhitespace } }
    var hasSavedKnowledge: Bool { hasKeyPoints || hasWiki }
    var knowledgePreview: String {
        let content = hasKeyPoints ? knowledgePoints : wiki
        return String(content.drop(while: \.isWhitespace).prefix(240))
    }

    var botReplyIdentity: AppleBotReplyIdentity? {
        guard let id = botId?.trimmingCharacters(in: .whitespacesAndNewlines), !id.isEmpty else { return nil }
        let name = botName?.trimmingCharacters(in: .whitespacesAndNewlines).nilIfEmptyBotDir ?? "Bot"
        return AppleBotReplyIdentity(id: id, name: name, avatarColor: botAvatarColor, avatarImage: botAvatarImage)
    }
}

private extension String {
    nonisolated var nilIfEmptyBotDir: String? { isEmpty ? nil : self }
}

nonisolated enum IOSWorkspaceReadFacts {
    /// Directory surfaces never need message bodies, model credentials or
    /// per-source permission reads from the full ConversationStore projection.
    static func conversationDirectory(runtime: IOSApplicationRuntime) throws -> [IOSConversationDirectoryEntry] {
        try conversationDirectory(runtime: runtime, summaries: runtime.listRootConversations())
    }

    static func conversationDirectory(runtime: IOSApplicationRuntime,
                                      summaries: [IOSCanonicalConversationSummary]) throws -> [IOSConversationDirectoryEntry] {
        var byID: [UUID: IOSConversationDirectoryEntry] = [:]
        for summary in summaries {
            try Task.checkCancellation()
            guard let id = UUID(uuidString: summary.id) else { continue }
            let settingsJSON: String?
            if let raw = summary.settingsJSON {
                settingsJSON = raw
            } else {
                let metadata = try runtime.executeAgentCommand(.object([
                    "type": .string("load_conversation_metadata"), "conversation_id": .string(summary.id)]))
                guard case .object(let fields) = metadata else { continue }
                settingsJSON = fields["settings_json"]?.stringScalar
            }
            let settings = try IOSConversationSettingsObject.decode(settingsJSON)
            let binding = settings["executionHostBinding"] as? [String: Any]
            if let owner = settings["agentRoomOwner"], !(owner is NSNull) {
                _ = try ConversationAgentRoomOwner.read(owner)
                continue
            }
            let trimmedWorkspace = summary.workspaceRoot?.trimmingCharacters(in: .whitespacesAndNewlines)
            let botId = (settings["botId"] as? String) ?? (settings["bot_id"] as? String)
            let botName = (settings["botName"] as? String) ?? (settings["bot_name"] as? String)
            let botAvatarColor = (settings["botAvatarColor"] as? String) ?? (settings["bot_avatar_color"] as? String)
            let botAvatarImage = (settings["botAvatarImage"] as? String) ?? (settings["bot_avatar_image"] as? String)
            let knowledge = settings["knowledge"] as? [String: Any]
            let candidate = IOSConversationDirectoryEntry(
                id: id, title: summary.title,
                lastActiveAt: Date(timeIntervalSince1970: Double(summary.updatedAtMs) / 1000),
                knowledgePoints: knowledge?["keyPointsMarkdown"] as? String ?? "",
                wiki: knowledge?["wikiMarkdown"] as? String ?? "", sourceID: summary.id,
                revision: summary.revision, shelf: summary.shelf,
                configurationRevision: summary.configurationRevision,
                hostBaseURL: binding?["baseURL"] as? String,
                hostCertificate: binding?["tlsCertificateSHA256"] as? String,
                workspaceRoot: trimmedWorkspace?.isEmpty == false ? trimmedWorkspace : nil,
                createdAt: Date(timeIntervalSince1970: Double(summary.createdAtMs) / 1000),
                lastUserMessageAt: summary.lastUserMessageAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000) },
                botId: botId, botName: botName, botAvatarColor: botAvatarColor, botAvatarImage: botAvatarImage
            )
            if let existing = byID[id] {
                // Case-variant duplicate row (e.g. lowercase Bot session + uppercase iOS shadow):
                // prefer the entry carrying Bot identity, or the more recently active / higher revision one.
                let existingHasBot = existing.botId?.isEmpty == false
                let candidateHasBot = candidate.botId?.isEmpty == false
                let takeCandidate: Bool
                if candidateHasBot != existingHasBot {
                    takeCandidate = candidateHasBot
                } else if candidate.lastActiveAt != existing.lastActiveAt {
                    takeCandidate = candidate.lastActiveAt > existing.lastActiveAt
                } else {
                    takeCandidate = candidate.revision > existing.revision
                }
                if takeCandidate {
                    byID[id] = candidate
                }
            } else {
                byID[id] = candidate
            }
        }
        return byID.values.sorted { $0.lastActiveAt > $1.lastActiveAt }
    }

    private static func read<T: Decodable>(_ runtime: IOSApplicationRuntime,
        command: [String: AgentCoreJSONValue], as: T.Type) throws -> T {
        let value = try runtime.executeAgentCommand(.object(command))
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(value))
    }
    static func activity(runtime: IOSApplicationRuntime, query: AppleActivityQuery) throws -> AppleActivityPage {
        let input = try JSONDecoder().decode(AgentCoreJSONValue.self, from: JSONEncoder().encode(query))
        return try read(runtime, command: ["type": .string("list_activity"), "input": input], as: AppleActivityPage.self)
    }
    static func activityDetail(runtime: IOSApplicationRuntime, entry: AppleActivityEntry) throws -> AppleActivityDetail? {
        try read(runtime, command: ["type": .string("load_activity_detail"),
            "conversation_id": .string(entry.conversation_id), "run_id": .string(entry.run_id),
            "assistant_message_id": .string(entry.assistant_message_id)], as: AppleActivityDetail?.self)
    }
    static func snapshot(runtime: IOSApplicationRuntime) throws -> AppleTodayFactsSnapshot<AgentCoreJSONValue> {
        try Task.checkCancellation()
        let value = try runtime.executeAgentCommand(.object([
            "type": .string("load_today_facts"),
            "input": .object([
                "conversation_offset": .signedInteger(0),
                "conversation_limit": .signedInteger(200),
                "queued_limit": .signedInteger(5),
            ]),
        ]))
        try Task.checkCancellation()
        return try JSONDecoder().decode(AppleTodayFactsSnapshot<AgentCoreJSONValue>.self,
            from: JSONEncoder().encode(value))
    }
}

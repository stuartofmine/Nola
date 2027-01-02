// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Observation

nonisolated private struct IOSBotListCommand: Encodable, Sendable {
    let type = "bots_list"
    /// Only those that a person can pick beside the message field.
    let in_composer: Bool
}

nonisolated private struct IOSBotConversationCreateCommand: Encodable, Sendable {
    let type = "bot_conversation_create"
    let bot_id: String
    let conversation_id: String
}

nonisolated private struct IOSBotChooseCommand: Encodable, Sendable {
    let type = "conversation_choose_bot"
    let bot_id, conversation_id: String?
}

nonisolated private struct IOSBotConversationChosen: Decodable, Sendable {
    let conversation_id: String
}

nonisolated struct IOSBotRecord: Decodable, Identifiable, Equatable, Sendable {
    let id: String
    let name: String
    let description: String
    let avatar_color: String?
    let avatar_image: String?
    let workspace_path: String?
    let model_override: String?
    /// Core: the chosen model was removed or turned off.
    let model_missing: Bool?
    let reasoning_effort: String?
    let permission_profile: String?
    let enabled: Bool?
    let updated_at_ms: Int64?
    let mobile_accessible: Bool?
    let show_in_composer: Bool?
    let tags: [String]?
    let capabilities: AppleBotCapabilities?
}

nonisolated private struct IOSBotListEnvelope: Decodable, Sendable {
    let bots: [IOSBotRecord]
}

nonisolated private struct IOSBotConversationCreated: Decodable, Sendable {
    let conversation_id: String
    let bot: IOSBotRecord?
}

nonisolated enum IOSRemoteBotAPI {
    static func list(_ client: AppleRemoteHostEndpoint, inComposer: Bool = false) async throws -> [IOSBotRecord] {
        let url = client.url(path: "bots")
        let response = try await AppleRemoteHostHTTP.sendDecodable(
            IOSBotListEnvelope.self, endpoint: client,
            url: inComposer ? url.appending(queryItems: [.init(name: "in_composer", value: "1")]) : url, timeout: 10
        )
        return response.bots
    }

    static func create(_ client: AppleRemoteHostEndpoint, botID: String, id: UUID) async throws -> IOSHostBotBinding {
        guard !botID.isEmpty, ![".", ".."].contains(botID), !botID.contains("/") else {
            throw URLError(.badURL)
        }
        let url = client.url(path: "bots").appending(component: botID).appending(component: "conversations")
        let receipt = try await AppleRemoteHostHTTP.sendDecodable(
            IOSBotConversationCreated.self, endpoint: client, url: url, method: "POST", timeout: 15,
            jsonBody: ["conversation_id": id.uuidString], encryptBody: true
        )
        guard UUID(uuidString: receipt.conversation_id) == id,
              let bot = receipt.bot, bot.id == botID,
              let permission = ApplePermissionMode(rawValue: bot.permission_profile ?? "workspace_auto")
        else { throw URLError(.badServerResponse) }
        return IOSHostBotBinding(
            conversationID: id,
            identity: AppleBotReplyIdentity(id: bot.id, name: bot.name, avatarColor: bot.avatar_color, avatarImage: bot.avatar_image),
            permission: permission, modelOverride: bot.model_override
        )
    }
}

/// The Bots of this iPhone and of the connected computer, and how a conversation with one starts.
@MainActor @Observable
final class IOSBotDirectory {
    private(set) var localBots: [IOSBotRecord] = []
    private(set) var hostBots: [IOSBotRecord] = []
    private(set) var hostName: String?
    private(set) var loading = true
    private(set) var startingBot: (id: String, fromHost: Bool)?
    var errorMessage: String?
    @ObservationIgnored private var listedHostID: String?
    @ObservationIgnored private var loadRevision = 0
    // A conversation that the computer made and this iPhone has not saved yet.
    @ObservationIgnored private var pendingHostBot: (host: String, binding: IOSHostBotBinding)?

    private func activeHostCredentials() -> (hostID: String, baseURL: URL, token: String, name: String, pinnedSHA256: String?)? {
        guard let host = WebAgentProvider.activePairedHostCredentials(), !host.hostID.isEmpty else { return nil }
        return (host.hostID, host.baseURL, host.token, host.displayName, host.pinnedCertificateSHA256)
    }

    func load(_ container: ServiceContainer, retry: Bool = false, inComposer: Bool = false) async {
        loadRevision &+= 1
        let revision = loadRevision
        loading = true
        errorMessage = nil
        defer { if loadRevision == revision { loading = false } }

        do {
            let envelope: IOSBotListEnvelope = try await container.applicationRuntime.executeQueryAsync(IOSBotListCommand(in_composer: inComposer))
            guard !Task.isCancelled, revision == loadRevision else { return }
            localBots = envelope.bots
        } catch {
            guard !Task.isCancelled, revision == loadRevision else { return }
            errorMessage = error.localizedDescription
        }
        // Local bots are ready immediately; do not block local Bot creation while probing a remote Host.
        if loadRevision == revision { loading = false }

        guard let host = activeHostCredentials() else {
            clearHostBots()
            return
        }
        if listedHostID != host.hostID { clearHostBots() }
        do {
            let client = try WebAgentProvider.makeEndpoint(
                baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedSHA256
            )
            let bots = try await IOSHostReadGate.read(from: host.baseURL, retry: retry) {
                try await IOSRemoteBotAPI.list(client, inComposer: inComposer)
            }
            guard !Task.isCancelled, revision == loadRevision else { return }
            guard activeHostCredentials()?.hostID == host.hostID else {
                clearHostBots()
                return
            }
            hostBots = bots
            listedHostID = host.hostID
            hostName = host.name
        } catch {
            guard !Task.isCancelled, revision == loadRevision else { return }
            clearHostBots()
        }
    }

    private func clearHostBots() {
        hostBots = []
        listedHostID = nil
        hostName = nil
    }

    private func startOnHost(_ bot: IOSBotRecord, _ container: ServiceContainer) async throws -> String {
        guard let host = activeHostCredentials(), host.hostID == listedHostID,
              let store = container.conversationStore as? any ConfiguredConversationCreationStore else {
            throw URLError(.notConnectedToInternet)
        }
        let settings = try await WebAgentProvider.fetchHostAgentSettings(
            baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedSHA256,
            modelsOnly: true, expectedHostID: host.hostID, retry: true
        )
        guard settings.host_identity?.id == host.hostID,
              settings.host_identity?.permission_protocol_version == WebAgentProvider.hostPermissionProtocolVersion,
              activeHostCredentials()?.hostID == host.hostID else {
            throw URLError(.badServerResponse)
        }
        let binding: IOSHostBotBinding
        let recovering: Bool
        if let pending = pendingHostBot, pending.host == host.hostID, pending.binding.identity.id == bot.id {
            binding = pending.binding
            recovering = true
        } else {
            recovering = false
            let client = try WebAgentProvider.makeEndpoint(
                baseURL: host.baseURL, token: host.token, pinnedCertificateSHA256: host.pinnedSHA256
            )
            binding = try await IOSRemoteBotAPI.create(client, botID: bot.id, id: UUID())
            pendingHostBot = (host.hostID, binding)
        }
        guard let current = activeHostCredentials(), current.hostID == host.hostID,
              current.baseURL == host.baseURL, current.pinnedSHA256 == host.pinnedSHA256 else {
            throw URLError(.notConnectedToInternet)
        }
        let model = ModelSelectionManager.webBackendModel(
            baseURL: host.baseURL.absoluteString, pinnedCertificateSHA256: host.pinnedSHA256
        )
        let parameters = ModelParametersStore.shared.loadParameters(for: model.id, isLocal: false)
        try await Task.detached(priority: .userInitiated) {
            try store.attachHostBot(binding, model: model, parameters: parameters, recovering: recovering)
        }.value
        pendingHostBot = nil
        return binding.conversationID.uuidString
    }

    /// Start a new conversation with a Bot. Nil when it did not work; `errorMessage` says why.
    func start(_ bot: IOSBotRecord, fromHost: Bool, _ container: ServiceContainer) async -> String? {
        await change(to: bot, fromHost: fromHost) {
            if fromHost { return try await startOnHost(bot, container) }
            // The same Core header resolver initializes the model when
            // opening any unconfigured Bot conversation, including this one.
            let created: IOSBotConversationCreated = try await container.applicationRuntime.executeMutationAsync(
                IOSBotConversationCreateCommand(bot_id: bot.id, conversation_id: UUID().uuidString))
            return created.conversation_id
        }
    }

    /// Picked beside the message field; nil leaves the Bot. Core changes a conversation without
    /// messages and answers with another one otherwise. A Bot of the computer always gets its own.
    func choose(_ bot: IOSBotRecord?, fromHost: Bool, in conversation: UUID?, _ container: ServiceContainer) async -> String? {
        if fromHost, let bot { return await start(bot, fromHost: true, container) }
        return await change(to: bot, fromHost: false) {
            let choice: IOSBotConversationChosen = try await container.applicationRuntime.executeMutationAsync(
                IOSBotChooseCommand(bot_id: bot?.id, conversation_id: conversation?.uuidString))
            return choice.conversation_id
        }
    }

    private func change(to bot: IOSBotRecord?, fromHost: Bool, _ run: () async throws -> String) async -> String? {
        guard startingBot == nil, bot?.enabled != false else { return nil }
        startingBot = (bot?.id ?? "", fromHost)
        errorMessage = nil
        defer { startingBot = nil }
        do { return try await run() }
        catch IOSApplicationRuntimeError.rejected("bot_paused") { errorMessage = AppleBotText(.current)("paused") }
        catch IOSApplicationRuntimeError.rejected("bot_settings_changed") { errorMessage = AppleBotText(.current)("createFailed") }
        catch { errorMessage = error.localizedDescription }
        return nil
    }
}

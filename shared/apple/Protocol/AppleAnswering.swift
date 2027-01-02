// SPDX-License-Identifier: AGPL-3.0-only
import Combine
import Foundation

/// How Nola answers in every chat: one of the styles of Core, and what the person wrote for all chats.
nonisolated struct AppleAnswering: Decodable, Equatable, Sendable {
    struct Style: Decodable, Equatable, Identifiable, Sendable { let id, name: String }
    var style, instructions: String
    let styles: [Style]

    enum CodingKeys: String, CodingKey { case style = "response_style", instructions = "custom_instructions", styles = "response_styles" }
}

/// A message that holds every word of a search, also one that is not loaded here.
nonisolated struct AppleChatSearchHit: Decodable, Equatable, Identifiable, Sendable {
    let messageID, partID, name, snippet: String
    var id: String { messageID }

    enum CodingKeys: String, CodingKey { case messageID = "message_id", partID = "part_id", name, snippet }
}

nonisolated extension AppleApplicationCommandExecutor {
    func loadAnswering() throws -> AppleAnswering {
        try executeCommand(AppleDynamicRPCCommand(type: "assistant_defaults", ["locale": ComposerCommand.locale]))
    }

    func saveAnswering(style: String? = nil, instructions: String? = nil) throws -> AppleAnswering {
        try executeCommand(AppleDynamicRPCCommand(type: "assistant_defaults_set", [
            "locale": ComposerCommand.locale, "response_style": style, "custom_instructions": instructions,
        ]))
    }

    /// What a paired computer hears about the person of this device.
    func answeringForPairedComputer(conversationID: String?) throws -> [String: String] {
        try executeCommand(AppleDynamicRPCCommand(type: "answering_for_paired_computer", ["conversation_id": conversationID]))
    }

    func searchChat(_ conversationID: String, for query: String) throws -> [AppleChatSearchHit] {
        try executeCommand(AppleDynamicRPCCommand(type: "search_conversation_text", [
            "conversation_id": conversationID, "query": query, "locale": ComposerCommand.locale,
        ]))
    }
}

@MainActor
final class AppleAnsweringPresentation: ObservableObject {
    @Published private(set) var answering: AppleAnswering?
    @Published private(set) var failed = false
    private let core: any AppleApplicationCommandExecutor
    private var last: Task<Bool, Never>?

    init(_ core: any AppleApplicationCommandExecutor) { self.core = core }

    func load() { ask { try $0.loadAnswering() } }

    func choose(_ style: String) {
        guard answering?.style != style else { return }
        answering?.style = style
        ask { try $0.saveAnswering(style: style) }
    }

    /// True once Core has the text.
    func write(_ instructions: String) async -> Bool { await ask { try $0.saveAnswering(instructions: instructions) }.value }

    /// One after the other, so that an older answer never covers a newer choice.
    @discardableResult
    private func ask(_ question: @escaping @Sendable (any AppleApplicationCommandExecutor) throws -> AppleAnswering) -> Task<Bool, Never> {
        let core = core, before = last
        let task = Task { [weak self] in
            _ = await before?.value
            let answer = await Task.detached(priority: .userInitiated) { Result { try question(core) } }.value
            guard let self else { return false }
            if case .success(let saved) = answer { self.answering = saved; self.failed = false; return true }
            // Shows again what Core has, not the choice that failed.
            if let now = await Task.detached(operation: { try? core.loadAnswering() }).value { self.answering = now }
            self.failed = true
            return false
        }
        last = task
        return task
    }
}

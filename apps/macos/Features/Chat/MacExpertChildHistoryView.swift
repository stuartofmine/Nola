// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import Observation

struct MacExpertChildPresentation: Identifiable {
    let parentID: String
    let child: AppleExpertChildConversation
    let sourceID: ObjectIdentifier
    var remoteIdentity: String? = nil
    var id: String { parentID + ":" + child.id + ":" + (remoteIdentity ?? String(describing: sourceID)) }
}

/// Reads one expert conversation from this Mac, or from the host the conversation was copied from.
struct MacExpertHistorySource {
    let repository: MacCanonicalConversationRepository
    let remoteHost: any MacRemoteAgentRunning
    var databaseURL: URL { repository.databaseURL }

    private func target(childID: String, source: AppleConversationSourceOwner) throws -> MacRemoteSubmissionTarget? {
        guard try repository.conversationSourceOwner(conversationID: childID) == source else { throw MacApplicationPortError.invalidResponse }
        switch source {
        case .local: return nil
        case .unavailable: throw MacApplicationPortError.invalidResponse
        case .remote(let hostID, let epoch):
            let target = try remoteHost.captureSubmissionTarget()
            guard target.configuration.expectedHostID == hostID else { throw MacApplicationPortError.invalidResponse }
            return MacRemoteSubmissionTarget(configuration: target.configuration, clientID: target.clientID, expectedSourceStoreEpoch: epoch)
        }
    }
    func uiChanges(childID: String, source: AppleConversationSourceOwner, identity: AppleUISurfaceIdentity, baseRevision: UInt64?) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue> {
        guard identity.owner.conversation_id == childID else { throw MacApplicationPortError.invalidResponse }
        if let target = try target(childID: childID, source: source) {
            return try await remoteHost.readUISurfaceChanges(identity: identity, baseRevision: baseRevision, target: target)
        }
        let database = databaseURL
        return try await Task.detached { try MacApplicationPort.pooled(databaseURL: database).readUISurfaceChanges(identity: identity, baseRevision: baseRevision) }.value
    }
    func uiRevision(childID: String, source: AppleConversationSourceOwner, reference: AppleUISurfaceReference) async throws -> AppleUISnapshot<MacCanonicalJSONValue>? {
        guard reference.identity.owner.conversation_id == childID else { throw MacApplicationPortError.invalidResponse }
        if let target = try target(childID: childID, source: source) {
            return try await remoteHost.readUISurfaceRevision(reference, target: target)
        }
        let database = databaseURL
        return try await Task.detached { try MacApplicationPort.pooled(databaseURL: database).readUISurfaceRevision(identity: reference.identity, revision: reference.revision) }.value
    }
}

/// The existing canonical transcript reader, without a composer or execution actions.
struct MacExpertChildHistoryView: View {
    let presentation: MacExpertChildPresentation
    let source: MacExpertHistorySource?
    var remoteRead: ((Int64?) async throws -> MacExpertChildHistoryReader.Page)? = nil
    var remoteText: ((MacAssistantJournalCursor) async throws -> String?)? = nil
    let continueInParent: () async throws -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var reader: MacExpertChildHistoryReader?
    @State private var error: String?
    @State private var continuing = false

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(presentation.child.title).font(.headline).lineLimit(2)
                    Text(presentation.child.isCurrent && presentation.child.active
                         ? "Expert conversation · read only" : "Previous expert configuration · read only")
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction).buttonStyle(MacActionButtonStyle())
            }.padding(16)
            Divider()
            if let reader {
                MacTranscriptView(conversationID: presentation.child.conversationID,
                    messages: reader.messages, isRunning: false, liveActivities: [], searchText: "", bottomClearance: 0,
                    onSendTaskGuidance: { _, _, _ in }, onRequestTaskCancellation: { _, _ in },
                    hasEarlierStoredMessages: reader.hasMore, isLoadingHistoryPage: reader.isLoading,
                    onLoadEarlierHistory: { Task { await reader.load(earlier: true) } },
                    readUIChanges: { identity, revision in
                        guard presentation.remoteIdentity == nil, let owner = reader.sourceOwner, let source else { throw MacApplicationPortError.invalidResponse }
                        return try await source.uiChanges(childID: presentation.child.id, source: owner, identity: identity, baseRevision: revision)
                    },
                    readUIRevision: { reference in
                        guard presentation.remoteIdentity == nil, let owner = reader.sourceOwner, let source else { throw MacApplicationPortError.invalidResponse }
                        return try await source.uiRevision(childID: presentation.child.id, source: owner, reference: reference)
                    },
                    readLocalSource: { presentation.remoteIdentity == nil && reader.sourceOwner == .local }, permitsFollowupUIActions: false)
                    .environment(\.macTranscriptReadOnly, true)
                    .overlay {
                        if reader.messages.isEmpty && !reader.isLoading && reader.error == nil {
                            ContentUnavailableView { Label("No expert messages yet", systemImage: "bubble.left") }
                        }
                    }
                    .accessibilityIdentifier("expert.child.transcript")
                if reader.isLoading { ProgressView().controlSize(.small).padding() }
                if let problem = reader.error {
                    HStack {
                        Text(problem).font(.caption).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
                        Button("Retry") { Task { await reader.load(earlier: !reader.messages.isEmpty) } }
                            .buttonStyle(MacActionButtonStyle()).disabled(reader.isLoading)
                    }.padding()
                }
            } else if error == nil { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) }
            if let error { Text(error).font(.callout).foregroundStyle(MacDesignColor.danger).textSelection(.enabled).padding() }
            if presentation.remoteIdentity == nil && presentation.child.isCurrent && presentation.child.active {
                Divider()
                HStack {
                    Spacer()
                    Button("Continue in main conversation") {
                        continuing = true; error = nil
                        Task { @MainActor in
                            do { try await continueInParent(); dismiss() }
                            catch { self.error = error.localizedDescription }
                            continuing = false
                        }
                    }.buttonStyle(MacActionButtonStyle()).disabled(continuing || reader == nil)
                        .accessibilityIdentifier("expert.child.continue")
                }.padding(12)
            }
        }.frame(minWidth: 560, minHeight: 480).background(MacDesignColor.canvas)
            .task(id: presentation.id) {
                if presentation.remoteIdentity != nil {
                    guard let remoteRead else {
                        error = String(localized: "Expert history is unavailable")
                        return
                    }
                    let value = MacExpertChildHistoryReader(parentID: presentation.parentID, childID: presentation.child.id, readJournal: remoteText, read: remoteRead)
                    reader = value
                    await value.load()
                    return
                }
                guard let database = source?.databaseURL else { error = String(localized: "Expert history is unavailable"); return }
                let parent = presentation.parentID, child = presentation.child.id
                let value = MacExpertChildHistoryReader(parentID: parent, childID: child, databaseURL: database) { before in
                    try await Task.detached {
                        try MacAgentRoomService(runtime: MacApplicationPort.pooled(databaseURL: database))
                            .childHistory(conversationID: parent, childID: child, beforeOrdinal: before)
                    }.value
                }
                reader = value
                await value.load()
            }
            .onDisappear { reader?.invalidate(); reader = nil }
    }
}


/// Owns one scoped read snapshot. It never constructs a workspace/execution owner.
@Observable @MainActor final class MacExpertChildHistoryReader {
    typealias Page = AppleExpertChildHistory<MacCanonicalConversationWindow>
    private let parentID: String
    private let childID: String
    private let databaseURL: URL?
    private let readJournal: ((MacAssistantJournalCursor) async throws -> String?)?
    private let read: (Int64?) async throws -> Page
    private var generation = UUID()
    private var room: (id: String, revision: Int64)?
    private var before: Int64?
    private(set) var messages: [MacChatMessage] = []
    private(set) var sourceOwner: AppleConversationSourceOwner?
    private(set) var hasMore = false
    private(set) var isLoading = false
    private(set) var error: String?
    init(parentID: String, childID: String, databaseURL: URL? = nil, readJournal: ((MacAssistantJournalCursor) async throws -> String?)? = nil, read: @escaping (Int64?) async throws -> Page) {
        self.parentID = parentID; self.childID = childID; self.databaseURL = databaseURL; self.read = read; self.readJournal = readJournal
    }
    func invalidate() { generation = UUID(); isLoading = false }
    func load(earlier: Bool = false) async {
        guard !isLoading, !earlier || hasMore else { return }
        let token = generation, cursor = earlier ? before : nil
        isLoading = true; error = nil
        defer { if generation == token { isLoading = false } }
        do {
            let page = try await read(cursor)
            guard generation == token, !Task.isCancelled else { return }
            try page.validate(parentID: parentID, childID: childID)
            guard page.window.projection.conversationID == childID,
                  sourceOwner == nil || sourceOwner == page.sourceOwner,
                  !earlier || (room?.id == page.roomID && room?.revision == page.roomRevision),
                  !page.window.hasMore || (page.window.beforeOrdinal != nil && !page.window.projection.messages.isEmpty),
                  cursor == nil || !page.window.hasMore || page.window.beforeOrdinal! < cursor! else { throw MacApplicationPortError.invalidResponse }
            let database = databaseURL
            let projected: [MacChatMessage]
            if let readJournal {
                let assistants = Set(page.window.projection.messages.filter { $0.role == .assistant }.map(\.messageID))
                var journal: [String: String] = [:]
                for cursor in page.window.assistantJournalHeads {
                    let key = cursor.identity.assistant_message_id
                    guard cursor.identity.conversation_id == childID, assistants.contains(key), journal[key] == nil else { throw MacApplicationPortError.invalidResponse }
                    journal[key] = try await readJournal(cursor) ?? ""
                }
                let text = journal
                projected = try await Task.detached {
                    try MacCanonicalConversationRepository.projectMessages(page.window, disclosedJournalText: text)
                }.value
            } else {
                projected = try await Task.detached {
                    try MacCanonicalConversationRepository.projectMessages(page.window, databaseURL: database, sourceOwner: page.sourceOwner)
                }.value
            }
            guard generation == token, !Task.isCancelled else { return }
            if earlier {
                guard Set(messages.map(\.id)).isDisjoint(with: projected.map(\.id)) else { throw MacApplicationPortError.invalidResponse }
                messages = projected + messages
            } else { messages = projected }
            sourceOwner = page.sourceOwner; room = (page.roomID, page.roomRevision)
            before = page.window.beforeOrdinal; hasMore = page.window.hasMore
        } catch { if generation == token && !Task.isCancelled { self.error = error.localizedDescription } }
    }
}

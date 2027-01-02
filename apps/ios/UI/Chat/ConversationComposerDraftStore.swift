// SPDX-License-Identifier: AGPL-3.0-only
// Conversation-local composer state; asynchronous imports never target selection.
import Foundation

nonisolated extension ComposerCommand {
    static func parseIOSInput(_ text: String) -> (command: Self?, argument: String)? {
        if let parsed = parse(text) { return parsed }
        guard text.first?.isWhitespace == true else { return nil }
        let trimmed = text.drop(while: \.isWhitespace)
        guard trimmed.first == "/", let parsed = parse(String(trimmed)), parsed.command == .btw else { return nil }
        return parsed
    }
}

struct ConversationComposerDraftStore {
    nonisolated enum Owner: Hashable, Codable, Sendable {
        case conversation(UUID)
        case unsent(UUID)
    }
    nonisolated struct Draft: Sendable {
        private(set) var textRevision = UUID()
        var text = "" { didSet { if text != oldValue { textRevision = UUID() } } }
        var mentions: [AppleDraftMention] = [] {
            didSet { if mentions != oldValue { textRevision = UUID() } }
        }
        var attachments: [ChatAttachmentDraft] = []
        var notice: String?
        var importID: UUID?
        var configuration: ModelConfiguration?
        var restored = false
    }
    nonisolated struct ModelConfiguration: Codable, Equatable, Sendable {
        enum Source: String, Codable, Sendable { case local, configured, host }
        let modelID: String
        let source: Source
        let parameters: ModelParameters
        init(modelID: String, source: Source, parameters: ModelParameters) {
            self.modelID = modelID; self.source = source; self.parameters = parameters
        }
        init(model: ModelInfo, parameters: ModelParameters) {
            self.init(modelID: model.id, source: model.isWebBackend ? .host : model.isLocal ? .local : .configured, parameters: parameters)
        }
    }
    struct Import: Equatable {
        let owner: Owner
        let id: UUID
    }
    private(set) var selected: Owner = .unsent(UUID())
    private var drafts: [Owner: Draft] = [:]
    // The temporary command lives only in the editor. Imports and model
    // changes still persist against the user's original text and mentions.
    private var beforeSideQuestion: [Owner: (text: String, mentions: [AppleDraftMention], revision: UUID?)] = [:]
    private let repository: (any ConversationDraftRepository)?
    var repositoryIdentity: UUID? { repository?.identity }
    private var ownerErrors: [Owner: String] = [:]
    private var writeErrors: [Owner: String] = [:]
    private(set) var persistenceError: String? {
        get { ownerErrors[selected] ?? writeErrors[selected] }
        set { ownerErrors[selected] = newValue }
    }

    init(repository: (any ConversationDraftRepository)? = nil) {
        self.repository = repository
        do {
            if let repository {
                selected = .unsent(try repository.pendingOwner())
                // Reopen the original canonical owner after a lost ACK. A
                // pending intent never authorizes a second submission.
                if let pending = try repository.pendingSubmissions().last(where: { $0.sourceOwner == selected }) {
                    selected = .conversation(pending.conversationID)
                }
                drafts[selected] = try repository.load(selected)
            }
        } catch { persistenceError = error.localizedDescription }
    }

    private func persistedDraft(_ owner: Owner) -> Draft? {
        guard var draft = drafts[owner] else { return nil }
        if let saved = beforeSideQuestion[owner] {
            draft.text = saved.text
            draft.mentions = saved.mentions
        }
        return draft
    }

    private mutating func persist(_ owner: Owner) {
        guard let draft = persistedDraft(owner) else { return }
        do { try repository?.save(draft, owner: owner) }
        catch { ownerErrors[owner] = error.localizedDescription }
    }

    var current: Draft {
        get { drafts[selected] ?? Draft() }
        set {
            let previous = drafts[selected]
            drafts[selected] = newValue
            let text = newValue.text
            if Self.isTemporaryQuestion(text) {
                if beforeSideQuestion[selected] == nil {
                    beforeSideQuestion[selected] = (previous?.text ?? "", previous?.mentions ?? [], previous?.textRevision)
                }
                if newValue.attachments == (previous?.attachments ?? []),
                   newValue.configuration == previous?.configuration { return }
            } else {
                beforeSideQuestion[selected] = nil
            }
            persist(selected)
        }
    }
    static func isTemporaryQuestion(_ text: String) -> Bool {
        ComposerCommand.isTemporaryQuestion(text)
    }
    nonisolated struct TextSubmissionTicket: Equatable, Sendable {
        let owner: Owner
        let revision: UUID
    }
    func textSubmissionTicket() -> TextSubmissionTicket {
        .init(owner: selected, revision: current.textRevision)
    }
    /// An acknowledgement owns only the submitted text and mention bindings.
    /// Selecting an expert can change the binding without changing the text.
    @discardableResult
    mutating func acknowledgeSubmittedText(_ ticket: TextSubmissionTicket) -> Bool {
        if let saved = beforeSideQuestion[ticket.owner], saved.revision == ticket.revision {
            beforeSideQuestion[ticket.owner] = ("", [], nil)
            persist(ticket.owner)
            return true
        }
        guard var draft = drafts[ticket.owner], draft.textRevision == ticket.revision else { return false }
        let saved = beforeSideQuestion.removeValue(forKey: ticket.owner)
        draft.text = saved?.text ?? ""
        draft.mentions = saved?.mentions ?? []
        drafts[ticket.owner] = draft
        persist(ticket.owner)
        return true
    }
    func draft(for owner: Owner) -> Draft? { drafts[owner] }
    mutating func recordWriteStatus(owner: Owner, detail: String?) {
        guard drafts[owner] != nil else { return }
        writeErrors[owner] = detail
    }

    mutating func select(_ conversationID: UUID?) {
        if let conversationID { selected = .conversation(conversationID) }
        else if case .conversation = selected {
            do { selected = .unsent(try repository?.newPendingOwner() ?? UUID()) }
            catch { selected = .unsent(UUID()); persistenceError = error.localizedDescription }
        }
        if drafts[selected] == nil {
            do { drafts[selected] = try repository?.load(selected) }
            catch { persistenceError = error.localizedDescription }
        }
    }

    /// Another conversation takes over the message being written. It is saved there before it leaves here.
    mutating func handOver(to conversationID: UUID) {
        let from = selected, target = Owner.conversation(conversationID)
        guard from != target, var moved = persistedDraft(from), moved.importID == nil,
              !moved.text.isEmpty || !moved.attachments.isEmpty else { return }
        moved.configuration = nil
        do { try repository?.save(moved, owner: target) }
        catch { persistenceError = error.localizedDescription; return }
        drafts[target] = moved
        beforeSideQuestion[from] = nil
        drafts[from] = Draft()
        persist(from)
    }

    mutating func bindPending(to conversationID: UUID) throws {
        guard case .unsent = selected else { return }
        let draft = current
        try repository?.movePendingDraft(persistedDraft(selected) ?? draft, from: selected, to: conversationID)
        let saved = beforeSideQuestion.removeValue(forKey: selected)
        drafts[selected] = nil
        selected = .conversation(conversationID)
        drafts[selected] = draft
        beforeSideQuestion[selected] = saved
    }

    mutating func beginImport() -> Import? {
        guard current.importID == nil else { return nil }
        let operation = Import(owner: selected, id: UUID())
        current.importID = operation.id
        current.notice = nil
        return operation
    }

    func accepts(_ operation: Import) -> Bool {
        drafts[operation.owner]?.importID == operation.id
    }

    @discardableResult
    mutating func finishImport(_ operation: Import, attachments: [ChatAttachmentDraft], notice: String?) -> Bool {
        guard accepts(operation), var draft = drafts[operation.owner] else { return false }
        draft.attachments = Array((draft.attachments + attachments).suffix(10))
        draft.notice = notice
        draft.importID = nil
        drafts[operation.owner] = draft
        persist(operation.owner)
        return true
    }

    func validateForSubmission() throws { try repository?.validateForSubmission(selected) }

    nonisolated struct Submission: Sendable {
        let ticket: ConversationDraftSubmissionTicket?
        let repository: (any ConversationDraftRepository)?
        let originalDraft: Draft
        func committed() throws { if let ticket { try repository?.commitSubmission(ticket) } }
    }

    mutating func prepareSubmission(to conversationID: UUID, identity: IOSCanonicalAgentTurnIdentity,
                                    configurationRevision: Int64?) throws -> Submission {
        try validateForSubmission()
        let originalDraft = current
        let sourceOwner = selected
        let ticket = try repository?.stageSubmission(owner: sourceOwner, conversationID: conversationID,
            userMessageID: identity.visibleUserMessageID, configurationRevision: configurationRevision, draft: current)
        beforeSideQuestion[sourceOwner] = nil
        drafts[sourceOwner] = nil
        ownerErrors[sourceOwner] = nil
        writeErrors[sourceOwner] = nil
        selected = .conversation(conversationID)
        drafts[selected] = Draft()
        // Never overwrite `.conversation` on disk here: `stageSubmission` captured `ticket.draftRevision`,
        // and persisting an empty `Draft()` before admission would bump the manifest revision to N+1,
        // breaking `commitSubmission(ticket)`'s CAS check and wiping the disk draft before admission.
        // Disk clearing is performed by `commitSubmission(ticket)` upon confirmed admission.
        return Submission(ticket: ticket, repository: repository, originalDraft: originalDraft)
    }

    /// Call only after a closed pre-admission rejection and canonical absence.
    /// A newer draft is never replaced, including edits from another scene.
    mutating func restoreRejectedSubmission(_ submission: Submission, conversationID: UUID) throws -> Bool {
        let owner = Owner.conversation(conversationID)
        let current = drafts[owner]
        if let current, !current.text.isEmpty || !current.attachments.isEmpty { return false }
        let stored: Draft?
        do {
            stored = try repository?.load(owner)
        } catch {
            // Retain the captured text in memory while storage is unavailable.
            // A failed read cannot authorize overwriting a newer disk revision.
            drafts[owner] = submission.originalDraft
            ownerErrors[owner] = error.localizedDescription
            throw error
        }
        let matchesUncommittedOriginal = stored.map {
            $0.text == submission.originalDraft.text
                && $0.mentions == submission.originalDraft.mentions
                && $0.attachments == submission.originalDraft.attachments
        } ?? false
        if let stored, !stored.text.isEmpty || !stored.attachments.isEmpty, !matchesUncommittedOriginal {
            return false
        }
        var draft = submission.originalDraft
        draft.configuration = current?.configuration ?? stored?.configuration ?? draft.configuration
        draft.restored = true
        drafts[owner] = draft
        if !matchesUncommittedOriginal {
            do { try repository?.save(draft, owner: owner) }
            catch {
                // Preserve the user's input for recovery. Do not retire the
                // original submission on a storage error or a CAS conflict.
                writeErrors[owner] = error.localizedDescription
                throw error
            }
        }
        if let ticket = submission.ticket { try submission.repository?.retireRejectedSubmission(ticket) }
        return true
    }

    @discardableResult
    mutating func submitted(to conversationID: UUID) -> Bool {
        if case .unsent = selected {
            do { try repository?.retire(selected) } catch { persistenceError = error.localizedDescription; return false }
        }
        beforeSideQuestion[selected] = nil
        drafts[selected] = nil
        ownerErrors[selected] = nil
        writeErrors[selected] = nil
        selected = .conversation(conversationID)
        drafts[selected] = Draft()
        persist(selected)
        return true
    }

    mutating func remove(_ conversationID: UUID) {
        beforeSideQuestion[.conversation(conversationID)] = nil
        drafts[.conversation(conversationID)] = nil
        do { try repository?.remove(.conversation(conversationID)) }
        catch { ownerErrors[.conversation(conversationID)] = error.localizedDescription }
    }

    mutating func cancelImports() {
        for owner in Array(drafts.keys) { drafts[owner]?.importID = nil }
    }
}

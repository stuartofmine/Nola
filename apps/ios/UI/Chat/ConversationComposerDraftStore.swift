// SPDX-License-Identifier: Apache-2.0
// Conversation-local composer state; asynchronous imports never target selection.
import Foundation

struct ConversationComposerDraftStore {
    nonisolated enum Owner: Hashable, Codable, Sendable {
        case conversation(UUID)
        case unsent(UUID)
    }
    nonisolated struct Draft: Sendable {
        private(set) var textRevision = UUID()
        var text = "" { didSet { if text != oldValue { textRevision = UUID() } } }
        var mentions: [AppleDraftMention] = []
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

    private mutating func persist(_ owner: Owner) {
        guard let draft = drafts[owner] else { return }
        do { try repository?.save(draft, owner: owner) }
        catch { ownerErrors[owner] = error.localizedDescription }
    }

    var current: Draft {
        get { drafts[selected] ?? Draft() }
        set { drafts[selected] = newValue; persist(selected) }
    }
    nonisolated struct TextSubmissionTicket: Equatable, Sendable {
        let owner: Owner
        let revision: UUID
    }
    func textSubmissionTicket() -> TextSubmissionTicket {
        .init(owner: selected, revision: current.textRevision)
    }
    /// An acknowledgement owns the original text revision, even if the user
    /// changed conversations or later typed the identical text again.
    @discardableResult
    mutating func acknowledgeSubmittedText(_ ticket: TextSubmissionTicket) -> Bool {
        guard var draft = drafts[ticket.owner], draft.textRevision == ticket.revision else { return false }
        draft.text = ""
        draft.mentions = []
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

    mutating func bindPending(to conversationID: UUID) throws {
        guard case .unsent = selected else { return }
        let draft = current
        try repository?.movePendingDraft(draft, from: selected, to: conversationID)
        drafts[selected] = nil
        selected = .conversation(conversationID)
        drafts[selected] = draft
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
        let stored = try repository?.load(owner)
        let matchesUncommittedOriginal = stored.map {
            $0.text == submission.originalDraft.text
                && $0.attachments == submission.originalDraft.attachments
        } ?? false
        if let stored, !stored.text.isEmpty || !stored.attachments.isEmpty, !matchesUncommittedOriginal {
            return false
        }
        var draft = submission.originalDraft
        draft.configuration = current?.configuration ?? stored?.configuration ?? draft.configuration
        draft.restored = true
        if !matchesUncommittedOriginal {
            try repository?.save(draft, owner: owner)
        }
        drafts[owner] = draft
        if let ticket = submission.ticket { try submission.repository?.retireRejectedSubmission(ticket) }
        return true
    }

    @discardableResult
    mutating func submitted(to conversationID: UUID) -> Bool {
        if case .unsent = selected {
            do { try repository?.retire(selected) } catch { persistenceError = error.localizedDescription; return false }
        }
        drafts[selected] = nil
        ownerErrors[selected] = nil
        writeErrors[selected] = nil
        selected = .conversation(conversationID)
        drafts[selected] = Draft()
        persist(selected)
        return true
    }

    mutating func remove(_ conversationID: UUID) {
        drafts[.conversation(conversationID)] = nil
        do { try repository?.remove(.conversation(conversationID)) }
        catch { ownerErrors[.conversation(conversationID)] = error.localizedDescription }
    }

    mutating func cancelImports() {
        for owner in Array(drafts.keys) { drafts[owner]?.importID = nil }
    }
}

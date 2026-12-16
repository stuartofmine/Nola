// SPDX-License-Identifier: Apache-2.0
// Both clients present the same Core receipts and serialize draft CAS writes per room.
import Foundation
import Combine
#if os(macOS)
import Observation
#endif

#if os(iOS)
typealias IOSRoomSubmissionWorkspace = AppleRoomWorkspace
typealias IOSRoomDraft = AppleRoomDraft
private let roomStrings: String? = nil
#else
typealias MacAgentRoomWorkspace = AppleRoomWorkspace
typealias MacRoomDraft = AppleRoomDraft
private let roomStrings: String? = "Chat"
#endif

@MainActor final class AppleRoomWorkspace: ObservableObject {
    typealias Pending = ApplePendingRoomSubmission

    let service: AppleAgentRoomService
    @Published var rooms: [AppleAgentRoomSnapshot] = []
    @Published var directory: [AppleAgentRoomService.Agent] = []
    @Published var selectedRoom: AppleAgentRoomSnapshot?
    @Published var drafts: [String: AppleRoomDraft] = [:]
    @Published var submissions: [String: [AppleAgentRoomService.Submission]] = [:]
    @Published var pending: [String: [Pending]] = [:]
    @Published var errors: [String: String] = [:]
    @Published var directoryError: String?
    @Published private(set) var conversationAssociation: AppleConversationRoomAssociation?
    @Published private(set) var expertResumeError: String?
    @Published var startingExecutions = Set<String>()

    var restoreEpoch: UInt64 = 0
    var selectionEpoch: UInt64 = 0
    var draftStorageRevisions: [String: Int64] = [:]
    var loadedDrafts = Set<String>()
    var savingDrafts: [String: Task<Void, Never>] = [:]
    var durablePendingIDs: [String: Set<String>] = [:]

    let executeOwner: (@MainActor (AppleAgentRoomService.Submission, AppleAgentRoomService.ExecutionIntent) async throws -> Void)?
    var prepareOwner: (@MainActor (AppleAgentRoomService.Submission) async throws -> AppleAgentRoomService.ExecutionIntent)?
    var recoverOwner: (@MainActor (AppleAgentRoomService.Submission, AppleAgentRoomService.ExecutionIntent) async throws -> Void)?
    var cancelPreparedOwner: (@MainActor (AppleAgentRoomService.Submission) async throws -> Void)?
    var deliveryTasks: [String: Task<Void, Never>] = [:]
    var routeSubmission: (@MainActor (AppleAgentRoomService.Submission, AppleAgentRoomSnapshot) async throws -> AppleAgentRoomService.Submission)?
    fileprivate var executionObservers: [String: Task<Void, Never>] = [:]

    #if os(macOS)
    var executionService: MacRoomExecutionService?
    var agentReasoningEfforts: (@MainActor (String) throws -> [String])?
    var agentModelOptions: (@MainActor () throws -> [MacChatModelOption])?
    var requiresMainSource = false
    @Published private(set) var mainSourceReady = false
    var mainCommand: (@MainActor (String?, MacCanonicalJSONValue) async throws -> MacCanonicalJSONValue)? {
        didSet { mainSourceReady = mainCommand != nil }
    }
    var mainIsRemote: (@MainActor () -> Bool)?
    var mainSourceEpoch: (@MainActor (String) -> String?)?
    var mainSourceIdentity: (@MainActor (String) -> String?)?
    fileprivate var mainConversationID: String?
    fileprivate var selectedSourceEpochs: [String: [String: String]] = [:]
    fileprivate var selectedSourceIDs: [String: [String: String]] = [:]
    fileprivate var mentionedExpertRevisions: [String: [String: Int64]] = [:]
    @Published var peerExchanges: [AppleExpertPeerView] = []
    @Published fileprivate var remotePeerContexts: Set<String> = []
    @Published fileprivate(set) var admissionError: String?
    @Published fileprivate(set) var resumableExpertMessages: [String: AppleExpertMessageManifest<MacCanonicalJSONValue>] = [:]
    @Published fileprivate(set) var resumingExpertMessage: String?
    fileprivate var admissionOwner: String?
    #elseif os(iOS)
    @Published var peerExchanges: [String: [AppleExpertPeerView]] = [:]
    @Published fileprivate(set) var recoverableExpertManifests: [String: AppleExpertMessageManifest<AgentCoreJSONValue>] = [:]
    @Published fileprivate(set) var resumingExpertMessages = Set<String>()
    fileprivate var visibleExpertMessageIDs = Set<String>()
    fileprivate var readingExpertRecovery = Set<String>()
    fileprivate var expertRecoveryNeedsRefresh = Set<String>()
    fileprivate var expertRecoveryRefreshTasks: [String: Task<Void, Never>] = [:]
    var resumePreparedExpertOwner: (@MainActor (String) async throws -> Bool)?
    #endif

    init(
        service: AppleAgentRoomService,
        executeOwner: (@MainActor (AppleAgentRoomService.Submission, AppleAgentRoomService.ExecutionIntent) async throws -> Void)? = nil
    ) {
        self.service = service
        self.executeOwner = executeOwner
    }

    fileprivate func loadVerifiedChildReceipt(
        roomID: String,
        entry: AppleExpertMessageEntry<RoomJSON>,
        parentMessageID: String,
        conversationID: String? = nil
    ) async throws -> AppleAgentRoomService.Submission {
        let child = entry.child_submission_id
        let service = service
        guard let receipt = try await Task.detached(operation: {
            try service.submission(roomID: roomID, submissionID: child)
        }).value,
              receipt.id == child,
              receipt.contextConversationID == entry.participant.context_conversation_id,
              receipt.selectedParticipantID == entry.participant.participant_id,
              receipt.input.parentMessageID == parentMessageID,
              conversationID == nil || receipt.input.conversationID == conversationID else {
            throw RoomServiceError.invalidResponse
        }
        return receipt
    }
}

extension AppleRoomWorkspace {
    func startSelected(_ receipt: AppleAgentRoomService.Submission) async {
        guard ["selected", "executing"].contains(receipt.state), let executeOwner,
              let prepareOwner, startingExecutions.insert(receipt.id).inserted else { return }
        defer {
            startingExecutions.remove(receipt.id)
            #if os(iOS)
            if let parent = receipt.input.parentMessageID,
               receipt.input.conversationID == conversationAssociation?.conversationID,
               receipt.input.roomID == conversationAssociation?.roomID { scheduleExpertRecoveryRefresh(parent) }
            #endif
        }
        let service = service
        do {
            let persisted = try await Task.detached { try service.executionIntent(receipt) }.value
            let intent: AppleAgentRoomService.ExecutionIntent
            if let persisted { intent = persisted } else { intent = try await prepareOwner(receipt) }
            var prepared = receipt
            if persisted == nil {
                prepared = try await Task.detached { try service.prepareExecution(receipt, intent: intent) }.value
            }
            let toClaim = prepared
            let claim = try await Task.detached { try service.claimExecution(toClaim) }.value
            guard claim.submission.input == receipt.input else {
                throw RoomServiceError.rejected("Room claim ownership mismatch")
            }
            applyReceipt(claim.submission)
            guard claim.submission.state == "executing" else {
                if claim.submission.state == "cancelled" { try await cancelPreparedOwner?(claim.submission) }
                return
            }
            guard let context = claim.submission.contextConversationID,
                  claim.submission.executionID == intent.execution_id else {
                throw RoomServiceError.rejected("Room execution intent identity mismatch")
            }
            observeExecution(claim.submission)
            // Query before replaying the original admission. Existing Runs are
            // observed, never submitted again; absent Runs retain the exact
            // durable intent/ID and must pass revision checks in their owner.
            let exists: Bool
            if case .remoteHost = intent.envelope {
                // Remote admission is proven by the paired source receipt,
                // not by a device-local invocation row.
                exists = false
            } else {
                exists = try await Task.detached {
                    try service.executionExists(contextID: context, executionID: intent.execution_id)
                }.value
            }
            if exists {
                try await recoverOwner?(claim.submission, intent)
                return
            }
            guard claim.dispatchPermitted else { return }
            try await executeOwner(claim.submission, intent)
            #if os(macOS)
            if case .remoteHost = intent.envelope {
                errors[receipt.input.roomID] = nil
            } else if try await Task.detached(operation: { try service.executionExists(contextID: context, executionID: intent.execution_id) }).value {
                errors[receipt.input.roomID] = nil
            }
            if let owner = receipt.input.conversationID, let parent = receipt.input.parentMessageID {
                await refreshResumableExpertMessages(conversationID: owner, messageIDs: [parent])
            }
            #endif
        } catch {
            errors[receipt.input.roomID] = error.localizedDescription
            if let latest = try? await Task.detached(operation: {
                try service.submission(roomID: receipt.input.roomID, submissionID: receipt.id)
            }).value,
               latest.input == receipt.input, latest.state == "cancelled" {
                applyReceipt(latest)
                do { try await cancelPreparedOwner?(latest) }
                catch { errors[receipt.input.roomID] = error.localizedDescription }
            }
        }
    }

    var draft: AppleRoomDraft { selectedRoom.flatMap { drafts[$0.room.id] } ?? AppleRoomDraft() }
    var canSend: Bool {
        guard let room = selectedRoom,
              loadedDrafts.contains(room.room.id),
              room.room.participants.contains(where: \.active),
              !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return !(pending[room.room.id] ?? []).contains { $0.draftRevision == draft.revision }
    }
    var candidates: [AppleRoomParticipant] {
        guard let query = draft.mentionQuery else { return [] }
        return (selectedRoom?.room.participants ?? []).filter {
            $0.active && (query.isEmpty || $0.displayName.localizedCaseInsensitiveContains(query))
        }
    }
    func edit(_ text: String) {
        guard let id = selectedRoom?.room.id else { return }
        var value = drafts[id] ?? AppleRoomDraft()
        value.text = text; value.revision &+= 1
        drafts[id] = value
        persistDraft(id)
    }
    func mention(_ participant: AppleRoomParticipant) {
        guard let room = selectedRoom, room.room.participants.contains(participant), participant.active else { return }
        var value = draft; value.mention(participant.id); drafts[room.room.id] = value
        persistDraft(room.room.id)
    }
    func removeMention() {
        guard let id = selectedRoom?.room.id else { return }
        var value = draft; value.participantID = nil; value.revision &+= 1; drafts[id] = value
        persistDraft(id)
    }
    func refreshDirectory() async {
        let service = service
        do {
            let result = try await Task.detached { (try service.list(), try service.directory()) }.value
            rooms = result.0; directory = result.1.agents; directoryError = nil
        } catch { directoryError = error.localizedDescription }
    }
    func select(_ room: AppleAgentRoomSnapshot, resumeExecutions: Bool = true) async {
        selectionEpoch &+= 1
        let epoch = selectionEpoch
        let ownerEpoch = restoreEpoch
        selectedRoom = room
        let service = service
        do {
            let loadDraft = !loadedDrafts.contains(room.room.id)
            let beforeDraft = drafts[room.room.id]?.revision
            let roomID = room.room.id
            #if os(iOS)
            let ownerID = conversationAssociation.flatMap { $0.roomID == roomID ? $0.conversationID : nil }
            let result = try await Task.detached {
                let exchanges = Result { () throws -> [AppleExpertPeerView] in
                    guard let ownerID else { return [] }
                    let page = try service.peerExchanges(conversationID: ownerID)
                    guard page.exchanges.allSatisfy({ $0.roomID == roomID }) else { throw RoomServiceError.invalidResponse }
                    return page.exchanges
                }
                return (
                    try service.load(id: room.room.id),
                    try service.submissions(roomID: room.room.id),
                    loadDraft ? try service.loadDraft(roomID: room.room.id) : nil,
                    exchanges
                )
            }.value
            #else
            let result = try await Task.detached {
                (try service.load(id: room.room.id), try service.submissions(roomID: room.room.id),
                 loadDraft ? try service.loadDraft(roomID: room.room.id) : nil)
            }.value
            #endif
            guard epoch == selectionEpoch, ownerEpoch == restoreEpoch else { return }
            guard let snapshot = result.0, snapshot.room.id == room.room.id,
                  result.1.allSatisfy({ $0.input.roomID == room.room.id }) else {
                throw RoomServiceError.rejected("Room response ownership mismatch")
            }
            selectedRoom = snapshot
            #if os(macOS)
            for participant in snapshot.room.participants {
                executionService?.observe(contextID: participant.contextConversationID)
            }
            #endif
            if loadDraft {
                loadedDrafts.insert(room.room.id)
                draftStorageRevisions[room.room.id] = result.2?.revision
                let accepted = Set(result.1.map(\.id))
                pending[room.room.id] = (result.2?.pending ?? []).filter { !accepted.contains($0.id) }.map {
                    var item = $0
                    item.sending = false
                    item.failure = String(localized: "Submission status not confirmed. Retry checks the same request.", table: roomStrings)
                    return item
                }
                durablePendingIDs[room.room.id] = Set(result.2?.pending.map(\.id) ?? [])
                if drafts[room.room.id]?.revision == beforeDraft {
                    drafts[room.room.id] = result.2?.draft ?? AppleRoomDraft()
                } else { persistDraft(room.room.id) }
            }
            for receipt in result.1 { applyReceipt(receipt) }
            for receipt in result.1 {
                observeExecution(receipt)
                if resumeExecutions { Task {
                    if receipt.state == "cancelled" {
                        do { try await cancelPreparedOwner?(receipt) }
                        catch { errors[receipt.input.roomID] = error.localizedDescription }
                    } else { await startSelected(receipt) }
                } }
            }
            #if os(iOS)
            if ownerID == conversationAssociation.flatMap({ $0.roomID == roomID ? $0.conversationID : nil }) {
                peerExchanges[roomID] = try result.3.get()
            }
            #endif
            errors[room.room.id] = nil
        } catch {
            guard epoch == selectionEpoch, ownerEpoch == restoreEpoch else { return }
            errors[room.room.id] = error.localizedDescription
        }
    }
    func create(_ title: String) async {
        let service = service
        do {
            let room = try await Task.detached { try service.create(title: title) }.value
            rooms.insert(room, at: 0)
            await select(room)
        } catch { directoryError = error.localizedDescription }
    }
    func join(_ agent: AppleAgentRoomService.Agent) async {
        guard let room = selectedRoom else { return }
        let service = service
        do {
            let result = try await Task.detached { try service.join(agent: agent, room: room) }.value
            if let index = rooms.firstIndex(where: { $0.room.id == result.room.id }) { rooms[index] = result }
            if selectedRoom?.room.id == room.room.id { await select(result) }
        } catch { errors[room.room.id] = error.localizedDescription }
    }
    func send() {
        guard canSend, let room = selectedRoom else { return }
        let captured = draft
        if let id = captured.participantID,
           !room.room.participants.contains(where: { $0.id == id && $0.active }) {
            errors[room.room.id] = String(localized: "The mentioned assistant is unavailable. Remove or replace the mention.", table: roomStrings)
            return
        }
        // Freeze identity before suspension; retries reuse the same receipt key.
        let item = Pending(input: AppleRoomSubmissionInput(roomID: room.room.id,
            submissionID: UUID().uuidString.lowercased(), expectedRoomRevision: room.revision,
            text: captured.text, participantID: captured.participantID,
            atMs: Int64(Date().timeIntervalSince1970 * 1000)), draftRevision: captured.revision)
        pending[room.room.id, default: []].append(item)
        enqueue(item)
    }
    func retry(_ item: Pending) {
        guard let index = pending[item.input.roomID]?.firstIndex(where: { $0.id == item.id }),
              pending[item.input.roomID]?[index].sending == false else { return }
        pending[item.input.roomID]?[index].sending = true
        enqueue(item)
    }

    private func enqueue(_ item: Pending) {
        deliveryTasks[item.id] = Task {
            defer { deliveryTasks[item.id] = nil }
            await deliver(item)
        }
    }
    func cancelPending(_ id: String) {
        guard let roomID = selectedRoom?.room.id,
              let receipt = submissions[roomID]?.first(where: { $0.id == id }),
              ["accepted", "selected"].contains(receipt.state) else { return }
        let service = service
        Task {
            do {
                let update = try await Task.detached { try service.cancelPending(receipt) }.value
                guard update.input == receipt.input else { return }
                applyReceipt(update)
                deliveryTasks[id]?.cancel()
                if update.state == "cancelled" { try await cancelPreparedOwner?(update) }
            } catch { errors[roomID] = error.localizedDescription }
        }
    }
    private func deliver(_ item: Pending) async {
        let owner = item.input.roomID
        guard let index = pending[owner]?.firstIndex(where: { $0.id == item.id }) else { return }
        pending[owner]?[index].sending = true
        pending[owner]?[index].failure = nil
        await persistDraft(owner)?.value
        guard durablePendingIDs[owner]?.contains(item.id) == true else {
            if let current = pending[owner]?.firstIndex(where: { $0.id == item.id }) {
                pending[owner]?[current].sending = false
                pending[owner]?[current].failure = errors[owner] ?? String(localized: "Save the draft before sending.", table: roomStrings)
            }
            return
        }
        let service = service
        do {
            var receipt = try await Task.detached { try service.submit(item.input) }.value
            guard receipt.input == item.input else { throw RoomServiceError.rejected("Room receipt ownership mismatch") }
            if !(submissions[owner] ?? []).contains(where: { $0.id == receipt.id }) {
                submissions[owner, default: []].append(receipt)
            }
            pending[owner]?.removeAll { $0.id == item.id }
            drafts[owner]?.acknowledge(revision: item.draftRevision)
            persistDraft(owner)
            if receipt.state == "accepted", let routeSubmission,
               let room = try await Task.detached(operation: { try service.load(id: owner) }).value {
                do {
                    let routed = try await routeSubmission(receipt, room)
                    guard routed.input == item.input else { throw CocoaError(.coderInvalidValue) }
                    receipt = routed
                    applyReceipt(receipt)
                } catch {
                    errors[owner] = error.localizedDescription
                    let failedReceipt = receipt
                    if let failed = try? await Task.detached(operation: { try service.failRouting(failedReceipt) }).value,
                       failed.input == item.input { applyReceipt(failed) }
                    return
                }
            }
            await startSelected(receipt)
        } catch {
            guard let current = pending[owner]?.firstIndex(where: { $0.id == item.id }) else { return }
            pending[owner]?[current].sending = false
            pending[owner]?[current].failure = error.localizedDescription
        }
    }

    @discardableResult
    func persistDraft(_ owner: String) -> Task<Void, Never>? {
        guard loadedDrafts.contains(owner) else { return nil }
        if let existing = savingDrafts[owner] { return existing }
        let task = Task {
            defer { savingDrafts[owner] = nil }
            // Coalesce ordinary typing, then serialize writes per owner.
            try? await Task.sleep(for: .milliseconds(200))
            while let captured = drafts[owner] {
                let capturedPending = pending[owner] ?? []
                let revision = draftStorageRevisions[owner]
                let service = service
                do {
                    let stored = try await Task.detached {
                        try service.saveDraft(captured, pending: capturedPending, roomID: owner, expectedRevision: revision)
                    }.value
                    draftStorageRevisions[owner] = stored
                    durablePendingIDs[owner] = Set(capturedPending.map(\.id))
                    if drafts[owner] == captured && (pending[owner] ?? []) == capturedPending { return }
                } catch {
                    errors[owner] = error.localizedDescription
                    return
                }
            }
        }
        savingDrafts[owner] = task
        return task
    }

    /// A late observation may update only its original owner and may never
    /// roll a newer cancellation/terminal receipt back to an earlier revision.
    @discardableResult
    func upsertReceipt(_ update: AppleAgentRoomService.Submission) -> Bool {
        let roomID = update.input.roomID
        if let index = submissions[roomID]?.firstIndex(where: { $0.id == update.id }) {
            guard let current = submissions[roomID]?[index], current.input == update.input,
                  update.revision > current.revision else { return false }
            submissions[roomID]?[index] = update
        } else {
            submissions[roomID, default: []].append(update)
        }
        return true
    }

    func observeExecution(_ receipt: AppleAgentRoomService.Submission) {
        guard receipt.state == "executing", executionObservers[receipt.id] == nil else { return }
        executionObservers[receipt.id] = Task { [weak self, service] in
            defer { self?.executionObservers[receipt.id] = nil }
            while !Task.isCancelled {
                // Core checks the exact canonical seal; missing/unfinished runs
                // remain unconfirmed, never converted to a client success.
                if let update = try? await Task.detached(operation: { try service.observeExecution(receipt) }).value {
                    guard let self, update.input == receipt.input else { return }
                    self.applyReceipt(update)
                    #if os(macOS)
                    if let parent = update.input.parentMessageID, let owner = update.input.conversationID,
                       self.resumableExpertMessages[parent] != nil {
                        await self.refreshResumableExpertMessages(conversationID: owner, messageIDs: [parent])
                    }
                    #elseif os(iOS)
                    if let parent = update.input.parentMessageID,
                       self.recoverableExpertManifests[parent] != nil,
                       update.input.conversationID == self.conversationAssociation?.conversationID,
                       update.input.roomID == self.conversationAssociation?.roomID {
                        self.scheduleExpertRecoveryRefresh(parent)
                    }
                    #endif
                    if update.state != "executing" { return }
                }
                try? await Task.sleep(for: .seconds(2))
                guard self != nil else { return }
            }
        }
    }
}

// MARK: - macOS Room Workspace & Execution Service

#if os(macOS)
/// Composer chips are selections, not a projection of the asynchronously loaded directory.
nonisolated struct MacExpertSelectionChip: Identifiable, Equatable {
    let id: String
    let name: String

    static func rows(agentIDs: Set<String>, observedRevisions: [String: Int64],
                     directory: [MacPersistentAgent], joined: [MacRoomParticipant],
                     fallbackName: String = String(localized: "Expert")) -> [Self] {
        agentIDs.sorted().map { id in
            let revision = observedRevisions[id]
            let member = joined.first { $0.active && $0.agentID == id
                && (revision == nil || $0.agentRevision == revision) }
            let agent = directory.first { $0.id == id && (revision == nil || $0.revision == revision) }
            let name = [member?.displayName, agent?.name].compactMap { $0 }
                .first { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } ?? fallbackName
            return Self(id: id, name: name)
        }
    }
}

nonisolated enum MacExpertMentionPreparationError: Error { case reintroductionRequired }

extension AppleRoomWorkspace {
    private func mainRead<T: Decodable>(_ command: [String: MacCanonicalJSONValue], owner: String?) async throws -> T {
        guard let mainCommand else { throw MacApplicationPortError.serviceUnavailable }
        let value = try await mainCommand(owner, .object(command))
        return try JSONDecoder().decode(T.self, from: JSONEncoder().encode(value))
    }

    func capturedMainSourceEpoch(owner: String, agentIDs: Set<String>) throws -> String? {
        guard mainIsRemote?() == true else {
            guard agentIDs.allSatisfy({ selectedSourceIDs[owner]?[$0] == nil }) else {
                throw MacApplicationPortError.rejected(String(localized: "The expert source changed. Select the experts again before sending.", table: "Chat"))
            }
            return nil
        }
        let epochs = Set(agentIDs.compactMap { selectedSourceEpochs[owner]?[$0] })
        let identities = Set(agentIDs.compactMap { selectedSourceIDs[owner]?[$0] })
        guard epochs.count == 1, identities.count == 1, let epoch = epochs.first,
              let identity = identities.first, mainSourceIdentity?(owner) == identity,
              mainSourceEpoch?(owner) == epoch,
              agentIDs.allSatisfy({ selectedSourceEpochs[owner]?[$0] == epoch && selectedSourceIDs[owner]?[$0] == identity }) else {
            throw MacApplicationPortError.rejected(String(localized: "The expert Host changed. Select the experts again before sending.", table: "Chat"))
        }
        return epoch
    }

    var transcriptOwners: [String: MacWorkspaceModel] {
        let owners = executionService?.owners ?? [:]
        return mainIsRemote?() == true ? owners.filter { remotePeerContexts.contains($0.key) } : owners
    }

    func admissionError(for conversationID: String?) -> String? {
        guard let conversationID, admissionOwner == conversationID else { return nil }
        return admissionError
    }

    func dismissAdmissionError() {
        admissionError = nil
        admissionOwner = nil
    }

    private func admitCompleteExpertIntent(_ input: AppleAdmitExpertConversationMessage) async throws -> AppleExpertMessageManifest<MacCanonicalJSONValue> {
        let service = service
        if let existing = try await Task.detached(operation: { try service.expertManifest(conversationID: input.conversation_id, messageID: input.user_message_id) }).value {
            guard existing.input == input else { throw MacApplicationPortError.rejected(String(localized: "The complete expert intent changed", table: "Chat")) }
            if let reconciled: AppleExpertMessageManifest<MacCanonicalJSONValue> = try await Task.detached(operation: { try service.resumePendingExpertAdmission(input) }).value { return reconciled }
            return existing
        }
        let preview = try await Task.detached { try service.previewExpertCapture(input) }.value
        guard preview.participants.map(\.participant) == input.selected_participants else { throw MacApplicationPortError.invalidResponse }
        let context = try MacExpertInstructionProducer.capture(preview)
        return try await Task.detached { try service.admitExperts(input, context: context) }.value
    }

    func selectCurrentChild(_ child: AppleExpertChildConversation, parentID: String) async throws {
        guard child.isCurrent, child.active, let revision = child.agentRevision else {
            throw MacApplicationPortError.rejected(String(localized: "This expert history is read only"))
        }
        let service = service
        let association = try await MacConversationReadTask.run { try service.forConversation(parentID) }
        guard let association, association.conversationID == parentID,
              association.room.room.participants.contains(where: {
                  $0.active && $0.id == child.participantID && $0.agentID == child.agentID
                  && $0.agentRevision == revision && $0.contextConversationID == child.conversationID
              }) else { throw MacApplicationPortError.rejected(String(localized: "This expert history is read only")) }
        mentionedExpertRevisions[parentID, default: [:]][child.agentID] = revision
    }

    private func mainAssociation(for conversationID: String) async throws -> MacConversationRoomAssociation? {
        let association: MacConversationRoomAssociation? = try await mainRead([
            "type": .string("for_conversation"), "conversation_id": .string(conversationID)
        ], owner: conversationID)
        if let association { try MacAgentRoomService.validate(association, conversationID: conversationID) }
        return association
    }

    private func readPeerExchanges(for association: MacConversationRoomAssociation, remote: Bool) async throws -> [AppleExpertPeerView] {
        let owner = association.conversationID
        let page: AppleExpertPeerExchanges
        if remote {
            page = try await mainRead(["type": .string("peer_exchanges"), "conversation_id": .string(owner),
                "limit": .signedInteger(100), "offset": .signedInteger(0)], owner: owner)
            try page.validate(parentID: owner, offset: 0)
        } else {
            let service = service
            page = try await Task.detached { try service.peerExchanges(conversationID: owner) }.value
        }
        guard page.exchanges.allSatisfy({ $0.roomID == association.roomID }) else {
            throw MacApplicationPortError.invalidResponse
        }
        return page.exchanges
    }

    func refreshPeerExchanges(for conversationID: String) async {
        guard mainConversationID == conversationID, let association = conversationAssociation,
              association.conversationID == conversationID else { return }
        let epoch = restoreEpoch
        let remote = mainIsRemote?() == true
        func current() -> Bool {
            epoch == restoreEpoch && !Task.isCancelled && (mainIsRemote?() == true) == remote
                && conversationAssociation?.roomID == association.roomID
        }
        guard let exchanges = try? await readPeerExchanges(for: association, remote: remote), current() else { return }
        let contextIDs = Set(exchanges.map(\.target.context_conversation_id))
        let observable = remote ? await executionService?.cachedRemotePeers(contextIDs, parentID: conversationID) ?? [] : contextIDs
        guard current() else { return }
        if remote { remotePeerContexts = observable }
        peerExchanges = exchanges
        for contextID in observable { executionService?.observe(contextID: contextID) }
    }

    func restoreConversation(_ conversationID: String) async {
        mainConversationID = conversationID
        restoreEpoch &+= 1
        let epoch = restoreEpoch
        conversationAssociation = nil
        peerExchanges = []
        remotePeerContexts = []
        resumableExpertMessages = [:]
        resumingExpertMessage = nil
        expertResumeError = nil
        if admissionOwner != conversationID {
            admissionError = nil
            admissionOwner = nil
        }
        if mainIsRemote?() == true {
            do {
                let association = try await mainAssociation(for: conversationID)
                guard epoch == restoreEpoch, !Task.isCancelled, mainIsRemote?() == true else { return }
                conversationAssociation = association
                directoryError = nil
                await refreshPeerExchanges(for: conversationID)
            } catch {
                if epoch == restoreEpoch, !Task.isCancelled { directoryError = error.localizedDescription }
            }
            return
        }
        let service = service
        do {
            let restored = try await Task.detached {
                try service.forConversation(conversationID)
            }.value
            guard epoch == restoreEpoch, !Task.isCancelled else { return }
            if let association = restored {
                await select(association.room, resumeExecutions: false)
                guard epoch == restoreEpoch, !Task.isCancelled else { return }
                conversationAssociation = association
            }
            admissionOwner = conversationID
            await refreshPeerExchanges(for: conversationID)
        } catch {
            if epoch == restoreEpoch, !Task.isCancelled { admissionOwner = conversationID; admissionError = error.localizedDescription }
        }
    }

    func recordMainExpertSelection(_ agent: MacPersistentAgent, conversationID: String, observedRevision: Int64? = nil) {
        mentionedExpertRevisions[conversationID, default: [:]][agent.id] = observedRevision ?? agent.revision
        if let epoch = mainSourceEpoch?(conversationID), let identity = mainSourceIdentity?(conversationID) {
            selectedSourceEpochs[conversationID, default: [:]][agent.id] = epoch
            selectedSourceIDs[conversationID, default: [:]][agent.id] = identity
        } else {
            selectedSourceEpochs[conversationID]?[agent.id] = nil
            selectedSourceIDs[conversationID]?[agent.id] = nil
        }
    }

    func selectionChips(conversationID: String?, agentIDs: Set<String>) -> [MacExpertSelectionChip] {
        let association = conversationAssociation?.conversationID == conversationID ? conversationAssociation : nil
        return MacExpertSelectionChip.rows(agentIDs: agentIDs,
            observedRevisions: conversationID.flatMap { mentionedExpertRevisions[$0] } ?? [:],
            directory: directory, joined: association?.room.room.participants ?? [])
    }

    func mainExpertSelection(conversationID: String, agentIDs: Set<String>) async throws -> [AppleMainExpertSelectionEntry] {
        guard !requiresMainSource || mainSourceReady else { throw MacApplicationPortError.serviceUnavailable }
        let service = service
        _ = try capturedMainSourceEpoch(owner: conversationID, agentIDs: agentIDs)
        let room: MacConversationRoomAssociation?
        if mainCommand != nil { room = try await mainAssociation(for: conversationID) }
        else { room = try await MacConversationReadTask.run { try service.forConversation(conversationID) } }
        let joined = (room?.room.room.participants ?? []).filter(\.active).map {
            AppleExpertParticipantReference(participant_id: $0.id, agent_id: $0.agentID,
                agent_revision: $0.agentRevision, context_conversation_id: $0.contextConversationID)
        }
        return try AppleMainExpertSelectionContext.capture(agentIDs: agentIDs,
            observedRevisions: mentionedExpertRevisions[conversationID] ?? [:], joined: joined).selectedExperts
    }

    func deliverPreparedExpertResend(_ plan: ApplePreparedExpertResend<MacCanonicalJSONValue>) async throws {
        let service = service
        let association = try await Task.detached { try service.forConversation(plan.input.target_conversation_id) }.value
        guard !plan.entries.isEmpty, let association,
              association.roomID == plan.room_id else { throw MacEditedResendError.sourceUnavailable }
        for entry in plan.entries {
            let exact = try await Task.detached { try service.submission(roomID: plan.room_id, submissionID: entry.prepared.run_id) }.value
            guard let receipt = exact,
                  receipt.contextConversationID == entry.participant.context_conversation_id,
                  receipt.selectedParticipantID == entry.participant.participant_id,
                  receipt.input.parentMessageID == plan.parent_message_id else { throw MacEditedResendError.sourceUnavailable }
            applyReceipt(receipt)
            if entry.prepared.admitted_run_id == entry.prepared.run_id {
                executionService?.observe(contextID: entry.participant.context_conversation_id)
            } else if ["selected", "executing"].contains(receipt.state) {
                Task { await self.startSelected(receipt) }
            }
        }
        let deadline = Date().addingTimeInterval(30)
        while Date() < deadline {
            let refreshed = try await Task.detached { try service.loadPreparedExpertResend(plan.input.target_conversation_id) }.value
            guard let observed = refreshed,
                  observed.input == plan.input, observed.entries.count == plan.entries.count else { throw MacEditedResendError.sourceUnavailable }
            let confirmed = observed.entries.filter { $0.prepared.admitted_run_id == $0.prepared.run_id }.count
            if confirmed == observed.entries.count {
                await select(association.room, resumeExecutions: false)
                conversationAssociation = association
                admissionError = nil; return
            }
            let status = String(localized: "Expert delivery confirmed: \(confirmed)/\(observed.entries.count). Remaining experts retain this same edit intent.", table: "Chat")
            if admissionError != status { admissionError = status }
            try await Task.sleep(for: .milliseconds(500))
        }
        throw MacApplicationPortError.rejected(admissionError ?? MacEditedResendError.admissionUnconfirmed.localizedDescription)
    }

    func refreshResumableExpertMessages(conversationID: String, messageIDs: [String]) async {
        guard let association = conversationAssociation, association.conversationID == conversationID else { return }
        let epoch = restoreEpoch, service = service
        func current() -> Bool { !Task.isCancelled && epoch == restoreEpoch && conversationAssociation?.conversationID == conversationID }
        do {
            for parent in Set(messageIDs).sorted() {
                guard current() else { return }
                guard let manifest = try await Task.detached(operation: {
                    try service.expertManifest(conversationID: conversationID, messageID: parent)
                }).value else { continue }
                guard manifest.input.conversation_id == conversationID, manifest.input.user_message_id == parent,
                      manifest.input.room_id == association.roomID, manifest.entries.map(\.participant) == manifest.input.selected_participants else {
                    throw MacApplicationPortError.invalidResponse
                }
                var missing = false
                for entry in manifest.entries {
                    let receipt = try await loadVerifiedChildReceipt(roomID: association.roomID, entry: entry, parentMessageID: parent)
                    guard current() else { return }
                    applyReceipt(receipt)
                    if ["selected", "executing"].contains(receipt.state) {
                        let context = entry.participant.context_conversation_id
                        let child = entry.child_submission_id
                        let exists = try await Task.detached { try service.executionExists(contextID: context, executionID: child) }.value
                        guard current() else { return }
                        if exists { executionService?.observe(contextID: context); observeExecution(receipt) }
                        else { missing = true }
                    }
                }
                resumableExpertMessages[parent] = missing ? manifest : nil
            }
        } catch { if current() { expertResumeError = error.localizedDescription } }
    }

    func resumeCompleteExpertMessage(_ messageID: String) async {
        guard resumingExpertMessage == nil, let original = resumableExpertMessages[messageID],
              conversationAssociation?.conversationID == original.input.conversation_id else { return }
        let epoch = restoreEpoch, service = service
        func current() -> Bool { !Task.isCancelled && epoch == restoreEpoch && conversationAssociation?.conversationID == original.input.conversation_id }
        resumingExpertMessage = messageID; expertResumeError = nil
        defer {
            if epoch == restoreEpoch && resumingExpertMessage == messageID {
                resumingExpertMessage = nil
            }
        }
        do {
            if let prepared = try await Task.detached(operation: { try service.loadPreparedExpertResend(original.input.conversation_id) }).value {
                guard current() else { return }
                try await deliverPreparedExpertResend(prepared)
                await refreshResumableExpertMessages(conversationID: original.input.conversation_id, messageIDs: [messageID])
                return
            }
            let plan = try await admitCompleteExpertIntent(original.input)
            guard plan.input == original.input, plan.entries.map(\.child_submission_id) == original.entries.map(\.child_submission_id) else { throw MacApplicationPortError.invalidResponse }
            var receipts: [MacRoomSubmission] = []
            for entry in plan.entries {
                guard current() else { return }
                receipts.append(try await loadVerifiedChildReceipt(roomID: plan.input.room_id, entry: entry, parentMessageID: messageID))
            }
            guard current() else { return }
            for receipt in receipts {
                applyReceipt(receipt)
                guard let context = receipt.contextConversationID else { throw MacApplicationPortError.invalidResponse }
                let exists = try await Task.detached { try service.executionExists(contextID: context, executionID: receipt.id) }.value
                guard current() else { return }
                if exists { executionService?.observe(contextID: context); observeExecution(receipt) }
                else if ["selected", "executing"].contains(receipt.state) { Task {
                    await startSelected(receipt)
                    await refreshResumableExpertMessages(conversationID: original.input.conversation_id, messageIDs: [messageID])
                } }
            }
            resumableExpertMessages[messageID] = nil
        } catch { if current() { expertResumeError = error.localizedDescription } }
    }

    func hasUnsettledExpertWork(conversationID: String?) -> Bool {
        guard let association = conversationAssociation, association.conversationID == conversationID else { return false }
        return (submissions[association.roomID] ?? []).contains {
            $0.input.conversationID == conversationID && ["accepted", "selected", "executing"].contains($0.state)
        }
    }

    func isDeliveringExpertMessage(_ manifest: AppleExpertMessageManifest<MacCanonicalJSONValue>) -> Bool {
        manifest.entries.contains {
            startingExecutions.contains($0.child_submission_id)
                || executionService?.owners[$0.participant.context_conversation_id]?.isRunning == true
        }
    }

    func applyReceipt(_ update: MacRoomSubmission) {
        guard upsertReceipt(update) else { return }
        let roomID = update.input.roomID
        if let parent = update.input.parentMessageID, let manifest = resumableExpertMessages[parent] {
            let terminalStates = Set(["completed", "incomplete", "blocked", "failed", "cancelled"])
            let receipts = submissions[roomID] ?? []
            if manifest.entries.allSatisfy({ entry in receipts.contains {
                $0.id == entry.child_submission_id && terminalStates.contains($0.state)
            } }) { resumableExpertMessages[parent] = nil }
        }
    }

    func prepareExpertMention(agentID: String, expectedRevision: Int64, conversationID: String,
                              isPersisted: Bool, allowReintroduction: Bool = false, useMemberSnapshot: Bool = false) async throws {
        guard !requiresMainSource || mainSourceReady else { throw MacApplicationPortError.serviceUnavailable }
        if mainCommand != nil {
            let fresh: MacAgentDirectory = try await mainRead(["type": .string("directory")], owner: conversationID)
            guard let agent = fresh.agents.first(where: { $0.id == agentID && $0.availability == "active" }), agent.revision == expectedRevision else {
                throw MacApplicationPortError.rejected(String(localized: "The selected expert changed. Select it again.", table: "Chat"))
            }
            var association: MacConversationRoomAssociation? = isPersisted
                ? try await mainAssociation(for: conversationID) : nil
            if !useMemberSnapshot, let current = association?.room.room.participants.first(where: { $0.agentID == agentID && $0.active }), current.agentRevision != expectedRevision {
                guard allowReintroduction, let room = association?.room else { throw MacExpertMentionPreparationError.reintroductionRequired }
                let _: MacAgentRoomSnapshot = try await mainRead(["type": .string("rejoin"), "input": .object([
                    "room_id": .string(room.room.id), "expected_room_revision": .signedInteger(room.revision),
                    "agent_id": .string(agentID), "expected_agent_revision": .signedInteger(expectedRevision),
                    "at_ms": .signedInteger(Int64(Date().timeIntervalSince1970 * 1000))])], owner: conversationID)
                association = try await mainAssociation(for: conversationID)
            }
            let snapshotRevision = useMemberSnapshot
                ? association?.room.room.participants.first(where: { $0.agentID == agentID && $0.active })?.agentRevision
                : nil
            recordMainExpertSelection(agent, conversationID: conversationID, observedRevision: snapshotRevision)
            if mainConversationID == conversationID { conversationAssociation = association }
            return
        }
        let service = service
        let fresh = try await Task.detached { try service.directory().agents }.value
        guard let agent = fresh.first(where: { $0.id == agentID && $0.availability == "active" }),
              agent.revision == expectedRevision else {
            throw MacApplicationPortError.rejected(String(localized: "The mentioned assistant is unavailable. Remove or replace the mention.", table: "Chat"))
        }
        if !isPersisted {
            mentionedExpertRevisions[conversationID, default: [:]][agentID] = expectedRevision
            return
        }
        var association = try await Task.detached { try service.forConversation(conversationID) }.value
        if !useMemberSnapshot, let room = association?.room,
           let previous = room.room.participants.first(where: { $0.active && $0.agentID == agentID }), previous.agentRevision != expectedRevision {
            guard allowReintroduction else { throw MacExpertMentionPreparationError.reintroductionRequired }
            _ = try await Task.detached { try service.rejoin(agent: agent, room: room) }.value
            association = try await Task.detached { try service.forConversation(conversationID) }.value
        }
        let snapshotRevision = useMemberSnapshot
            ? association?.room.room.participants.first(where: { $0.active && $0.agentID == agentID })?.agentRevision
            : nil
        recordMainExpertSelection(agent, conversationID: conversationID, observedRevision: snapshotRevision)
        if mainConversationID == conversationID { conversationAssociation = association }
    }

    func refreshExpertDirectory() async {
        guard !requiresMainSource || mainSourceReady else { return }
        let owner = mainConversationID
        let service = service
        do {
            let fresh: MacAgentDirectory
            if mainCommand != nil { fresh = try await mainRead(["type": .string("directory")], owner: owner) }
            else { fresh = try await Task.detached { try service.directory() }.value }
            guard owner == mainConversationID else { return }
            directory = fresh.agents; directoryError = nil
        } catch { if owner == mainConversationID { directoryError = error.localizedDescription } }
    }

    @discardableResult
    func createAgent(name: String, description: String, defaults: MacCanonicalJSONValue) async -> String? {
        let service = service
        let id = UUID().uuidString.lowercased()
        do {
            let updated = try await Task.detached {
                try service.createAgent(id: id, name: name, description: description, defaults: defaults,
                    directory: service.directory())
            }.value
            directory = updated.agents; directoryError = nil
            return id
        } catch { directoryError = error.localizedDescription; return nil }
    }

    func updateAgent(_ agent: MacPersistentAgent, name: String, description: String, isEnabled: Bool,
                     defaults: MacCanonicalJSONValue? = nil) async {
        let service = service
        do {
            let updated = try await Task.detached {
                try service.updateAgent(agent, name: name, description: description,
                    availability: isEnabled ? "active" : "archived", directory: service.directory(), defaults: defaults)
            }.value
            directory = updated.agents; directoryError = nil
        } catch { directoryError = error.localizedDescription }
    }
}

/// Each private participant context has its own execution/presentation owner.
/// This service never touches the ordinary window's selected conversation.
@Observable @MainActor final class MacRoomExecutionService {
    private let repository: MacCanonicalConversationRepository
    private let localRuntime: any MacLocalAgentRuntime
    private let remoteHost: any MacRemoteAgentRunning
    private(set) var owners: [String: MacWorkspaceModel] = [:]

    init(repository: MacCanonicalConversationRepository,
         localRuntime: any MacLocalAgentRuntime, remoteHost: any MacRemoteAgentRunning) {
        self.repository = repository
        self.localRuntime = localRuntime
        self.remoteHost = remoteHost
    }

    func prepare(_ receipt: MacRoomSubmission) async throws -> MacAgentRoomService.ExecutionIntent {
        guard let context = receipt.contextConversationID else {
            throw MacApplicationPortError.rejected("Missing Room execution context")
        }
        let owner = observe(contextID: context)
        let service = repository.makeAgentRoomService()
        if let prepared = try service.preparedEditedChild(context) {
            guard prepared.run_id == receipt.id else { throw MacEditedResendError.sourceUnavailable }
            return .init(execution_id: prepared.run_id, envelope: try await owner.prepareEditedRoomExecution(prepared))
        }
        if let parent = receipt.input.parentMessageID, let parentOwner = receipt.input.conversationID {
            guard let manifest = try service.expertManifest(conversationID: parentOwner, messageID: parent),
                  let entry = manifest.entries.first(where: { $0.child_submission_id == receipt.id }),
                  entry.participant.context_conversation_id == context else { throw MacEditedResendError.sourceUnavailable }
            let envelope = try owner.capturedExpertRoomEnvelope(contextID: context, text: receipt.input.text, entry: entry)
            if owner.executionHost == .remote {
                guard let definitions = try service.expertChildInstructions(conversationID: context, expectedRunID: receipt.id) else {
                    throw MacEditedResendError.sourceUnavailable
                }
                let bound = try await owner.prepareRemoteRoomExecution(contextID: context, executionID: receipt.id,
                    text: receipt.input.text, capturedExpertDefinitions: definitions)
                guard let digest = bound.request_digest else { throw MacRemoteHostError.invalidResponse }
                return .init(execution_id: bound.identity.submission_id, envelope: .remoteHost(.init(kind: "remote_host", identity: bound.identity, request_digest: digest)))
            }
            return .init(execution_id: receipt.id, envelope: envelope)
        }
        if owner.executionHost == .remote {
            let bound = try await owner.prepareRemoteRoomExecution(contextID: context,
                executionID: receipt.id, text: receipt.input.text)
            guard let digest = bound.request_digest else { throw MacRemoteHostError.invalidResponse }
            return .init(execution_id: bound.identity.submission_id,
                envelope: .remoteHost(.init(kind: "remote_host", identity: bound.identity, request_digest: digest)))
        }
        return .init(execution_id: receipt.id,
            envelope: try owner.roomExecutionEnvelope(contextID: context, text: receipt.input.text))
    }

    func execute(_ receipt: MacRoomSubmission, intent: MacAgentRoomService.ExecutionIntent) async throws {
        guard receipt.state == "executing", let contextID = receipt.contextConversationID,
              let executionID = receipt.executionID else {
            throw MacApplicationPortError.rejected("Room execution has no canonical owner")
        }
        let owner = observe(contextID: contextID)
        if let prepared = try repository.makeAgentRoomService().preparedEditedChild(contextID) {
            guard prepared.run_id == executionID && prepared.input.edited_text == receipt.input.text else { throw MacEditedResendError.sourceUnavailable }
            try await owner.admitPreparedEditedResend(prepared, configurationPrepared: true)
            return
        }
        guard executionID == intent.execution_id else { throw MacApplicationPortError.rejected("Room execution ID changed") }
        if case .remoteHost(let remote) = intent.envelope {
            guard remote.identity.conversation_id == contextID, remote.identity.submission_id == executionID else {
                throw MacRemoteHostError.invalidResponse
            }
            try await owner.executeRemoteRoomRequest(remote, text: receipt.input.text)
        } else {
            var expert: AppleExpertMessageEntry<MacCanonicalJSONValue>?
            if let parent = receipt.input.parentMessageID, let parentOwner = receipt.input.conversationID {
                guard let manifest = try repository.makeAgentRoomService().expertManifest(conversationID: parentOwner, messageID: parent),
                      let entry = manifest.entries.first(where: { $0.child_submission_id == receipt.id }),
                      entry.participant.context_conversation_id == contextID else { throw MacEditedResendError.sourceUnavailable }
                expert = entry
            }
            try await owner.sendRoomMessage(contextID: contextID, intent: intent, expert: expert)
        }
    }

    var historyDatabaseURL: URL { repository.databaseURL }

    private func historyTarget(childID: String, source: AppleConversationSourceOwner) throws -> MacRemoteSubmissionTarget? {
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

    func readHistoryUIChanges(childID: String, source: AppleConversationSourceOwner,
        identity: AppleUISurfaceIdentity, baseRevision: UInt64?) async throws -> AppleUISurfaceUpdate<MacCanonicalJSONValue> {
        guard identity.owner.conversation_id == childID else { throw MacApplicationPortError.invalidResponse }
        if let target = try historyTarget(childID: childID, source: source) {
            return try await remoteHost.readUISurfaceChanges(identity: identity, baseRevision: baseRevision, target: target)
        }
        let database = repository.databaseURL
        return try await Task.detached { try MacApplicationPort.pooled(databaseURL: database).readUISurfaceChanges(identity: identity, baseRevision: baseRevision) }.value
    }

    func readHistoryUIRevision(childID: String, source: AppleConversationSourceOwner,
        reference: AppleUISurfaceReference) async throws -> AppleUISnapshot<MacCanonicalJSONValue>? {
        guard reference.identity.owner.conversation_id == childID else { throw MacApplicationPortError.invalidResponse }
        if let target = try historyTarget(childID: childID, source: source) {
            return try await remoteHost.readUISurfaceRevision(reference, target: target)
        }
        let database = repository.databaseURL
        return try await Task.detached { try MacApplicationPort.pooled(databaseURL: database).readUISurfaceRevision(identity: reference.identity, revision: reference.revision) }.value
    }

    func cachedRemotePeers(_ contextIDs: Set<String>, parentID: String) async -> Set<String> {
        await repository.cachedRemotePeers(contextIDs, parentID: parentID)
    }

    @discardableResult func observe(contextID: String) -> MacWorkspaceModel {
        if let existing = owners[contextID] { return existing }
        let owner = repository.makeRoomExecutionOwner(contextID: contextID,
            localRuntime: localRuntime, remoteHost: remoteHost)
        owners[contextID] = owner
        owner.presentationDidAttach()
        return owner
    }

    func cancelPrepared(_ receipt: MacRoomSubmission) async throws {
        guard receipt.state == "cancelled", let context = receipt.contextConversationID,
              let pending = try repository.remoteSubmissionIntent(conversationID: context),
              pending.identity.submission_id == (receipt.executionID ?? receipt.id),
              pending.phase == .prepared || pending.phase == .bound else { return }
        let target = try remoteHost.captureSubmissionTarget()
        _ = try await remoteHost.refreshSubmission(conversationID: context, target: target,
            cancel: true, expectedIdentity: pending.identity)
    }
}
#endif

// MARK: - iOS Room Workspaces & Execution Service

#if os(iOS)
extension AppleRoomWorkspace {
    nonisolated struct TimelineEntry: Identifiable {
        let input: IOSRoomSubmissionInput
        let state: String
        let selectedParticipantID: String?
        let pending: Pending?
        var id: String { input.submissionID }
    }

    nonisolated static func timeline(receipts: [IOSRoomSubmission], pending: [Pending]) -> [TimelineEntry] {
        let acceptedIDs = Set(receipts.map(\.id))
        let received = receipts.map { TimelineEntry(input: $0.input, state: $0.state,
            selectedParticipantID: $0.selectedParticipantID, pending: nil) }
        let local = pending.filter { !acceptedIDs.contains($0.id) }.map {
            TimelineEntry(input: $0.input, state: $0.sending ? "sending" : "send_failed",
                selectedParticipantID: $0.input.participantID, pending: $0)
        }
        return (received + local).sorted {
            $0.input.atMs == $1.input.atMs ? $0.id < $1.id : $0.input.atMs < $1.input.atMs
        }
    }

    func restoreConversation(_ conversationID: String) async {
        restoreEpoch &+= 1
        expertRecoveryRefreshTasks.values.forEach { $0.cancel() }
        expertRecoveryRefreshTasks.removeAll()
        visibleExpertMessageIDs.removeAll()
        readingExpertRecovery.removeAll()
        expertRecoveryNeedsRefresh.removeAll()
        let epoch = restoreEpoch
        conversationAssociation = nil
        recoverableExpertManifests = [:]
        expertResumeError = nil
        let service = service
        do {
            let restored = try await Task.detached {
                try service.forConversation(conversationID)
            }.value
            guard epoch == restoreEpoch, !Task.isCancelled else { return }
            if let association = restored {
                conversationAssociation = association
                await select(association.room, resumeExecutions: false)
            }
        } catch {
            if epoch == restoreEpoch, !Task.isCancelled { expertResumeError = error.localizedDescription }
        }
    }

    func applyReceipt(_ update: IOSRoomSubmission) {
        guard upsertReceipt(update) else { return }
        if let parent = update.input.parentMessageID,
           update.input.conversationID == conversationAssociation?.conversationID,
           update.input.roomID == conversationAssociation?.roomID {
            scheduleExpertRecoveryRefresh(parent)
        }
    }

    private func finishExpertDelivery(_ receipt: IOSRoomSubmission) {
        deliveryTasks[receipt.id] = nil
        guard let parent = receipt.input.parentMessageID,
              receipt.input.conversationID == conversationAssociation?.conversationID,
              receipt.input.roomID == conversationAssociation?.roomID else { return }
        scheduleExpertRecoveryRefresh(parent)
    }

    func scheduleExpertRecoveryRefresh(_ messageID: String) {
        guard visibleExpertMessageIDs.contains(messageID), let association = conversationAssociation else { return }
        if readingExpertRecovery.contains(messageID) || expertRecoveryRefreshTasks[messageID] != nil {
            expertRecoveryNeedsRefresh.insert(messageID)
            return
        }
        let epoch = restoreEpoch
        expertRecoveryRefreshTasks[messageID] = Task { [weak self] in
            guard let self else { return }
            defer { if self.restoreEpoch == epoch { self.expertRecoveryRefreshTasks[messageID] = nil } }
            repeat {
                guard !Task.isCancelled, self.restoreEpoch == epoch,
                      self.conversationAssociation?.conversationID == association.conversationID,
                      self.conversationAssociation?.roomID == association.roomID else { return }
                self.expertRecoveryNeedsRefresh.remove(messageID)
                await self.refreshVisibleExpertReceipts(conversationID: association.conversationID, messageIDs: [messageID])
            } while self.expertRecoveryNeedsRefresh.contains(messageID)
        }
    }

    func refreshVisibleExpertReceipts(conversationID: String, messageIDs: [String]) async {
        guard let association = conversationAssociation, association.conversationID == conversationID else { return }
        visibleExpertMessageIDs.formUnion(messageIDs)
        let epoch = restoreEpoch, service = service
        func current() -> Bool {
            !Task.isCancelled && epoch == restoreEpoch && conversationAssociation?.conversationID == conversationID
                && conversationAssociation?.roomID == association.roomID
        }
        do {
            for messageID in Set(messageIDs).sorted() {
                guard current() else { return }
                guard readingExpertRecovery.insert(messageID).inserted else { continue }
                defer {
                    if epoch == restoreEpoch {
                        readingExpertRecovery.remove(messageID)
                        if expertRecoveryNeedsRefresh.contains(messageID) { scheduleExpertRecoveryRefresh(messageID) }
                    }
                }
                guard let manifest = try await Task.detached(operation: {
                    try service.expertManifest(conversationID: conversationID, messageID: messageID)
                }).value else { continue }
                guard manifest.input.conversation_id == conversationID, manifest.input.room_id == association.roomID,
                      manifest.input.user_message_id == messageID else { throw IOSApplicationRuntimeError.invalidResponse }
                var needsExplicitResume = false
                for entry in manifest.entries {
                    guard current() else { return }
                    let child = entry.child_submission_id
                    let receipt = try await loadVerifiedChildReceipt(
                        roomID: association.roomID, entry: entry, parentMessageID: messageID, conversationID: conversationID
                    )
                    guard current() else { return }
                    applyReceipt(receipt)
                    observeExecution(receipt)
                    if ["selected", "executing"].contains(receipt.state) {
                        let context = entry.participant.context_conversation_id
                        let exists = try await Task.detached { try service.executionExists(contextID: context, executionID: child) }.value
                        guard current() else { return }
                        if !exists, !startingExecutions.contains(child), deliveryTasks[child] == nil {
                            needsExplicitResume = true
                        }
                    }
                }
                recoverableExpertManifests[messageID] = needsExplicitResume ? manifest : nil
            }
        } catch { if current() { errors[association.roomID] = error.localizedDescription } }
    }

    func resumeCompleteExpertMessage(_ messageID: String) async {
        guard !resumingExpertMessages.contains(messageID),
              let original = recoverableExpertManifests[messageID],
              let association = conversationAssociation,
              original.input.conversation_id == association.conversationID,
              original.input.room_id == association.roomID else { return }
        let epoch = restoreEpoch, service = service
        func current() -> Bool {
            !Task.isCancelled && epoch == restoreEpoch && conversationAssociation?.conversationID == original.input.conversation_id
                && conversationAssociation?.roomID == original.input.room_id
        }
        resumingExpertMessages.insert(messageID)
        expertResumeError = nil
        defer { resumingExpertMessages.remove(messageID) }
        do {
            if let resumePreparedExpertOwner,
               try await resumePreparedExpertOwner(original.input.conversation_id) {
                guard current() else { return }
                await refreshVisibleExpertReceipts(conversationID: original.input.conversation_id, messageIDs: [messageID])
                return
            }
            let manifest = try await Task.detached { try service.admitExperts(original.input) }.value
            guard manifest.input == original.input, manifest.entries.map(\.child_submission_id) == original.entries.map(\.child_submission_id) else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            var receipts: [IOSRoomSubmission] = []
            for entry in manifest.entries {
                guard current() else { return }
                receipts.append(try await loadVerifiedChildReceipt(
                    roomID: original.input.room_id, entry: entry, parentMessageID: messageID, conversationID: original.input.conversation_id
                ))
            }
            guard current() else { return }
            for receipt in receipts {
                applyReceipt(receipt)
                guard let context = receipt.contextConversationID else { throw IOSApplicationRuntimeError.invalidResponse }
                let exists = try await Task.detached { try service.executionExists(contextID: context, executionID: receipt.id) }.value
                guard current() else { return }
                if exists {
                    observeExecution(receipt)
                    continue
                }
                if ["selected", "executing"].contains(receipt.state), deliveryTasks[receipt.id] == nil {
                    deliveryTasks[receipt.id] = Task {
                        defer { finishExpertDelivery(receipt) }
                        await startSelected(receipt)
                        await refreshVisibleExpertReceipts(conversationID: original.input.conversation_id, messageIDs: [messageID])
                    }
                }
            }
            guard current() else { return }
            recoverableExpertManifests[messageID] = nil
        } catch { if current() { expertResumeError = error.localizedDescription } }
    }
}

/// Presentation owner for a shared room. Model input remains in each participant's canonical conversation.
@MainActor final class IOSAgentRoomWorkspace: ObservableObject {
    struct Row: Identifiable {
        let participant: IOSRoomParticipant
        let projected: IOSConversationProjectionV1.Message
        let message: ChatMessage
        var id: String { participant.contextConversationID + "/" + projected.messageID }
    }
    @Published private(set) var room: IOSAgentRoomSnapshot?
    @Published private(set) var rows: [Row] = []
    @Published private(set) var hasOlderMessages = false
    private var historyCursors: [String: Int64] = [:]
    private var messages: [String: [String: IOSConversationProjectionV1.Message]] = [:]
    private var messageOrder: [String: [String]] = [:]
    private var journalContent: [String: [String: IOSJournalMessageContent]] = [:]
    private var runs: [String: IOSConversationProjectionV1.RunActivity] = [:]
    var hasActiveRuns: Bool { !runs.isEmpty }
    private var surfaces: [String: IOSConversationProjectionV1.Surface] = [:]
    private var cursors: [String: UInt64] = [:]
    private var journalSequences: [String: UInt64] = [:]
    private var subscriptions: [String: Set<AnyCancellable>] = [:]

    func open(_ snapshot: IOSAgentRoomSnapshot, container: ServiceContainer, observesExecution: Bool = true) throws {
        if let current = room, current.room.id == snapshot.room.id, current.revision > snapshot.revision { return }
        guard let store = container.conversationStore as? ConversationProjectionStore else {
            throw IOSApplicationRuntimeError.rejected("Canonical conversation store is unavailable")
        }
        var loaded: [String: IOSConversationProjectionV1] = [:]
        var loadedCursors: [String: UInt64] = [:]
        var older: [String: Int64] = [:]
        for participant in snapshot.room.participants {
            guard let id = UUID(uuidString: participant.contextConversationID) else {
                throw IOSApplicationRuntimeError.rejected("Invalid participant context identity")
            }
            let window = try store.loadConversationProjectionWindow(
                conversationId: id, beforeOrdinal: nil, limit: 80, contentByteLimit: 512_000)
            loaded[participant.contextConversationID] = window.projection
            loadedCursors[participant.contextConversationID] = window.eventSequence
            if window.hasMore, let cursor = window.beforeOrdinal { older[participant.contextConversationID] = cursor }
        }
        try install(snapshot, projections: loaded, eventSequences: loadedCursors)
        historyCursors = older
        hasOlderMessages = !older.isEmpty
        if observesExecution {
            for participant in snapshot.room.participants { observe(participant, container: container) }
        }
    }

    func installReadOnlyHistory(_ snapshot: IOSAgentRoomSnapshot, window: IOSConversationProjectionWindowV1) throws {
        guard snapshot.room.participants.count == 1,
              let owner = snapshot.room.participants.first?.contextConversationID,
              window.projection.conversationID == owner else { throw IOSApplicationRuntimeError.invalidResponse }
        try install(snapshot, projections: [owner: window.projection], eventSequences: [owner: window.eventSequence])
        historyCursors[owner] = window.hasMore ? window.beforeOrdinal : nil
        hasOlderMessages = !historyCursors.isEmpty
    }

    func appendReadOnlyHistory(_ window: IOSConversationProjectionWindowV1) throws {
        let owner = window.projection.conversationID
        guard room?.room.participants.count == 1,
              room?.room.participants.first?.contextConversationID == owner,
              messages[owner] != nil else { throw IOSApplicationRuntimeError.invalidResponse }
        let existing = Set(messageOrder[owner, default: []])
        messageOrder[owner] = window.projection.messages.map(\.messageID).filter { !existing.contains($0) }
            + messageOrder[owner, default: []]
        for message in window.projection.messages {
            if let current = messages[owner]?[message.messageID], current.revision >= message.revision { continue }
            messages[owner]?[message.messageID] = message
        }
        historyCursors[owner] = window.hasMore ? window.beforeOrdinal : nil
        hasOlderMessages = !historyCursors.isEmpty
        rebuild()
    }

    func install(_ snapshot: IOSAgentRoomSnapshot, projections: [String: IOSConversationProjectionV1],
                 eventSequences: [String: UInt64]) throws {
        let owners = Set(snapshot.room.participants.map(\.contextConversationID))
        guard owners.count == snapshot.room.participants.count,
              owners == Set(projections.keys), owners == Set(eventSequences.keys),
              projections.allSatisfy({ owner, projection in projection.conversationID == owner }) else {
            throw IOSApplicationRuntimeError.rejected("Room projection ownership mismatch")
        }
        if room?.room.id == snapshot.room.id, let current = room, current.revision > snapshot.revision { return }
        subscriptions.removeAll()
        messages.removeAll(); journalContent.removeAll(); runs.removeAll(); surfaces.removeAll(); cursors.removeAll()
        messageOrder.removeAll()
        historyCursors.removeAll(); hasOlderMessages = false
        room = snapshot
        cursors = eventSequences
        journalSequences = eventSequences
        for (owner, projection) in projections {
            messages[owner] = Dictionary(uniqueKeysWithValues: projection.messages.map { ($0.messageID, $0) })
            messageOrder[owner] = projection.messages.map(\.messageID)
            runs[owner] = projection.activeRun
            surfaces[owner] = projection.surface
        }
        rebuild()
    }

    func close() {
        subscriptions.removeAll()
        room = nil; rows = []
        journalSequences.removeAll()
        messages.removeAll(); journalContent.removeAll(); runs.removeAll(); surfaces.removeAll(); cursors.removeAll()
        messageOrder.removeAll()
        historyCursors.removeAll(); hasOlderMessages = false
    }

    func loadOlder(container: ServiceContainer) throws {
        guard let store = container.conversationStore as? ConversationProjectionStore else { return }
        for (owner, cursor) in historyCursors {
            guard let id = UUID(uuidString: owner) else { continue }
            let window = try store.loadConversationProjectionWindow(conversationId: id,
                beforeOrdinal: cursor, limit: 80, contentByteLimit: 512_000)
            guard window.projection.conversationID == owner else {
                throw IOSApplicationRuntimeError.rejected("Room projection ownership mismatch")
            }
            let existing = Set(messageOrder[owner, default: []])
            messageOrder[owner] = window.projection.messages.map(\.messageID).filter { !existing.contains($0) }
                + messageOrder[owner, default: []]
            for message in window.projection.messages {
                if let current = messages[owner]?[message.messageID], current.revision >= message.revision { continue }
                messages[owner]?[message.messageID] = message
            }
            historyCursors[owner] = window.hasMore ? window.beforeOrdinal : nil
        }
        hasOlderMessages = !historyCursors.isEmpty
        rebuild()
    }

    private func observe(_ participant: IOSRoomParticipant, container: ServiceContainer) {
        let owner = participant.contextConversationID
        guard subscriptions[owner] == nil, let id = UUID(uuidString: owner),
              let execution = container.chatManager.ensureExecutionForConversation(id) else { return }
        var tokens = Set<AnyCancellable>()
        execution.$committedJournalPresentation.compactMap { $0 }.sink { [weak self] update in
            guard UUID(uuidString: update.conversationID) == id else { return }
            self?.apply(owner: owner, sequence: update.eventSequence, updates: update.messages,
                run: update.activeRun, surface: update.surface, orderedWindow: true)
        }.store(in: &tokens)
        execution.$committedAssistantProjection.compactMap { $0 }.sink { [weak self] update in
            guard UUID(uuidString: update.conversationID) == id else { return }
            self?.apply(owner: owner, sequence: update.eventSequence, updates: [update.message],
                run: update.activeRun, surface: update.surface)
        }.store(in: &tokens)
        execution.$committedAssistantJournalContent.compactMap { $0 }.sink { [weak self] content in
            self?.applyJournalContent(content, owner: owner)
        }.store(in: &tokens)
        subscriptions[owner] = tokens
    }

    func apply(owner: String, sequence: UInt64, updates: [IOSConversationProjectionV1.Message],
               run: IOSConversationProjectionV1.RunActivity?, surface: IOSConversationProjectionV1.Surface,
               orderedWindow: Bool = false) {
        guard messages[owner] != nil else { return }
        if orderedWindow {
            guard sequence >= (journalSequences[owner] ?? 0) else { return }
            journalSequences[owner] = sequence
            let orderedIDs = updates.map(\.messageID)
            let included = Set(orderedIDs)
            let previousOrder = messageOrder[owner, default: []]
            let insertion = previousOrder.firstIndex(where: { included.contains($0) }) ?? previousOrder.count
            let prefix = previousOrder.prefix(insertion).filter { !included.contains($0) }
            let suffix = previousOrder.dropFirst(insertion).filter { !included.contains($0) }
            messageOrder[owner] = prefix + orderedIDs + suffix
        } else {
            guard sequence >= (cursors[owner] ?? 0) else { return }
        }
        for message in updates {
            if !orderedWindow, messages[owner]?[message.messageID] == nil {
                messageOrder[owner, default: []].append(message.messageID)
            }
            if let previous = messages[owner]?[message.messageID], previous.revision > message.revision { continue }
            messages[owner]?[message.messageID] = message
        }
        if sequence >= (cursors[owner] ?? 0) {
            cursors[owner] = sequence
            runs[owner] = run
            surfaces[owner] = surface
        }
        rebuild()
    }

    func applyJournalContent(_ content: IOSJournalMessageContent, owner: String) {
        guard messages[owner] != nil,
              IOSCommittedAssistantProjection.sameConversation(content.cursor.identity.conversation_id, owner),
              let sequence = UInt64(content.cursor.sequence) else { return }
        let id = content.cursor.identity.assistant_message_id
        if let previous = journalContent[owner]?[id] {
            guard previous.cursor.identity == content.cursor.identity,
                  sequence > (UInt64(previous.cursor.sequence) ?? 0) else { return }
        }
        journalContent[owner, default: [:]][id] = content
        rebuild()
    }

    private func rebuild() {
        var streams: [[Row]] = []
        for participant in room?.room.participants ?? [] {
            let owner = participant.contextConversationID
            var stream: [Row] = []
            for messageID in messageOrder[owner, default: []] {
                guard let projected = messages[owner]?[messageID] else { continue }
                guard let message = IOSConversationProjectionPresenter.message(from: projected,
                    activeRun: runs[owner], surface: surfaces[owner]) else { continue }
                var rendered = [message]
                if let content = journalContent[owner]?[projected.messageID] {
                    ChatMessageDraftReducer.applyJournalContent(content, in: &rendered, conversationID: owner)
                }
                stream.append(Row(participant: participant, projected: projected, message: rendered[0]))
            }
            streams.append(stream)
        }
        var offsets = Array(repeating: 0, count: streams.count)
        var result: [Row] = []
        while let next = streams.indices.filter({ offsets[$0] < streams[$0].count }).min(by: {
            let lhs = streams[$0][offsets[$0]], rhs = streams[$1][offsets[$1]]
            return lhs.projected.createdAtMs == rhs.projected.createdAtMs
                ? $0 < $1 : lhs.projected.createdAtMs < rhs.projected.createdAtMs
        }) {
            result.append(streams[next][offsets[next]])
            offsets[next] += 1
        }
        rows = result
    }
}

@MainActor final class IOSRoomExecutionService {
    let runtime: IOSApplicationRuntime
    let manager: ChatManager
    init(runtime: IOSApplicationRuntime, manager: ChatManager) { self.runtime = runtime; self.manager = manager }

    func prepare(_ receipt: IOSRoomSubmission) async throws -> IOSAgentRoomService.ExecutionIntent {
        if let entry = try expertEntry(receipt) {
            let prepared = try IOSPreparedRunModel.prepareExpert(entry, using: runtime)
            _ = prepared
            return .init(execution_id: entry.child_submission_id, envelope: try expertEnvelope(receipt, entry: entry))
        }
        if let context = receipt.contextConversationID, let id = UUID(uuidString: context),
           let owner = manager.ensureExecutionForConversation(id), owner.getCurrentModel()?.isWebBackend == true {
            guard let executionID = UUID(uuidString: receipt.id) else { throw IOSApplicationRuntimeError.invalidResponse }
            let bound = try await owner.prepareRemoteRoomExecution(text: receipt.input.text, executionID: executionID)
            guard let digest = bound.request_digest else { throw IOSApplicationRuntimeError.invalidResponse }
            return .init(execution_id: bound.identity.submission_id,
                envelope: .remoteHost(.init(kind: "remote_host", identity: bound.identity, request_digest: digest)))
        }
        return .init(execution_id: receipt.id, envelope: try envelope(receipt))
    }

    private func expertEntry(_ receipt: IOSRoomSubmission) throws -> AppleExpertMessageEntry<AgentCoreJSONValue>? {
        guard let parent = receipt.input.parentMessageID, let owner = receipt.input.conversationID else { return nil }
        guard let manifest = try IOSAgentRoomService(runtime: runtime).expertManifest(conversationID: owner, messageID: parent),
              manifest.input.room_id == receipt.input.roomID, manifest.input.text == receipt.input.text,
              let entry = manifest.entries.first(where: { $0.child_submission_id == receipt.id }),
              entry.participant.context_conversation_id == receipt.contextConversationID,
              entry.participant.participant_id == receipt.selectedParticipantID else {
            throw IOSApplicationRuntimeError.rejected("The complete original expert declaration is unavailable")
        }
        return entry
    }

    private func expertEnvelope(_ receipt: IOSRoomSubmission, entry: AppleExpertMessageEntry<AgentCoreJSONValue>) throws -> IOSAgentRoomService.ExecutionIntent.Envelope {
        guard let context = receipt.contextConversationID, let conversation = try runtime.loadConversation(id: context),
              conversation.configurationRevision == entry.context_configuration_revision else {
            throw IOSApplicationRuntimeError.rejected("The expert context configuration changed after admission")
        }
        return .init(kind: "native", platform: "ios", conversation_configuration_revision: entry.context_configuration_revision,
            model_profile_id: entry.model_declaration.profile_id, model_profile_revision: entry.model_declaration.profile_revision,
            expected_parent_message_id: conversation.messages.last?.id, text: receipt.input.text)
    }

    private func envelope(_ receipt: IOSRoomSubmission) throws -> IOSAgentRoomService.ExecutionIntent.Envelope {
        guard let context = receipt.contextConversationID, let id = UUID(uuidString: context),
              let owner = manager.ensureExecutionForConversation(id),
              let model = owner.getCurrentModel(),
              let profile = try runtime.modelProfile(id: model.id), profile.enabled, profile.deletedAtMs == nil,
              let conversation = try runtime.loadConversation(id: context),
              let revision = conversation.configurationRevision else {
            throw IOSApplicationRuntimeError.rejected("Room execution model or configuration is unavailable")
        }
        return .init(kind: "native", platform: "ios", conversation_configuration_revision: revision,
            model_profile_id: profile.id, model_profile_revision: profile.revision,
            expected_parent_message_id: conversation.messages.last?.id, text: receipt.input.text)
    }

    func execute(_ receipt: IOSRoomSubmission, intent: IOSAgentRoomService.ExecutionIntent) async throws {
        if case .remoteHost(let remote) = intent.envelope {
            guard receipt.state == "executing", receipt.executionID == intent.execution_id,
                  receipt.contextConversationID == remote.identity.conversation_id,
                  intent.execution_id == remote.identity.submission_id,
                  let id = UUID(uuidString: remote.identity.conversation_id),
                  let owner = manager.ensureExecutionForConversation(id) else {
                throw IOSApplicationRuntimeError.rejected("Remote Room execution owner changed")
            }
            try await owner.executeRemoteRoomRequest(remote, text: receipt.input.text)
            return
        }
        guard let native = intent.envelope.native,
              receipt.state == "executing", receipt.executionID == intent.execution_id,
              let context = receipt.contextConversationID, let id = UUID(uuidString: context),
              let executionID = UUID(uuidString: intent.execution_id),
              let owner = manager.ensureExecutionForConversation(id) else {
            throw IOSApplicationRuntimeError.rejected("The captured Room execution configuration changed; no new request was sent")
        }
        if let entry = try expertEntry(receipt) {
            guard intent.execution_id == entry.child_submission_id,
                  native.model_profile_id == entry.model_declaration.profile_id,
                  native.model_profile_revision == entry.model_declaration.profile_revision,
                  native.conversation_configuration_revision == entry.context_configuration_revision,
                  native.text == receipt.input.text, native.platform == "ios",
                  let current = try runtime.loadConversation(id: context),
                  current.configurationRevision == entry.context_configuration_revision else {
                throw IOSApplicationRuntimeError.rejected("The original expert execution intent changed")
            }
            try await owner.processExpertMessage(native.text, submissionID: receipt.id, entry: entry)
        } else {
            guard try envelope(receipt) == intent.envelope else { throw IOSApplicationRuntimeError.invalidResponse }
            _ = try await owner.processMessage(native.text, userMessageID: executionID)
        }
    }

    func recover(_ receipt: IOSRoomSubmission, intent: IOSAgentRoomService.ExecutionIntent) async throws {
        guard receipt.executionID == intent.execution_id, let context = receipt.contextConversationID,
              let id = UUID(uuidString: context), let owner = manager.ensureExecutionForConversation(id) else {
            throw IOSApplicationRuntimeError.rejected("Room recovery owner changed")
        }
        try await owner.recoverRoomExecution(executionID: intent.execution_id)
    }

    func cancelPrepared(_ receipt: IOSRoomSubmission) async throws {
        guard receipt.state == "cancelled", let context = receipt.contextConversationID,
              let id = UUID(uuidString: context), let owner = manager.ensureExecutionForConversation(id) else { return }
        try await owner.cancelPreparedRoomRequest(executionID: receipt.executionID ?? receipt.id)
    }
}
#endif

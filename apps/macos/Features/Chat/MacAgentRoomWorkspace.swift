// SPDX-License-Identifier: Apache-2.0
// Room presentation owns drafts and receipt feedback; Core owns dispatch.
import Foundation
import Combine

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

typealias MacRoomDraft = AppleRoomDraft

nonisolated enum MacExpertMentionPreparationError: Error { case reintroductionRequired }

@MainActor final class MacAgentRoomWorkspace: ObservableObject {
    typealias Pending = ApplePendingRoomSubmission
    let service: MacAgentRoomService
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
    private var mainConversationID: String?
    private var selectedSourceEpochs: [String: [String: String]] = [:]
    private var selectedSourceIDs: [String: [String: String]] = [:]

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

    @Published var rooms: [MacAgentRoomSnapshot] = []
    @Published var directory: [MacPersistentAgent] = []
    private var mentionedExpertRevisions: [String: [String: Int64]] = [:]
    @Published var selectedRoom: MacAgentRoomSnapshot?
    @Published var drafts: [String: MacRoomDraft] = [:]
    @Published var submissions: [String: [MacRoomSubmission]] = [:]
    @Published var pending: [String: [Pending]] = [:]
    @Published var errors: [String: String] = [:]
    @Published var directoryError: String?
    @Published private(set) var conversationAssociation: MacConversationRoomAssociation?
    @Published var peerExchanges: [AppleExpertPeerView] = []
    @Published private var remotePeerContexts: Set<String> = []

    var transcriptOwners: [String: MacWorkspaceModel] {
        let owners = executionService?.owners ?? [:]
        return mainIsRemote?() == true ? owners.filter { remotePeerContexts.contains($0.key) } : owners
    }
    @Published private(set) var admissionError: String?
    @Published private(set) var resumableExpertMessages: [String: AppleExpertMessageManifest<MacCanonicalJSONValue>] = [:]
    @Published private(set) var resumingExpertMessage: String?
    @Published private(set) var expertResumeError: String?
    var restoreEpoch: UInt64 = 0
    private var admissionOwner: String?

    /// The admission error only applies to the conversation it was raised for.
    func admissionError(for conversationID: String?) -> String? {
        guard let conversationID, admissionOwner == conversationID else { return nil }
        return admissionError
    }

    func dismissAdmissionError() {
        admissionError = nil
        admissionOwner = nil
    }

    /// One complete native Host capture/admission; retries retain the original business intent.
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

    /// Continue the current joined snapshot, never silently select a newer directory revision.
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
                    let child = entry.child_submission_id
                    guard let receipt = try await Task.detached(operation: {
                        try service.submission(roomID: association.roomID, submissionID: child)
                    }).value, receipt.contextConversationID == entry.participant.context_conversation_id,
                          receipt.selectedParticipantID == entry.participant.participant_id, receipt.input.parentMessageID == parent else {
                        throw MacApplicationPortError.invalidResponse
                    }
                    guard current() else { return }
                    applyReceipt(receipt)
                    if ["selected", "executing"].contains(receipt.state) {
                        let context = entry.participant.context_conversation_id
                        let exists = try await Task.detached { try service.executionExists(contextID: context, executionID: child) }.value
                        guard current() else { return }
                        if exists { executionService?.observe(contextID: context); observeExecution(receipt) }
                        else { missing = true }
                    }
                }
                if missing { resumableExpertMessages[parent] = manifest } else { resumableExpertMessages[parent] = nil }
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
                let child = entry.child_submission_id
                guard let receipt = try await Task.detached(operation: { try service.submission(roomID: plan.input.room_id, submissionID: child) }).value,
                      receipt.contextConversationID == entry.participant.context_conversation_id,
                      receipt.selectedParticipantID == entry.participant.participant_id, receipt.input.parentMessageID == messageID else { throw MacApplicationPortError.invalidResponse }
                receipts.append(receipt)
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

    var selectionEpoch: UInt64 = 0
    var draftStorageRevisions: [String: Int64] = [:]
    var loadedDrafts = Set<String>()
    var savingDrafts: [String: Task<Void, Never>] = [:]
    var durablePendingIDs: [String: Set<String>] = [:]

    let executeOwner: (@MainActor (MacRoomSubmission, MacAgentRoomService.ExecutionIntent) async throws -> Void)?
    var prepareOwner: (@MainActor (MacRoomSubmission) async throws -> MacAgentRoomService.ExecutionIntent)?
    var recoverOwner: (@MainActor (MacRoomSubmission, MacAgentRoomService.ExecutionIntent) async throws -> Void)?
    var cancelPreparedOwner: (@MainActor (MacRoomSubmission) async throws -> Void)?
    @Published var startingExecutions = Set<String>()
    var deliveryTasks: [String: Task<Void, Never>] = [:]
    var routeSubmission: (@MainActor (MacRoomSubmission, MacAgentRoomSnapshot) async throws -> MacRoomSubmission)?
    private var executionObservers: [String: Task<Void, Never>] = [:]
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

    init(service: MacAgentRoomService,
         executeOwner: (@MainActor (MacRoomSubmission, MacAgentRoomService.ExecutionIntent) async throws -> Void)? = nil) {
        self.service = service
        self.executeOwner = executeOwner
    }

    /// A late observation may update only its original owner and may never
    /// roll a newer cancellation/terminal receipt back to an earlier revision.
    func applyReceipt(_ update: MacRoomSubmission) {
        let roomID = update.input.roomID
        if let index = submissions[roomID]?.firstIndex(where: { $0.id == update.id }) {
            guard let current = submissions[roomID]?[index], current.input == update.input,
                  update.revision > current.revision else { return }
            submissions[roomID]?[index] = update
        } else { submissions[roomID, default: []].append(update) }
        if let parent = update.input.parentMessageID, let manifest = resumableExpertMessages[parent] {
            let terminalStates = Set(["completed", "incomplete", "blocked", "failed", "cancelled"])
            let receipts = submissions[roomID] ?? []
            if manifest.entries.allSatisfy({ entry in receipts.contains {
                $0.id == entry.child_submission_id && terminalStates.contains($0.state)
            } }) { resumableExpertMessages[parent] = nil }
        }
    }

    func observeExecution(_ receipt: MacRoomSubmission) {
        guard receipt.state == "executing", executionObservers[receipt.id] == nil else { return }
        executionObservers[receipt.id] = Task { [weak self, service] in
            defer { self?.executionObservers[receipt.id] = nil }
            while !Task.isCancelled {
                // Core checks the exact canonical seal; missing/unfinished runs
                // remain unconfirmed, never converted to a client success.
                if let update = try? await Task.detached(operation: { try service.observeExecution(receipt) }).value {
                    guard let self, update.input == receipt.input else { return }
                    self.applyReceipt(update)
                    if let parent = update.input.parentMessageID, let owner = update.input.conversationID,
                       self.resumableExpertMessages[parent] != nil {
                        await self.refreshResumableExpertMessages(conversationID: owner, messageIDs: [parent])
                    }
                    if update.state != "executing" { return }
                }
                try? await Task.sleep(for: .seconds(2))
                guard self != nil else { return }
            }
        }
    }
    /// Explicit ID selection can include experts not yet joined. Blank unsaved
    /// composers validate directory identity only; send admission creates their room.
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

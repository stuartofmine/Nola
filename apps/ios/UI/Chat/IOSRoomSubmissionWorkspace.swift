// SPDX-License-Identifier: Apache-2.0
// Room presentation owns drafts and receipt feedback; Core owns dispatch.
import Foundation
import Combine

typealias IOSRoomDraft = AppleRoomDraft

@MainActor final class IOSRoomSubmissionWorkspace: ObservableObject {
    typealias Pending = ApplePendingRoomSubmission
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
    let service: IOSAgentRoomService
    @Published var rooms: [IOSAgentRoomSnapshot] = []
    @Published var directory: [IOSPersistentAgent] = []
    @Published var selectedRoom: IOSAgentRoomSnapshot?
    @Published var drafts: [String: IOSRoomDraft] = [:]
    @Published var submissions: [String: [IOSRoomSubmission]] = [:]
    @Published var peerExchanges: [String: [AppleExpertPeerView]] = [:]
    @Published var pending: [String: [Pending]] = [:]
    @Published var errors: [String: String] = [:]
    @Published var directoryError: String?
    @Published private(set) var conversationAssociation: IOSConversationRoomAssociation?
    @Published private(set) var recoverableExpertManifests: [String: AppleExpertMessageManifest<AgentCoreJSONValue>] = [:]
    @Published private(set) var resumingExpertMessages = Set<String>()
    @Published private(set) var expertResumeError: String?
    var restoreEpoch: UInt64 = 0
    private var visibleExpertMessageIDs = Set<String>()
    private var readingExpertRecovery = Set<String>()
    private var expertRecoveryNeedsRefresh = Set<String>()
    private var expertRecoveryRefreshTasks: [String: Task<Void, Never>] = [:]

    /// Reading a conversation restores presentation and retry state, never starts an expert.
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

    var selectionEpoch: UInt64 = 0
    var draftStorageRevisions: [String: Int64] = [:]
    var loadedDrafts = Set<String>()
    var savingDrafts: [String: Task<Void, Never>] = [:]
    var durablePendingIDs: [String: Set<String>] = [:]

    let executeOwner: (@MainActor (IOSRoomSubmission, IOSAgentRoomService.ExecutionIntent) async throws -> Void)?
    var prepareOwner: (@MainActor (IOSRoomSubmission) async throws -> IOSAgentRoomService.ExecutionIntent)?
    var resumePreparedExpertOwner: (@MainActor (String) async throws -> Bool)?
    var recoverOwner: (@MainActor (IOSRoomSubmission, IOSAgentRoomService.ExecutionIntent) async throws -> Void)?
    var cancelPreparedOwner: (@MainActor (IOSRoomSubmission) async throws -> Void)?
    var startingExecutions = Set<String>()
    var deliveryTasks: [String: Task<Void, Never>] = [:]
    var routeSubmission: (@MainActor (IOSRoomSubmission, IOSAgentRoomSnapshot) async throws -> IOSRoomSubmission)?
    private var executionObservers: [String: Task<Void, Never>] = [:]
    init(service: IOSAgentRoomService,
         executeOwner: (@MainActor (IOSRoomSubmission, IOSAgentRoomService.ExecutionIntent) async throws -> Void)? = nil) {
        self.service = service
        self.executeOwner = executeOwner
    }

    /// A late observation may update only its original owner and may never
    /// roll a newer cancellation/terminal receipt back to an earlier revision.
    func applyReceipt(_ update: IOSRoomSubmission) {
        let roomID = update.input.roomID
        if let index = submissions[roomID]?.firstIndex(where: { $0.id == update.id }) {
            guard let current = submissions[roomID]?[index], current.input == update.input,
                  update.revision > current.revision else { return }
            submissions[roomID]?[index] = update
        } else { submissions[roomID, default: []].append(update) }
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

    /// Coalesce receipt/admission-boundary observations, never layout frames.
    /// The full Core manifest is reread: one admitted peer cannot hide another.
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

    /// Disclosed parent history uses exact Core manifests/receipts, never a
    /// first-page Room list interpreted as the complete conversation history.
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
                    let receipt = try await Task.detached { try service.submission(roomID: association.roomID, submissionID: child) }.value
                    guard current() else { return }
                    guard let receipt, receipt.id == child, receipt.input.parentMessageID == messageID,
                          receipt.input.conversationID == conversationID,
                          receipt.contextConversationID == entry.participant.context_conversation_id,
                          receipt.selectedParticipantID == entry.participant.participant_id else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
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
                if needsExplicitResume { recoverableExpertManifests[messageID] = manifest }
                else { recoverableExpertManifests[messageID] = nil }
            }
        } catch { if current() { errors[association.roomID] = error.localizedDescription } }
    }

    /// Explicit user action reuses the entire original plan. Read/selection never
    /// starts work; already admitted child Runs are observed, never submitted.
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
                let child = entry.child_submission_id
                guard let receipt = try await Task.detached(operation: {
                    try service.submission(roomID: original.input.room_id, submissionID: child)
                }).value, receipt.id == child, receipt.input.parentMessageID == messageID,
                      receipt.input.conversationID == original.input.conversation_id,
                      receipt.contextConversationID == entry.participant.context_conversation_id,
                      receipt.selectedParticipantID == entry.participant.participant_id else {
                    throw IOSApplicationRuntimeError.invalidResponse
                }
                receipts.append(receipt)
            }
            guard current() else { return }
            // Validate the complete collection before dispatching any missing peer.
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

    func observeExecution(_ receipt: IOSRoomSubmission) {
        guard receipt.state == "executing", executionObservers[receipt.id] == nil else { return }
        executionObservers[receipt.id] = Task { [weak self, service] in
            defer { self?.executionObservers[receipt.id] = nil }
            while !Task.isCancelled {
                // Core checks the exact canonical seal; missing/unfinished runs
                // remain unconfirmed, never converted to a client success.
                if let update = try? await Task.detached(operation: { try service.observeExecution(receipt) }).value {
                    guard let self, update.input == receipt.input else { return }
                    self.applyReceipt(update)
                    if let parent = update.input.parentMessageID,
                       self.recoverableExpertManifests[parent] != nil,
                       update.input.conversationID == self.conversationAssociation?.conversationID,
                       update.input.roomID == self.conversationAssociation?.roomID {
                        // A claim may remain at the same Room revision across
                        // actual Begin. Recheck only a displayed recovery card,
                        // using this existing Core observer, until reconciled.
                        self.scheduleExpertRecoveryRefresh(parent)
                    }
                    if update.state != "executing" { return }
                }
                try? await Task.sleep(for: .seconds(2))
                guard self != nil else { return }
            }
        }
    }
}

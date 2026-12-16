// SPDX-License-Identifier: Apache-2.0
// Both clients present the same Core receipts and serialize draft CAS writes per room.
import Foundation

#if os(iOS)
typealias AppleRoomWorkspace = IOSRoomSubmissionWorkspace
private let roomStrings: String? = nil
#else
typealias AppleRoomWorkspace = MacAgentRoomWorkspace
private let roomStrings: String? = "Chat"
#endif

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
}

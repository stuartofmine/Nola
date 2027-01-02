// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Observation

nonisolated extension AppleContinuityError {
    static func failure(_ error: Error, fallback: String = "failed") -> String {
        if (error as? URLError)?.code == .resourceUnavailable { return "upgradeHost" }
        switch error as? AppleContinuityError {
        case .locked: return "locked"
        case .busy: return "busy"
        case .expired: return "expired"
        case .unpaired: return "connectHost"
        case .uncertain: return "uncertain"
        default: return fallback
        }
    }
}

nonisolated extension ComposerCommand {
    /// Keep partial command names in memory too, so typing the final
    /// character does not replace the main draft with a "/bt" prefix.
    static func isTemporaryQuestion(_ text: String) -> Bool {
        let value = text.drop(while: \.isWhitespace)
        guard value.first == "/" else { return false }
        let command = "/" + ComposerCommand.btw.rawValue
        let name = value.prefix { !$0.isWhitespace }
        if name.utf8.count < command.utf8.count {
            return name.endIndex == value.endIndex && command.hasPrefix(name.lowercased())
        }
        return name.utf8.count == command.utf8.count && name.lowercased() == command
    }
}

/// The platform supplies its native transcript and side question surface.
/// Both clients share the same lease, renewal and request lifetime. Neither
/// a token nor the remote draft belongs to the regular local conversation.
@MainActor
protocol AppleHandoffActions: AnyObject {
    associatedtype Message: Identifiable where Message.ID == UUID
    init()
    func bindHandoff(_ client: AppleHostConversationClient?)
    func ask(_ text: String, answered: (() -> Void)?)
    static func render(_ row: AppleHostMessageWindow.Row, id: UUID) -> Message
}

@MainActor @Observable final class AppleHostHandoffSession<Actions: AppleHandoffActions> {
    let actions = Actions()
    private(set) var client: AppleHostConversationClient?
    private(set) var starting = false
    private(set) var releasing = false
    private(set) var failure: String?
    private(set) var warning: String?
    private(set) var serverError: String?
    private(set) var snapshot: AppleConversationRuntimeSnapshot?
    private(set) var messages: [Actions.Message] = []
    private(set) var before: Int64?
    private(set) var loadingEarlier = false
    private(set) var sending = false
    private(set) var changing = false
    var draft = "" {
        didSet {
            guard oldValue != draft else { return }
            draftVersion = UUID()
            if ComposerCommand.isTemporaryQuestion(draft) {
                if beforeSideQuestion == nil { beforeSideQuestion = oldValue }
            } else {
                beforeSideQuestion = nil
            }
        }
    }
    private var beforeSideQuestion: String?
    private var draftVersion = UUID()
    private var pendingVersion: UUID?
    private var generation = UUID()
    private var readID = UUID()
    private var readInFlight = false
    /// Waits at the Host for the next words of a reply or the next run. Any other read ends the wait.
    private var following: Task<AppleConversationRuntimeSnapshot, Error>?
    private var pendingHistoryRead = false
    private var pendingClearWarning = false
    private var lastSurfacedErrorStamp: String?
    private var deadline: ContinuousClock.Instant = .now
    private var renewal: Task<Void, Never>?
    private var polling: Task<Void, Never>?
    private var writer: Task<Void, Never>?
    private var transport: Task<Void, Never>?
    private var acquirer: Task<Void, Never>?
    // Never rebind a lease after a failed return. This reference exists
    // solely for an explicit retry of release against the same Host.
    private var pendingReturn: AppleHostConversationClient?

    var active: Bool { client != nil && snapshot != nil && !releasing }
    var returnUnconfirmed: Bool { pendingReturn != nil }
    var busy: Bool { snapshot?.activeRunID != nil || sending }
    var draftInFlight: Bool {
        guard let pendingVersion else { return false }
        return pendingVersion == draftVersion
    }
    var pending: AppleRuntimePendingInteraction? {
        guard let snapshot, let first = snapshot.pendingInteractions.first,
              AppleRemoteHostAPI.sameOwner(first.conversationID, snapshot.conversationID),
              first.runId == nil || first.runId == snapshot.activeRunID else { return nil }
        return first
    }

    func startAcquire(host: AppleContinuityHost, storeEpoch: String?, row: AppleHostConversation) {
        guard !starting, client == nil, !releasing, pendingReturn == nil else { return }
        acquirer?.cancel()
        acquirer = Task { [weak self] in
            await self?.acquire(host: host, storeEpoch: storeEpoch, row: row)
        }
    }

    func acquire(host: AppleContinuityHost, storeEpoch: String?, row: AppleHostConversation) async {
        guard !starting, client == nil, !releasing, pendingReturn == nil else { return }
        starting = true
        failure = nil
        warning = nil
        serverError = nil
        let attempt = UUID()
        generation = attempt
        defer { if generation == attempt { starting = false } }
        do {
            guard host.stillSelected else { throw AppleContinuityError.unpaired }
            let candidate = try AppleHostConversationClient(host: host, owner: row.id, takeOver: true, storeEpoch: storeEpoch)
            let start = ContinuousClock.now
            let grant: AppleConversationHandoff
            do {
                grant = try await candidate.status("acquire")
            } catch {
                // Even a lost response can leave the lease alive. The same
                // key can only retire this attempt, never another phone's.
                if !(error is AppleContinuityError), (error as? URLError)?.code != .resourceUnavailable {
                    Self.relinquish(candidate)
                }
                throw error
            }
            guard grant.active, grant.owned else { throw AppleContinuityError.locked }
            guard grant.ttl_ms > 0 else {
                Self.relinquish(candidate)
                throw AppleContinuityError.expired
            }
            guard generation == attempt, !Task.isCancelled, host.stillSelected else {
                Self.relinquish(candidate)
                throw AppleContinuityError.expired
            }
            client = candidate
            deadline = start.advanced(by: .milliseconds(min(60_000, grant.ttl_ms)))
            actions.bindHandoff(candidate)
            renewal = Task { [weak self] in
                while !Task.isCancelled {
                    do { try await Task.sleep(for: .seconds(20)) } catch { return }
                    guard let self, let client = self.authorized(attempt) else { return }
                    let sent = ContinuousClock.now
                    do {
                        let renewed = try await client.status("renew")
                        guard self.generation == attempt else { return }
                        guard renewed.active, renewed.owned, renewed.ttl_ms > 0 else { throw AppleContinuityError.expired }
                        self.deadline = sent.advanced(by: .milliseconds(min(60_000, renewed.ttl_ms)))
                    } catch {
                        if self.generation == attempt { self.end(reason: Self.leaseFailure(error)) }
                        return
                    }
                }
            }
            try await refresh(attempt, history: true)
            guard generation == attempt else { return }
            polling = Task { [weak self] in
                var idleSeconds = 4
                while !Task.isCancelled {
                    // Keep lease renewal independent. Recheck locally during idle backoff
                    // so a new submission resumes live updates within one second.
                    if self?.snapshot?.follow != nil, self?.readInFlight == false {
                        // The Host holds the next request until something happens in this chat.
                    } else if self?.busy == true {
                        do { try await Task.sleep(for: .milliseconds(850)) } catch { return }
                    } else {
                        for _ in 0..<idleSeconds {
                            do { try await Task.sleep(for: .seconds(1)) } catch { return }
                            guard self?.generation == attempt else { return }
                            if self?.busy == true { break }
                        }
                    }
                    guard let self, self.generation == attempt else { return }
                    let revision = self.snapshot?.revision
                    do {
                        try await self.refresh(attempt, following: true)
                        let quiet = !self.busy && self.snapshot?.revision == revision
                            && self.snapshot?.pendingInteractions.isEmpty == true
                            && self.snapshot?.queuedMessages.isEmpty == true
                            && self.snapshot?.backgroundTasks.isEmpty == true
                        idleSeconds = quiet ? min(16, idleSeconds * 2) : 4
                    } catch {
                        idleSeconds = 4
                        self.report(error, attempt: attempt, fallback: "loadFailed")
                        do { try await Task.sleep(for: .seconds(1)) } catch { return }
                    }
                }
            }
        } catch {
            guard generation == attempt else { return }
            end(reason: Self.leaseFailure(error))
        }
    }

    private static func leaseFailure(_ error: Error, fallback: String = "failed") -> String {
        let reason = AppleContinuityError.failure(error, fallback: fallback)
        return reason == "connectHost" ? "hostChanged" : reason
    }

    private func authorized(_ attempt: UUID) -> AppleHostConversationClient? {
        guard generation == attempt, let client else { return nil }
        guard client.host.stillSelected else {
            end(reason: "hostChanged")
            return nil
        }
        guard ContinuousClock.now < deadline else {
            end(reason: "expired")
            return nil
        }
        return client
    }

    private static func relinquish(_ client: AppleHostConversationClient) {
        Task { _ = try? await client.status("release") }
    }

    @discardableResult
    private func detach(reason: String?) -> AppleHostConversationClient? {
        let owned = client
        generation = UUID()
        renewal?.cancel()
        polling?.cancel()
        transport?.cancel()
        writer?.cancel()
        acquirer?.cancel()
        renewal = nil; polling = nil; writer = nil; transport = nil; acquirer = nil
        actions.bindHandoff(nil)
        client = nil
        snapshot = nil
        messages = []
        before = nil
        failure = reason
        serverError = nil
        starting = false
        sending = false
        pendingVersion = nil
        changing = false
        loadingEarlier = false
        return owned
    }

    func end(reason: String? = nil) {
        let returning = pendingReturn
        pendingReturn = nil
        let owned = detach(reason: reason) ?? returning
        if let owned { Self.relinquish(owned) }
    }

    /// Re-verifies and renews an active background handoff immediately when the
    /// app returns to foreground so brief app switches never drop the lease.
    func renewIfNeeded() {
        let attempt = generation
        guard let client, !releasing else { return }
        guard client.host.stillSelected else {
            end(reason: "hostChanged")
            return
        }
        Task { [weak self] in
            let sent = ContinuousClock.now
            do {
                let renewed = try await client.status("renew")
                guard let self, self.generation == attempt else { return }
                guard renewed.active, renewed.owned, renewed.ttl_ms > 0 else {
                    self.end(reason: "expired")
                    return
                }
                self.deadline = sent.advanced(by: .milliseconds(min(60_000, renewed.ttl_ms)))
                try? await self.refresh(attempt, history: false, clearWarning: true)
            } catch {
                guard let self, self.generation == attempt else { return }
                let reason = Self.leaseFailure(error)
                if reason == "expired" || reason == "locked" || reason == "hostChanged" {
                    self.end(reason: reason)
                }
            }
        }
    }

    func release() async -> Bool {
        guard !releasing else { return false }
        guard let owned = pendingReturn ?? detach(reason: nil) else { return true }
        let attempt = generation
        pendingReturn = nil
        releasing = true
        defer { releasing = false }
        do {
            let state = try await owned.status("release")
            guard !state.owned else { throw AppleContinuityError.invalid }
            return generation == attempt
        } catch {
            guard generation == attempt else { return false }
            if case AppleContinuityError.expired = error { return true }
            if case AppleContinuityError.unpaired = error { failure = "hostChanged" }
            else if case AppleContinuityError.locked = error { failure = "locked" }
            else if owned.host.stillSelected {
                pendingReturn = owned
                failure = "releaseFailed"
            } else { failure = "hostChanged" }
            return false
        }
    }

    private func report(_ error: Error, attempt: UUID, fallback: String) {
        guard generation == attempt else { return }
        if case .serverError(let message) = error as? AppleContinuityError {
            serverError = message
            if warning == "uncertain" { warning = nil }
            return
        }
        let key = Self.leaseFailure(error, fallback: fallback)
        if key == "expired" || key == "locked" || key == "hostChanged" { end(reason: key) }
        else if warning != "uncertain" { warning = key }
    }

    func dismissServerError() {
        serverError = nil
    }

    func retryRead(userInitiated: Bool = false) async {
        let attempt = generation
        if userInitiated { serverError = nil }
        do { try await refresh(attempt, history: true, clearWarning: userInitiated) }
        catch { report(error, attempt: attempt, fallback: "loadFailed") }
    }

    private func refresh(_ attempt: UUID, history: Bool = false, clearWarning: Bool = false,
                         following follows: Bool = false) async throws {
        guard authorized(attempt) != nil else { return }
        if readInFlight {
            pendingHistoryRead = pendingHistoryRead || history
            pendingClearWarning = pendingClearWarning || clearWarning
            following?.cancel()
            return
        }
        readInFlight = true
        var needHistory = history
        var needClearWarning = clearWarning
        var waits = follows
        defer { readInFlight = false }
        while true {
            guard generation == attempt, let currentOwner = authorized(attempt) else { return }
            let request = UUID()
            readID = request
            let next: AppleConversationRuntimeSnapshot
            if waits, let seen = snapshot?.follow {
                let wait = Task { try await currentOwner.snapshot(after: seen) }
                following = wait
                defer { following = nil }
                do {
                    next = try await withTaskCancellationHandler { try await wait.value } onCancel: { wait.cancel() }
                } catch where wait.isCancelled && !Task.isCancelled {
                    // Something else changed the chat and wants to see it now.
                    waits = false
                    needHistory = needHistory || pendingHistoryRead
                    needClearWarning = needClearWarning || pendingClearWarning
                    pendingHistoryRead = false
                    pendingClearWarning = false
                    continue
                }
            } else {
                next = try await currentOwner.snapshot()
            }
            guard generation == attempt, readID == request else { return }
            // The words of a reply move the revision. Stored messages move the cursor.
            let historyChanged = needHistory
                || snapshot?.activeRunID != next.activeRunID
                || (next.follow == nil && snapshot?.revision != next.revision)
                || snapshot?.control.projectionCursor != next.control.projectionCursor
            if historyChanged {
                let page = try await currentOwner.history()
                guard generation == attempt, readID == request else { return }
                let rows = renderRows(page)
                if let first = rows.first, let overlap = messages.firstIndex(where: { $0.id == first.id }) {
                    messages = Array(messages.prefix(overlap)) + rows
                } else {
                    messages = rows
                    before = page.beforeOrdinal
                }
            }
            snapshot = next
            if next.phase == .failed {
                let errMsg = next.lastErrorDetail?.userMessage ?? next.lastError
                let stamp = "\(next.revision):\(next.updatedAtMs):\(errMsg ?? "")"
                if let errMsg, !errMsg.isEmpty, lastSurfacedErrorStamp != stamp {
                    lastSurfacedErrorStamp = stamp
                    serverError = errMsg
                }
            }
            if needClearWarning || warning == "loadFailed" || (warning == "uncertain" && !sending) {
                warning = nil
            }
            if pendingHistoryRead || pendingClearWarning {
                needHistory = pendingHistoryRead
                needClearWarning = pendingClearWarning
                pendingHistoryRead = false
                pendingClearWarning = false
                continue
            }
            break
        }
    }

    func stopActiveRun() {
        if let run = snapshot?.activeRunID {
            mutate(stopping: true) { try await $0.stop(run) }
        } else if sending {
            transport?.cancel()
            transport = nil
            sending = false
            pendingVersion = nil
            Task { await retryRead(userInitiated: true) }
        }
    }

    func loadEarlier() async {
        let attempt = generation
        guard !loadingEarlier, let cursor = before, let client = authorized(attempt) else { return }
        loadingEarlier = true
        defer { if generation == attempt { loadingEarlier = false } }
        do {
            let page = try await client.history(before: cursor)
            guard generation == attempt, before == cursor else { return }
            let current = Set(messages.map(\.id))
            messages.insert(contentsOf: renderRows(page, newer: current), at: 0)
            before = page.beforeOrdinal
        } catch { report(error, attempt: attempt, fallback: "loadFailed") }
    }

    // Use one ForEach for the live row and its committed version. Keeping the
    // same row identity preserves an explicit disclosure through turn sealing.
    func transcriptRows(live: Actions.Message?) -> [Actions.Message] {
        guard let live else { return messages }
        var rows = messages
        if let index = rows.lastIndex(where: { $0.id == live.id }) { rows[index] = live }
        else { rows.append(live) }
        return rows
    }

    static func liveID(_ run: String) -> UUID {
        AppleCanonicalMessageIdentity.stableUUID(for: run + ":assistant")
    }

    private func renderRows(_ page: AppleHostMessageWindow, newer: Set<UUID> = []) -> [Actions.Message] {
        // The final assistant row owns the live ID even on a later handoff.
        // Earlier rows of that run keep their canonical IDs across page boundaries.
        var finalRows: [String: String] = [:]
        for row in page.messages where row.role == "assistant" && !row.id.isEmpty {
            if let run = row.runID, !run.isEmpty { finalRows[run] = row.id }
        }
        var seen = newer
        return page.messages.compactMap { row in
            guard !row.id.isEmpty, row.role == "assistant" || row.role == "user" else { return nil }
            let id: UUID
            if row.role == "assistant", let run = row.runID, finalRows[run] == row.id {
                let live = Self.liveID(run)
                id = newer.contains(live) ? AppleCanonicalMessageIdentity.stableUUID(for: row.id) : live
            } else {
                id = AppleCanonicalMessageIdentity.stableUUID(for: row.id)
            }
            guard seen.insert(id).inserted else { return nil }
            return Actions.render(row, id: id)
        }
    }

    static func json(_ value: AppleCoreJSONValue?) -> String {
        guard let value, let data = try? AppleJSONCodec.encoder.encode(value) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }

    func send(locale: Locale, queued: AppleQueuedMessageItem? = nil, parseSlashCommands: Bool = true) {
        let attempt = generation
        guard let client = authorized(attempt), !changing, !draftInFlight, warning != "uncertain" else { return }
        let version = draftVersion
        var text = queued?.content ?? draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty else { return }
        if parseSlashCommands, queued == nil, let parsed = ComposerCommand.parse(String(draft.drop(while: \.isWhitespace))), parsed.command == .btw {
            guard !parsed.argument.isEmpty else { warning = "sideEmpty"; return }
            let originalDraft = beforeSideQuestion ?? ""
            warning = nil
            actions.ask(parsed.argument) {
                if self.generation == attempt && self.draftVersion == version { self.draft = originalDraft }
            }
            return
        }
        if parseSlashCommands && queued == nil && text.hasPrefix("//") { text.removeFirst() }
        guard !sending, snapshot?.activeRunID == nil else {
            if queued == nil {
                let content = text
                mutate { current in
                    try await current.enqueue(content)
                    if self.generation == attempt && self.draftVersion == version { self.draft = "" }
                }
            }
            return
        }
        guard queued == nil || queued == snapshot?.queuedMessages.first else { return }
        sending = true
        pendingVersion = queued == nil ? version : nil
        warning = nil
        serverError = nil
        let content = text
        transport = Task { [self] in
            defer { if generation == attempt { sending = false; pendingVersion = nil; transport = nil } }
            do {
                try await client.send(content, queuedID: queued?.id, locale: locale.identifier) { [weak self] in
                    guard let self, self.generation == attempt else { return }
                    if queued == nil, self.draftVersion == version { self.draft = "" }
                    Task { await self.retryRead() }
                }
            } catch {
                report(error, attempt: attempt, fallback: "uncertain")
            }
            guard generation == attempt else { return }
            await retryRead()
        }
    }

    func mutate(stopping: Bool = false, _ body: @escaping @MainActor (AppleHostConversationClient) async throws -> Void) {
        let attempt = generation
        guard let client = authorized(attempt), !changing, stopping || warning != "uncertain" else { return }
        changing = true
        warning = nil
        serverError = nil
        writer = Task {
            defer { if generation == attempt { changing = false; writer = nil } }
            do {
                try await body(client)
                try await refresh(attempt, history: true)
            } catch { report(error, attempt: attempt, fallback: "uncertain") }
        }
    }
}

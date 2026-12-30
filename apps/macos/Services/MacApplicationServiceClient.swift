// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Connects native macOS presentation code to the single-writer Nola Application Service.

import Foundation
import Darwin
#if canImport(NolaCore)
import NolaCore
#endif

nonisolated struct MacGitHubSkillSearchResult: Decodable, Identifiable, Equatable, Sendable {
    let repo: String
    let description: String?
    let stars: Int?
    let url: String?
    let defaultBranch: String?
    let updatedAt: String?
    var id: String { repo }

    private enum CodingKeys: String, CodingKey {
        case repo, description, stars, url
        case defaultBranch = "default_branch", updatedAt = "updated_at"
    }
}

nonisolated struct MacGitHubSkillSearchResponse: Decodable, Sendable {
    let ok: Bool?
    let query: String?
    let count: Int?
    let results: [MacGitHubSkillSearchResult]
}

nonisolated struct MacGitHubSkillInstallResult: Decodable, Equatable, Sendable {
    let name: String
    let loadName: String?
    let description: String?
    let repo: String?
    let branch: String?
    let skillPath: String?
    let path: String?

    private enum CodingKeys: String, CodingKey {
        case name, description, repo, branch, path
        case loadName = "load_name", skillPath = "skill_path"
    }
}

nonisolated struct MacGitHubSkillInstallResponse: Decodable, Sendable {
    let ok: Bool?
    let installed: MacGitHubSkillInstallResult
}

nonisolated enum MacApplicationServiceError: LocalizedError, Sendable {
    case executableUnavailable, invalidResponse, queuedMessageStale
    case launchFailed(String), incompatibleStore(String), connectionFailed(String), rejected(String)
    case outcomePending(requestID: String)
    case revisionConflict(scope: String, expected: UInt64, actual: UInt64)

    var errorDescription: String? {
        switch self {
        case .executableUnavailable: return String(localized: "The Nola Application Service is unavailable.")
        case .launchFailed(let detail): return String(format: String(localized: "The Nola Application Service could not start: %@"), detail)
        case .incompatibleStore(let detail): return detail
        case .connectionFailed(let detail): return String(format: String(localized: "The Nola Application Service connection failed: %@"), detail)
        case .invalidResponse: return String(localized: "The Nola Application Service returned an invalid response.")
        case .outcomePending(let requestID): return String(format: String(localized: "Request %@ was accepted, but its result is not confirmed. Refresh before submitting it again."), requestID)
        case .queuedMessageStale: return AppleQueueCopy.stale
        case .rejected(let message): return message
        case .revisionConflict(let scope, let expected, let actual):
            return String(format: String(localized: "The operation conflicted with a newer revision of %@ (%llu expected, %llu current)."), scope, expected, actual)
        }
    }
}

nonisolated final class MacOwnedChildProcessRegistry: @unchecked Sendable {
    static let shared = MacOwnedChildProcessRegistry()
    private let lock = NSLock()
    private var processes: [Int32: Process] = [:]
    private var shuttingDown = false

    init() {}

    func register(_ process: Process) {
        let pid = process.processIdentifier
        guard pid > 0 else { return }
        lock.lock()
        let stopImmediately = shuttingDown
        if !stopImmediately { processes[pid] = process }
        lock.unlock()
        if stopImmediately { stop(process, gracePeriod: 0) }
    }

    func unregister(_ process: Process) {
        lock.lock()
        if processes[process.processIdentifier] === process { processes.removeValue(forKey: process.processIdentifier) }
        lock.unlock()
    }

    func stop(_ process: Process, gracePeriod: TimeInterval = 1) {
        if process.isRunning {
            process.terminate()
            Self.waitUntilExited([process], gracePeriod: gracePeriod)
            Self.forceKillIfRunning(process)
        }
        observeExit(process)
    }

    private func observeExit(_ process: Process) {
        guard process.isRunning else { unregister(process); return }
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 0.1) { [self, process] in observeExit(process) }
    }

    func stopAll(gracePeriod: TimeInterval = 1) {
        lock.lock()
        shuttingDown = true
        let owned = Array(processes.values)
        lock.unlock()
        for process in owned where process.isRunning { process.terminate() }
        Self.waitUntilExited(owned, gracePeriod: gracePeriod)
        for process in owned {
            Self.forceKillIfRunning(process)
            observeExit(process)
        }
    }

    private static func waitUntilExited(_ processes: [Process], gracePeriod: TimeInterval) {
        let deadline = Date().addingTimeInterval(max(0, gracePeriod))
        var pollDelay: TimeInterval = 0.005
        while Date() < deadline, processes.contains(where: \.isRunning) {
            let remaining = deadline.timeIntervalSinceNow
            guard remaining > 0 else { break }
            Thread.sleep(forTimeInterval: min(pollDelay, remaining))
            pollDelay = min(pollDelay * 2, 0.05)
        }
    }

    private static func forceKillIfRunning(_ process: Process) {
        guard process.isRunning else { return }
        let pid = process.processIdentifier
        guard pid > 0 else { return }
        let pgid = Darwin.getpgid(pid)
        if pgid > 0, pgid != Darwin.getpgrp() { _ = Darwin.kill(-pgid, SIGKILL) }
        _ = Darwin.kill(pid, SIGKILL)
    }
}

nonisolated final class MacApplicationQueryCancellation: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var descriptor: Int32?

    func cancel() {
        lock.lock(); defer { lock.unlock() }
        cancelled = true
        if let descriptor { _ = Darwin.shutdown(descriptor, SHUT_RDWR) }
    }

    fileprivate func register(_ descriptor: Int32) throws {
        lock.lock(); defer { lock.unlock() }
        if cancelled { throw CancellationError() }
        self.descriptor = descriptor
    }

    fileprivate func unregister(_ descriptor: Int32) {
        lock.lock(); defer { lock.unlock() }
        if self.descriptor == descriptor { self.descriptor = nil }
    }

    fileprivate func checkCancellation() throws {
        lock.lock(); let isCancelled = cancelled; lock.unlock()
        if isCancelled { throw CancellationError() }
    }
}

nonisolated final class MacApplicationServiceClient: @unchecked Sendable {
    static let protocolVersion = 1
    static let applicationABIVersion: UInt32 = 1
    #if !canImport(NolaCore)
    #error("NolaMac requires NolaCore.framework for its Application Service protocol identity")
    #endif

    static func validateLinkedContract(abiVersion: UInt32, serviceProtocol: UInt32) throws {
        guard abiVersion == applicationABIVersion, serviceProtocol == UInt32(protocolVersion) else {
            throw MacApplicationServiceError.rejected(
                "Application ABI/protocol mismatch: expected \(applicationABIVersion)/\(protocolVersion), received \(abiVersion)/\(serviceProtocol)")
        }
    }

    private static func requireLinkedContract() throws {
        try validateLinkedContract(abiVersion: nola_core_application_abi_version(),
                                   serviceProtocol: nola_core_application_service_protocol_version())
    }

    private static let maximumFrameBytes = 16 * 1_024 * 1_024
    private static let maximumCommandBytes = maximumFrameBytes

    let databaseURL: URL
    let socketURL: URL
    let clientID: String
    private var ownsSupervisorReference: Bool = false
    private let expertHostJournal: ApplePendingCommandJournal

    init(databaseURL: URL) throws {
        try Self.requireLinkedContract()
        self.databaseURL = databaseURL
        self.expertHostJournal = Self.makeExpertHostJournal(databaseURL)
        let hash = Self.databaseIdentityHash(for: databaseURL)
        self.socketURL = Self.serviceSocketURL(for: databaseURL)
        self.clientID = Self.serviceClientID(hash: hash)
        try FileManager.default.createDirectory(at: databaseURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        try MacApplicationServiceSupervisor.shared.ensureRunning(databaseURL: databaseURL, socketURL: socketURL)
        MacApplicationServiceSupervisor.shared.retainClient(socketURL: socketURL)
        ownsSupervisorReference = true
    }

    deinit {
        if ownsSupervisorReference { MacApplicationServiceSupervisor.shared.releaseClient(socketURL: socketURL) }
    }

    private init(databaseURL: URL, socketURL: URL, clientID: String? = nil, retainsSupervisor: Bool = false) {
        self.databaseURL = databaseURL
        self.expertHostJournal = Self.makeExpertHostJournal(databaseURL)
        self.socketURL = socketURL
        self.clientID = clientID ?? Self.serviceClientID(for: databaseURL)
        self.ownsSupervisorReference = retainsSupervisor
        if retainsSupervisor { MacApplicationServiceSupervisor.shared.retainClient(socketURL: socketURL) }
    }

    static func deferred(databaseURL: URL) -> MacApplicationServiceClient {
        let hash = databaseIdentityHash(for: databaseURL)
        return MacApplicationServiceClient(databaseURL: databaseURL, socketURL: serviceSocketURL(for: databaseURL),
                                           clientID: serviceClientID(hash: hash), retainsSupervisor: true)
    }

    func prepare() throws {
        try Self.requireLinkedContract()
        try MacApplicationServiceSupervisor.shared.ensureRunning(databaseURL: databaseURL, socketURL: socketURL, verifyExisting: true)
    }

    func archiveIncompatibleStoreAndPrepare() throws -> URL? {
        try Self.requireLinkedContract()
        return try MacApplicationServiceSupervisor.shared.archiveIncompatibleStoreAndStart(databaseURL: databaseURL, socketURL: socketURL)
    }

    fileprivate static func unstarted(databaseURL: URL, socketURL: URL) -> MacApplicationServiceClient {
        MacApplicationServiceClient(databaseURL: databaseURL, socketURL: socketURL)
    }

    static func isProjectionQuery(commandType: String, arguments: [String: Any]) -> Bool {
        AppleCommandContract.isObservation(commandType, arguments: arguments)
    }

    private func matchesEnvelope(_ response: [String: Any], requestID: String) -> Bool {
        response["request_id"] as? String == requestID
            && response["client_id"] as? String == clientID
            && response["protocol_version"] as? Int == Self.protocolVersion
    }

    private func makeEnvelope(requestID: String, commandType: String, arguments: [String: Any], expectedRevision: UInt64? = nil) -> [String: Any] {
        var request: [String: Any] = [
            "protocol_version": Self.protocolVersion, "request_id": requestID, "client_id": clientID,
            "command": ["type": commandType, "arguments": arguments],
        ]
        if let expectedRevision { request["expected_revision"] = expectedRevision }
        return request
    }

    func execute(
        commandData: Data,
        requestID: String = UUID().uuidString.lowercased(),
        queryCancellation: MacApplicationQueryCancellation? = nil,
        expectedRevision: UInt64? = nil,
        onCommittedRevision: ((UInt64?) -> Void)? = nil
    ) throws -> Data {
        try Self.requireLinkedContract()
        try queryCancellation?.checkCancellation()
        try MacApplicationServiceSupervisor.shared.ensureRunning(databaseURL: databaseURL, socketURL: socketURL)
        guard var command = try JSONSerialization.jsonObject(with: commandData, options: [.fragmentsAllowed]) as? [String: Any],
              let commandType = command.removeValue(forKey: "type") as? String, !commandType.isEmpty else {
            throw MacApplicationServiceError.invalidResponse
        }
        let isProjectionQuery = Self.isProjectionQuery(commandType: commandType, arguments: command)
        let ephemeral = commandType == "conversation_side_question" || commandType == "relay_client_start"
        guard queryCancellation == nil || isProjectionQuery else { throw MacApplicationServiceError.invalidResponse }
        // An unclear outcome may still have written, so report every submission.
        defer { if !isProjectionQuery { NotificationCenter.default.post(name: AppleCoreChanges.didWrite, object: nil) } }
        let request = makeEnvelope(requestID: requestID, commandType: commandType, arguments: command, expectedRevision: expectedRevision)
        var response: [String: Any]
        var attemptedReceiptRecovery = false
        do {
            response = try send(request, queryCancellation: queryCancellation,
                                deadline: ephemeral ? DispatchTime.now().uptimeNanoseconds + 55_000_000_000 : nil)
        } catch {
            try queryCancellation?.checkCancellation()
            if isProjectionQuery || ephemeral { throw error }
            let originalError = error
            try? MacApplicationServiceSupervisor.shared.ensureRunning(databaseURL: databaseURL, socketURL: socketURL, verifyExisting: true)
            let recovered: [String: Any]?
            do { attemptedReceiptRecovery = true; recovered = try recoverReceipt(requestID: requestID) }
            catch { throw originalError }
            guard let recovered else { throw originalError }
            response = recovered
        }
        guard matchesEnvelope(response, requestID: requestID) else { throw MacApplicationServiceError.invalidResponse }
        if response["status"] as? String == "accepted" {
            guard !isProjectionQuery, !ephemeral else { throw MacApplicationServiceError.invalidResponse }
            guard !attemptedReceiptRecovery, let recovered = try recoverReceipt(requestID: requestID) else {
                throw MacApplicationServiceError.outcomePending(requestID: requestID)
            }
            response = recovered
            guard matchesEnvelope(response, requestID: requestID) else { throw MacApplicationServiceError.invalidResponse }
        }
        switch response["status"] as? String {
        case "committed":
            onCommittedRevision?((response["committed_revision"] as? NSNumber)?.uint64Value)
            return try JSONSerialization.data(withJSONObject: response["result"] ?? NSNull(), options: [.fragmentsAllowed])
        case "rejected":
            guard let error = AppleApplicationErrorReceipt.validated(response["error"]) else {
                throw (isProjectionQuery || ephemeral) ? MacApplicationServiceError.invalidResponse : MacApplicationServiceError.outcomePending(requestID: requestID)
            }
            if error.code == "queued_message_stale" { throw MacApplicationServiceError.queuedMessageStale }
            throw MacApplicationServiceError.rejected(error.message)
        case "conflict":
            guard let conflict = response["conflict"] as? [String: Any],
                  let scope = conflict["scope_id"] as? String,
                  let expected = (conflict["expected_revision"] as? NSNumber)?.uint64Value,
                  let actual = (conflict["actual_revision"] as? NSNumber)?.uint64Value else {
                throw MacApplicationServiceError.invalidResponse
            }
            throw MacApplicationServiceError.revisionConflict(scope: scope, expected: expected, actual: actual)
        case "accepted": throw MacApplicationServiceError.outcomePending(requestID: requestID)
        default: throw MacApplicationServiceError.invalidResponse
        }
    }

    func installRelayTransportHooks() {
        let starter: @Sendable (String) async throws -> NolaRelayTunnelEndpoint = { [weak self] pairingURL in
            guard let self else { throw MacApplicationServiceError.rejected("Application service deallocated.") }
            struct StartCmd: Encodable, Sendable {
                let type = "relay_client_start"
                let pairing_url: String
            }
            struct StartResult: Decodable, Sendable {
                let tunnel_id: String
                let local_origin: String
                let logical_origin: String?
                let local_access_token: String
                let room_id: String
            }
            try Task.checkCancellation()
            let cmdData = try JSONEncoder().encode(StartCmd(pairing_url: pairingURL))
            let responseData: Data = try await withCheckedThrowingContinuation { continuation in
                DispatchQueue.global(qos: .default).async(qos: .default, flags: .enforceQoS) {
                    continuation.resume(with: Result {
                        try self.execute(commandData: cmdData)
                    })
                }
            }
            let res = try JSONDecoder().decode(StartResult.self, from: responseData)
            guard !res.tunnel_id.isEmpty, !res.local_access_token.isEmpty,
                  res.room_id == AppleHostConnectionSetup.extractRelayRoomID(pairingURL),
                  let localURL = AppleHostConnectionSetup.endpoint(res.local_origin),
                  localURL.scheme == "http", localURL.host == "127.0.0.1", localURL.port != nil,
                  localURL.path.isEmpty || localURL.path == "/",
                  let logicalURL = AppleHostConnectionSetup.relayLogicalOrigin(roomID: res.room_id),
                  res.logical_origin == nil || res.logical_origin == logicalURL.absoluteString else {
                throw MacApplicationServiceError.invalidResponse
            }
            return NolaRelayTunnelEndpoint(
                tunnelID: res.tunnel_id,
                localOrigin: localURL,
                logicalOrigin: logicalURL,
                localAccessToken: res.local_access_token,
                roomID: res.room_id
            )
        }
        let stopper: @Sendable (String?) async -> Void = { [weak self] tunnelID in
            guard let self else { return }
            struct StopCmd: Encodable, Sendable {
                let type = "relay_client_stop"
                let tunnel_id: String?
            }
            guard let cmdData = try? JSONEncoder().encode(StopCmd(tunnel_id: tunnelID)) else { return }
            await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
                DispatchQueue.global(qos: .default).async(qos: .default, flags: .enforceQoS) {
                    _ = try? self.execute(commandData: cmdData)
                    continuation.resume()
                }
            }
        }
        NolaRelayClientTransport.installTunnelHooks(starter: starter, stopper: stopper)
    }

    private static func makeExpertHostJournal(_ database: URL) -> ApplePendingCommandJournal {
        ApplePendingCommandJournal(databaseURL: database, namespace: .expertHost, validateOwners: AppleExpertHostIntentScope.validateJournalOwners)
    }

    func expertHostOperation<Result: Decodable>(_ operation: AppleExpertHostOperation<MacCanonicalJSONValue>) throws -> Result {
        try Self.requireLinkedContract()
        try MacApplicationServiceSupervisor.shared.ensureRunning(databaseURL: databaseURL, socketURL: socketURL)
        guard let encoded = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(operation)) as? [String: Any] else {
            throw MacApplicationServiceError.invalidResponse
        }
        func rejected(_ error: [String: Any]?) -> MacApplicationServiceError {
            switch error?["code"] as? String {
            case "expert_worker_unavailable": return .rejected(String(localized: "expert.host.expert_worker_unavailable", table: "Chat"))
            case "configuration_unavailable": return .rejected(String(localized: "expert.host.configuration_unavailable", table: "Chat"))
            default: return .rejected(error?["message"] as? String ?? "Expert Host operation rejected")
            }
        }
        func decode(_ response: [String: Any], requestID: String) throws -> Result {
            guard matchesEnvelope(response, requestID: requestID) else { throw MacApplicationServiceError.outcomePending(requestID: requestID) }
            guard response["status"] as? String == "committed" else { throw MacApplicationServiceError.invalidResponse }
            let data = try JSONSerialization.data(withJSONObject: response["result"] ?? NSNull(), options: [.fragmentsAllowed])
            if !operation.isReadOnly { try Self.validateExpertMutationResult(data, operation: operation) }
            return try AppleJSONCodec.decoder.decode(Result.self, from: data)
        }
        func request(_ id: String) -> [String: Any] {
            makeEnvelope(requestID: id, commandType: "host_expert_template_operation", arguments: ["operation": encoded])
        }
        if operation.isReadOnly {
            let id = UUID().uuidString.lowercased()
            let response = try send(request(id))
            if response["status"] as? String == "rejected" {
                guard matchesEnvelope(response, requestID: id), AppleApplicationErrorReceipt.validated(response["error"]) != nil else {
                    throw MacApplicationServiceError.invalidResponse
                }
                throw rejected(response["error"] as? [String: Any])
            }
            return try decode(response, requestID: id)
        }
        let scope = try expertHostJournal.beginTransaction()
        defer { scope.close() }
        var pending = try scope.load()
        let stable = try AppleExpertHostIntentScope.stableIdentity(encoded)
        var existing: (String, [String: Any])?
        for key in pending.keys.sorted() {
            guard let saved = pending[key], saved["client_id"] as? String == clientID,
                  saved["protocol_version"] as? Int == Self.protocolVersion else {
                throw MacApplicationServiceError.outcomePending(requestID: key)
            }
            let original = try AppleExpertHostIntentScope.operation(in: saved)
            if try AppleExpertHostIntentScope.stableIdentity(original) == stable { existing = (key, saved) }
            else if AppleExpertHostIntentScope.intersects(original, encoded) { throw MacApplicationServiceError.outcomePending(requestID: key) }
        }
        let hadPending = existing != nil
        let id: String
        let envelope: [String: Any]
        if let existing { id = existing.0; envelope = existing.1 }
        else { id = UUID().uuidString.lowercased(); envelope = request(id); pending[id] = envelope; try scope.save(pending) }
        let response: [String: Any]
        do {
            if hadPending, let receipt = try recoverReceipt(requestID: id) { response = receipt }
            else { response = try send(envelope) }
        } catch { throw MacApplicationServiceError.outcomePending(requestID: id) }
        guard matchesEnvelope(response, requestID: id) else { throw MacApplicationServiceError.outcomePending(requestID: id) }
        switch response["status"] as? String {
        case "committed":
            let value: Result
            do { value = try decode(response, requestID: id) } catch { throw MacApplicationServiceError.outcomePending(requestID: id) }
            pending[id] = nil; try scope.save(pending)
            return value
        case "rejected":
            let failure = response["error"] as? [String: Any]
            guard let checked = AppleApplicationErrorReceipt.validated(failure), !Self.expertOutcomeNeedsReopen(checked.code) else {
                throw MacApplicationServiceError.outcomePending(requestID: id)
            }
            pending[id] = nil; try scope.save(pending)
            throw rejected(failure)
        default: throw MacApplicationServiceError.outcomePending(requestID: id)
        }
    }

    func resumePendingExpertAdmission<Result: Decodable>(_ input: AppleAdmitExpertConversationMessage) throws -> Result? {
        let scope = try expertHostJournal.beginTransaction()
        let pending: [String: [String: Any]]
        do { pending = try scope.load(); scope.close() } catch { scope.close(); throw error }
        let authority = AppleExpertTemplateAuthority.local()
        let replay = AppleExpertHostOperation<MacCanonicalJSONValue>.admit(
            input: input, context: .init(actor: authority.actor, request_host_id: authority.request_host_id, selections: [], builtins: [])
        )
        guard let encoded = try JSONSerialization.jsonObject(with: AppleJSONCodec.encoder.encode(replay)) as? [String: Any] else {
            throw MacApplicationServiceError.invalidResponse
        }
        let stable = try AppleExpertHostIntentScope.stableIdentity(encoded)
        var found = false
        for key in pending.keys.sorted() {
            guard let saved = pending[key], saved["client_id"] as? String == clientID,
                  saved["protocol_version"] as? Int == Self.protocolVersion else {
                throw MacApplicationServiceError.outcomePending(requestID: key)
            }
            if try AppleExpertHostIntentScope.stableIdentity(AppleExpertHostIntentScope.operation(in: saved)) == stable { found = true }
        }
        guard found else { return nil }
        return try expertHostOperation(replay)
    }

    private static func expertOutcomeNeedsReopen(_ code: String) -> Bool {
        ["command_transaction_commit_outcome_unknown", "runtime_reconciliation_commit_outcome_unknown",
         "command_transaction_commit_failed", "runtime_transaction_commit_failed", "runtime_adoption_failed",
         "runtime_reopen_required", "reopen_required", "command_transaction_rollback_failed",
         "command_savepoint_rollback_failed", "command_savepoint_release_failed"].contains(code)
    }

    private static func validateExpertMutationResult(_ data: Data, operation: AppleExpertHostOperation<MacCanonicalJSONValue>) throws {
        switch operation {
        case .admit(let input, _):
            let value = try AppleJSONCodec.decoder.decode(AppleExpertMessageManifest<MacCanonicalJSONValue>.self, from: data)
            guard value.version == 1, value.input == input, value.entries.map(\.participant) == input.selected_participants else {
                throw MacApplicationServiceError.invalidResponse
            }
        case .prepareResend(let input, _):
            let value = try AppleJSONCodec.decoder.decode(ApplePreparedExpertResend<MacCanonicalJSONValue>.self, from: data)
            guard value.input == input else { throw MacApplicationServiceError.invalidResponse }
        default: throw MacApplicationServiceError.invalidResponse
        }
    }

    private func recoverReceipt(requestID: String) throws -> [String: Any]? {
        let deadline = Date().addingTimeInterval(2)
        var retryDelay: TimeInterval = 0.025
        var acceptedReceipt: [String: Any]?
        repeat {
            let lookupRequestID = UUID().uuidString.lowercased()
            let response = try send(
                makeEnvelope(requestID: lookupRequestID, commandType: "command_receipt", arguments: ["request_id": requestID]),
                deadline: DispatchTime.now().uptimeNanoseconds + UInt64(max(0, deadline.timeIntervalSinceNow) * 1_000_000_000)
            )
            guard matchesEnvelope(response, requestID: lookupRequestID), response["status"] as? String == "committed" else {
                throw MacApplicationServiceError.invalidResponse
            }
            if response["result"] is NSNull {
                Thread.sleep(forTimeInterval: retryDelay); retryDelay = min(retryDelay * 2, 0.25); continue
            }
            guard let receipt = response["result"] as? [String: Any], matchesEnvelope(receipt, requestID: requestID) else {
                throw MacApplicationServiceError.invalidResponse
            }
            if receipt["status"] as? String == "accepted" {
                acceptedReceipt = receipt; Thread.sleep(forTimeInterval: retryDelay); retryDelay = min(retryDelay * 2, 0.25); continue
            }
            return receipt
        } while Date() < deadline
        return acceptedReceipt
    }

    func healthCheck() throws {
        try Self.requireLinkedContract()
        let requestID = UUID().uuidString.lowercased()
        let response = try send(makeEnvelope(requestID: requestID, commandType: "health", arguments: [:]),
                                deadline: DispatchTime.now().uptimeNanoseconds + 250_000_000)
        guard matchesEnvelope(response, requestID: requestID), response["status"] as? String == "committed" else {
            throw MacApplicationServiceError.invalidResponse
        }
    }

    private struct ExecutionBackendsResponse: Decodable {
        let backends: [MacRemoteExecutionBackend]
        private enum CodingKeys: String, CodingKey { case backends }
        init(from decoder: Decoder) throws {
            backends = try decoder.container(keyedBy: CodingKeys.self).decodeIfPresent([MacRemoteExecutionBackend].self, forKey: .backends) ?? []
        }
    }

    func conversationRuntimeSnapshot(conversationID: String, queryCancellation: MacApplicationQueryCancellation? = nil) throws -> AppleConversationRuntimeSnapshot {
        let data = try execute(commandData: try JSONSerialization.data(withJSONObject: [
            "type": "conversation_runtime_snapshot",
            "conversation_id": conversationID,
            "locale": Locale.preferredLanguages.first ?? "en",
        ]), queryCancellation: queryCancellation)
        return try AppleJSONCodec.decoder.decode(AppleConversationRuntimeSnapshot.self, from: data)
    }

    func patchConversationControlState(conversationID: String, patch: AppleConversationControlPatch) throws -> AppleConversationRuntimeSnapshot {
        struct PatchCommand: Encodable {
            let type = "conversation_control_patch"
            let conversation_id: String
            let patch: AppleConversationControlPatch
            let locale: String
        }
        let data = try execute(commandData: try AppleJSONCodec.encoder.encode(PatchCommand(
            conversation_id: conversationID,
            patch: patch,
            locale: Locale.preferredLanguages.first ?? "en"
        )))
        return try AppleJSONCodec.decoder.decode(AppleConversationRuntimeSnapshot.self, from: data)
    }

    func executionBackendsList(withUsage: Bool = true, queryCancellation: MacApplicationQueryCancellation? = nil) throws -> [MacRemoteExecutionBackend] {
        let data = try execute(commandData: try JSONSerialization.data(withJSONObject: ["type": "execution_backends_list", "with_usage": withUsage]),
                               queryCancellation: queryCancellation)
        return try AppleJSONCodec.decoder.decode(ExecutionBackendsResponse.self, from: data).backends
    }

    func executionBackendsUsage(backendID: String? = nil, refresh: Bool = false, queryCancellation: MacApplicationQueryCancellation? = nil) throws -> [MacRemoteExecutionBackend] {
        var payload: [String: Any] = ["type": "execution_backends_usage", "refresh": refresh]
        if let trimmed = backendID?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty { payload["backend_id"] = trimmed }
        let data = try execute(commandData: try JSONSerialization.data(withJSONObject: payload), queryCancellation: queryCancellation)
        return try AppleJSONCodec.decoder.decode(ExecutionBackendsResponse.self, from: data).backends
    }

    func searchGitHubSkills(query: String, limit: Int = 10, queryCancellation: MacApplicationQueryCancellation? = nil) throws -> [MacGitHubSkillSearchResult] {
        struct SearchPayload: Encodable { let type = "github_search"; let query: String; let limit: Int }
        struct Envelope: Encodable { let type = "skill"; let command: SearchPayload }
        let data = try execute(commandData: try AppleJSONCodec.encoder.encode(Envelope(command: SearchPayload(query: query, limit: limit))),
                               queryCancellation: queryCancellation)
        return try AppleJSONCodec.decoder.decode(MacGitHubSkillSearchResponse.self, from: data).results
    }

    func installGitHubSkill(source: String, skillPath: String? = nil, ref: String? = nil, name: String? = nil) throws -> MacGitHubSkillInstallResult {
        struct InstallPayload: Encodable {
            let type = "github_install"; let source: String; let skillPath: String?; let ref: String?; let name: String?
            private enum CodingKeys: String, CodingKey { case type, source, ref, name; case skillPath = "skill_path" }
        }
        struct Envelope: Encodable { let type = "skill"; let command: InstallPayload }
        func clean(_ value: String?) -> String? {
            let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed?.isEmpty == true ? nil : trimmed
        }
        let commandData = try AppleJSONCodec.encoder.encode(Envelope(command: InstallPayload(
            source: source.trimmingCharacters(in: .whitespacesAndNewlines), skillPath: clean(skillPath), ref: clean(ref), name: clean(name)
        )))
        return try AppleJSONCodec.decoder.decode(MacGitHubSkillInstallResponse.self, from: execute(commandData: commandData)).installed
    }

    func send(_ request: [String: Any], queryCancellation: MacApplicationQueryCancellation? = nil, deadline requestedDeadline: UInt64? = nil) throws -> [String: Any] {
        #if DEBUG
        let diagnoseMainThread = Thread.isMainThread && ProcessInfo.processInfo.environment["NOLA_DIAGNOSE_MAIN_SERVICE"] == "1"
        let diagnosticStart = SuspendingClock.now
        defer {
            if diagnoseMainThread {
                let elapsed = diagnosticStart.duration(to: .now)
                if elapsed > .milliseconds(5) {
                    print("main_service_timing elapsed=\(elapsed) stack=\(Thread.callStackSymbols.prefix(22).joined(separator: " | "))")
                }
            }
        }
        #endif
        let deadline: UInt64? = requestedDeadline ?? (DispatchTime.now().uptimeNanoseconds + 30_000_000_000)
        try queryCancellation?.checkCancellation()
        let payload = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        guard payload.count < Self.maximumCommandBytes else { throw MacApplicationServiceError.connectionFailed("request exceeds the command limit") }
        guard payload.count < Self.maximumFrameBytes else { throw MacApplicationServiceError.connectionFailed("request exceeds the frame limit") }
        var framed = payload; framed.append(0x0A)
        let descriptor = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else { throw MacApplicationServiceError.connectionFailed(Self.posixMessage()) }
        defer { queryCancellation?.unregister(descriptor); Darwin.close(descriptor) }
        var noSignal: Int32 = 1
        _ = withUnsafePointer(to: &noSignal) { Darwin.setsockopt(descriptor, SOL_SOCKET, SO_NOSIGPIPE, $0, socklen_t(MemoryLayout<Int32>.size)) }
        if deadline != nil {
            let flags = Darwin.fcntl(descriptor, F_GETFL)
            guard flags >= 0, Darwin.fcntl(descriptor, F_SETFL, flags | O_NONBLOCK) == 0 else { throw MacApplicationServiceError.connectionFailed(Self.posixMessage()) }
        }
        try queryCancellation?.register(descriptor)
        try Self.connect(descriptor, path: socketURL.path, deadline: deadline)
        try queryCancellation?.checkCancellation()
        try framed.withUnsafeBytes { rawBuffer in
            guard let base = rawBuffer.baseAddress else { return }
            var sent = 0
            while sent < rawBuffer.count {
                try queryCancellation?.checkCancellation()
                try Self.waitForSocket(descriptor, events: Int16(POLLOUT), deadline: deadline)
                let count = Darwin.write(descriptor, base.advanced(by: sent), rawBuffer.count - sent)
                try queryCancellation?.checkCancellation()
                if count < 0, errno == EINTR || (deadline != nil && (errno == EAGAIN || errno == EWOULDBLOCK)) { continue }
                guard count > 0 else { throw MacApplicationServiceError.connectionFailed(Self.posixMessage()) }
                sent += count
            }
        }
        var response = Data()
        var buffer = Self.readBufferPool.checkout()
        defer { Self.readBufferPool.checkin(buffer) }
        var reachedFrameEnd = false
        while response.count <= Self.maximumFrameBytes {
            try queryCancellation?.checkCancellation()
            try Self.waitForSocket(descriptor, events: Int16(POLLIN), deadline: deadline)
            let count = buffer.withUnsafeMutableBytes { Darwin.read(descriptor, $0.baseAddress, $0.count) }
            try queryCancellation?.checkCancellation()
            if count == 0 { break }
            guard count > 0 else {
                if errno == EINTR || (deadline != nil && (errno == EAGAIN || errno == EWOULDBLOCK)) { continue }
                throw MacApplicationServiceError.connectionFailed(Self.posixMessage())
            }
            let chunk = buffer[0..<count]
            if let newline = chunk.firstIndex(of: 0x0A) { response.append(contentsOf: chunk[..<newline]); reachedFrameEnd = true; break }
            response.append(contentsOf: chunk)
        }
        guard reachedFrameEnd, !response.isEmpty, response.count <= Self.maximumFrameBytes,
              let object = try JSONSerialization.jsonObject(with: response) as? [String: Any] else {
            throw MacApplicationServiceError.invalidResponse
        }
        return object
    }

    private static func waitForSocket(_ descriptor: Int32, events: Int16, deadline: UInt64?) throws {
        guard let deadline else { return }
        while true {
            let now = DispatchTime.now().uptimeNanoseconds
            guard now < deadline else { throw MacApplicationServiceError.connectionFailed("service request timed out") }
            let remainingMS = min((deadline - now + 999_999) / 1_000_000, UInt64(Int32.max))
            var descriptorState = pollfd(fd: descriptor, events: events, revents: 0)
            let result = Darwin.poll(&descriptorState, 1, Int32(remainingMS))
            if result > 0 { return }
            if result == 0 || errno == EINTR { continue }
            throw MacApplicationServiceError.connectionFailed(posixMessage())
        }
    }

    private static func connect(_ descriptor: Int32, path: String, deadline: UInt64? = nil) throws {
        let pathBytes = Array(path.utf8)
        var address = sockaddr_un()
        guard pathBytes.count < MemoryLayout.size(ofValue: address.sun_path) else {
            throw MacApplicationServiceError.connectionFailed("service socket path is too long")
        }
        address.sun_family = sa_family_t(AF_UNIX)
        withUnsafeMutableBytes(of: &address.sun_path) {
            $0.initializeMemory(as: UInt8.self, repeating: 0)
            $0.copyBytes(from: pathBytes)
        }
        let length = socklen_t(MemoryLayout<sa_family_t>.size + pathBytes.count + 1)
        let result = withUnsafePointer(to: &address) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(descriptor, $0, length) }
        }
        if result != 0, deadline != nil, errno == EINPROGRESS || errno == EAGAIN || errno == EWOULDBLOCK {
            try waitForSocket(descriptor, events: Int16(POLLOUT), deadline: deadline)
            var socketError: Int32 = 0
            var size = socklen_t(MemoryLayout<Int32>.size)
            guard Darwin.getsockopt(descriptor, SOL_SOCKET, SO_ERROR, &socketError, &size) == 0 else {
                throw MacApplicationServiceError.connectionFailed(posixMessage())
            }
            guard socketError == 0 else { throw MacApplicationServiceError.connectionFailed(String(cString: strerror(socketError))) }
            return
        }
        guard result == 0 else { throw MacApplicationServiceError.connectionFailed(posixMessage()) }
    }

    static func serviceSocketURL(for databaseURL: URL) -> URL {
        readDiscoveredSocketURL(for: databaseURL) ?? serviceSocketURL(hash: databaseIdentityHash(for: databaseURL))
    }

    private static func readDiscoveredSocketURL(for databaseURL: URL) -> URL? {
        let fd = Darwin.open("\(databaseURL.path).service.json", O_RDONLY | O_NOFOLLOW)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }
        var st = stat()
        guard Darwin.fstat(fd, &st) == 0, (st.st_mode & S_IFMT) == S_IFREG, st.st_uid == Darwin.geteuid(),
              (st.st_mode & 0o077) == 0, st.st_size > 0, st.st_size <= 16_384 else { return nil }
        var bytes = [UInt8](repeating: 0, count: Int(st.st_size))
        let readCount = bytes.withUnsafeMutableBytes { Darwin.read(fd, $0.baseAddress, $0.count) }
        guard readCount > 0,
              let obj = try? JSONSerialization.jsonObject(with: Data(bytes[0..<readCount])) as? [String: Any],
              obj["protocol_version"] as? Int == protocolVersion,
              (obj["euid"] as? NSNumber)?.uint32Value == Darwin.geteuid(),
              let pid = (obj["pid"] as? NSNumber)?.int32Value, pid > 0, Darwin.kill(pid, 0) == 0,
              let socketPath = obj["socket_path"] as? String, !socketPath.isEmpty else { return nil }
        var sockStat = stat()
        guard Darwin.lstat(socketPath, &sockStat) == 0, (sockStat.st_mode & S_IFMT) == S_IFSOCK,
              sockStat.st_uid == Darwin.geteuid() else { return nil }
        return URL(fileURLWithPath: socketPath, isDirectory: false)
    }

    private static func serviceSocketURL(hash: UInt64) -> URL {
        URL(fileURLWithPath: "/tmp", isDirectory: true)
            .appendingPathComponent("nola-application-v\(protocolVersion)-\(String(format: "%016llx", hash)).sock", isDirectory: false)
    }

    static func serviceClientID(for databaseURL: URL) -> String { serviceClientID(hash: databaseIdentityHash(for: databaseURL)) }
    private static func serviceClientID(hash: UInt64) -> String { String(format: "nola-local-%016llx", hash) }

    private static func databaseIdentityHash(for databaseURL: URL) -> UInt64 {
        var hash: UInt64 = 14_695_981_039_346_656_037
        for byte in databaseIdentityPath(for: databaseURL).utf8 { hash ^= UInt64(byte); hash &*= 1_099_511_628_211 }
        return hash
    }

    private static func databaseIdentityPath(for databaseURL: URL) -> String {
        var ancestor = databaseURL.standardizedFileURL
        var tail: [String] = []
        while true {
            if let resolved = realpath(ancestor.path, nil) {
                defer { free(resolved) }
                let prefix = String(cString: resolved)
                return ([prefix == "/" ? "" : prefix] + tail.reversed()).joined(separator: "/")
            }
            guard ancestor.path != "/" else { return databaseURL.standardizedFileURL.path }
            tail.append(ancestor.lastPathComponent)
            ancestor.deleteLastPathComponent()
        }
    }

    private static let readBufferPool = MacReadBufferPool(bufferSize: 64 * 1_024, maxCached: 8)
    private static func posixMessage() -> String { String(cString: strerror(errno)) }
}

nonisolated private final class MacReadBufferPool: @unchecked Sendable {
    private let lock = NSLock()
    private var available: [[UInt8]] = []
    private let bufferSize: Int
    private let maxCached: Int

    init(bufferSize: Int, maxCached: Int) { self.bufferSize = bufferSize; self.maxCached = maxCached }

    func checkout() -> [UInt8] {
        lock.lock(); let reused = available.popLast(); lock.unlock()
        return reused ?? [UInt8](repeating: 0, count: bufferSize)
    }

    func checkin(_ buffer: [UInt8]) {
        guard buffer.count == bufferSize else { return }
        lock.lock(); if available.count < maxCached { available.append(buffer) }; lock.unlock()
    }
}

nonisolated private final class MacApplicationServiceStderr: @unchecked Sendable {
    let pipe = Pipe()
    private let lock = NSLock()
    private var tail = Data()
    private let limit = 16 * 1_024

    init() {
        pipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty else { handle.readabilityHandler = nil; return }
            self?.append(data)
        }
    }

    deinit { pipe.fileHandleForReading.readabilityHandler = nil }

    private func append(_ data: Data) {
        lock.lock(); defer { lock.unlock() }
        if data.count >= limit { tail = Data(data.suffix(limit)) }
        else {
            let overflow = tail.count + data.count - limit
            if overflow > 0 { tail.removeFirst(overflow) }
            tail.append(data)
        }
    }

    func diagnostic() -> String {
        lock.lock(); let data = tail; lock.unlock()
        return String(decoding: data, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

nonisolated final class MacApplicationServiceSupervisor: @unchecked Sendable {
    static let shared = MacApplicationServiceSupervisor()

    static func serviceArguments(
        databaseURL: URL, socketURL: URL, parentPID: Int32 = ProcessInfo.processInfo.processIdentifier,
        archiveIncompatibleStoreAt archiveURL: URL? = nil, projectURL: URL? = nil
    ) -> [String] {
        var arguments = ["server", "--database", databaseURL.path, "--socket", socketURL.path, "--parent-pid", String(parentPID)]
        if let projectURL {
            let standardized = projectURL.standardizedFileURL.path
            if !standardized.isEmpty, standardized != "/" { arguments.append(contentsOf: ["--project", standardized]) }
        }
        if let archiveURL { arguments.append(contentsOf: ["--archive-incompatible-store", archiveURL.path]) }
        return arguments
    }

    private static func resolvedServiceWorkingDirectoryURL(databaseURL: URL) -> URL {
        for candidate in [MacAppEnvironment.shared.scratchWorkspaceURL, databaseURL.deletingLastPathComponent(), FileManager.default.temporaryDirectory] {
            let standardized = candidate.standardizedFileURL.path
            if !standardized.isEmpty, standardized != "/" { return candidate.standardizedFileURL }
        }
        return FileManager.default.temporaryDirectory
    }

    private let lock = NSLock()
    private var ownedProcesses: [String: Process] = [:]
    private var stderrBuffers: [String: MacApplicationServiceStderr] = [:]
    private var clientReferences: [String: Int] = [:]
    private final class WeakLifecycleGate { weak var value: NSRecursiveLock?; init(_ value: NSRecursiveLock) { self.value = value } }
    private var lifecycleGates: [String: WeakLifecycleGate] = [:]
    private var activeStopOperations = 0
    private var terminating = false

    var isStoppingServices: Bool { lock.lock(); defer { lock.unlock() }; return terminating || activeStopOperations > 0 }

    private func lifecycleGate(for socketURL: URL) -> NSRecursiveLock {
        lock.lock(); defer { lock.unlock() }
        if let existing = lifecycleGates[socketURL.path]?.value { return existing }
        lifecycleGates = lifecycleGates.filter { $0.value.value != nil }
        let gate = NSRecursiveLock()
        lifecycleGates[socketURL.path] = WeakLifecycleGate(gate)
        return gate
    }

    private init() {}

    func ensureRunning(databaseURL: URL, socketURL: URL, verifyExisting: Bool = false) throws {
        _ = try ensureRunning(databaseURL: databaseURL, socketURL: socketURL, verifyExisting: verifyExisting, archiveIncompatibleStoreAt: nil)
    }

    func archiveIncompatibleStoreAndStart(databaseURL: URL, socketURL: URL) throws -> URL? {
        let archiveURL = databaseURL.deletingLastPathComponent().appendingPathComponent("Recovered Stores", isDirectory: true)
            .appendingPathComponent("incompatible-\(Int(Date().timeIntervalSince1970))-\(UUID().uuidString.lowercased())", isDirectory: true)
        let archived = try ensureRunning(databaseURL: databaseURL, socketURL: socketURL, verifyExisting: true, archiveIncompatibleStoreAt: archiveURL)
        return archived && FileManager.default.fileExists(atPath: archiveURL.path) ? archiveURL : nil
    }

    private func ensureRunning(databaseURL: URL, socketURL: URL, verifyExisting: Bool, archiveIncompatibleStoreAt archiveURL: URL?) throws -> Bool {
        if !verifyExisting && archiveURL == nil {
            lock.lock()
            let stopping = terminating || activeStopOperations > 0
            let running = ownedProcesses[socketURL.path]?.isRunning == true
            lock.unlock()
            if stopping { throw CancellationError() }
            if running { return false }
        }
        let gate = lifecycleGate(for: socketURL)
        gate.lock(); defer { gate.unlock() }
        lock.lock()
        guard !terminating, activeStopOperations == 0 else { lock.unlock(); throw CancellationError() }
        let existing = ownedProcesses[socketURL.path]
        lock.unlock()
        if !verifyExisting, let existing, existing.isRunning { return false }
        let client = MacApplicationServiceClient.unstarted(databaseURL: databaseURL, socketURL: socketURL)
        if (try? client.healthCheck()) != nil { return false }
        if let existing, existing.isRunning { try waitUntilHealthy(client: client, process: existing); return false }
        let startupLock = try Self.acquireStartupLock(for: socketURL)
        defer { close(startupLock) }
        if (try? client.healthCheck()) != nil { return false }
        guard let executableURL = Self.executableURL() else { throw MacApplicationServiceError.executableUnavailable }
        try FileManager.default.createDirectory(at: databaseURL.deletingLastPathComponent(), withIntermediateDirectories: true)
        let workingDirectoryURL = Self.resolvedServiceWorkingDirectoryURL(databaseURL: databaseURL)
        try? FileManager.default.createDirectory(at: workingDirectoryURL, withIntermediateDirectories: true)
        let process = Process()
        process.executableURL = executableURL
        process.currentDirectoryURL = workingDirectoryURL
        process.arguments = Self.serviceArguments(databaseURL: databaseURL, socketURL: socketURL, archiveIncompatibleStoreAt: archiveURL, projectURL: workingDirectoryURL)
        process.environment = MacAppEnvironment.shared.launchAgentEnvironment(projectURL: workingDirectoryURL)
        if MacProcessRuntimePolicy.allowsStartupIntegrations { process.environment?["NOLA_MAC_SCHEDULER_OWNER"] = "application" }
        #if DEBUG
        if ProcessInfo.processInfo.environment["NOLA_SERVICE_QUERY_TIMING"] == "1" { process.environment?["NOLA_SERVICE_QUERY_TIMING"] = "1" }
        #endif
        let stderr = MacApplicationServiceStderr()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = stderr.pipe
        do { try process.run() } catch { throw MacApplicationServiceError.launchFailed(error.localizedDescription) }
        MacOwnedChildProcessRegistry.shared.register(process)
        lock.lock(); ownedProcesses[socketURL.path] = process; stderrBuffers[socketURL.path] = stderr; lock.unlock()
        do {
            try waitUntilHealthy(client: client, process: process)
        } catch {
            lock.lock(); ownedProcesses.removeValue(forKey: socketURL.path); stderrBuffers.removeValue(forKey: socketURL.path); lock.unlock()
            Self.stop(process)
            let detail = stderr.diagnostic()
            if !detail.isEmpty {
                if let classified = Self.classifiedStartupFailure(from: detail) { throw classified }
                throw MacApplicationServiceError.launchFailed(detail)
            }
            throw error
        }
        return archiveURL != nil
    }

    static func acquireStartupLock(for socketURL: URL) throws -> Int32 {
        let path = socketURL.deletingPathExtension().appendingPathExtension("startup.lock").path
        let descriptor = open(path, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, mode_t(0o600))
        guard descriptor >= 0 else { throw MacApplicationServiceError.launchFailed(String(cString: strerror(errno))) }
        var acquired = false
        defer { if !acquired { close(descriptor) } }
        var metadata = stat()
        guard fstat(descriptor, &metadata) == 0, metadata.st_mode & S_IFMT == S_IFREG,
              metadata.st_uid == geteuid(), metadata.st_mode & 0o077 == 0 else {
            throw MacApplicationServiceError.launchFailed("Application Service startup lock is not a private regular file.")
        }
        let deadline = ContinuousClock.now + .seconds(5)
        var pollDelay: TimeInterval = 0.005
        while ContinuousClock.now < deadline {
            if flock(descriptor, LOCK_EX | LOCK_NB) == 0 { acquired = true; return descriptor }
            let code = errno
            if code == EINTR { continue }
            guard code == EWOULDBLOCK else { throw MacApplicationServiceError.launchFailed(String(cString: strerror(code))) }
            Thread.sleep(forTimeInterval: pollDelay)
            pollDelay = min(pollDelay * 2, 0.05)
        }
        throw MacApplicationServiceError.launchFailed("Application Service startup coordination timed out.")
    }

    static func classifiedStartupFailure(from diagnostic: String) -> MacApplicationServiceError? {
        for line in diagnostic.split(whereSeparator: { $0.isNewline }).reversed() {
            guard let data = String(line).data(using: .utf8),
                  let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  object["type"] as? String == "nola.service.startup_failure",
                  (object["protocol_version"] as? NSNumber)?.intValue == 1,
                  let code = object["code"] as? String, let detail = object["detail"] as? String else { continue }
            switch code {
            case "incompatible_canonical_store": return .incompatibleStore(detail)
            case "service_startup_failed", "invalid_service_arguments": return .launchFailed(detail)
            default: return nil
            }
        }
        return nil
    }

    func retainClient(socketURL: URL) {
        let gate = lifecycleGate(for: socketURL)
        gate.lock(); defer { gate.unlock() }
        lock.lock(); clientReferences[socketURL.path, default: 0] += 1; lock.unlock()
    }

    func releaseClient(socketURL: URL) {
        let gate = lifecycleGate(for: socketURL)
        gate.lock(); defer { gate.unlock() }
        let process: Process?
        let stderr: MacApplicationServiceStderr?
        lock.lock()
        let key = socketURL.path
        guard let referenceCount = clientReferences[key] else { lock.unlock(); return }
        if referenceCount - 1 == 0 {
            clientReferences.removeValue(forKey: key)
            process = ownedProcesses.removeValue(forKey: key)
            stderr = stderrBuffers.removeValue(forKey: key)
        } else {
            clientReferences[key] = referenceCount - 1; process = nil; stderr = nil
        }
        lock.unlock()
        if let process { withExtendedLifetime(stderr) { Self.stop(process) } }
    }

    func ownsProcessForTesting(socketURL: URL) -> Bool {
        lock.lock(); defer { lock.unlock() }; return ownedProcesses[socketURL.path]?.isRunning == true
    }

    func ownedProcessIdentifier(socketURL: URL) -> Int32? {
        lock.lock(); defer { lock.unlock() }
        guard let process = ownedProcesses[socketURL.path], process.isRunning else { return nil }
        return process.processIdentifier
    }

    #if DEBUG
    func queryTimingsForTesting(databaseURL: URL) -> String {
        let socket = MacApplicationServiceClient.serviceSocketURL(for: databaseURL)
        lock.lock(); let buffer = stderrBuffers[socket.path]; lock.unlock()
        return (buffer?.diagnostic() ?? "").split(separator: "\n").filter { $0.hasPrefix("nola_query_timing command=") }.joined(separator: "\n")
    }
    #endif

    func stopOwnedProcesses(permanently: Bool = false) {
        lock.lock()
        if permanently { terminating = true }
        activeStopOperations += 1
        let keys = Set(ownedProcesses.keys).union(lifecycleGates.keys).sorted()
        let gates = keys.map { key -> NSRecursiveLock in
            if let gate = lifecycleGates[key]?.value { return gate }
            let gate = NSRecursiveLock()
            lifecycleGates[key] = WeakLifecycleGate(gate)
            return gate
        }
        lock.unlock()
        for gate in gates { gate.lock() }
        defer {
            lock.lock(); activeStopOperations -= 1; lock.unlock()
            for gate in gates.reversed() { gate.unlock() }
        }
        lock.lock()
        let processes = Array(ownedProcesses.values)
        let buffers = Array(stderrBuffers.values)
        ownedProcesses.removeAll(); stderrBuffers.removeAll()
        lock.unlock()
        withExtendedLifetime(buffers) { for process in processes { Self.stop(process) } }
    }

    private static func stop(_ process: Process) { MacOwnedChildProcessRegistry.shared.stop(process, gracePeriod: 2) }

    private func waitUntilHealthy(client: MacApplicationServiceClient, process: Process) throws {
        let deadline = Date().addingTimeInterval(5)
        var pollDelay: TimeInterval = 0.01
        repeat {
            if (try? client.healthCheck()) != nil { return }
            if !process.isRunning { throw MacApplicationServiceError.launchFailed("service exited with status \(process.terminationStatus)") }
            let remaining = deadline.timeIntervalSinceNow
            guard remaining > 0 else { break }
            Thread.sleep(forTimeInterval: min(pollDelay, remaining))
            pollDelay = min(pollDelay * 2, 0.1)
        } while Date() < deadline
        throw MacApplicationServiceError.launchFailed("startup timed out")
    }

    private static func executableURL() -> URL? {
        if let configured = ProcessInfo.processInfo.environment["NOLA_APPLICATION_SERVICE_EXECUTABLE"],
           FileManager.default.isExecutableFile(atPath: configured) { return URL(fileURLWithPath: configured) }
        if let bundled = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime") { return bundled }
        let adjacent = Bundle.main.bundleURL.appendingPathComponent("Contents/MacOS/nola-runtime", isDirectory: false)
        return FileManager.default.isExecutableFile(atPath: adjacent.path) ? adjacent : nil
    }
}

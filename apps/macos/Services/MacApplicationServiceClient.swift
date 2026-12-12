// SPDX-License-Identifier: Apache-2.0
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
        case repo
        case description
        case stars
        case url
        case defaultBranch = "default_branch"
        case updatedAt = "updated_at"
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
        case name
        case loadName = "load_name"
        case description
        case repo
        case branch
        case skillPath = "skill_path"
        case path
    }
}

nonisolated struct MacGitHubSkillInstallResponse: Decodable, Sendable {
    let ok: Bool?
    let installed: MacGitHubSkillInstallResult
}

nonisolated enum MacApplicationServiceError: LocalizedError, Sendable {
    case executableUnavailable
    case launchFailed(String)
    case incompatibleStore(String)
    case connectionFailed(String)
    case invalidResponse
    case outcomePending(requestID: String)
    case rejected(String)
    case revisionConflict(scope: String, expected: UInt64, actual: UInt64)

    var errorDescription: String? {
        switch self {
        case .executableUnavailable:
            return String(localized: "The Nola Application Service is unavailable.")
        case .launchFailed(let detail):
            return String(
                format: String(localized: "The Nola Application Service could not start: %@"),
                detail
            )
        case .incompatibleStore(let detail):
            return detail
        case .connectionFailed(let detail):
            return String(
                format: String(localized: "The Nola Application Service connection failed: %@"),
                detail
            )
        case .invalidResponse:
            return String(localized: "The Nola Application Service returned an invalid response.")
        case .outcomePending(let requestID):
            return String(format: String(localized: "Request %@ was accepted, but its result is not confirmed. Refresh before submitting it again."), requestID)
        case .rejected(let message):
            return message
        case .revisionConflict(let scope, let expected, let actual):
            return String(
                format: String(localized: "The operation conflicted with a newer revision of %@ (%llu expected, %llu current)."),
                scope,
                expected,
                actual
            )
        }
    }
}

/// Process ownership is an application lifecycle concern, not an actor task.
/// AppKit does not wait for asynchronous termination observers while quitting,
/// so every long-lived child is registered here and stopped synchronously from
/// `applicationWillTerminate`.
nonisolated final class MacOwnedChildProcessRegistry: @unchecked Sendable {
    static let shared = MacOwnedChildProcessRegistry()

    private let lock = NSLock()
    private var processes: [Int32: Process] = [:]
    private var shuttingDown = false

    init() {}

    func register(_ process: Process) {
        let processID = process.processIdentifier
        guard processID > 0 else { return }
        lock.lock()
        let stopImmediately = shuttingDown
        if !stopImmediately { processes[processID] = process }
        lock.unlock()
        if stopImmediately { Self.stopProcess(process, gracePeriod: 0); process.waitUntilExit() }

    }

    func unregister(_ process: Process) {
        lock.lock()
        if processes[process.processIdentifier] === process { processes.removeValue(forKey: process.processIdentifier) }
        lock.unlock()
    }

    func stop(_ process: Process, gracePeriod: TimeInterval = 1) {
        Self.stopProcess(process, gracePeriod: gracePeriod)
        observeExit(process)
    }

    private func observeExit(_ process: Process) {
        guard process.isRunning else {
            unregister(process)
            return
        }
        // Foundation owns waitpid. Keep ownership until it observes termination,
        // without blocking the caller or a worker in waitUntilExit/run-loop work.
        DispatchQueue.global(qos: .utility).asyncAfter(deadline: .now() + 0.1) { [self, process] in
            observeExit(process)
        }
    }

    func stopAll(gracePeriod: TimeInterval = 1) {
        lock.lock()
        shuttingDown = true
        let owned = Array(processes.values)
        lock.unlock()
        // Send SIGTERM to all owned child processes in parallel, then wait once
        // against a single shared deadline instead of blocking serially per child.
        for process in owned where process.isRunning {
            process.terminate()
        }
        let deadline = Date().addingTimeInterval(max(0, gracePeriod))
        while Date() < deadline, owned.contains(where: \.isRunning) {
            Thread.sleep(forTimeInterval: 0.02)
        }
        for process in owned {
            if process.isRunning {
                let pid = process.processIdentifier
                if pid > 0 {
                    let pgid = Darwin.getpgid(pid)
                    if pgid > 0, pgid != Darwin.getpgrp() {
                        _ = Darwin.kill(-pgid, SIGKILL)
                    }
                    _ = Darwin.kill(pid, SIGKILL)
                }
            }
            process.waitUntilExit()
            unregister(process)
        }
    }

    private static func stopProcess(_ process: Process, gracePeriod: TimeInterval) {
        guard process.isRunning else { return }
        process.terminate()
        let deadline = Date().addingTimeInterval(max(0, gracePeriod))
        while process.isRunning, Date() < deadline {
            Thread.sleep(forTimeInterval: 0.02)
        }
        if process.isRunning {
            let pid = process.processIdentifier
            if pid > 0 {
                let pgid = Darwin.getpgid(pid)
                if pgid > 0, pgid != Darwin.getpgrp() {
                    _ = Darwin.kill(-pgid, SIGKILL)
                }
                _ = Darwin.kill(pid, SIGKILL)
            }
        }
    }
}

/// Owns only cancellation, never socket lifetime. Shutdown and unregister
/// share a lock so cancellation cannot affect an already recycled descriptor.
nonisolated final class MacApplicationQueryCancellation: @unchecked Sendable {
    private let lock = NSLock()
    private var cancelled = false
    private var descriptor: Int32?

    func cancel() {
        lock.lock()
        defer { lock.unlock() }
        cancelled = true
        if let descriptor { _ = Darwin.shutdown(descriptor, SHUT_RDWR) }
    }

    fileprivate func register(_ descriptor: Int32) throws {
        lock.lock()
        defer { lock.unlock() }
        if cancelled { throw CancellationError() }
        self.descriptor = descriptor
    }

    fileprivate func unregister(_ descriptor: Int32) {
        lock.lock()
        defer { lock.unlock() }
        if self.descriptor == descriptor { self.descriptor = nil }
    }

    fileprivate func checkCancellation() throws {
        lock.lock()
        let cancelled = cancelled
        lock.unlock()
        if cancelled { throw CancellationError() }
    }
}

nonisolated final class MacApplicationServiceClient: @unchecked Sendable {
    static let protocolVersion = 1
    static let applicationABIVersion: UInt32 = 1
    #if !canImport(NolaCore)
    #error("NolaMac requires NolaCore.framework for its Application Service protocol identity")
    #endif
    /// Client contracts do not adapt to whichever framework happens to link.
    /// Keep this pure check testable without opening a store or starting a writer.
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
    // Commands and responses share the same newline-delimited transport
    // envelope. Keep this aligned with nola-application's frame contract so
    // bounded transcript-import batches are not rejected by the client before
    // Core can validate them.
    private static let maximumCommandBytes = maximumFrameBytes

    let databaseURL: URL
    let socketURL: URL
    let clientID: String
    private var ownsSupervisorReference: Bool = false
    private let expertHostJournal: ApplePendingCommandJournal

    init(databaseURL: URL) throws {
        try Self.requireLinkedContract()
        self.databaseURL = databaseURL
        expertHostJournal = Self.makeExpertHostJournal(databaseURL)
        let hash = Self.databaseIdentityHash(for: databaseURL)
        socketURL = Self.serviceSocketURL(for: databaseURL)
        clientID = Self.serviceClientID(hash: hash)
        try FileManager.default.createDirectory(
            at: databaseURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        try MacApplicationServiceSupervisor.shared.ensureRunning(
            databaseURL: databaseURL,
            socketURL: socketURL
        )
        MacApplicationServiceSupervisor.shared.retainClient(socketURL: socketURL)
        ownsSupervisorReference = true
    }

    deinit {
        if ownsSupervisorReference {
            MacApplicationServiceSupervisor.shared.releaseClient(socketURL: socketURL)
        }
    }

    private init(databaseURL: URL, socketURL: URL, clientID: String? = nil, retainsSupervisor: Bool = false) {
        self.databaseURL = databaseURL
        expertHostJournal = Self.makeExpertHostJournal(databaseURL)
        self.socketURL = socketURL
        self.clientID = clientID ?? Self.serviceClientID(for: databaseURL)
        ownsSupervisorReference = retainsSupervisor
        if retainsSupervisor {
            MacApplicationServiceSupervisor.shared.retainClient(socketURL: socketURL)
        }
    }

    /// Creating the application dependency graph must not perform fallible IO.
    /// Startup and individual commands surface connection errors to their caller.
    static func deferred(databaseURL: URL) -> MacApplicationServiceClient {
        let hash = databaseIdentityHash(for: databaseURL)
        return MacApplicationServiceClient(
            databaseURL: databaseURL,
            socketURL: serviceSocketURL(for: databaseURL),
            clientID: serviceClientID(hash: hash),
            retainsSupervisor: true
        )
    }

    func prepare() throws {
        try Self.requireLinkedContract()
        try MacApplicationServiceSupervisor.shared.ensureRunning(
            databaseURL: databaseURL,
            socketURL: socketURL,
            verifyExisting: true
        )
    }

    func archiveIncompatibleStoreAndPrepare() throws -> URL? {
        try Self.requireLinkedContract()
        return try MacApplicationServiceSupervisor.shared.archiveIncompatibleStoreAndStart(
            databaseURL: databaseURL,
            socketURL: socketURL
        )
    }

    fileprivate static func unstarted(
        databaseURL: URL,
        socketURL: URL
    ) -> MacApplicationServiceClient {
        MacApplicationServiceClient(databaseURL: databaseURL, socketURL: socketURL)
    }

    static func isProjectionQuery(commandType: String, arguments: [String: Any]) -> Bool {
        switch commandType {
        case "agent_room":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["child_history", "peer_exchanges", "child_conversations", "role_templates", "directory", "read", "list", "for_conversation", "submission", "submissions", "execution_intent", "list_rooms", "list_experts", "list_role_templates", "list_templates", "get_room"].contains(operation ?? "")
        case "runtime_task":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["get", "list", "list_all", "read_owned_cancellation"].contains(operation ?? "")
        case "auxiliary_invocation":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return operation == "inspect" || operation == "inspect_source"
        case "data_source":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["get", "list", "get_conversation_override", "resolve_for_conversation", "resolve_sources", "list_usage"].contains(operation ?? "")
        case "context":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["count_checkpoints", "prepare_compaction", "prepare_maintenance", "load_checkpoint"].contains(operation ?? "")
        case "conversation_plan":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return arguments["plan"] == nil && ["get", "history", "diff"].contains(operation ?? "")
        case "model":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["get_profile", "list_profiles", "get_runtime", "get_connection", "list_connections", "get_account", "list_accounts", "list_gateway_attempts"].contains(operation ?? "")
        case "skill":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["list", "list_editors", "get", "get_editor", "load_catalog", "github_search"].contains(operation ?? "")
        case "mcp":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["list", "get"].contains(operation ?? "")
        case "automation":
            let nested = arguments["command"] as? [String: Any]
            let operation = nested?["type"] as? String
            let readOnlyOps: Set<String> = ["list", "list_all", "get", "read", "load", "search", "query", "observe", "status"]
            if operation == "definition" || operation == "run" {
                let subOperation = (nested?["command"] as? [String: Any])?["type"] as? String
                return readOnlyOps.contains(subOperation ?? "")
            } else {
                return readOnlyOps.contains(operation ?? "")
            }
        case "memory":
            let operation = (arguments["command"] as? [String: Any])?["type"] as? String
            return ["list", "get", "get_many", "usage_stats", "recall", "search"].contains(operation ?? "")
        case "projection_cursor_wait", "projection_event_suffix", "projection_snapshot",
             "conversation_runtime_snapshot", "conversation_control_get", "security_policy_get", "execution_backends_list", "execution_backends_usage", "chatgpt_plan_status", "notifications_list", "notifications_preferences_get", "orchestration_list", "orchestration_diff", "get_conversation_system_sources", "get_conversation_access",
             "custom_tools_list", "toolsets_list", "toolset_export",
             "sessions_list", "events_after", "module_list", "memory_search", "get_product_setting", "get_sync_cursor", "pending_sync_changes", "load_checkpoint",
             "command_receipt", "health", "resolve_model_reasoning", "resolve_remote_model_profile",
             "query_automation_occurrences", "observe_automation_execution", "list_pending_automation_executions",
             "resolve_chat_model", "admit_host_output",
             "canonical_run_terminal", "active_run", "current_run", "inspect_run_recovery", "validate_run_recovery_authority", "validate_mobile_run_recovery_authority",
             "encode_host_worker_identity", "inspect_cancellation_process_owners", "validate_cancellation_process_observations",
             "inspect_run_process_owners", "validate_run_process_observations", "inspect_owned_task_recovery", "inspect_unknown_effect_recovery",
             "load_exact_run_invocation", "load_exact_run_trace_replay", "read_permission_configuration", "effective_permission_grants",
             "load_conversation", "list_conversations", "list_root_conversations", "load_conversation_settings", "load_conversation_metadata",
             "load_conversation_export_page", "read_conversation_export_range",
             "load_conversation_projection_v1", "load_conversation_projection_page_v1", "load_conversation_source_owner",
             "load_conversation_projection_window_v1", "load_conversation_projection_window_update_v1",
             "load_conversation_tail_snapshot_v1", "load_conversation_context_usage_v1",
             "load_conversation_permission_projection_v1", "load_conversation_task_projection_v1",
             "read_conversation_text_range", "search_conversation_text",
             "read_conversation_resource", "list_conversation_resources", "read_conversation_tool_sources", "read_conversation_tool_source_range", "read_conversation_part_derivation",
             "list_activity", "load_activity_detail", "load_today_facts", "load_prepared_in_place_resend", "load_prepared_edited_resend",
             "list_recoverable_runs", "list_open_user_input_waits", "list_owned_task_user_input_waits", "load_user_input_wait",
             "load_session_projection", "load_session_goal_projection", "load_goal_control_observation", "load_goal_execution_owner",
             "load_run_identity", "load_run_delivery_ownership", "load_run_cancellation_delivery_facts",
             "load_committed_host_requests", "load_runtime_effect_work_schedule", "load_host_execution_state",
             "read_expert_exchange_capability", "preview_ui_surface", "read_ui_authority", "read_ui_capability",
             "read_ui_surface", "read_ui_surface_revision", "read_ui_surface_changes", "list_ui_surfaces",
             "peek_agent_command", "load_task_guidance_receipt", "load_task_child_conversation_window",
             "load_mobile_task_child_configuration", "load_mobile_task_wake_plan",
             "inspect_mobile_permission_request", "inspect_mobile_mcp_request",
             "query_claimable_memory_jobs", "build_memory_worker_plan",
             "read_remote_submission_intent", "read_admitted_remote_run_identity", "read_remote_submission_request",
             "local_assistant_run_terminal_seal", "local_assistant_journal_head", "local_run_assistant_journal_heads",
             "local_run_context_usage", "read_assistant_journal", "read_assistant_journal_range", "read_assistant_journal_parts",
             "read_assistant_journal_part_changes", "read_assistant_journal_manifest", "read_assistant_journal_chunk",
             "read_assistant_journal_record_chunk", "next_assistant_journal_content", "read_historical_part",
             "local_run_message_admission_head", "read_run_message_admissions",
             "read_local_assistant_run_terminal_manifest", "run_message_admission_reception_state", "assistant_journal_reception_state",
             "trace_events_after", "trace_runs_for_conversation", "latest_trace_id",
             "step_compaction_summary", "evaluate_compaction_maintenance",
             "load_auxiliary_source_slot", "load_auxiliary_operation", "list_conversation_auxiliary_sources":
            return true
        default:
            return false
        }
    }

    func execute(
        commandData: Data,
        requestID: String = UUID().uuidString.lowercased(),
        queryCancellation: MacApplicationQueryCancellation? = nil,
        expectedRevision: UInt64? = nil,
        onCommittedRevision: ((UInt64?) -> Void)? = nil
    ) throws -> Data {
        try Self.requireLinkedContract()
        // Establish a live writer before sending this stable operation
        // identity. A transport failure is recovered by querying its durable
        // receipt; the write command itself is never replayed implicitly.
        try queryCancellation?.checkCancellation()
        try MacApplicationServiceSupervisor.shared.ensureRunning(
            databaseURL: databaseURL,
            socketURL: socketURL
        )
        guard var command = try JSONSerialization.jsonObject(
            with: commandData,
            options: [.fragmentsAllowed]
        ) as? [String: Any],
              let commandType = command.removeValue(forKey: "type") as? String,
              !commandType.isEmpty else {
            throw MacApplicationServiceError.invalidResponse
        }
        let isProjectionQuery = Self.isProjectionQuery(commandType: commandType, arguments: command)
        guard queryCancellation == nil || isProjectionQuery else {
            throw MacApplicationServiceError.invalidResponse
        }
        var request: [String: Any] = [
            "protocol_version": Self.protocolVersion,
            "request_id": requestID,
            "client_id": clientID,
            "command": [
                "type": commandType,
                "arguments": command,
            ],
        ]
        if let expectedRevision {
            request["expected_revision"] = expectedRevision
        }
        var response: [String: Any]
        var attemptedReceiptRecovery = false
        do {
            response = try send(request, queryCancellation: queryCancellation)
        } catch {
            try queryCancellation?.checkCancellation()
            // Queries have no durable receipt. Their caller can reload the
            // current projection; receipt recovery is reserved for mutations.
            if isProjectionQuery { throw error }
            let originalError = error
            try? MacApplicationServiceSupervisor.shared.ensureRunning(
                databaseURL: databaseURL,
                socketURL: socketURL,
                verifyExisting: true
            )
            let recovered: [String: Any]?
            do {
                attemptedReceiptRecovery = true
                recovered = try recoverReceipt(requestID: requestID)
            } catch {
                throw originalError
            }
            guard let recovered else { throw originalError }
            response = recovered
        }
        guard response["request_id"] as? String == requestID,
              response["client_id"] as? String == clientID,
              response["protocol_version"] as? Int == Self.protocolVersion else {
            throw MacApplicationServiceError.invalidResponse
        }
        if response["status"] as? String == "accepted" {
            guard !isProjectionQuery else { throw MacApplicationServiceError.invalidResponse }
            guard !attemptedReceiptRecovery else {
                throw MacApplicationServiceError.outcomePending(requestID: requestID)
            }
            guard let recovered = try recoverReceipt(requestID: requestID) else {
                throw MacApplicationServiceError.outcomePending(requestID: requestID)
            }
            response = recovered
            guard response["request_id"] as? String == requestID,
                  response["client_id"] as? String == clientID,
                  response["protocol_version"] as? Int == Self.protocolVersion else {
                throw MacApplicationServiceError.invalidResponse
            }
        }
        switch response["status"] as? String {
        case "committed":
            onCommittedRevision?((response["committed_revision"] as? NSNumber)?.uint64Value)
            let result = response["result"] ?? NSNull()
            return try JSONSerialization.data(withJSONObject: result, options: [.fragmentsAllowed])
        case "rejected":
            guard let error = AppleApplicationErrorReceipt.validated(response["error"]) else {
                if isProjectionQuery { throw MacApplicationServiceError.invalidResponse }
                throw MacApplicationServiceError.outcomePending(requestID: requestID)
            }
            throw MacApplicationServiceError.rejected(error.message)
        case "conflict":
            guard let conflict = response["conflict"] as? [String: Any],
                  let scope = conflict["scope_id"] as? String,
                  let expected = (conflict["expected_revision"] as? NSNumber)?.uint64Value,
                  let actual = (conflict["actual_revision"] as? NSNumber)?.uint64Value else {
                throw MacApplicationServiceError.invalidResponse
            }
            throw MacApplicationServiceError.revisionConflict(
                scope: scope,
                expected: expected,
                actual: actual
            )
        case "accepted":
            throw MacApplicationServiceError.outcomePending(requestID: requestID)
        default:
            throw MacApplicationServiceError.invalidResponse
        }
    }

    private static func makeExpertHostJournal(_ database: URL) -> ApplePendingCommandJournal {
        ApplePendingCommandJournal(databaseURL: database, namespace: .expertHost,
            validateOwners: AppleExpertHostIntentScope.validateJournalOwners)
    }

    /// Native Host-only typed channel. Transport IDs are distinct from business
    /// intent IDs; uncertain requests retain their exact original envelope.
    func expertHostOperation<Result: Decodable>(_ operation: AppleExpertHostOperation<MacCanonicalJSONValue>) throws -> Result {
        try Self.requireLinkedContract()
        try MacApplicationServiceSupervisor.shared.ensureRunning(databaseURL: databaseURL, socketURL: socketURL)
        guard let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(operation)) as? [String: Any] else {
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
            guard response["request_id"] as? String == requestID,
                  response["client_id"] as? String == clientID,
                  response["protocol_version"] as? Int == Self.protocolVersion else {
                throw MacApplicationServiceError.outcomePending(requestID: requestID)
            }
            guard response["status"] as? String == "committed" else {
                throw MacApplicationServiceError.invalidResponse
            }
            let data = try JSONSerialization.data(withJSONObject: response["result"] ?? NSNull(), options: [.fragmentsAllowed])
            if !operation.isReadOnly { try Self.validateExpertMutationResult(data, operation: operation) }
            return try JSONDecoder().decode(Result.self, from: data)
        }
        func request(_ id: String) -> [String: Any] {
            ["protocol_version": Self.protocolVersion, "request_id": id, "client_id": clientID,
             "command": ["type": "host_expert_template_operation", "arguments": ["operation": encoded]]]
        }
        if operation.isReadOnly {
            let id = UUID().uuidString.lowercased()
            let response = try send(request(id))
            if response["status"] as? String == "rejected" {
                guard response["request_id"] as? String == id, response["client_id"] as? String == clientID,
                      response["protocol_version"] as? Int == Self.protocolVersion,
                      AppleApplicationErrorReceipt.validated(response["error"]) != nil else {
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
            if try AppleExpertHostIntentScope.stableIdentity(original) == stable {
                existing = (key, saved)
            } else if AppleExpertHostIntentScope.intersects(original, encoded) {
                throw MacApplicationServiceError.outcomePending(requestID: key)
            }
        }
        let hadPending = existing != nil
        let envelope: [String: Any]
        let id: String
        if let existing { id = existing.0; envelope = existing.1 }
        else {
            id = UUID().uuidString.lowercased(); envelope = request(id)
            pending[id] = envelope
            try scope.save(pending)
        }
        let response: [String: Any]
        do {
            if hadPending, let receipt = try recoverReceipt(requestID: id) { response = receipt }
            else { response = try send(envelope) }
        } catch { throw MacApplicationServiceError.outcomePending(requestID: id) }
        guard response["request_id"] as? String == id,
              response["client_id"] as? String == clientID,
              response["protocol_version"] as? Int == Self.protocolVersion else {
            throw MacApplicationServiceError.outcomePending(requestID: id)
        }
        switch response["status"] as? String {
        case "committed":
            let value: Result
            do { value = try decode(response, requestID: id) }
            catch { throw MacApplicationServiceError.outcomePending(requestID: id) }
            pending[id] = nil; try scope.save(pending)
            return value
        case "rejected":
            let failure = response["error"] as? [String: Any]
            guard let checked = AppleApplicationErrorReceipt.validated(failure),
                  !Self.expertOutcomeNeedsReopen(checked.code) else {
                throw MacApplicationServiceError.outcomePending(requestID: id)
            }
            pending[id] = nil; try scope.save(pending)
            throw rejected(failure)
        default:
            throw MacApplicationServiceError.outcomePending(requestID: id)
        }
    }

    func resumePendingExpertAdmission<Result: Decodable>(_ input: AppleAdmitExpertConversationMessage) throws -> Result? {
        let scope = try expertHostJournal.beginTransaction()
        let pending: [String: [String: Any]]
        do { pending = try scope.load(); scope.close() }
        catch { scope.close(); throw error }
        let authority = AppleExpertTemplateAuthority.local()
        let replay = AppleExpertHostOperation<MacCanonicalJSONValue>.admit(input: input,
            context: .init(actor: authority.actor, request_host_id: authority.request_host_id, selections: [], builtins: []))
        guard let encoded = try JSONSerialization.jsonObject(with: JSONEncoder().encode(replay)) as? [String: Any] else {
            throw MacApplicationServiceError.invalidResponse
        }
        let stable = try AppleExpertHostIntentScope.stableIdentity(encoded)
        var found = false
        for key in pending.keys.sorted() {
            guard let saved = pending[key], saved["client_id"] as? String == clientID,
                  saved["protocol_version"] as? Int == Self.protocolVersion else {
                throw MacApplicationServiceError.outcomePending(requestID: key)
            }
            let original = try AppleExpertHostIntentScope.operation(in: saved)
            if try AppleExpertHostIntentScope.stableIdentity(original) == stable { found = true }
        }
        guard found else { return nil }
        // expertHostOperation will replay the saved exact envelope and transport
        // ID. The empty execution context above is only a stable-intent probe.
        return try expertHostOperation(replay)
    }

    private static func expertOutcomeNeedsReopen(_ code: String) -> Bool {
        ["command_transaction_commit_outcome_unknown", "runtime_reconciliation_commit_outcome_unknown",
         "command_transaction_commit_failed", "runtime_transaction_commit_failed", "runtime_adoption_failed",
         "runtime_reopen_required", "reopen_required", "command_transaction_rollback_failed",
         "command_savepoint_rollback_failed", "command_savepoint_release_failed"].contains(code)
    }

    private static func validateExpertMutationResult(_ data: Data,
        operation: AppleExpertHostOperation<MacCanonicalJSONValue>) throws {
        switch operation {
        case .admit(let input, _):
            let value = try JSONDecoder().decode(AppleExpertMessageManifest<MacCanonicalJSONValue>.self, from: data)
            guard value.version == 1, value.input == input,
                  value.entries.map(\.participant) == input.selected_participants else {
                throw MacApplicationServiceError.invalidResponse
            }
        case .prepareResend(let input, _):
            let value = try JSONDecoder().decode(ApplePreparedExpertResend<MacCanonicalJSONValue>.self, from: data)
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
            let response = try send([
                "protocol_version": Self.protocolVersion,
                "request_id": lookupRequestID,
                "client_id": clientID,
                "command": [
                    "type": "command_receipt",
                    "arguments": ["request_id": requestID],
                ],
            ], deadline: DispatchTime.now().uptimeNanoseconds + UInt64(max(0, deadline.timeIntervalSinceNow) * 1_000_000_000))
            guard response["request_id"] as? String == lookupRequestID,
                  response["client_id"] as? String == clientID,
                  response["protocol_version"] as? Int == Self.protocolVersion,
                  response["status"] as? String == "committed" else {
                throw MacApplicationServiceError.invalidResponse
            }
            if response["result"] is NSNull {
                Thread.sleep(forTimeInterval: retryDelay)
                retryDelay = min(retryDelay * 2, 0.25)
                continue
            }
            guard let receipt = response["result"] as? [String: Any],
                  receipt["request_id"] as? String == requestID,
                  receipt["client_id"] as? String == clientID,
                  receipt["protocol_version"] as? Int == Self.protocolVersion else {
                throw MacApplicationServiceError.invalidResponse
            }
            if receipt["status"] as? String == "accepted" {
                acceptedReceipt = receipt
                Thread.sleep(forTimeInterval: retryDelay)
                retryDelay = min(retryDelay * 2, 0.25)
                continue
            }
            return receipt
        } while Date() < deadline
        return acceptedReceipt
    }

    func healthCheck() throws {
        try Self.requireLinkedContract()
        let requestID = UUID().uuidString.lowercased()
        let response = try send([
            "protocol_version": Self.protocolVersion,
            "request_id": requestID,
            "client_id": clientID,
            "command": [
                "type": "health",
                "arguments": [:],
            ],
        ], deadline: DispatchTime.now().uptimeNanoseconds + 250_000_000)
        guard response["request_id"] as? String == requestID,
              response["client_id"] as? String == clientID,
              response["protocol_version"] as? Int == Self.protocolVersion,
              response["status"] as? String == "committed" else {
            throw MacApplicationServiceError.invalidResponse
        }
    }

    func conversationRuntimeSnapshot(
        conversationID: String,
        queryCancellation: MacApplicationQueryCancellation? = nil
    ) throws -> AppleConversationRuntimeSnapshot {
        let payload: [String: Any] = [
            "type": "conversation_runtime_snapshot",
            "conversation_id": conversationID,
        ]
        let commandData = try JSONSerialization.data(withJSONObject: payload)
        let data = try execute(commandData: commandData, queryCancellation: queryCancellation)
        return try JSONDecoder().decode(AppleConversationRuntimeSnapshot.self, from: data)
    }

    func patchConversationControlState(
        conversationID: String,
        patch: AppleConversationControlPatch
    ) throws -> AppleConversationRuntimeSnapshot {
        struct PatchCommand: Encodable {
            let type = "conversation_control_patch"
            let conversation_id: String
            let patch: AppleConversationControlPatch
        }
        let commandData = try JSONEncoder().encode(
            PatchCommand(conversation_id: conversationID, patch: patch)
        )
        let data = try execute(commandData: commandData)
        return try JSONDecoder().decode(AppleConversationRuntimeSnapshot.self, from: data)
    }

    func searchGitHubSkills(
        query: String,
        limit: Int = 10,
        queryCancellation: MacApplicationQueryCancellation? = nil
    ) throws -> [MacGitHubSkillSearchResult] {
        struct SearchPayload: Encodable {
            let type = "github_search"
            let query: String
            let limit: Int
        }
        struct Envelope: Encodable {
            let type = "skill"
            let command: SearchPayload
        }
        let commandData = try JSONEncoder().encode(
            Envelope(command: SearchPayload(query: query, limit: limit))
        )
        let data = try execute(commandData: commandData, queryCancellation: queryCancellation)
        return try JSONDecoder().decode(MacGitHubSkillSearchResponse.self, from: data).results
    }

    func installGitHubSkill(
        source: String,
        skillPath: String? = nil,
        ref: String? = nil,
        name: String? = nil
    ) throws -> MacGitHubSkillInstallResult {
        struct InstallPayload: Encodable {
            let type = "github_install"
            let source: String
            let skillPath: String?
            let ref: String?
            let name: String?

            private enum CodingKeys: String, CodingKey {
                case type
                case source
                case skillPath = "skill_path"
                case ref
                case name
            }
        }
        struct Envelope: Encodable {
            let type = "skill"
            let command: InstallPayload
        }
        let trimmedPath = skillPath?.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedRef = ref?.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedName = name?.trimmingCharacters(in: .whitespacesAndNewlines)
        let commandData = try JSONEncoder().encode(
            Envelope(command: InstallPayload(
                source: source.trimmingCharacters(in: .whitespacesAndNewlines),
                skillPath: trimmedPath?.isEmpty == true ? nil : trimmedPath,
                ref: trimmedRef?.isEmpty == true ? nil : trimmedRef,
                name: trimmedName?.isEmpty == true ? nil : trimmedName
            ))
        )
        let data = try execute(commandData: commandData)
        return try JSONDecoder().decode(MacGitHubSkillInstallResponse.self, from: data).installed
    }

    func send(
        _ request: [String: Any],
        queryCancellation: MacApplicationQueryCancellation? = nil,
        deadline requestedDeadline: UInt64? = nil
    ) throws -> [String: Any] {
        #if DEBUG
        let diagnoseMainThread = Thread.isMainThread
            && ProcessInfo.processInfo.environment["NOLA_DIAGNOSE_MAIN_SERVICE"] == "1"
        let diagnosticStart = SuspendingClock.now
        defer {
            if diagnoseMainThread {
                let elapsed = diagnosticStart.duration(to: .now)
                if elapsed > .milliseconds(5) {
                    // Never include request bodies, credentials or resource paths.
                    print("main_service_timing elapsed=\(elapsed) stack=\(Thread.callStackSymbols.prefix(22).joined(separator: " | "))")
                }
            }
        }
        #endif
        // One monotonic deadline covers connect, write and read. Receiving a
        // partial frame must not reset the budget or keep a client thread alive.
        let deadline: UInt64? = requestedDeadline ?? (DispatchTime.now().uptimeNanoseconds + 30_000_000_000)
        try queryCancellation?.checkCancellation()
        let payload = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        guard payload.count < Self.maximumCommandBytes else {
            throw MacApplicationServiceError.connectionFailed("request exceeds the command limit")
        }
        guard payload.count < Self.maximumFrameBytes else {
            throw MacApplicationServiceError.connectionFailed("request exceeds the frame limit")
        }
        var framed = payload
        framed.append(0x0A)

        let descriptor = Darwin.socket(AF_UNIX, SOCK_STREAM, 0)
        guard descriptor >= 0 else {
            throw MacApplicationServiceError.connectionFailed(Self.posixMessage())
        }
        defer {
            queryCancellation?.unregister(descriptor)
            Darwin.close(descriptor)
        }
        var noSignal: Int32 = 1
        _ = withUnsafePointer(to: &noSignal) {
            Darwin.setsockopt(
                descriptor,
                SOL_SOCKET,
                SO_NOSIGPIPE,
                $0,
                socklen_t(MemoryLayout<Int32>.size)
            )
        }
        if deadline != nil {
            let flags = Darwin.fcntl(descriptor, F_GETFL)
            guard flags >= 0, Darwin.fcntl(descriptor, F_SETFL, flags | O_NONBLOCK) == 0 else {
                throw MacApplicationServiceError.connectionFailed(Self.posixMessage())
            }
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
                if count < 0, errno == EINTR || (deadline != nil && (errno == EAGAIN || errno == EWOULDBLOCK)) {
                    continue
                }
                guard count > 0 else {
                    throw MacApplicationServiceError.connectionFailed(Self.posixMessage())
                }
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
            let count = buffer.withUnsafeMutableBytes { rawBuffer in
                Darwin.read(descriptor, rawBuffer.baseAddress, rawBuffer.count)
            }
            try queryCancellation?.checkCancellation()
            if count == 0 { break }
            guard count > 0 else {
                if errno == EINTR || (deadline != nil && (errno == EAGAIN || errno == EWOULDBLOCK)) { continue }
                throw MacApplicationServiceError.connectionFailed(Self.posixMessage())
            }
            let chunk = buffer[0..<count]
            if let newline = chunk.firstIndex(of: 0x0A) {
                response.append(contentsOf: chunk[..<newline])
                reachedFrameEnd = true
                break
            }
            response.append(contentsOf: chunk)
        }
        guard reachedFrameEnd, !response.isEmpty,
              response.count <= Self.maximumFrameBytes,
              let object = try JSONSerialization.jsonObject(with: response) as? [String: Any] else {
            throw MacApplicationServiceError.invalidResponse
        }
        return object
    }

    private static func waitForSocket(_ descriptor: Int32, events: Int16, deadline: UInt64?) throws {
        guard let deadline else { return }
        while true {
            let now = DispatchTime.now().uptimeNanoseconds
            guard now < deadline else {
                throw MacApplicationServiceError.connectionFailed("service request timed out")
            }
            let remainingMS = min((deadline - now + 999_999) / 1_000_000, UInt64(Int32.max))
            var descriptorState = pollfd(fd: descriptor, events: events, revents: 0)
            let result = Darwin.poll(&descriptorState, 1, Int32(remainingMS))
            if result > 0 { return }
            if result == 0 { continue }
            if errno == EINTR { continue }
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
        withUnsafeMutableBytes(of: &address.sun_path) { destination in
            destination.initializeMemory(as: UInt8.self, repeating: 0)
            destination.copyBytes(from: pathBytes)
        }
        let length = socklen_t(MemoryLayout<sa_family_t>.size + pathBytes.count + 1)
        let result = withUnsafePointer(to: &address) { pointer in
            pointer.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(descriptor, $0, length)
            }
        }
        if result != 0, deadline != nil, errno == EINPROGRESS || errno == EAGAIN || errno == EWOULDBLOCK {
            try waitForSocket(descriptor, events: Int16(POLLOUT), deadline: deadline)
            var socketError: Int32 = 0
            var size = socklen_t(MemoryLayout<Int32>.size)
            guard Darwin.getsockopt(descriptor, SOL_SOCKET, SO_ERROR, &socketError, &size) == 0 else {
                throw MacApplicationServiceError.connectionFailed(posixMessage())
            }
            guard socketError == 0 else {
                throw MacApplicationServiceError.connectionFailed(String(cString: strerror(socketError)))
            }
            return
        }
        guard result == 0 else {
            throw MacApplicationServiceError.connectionFailed(posixMessage())
        }
    }

    static func serviceSocketURL(for databaseURL: URL) -> URL {
        if let discovered = readDiscoveredSocketURL(for: databaseURL) {
            return discovered
        }
        return serviceSocketURL(hash: databaseIdentityHash(for: databaseURL))
    }

    /// Reads `<db>.service.json` written atomically by `nola-store::ServiceLock`,
    /// validating symlink safety (`O_NOFOLLOW`), owner EUID, permissions, live PID,
    /// and target socket ownership (`S_ISSOCK` + same EUID) before trusting the socket path.
    private static func readDiscoveredSocketURL(for databaseURL: URL) -> URL? {
        let discoveryPath = "\(databaseURL.path).service.json"
        let fd = Darwin.open(discoveryPath, O_RDONLY | O_NOFOLLOW)
        guard fd >= 0 else { return nil }
        defer { Darwin.close(fd) }

        var st = stat()
        guard Darwin.fstat(fd, &st) == 0,
              (st.st_mode & S_IFMT) == S_IFREG,
              st.st_uid == Darwin.geteuid(),
              (st.st_mode & 0o077) == 0,
              st.st_size > 0,
              st.st_size <= 16_384 else {
            return nil
        }

        var bytes = [UInt8](repeating: 0, count: Int(st.st_size))
        let readCount = bytes.withUnsafeMutableBytes { buf in
            Darwin.read(fd, buf.baseAddress, buf.count)
        }
        guard readCount > 0 else { return nil }
        let data = Data(bytes[0..<readCount])

        guard let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let proto = obj["protocol_version"] as? Int,
              proto == protocolVersion,
              let euid = (obj["euid"] as? NSNumber)?.uint32Value,
              euid == Darwin.geteuid(),
              let pid = (obj["pid"] as? NSNumber)?.int32Value,
              pid > 0,
              Darwin.kill(pid, 0) == 0,
              let socketPath = obj["socket_path"] as? String,
              !socketPath.isEmpty else {
            return nil
        }

        var sockStat = stat()
        guard Darwin.lstat(socketPath, &sockStat) == 0,
              (sockStat.st_mode & S_IFMT) == S_IFSOCK,
              sockStat.st_uid == Darwin.geteuid() else {
            return nil
        }
        return URL(fileURLWithPath: socketPath, isDirectory: false)
    }

    private static func serviceSocketURL(hash: UInt64) -> URL {
        // This is a protocol identity shared with nola-service-client. Both the
        // native app and Agent Host must address the same single writer for a
        // database; a platform-specific socket name starts competing services
        // and produces revision conflicts during transcript reconciliation.
        let hexadecimal = String(format: "%016llx", hash)
        return URL(fileURLWithPath: "/tmp", isDirectory: true).appendingPathComponent(
            "nola-application-v\(protocolVersion)-\(hexadecimal).sock",
            isDirectory: false
        )
    }

    static func serviceClientID(for databaseURL: URL) -> String {
        serviceClientID(hash: databaseIdentityHash(for: databaseURL))
    }

    private static func serviceClientID(hash: UInt64) -> String {
        String(format: "nola-local-%016llx", hash)
    }

    private static func databaseIdentityHash(for databaseURL: URL) -> UInt64 {
        var hash: UInt64 = 14_695_981_039_346_656_037
        for byte in databaseIdentityPath(for: databaseURL).utf8 {
            hash ^= UInt64(byte)
            hash &*= 1_099_511_628_211
        }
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

    private static func posixMessage() -> String {
        String(cString: strerror(errno))
    }
}

nonisolated private final class MacReadBufferPool: @unchecked Sendable {
    private let lock = NSLock()
    private var available: [[UInt8]] = []
    private let bufferSize: Int
    private let maxCached: Int

    init(bufferSize: Int, maxCached: Int) {
        self.bufferSize = bufferSize
        self.maxCached = maxCached
    }

    func checkout() -> [UInt8] {
        lock.lock()
        let reused = available.popLast()
        lock.unlock()
        return reused ?? [UInt8](repeating: 0, count: bufferSize)
    }

    func checkin(_ buffer: [UInt8]) {
        guard buffer.count == bufferSize else { return }
        lock.lock()
        if available.count < maxCached {
            available.append(buffer)
        }
        lock.unlock()
    }
}

/// Drain stderr for the entire child lifetime, not only after startup fails.
/// Otherwise a full pipe can stall a healthy service, and a synchronous read
/// during recovery can wait indefinitely for a still-open writer.
nonisolated private final class MacApplicationServiceStderr: @unchecked Sendable {
    let pipe = Pipe()
    private let lock = NSLock()
    private var tail = Data()
    private let limit = 16 * 1_024

    init() {
        pipe.fileHandleForReading.readabilityHandler = { [weak self] handle in
            let data = handle.availableData
            guard !data.isEmpty else {
                handle.readabilityHandler = nil
                return
            }
            self?.append(data)
        }
    }

    deinit {
        pipe.fileHandleForReading.readabilityHandler = nil
    }

    private func append(_ data: Data) {
        lock.lock()
        defer { lock.unlock() }
        if data.count >= limit {
            tail = Data(data.suffix(limit))
        } else {
            let overflow = tail.count + data.count - limit
            if overflow > 0 { tail.removeFirst(overflow) }
            tail.append(data)
        }
    }

    func diagnostic() -> String {
        lock.lock()
        let data = tail
        lock.unlock()
        return String(decoding: data, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

nonisolated final class MacApplicationServiceSupervisor: @unchecked Sendable {
    static let shared = MacApplicationServiceSupervisor()

    static func serviceArguments(
        databaseURL: URL,
        socketURL: URL,
        parentPID: Int32 = ProcessInfo.processInfo.processIdentifier,
        archiveIncompatibleStoreAt archiveURL: URL? = nil,
        projectURL: URL? = nil
    ) -> [String] {
        var arguments = [
            "server",
            "--database", databaseURL.path,
            "--socket", socketURL.path,
            "--parent-pid", String(parentPID),
        ]
        if let projectURL {
            let standardized = projectURL.standardizedFileURL.path
            if !standardized.isEmpty, standardized != "/" {
                arguments.append(contentsOf: ["--project", standardized])
            }
        }
        if let archiveURL {
            arguments.append(contentsOf: ["--archive-incompatible-store", archiveURL.path])
        }
        return arguments
    }

    private static func resolvedServiceWorkingDirectoryURL(databaseURL: URL) -> URL {
        let candidates = [
            MacAppEnvironment.shared.scratchWorkspaceURL,
            databaseURL.deletingLastPathComponent(),
            FileManager.default.temporaryDirectory
        ]
        for candidate in candidates {
            let standardized = candidate.standardizedFileURL.path
            if !standardized.isEmpty, standardized != "/" {
                return candidate.standardizedFileURL
            }
        }
        return FileManager.default.temporaryDirectory
    }

    private let lock = NSLock()
    private var ownedProcesses: [String: Process] = [:]
    private var stderrBuffers: [String: MacApplicationServiceStderr] = [:]
    private var clientReferences: [String: Int] = [:]
    private final class WeakLifecycleGate {
        weak var value: NSRecursiveLock?
        init(_ value: NSRecursiveLock) { self.value = value }
    }
    private var lifecycleGates: [String: WeakLifecycleGate] = [:]
    private var activeStopOperations = 0

    var isStoppingServices: Bool {
        lock.lock()
        defer { lock.unlock() }
        return activeStopOperations > 0
    }

    private func lifecycleGate(for socketURL: URL) -> NSRecursiveLock {
        lock.lock()
        defer { lock.unlock() }
        if let existing = lifecycleGates[socketURL.path]?.value { return existing }
        lifecycleGates = lifecycleGates.filter { $0.value.value != nil }
        let gate = NSRecursiveLock()
        lifecycleGates[socketURL.path] = WeakLifecycleGate(gate)
        return gate
    }

    private init() {}

    func ensureRunning(
        databaseURL: URL,
        socketURL: URL,
        verifyExisting: Bool = false
    ) throws {
        _ = try ensureRunning(
            databaseURL: databaseURL,
            socketURL: socketURL,
            verifyExisting: verifyExisting,
            archiveIncompatibleStoreAt: nil
        )
    }

    func archiveIncompatibleStoreAndStart(
        databaseURL: URL,
        socketURL: URL
    ) throws -> URL? {
        let archiveRoot = databaseURL.deletingLastPathComponent()
            .appendingPathComponent("Recovered Stores", isDirectory: true)
        let archiveURL = archiveRoot.appendingPathComponent(
            "incompatible-\(Int(Date().timeIntervalSince1970))-\(UUID().uuidString.lowercased())",
            isDirectory: true
        )
        let archived = try ensureRunning(
            databaseURL: databaseURL,
            socketURL: socketURL,
            verifyExisting: true,
            archiveIncompatibleStoreAt: archiveURL
        )
        return archived && FileManager.default.fileExists(atPath: archiveURL.path)
            ? archiveURL
            : nil
    }

    private func ensureRunning(
        databaseURL: URL,
        socketURL: URL,
        verifyExisting: Bool,
        archiveIncompatibleStoreAt archiveURL: URL?
    ) throws -> Bool {
        if !verifyExisting && archiveURL == nil {
            lock.lock()
            let stopping = activeStopOperations > 0
            let running = ownedProcesses[socketURL.path]?.isRunning == true
            lock.unlock()
            if stopping {
                throw CancellationError()
            }
            if running {
                return false
            }
        }
        let gate = lifecycleGate(for: socketURL)
        gate.lock()
        defer { gate.unlock() }
        lock.lock()
        guard activeStopOperations == 0 else {
            lock.unlock()
            throw CancellationError()
        }
        let existing = ownedProcesses[socketURL.path]
        lock.unlock()

        if !verifyExisting, let existing, existing.isRunning {
            return false
        }
        let client = MacApplicationServiceClient.unstarted(
            databaseURL: databaseURL,
            socketURL: socketURL
        )
        if (try? client.healthCheck()) != nil { return false }

        if let existing, existing.isRunning {
            try waitUntilHealthy(client: client, process: existing)
            return false
        }
        // Match nola-service-client's process lock. The in-process gate
        // cannot serialize a concurrent Agent Host launch for this database.
        let startupLock = try Self.acquireStartupLock(for: socketURL)
        defer { close(startupLock) }
        if (try? client.healthCheck()) != nil { return false }

        guard let executableURL = Self.executableURL() else {
            throw MacApplicationServiceError.executableUnavailable
        }
        try FileManager.default.createDirectory(
            at: databaseURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        let workingDirectoryURL = Self.resolvedServiceWorkingDirectoryURL(databaseURL: databaseURL)
        try? FileManager.default.createDirectory(
            at: workingDirectoryURL,
            withIntermediateDirectories: true
        )
        let process = Process()
        process.executableURL = executableURL
        process.currentDirectoryURL = workingDirectoryURL
        process.arguments = Self.serviceArguments(
            databaseURL: databaseURL,
            socketURL: socketURL,
            archiveIncompatibleStoreAt: archiveURL,
            projectURL: workingDirectoryURL
        )
        process.environment = MacAppEnvironment.shared.launchAgentEnvironment(
            projectURL: workingDirectoryURL
        )
        #if DEBUG
        if ProcessInfo.processInfo.environment["NOLA_SERVICE_QUERY_TIMING"] == "1" {
            process.environment?["NOLA_SERVICE_QUERY_TIMING"] = "1"
        }
        #endif
        let stderr = MacApplicationServiceStderr()
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.standardError = stderr.pipe
        do {
            try process.run()
        } catch {
            throw MacApplicationServiceError.launchFailed(error.localizedDescription)
        }
        MacOwnedChildProcessRegistry.shared.register(process)
        lock.lock()
        ownedProcesses[socketURL.path] = process
        stderrBuffers[socketURL.path] = stderr
        lock.unlock()
        do {
            try waitUntilHealthy(client: client, process: process)
        } catch {
            // Only this launch belongs to this failure. Never leave a failed
            // child registered, and never wait for EOF from inherited pipes.
            lock.lock()
            ownedProcesses.removeValue(forKey: socketURL.path)
            stderrBuffers.removeValue(forKey: socketURL.path)
            lock.unlock()
            Self.stop(process)
            let detail = stderr.diagnostic()
            if !detail.isEmpty {
                if let classified = Self.classifiedStartupFailure(from: detail) {
                    throw classified
                }
                throw MacApplicationServiceError.launchFailed(detail)
            }
            throw error
        }
        return archiveURL != nil
    }

    static func acquireStartupLock(for socketURL: URL) throws -> Int32 {
        let path = socketURL.deletingPathExtension().appendingPathExtension("startup.lock").path
        let descriptor = open(path, O_RDWR | O_CREAT | O_NOFOLLOW | O_CLOEXEC, mode_t(0o600))
        guard descriptor >= 0 else {
            throw MacApplicationServiceError.launchFailed(String(cString: strerror(errno)))
        }
        var acquired = false
        defer { if !acquired { close(descriptor) } }
        var metadata = stat()
        guard fstat(descriptor, &metadata) == 0,
              metadata.st_mode & S_IFMT == S_IFREG,
              metadata.st_uid == geteuid(), metadata.st_mode & 0o077 == 0 else {
            throw MacApplicationServiceError.launchFailed("Application Service startup lock is not a private regular file.")
        }
        let deadline = ContinuousClock.now + .seconds(5)
        while ContinuousClock.now < deadline {
            if flock(descriptor, LOCK_EX | LOCK_NB) == 0 {
                acquired = true
                return descriptor
            }
            let code = errno
            if code == EINTR { continue }
            guard code == EWOULDBLOCK else {
                throw MacApplicationServiceError.launchFailed(String(cString: strerror(code)))
            }
            Thread.sleep(forTimeInterval: 0.01)
        }
        throw MacApplicationServiceError.launchFailed("Application Service startup coordination timed out.")
    }

    static func classifiedStartupFailure(from diagnostic: String) -> MacApplicationServiceError? {
        for line in diagnostic.split(whereSeparator: { $0.isNewline }).reversed() {
            guard let data = String(line).data(using: .utf8),
                  let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  object["type"] as? String == "nola.service.startup_failure",
                  (object["protocol_version"] as? NSNumber)?.intValue == 1,
                  let code = object["code"] as? String,
                  let detail = object["detail"] as? String else { continue }
            switch code {
            case "incompatible_canonical_store":
                return .incompatibleStore(detail)
            case "service_startup_failed", "invalid_service_arguments":
                return .launchFailed(detail)
            default:
                return nil
            }
        }
        return nil
    }

    func retainClient(socketURL: URL) {
        let gate = lifecycleGate(for: socketURL)
        gate.lock()
        defer { gate.unlock() }
        lock.lock()
        clientReferences[socketURL.path, default: 0] += 1
        lock.unlock()
    }

    func releaseClient(socketURL: URL) {
        let gate = lifecycleGate(for: socketURL)
        gate.lock()
        defer { gate.unlock() }
        let process: Process?
        let stderr: MacApplicationServiceStderr?
        lock.lock()
        let key = socketURL.path
        guard let referenceCount = clientReferences[key] else {
            lock.unlock()
            return
        }
        let remaining = referenceCount - 1
        if remaining == 0 {
            clientReferences.removeValue(forKey: key)
            process = ownedProcesses.removeValue(forKey: key)
            stderr = stderrBuffers.removeValue(forKey: key)
        } else {
            clientReferences[key] = remaining
            process = nil
            stderr = nil
        }
        lock.unlock()
        if let process {
            withExtendedLifetime(stderr) { Self.stop(process) }
        }
    }

    func ownsProcessForTesting(socketURL: URL) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        return ownedProcesses[socketURL.path]?.isRunning == true
    }

    func ownedProcessIdentifier(socketURL: URL) -> Int32? {
        lock.lock()
        defer { lock.unlock() }
        guard let process = ownedProcesses[socketURL.path], process.isRunning else { return nil }
        return process.processIdentifier
    }

    #if DEBUG
    func queryTimingsForTesting(databaseURL: URL) -> String {
        let socket = MacApplicationServiceClient.serviceSocketURL(for: databaseURL)
        lock.lock()
        let buffer = stderrBuffers[socket.path]
        lock.unlock()
        return (buffer?.diagnostic() ?? "").split(separator: "\n")
            .filter { $0.hasPrefix("nola_query_timing command=") }.joined(separator: "\n")
    }
    #endif

    func stopOwnedProcesses() {
        lock.lock()
        activeStopOperations += 1
        let keys = Set(ownedProcesses.keys).union(lifecycleGates.keys).sorted()
        let gates = keys.map { key -> NSRecursiveLock in
            if let gate = lifecycleGates[key]?.value { return gate }
            let gate = NSRecursiveLock()
            lifecycleGates[key] = WeakLifecycleGate(gate)
            return gate
        }
        lock.unlock()
        // Startup/release holds one gate only. Acquire the stop snapshot in a
        // stable order without holding the shared metadata lock during waits.
        for gate in gates { gate.lock() }
        defer {
            lock.lock()
            activeStopOperations -= 1
            lock.unlock()
            for gate in gates.reversed() { gate.unlock() }
        }
        lock.lock()
        let processes = Array(ownedProcesses.values)
        let buffers = Array(stderrBuffers.values)
        ownedProcesses.removeAll()
        stderrBuffers.removeAll()
        // Clients can outlive an explicit stop and later restart their service.
        // Keep their references so the last release still reclaims that writer.
        lock.unlock()
        withExtendedLifetime(buffers) {
            for process in processes {
                Self.stop(process)
            }
        }
    }

    private static func stop(_ process: Process) {
        MacOwnedChildProcessRegistry.shared.stop(process, gracePeriod: 2)
    }

    private func waitUntilHealthy(
        client: MacApplicationServiceClient,
        process: Process
    ) throws {
        let deadline = Date().addingTimeInterval(5)
        repeat {
            if (try? client.healthCheck()) != nil { return }
            if !process.isRunning {
                throw MacApplicationServiceError.launchFailed(
                    "service exited with status \(process.terminationStatus)"
                )
            }
            Thread.sleep(forTimeInterval: 0.02)
        } while Date() < deadline
        // Readiness failure is not authority to kill an existing writer.
        // The new-launch caller alone owns cleanup of its failed child.
        throw MacApplicationServiceError.launchFailed("startup timed out")
    }

    private static func executableURL() -> URL? {
        if let configured = ProcessInfo.processInfo.environment["NOLA_APPLICATION_SERVICE_EXECUTABLE"],
           FileManager.default.isExecutableFile(atPath: configured) {
            return URL(fileURLWithPath: configured)
        }
        if let bundled = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime") {
            return bundled
        }
        let adjacent = Bundle.main.bundleURL
            .appendingPathComponent("Contents/MacOS/nola-runtime", isDirectory: false)
        return FileManager.default.isExecutableFile(atPath: adjacent.path) ? adjacent : nil
    }
}

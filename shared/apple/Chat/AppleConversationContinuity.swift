// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Observation

nonisolated struct AppleHostConversation: Decodable, Identifiable, Hashable, Sendable {
    struct Handoff: Decodable, Hashable, Sendable { let active: Bool }
    let id: String
    let title, workspace_display_name, botId, botName: String?
    let botEnabled: Bool?
    let updated_at_ms, created_at_ms: Int64?
    let isPinned, isArchived: Bool?
    let handoff: Handoff?
    let live: AppleLiveChat?
}

nonisolated struct AppleHostMessageWindow: Decodable, Sendable {
    struct Row: Decodable, Sendable {
        let id, role: String
        let content, reasoning, status, runID: String?
        let modelID, executionBackend: String?
        let replyProgress: AppleReplyProgress?
        let createdAtMs: Int64?
        let toolCalls: [AppleLiveTurnToolCall]?
        let reply_attribution: AppleReplyAttribution?

        enum CodingKeys: String, CodingKey {
            case id, role, content, reasoning, status, toolCalls, reply_attribution, createdAtMs
            case replyProgress = "reply_progress", runID = "run_id"
            case modelID = "model_id", executionBackend = "execution_backend"
        }

        init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            id = try c.decode(String.self, forKey: .id)
            role = try c.decode(String.self, forKey: .role)
            content = try? c.decodeIfPresent(String.self, forKey: .content)
            reasoning = try? c.decodeIfPresent(String.self, forKey: .reasoning)
            status = try? c.decodeIfPresent(String.self, forKey: .status)
            runID = try? c.decodeIfPresent(String.self, forKey: .runID)
            modelID = try? c.decodeIfPresent(String.self, forKey: .modelID)
            executionBackend = try? c.decodeIfPresent(String.self, forKey: .executionBackend)
            replyProgress = try? c.decodeIfPresent(AppleReplyProgress.self, forKey: .replyProgress)
            createdAtMs = try? c.decodeIfPresent(Int64.self, forKey: .createdAtMs)
            toolCalls = try? c.decodeIfPresent([AppleLiveTurnToolCall].self, forKey: .toolCalls)
            let explicitAttr = try? c.decodeIfPresent(AppleReplyAttribution.self, forKey: .reply_attribution)
            if let explicitAttr {
                reply_attribution = explicitAttr
            } else if role == "assistant", (modelID?.isEmpty == false || executionBackend?.isEmpty == false) {
                let backend = executionBackend?.trimmingCharacters(in: .whitespacesAndNewlines)
                let isExternal = backend != nil && backend != "nola" && !(backend?.isEmpty ?? true)
                let kind: AppleReplyAttributionKind = isExternal ? .externalAgent : .nola
                reply_attribution = AppleReplyAttribution(
                    kind: kind,
                    expertID: nil,
                    expertName: nil,
                    backendID: isExternal ? backend : nil,
                    backendName: isExternal ? backend.map(AppleReplyAttribution.displayBackendName) : nil,
                    modelID: modelID
                )
            } else {
                reply_attribution = nil
            }
        }
    }
    let conversationId: String
    let messages: [Row]
    let beforeOrdinal: Int64?
}

nonisolated enum AppleContinuityError: Error {
    case locked, expired, busy, unpaired, invalid, uncertain, serverError(String)

    static func extractErrorMessage(_ object: [String: Any]?) -> String? {
        guard let object else { return nil }
        if let detail = object["error_detail"] as? [String: Any],
           let msg = (detail["user_message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
           !msg.isEmpty {
            return msg
        }
        for key in ["message", "error", "detail"] {
            if let msg = (object[key] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines),
               !msg.isEmpty {
                return msg
            }
        }
        return nil
    }

    static func decode(_ data: Data, token: String) -> Self {
        let detail = try? AppleRemoteHostHTTP.decodeMobileResponseObject(data, token: token)
        switch (detail?["error"] as? String) ?? (detail?["code"] as? String) {
        case "conversation_locked": return .locked
        case "handoff_expired": return .expired
        case "conversation_busy", "queued_message_stale", "side_question_busy", "stale_run": return .busy
        case "host_identity_mismatch", "source_store_epoch_mismatch": return .unpaired
        default:
            if let message = extractErrorMessage(detail) { return .serverError(message) }
            return .invalid
        }
    }
}

/// A picker is pinned to one authenticated endpoint. A new active Host cannot
/// receive a request made for a previous selection, even for matching IDs.
nonisolated struct AppleContinuityHost: Sendable {
    let endpoint: AppleRemoteHostEndpoint
    let hostID: String
    let displayName: String
    private let isCurrent: @MainActor @Sendable () -> Bool
    @MainActor var stillSelected: Bool { isCurrent() }

    init(endpoint: AppleRemoteHostEndpoint, hostID: String, displayName: String,
         isCurrent: @escaping @MainActor @Sendable () -> Bool = { true }) throws {
        guard !endpoint.token.isEmpty, !hostID.isEmpty else { throw AppleContinuityError.unpaired }
        self.endpoint = endpoint
        self.hostID = hostID
        self.displayName = displayName
        self.isCurrent = isCurrent
    }

    func conversations() async throws -> [AppleHostConversation] {
        try await conversationPage(offset: 0).rows
    }

    struct DirectoryPage: Sendable {
        let rows: [AppleHostConversation]
        let next: Int?
        let hostName, storeEpoch: String?
    }

    func conversationPage(offset: Int, expectedStoreEpoch: String? = nil) async throws -> DirectoryPage {
        struct List: Decodable, Sendable {
            let conversations: [AppleHostConversation]
            let has_more: Bool?
            let host_name, source_host_id, source_store_epoch: String?
        }
        struct Envelope: Decodable, Sendable {
            let result: List
            let source_store_epoch: String?
        }
        guard offset >= 0 else { throw AppleContinuityError.invalid }
        var fields: [String: Any] = ["operation": "list", "expected_host_id": hostID,
                                     "handoff_only": true, "offset": offset, "limit": AppleHostChatDirectory.pageSize,
                                     "locale": ComposerCommand.locale]
        fields["expected_source_store_epoch"] = expectedStoreEpoch
        let request = try AppleRemoteHostHTTP.makeRequest(
            url: endpoint.url(path: "chat/conversations"), method: "POST", token: endpoint.token,
            clientName: endpoint.clientName, timeout: 15,
            jsonBody: fields, encryptBody: true, clearAuthorizationHeader: true)
        let (data, response) = try await AppleBoundedHTTP.read(request, session: endpoint.session, limit: 16 << 20)
        if response.statusCode == 409 { throw AppleContinuityError.decode(data, token: endpoint.token) }
        let envelope: Envelope = try AppleRemoteHostHTTP.decodePairedReadResponse(
            data: data, httpStatusCode: response.statusCode, token: endpoint.token, expectedHostID: hostID, envelope: .sourceProjection)
        let result = envelope.result
        guard result.source_host_id == nil || result.source_host_id == hostID,
              result.source_store_epoch == nil || result.source_store_epoch == envelope.source_store_epoch,
              expectedStoreEpoch == nil || expectedStoreEpoch == envelope.source_store_epoch,
              envelope.source_store_epoch?.isEmpty != true else { throw AppleContinuityError.unpaired }
        // Older Hosts have no pagination marker. Count raw rows before
        // deduplication so a reordered page cannot trap the cursor.
        let count = result.conversations.count
        guard result.has_more != true || (count > 0 && count <= Int.max - offset) else {
            throw AppleContinuityError.invalid
        }
        var seen = Set<String>()
        let rows = result.conversations.filter { !$0.id.isEmpty && seen.insert($0.id).inserted }
        return DirectoryPage(rows: rows, next: result.has_more == true ? offset + count : nil,
                             hostName: result.host_name, storeEpoch: envelope.source_store_epoch)
    }
}

/// Deliberately not Codable. A lease key belongs only to one explicitly
/// selected Host conversation. Normal chats and the directory never inherit it.
nonisolated struct AppleHostConversationClient: Sendable {
    let host: AppleContinuityHost
    let owner: String
    private let key: String?
    private let storeEpoch: String?

    init(host: AppleContinuityHost, owner: String, takeOver: Bool = false, storeEpoch: String? = nil) throws {
        guard !owner.isEmpty, owner != ".", owner != "..",
              owner.rangeOfCharacter(from: .controlCharacters.union(.whitespacesAndNewlines)
                .union(CharacterSet(charactersIn: "/\\%?#"))) == nil else { throw AppleContinuityError.invalid }
        self.host = host
        self.owner = owner
        self.storeEpoch = storeEpoch
        key = takeOver ? UUID().uuidString : nil
    }

    private func request(_ path: String, query: [URLQueryItem] = [], body: [String: Any]? = nil,
                         timeout: TimeInterval = 12, stream: Bool = false, method: String? = nil) throws -> URLRequest {
        let ep = host.endpoint
        guard let base = AppleRemoteHostRuntimeURL.conversationEndpoint(
            base: ep.url(path: "chat/conversations"), conversationID: owner, endpoint: path),
              var components = URLComponents(url: base, resolvingAgainstBaseURL: false) else { throw AppleContinuityError.invalid }
        components.queryItems = query + [URLQueryItem(name: "expected_host_id", value: host.hostID)]
        guard let url = components.url else { throw AppleContinuityError.invalid }
        var fields = body
        fields?["expected_host_id"] = host.hostID
        var request = try AppleRemoteHostHTTP.makeRequest(url: url, method: method ?? (fields == nil ? "GET" : "POST"),
            token: ep.token, clientName: ep.clientName, timeout: timeout, accept: stream ? "text/event-stream" : "application/json",
            jsonBody: fields, encryptBody: true, clearAuthorizationHeader: true)
        request.cachePolicy = .reloadIgnoringLocalCacheData
        request.setValue("no-store", forHTTPHeaderField: "Cache-Control")
        if let key { request.setValue(key, forHTTPHeaderField: "X-Nola-Handoff-Key") }
        return request
    }

    private func read(_ request: URLRequest, limit: Int = 1 << 20) async throws -> Data {
        let ep = host.endpoint
        // AppleBoundedHTTP rejects redirects, including same-origin redirects
        // that would otherwise forward the lease to another conversation.
        let (data, response) = try await AppleBoundedHTTP.read(request, session: ep.session, limit: limit, errorLimit: 65_536)
        guard (200..<300).contains(response.statusCode) else {
            if response.statusCode == 404 { throw URLError(.resourceUnavailable) }
            throw AppleContinuityError.decode(data, token: ep.token)
        }
        return try AppleMobileBridgeCrypto.unwrapResponseData(data, token: ep.token)
    }

    func status(_ action: String? = nil) async throws -> AppleConversationHandoff {
        guard action == nil || key != nil else { throw AppleContinuityError.expired }
        var fields = action.map { ["action": $0] }
        fields?["expected_source_store_epoch"] = storeEpoch
        let data = try await read(request("handoff", body: fields, timeout: 8))
        let value = try AppleJSONCodec.decoder.decode(AppleConversationHandoff.self, from: data)
        guard value.source_host_id == host.hostID, AppleRemoteHostAPI.sameOwner(value.conversation_id, owner)
        else { throw AppleContinuityError.invalid }
        return value
    }

    /// With the `follow` of the snapshot on the screen, the Host answers as soon as the chat moved on from it.
    // A follow can return on every revision. Decode it and any changed history
    // outside the UI actor, even when called by a main-actor handoff session.
    @concurrent func snapshot(after seen: String? = nil) async throws -> AppleConversationRuntimeSnapshot {
        let query = seen.map { [URLQueryItem(name: "follow", value: $0), .init(name: "wait_ms", value: "20000")] } ?? []
        let data = try await read(request("runtime-snapshot", query: query, timeout: seen == nil ? 12 : 30), limit: 8 << 20)
        let value = try AppleJSONCodec.decoder.decode(AppleConversationRuntimeSnapshot.self, from: data)
        guard AppleRemoteHostAPI.sameOwner(value.conversationID, owner) else { throw AppleContinuityError.invalid }
        if key != nil {
            guard let handoff = value.handoff, AppleRemoteHostAPI.sameOwner(handoff.conversation_id, owner),
                  handoff.active else { throw AppleContinuityError.expired }
            guard handoff.owned else { throw AppleContinuityError.locked }
        }
        return value
    }

    @concurrent func history(before: Int64? = nil) async throws -> AppleHostMessageWindow {
        var query = [URLQueryItem(name: "window_only", value: "true"), URLQueryItem(name: "limit", value: before == nil ? "30" : "48")]
        if let before { query.append(.init(name: "before_ordinal", value: String(before))) }
        let data = try await read(request("messages", query: query), limit: 16 << 20)
        let value = try AppleJSONCodec.decoder.decode(AppleHostMessageWindow.self, from: data)
        guard AppleRemoteHostAPI.sameOwner(value.conversationId, owner) else { throw AppleContinuityError.invalid }
        return value
    }

    func resolve(_ pending: AppleRuntimePendingInteraction, answer: String? = nil, allow: Bool? = nil) async throws {
        guard key != nil, AppleRemoteHostAPI.sameOwner(pending.conversationID, owner),
              !pending.requestID.isEmpty else { throw AppleContinuityError.expired }
        var body: [String: Any] = ["request_id": pending.requestID]
        switch pending.kind {
        case "approval":
            guard let allow else { throw AppleContinuityError.invalid }
            body["allow"] = allow
            body["scope"] = "once"
            _ = try await read(request("permission", body: body))
        case "user_question":
            if let answer { body["answer"] = answer }
            _ = try await read(request("user-input", body: body))
        default: throw AppleContinuityError.invalid
        }
    }

    func stop(_ run: String) async throws {
        guard key != nil, !run.isEmpty else { throw AppleContinuityError.expired }
        _ = try await read(request("cancel", body: ["expected_run_id": run]))
    }

    func enqueue(_ text: String) async throws {
        guard key != nil else { throw AppleContinuityError.expired }
        let data = try await read(request("queue", body: ["content": text, "mode": "queue"]))
        let result = try AppleJSONCodec.decoder.decode(AppleConversationQueueResponse.self, from: data)
        guard let item = result.item, item.content == text, result.queuedMessages.contains(item) else {
            throw AppleContinuityError.uncertain
        }
    }

    func removeQueued(_ item: AppleQueuedMessageItem) async throws {
        guard key != nil, !item.id.isEmpty, item.id.utf8.allSatisfy({
            (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 || $0 == 95
        }) else { throw AppleContinuityError.invalid }
        _ = try await read(request("queue/\(item.id)", method: "DELETE"))
    }

    /// Consume the real SSE stream once. The runtime snapshot owns live
    /// controls and tool state, and the Host history owns the final bubbles.
    @concurrent func send(_ text: String, queuedID: String? = nil, locale: String,
                          onAdmission: @escaping @MainActor @Sendable () -> Void) async throws {
        guard key != nil else { throw AppleContinuityError.expired }
        var body: [String: Any] = ["content": text, "conversationId": owner, "language": locale, "stream": true]
        if let queuedID { body["queued_message_id"] = queuedID }
        let req = try request("messages", body: body, timeout: 120, stream: true)
        let ep = host.endpoint
        let (stream, response) = try await AppleHTTPBodyStream.open(req, session: ep.session)
        defer { stream.cancel() }
        guard (200..<300).contains(response.statusCode) else {
            let data = try await stream.prefix(upTo: 65_536)
            throw AppleContinuityError.decode(data, token: ep.token)
        }
        var admitted = false
        var ended = false
        try await AppleSSEFrameParser.consumeFrames(stream: stream) { raw in
            guard let frame = try AppleSSEFrameParser.decodeJSONFrame(raw, token: ep.token) else { return false }
            let frameType = frame["type"] as? String
            if frameType == "error" || frameType == "turn_failed" || frameType == "submission_rejected" {
                if let message = AppleContinuityError.extractErrorMessage(frame) {
                    throw AppleContinuityError.serverError(message)
                }
                throw AppleContinuityError.uncertain
            }
            guard let event = AppleV2StreamEventPayload.decode(frame, defaultConversationID: owner) else { return false }
            switch event {
            case .sessionStarted(let id, _):
                guard AppleRemoteHostAPI.sameOwner(id, owner) else { throw AppleContinuityError.invalid }
                if !admitted { admitted = true; await onAdmission() }
            case .turnCompleted(let id, _, let cancelled, let incomplete):
                guard AppleRemoteHostAPI.sameOwner(id, owner) else { throw AppleContinuityError.invalid }
                if !admitted { admitted = true; await onAdmission() }
                ended = true
                if !cancelled && incomplete { throw AppleContinuityError.uncertain }
            default: break
            }
            return ended
        }
        guard ended else { throw AppleContinuityError.uncertain }
    }

    func question(_ text: String, locale: String) async throws -> AppleSideAnswer {
        if key != nil, !(await host.stillSelected) { throw AppleContinuityError.unpaired }
        let data = try await read(request("side-question", body: ["question": text, "locale": locale], timeout: 55))
        let result = try AppleJSONCodec.decoder.decode(AppleSideAnswer.self, from: data)
        guard result.source_host_id == host.hostID else { throw AppleContinuityError.unpaired }
        return result
    }

    func promoteSideQuestion(question: String, answer: String, locale: String) async throws -> ApplePromotedSideConversation {
        if key != nil, !(await host.stillSelected) { throw AppleContinuityError.unpaired }
        let data = try await read(request("side-question/promote", body: ["question": question, "answer": answer, "locale": locale], timeout: 20))
        let result = try AppleJSONCodec.decoder.decode(ApplePromotedSideConversation.self, from: data)
        guard result.source_host_id == host.hostID, !result.conversation_id.isEmpty else { throw AppleContinuityError.unpaired }
        return result
    }

    func transcript(offset: Int64, revision: UInt64?, locale: String) async throws -> AppleTranscriptPage {
        if key != nil, !(await host.stillSelected) { throw AppleContinuityError.unpaired }
        var query = [URLQueryItem(name: "offset", value: String(offset)), URLQueryItem(name: "limit", value: "65536"),
                     URLQueryItem(name: "locale", value: locale)]
        if let revision { query.append(.init(name: "revision", value: String(revision))) }
        let data = try await read(request("transcript", query: query))
        let result = try AppleJSONCodec.decoder.decode(AppleTranscriptPage.self, from: data)
        guard result.source_host_id == host.hostID else { throw AppleContinuityError.unpaired }
        return result
    }
}

nonisolated struct AppleContinuityCommand: Encodable, Sendable {
    let type: String
    var conversation_id: String?
    var locale: String?
    var question: String?
    var answer: String?
    var offset, limit: Int64?
    var revision: UInt64?
    var directory: Bool?
}

nonisolated struct AppleSideAnswer: Decodable, Sendable {
    let conversation_id, answer: String
    let source_host_id: String?
}

nonisolated struct ApplePromotedSideConversation: Decodable, Sendable {
    let conversation_id: String
    let title: String?
    let source_host_id: String?
}

nonisolated struct AppleTranscriptPage: Decodable, Sendable {
    let conversation_id, text: String
    let source_host_id: String?
    let revision: UInt64
    let next_offset: Int64
    let has_more: Bool

    func validate(owner: String, offset: Int64, expectedRevision: UInt64?) throws {
        guard AppleRemoteHostAPI.sameOwner(conversation_id, owner),
              expectedRevision == nil || expectedRevision == revision,
              offset >= 0, next_offset >= offset,
              next_offset - offset == Int64(text.utf8.count), !has_more || next_offset > offset
        else { throw AppleContinuityError.invalid }
    }
}

/// Shared state machine for temporary `/btw` side questions across macOS and iOS.
@MainActor
@Observable
final class AppleSideQuestionController {
    var prompt = ""
    private var exchange: (question: String, answer: String)?
    var answer: String { exchange?.answer ?? "" }
    var failureKey: String?
    var asking = false
    var promoting = false
    var copied = false
    private var started = false
    private var task: Task<Void, Never>?

    var canSubmit: Bool {
        !asking && !promoting && !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var canPromote: Bool {
        canSubmit && exchange?.question == prompt.trimmingCharacters(in: .whitespacesAndNewlines)
            && !answer.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    func start(
        initial: String,
        onNeedsFocus: () -> Void,
        ask: @escaping (String) async throws -> String,
        mapError: @escaping (Error, String) -> String,
        onAnswered: (() -> Void)?
    ) {
        guard !started else { return }
        started = true
        prompt = initial
        if prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            onNeedsFocus()
        } else {
            submit(ask: ask, mapError: mapError, onAnswered: onAnswered)
        }
    }

    func submit(
        ask: @escaping (String) async throws -> String,
        mapError: @escaping (Error, String) -> String,
        onAnswered: (() -> Void)?,
        onBeforeSubmit: () -> Void = {}
    ) {
        let value = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !asking, !promoting, !value.isEmpty else { return }
        onBeforeSubmit()
        asking = true
        exchange = nil
        copied = false
        failureKey = nil
        task = Task { [weak self] in
            defer {
                self?.asking = false
                self?.task = nil
            }
            do {
                let result = try await ask(value)
                guard !Task.isCancelled, let self else { return }
                self.exchange = (value, result)
                onAnswered?()
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.failureKey = mapError(error, "answerFailed")
            }
        }
    }

    func promote(
        run: @escaping (String, String) async throws -> String,
        mapError: @escaping (Error, String) -> String,
        onSuccess: @escaping (String) -> Void
    ) {
        guard canPromote, let exchange else { return }
        promoting = true
        failureKey = nil
        task = Task { [weak self] in
            defer {
                self?.promoting = false
                self?.task = nil
            }
            do {
                let conversationID = try await run(exchange.question, exchange.answer.trimmingCharacters(in: .whitespacesAndNewlines))
                guard !Task.isCancelled, let self else { return }
                _ = self
                onSuccess(conversationID)
            } catch {
                guard !Task.isCancelled, let self else { return }
                self.failureKey = mapError(error, "promoteFailed")
            }
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Owns one Host permission interaction and its replacement, retry, and continuation lifecycle.

import Foundation

@MainActor
final class IOSHostPermissionSession {
    struct State {
        let request: HostAgentPermissionRequest?
        let conversationID: UUID?
        let submissionError: String?
        let isSubmitting: Bool
        let pendingCount: Int
    }

    private struct QueuedInteraction {
        let request: HostAgentPermissionRequest
        let conversationID: UUID?
        let isCurrent: () -> Bool
        let send: ([String: Any]) async throws -> Void
        let onSubmitted: (HostAgentPermissionDecision) -> Void
        let onSubmissionFailure: (HostAgentPermissionRequest, Error) -> Void
    }

    var onStateChange: (@MainActor (State) -> Void)?

    private var request: HostAgentPermissionRequest?
    private var conversationID: UUID?
    private var activeRequest: HostAgentPermissionRequest?
    private var activeConversationID: UUID?
    private var submissionError: String?
    private var isActiveSubmitting = false
    private var continuation: CheckedContinuation<HostAgentPermissionDecision, Error>?
    private var interactionTask: Task<Void, Never>?
    private var interactionToken: UUID?
    private var pendingQueue: [QueuedInteraction] = []

    func dismissSubmissionError() {
        // Keep the request, decision and queue untouched on dismissal.
        submissionError = nil
    }

    func resolve(requestID: String, decision: HostAgentPermissionDecision) {
        guard let request, request.id == requestID, let continuation else { return }
        guard !decision.isAllowed || request.canApprove else { return }
        if case .provideInstruction(let instruction) = decision {
            guard request.allowsIntervention,
                  HostAgentPermissionDecision.validatedInstruction(
                    instruction,
                    requestID: request.id,
                    existing: request.permissionInstructions ?? []
                  ) != nil else { return }
        } else if case .returnToComposer = decision {
            guard request.allowsIntervention else { return }
        }
        self.continuation = nil
        self.isActiveSubmitting = true
        publish(request: request, conversationID: conversationID, error: nil, isSubmitting: true)
        continuation.resume(returning: decision)
    }

    static func decisionPayload(
        for request: HostAgentPermissionRequest,
        decision: HostAgentPermissionDecision
    ) -> [String: Any] {
        var payload: [String: Any] = [
            "id": request.id,
            "request_id": request.id,
            "tool_name": request.toolName,
            "match": request.match,
            "resolution": decision.resolutionPayload,
        ]
        if let value = request.nonce { payload["nonce"] = value }
        if let value = request.hostId { payload["host_id"] = value }
        if let value = request.clientId { payload["client_id"] = value }
        if let value = request.sessionId { payload["session_id"] = value }
        if let value = request.protocolVersion { payload["protocol_version"] = value }
        return payload
    }

    @discardableResult
    func start(
        _ request: HostAgentPermissionRequest,
        conversationID: UUID?,
        isCurrent: @escaping () -> Bool,
        send: @escaping ([String: Any]) async throws -> Void,
        onSubmitted: @escaping (HostAgentPermissionDecision) -> Void,
        onSubmissionFailure: @escaping (HostAgentPermissionRequest, Error) -> Void
    ) -> Task<Void, Never> {
        guard isCurrent() else { return Task {} }
        // A renewed challenge can retain the logical request ID while changing
        // its nonce, expiry or review content. Only an exact replay is inert.
        if let active = self.activeRequest, active == request, self.activeConversationID == conversationID,
           let interactionTask { return interactionTask }
        if pendingQueue.contains(where: { $0.request == request && $0.conversationID == conversationID }) {
            return Task {}
        }
        // Renewed challenge for an already-queued request updates in place.
        if let queuedIndex = pendingQueue.firstIndex(where: { $0.request.id == request.id }) {
            pendingQueue[queuedIndex] = QueuedInteraction(
                request: request,
                conversationID: conversationID,
                isCurrent: isCurrent,
                send: send,
                onSubmitted: onSubmitted,
                onSubmissionFailure: onSubmissionFailure
            )
            return Task {}
        }
        // Queue concurrent distinct requests (e.g. multiple subagents) in FIFO order
        // whenever another request is active, including while its approval HTTP call
        // is in flight. The next queued request promotes only after the active
        // interaction settles.
        if let active = self.activeRequest, active.id != request.id {
            pendingQueue.append(QueuedInteraction(
                request: request,
                conversationID: conversationID,
                isCurrent: isCurrent,
                send: send,
                onSubmitted: onSubmitted,
                onSubmissionFailure: onSubmissionFailure
            ))
            if let published = self.request {
                publish(request: published, conversationID: self.conversationID, error: submissionError, isSubmitting: isActiveSubmitting)
            }
            return Task {}
        }
        return activate(
            request,
            conversationID: conversationID,
            isCurrent: isCurrent,
            send: send,
            onSubmitted: onSubmitted,
            onSubmissionFailure: onSubmissionFailure
        )
    }

    private func activate(
        _ request: HostAgentPermissionRequest,
        conversationID: UUID?,
        isCurrent: @escaping () -> Bool,
        send: @escaping ([String: Any]) async throws -> Void,
        onSubmitted: @escaping (HostAgentPermissionDecision) -> Void,
        onSubmissionFailure: @escaping (HostAgentPermissionRequest, Error) -> Void
    ) -> Task<Void, Never> {
        cancelActiveOnly()
        submissionError = nil
        let token = UUID()
        interactionToken = token
        activeRequest = request
        activeConversationID = conversationID
        let task = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let decision = try await self.submit(
                    request,
                    conversationID: conversationID,
                    isCurrent: { isCurrent() && self.interactionToken == token },
                    send: send,
                    onSubmissionFailure: onSubmissionFailure
                )
                guard self.interactionToken == token, isCurrent(), !Task.isCancelled else { return }
                onSubmitted(decision)
            } catch is CancellationError {
                // Replacement and explicit cancellation do not produce UI failures.
            } catch {
                onSubmissionFailure(request, error)
            }
            self.finish(token: token)
        }
        interactionTask = task
        return task
    }

    func contains(requestID: String) -> Bool {
        activeRequest?.id == requestID || pendingQueue.contains { $0.request.id == requestID }
    }

    // Reconcile the FIFO without dismissing unrelated approvals or an in-flight reply.
    func reconcile(pending: Set<String>) {
        let previousCount = pendingQueue.count
        pendingQueue.removeAll { !pending.contains($0.request.id) }
        if let activeRequest, !pending.contains(activeRequest.id) {
            answeredElsewhere(requestID: activeRequest.id)
        } else if let request, previousCount != pendingQueue.count {
            publish(request: request, conversationID: conversationID, error: submissionError, isSubmitting: isActiveSubmitting)
        }
    }

    func answeredElsewhere(requestID: String) {
        guard !(isActiveSubmitting && request?.id == requestID) else { return }
        cancel(requestID: requestID)
    }

    func cancel(requestID: String? = nil) {
        if let requestID {
            let removedQueued = pendingQueue.contains { $0.request.id == requestID }
            pendingQueue.removeAll { $0.request.id == requestID }
            if activeRequest?.id != requestID && request?.id != requestID {
                if removedQueued, let active = request {
                    publish(request: active, conversationID: conversationID, error: submissionError, isSubmitting: isActiveSubmitting)
                }
                return
            }
            cancelActiveOnly()
            promoteNextQueuedIfNeeded()
            return
        }
        pendingQueue.removeAll()
        cancelActiveOnly()
    }

    private func cancelActiveOnly() {
        let activeID = activeRequest?.id ?? request?.id
        interactionToken = nil
        interactionTask?.cancel()
        interactionTask = nil
        activeRequest = nil
        activeConversationID = nil
        isActiveSubmitting = false
        continuation?.resume(throwing: CancellationError())
        continuation = nil
        clear(requestID: activeID)
    }

    func submit(
        _ request: HostAgentPermissionRequest,
        conversationID: UUID?,
        isCurrent: () -> Bool,
        send: ([String: Any]) async throws -> Void,
        onSubmissionFailure: (HostAgentPermissionRequest, Error) -> Void
    ) async throws -> HostAgentPermissionDecision {
        var pendingFailure: Error?
        while true {
            guard isCurrent(), !Task.isCancelled else { throw CancellationError() }
            isActiveSubmitting = false
            let decision = try await waitForDecision(request, conversationID: conversationID, onReady: {
                if let pendingFailure { onSubmissionFailure(request, pendingFailure) }
            })
            pendingFailure = nil
            guard isCurrent(), !Task.isCancelled else {
                clear(requestID: request.id)
                throw CancellationError()
            }
            do {
                try await send(Self.decisionPayload(for: request, decision: decision))
                guard isCurrent(), !Task.isCancelled else { throw CancellationError() }
                isActiveSubmitting = false
                clear(requestID: request.id)
                return decision
            } catch {
                isActiveSubmitting = false
                guard isCurrent(), !Task.isCancelled else {
                    clear(requestID: request.id)
                    throw CancellationError()
                }
                if Self.isTerminalPermissionResolutionError(error) {
                    if activeRequest?.id == request.id {
                        activeRequest = nil
                        activeConversationID = nil
                    }
                    publish(request: nil, conversationID: nil, error: error.localizedDescription)
                    throw error
                }
                // Do not expose a retryable failure until the next decision
                // receiver exists. Either callback may synchronously retry.
                pendingFailure = error
                submissionError = error.localizedDescription
            }
        }
    }

    private static func isTerminalPermissionResolutionError(_ error: Error) -> Bool {
        let nsError = error as NSError
        if [404, 409, 410, 422].contains(nsError.code) {
            return true
        }
        let message = error.localizedDescription.lowercased()
        return message.contains("no longer pending")
            || message.contains("already resolved")
            || message.contains("expired")
            || message.contains("not pending")
            || message.contains("http 409")
            || message.contains("(409)")
            || message.contains("status 409")
            || message.contains("http 410")
            || message.contains("(410)")
            || message.contains("http 404")
            || message.contains("(404)")
            || message.contains("http 422")
            || message.contains("(422)")
    }

    func waitForDecision(
        _ request: HostAgentPermissionRequest,
        conversationID: UUID?,
        onReady: () -> Void = {}
    ) async throws -> HostAgentPermissionDecision {
        return try await withCheckedThrowingContinuation { continuation in
            self.continuation?.resume(throwing: CancellationError())
            self.continuation = continuation
            self.isActiveSubmitting = false
            // Rendering can synchronously deliver a decision. Expose the card
            // only after its receiver exists; an early tap must not be lost.
            publish(request: request, conversationID: conversationID, error: submissionError)
            onReady()
        }
    }

    func clear(requestID: String?) {
        guard let requestID else { return }
        if activeRequest?.id == requestID {
            activeRequest = nil
            activeConversationID = nil
        }
        guard request?.id == requestID else { return }
        isActiveSubmitting = false
        publish(request: nil, conversationID: nil, error: nil)
    }

    private func finish(token: UUID) {
        guard interactionToken == token else { return }
        interactionTask = nil
        interactionToken = nil
        activeRequest = nil
        activeConversationID = nil
        isActiveSubmitting = false
        promoteNextQueuedIfNeeded()
    }

    private func promoteNextQueuedIfNeeded() {
        guard request == nil, activeRequest == nil else { return }
        while !pendingQueue.isEmpty {
            let next = pendingQueue.removeFirst()
            guard next.isCurrent() else { continue }
            _ = activate(
                next.request,
                conversationID: next.conversationID,
                isCurrent: next.isCurrent,
                send: next.send,
                onSubmitted: next.onSubmitted,
                onSubmissionFailure: next.onSubmissionFailure
            )
            return
        }
    }

    private func publish(
        request: HostAgentPermissionRequest?,
        conversationID: UUID?,
        error: String?,
        isSubmitting: Bool = false
    ) {
        self.request = request
        self.conversationID = conversationID
        self.submissionError = error
        onStateChange?(State(
            request: request,
            conversationID: conversationID,
            submissionError: error,
            isSubmitting: isSubmitting,
            pendingCount: request == nil ? 0 : 1 + pendingQueue.count
        ))
    }
}

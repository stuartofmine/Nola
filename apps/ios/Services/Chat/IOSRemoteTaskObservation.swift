// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Owns one remote task subscription, its conversation identity, and monotonic cursor.

import Foundation
import Combine

@MainActor
final class IOSRemoteTaskObservation {
    private var task: Task<Void, Never>?
    private var conversationID: String?
    private var hostID: String?
    private var clientID: String?
    private var runGeneration: UInt64?
    @Published private(set) var latestEvent: WebAgentTaskProjectionEvent?
    private var generation: UInt64 = 0
    private(set) var cursor: UInt64 = 0

    func cancel() {
        generation &+= 1
        task?.cancel()
        task = nil
    }

    func start(
        conversationID: String,
        hostID: String,
        clientID: String,
        runGeneration: UInt64,
        operation: @escaping @MainActor (IOSRemoteTaskObservation) async -> Void
    ) {
        let sameOwner = self.conversationID == conversationID && self.hostID == hostID && self.clientID == clientID
        if sameOwner, self.runGeneration == runGeneration, task != nil {
            return
        }
        task?.cancel()
        generation &+= 1
        let observationGeneration = generation
        if !sameOwner {
            cursor = 0
            latestEvent = nil
        }
        self.hostID = hostID
        self.clientID = clientID
        self.runGeneration = runGeneration
        self.conversationID = conversationID
        task = Task { @MainActor [weak self] in
            guard let self else { return }
            await operation(self)
            finish(
                conversationID: conversationID,
                generation: observationGeneration
            )
        }
    }

    func accept(_ event: WebAgentTaskProjectionEvent, hostID: String) {
        guard event.conversationId == conversationID, self.hostID == hostID, event.cursor >= cursor else { return }
        cursor = event.cursor
        if latestEvent?.items != event.items || latestEvent?.projection != event.projection || latestEvent == nil {
            latestEvent = event
        }
    }

    nonisolated static func canRetry(_ error: Error) -> Bool {
        if case IOSRunObservationTransportError.http(let status) = error {
            return [408, 425, 429].contains(status) || (500...599).contains(status)
        }
        guard let network = error as? URLError else { return false }
        // Do not aggressively auto-retry when the host is offline or refuses connections (ECONNREFUSED).
        return [.timedOut, .networkConnectionLost].contains(network.code)
    }

    private func finish(conversationID: String, generation: UInt64) {
        guard self.conversationID == conversationID,
              self.generation == generation else { return }
        task = nil
    }
}

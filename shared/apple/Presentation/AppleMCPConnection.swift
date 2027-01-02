// SPDX-License-Identifier: AGPL-3.0-only
// Checking and signing in to one MCP server, the same way on Mac and iPhone. Each has its own look for it.

import Combine
import SwiftUI

nonisolated extension AppleMCPServerState {
    enum Condition: Sendable { case unknown, available, signInNeeded, unavailable }

    var condition: Condition {
        switch availability {
        case "available": .available
        case "authorization_required": .signInNeeded
        case "unavailable": .unavailable
        // A host before this field had a protocol version only for an open connection.
        default: protocolVersion == nil ? .unknown : .available
        }
    }
    var offers: Int { [tools?.count, resources?.count, resourceTemplates?.count, prompts?.count].compactMap { $0 }.reduce(0, +) }
}

/// What a person started on a connection. How it ended comes back with the state of the server, which Core keeps.
@MainActor final class AppleMCPContact: ObservableObject {
    @Published private var checkedBefore: Int64?
    @Published private(set) var isOpening = false
    @Published private(set) var isInBrowser = false
    @Published private(set) var failure: String?
    private var work: Task<Void, Never>?

    func isBusy(_ state: AppleMCPServerState?) -> Bool { isOpening || checkedBefore == (state?.checkedAtMs ?? 0) }

    func check(_ id: String, _ state: AppleMCPServerState?, core: any AppleApplicationCommandExecutor) {
        start { _ = try core.checkMCPServer(id: id) }
        let before = state?.checkedAtMs ?? 0
        checkedBefore = before
        // Longer than Core waits for a server.
        Task { [weak self] in
            try? await Task.sleep(for: .seconds(90))
            if self?.checkedBefore == before { self?.checkedBefore = nil }
        }
    }

    func signIn(_ id: String, core: any AppleApplicationCommandExecutor, open: @escaping @MainActor @Sendable (URL) -> Bool) {
        start {
            var answer = try core.startMCPSignIn(id: id)
            while answer.address == nil {
                try await Task.sleep(for: .milliseconds(300))
                answer = try core.mcpSignInAddress(id: id)
            }
            guard let url = answer.address.flatMap({ URL(string: $0) }), ["https", "http"].contains(url.scheme ?? "") else { return }
            await self.present(url, open)
        }
        isOpening = true
    }

    func signOut(_ id: String, core: any AppleApplicationCommandExecutor) { start { _ = try core.signOutMCPServer(id: id) } }

    /// The server answered: nobody has to finish anything in the browser any more.
    func met(_ state: AppleMCPServerState?) { if state?.condition != .signInNeeded { isInBrowser = false } }
    func stop() { work?.cancel(); isOpening = false }

    private func present(_ url: URL, _ open: @MainActor @Sendable (URL) -> Bool) { if !Task.isCancelled { isInBrowser = open(url) } }

    private func start(_ action: @escaping @Sendable () async throws -> Void) {
        work?.cancel()
        (failure, checkedBefore, isInBrowser, isOpening) = (nil, nil, false, false)
        work = Task.detached(priority: .userInitiated) { [weak self] in
            var failed: String?
            do { try await action() } catch is CancellationError { return } catch { failed = error.localizedDescription }
            await self?.finished(failed)
        }
    }

    private func finished(_ failed: String?) {
        guard !Task.isCancelled else { return }
        isOpening = false
        if let failed { (failure, checkedBefore) = (failed, nil) }
    }
}

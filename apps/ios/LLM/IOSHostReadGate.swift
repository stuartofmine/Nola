// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Coalesce connection attempts, never authenticated responses. On a cold
/// origin the first automatic read checks reachability for its peers. Writes
/// and interactive commands do not pass through this gate.
actor IOSHostReadGate {
    private static let shared = IOSHostReadGate()
    private let clock = ContinuousClock()

    private struct Origin: Hashable, Sendable {
        let scheme: String
        let host: String
        let port: Int

        nonisolated init(_ url: URL) {
            scheme = url.scheme?.lowercased() ?? ""
            host = url.host?.lowercased() ?? ""
            port = url.port ?? (scheme == "https" ? 443 : 80)
        }
    }

    private enum State {
        case probing(UUID, [AsyncStream<Void>.Continuation])
        case ready(UUID, ContinuousClock.Instant)
        case offline(URLError.Code, ContinuousClock.Instant)
    }

    private var origins: [Origin: State] = [:]

    nonisolated static func offlineCode(_ error: Error) -> URLError.Code? {
        guard let code = (error as? URLError)?.code else { return nil }
        switch code {
        case .cannotConnectToHost, .cannotFindHost, .dnsLookupFailed, .notConnectedToInternet:
            return code
        default:
            return nil
        }
    }

    static func read<Value>(
        from url: URL, retry: Bool = false, automatic: Bool = true, isolation: isolated (any Actor)? = #isolation,
        _ operation: () async throws -> Value
    ) async throws -> Value {
        guard automatic else { return try await operation() }
        let origin = Origin(url)
        let ticket = try await shared.acquire(origin, retry: retry)
        do {
            try Task.checkCancellation()
            let value = try await operation()
            await shared.finish(origin, ticket: ticket, error: nil)
            return value
        } catch {
            await shared.finish(origin, ticket: ticket, error: error)
            throw error
        }
    }

    private func acquire(_ origin: Origin, retry: Bool) async throws -> UUID {
        var mayRetry = retry
        while true {
            try Task.checkCancellation()
            let now = clock.now
            switch origins[origin] {
            case let .ready(ticket, until) where now < until:
                return ticket
            case let .offline(code, until) where now < until && !mayRetry:
                throw URLError(code)
            case let .probing(ticket, waiters):
                let (stream, signal) = AsyncStream<Void>.makeStream()
                origins[origin] = .probing(ticket, waiters + [signal])
                // Cancellation stops only this waiter. Concurrent manual retries
                // join the same probe and respect its outcome.
                mayRetry = false
                for await _ in stream {}
            default:
                origins = origins.filter { _, state in
                    switch state {
                    case .probing: return true
                    case .offline(_, let until), .ready(_, let until): return now < until
                    }
                }
                let ticket = UUID()
                origins[origin] = .probing(ticket, [])
                return ticket
            }
        }
    }

    private func finish(_ origin: Origin, ticket: UUID, error: Error?) {
        let offline = error.flatMap(Self.offlineCode)
        switch origins[origin] {
        case let .probing(active, waiters) where active == ticket:
            defer { for signal in waiters { signal.finish() } }
            if let offline {
                origins[origin] = .offline(offline, clock.now + .seconds(30))
            } else if error == nil {
                origins[origin] = .ready(ticket, clock.now + .seconds(30))
            } else {
                // Cancellation, TLS, authentication and protocol errors are
                // scoped to this request and never declare the computer offline.
                origins[origin] = nil
            }
        case let .ready(active, _) where active == ticket:
            if let offline { origins[origin] = .offline(offline, clock.now + .seconds(30)) }
        default:
            break // A later probe already replaced this group of reads.
        }
    }
}

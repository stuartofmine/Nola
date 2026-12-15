// SPDX-License-Identifier: Apache-2.0
import Foundation

/// The iOS 17 iterator entry point requires a nonisolated conformance. Bind that
/// contract directly to the iterator, rather than an AsyncSequence associated
/// conformance. This does not require a mutable iterator instance to be Sendable.
nonisolated enum IOSHTTPByteIterator {
    static func next<Iterator: AsyncIteratorProtocol & SendableMetatype>(
        _ iterator: inout Iterator
    ) async throws -> UInt8? where Iterator.Element == UInt8 {
        try await iterator.next()
    }
}

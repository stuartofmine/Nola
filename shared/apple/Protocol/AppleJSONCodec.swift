// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Shared JSON codec and ISO-8601 formatting utilities to avoid repeated
//   hot-path JSONDecoder / JSONEncoder / ISO8601DateFormatter allocations across macOS and iOS.

import Foundation

nonisolated enum AppleJSONCodec {
    /// Shared default JSON decoder. Do not mutate its properties.
    static let decoder = JSONDecoder()

    /// Shared default JSON encoder. Do not mutate its properties.
    static let encoder = JSONEncoder()

    /// Shared deterministic JSON encoder with sorted keys and unescaped slashes.
    static let sortedEncoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        return encoder
    }()

    /// Shared deterministic JSON encoder with sorted keys.
    static let sortedKeysEncoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return encoder
    }()

    /// Shared JSON encoder using ISO-8601 date encoding.
    static let iso8601Encoder: JSONEncoder = {
        let encoder = JSONEncoder()
        encoder.dateEncodingStrategy = .iso8601
        return encoder
    }()

    /// Shared JSON decoder using ISO-8601 date decoding.
    static let iso8601Decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }()

    /// Shared JSON decoder that accepts ISO-8601 dates with or without fractional seconds.
    static let flexibleISO8601Decoder: JSONDecoder = {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .custom { decoder in
            let container = try decoder.singleValueContainer()
            let value = try container.decode(String.self)
            if let date = parseISO8601Date(value) { return date }
            throw DecodingError.dataCorruptedError(in: container, debugDescription: "Invalid canonical date")
        }
        return decoder
    }()

    /// Creates a configured ISO-8601 formatter when a Foundation `ISO8601DateFormatter`
    /// instance is explicitly needed.
    static func makeISO8601Formatter(withFractionalSeconds: Bool = false) -> ISO8601DateFormatter {
        let formatter = ISO8601DateFormatter()
        if withFractionalSeconds {
            formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        }
        return formatter
    }

    /// Thread-safe ISO-8601 formatting without allocating an `ISO8601DateFormatter`.
    static func iso8601String(from date: Date = Date()) -> String {
        date.ISO8601Format()
    }

    /// Thread-safe ISO-8601 parsing accepting fractional or whole seconds without allocating an `ISO8601DateFormatter`.
    static func parseISO8601Date(_ value: String) -> Date? {
        if let date = try? Date.ISO8601FormatStyle(includingFractionalSeconds: true).parse(value) {
            return date
        }
        return try? Date.ISO8601FormatStyle(includingFractionalSeconds: false).parse(value)
    }
}

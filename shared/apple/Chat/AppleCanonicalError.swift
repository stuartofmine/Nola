// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared Swift representation of Rust `nola_types::CanonicalError`
//   (`schema_version = 1`) for macOS and iOS thin clients.

import Foundation

nonisolated public enum AppleCanonicalJSONValue: Codable, Equatable, Sendable {
    case null
    case bool(Bool)
    case int(Int64)
    case double(Double)
    case string(String)
    case array([AppleCanonicalJSONValue])
    case object([String: AppleCanonicalJSONValue])

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        if container.decodeNil() {
            self = .null
        } else if let value = try? container.decode(Bool.self) {
            self = .bool(value)
        } else if let value = try? container.decode(Int64.self) {
            self = .int(value)
        } else if let value = try? container.decode(Double.self) {
            self = .double(value)
        } else if let value = try? container.decode(String.self) {
            self = .string(value)
        } else if let value = try? container.decode([AppleCanonicalJSONValue].self) {
            self = .array(value)
        } else if let value = try? container.decode([String: AppleCanonicalJSONValue].self) {
            self = .object(value)
        } else {
            throw DecodingError.dataCorruptedError(
                in: container,
                debugDescription: "Unsupported JSON value"
            )
        }
    }

    public func encode(to encoder: Encoder) throws {
        var container = encoder.singleValueContainer()
        switch self {
        case .null:
            try container.encodeNil()
        case .bool(let value):
            try container.encode(value)
        case .int(let value):
            try container.encode(value)
        case .double(let value):
            try container.encode(value)
        case .string(let value):
            try container.encode(value)
        case .array(let value):
            try container.encode(value)
        case .object(let value):
            try container.encode(value)
        }
    }
}

nonisolated public enum AppleErrorCategory: String, Codable, Equatable, Sendable {
    case validation
    case auth
    case notFound = "not_found"
    case conflict
    case rateLimit = "rate_limit"
    case upstream
    case network
    case cancelled
    case storage
    case `internal` = "internal"
    case unknown

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = (try? container.decode(String.self)) ?? ""
        self = Self(rawValue: raw) ?? .unknown
    }
}

nonisolated public enum AppleRecoveryAction: String, Codable, Equatable, Sendable {
    case none
    case retry
    case editAndRetry = "edit_and_retry"
    case refreshState = "refresh_state"
    case switchModel = "switch_model"
    case configureModel = "configure_model"
    case reauthenticate
    case reconnectHost = "reconnect_host"
    case checkNetwork = "check_network"
    case waitAndRetry = "wait_and_retry"
    case cancelActiveTurn = "cancel_active_turn"
    case unknown

    public init(from decoder: Decoder) throws {
        let container = try decoder.singleValueContainer()
        let raw = (try? container.decode(String.self)) ?? ""
        self = Self(rawValue: raw) ?? .unknown
    }
}

nonisolated public struct AppleCanonicalError: Codable, Equatable, Sendable {
    public let schemaVersion: UInt8
    public let code: String
    public let category: AppleErrorCategory
    public let retryable: Bool
    public let recoveryAction: AppleRecoveryAction
    public let userMessage: String
    public let debugDetail: String?
    public let retryAfterMs: UInt64?
    public let httpStatus: UInt16?
    public let requestId: String?
    public let metadata: [String: AppleCanonicalJSONValue]?

    enum CodingKeys: String, CodingKey {
        case schemaVersion = "schema_version"
        case code
        case category
        case retryable
        case recoveryAction = "recovery_action"
        case userMessage = "user_message"
        case debugDetail = "debug_detail"
        case retryAfterMs = "retry_after_ms"
        case httpStatus = "http_status"
        case requestId = "request_id"
        case metadata
    }

    public init(
        schemaVersion: UInt8 = 1,
        code: String,
        category: AppleErrorCategory,
        retryable: Bool,
        recoveryAction: AppleRecoveryAction,
        userMessage: String,
        debugDetail: String? = nil,
        retryAfterMs: UInt64? = nil,
        httpStatus: UInt16? = nil,
        requestId: String? = nil,
        metadata: [String: AppleCanonicalJSONValue]? = nil
    ) {
        self.schemaVersion = schemaVersion
        self.code = code
        self.category = category
        self.retryable = retryable
        self.recoveryAction = recoveryAction
        self.userMessage = userMessage
        self.debugDetail = debugDetail
        self.retryAfterMs = retryAfterMs
        self.httpStatus = httpStatus
        self.requestId = requestId
        self.metadata = metadata
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.schemaVersion = try c.decodeIfPresent(UInt8.self, forKey: .schemaVersion) ?? 1
        self.code = try c.decode(String.self, forKey: .code)
        self.category = try c.decodeIfPresent(AppleErrorCategory.self, forKey: .category) ?? .unknown
        self.retryable = try c.decodeIfPresent(Bool.self, forKey: .retryable) ?? false
        self.recoveryAction = try c.decodeIfPresent(AppleRecoveryAction.self, forKey: .recoveryAction) ?? .unknown
        self.userMessage = try c.decode(String.self, forKey: .userMessage)
        self.debugDetail = try c.decodeIfPresent(String.self, forKey: .debugDetail)
        self.retryAfterMs = try c.decodeIfPresent(UInt64.self, forKey: .retryAfterMs)
        self.httpStatus = try c.decodeIfPresent(UInt16.self, forKey: .httpStatus)
        self.requestId = try c.decodeIfPresent(String.self, forKey: .requestId)
        self.metadata = try c.decodeIfPresent([String: AppleCanonicalJSONValue].self, forKey: .metadata)
    }

    /// Decode a canonical error from a JSON error response payload.
    /// Checks `error_detail` first, then a structured `error` object, and finally
    /// a direct top-level `AppleCanonicalError`, returning `nil` on non-canonical payloads.
    public static func decodeFromErrorPayload(_ data: Data) -> AppleCanonicalError? {
        guard !data.isEmpty else { return nil }
        let decoder = JSONDecoder()

        struct ErrorDetailEnvelope: Decodable {
            let errorDetail: AppleCanonicalError?
            enum CodingKeys: String, CodingKey {
                case errorDetail = "error_detail"
            }
        }
        if let envelope = try? decoder.decode(ErrorDetailEnvelope.self, from: data),
           let detail = envelope.errorDetail {
            return detail
        }

        struct ErrorObjectEnvelope: Decodable {
            let error: AppleCanonicalError?
        }
        if let envelope = try? decoder.decode(ErrorObjectEnvelope.self, from: data),
           let detail = envelope.error {
            return detail
        }

        if let direct = try? decoder.decode(AppleCanonicalError.self, from: data) {
            return direct
        }

        return nil
    }
}

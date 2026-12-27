// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Shared Apple boundary for Core's data-source resolution ABI.
// - Boundary: Each app owns protected-data access and I/O; Core owns deterministic resolution.

import Foundation
#if canImport(NolaCore)
import NolaCore
#endif

public nonisolated struct AppleCoreDataSourceResolutionInput: Encodable, Sendable {
    public let schemaVersion: UInt32
    public let sourceID: String
    public let policy: String
    public let conversationOverride: Bool?
    public let contract: [String: AppleCoreScalarJSON]?
    public let now: String?

    public init(
        sourceID: String,
        policy: String,
        conversationOverride: Bool?,
        contract: [String: AppleCoreScalarJSON]?,
        now: String? = nil
    ) {
        self.schemaVersion = 1
        self.sourceID = sourceID
        self.policy = policy
        self.conversationOverride = conversationOverride
        self.contract = contract
        self.now = now
    }

    enum CodingKeys: String, CodingKey {
        case schemaVersion, policy, contract, now
        case sourceID = "sourceId"
        case conversationOverride
    }
}

public nonisolated indirect enum AppleCoreScalarJSON: Codable, Equatable, Sendable {
    case object([String: Self])
    case array([Self])
    case string(String)
    case number(Double)
    case bool(Bool)
    case null

    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer()
        if value.decodeNil() { self = .null }
        else if let decoded = try? value.decode(Bool.self) { self = .bool(decoded) }
        else if let decoded = try? value.decode(Double.self) { self = .number(decoded) }
        else if let decoded = try? value.decode(String.self) { self = .string(decoded) }
        else if let decoded = try? value.decode([Self].self) { self = .array(decoded) }
        else { self = .object(try value.decode([String: Self].self)) }
    }

    public func encode(to encoder: Encoder) throws {
        var value = encoder.singleValueContainer()
        switch self {
        case .object(let decoded): try value.encode(decoded)
        case .array(let decoded): try value.encode(decoded)
        case .string(let decoded): try value.encode(decoded)
        case .number(let decoded): try value.encode(decoded)
        case .bool(let decoded): try value.encode(decoded)
        case .null: try value.encodeNil()
        }
    }
}

public nonisolated struct AppleCoreDataSourceResolution: Decodable, Equatable, Sendable {
    public let schemaVersion: UInt32
    public let enabled: Bool
    public let usable: Bool
    public let shouldRequestConsent: Bool
    public let shouldRefresh: Bool
    public let reason: String
}

public nonisolated enum AppleCoreDataSourceResolver {
    public static var isAvailable: Bool {
#if canImport(NolaCore)
        nola_core_data_source_abi_version() == 1
#else
        false
#endif
    }

    public static func resolve(
        _ input: AppleCoreDataSourceResolutionInput
    ) -> AppleCoreDataSourceResolution? {
#if canImport(NolaCore)
        guard isAvailable, let data = try? JSONEncoder().encode(input) else { return nil }
        let pointer = data.withUnsafeBytes { bytes in
            nola_core_data_source_resolve(bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
        guard let pointer else { return nil }
        defer { nola_core_free_c_string(pointer) }
        guard let raw = String(validatingCString: pointer) else { return nil }
        return try? JSONDecoder().decode(AppleCoreDataSourceResolution.self, from: Data(raw.utf8))
#else
        return nil
#endif
    }
}

nonisolated protocol AppleSourceRecipe {
    var coreMethod: String { get }
    var operationID: String { get }
    var configurationKeys: [String] { get }
    var outputSchemaJSON: String { get }
}

nonisolated protocol AppleSourceContract {
    associatedtype Recipe: AppleSourceRecipe
    var coreSourceID: String { get }
    var coreValidationState: String { get }
    var connectorID: String { get }
    var connectorVersion: Int { get }
    var readerDescription: String { get }
    var readRecipe: Recipe? { get }
    var schemaFields: [String] { get }
    var redactedSample: String { get }
    var recordCount: Int { get }
    var maximumAgeMinutes: Int { get }
    var validatedAt: Date { get }
    var observedAt: Date? { get }
}

nonisolated extension AppleSourceContract {
    var coreUsable: Bool {
        AppleCoreDataSourceResolver.resolve(.init(
            sourceID: coreSourceID, policy: "defaultEnabled", conversationOverride: nil,
            contract: coreContractJSON
        ))?.usable == true
    }

    nonisolated var coreContractJSON: [String: AppleCoreScalarJSON] {
        let outputSchema = readRecipe
            .flatMap { $0.outputSchemaJSON.data(using: .utf8) }
            .flatMap { try? JSONDecoder().decode(AppleCoreScalarJSON.self, from: $0) }
            ?? .null
        let recipe: AppleCoreScalarJSON = readRecipe.map {
            .object([
                "method": .string($0.coreMethod),
                "operationId": .string($0.operationID),
                "configurationKeys": .array($0.configurationKeys.map(AppleCoreScalarJSON.string)),
                "outputSchema": outputSchema
            ])
        } ?? .object([:])
        return [
            "sourceId": .string(coreSourceID),
            "connectorId": .string(connectorID),
            "connectorVersion": .number(Double(connectorVersion)),
            "readerDescription": .string(readerDescription),
            "readRecipe": recipe,
            "schemaFields": .array(schemaFields.map(AppleCoreScalarJSON.string)),
            "redactedSample": .string(redactedSample),
            "recordCount": .number(Double(recordCount)),
            "maximumAgeMinutes": .number(Double(maximumAgeMinutes)),
            "validationState": .string(coreValidationState),
            "validatedAt": .string(Self.coreDateString(validatedAt)),
            "observedAt": observedAt.map { .string(Self.coreDateString($0)) } ?? .null
        ]
    }

    private static func coreDateString(_ date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter.string(from: date)
    }
}

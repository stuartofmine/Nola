// SPDX-License-Identifier: AGPL-3.0-only

import Foundation

/// Authenticated execution-Host facts. The client never derives these from settings
/// or recomputes the remote Host's policy using its own platform catalog.
private nonisolated struct AppleHostToolPlanKey: CodingKey {
    let stringValue: String
    let intValue: Int? = nil
    init(_ value: String) { stringValue = value }
    init?(stringValue: String) { self.init(stringValue) }
    init?(intValue: Int) { return nil }
}

private nonisolated func appleHostToolPlanFields(_ decoder: Decoder, _ fields: Set<String>) throws -> KeyedDecodingContainer<AppleHostToolPlanKey> {
    let container = try decoder.container(keyedBy: AppleHostToolPlanKey.self)
    guard Set(container.allKeys.map(\.stringValue)) == fields else {
        throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Unexpected Host tool plan fields"))
    }
    return container
}

nonisolated struct AppleRemoteHostToolPlan<JSON: Codable & Equatable & Sendable>: Decodable, Sendable {
    struct Reference: Codable, Sendable {
        let manifest_id: String
        let host_id: String
        let client_id: String
        let session_id: String
        let catalog_revision: String

        init(from decoder: Decoder) throws {
            let fields = try appleHostToolPlanFields(decoder, ["manifest_id", "host_id", "client_id", "session_id", "catalog_revision"])
            manifest_id = try fields.decode(String.self, forKey: .init("manifest_id"))
            host_id = try fields.decode(String.self, forKey: .init("host_id"))
            client_id = try fields.decode(String.self, forKey: .init("client_id"))
            session_id = try fields.decode(String.self, forKey: .init("session_id"))
            catalog_revision = try fields.decode(String.self, forKey: .init("catalog_revision"))
        }
    }
    struct Tool: Decodable, Sendable {
        let tool_id: String
        let route: String
        let schema: JSON

        init(from decoder: Decoder) throws {
            let fields = try appleHostToolPlanFields(decoder, ["tool_id", "route", "schema"])
            tool_id = try fields.decode(String.self, forKey: .init("tool_id"))
            route = try fields.decode(String.self, forKey: .init("route"))
            schema = try fields.decode(JSON.self, forKey: .init("schema"))
        }
    }
    let schema_version: Int
    let reference: Reference
    let issued_at_ms: Int64
    let expires_at_ms: Int64
    let tools: [Tool]

    init(from decoder: Decoder) throws {
        let fields = try appleHostToolPlanFields(decoder, ["schema_version", "reference", "issued_at_ms", "expires_at_ms", "tools"])
        schema_version = try fields.decode(Int.self, forKey: .init("schema_version"))
        reference = try fields.decode(Reference.self, forKey: .init("reference"))
        issued_at_ms = try fields.decode(Int64.self, forKey: .init("issued_at_ms"))
        expires_at_ms = try fields.decode(Int64.self, forKey: .init("expires_at_ms"))
        tools = try fields.decode([Tool].self, forKey: .init("tools"))
    }

    #if os(macOS)
    struct PermissionEvidence: Decodable {
        let catalog_revision: UInt64
        let tool: Tool
        init(from decoder: Decoder) throws {
            let fields = try appleHostToolPlanFields(decoder, ["catalog_revision", "tool"])
            catalog_revision = try fields.decode(UInt64.self, forKey: .init("catalog_revision"))
            tool = try fields.decode(Tool.self, forKey: .init("tool"))
        }
    }
    #endif

    // Host admission owns freshness; client clocks only validate structural bounds.
    func validate(
        hostID: String,
        clientID: String,
        sessionID: String,
        invalidPlan: Error,
        invalidSchema: Error
    ) throws {
        let validIdentity: (String) -> Bool = {
            !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && $0.utf8.count <= 512
                && !$0.unicodeScalars.contains(where: { $0.value <= 0x1f || (0x7f...0x9f).contains($0.value) })
        }
        guard [hostID, clientID, sessionID, reference.manifest_id].allSatisfy(validIdentity),
              schema_version == 1, reference.host_id == hostID, reference.client_id == clientID,
              reference.session_id == sessionID,
              reference.catalog_revision.utf8.count == 64,
              reference.catalog_revision.utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }),
              issued_at_ms > 0, expires_at_ms > issued_at_ms, expires_at_ms <= 9_007_199_254_740_991,
              expires_at_ms - issued_at_ms <= 300_000,
              Set(tools.map(\.tool_id)).count == tools.count else {
            throw invalidPlan
        }
        for tool in tools {
            let data = try JSONEncoder().encode(tool.schema)
            guard validIdentity(tool.tool_id), tool.route == "agent_host",
                  let envelope = try JSONSerialization.jsonObject(with: data) as? [String: Any],
                  envelope["type"] as? String == "function",
                  let function = envelope["function"] as? [String: Any],
                  function["name"] as? String == tool.tool_id,
                  function["parameters"] is [String: Any] else {
                throw invalidSchema
            }
        }
    }

    var referenceObject: [String: Any] {
        ["manifest_id": reference.manifest_id, "host_id": reference.host_id,
         "client_id": reference.client_id, "session_id": reference.session_id,
         "catalog_revision": reference.catalog_revision]
    }
}

#if os(macOS)
extension AppleRemoteHostToolPlan.Reference: Equatable {}
extension AppleRemoteHostToolPlan.Tool: Encodable, Equatable {}
extension AppleRemoteHostToolPlan: Encodable, Equatable {}
#endif

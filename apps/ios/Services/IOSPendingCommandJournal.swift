// SPDX-License-Identifier: AGPL-3.0-only
// Transport intent only. Execution truth and retirement authority live in Application receipts.
import Foundation
import Darwin

/// Transport ordering only, not authorization. Every path below names an exact
/// current Application command schema. Unknown/cross-domain writes stay global.
nonisolated enum IOSPendingCommandOwner: Equatable {
    case global
    case conversation(String)
    case run(String)

    case journalSnapshot(String)

    static func decode(_ envelope: [String: Any]) throws -> Self {
        guard let command = envelope["command"] as? [String: Any],
              let type = command["type"] as? String,
              let arguments = command["arguments"] as? [String: Any] else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        guard let paths = AppleCommandContract.ownerPaths[type] else { return .global }
        // Missing optional owners must serialize globally. Never invent an ID.
        guard let value = paths.lazy.compactMap({ AppleCommandContract.value(at: $0, in: arguments) }).first
        else { return .global }
        guard let id = value as? String, !id.isEmpty, id.count <= 512,
              id.trimmingCharacters(in: .whitespacesAndNewlines) == id,
              !id.unicodeScalars.contains(where: CharacterSet.controlCharacters.contains) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        if AppleCommandContract.runOwners.contains(type) { return .run(id) }
        if AppleCommandContract.snapshotOwners.contains(type) { return .journalSnapshot(id) }
        return .conversation(id)
    }

    static func blockingRequest(for envelope: [String: Any], pending: [String: [String: Any]],
                                resolve: (Self) throws -> Self) throws -> String? {
        let target = try resolve(decode(envelope))
        for id in pending.keys.sorted() {
            let owner = try resolve(decode(pending[id]!))
            if target == .global || owner == .global || target == owner { return id }
        }
        return nil
    }
    static func validateJournalOwners(_ pending: [String: [String: Any]]) throws {
        var owners: [Self] = []
        for envelope in pending.values {
            let owner = try decode(envelope)
            guard !owners.contains(owner), !(owner == .global && !owners.isEmpty),
                  !owners.contains(.global) else { throw IOSApplicationRuntimeError.invalidResponse }
            owners.append(owner)
        }
    }

}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Typed macOS boundary for Core's managed-resource access ABI.
// - Boundary: This contract governs metadata/content visibility and editing only; it never authorizes execution.

import Foundation

nonisolated extension AgentCoreResourceAccess {
    static func evaluate(
        resourceID: String,
        kind: AgentCoreResourceKind,
        ownerID: String? = nil,
        revision: UInt64 = 1,
        permission: AgentCoreResourcePermission,
        defaults: UserDefaults = .standard
    ) -> AgentCoreResourceAccessDecision? {
        let actor = localPrincipal(defaults: defaults)
        let resource = AgentCoreManagedResourceIdentity(
            kind: kind,
            resourceID: resourceID,
            owner: .init(kind: actor.kind, id: ownerID ?? actor.id),
            revision: max(1, revision),
            contentDigest: contentDigest(from: resourceID)
        )
        return evaluate(resource: resource, permission: permission, grants: [], actor: actor, defaults: defaults)
    }

    private static func contentDigest(from itemID: String) -> String? {
        guard let marker = itemID.range(of: "#sha256=", options: .backwards) else { return nil }
        let digest = String(itemID[marker.upperBound...]).lowercased()
        guard digest.count == 64, digest.allSatisfy(\.isHexDigit) else { return nil }
        return "sha256:\(digest)"
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// The same versioned setup exported by the desktop app and `nola server`.
/// Pasting fills a draft; authentication and identity verification still follow.
nonisolated struct AppleHostConnectionSetup: Sendable {
    let origin: URL
    let hostID: String
    let accessToken: String

    static func decode(_ text: String) -> Self? {
        struct Payload: Decodable {
            let type: String
            let protocol_version: Int
            let origin: URL
            let host_id: String
            let access_token: String
        }
        guard text.utf8.count <= 32_768, let data = text.data(using: .utf8),
              let value = try? JSONDecoder().decode(Payload.self, from: data),
              ["nola.server.connection", "server.started"].contains(value.type),
              value.protocol_version == 1, MobileHostTransportPolicy.allows(value.origin),
              value.origin.query == nil, value.origin.fragment == nil,
              value.origin.path.isEmpty || value.origin.path == "/",
              !value.host_id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              !value.access_token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
        return Self(origin: value.origin, hostID: value.host_id.trimmingCharacters(in: .whitespacesAndNewlines),
                    accessToken: value.access_token.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    static func isRelayPairingURL(_ raw: String) -> Bool {
        extractRelayRoomID(raw) != nil
    }

    static func extractRelayRoomID(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let hashIdx = trimmed.firstIndex(of: "#") else { return nil }
        let fragment = String(trimmed[trimmed.index(after: hashIdx)...])
        var params: [String: String] = [:]
        for part in fragment.split(separator: "&") {
            let kv = part.split(separator: "=", maxSplits: 1)
            if kv.count == 2 {
                params[String(kv[0])] = String(kv[1])
            }
        }
        guard params["v"] == "1",
              let room = params["r"], !room.isEmpty,
              let ct = params["ct"], !ct.isEmpty,
              let psk = params["psk"], !psk.isEmpty else {
            return nil
        }
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: "-_"))
        guard room.unicodeScalars.allSatisfy({ allowed.contains($0) }) else { return nil }
        return room
    }

    static func relayLogicalOrigin(roomID: String) -> URL? {
        let clean = roomID.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !clean.isEmpty else { return nil }
        return URL(string: "http://relay-\(clean).localhost")
    }

    static func isRelayLogicalOrigin(_ url: URL) -> Bool {
        guard let host = url.host?.lowercased() else { return false }
        return host.hasPrefix("relay-") && host.hasSuffix(".localhost")
    }

    static func endpoint(_ raw: String) -> URL? {
        guard let url = URL(string: raw.trimmingCharacters(in: .whitespacesAndNewlines)),
              let components = URLComponents(url: url, resolvingAgainstBaseURL: false),
              ["http", "https"].contains(components.scheme?.lowercased() ?? ""),
              components.host?.isEmpty == false,
              components.user == nil, components.password == nil,
              components.query == nil, components.fragment == nil,
              components.port.map({ (1...65535).contains($0) }) ?? true else { return nil }
        return url
    }

    static func sameEndpoint(_ url: URL, _ approved: URL) -> Bool {
        guard sameOrigin(url, approved) else { return false }
        // Hosts currently use root origins. Preserve path identity for any
        // previously configured routed endpoint instead of broadening trust.
        func path(_ value: URL) -> String {
            var result = URLComponents(url: value, resolvingAgainstBaseURL: false)?.percentEncodedPath ?? value.path
            while result.last == "/" { result.removeLast() }
            return result
        }
        return path(url) == path(approved)
    }

    static func sameOrigin(_ first: URL, _ second: URL) -> Bool {
        guard ["http", "https"].contains(first.scheme?.lowercased() ?? ""),
              first.host?.isEmpty == false, second.host?.isEmpty == false else { return false }
        func port(_ url: URL) -> Int? { url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80) }
        return first.scheme?.lowercased() == second.scheme?.lowercased()
            && first.host?.lowercased() == second.host?.lowercased() && port(first) == port(second)
    }
}

nonisolated enum MobileHostTransportPolicy {
    static func allows(_ url: URL) -> Bool {
        guard url.user == nil,
              let scheme = url.scheme?.lowercased(),
              let host = url.host?.trimmingCharacters(in: CharacterSet(charactersIn: "[]")).lowercased(),
              !host.isEmpty else {
            return false
        }
        if scheme == "https" { return true }
        guard scheme == "http" else { return false }
        return isLocalHost(host)
    }

    private static func isLocalHost(_ host: String) -> Bool {
        if host == "localhost" || host == "localhost.localdomain" || host.hasSuffix(".localhost") {
            return true
        }
        if host == "::1" || host == "0:0:0:0:0:0:0:1" || host.hasSuffix(".local") || host.hasSuffix(".ts.net") {
            return true
        }
        if host.contains(":"), isPrivateIPv6(host) {
            return true
        }
        let labels = host.split(separator: ".", omittingEmptySubsequences: false)
        guard labels.count == 4 else { return false }
        let parts = labels.compactMap { Int($0) }
        guard parts.count == 4, parts.allSatisfy({ (0...255).contains($0) }) else {
            return false
        }
        return parts[0] == 10
            || parts[0] == 127
            || (parts[0] == 100 && (64...127).contains(parts[1]))
            || (parts[0] == 172 && (16...31).contains(parts[1]))
            || (parts[0] == 192 && parts[1] == 168)
            || (parts[0] == 169 && parts[1] == 254)
    }

    private static func isPrivateIPv6(_ host: String) -> Bool {
        let first = host.split(separator: ":", omittingEmptySubsequences: false).first.map(String.init) ?? ""
        guard let firstGroup = Int(first, radix: 16) else { return false }
        return (0xfc00...0xfdff).contains(firstGroup)
            || (0xfe80...0xfebf).contains(firstGroup)
    }
}

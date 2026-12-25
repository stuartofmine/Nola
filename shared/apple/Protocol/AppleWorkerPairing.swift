// SPDX-License-Identifier: Apache-2.0
// Invitations are held by the visible pairing sheet. The host owns enrollment,
// expiry and revocation. Neither the pairing code nor a worker token is saved here.

import Foundation
import Network
import Observation

nonisolated struct AppleWorkerTarget: Equatable, Sendable {
    var os = "windows"
    var modelSource = "host"
    var capability = "default"
    var name = ""

    var platform: String {
        switch os {
        case "windows": "Windows"
        case "macos": "macOS"
        case "linux": "Linux"
        default: os
        }
    }

    var instructions: String {
        switch os {
        case "windows": "pairGuideWindows"
        case "macos": "pairGuideMac"
        default: "pairGuideLinux"
        }
    }
}

nonisolated struct AppleWorkerAccess: Decodable, Equatable, Identifiable, Sendable {
    let token_id: String
    let node_id: String
    let os: String
    let source: String
    let bound: Bool

    var id: String { token_id }

    var isValid: Bool {
        !node_id.isEmpty && !id.isEmpty && id.utf8.count <= 128
            && id.utf8.allSatisfy { (48...57).contains($0) || (65...90).contains($0) || (97...122).contains($0) || $0 == 45 || $0 == 95 }
            && ["host", "worker", "delegated"].contains(source)
    }
}

nonisolated struct AppleWorkerInvitation: Identifiable, Sendable {
    let access: AppleWorkerAccess
    var id: String { access.id }
    let target: AppleWorkerTarget
    let address: String
    let code: String
    let fingerprint: String
    let deadline: Date
}

nonisolated enum AppleWorkerPairingAPI {
    private struct Listing: Decodable {
        let ok: Bool
        let pairings: [AppleWorkerAccess]
    }

    private struct Receipt: Decodable {
        let ok: Bool
    }

    private struct Issue: Decodable {
        struct Record: Decodable {
            let token_id: String
            let node_id: String
            let os: String
            let secure_source: String
            let allowed_caps: [String]
        }

        struct Listener: Decodable {
            let host: String?
            let port: UInt16
            let fingerprint: String
        }

        let ok: Bool
        let record: Record
        let code: String
        let tls: Listener
    }

    static func list(_ client: AppleRemoteHostEndpoint) async throws -> [AppleWorkerAccess] {
        let data = try await AppleRemoteHostHTTP.sendDecodable(
            Listing.self, endpoint: client, url: client.url(path: "verify/tokens"), timeout: 12
        )
        guard data.ok, data.pairings.allSatisfy(\.isValid),
              Set(data.pairings.map(\.id)).count == data.pairings.count else { throw URLError(.badServerResponse) }
        return data.pairings
    }

    static func issue(_ client: AppleRemoteHostEndpoint, target: AppleWorkerTarget) async throws -> AppleWorkerInvitation {
        let deadline = Date.now.addingTimeInterval(300)
        let data = try await AppleRemoteHostHTTP.sendDecodable(
            Issue.self, endpoint: client, url: client.url(path: "verify/tokens"), method: "POST", timeout: 20,
            jsonBody: [
                "pairing_method": "code_v1", "runner_protocol": target.modelSource == "delegated" ? 3 : 2,
                "model_source": target.modelSource, "node_id": target.name, "os": target.os, "allowed_caps": [target.capability]
            ], encryptBody: true
        )
        let access = AppleWorkerAccess(
            token_id: data.record.token_id, node_id: data.record.node_id, os: data.record.os,
            source: data.record.secure_source, bound: false
        )
        guard data.ok, access.isValid, deadline > .now, data.record.node_id == target.name,
              data.record.os == target.os, data.record.secure_source == target.modelSource,
              data.record.allowed_caps == [target.capability], data.code.utf8.count == 8,
              data.code.utf8.allSatisfy({ (48...57).contains($0) }), data.tls.port > 0,
              data.tls.fingerprint.count == 64, data.tls.fingerprint.allSatisfy(\.isHexDigit),
              var host = data.tls.host ?? client.baseURL.host, !host.isEmpty else {
            throw URLError(.badServerResponse)
        }
        if host == "localhost" { host = "127.0.0.1" }
        if host.hasPrefix("["), host.hasSuffix("]") { host = String(host.dropFirst().dropLast()) }
        if IPv6Address(host) != nil && host.allSatisfy({ $0.isHexDigit || $0 == ":" || $0 == "." }) {
            host = "[\(host)]"
        } else if IPv4Address(host) == nil {
            throw URLError(.badServerResponse)
        }
        return AppleWorkerInvitation(
            access: access, target: target, address: "\(host):\(data.tls.port)",
            code: data.code, fingerprint: data.tls.fingerprint, deadline: deadline
        )
    }

    static func revoke(_ client: AppleRemoteHostEndpoint, entry: AppleWorkerAccess) async throws {
        guard entry.isValid else { throw URLError(.badURL) }
        let receipt = try await AppleRemoteHostHTTP.sendDecodable(
            Receipt.self, endpoint: client, url: client.url(path: "verify/tokens/\(entry.id)/revoke"),
            method: "POST", timeout: 15, jsonBody: [:], encryptBody: true
        )
        guard receipt.ok else { throw URLError(.badServerResponse) }
    }
}

@MainActor
@Observable
final class AppleWorkerPairing {
    private let client: AppleRemoteHostEndpoint
    private var generation = 0
    private(set) var entries: [AppleWorkerAccess] = []
    private(set) var invitation: AppleWorkerInvitation?
    private(set) var connectedName = ""
    private(set) var expired = false
    private(set) var mutating = false
    private(set) var checking = false
    private(set) var loaded = false
    private(set) var readFailed = false
    private(set) var actionFailed = false
    var draft = AppleWorkerTarget()

    init(client: AppleRemoteHostEndpoint) {
        self.client = client
    }

    var target: AppleWorkerTarget {
        var value = draft
        value.name = value.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.name.isEmpty {
            if let invitation, invitation.target.os == value.os { value.name = invitation.target.name }
            else {
                let taken = Set(entries.map(\.node_id))
                var n = 1
                while taken.contains("\(value.os)-\(n)") { n += 1 }
                value.name = "\(value.os)-\(n)"
            }
        }
        return value
    }

    var nameInUse: Bool {
        let name = target.name
        return entries.contains { $0.bound && $0.node_id == name }
    }

    func refresh() async {
        guard !mutating, !checking else { return }
        checking = true
        let current = generation
        defer { if current == generation { checking = false } }
        do {
            let next = try await AppleWorkerPairingAPI.list(client)
            guard !Task.isCancelled, current == generation else { return }
            if entries != next { entries = next }
            loaded = true
            readFailed = false
            if let invitation {
                let match = entries.first { $0.id == invitation.id }
                if match?.bound == true {
                    connectedName = invitation.target.name
                    if target == invitation.target { draft.name = "" }
                    self.invitation = nil
                } else if match == nil || invitation.deadline <= .now {
                    expired = true
                    self.invitation = nil
                }
            }
        } catch {
            if !Task.isCancelled, generation == current { readFailed = true }
        }
    }

    func issue() async {
        guard !mutating, loaded, !readFailed, !nameInUse else { return }
        let request = target
        await change {
            let invite = try await AppleWorkerPairingAPI.issue(client, target: request)
            return { [self] in
                let previous = invitation?.id
                entries.removeAll { $0.id == previous || $0.id == invite.id }
                entries.insert(invite.access, at: 0)
                invitation = invite
                connectedName = ""
                expired = false
            }
        }
    }

    func revoke(_ entry: AppleWorkerAccess) async {
        guard !mutating else { return }
        guard entries.contains(entry), !readFailed else { actionFailed = true; return }
        await change {
            try await AppleWorkerPairingAPI.revoke(client, entry: entry)
            return { [self] in
                entries.removeAll { $0.id == entry.id }
                if invitation?.id == entry.id { invitation = nil }
                if connectedName == entry.node_id { connectedName = "" }
            }
        }
    }

    private func change(_ perform: () async throws -> () -> Void) async {
        generation += 1
        let current = generation
        checking = false
        mutating = true
        actionFailed = false
        do {
            let update = try await perform()
            guard current == generation else { return }
            update()
        } catch {
            guard current == generation else { return }
            actionFailed = true
        }
        mutating = false
        await refresh()
    }

    func clear() {
        generation += 1
        checking = false
        mutating = false
        invitation = nil
        connectedName = ""
        expired = false
    }
}

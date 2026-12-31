// SPDX-License-Identifier: AGPL-3.0-only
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
    let workerCommand: String
    let localOnly: Bool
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
        let expires_at_sec: TimeInterval?
        let local_only: Bool?
        let worker_command: String?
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
        let fallbackDeadline = Date.now.addingTimeInterval(300)
        let data = try await AppleRemoteHostHTTP.sendDecodable(
            Issue.self, endpoint: client, url: client.url(path: "verify/tokens"), method: "POST", timeout: 20,
            jsonBody: [
                "pairing_method": "code_v1", "runner_protocol": target.modelSource == "delegated" ? 3 : 2,
                "model_source": target.modelSource, "node_id": target.name, "os": target.os, "allowed_caps": [target.capability]
            ], encryptBody: true
        )
        let deadline = data.expires_at_sec.map { Date(timeIntervalSince1970: $0) } ?? fallbackDeadline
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
        let resolvedAddress = "\(host):\(data.tls.port)"
        let localOnly = (data.local_only == true)
            || resolvedAddress.hasPrefix("127.") || resolvedAddress.hasPrefix("[::1]:")
            || resolvedAddress.hasPrefix("0.0.0.0:") || resolvedAddress.hasPrefix("[::]:")
        let command = data.worker_command ?? "nola worker --pair \(resolvedAddress) --model-source \(target.modelSource)"
        return AppleWorkerInvitation(
            access: access, target: target, address: resolvedAddress,
            code: data.code, fingerprint: data.tls.fingerprint, deadline: deadline,
            workerCommand: command, localOnly: localOnly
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

nonisolated struct AppleRelayDevice: Decodable, Equatable, Identifiable, Sendable {
    let device_id: String
    let role: String
    let label: String
    let bound: Bool
    let worker_node_id: String?
    let exp_sec: TimeInterval
    var id: String { device_id }
    var expired: Bool { exp_sec <= Date.now.timeIntervalSince1970 }

    var shortMobileID: String? {
        guard role == "mobile", label == "mobile-" + device_id.dropFirst(4) else { return nil }
        return String(device_id.suffix(6)).uppercased()
    }
}

nonisolated struct AppleWorkerRelayInvitation: Equatable, Sendable {
    let deviceID: String
    let nodeID: String
    let os: String
    let posixCommand: String
    let powershellCommand: String
    let deadline: Date
    let target: AppleWorkerTarget
}

@MainActor
@Observable
final class AppleWorkerPairing {
    private let client: AppleRemoteHostEndpoint
    private let relayClient: AppleRemoteHostEndpoint
    private var generation = 0
    private(set) var entries: [AppleWorkerAccess] = []
    private var relayNames: Set<String> = []
    private enum Receipt {
        case lan(tokenID: String)
        case relay(deviceID: String, name: String)
    }
    private var receipt: Receipt?
    private(set) var invitation: AppleWorkerInvitation?
    private(set) var relayInvitation: AppleWorkerRelayInvitation?
    var connectedName: String {
        switch receipt {
        case .lan(let id):
            return readFailed ? "" : entries.first { $0.id == id && $0.bound }?.node_id ?? ""
        case .relay(_, let name): return name
        case nil: return ""
        }
    }
    private(set) var expired = false
    private(set) var mutating = false
    private(set) var checking = false
    private(set) var loaded = false
    private(set) var readFailed = false
    private(set) var actionFailed = false
    var draft = AppleWorkerTarget()

    init(client: AppleRemoteHostEndpoint, relayClient: AppleRemoteHostEndpoint? = nil) {
        self.client = client
        self.relayClient = relayClient ?? client
    }

    var target: AppleWorkerTarget {
        var value = draft
        value.name = value.name.trimmingCharacters(in: .whitespacesAndNewlines)
        if value.name.isEmpty {
            if let invitation, invitation.target.os == value.os { value.name = invitation.target.name }
            else {
                if let relayInvitation, relayInvitation.target.os == value.os {
                    value.name = relayInvitation.target.name
                    return value
                }
                let taken = Set(entries.map(\.node_id)).union(relayNames)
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
            || (relayNames.contains(name) && relayInvitation?.nodeID != name)
    }

    func canShareLAN(_ tokenID: String) -> Bool {
        guard !readFailed, let invitation, invitation.id == tokenID, invitation.deadline > .now else { return false }
        return entries.contains { $0.id == tokenID && !$0.bound }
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
            if case .lan(let id) = receipt, !next.contains(where: { $0.id == id && $0.bound }) {
                receipt = nil
            }
            if let invitation {
                let match = entries.first { $0.id == invitation.id }
                if match?.bound == true {
                    receipt = .lan(tokenID: invitation.id)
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
                receipt = nil
                expired = false
            }
        }
    }

    func issueRelay() async {
        guard !mutating, !nameInUse else { return }
        let request = target
        await change {
            struct RelayPairReply: Decodable, Sendable {
                let ok: Bool
                let role: String
                let device_id: String
                let worker_node_id: String
                let worker_os: String
                let worker_model_source: String
                let worker_caps: [String]
                let worker_posix_command: String
                let worker_powershell_command: String
                let expires_at_sec: TimeInterval
            }
            let payload: [String: Any] = [
                "role": "worker",
                "os": request.os,
                "label": request.name,
                "node_id": request.name,
                "allowed_caps": [request.capability],
                "model_source": request.modelSource,
                "auto_enable": true,
            ]
            let reply = try await AppleRemoteHostHTTP.sendDecodable(
                RelayPairReply.self,
                endpoint: relayClient,
                url: relayClient.url(path: "relay/pairings", useMobilePrefix: false),
                method: "POST",
                timeout: 15,
                jsonBody: payload,
                encryptBody: true
            )
            let deadline = Date(timeIntervalSince1970: reply.expires_at_sec)
            guard reply.ok, reply.role == "worker", !reply.device_id.isEmpty,
                  reply.worker_node_id == request.name, reply.worker_os == request.os,
                  reply.worker_model_source == request.modelSource,
                  reply.worker_caps == [request.capability],
                  !reply.worker_posix_command.isEmpty, !reply.worker_powershell_command.isEmpty,
                  deadline > .now else { throw URLError(.badServerResponse) }
            let created = AppleWorkerRelayInvitation(
                deviceID: reply.device_id, nodeID: reply.worker_node_id, os: reply.worker_os,
                posixCommand: reply.worker_posix_command, powershellCommand: reply.worker_powershell_command,
                deadline: deadline, target: request
            )
            return { [self] in
                relayInvitation = created
                receipt = nil
                expired = false
            }
        }
    }

    /// Only the host can confirm pairing. A missing or expired invitation is
    /// never a successful connection, even if another device has the same name.
    func applyRelayDevices(_ devices: [AppleRelayDevice]) {
        let workers = devices.filter { $0.role == "worker" && !$0.expired }
        let names = Set(workers.compactMap(\.worker_node_id))
        if names != relayNames { relayNames = names }
        if case .relay(let id, _) = receipt, !workers.contains(where: { $0.id == id && $0.bound }) {
            receipt = nil
        }
        guard let invite = relayInvitation else { return }
        let row = workers.first { $0.id == invite.deviceID }
        guard row?.bound != false else { return }
        if let row {
            receipt = .relay(deviceID: row.id, name: invite.target.name)
            if draft.name == invite.target.name { draft.name = "" }
        } else {
            expired = true
        }
        relayInvitation = nil
    }

    func forgetRelay(_ deviceID: String? = nil) {
        if deviceID == nil || relayInvitation?.deviceID == deviceID { relayInvitation = nil }
        if case .relay(let id, _) = receipt, deviceID == nil || deviceID == id {
            receipt = nil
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
                if case .lan(let id) = receipt, id == entry.id { receipt = nil }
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
        relayInvitation = nil
        receipt = nil
        expired = false
    }
}

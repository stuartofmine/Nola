// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Shared macOS/iOS native Bonjour (`_nola._tcp`) LAN Host discovery browser.
// - Security: Discovery pre-fills host identity and origin only; never reads or trusts auth tokens from mDNS TXT records.

import Combine
import Darwin
import Foundation
import Network

nonisolated struct AppleDiscoveredLanHost: Identifiable, Equatable, Sendable {
    let id: String
    let serviceName: String
    let displayName: String
    let hostId: String?
    let origin: URL
    let port: Int
    let tailcatAvailable: Bool
    let protocolVersion: String?
    let lastSeenAt: Date
}

@MainActor
final class AppleLanHostBrowser: ObservableObject {
    nonisolated static let serviceType = "_nola._tcp"
    nonisolated static let serviceDomain = "local."

    @Published private(set) var hosts: [AppleDiscoveredLanHost] = []
    @Published private(set) var isSearching: Bool = false
    @Published private(set) var lastError: String?

    private let browserQueue = DispatchQueue(label: "com.nola.lan-host-browser", qos: .userInitiated)
    private var browser: NWBrowser?
    private var hostsByServiceName: [String: AppleDiscoveredLanHost] = [:]
    private var pendingResolutions: [String: NWConnection] = [:]
    private var sessionGeneration: UInt64 = 0

    init() {}

    func start() {
        stop()
        sessionGeneration &+= 1
        let generation = sessionGeneration

        let descriptor = NWBrowser.Descriptor.bonjourWithTXTRecord(
            type: Self.serviceType,
            domain: Self.serviceDomain
        )
        let parameters = NWParameters()
        parameters.includePeerToPeer = true

        let browser = NWBrowser(for: descriptor, using: parameters)
        self.browser = browser
        self.isSearching = true
        self.lastError = nil

        browser.stateUpdateHandler = { [weak self] state in
            Task { @MainActor [weak self] in
                guard let self, self.sessionGeneration == generation else { return }
                switch state {
                case .ready:
                    self.isSearching = true
                    self.lastError = nil
                case .failed(let error):
                    self.isSearching = false
                    self.lastError = error.localizedDescription
                case .cancelled:
                    self.isSearching = false
                case .waiting(let error):
                    self.lastError = error.localizedDescription
                default:
                    break
                }
            }
        }

        browser.browseResultsChangedHandler = { [weak self] _, changes in
            let parsedChanges = changes.compactMap { change -> BrowseChangeEvent? in
                switch change {
                case .added(let result):
                    guard case .service(let name, _, _, _) = result.endpoint else { return nil }
                    let txt = Self.extractTXTDictionary(from: result.metadata)
                    return .added(serviceName: name, endpoint: result.endpoint, txtRecord: txt)
                case .changed(old: _, new: let result, flags: _):
                    guard case .service(let name, _, _, _) = result.endpoint else { return nil }
                    let txt = Self.extractTXTDictionary(from: result.metadata)
                    return .added(serviceName: name, endpoint: result.endpoint, txtRecord: txt)
                case .removed(let result):
                    guard case .service(let name, _, _, _) = result.endpoint else { return nil }
                    return .removed(serviceName: name)
                case .identical:
                    return nil
                @unknown default:
                    return nil
                }
            }

            Task { @MainActor [weak self] in
                guard let self, self.sessionGeneration == generation else { return }
                self.applyBrowseChanges(parsedChanges, generation: generation)
            }
        }

        browser.start(queue: browserQueue)

        // Run Rust Core UDP LAN discovery (`NOLA_DISCOVER_V1`) alongside Bonjour so
        // hosts discovered via Core UDP broadcast merge into the unified host list.
        browserQueue.async { [weak self] in
            let coreHosts = appleCoreDiscoverLanHosts(timeoutMs: 1200)
            guard !coreHosts.isEmpty else { return }
            let mapped: [AppleDiscoveredLanHost] = coreHosts.compactMap { entry in
                guard let hostId = entry["host_id"] as? String, !hostId.isEmpty,
                      let originStr = entry["origin"] as? String, let origin = URL(string: originStr),
                      let portNum = entry["port"] as? NSNumber else { return nil }
                let name = (entry["name"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines)
                let displayName = (name?.isEmpty == false) ? name! : hostId
                let tailcat = (entry["tailcat"] as? Bool) ?? false
                let version = entry["version"] as? String
                return AppleDiscoveredLanHost(
                    id: hostId,
                    serviceName: hostId,
                    displayName: displayName,
                    hostId: hostId,
                    origin: origin,
                    port: portNum.intValue,
                    tailcatAvailable: tailcat,
                    protocolVersion: version,
                    lastSeenAt: Date()
                )
            }
            guard !mapped.isEmpty else { return }
            Task { @MainActor [weak self] in
                guard let self, self.sessionGeneration == generation else { return }
                for host in mapped {
                    self.hostsByServiceName[host.serviceName] = host
                }
                self.publishSortedHosts()
            }
        }
    }

    func stop() {
        sessionGeneration &+= 1
        browser?.stateUpdateHandler = nil
        browser?.browseResultsChangedHandler = nil
        browser?.cancel()
        browser = nil

        for connection in pendingResolutions.values {
            connection.stateUpdateHandler = nil
            connection.cancel()
        }
        pendingResolutions.removeAll()
        hostsByServiceName.removeAll()
        hosts = []
        isSearching = false
    }

    private enum BrowseChangeEvent: Sendable {
        case added(serviceName: String, endpoint: NWEndpoint, txtRecord: [String: String])
        case removed(serviceName: String)
    }

    private func applyBrowseChanges(_ changes: [BrowseChangeEvent], generation: UInt64) {
        var didMutate = false
        for change in changes {
            switch change {
            case .added(let serviceName, let endpoint, let txtRecord):
                resolveEndpoint(
                    serviceName: serviceName,
                    endpoint: endpoint,
                    txtRecord: txtRecord,
                    generation: generation
                )
            case .removed(let serviceName):
                cancelPendingResolution(for: serviceName)
                if hostsByServiceName.removeValue(forKey: serviceName) != nil {
                    didMutate = true
                }
            }
        }
        if didMutate {
            publishSortedHosts()
        }
    }

    private func resolveEndpoint(
        serviceName: String,
        endpoint: NWEndpoint,
        txtRecord: [String: String],
        generation: UInt64
    ) {
        cancelPendingResolution(for: serviceName)

        let connection = NWConnection(to: endpoint, using: .tcp)
        pendingResolutions[serviceName] = connection

        connection.stateUpdateHandler = { [weak self] state in
            switch state {
            case .ready:
                let resolved = Self.extractHostAndPort(from: connection.currentPath?.remoteEndpoint)
                connection.stateUpdateHandler = nil
                connection.cancel()
                Task { @MainActor [weak self] in
                    guard let self, self.sessionGeneration == generation else { return }
                    if self.pendingResolutions[serviceName] === connection {
                        self.pendingResolutions.removeValue(forKey: serviceName)
                    }
                    guard let (host, port) = resolved,
                          let discovered = Self.parseDiscoveredHost(
                              serviceName: serviceName,
                              txtRecord: txtRecord,
                              resolvedHost: host,
                              port: port
                          ) else {
                        return
                    }
                    self.hostsByServiceName[serviceName] = discovered
                    self.publishSortedHosts()
                }
            case .failed, .cancelled:
                connection.stateUpdateHandler = nil
                connection.cancel()
                Task { @MainActor [weak self] in
                    guard let self, self.sessionGeneration == generation else { return }
                    if self.pendingResolutions[serviceName] === connection {
                        self.pendingResolutions.removeValue(forKey: serviceName)
                    }
                }
            default:
                break
            }
        }

        connection.start(queue: browserQueue)
    }

    private func cancelPendingResolution(for serviceName: String) {
        if let existing = pendingResolutions.removeValue(forKey: serviceName) {
            existing.stateUpdateHandler = nil
            existing.cancel()
        }
    }

    private func publishSortedHosts() {
        var byCanonicalID: [String: AppleDiscoveredLanHost] = [:]
        var seenOrigins: [String: String] = [:]

        func qualityScore(_ host: AppleDiscoveredLanHost) -> Int {
            var score = 0
            if let hostId = host.hostId, !hostId.isEmpty { score += 4 }
            let hostPart = host.origin.host ?? ""
            if !hostPart.contains(":") { score += 2 }
            if host.displayName != host.hostId { score += 1 }
            return score
        }

        for candidate in hostsByServiceName.values {
            let originKey = candidate.origin.absoluteString.lowercased()
            let canonicalKey = (candidate.hostId?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())
                .flatMap { $0.isEmpty ? nil : "id:\($0)" }
                ?? seenOrigins[originKey]
                ?? "origin:\(originKey)"

            if let existing = byCanonicalID[canonicalKey] {
                if qualityScore(candidate) > qualityScore(existing)
                    || (qualityScore(candidate) == qualityScore(existing) && candidate.lastSeenAt > existing.lastSeenAt) {
                    byCanonicalID[canonicalKey] = candidate
                }
            } else {
                byCanonicalID[canonicalKey] = candidate
            }
            seenOrigins[originKey] = canonicalKey
        }

        hosts = byCanonicalID.values.sorted { lhs, rhs in
            let nameOrder = lhs.displayName.localizedCaseInsensitiveCompare(rhs.displayName)
            if nameOrder != .orderedSame {
                return nameOrder == .orderedAscending
            }
            return lhs.id < rhs.id
        }
    }

    // MARK: - Pure, Testable Parsing & Validation

    /// Parses a discovered Bonjour service and its TXT record into a validated `AppleDiscoveredLanHost`.
    /// Security invariant: NEVER reads or trusts `access_token` or any credential from mDNS TXT records.
    nonisolated static func parseDiscoveredHost(
        serviceName: String,
        txtRecord: [String: String],
        resolvedHost: String,
        port: Int,
        now: Date = Date()
    ) -> AppleDiscoveredLanHost? {
        let trimmedService = serviceName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedService.isEmpty, (1...65535).contains(port) else {
            return nil
        }

        guard let normalizedHost = normalizeResolvedHost(resolvedHost),
              !isRejectedLanHost(normalizedHost) else {
            return nil
        }

        let originString = normalizedHost.contains(":")
            ? "http://[\(normalizedHost)]:\(port)"
            : "http://\(normalizedHost):\(port)"
        guard let origin = URL(string: originString),
              MobileHostTransportPolicy.allows(origin),
              origin.user == nil,
              origin.password == nil,
              origin.query == nil,
              origin.fragment == nil,
              origin.path.isEmpty else {
            return nil
        }

        let hostId = nonEmptyTrimmed(txtRecord["host_id"])
        let displayName = nonEmptyTrimmed(txtRecord["name"]) ?? trimmedService
        let tailcatAvailable = nonEmptyTrimmed(txtRecord["tailcat"]) == "1"
        let protocolVersion = nonEmptyTrimmed(txtRecord["v"])

        return AppleDiscoveredLanHost(
            id: hostId ?? trimmedService,
            serviceName: trimmedService,
            displayName: displayName,
            hostId: hostId,
            origin: origin,
            port: port,
            tailcatAvailable: tailcatAvailable,
            protocolVersion: protocolVersion,
            lastSeenAt: now
        )
    }

    nonisolated static func extractTXTDictionary(from metadata: NWBrowser.Result.Metadata) -> [String: String] {
        guard case .bonjour(let record) = metadata else {
            return [:]
        }
        return record.dictionary
    }

    nonisolated private static func extractHostAndPort(from endpoint: NWEndpoint?) -> (String, Int)? {
        guard case .hostPort(let host, let port) = endpoint else {
            return nil
        }
        let portNumber = Int(port.rawValue)
        guard (1...65535).contains(portNumber) else {
            return nil
        }
        switch host {
        case .ipv4(let address):
            let bytes = [UInt8](address.rawValue)
            guard bytes.count == 4 else { return nil }
            return ("\(bytes[0]).\(bytes[1]).\(bytes[2]).\(bytes[3])", portNumber)
        case .ipv6(let address):
            let raw = address.rawValue
            guard raw.count == 16 else { return nil }
            var buffer = [UInt8](repeating: 0, count: Int(INET6_ADDRSTRLEN))
            let formatted: String? = raw.withUnsafeBytes { ptr in
                guard let base = ptr.baseAddress else { return nil }
                let ok = buffer.withUnsafeMutableBytes { outPtr -> Bool in
                    guard let outBase = outPtr.baseAddress?.assumingMemoryBound(to: CChar.self) else {
                        return false
                    }
                    return inet_ntop(AF_INET6, base, outBase, socklen_t(INET6_ADDRSTRLEN)) != nil
                }
                guard ok else { return nil }
                return String(decoding: buffer.prefix { $0 != 0 }, as: UTF8.self)
            }
            guard let ipv6 = formatted else { return nil }
            return (ipv6, portNumber)
        case .name(let name, _):
            return (name, portNumber)
        @unknown default:
            return nil
        }
    }

    nonisolated private static func normalizeResolvedHost(_ raw: String) -> String? {
        var host = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !host.isEmpty else { return nil }
        if host.hasPrefix("[") && host.hasSuffix("]") {
            host = String(host.dropFirst().dropLast())
        }
        if let scopeIndex = host.firstIndex(of: "%") {
            host = String(host[..<scopeIndex])
        }
        while host.hasSuffix(".") {
            host.removeLast()
        }
        guard !host.isEmpty,
              !host.contains(where: { $0.isWhitespace || $0 == "/" || $0 == "@" || $0 == "?" || $0 == "#" }) else {
            return nil
        }
        return host
    }

    nonisolated private static func isRejectedLanHost(_ host: String) -> Bool {
        let lower = host.lowercased()
        if lower == "0.0.0.0" || lower == "::" || lower == "0:0:0:0:0:0:0:0" {
            return true
        }
        if lower == "127.0.0.1" || lower == "::1" || lower == "localhost" || lower.hasPrefix("127.") {
            return true
        }
        if lower.hasPrefix("fe80:") {
            return true
        }
        return false
    }

    nonisolated private static func nonEmptyTrimmed(_ value: String?) -> String? {
        guard let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines),
              !trimmed.isEmpty else {
            return nil
        }
        return trimmed
    }
}

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Owns the app-scoped Nola Server process used when this Mac is shared as a Host.
// - Boundary: Conversation workers remain isolated; this service owns only the persistent control plane.

import CryptoKit
import Foundation
import Darwin
import Observation
import SystemConfiguration

nonisolated enum MacHostAdvertisedAddress {
    static func origin(_ bound: URL, addresses: [String], localHostName: String?) -> URL? {
        var parts = URLComponents(url: bound, resolvingAgainstBaseURL: false)
        let host = addresses.first { address in
            guard !address.hasPrefix("127."), let url = URL(string: "http://\(address)") else { return false }
            return MobileHostTransportPolicy.allows(url)
        } ?? localHostName.map { $0.hasSuffix(".local") ? $0 : $0 + ".local" }
        guard let host else { return nil }
        parts?.host = host
        return parts?.url
    }

    static func localAddresses() -> [String] {
        var interfaces: UnsafeMutablePointer<ifaddrs>?
        guard getifaddrs(&interfaces) == 0 else { return [] }
        defer { freeifaddrs(interfaces) }
        var candidates: [(interface: String, address: String)] = []
        var current = interfaces
        while let item = current {
            defer { current = item.pointee.ifa_next }
            let flags = Int32(item.pointee.ifa_flags)
            guard flags & IFF_UP != 0,
                  flags & IFF_RUNNING != 0,
                  flags & IFF_LOOPBACK == 0,
                  flags & IFF_POINTOPOINT == 0,
                  let address = item.pointee.ifa_addr,
                  address.pointee.sa_family == UInt8(AF_INET) else { continue }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            if getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                candidates.append((interface: String(cString: item.pointee.ifa_name), address: String(cString: host)))
            }
        }
        return prioritizeAddresses(candidates)
    }

    static func prioritizeAddresses(_ candidates: [(interface: String, address: String)]) -> [String] {
        let filtered = candidates.filter { candidate in
            guard let octets = ipv4Octets(candidate.address) else { return false }
            // Exclude unspecified (0.0.0.0) and loopback (127.0.0.0/8).
            return octets[0] != 0 && octets[0] != 127
        }
        let sorted = filtered.sorted { lhs, rhs in
            let lhsTier = addressTier(lhs.address)
            let rhsTier = addressTier(rhs.address)
            if lhsTier != rhsTier {
                return lhsTier < rhsTier
            }
            let lhsEn = interfaceSortKey(lhs.interface)
            let rhsEn = interfaceSortKey(rhs.interface)
            if lhsEn != rhsEn {
                return lhsEn < rhsEn
            }
            return lhs.address < rhs.address
        }
        var seen: Set<String> = []
        var result: [String] = []
        for entry in sorted where seen.insert(entry.address).inserted {
            result.append(entry.address)
        }
        return result
    }

    private static func addressTier(_ address: String) -> Int {
        guard let octets = ipv4Octets(address) else { return 3 }
        // Tier 0: RFC1918 private LAN addresses (192.168.0.0/16, 10.0.0.0/8, 172.16.0.0/12).
        if (octets[0] == 192 && octets[1] == 168)
            || octets[0] == 10
            || (octets[0] == 172 && (16...31).contains(octets[1])) {
            return 0
        }
        // Tier 2: Link-local / APIPA (169.254.0.0/16) — strictly behind real LAN addresses.
        if octets[0] == 169 && octets[1] == 254 {
            return 2
        }
        // Tier 1: Other routable/non-link-local IPv4 addresses.
        return 1
    }

    private static func ipv4Octets(_ address: String) -> [Int]? {
        let labels = address.split(separator: ".", omittingEmptySubsequences: false)
        guard labels.count == 4 else { return nil }
        let parts = labels.compactMap { Int($0) }
        guard parts.count == 4, parts.allSatisfy({ (0...255).contains($0) }) else { return nil }
        return parts
    }

    private static func interfaceSortKey(_ name: String) -> (Int, String, Int, String) {
        if name.hasPrefix("en"), let index = Int(name.dropFirst(2)) {
            return (0, "en", index, name)
        }
        if name.hasPrefix("en") {
            return (1, "en", Int.max, name)
        }
        return (2, name, Int.max, name)
    }
}

nonisolated struct MacManagedTailcatConfiguration: Equatable, Sendable {
    let enabled: Bool
    let helperPath: String
    let helperSHA256: String

    var normalizedHelperPath: String {
        helperPath.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var normalizedSHA256: String {
        helperSHA256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    }

    private static func isValidSHA256Digest(_ digest: String) -> Bool {
        digest.utf8.count == 64 && digest.utf8.allSatisfy {
            (48...57).contains($0) || (97...102).contains($0)
        }
    }

    var isValidSHA256: Bool {
        Self.isValidSHA256Digest(normalizedSHA256)
    }

    var usesCustomHelper: Bool {
        !normalizedHelperPath.isEmpty
    }

    static func bundledHelperURL(bundle: Bundle = .main) -> URL? {
        var candidates: [URL] = []
        if let executableDir = bundle.executableURL?.deletingLastPathComponent() {
            candidates.append(executableDir.appendingPathComponent("nola-tailcat"))
        }
        candidates.append(bundle.bundleURL.appendingPathComponent("Contents/MacOS/nola-tailcat"))
        candidates.append(bundle.bundleURL.appendingPathComponent("Contents/Helpers/nola-tailcat"))
        for candidate in candidates {
            if FileManager.default.isExecutableFile(atPath: candidate.path) {
                return candidate
            }
        }
        return nil
    }

    static func bundledHelperSHA256(bundle: Bundle = .main) -> String? {
        var candidates: [URL] = []
        if let resourceURL = bundle.resourceURL {
            candidates.append(resourceURL.appendingPathComponent("nola-tailcat.sha256"))
        }
        candidates.append(bundle.bundleURL.appendingPathComponent("Contents/Resources/nola-tailcat.sha256"))
        for candidate in candidates {
            guard let contents = try? String(contentsOf: candidate, encoding: .utf8) else { continue }
            let digest = contents.trimmingCharacters(in: .whitespacesAndNewlines)
            if isValidSHA256Digest(digest) {
                return digest
            }
        }
        return nil
    }

    func resolved(bundle: Bundle = .main) throws -> (helperPath: String, helperSHA256: String)? {
        guard enabled else { return nil }
        if usesCustomHelper {
            try validate()
            return (normalizedHelperPath, normalizedSHA256)
        }
        guard let bundled = Self.bundledHelperURL(bundle: bundle) else {
            throw MacManagedNolaServerError.launchFailed(
                String(localized: "Built-in nola-tailcat helper is unavailable in this build. Rebuild with Go installed or choose a custom helper binary.")
            )
        }
        let digest: String
        if let pinned = Self.bundledHelperSHA256(bundle: bundle) {
            digest = pinned
        } else {
            digest = try Self.computeSHA256(forFileAt: bundled)
        }
        return (bundled.path, digest)
    }

    func validate() throws {
        guard enabled else { return }
        let path = normalizedHelperPath
        guard path.hasPrefix("/"), FileManager.default.isExecutableFile(atPath: path) else {
            throw MacManagedNolaServerError.launchFailed(
                String(localized: "Select an executable Tailcat helper binary before enabling Tailcat ingress.")
            )
        }
        guard isValidSHA256 else {
            throw MacManagedNolaServerError.launchFailed(
                String(localized: "Enter a valid 64-character SHA-256 digest for the Tailcat helper binary.")
            )
        }
    }

    static func defaultEnabled(bundle: Bundle = .main) -> Bool {
        bundledHelperURL(bundle: bundle) != nil
    }

    static func load(from defaults: UserDefaults = .standard, bundle: Bundle = .main, port: Int = 5001) -> Self {
        let enabled: Bool
        if let stored = defaults.object(forKey: MacManagedNolaServer.tailcatEnabledKey) as? Bool {
            enabled = stored
        } else {
            enabled = port > 0 && defaultEnabled(bundle: bundle)
        }
        return Self(
            enabled: enabled,
            helperPath: defaults.string(forKey: MacManagedNolaServer.tailcatHelperPathKey) ?? "",
            helperSHA256: defaults.string(forKey: MacManagedNolaServer.tailcatHelperSHA256Key) ?? ""
        )
    }

    static func computeSHA256(forFileAt url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 65_536), !chunk.isEmpty {
            hasher.update(data: chunk)
        }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

nonisolated struct MacManagedNolaServerInfo: Equatable, Sendable {
    let origin: URL
    let clientAPI: URL
    let hostID: String
    let accessToken: String
    let credentialsURL: URL
    let tailcatIngressActive: Bool

    init(
        origin: URL,
        clientAPI: URL,
        hostID: String,
        accessToken: String,
        credentialsURL: URL,
        tailcatIngressActive: Bool = false
    ) {
        self.origin = origin
        self.clientAPI = clientAPI
        self.hostID = hostID
        self.accessToken = accessToken
        self.credentialsURL = credentialsURL
        self.tailcatIngressActive = tailcatIngressActive
    }

    var connectionSetupText: String? {
        let payload: [String: Any] = [
            "type": "nola.server.connection",
            "protocol_version": 1,
            "origin": origin.absoluteString,
            "client_api": clientAPI.absoluteString,
            "host_id": hostID,
            "access_token": accessToken,
        ]
        guard JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(
                withJSONObject: payload,
                options: [.prettyPrinted, .sortedKeys]
              ) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

typealias MacNolaServerConnectionSetup = AppleHostConnectionSetup

nonisolated enum MacManagedNolaServerState: Equatable, Sendable {
    case stopped
    case starting
    case ready(MacManagedNolaServerInfo)
    case failed(String)

    var isRunning: Bool {
        if case .ready = self { return true }
        return false
    }
}

private struct MacManagedNolaServerHandshake: Decodable {
    let type: String
    let protocolVersion: Int
    let origin: URL
    let clientAPI: URL
    let hostID: String
    let accessToken: String
    let credentialsPath: String
    let bindHost: String?

    enum CodingKeys: String, CodingKey {
        case type, origin
        case protocolVersion = "protocol_version"
        case clientAPI = "client_api"
        case hostID = "host_id"
        case accessToken = "access_token"
        case credentialsPath = "credentials_path"
        case bindHost = "bind_host"
    }
}

enum MacManagedNolaServerError: LocalizedError {
    case executableUnavailable
    case startupTimedOut
    case invalidHandshake
    case launchFailed(String)

    var errorDescription: String? {
        switch self {
        case .executableUnavailable:
            return String(localized: "The Nola Server executable is unavailable. Rebuild the Mac target.")
        case .startupTimedOut:
            return String(localized: "Nola Server did not become ready in time.")
        case .invalidHandshake:
            return String(localized: "Nola Server returned an invalid startup handshake.")
        case .launchFailed(let detail):
            return String(format: String(localized: "Nola Server could not start: %@"), detail)
        }
    }
}

private final class MacManagedNolaServerReference: @unchecked Sendable {
    weak var value: MacManagedNolaServer?

    init(_ value: MacManagedNolaServer) {
        self.value = value
    }
}

@MainActor
@Observable
final class MacManagedNolaServer {
    static let shared = MacManagedNolaServer()
    static let enabledKey = "nola.mac.server.enabled"
    static let permissionProfileKey = "nola.mac.server.permissionProfile"
    static let tailcatEnabledKey = "nola.mac.server.tailcat.enabled"
    static let tailcatHelperPathKey = "nola.mac.server.tailcat.helperPath"
    static let tailcatHelperSHA256Key = "nola.mac.server.tailcat.helperSHA256"

    nonisolated static func launchArguments(
        bindAddress: String,
        port: Int,
        tailcat: MacManagedTailcatConfiguration?,
        bundle: Bundle = .main
    ) throws -> [String] {
        if let tailcat, let resolved = try tailcat.resolved(bundle: bundle) {
            guard port > 0 else {
                throw MacManagedNolaServerError.launchFailed(
                    String(localized: "Tailcat ingress requires a nonzero server port.")
                )
            }
            // Keep bindAddress (e.g. 0.0.0.0) so LAN/mobile clients can reach the grant
            // endpoint while --tailcat-ingress enforces authenticated remote ingress.
            return [
                "server",
                "--host", bindAddress,
                "--port", String(port),
                "--tailcat-ingress",
                "--tailcat-helper", resolved.helperPath,
                "--tailcat-helper-sha256", resolved.helperSHA256,
                "--json",
            ]
        }
        return [
            "server",
            "--host", bindAddress,
            "--port", String(port),
            "--json",
        ]
    }

    private(set) var state: MacManagedNolaServerState = .stopped {
        didSet {
            if case .failed = state { defaults.set(false, forKey: Self.enabledKey) }
        }
    }
    private var process: Process?
    private var stdinPipe: Pipe?
    private var stdoutReadHandle: FileHandle?
    private var stderrReadHandle: FileHandle?
    private var stdoutTask: Task<Void, Never>?
    private var stderrTask: Task<Void, Never>?
    private var launchRevision = 0
    private var pendingStop: Task<Void, Never>?
    private let environment: MacAppEnvironment
    private let executableOverride: URL?
    private let bindAddress: String
    private let port: Int
    private let startupTimeout: Duration
    private let defaults: UserDefaults

    init(environment: MacAppEnvironment = .shared, executable: URL? = nil,
         bindAddress: String = "0.0.0.0", port: Int = 5001, startupTimeout: Duration = .seconds(12),
         defaults: UserDefaults = .standard) {
        self.environment = environment
        self.executableOverride = executable
        self.bindAddress = bindAddress
        self.port = port
        self.startupTimeout = startupTimeout
        self.defaults = defaults
    }

    func start() async {
        guard state != .starting, process?.isRunning != true else { return }
        launchRevision &+= 1
        let revision = launchRevision
        state = .starting
        await pendingStop?.value
        guard revision == launchRevision else { return }
        pendingStop = nil

        do {
            try environment.prepare()
            guard let executableURL = executableOverride ?? MacAgentHostExecutableLocator.resolve() else {
                throw MacManagedNolaServerError.executableUnavailable
            }
            let bindAddress = self.bindAddress
            let preferredPort = self.port
            let port = preferredPort > 0 ? Self.resolveAvailablePort(preferred: preferredPort) : 0
            let tailcatConfig = MacManagedTailcatConfiguration.load(from: defaults, port: port)
            let arguments = try await Task.detached(priority: .userInitiated) {
                try Self.launchArguments(
                    bindAddress: bindAddress,
                    port: port,
                    tailcat: tailcatConfig
                )
            }.value
            guard revision == launchRevision else { return }
            let process = Process()
            let output = Pipe()
            let errors = Pipe()
            let input = Pipe()
            process.executableURL = executableURL
            process.currentDirectoryURL = environment.scratchWorkspaceURL
            process.arguments = arguments
            process.standardOutput = output
            process.standardError = errors
            process.standardInput = input
            var environment = self.environment.launchAgentEnvironment(
                projectURL: self.environment.scratchWorkspaceURL
            )
            environment["NOLA_CLIENT_SURFACE"] = "mac_server"
            if MacProcessRuntimePolicy.allowsStartupIntegrations {
                environment["NOLA_MAC_SCHEDULER_OWNER"] = "application"
            }
            let storedProfile = defaults.object(forKey: Self.permissionProfileKey)
            guard storedProfile == nil || storedProfile is String else {
                throw MacManagedNolaServerError.launchFailed("Invalid stored permission profile.")
            }
            environment["NOLA_PERMISSION_PROFILE"] = try MacPermissionMode.configured(storedProfile as? String).rawValue
            process.environment = environment
            let serverReference = MacManagedNolaServerReference(self)
            process.terminationHandler = { terminated in
                let processIdentifier = terminated.processIdentifier
                let terminationStatus = terminated.terminationStatus
                Task { @MainActor in
                    serverReference.value?.processDidTerminate(
                        processIdentifier: processIdentifier,
                        status: terminationStatus
                    )
                }
            }

            try process.run()
            // Close child-side pipe ends in the parent so EOF is observed immediately
            // if the child exits before completing its startup handshake.
            try? output.fileHandleForWriting.close()
            try? errors.fileHandleForWriting.close()
            try? input.fileHandleForReading.close()
            MacOwnedChildProcessRegistry.shared.register(process)
            self.process = process
            self.stdinPipe = input
            self.stdoutReadHandle = output.fileHandleForReading
            self.stderrReadHandle = errors.fileHandleForReading
            let startupStderr = StartupStderrBuffer()
            stderrTask = Task.detached {
                do {
                    for try await line in errors.fileHandleForReading.bytes.lines {
                        guard !Task.isCancelled else { return }
                        startupStderr.append(line)
                        await Logger.shared.log(.debug, "MacNolaServer", line)
                    }
                } catch {
                    guard !Task.isCancelled else { return }
                    await Logger.shared.log(
                        .debug,
                        "MacNolaServer",
                        "Server stderr stream closed: \(error.localizedDescription)"
                    )
                }
            }

            let deadline = Task {
                try await Task.sleep(for: startupTimeout)
                guard revision == launchRevision, state == .starting else { return }
                launchRevision &+= 1
                stopProcess()
                let detail = startupStderr.summary()
                state = .failed(
                    detail.isEmpty
                        ? MacManagedNolaServerError.startupTimedOut.localizedDescription
                        : MacManagedNolaServerError.launchFailed(detail).localizedDescription
                )
            }
            defer { deadline.cancel() }
            let line: String
            do {
                line = try await Self.readStartupLine(from: output.fileHandleForReading)
            } catch {
                try? await Task.sleep(for: .milliseconds(60))
                let detail = startupStderr.summary()
                if !detail.isEmpty {
                    throw MacManagedNolaServerError.launchFailed(detail)
                }
                throw error
            }
            guard revision == launchRevision, self.process === process, process.isRunning else { return }
            let handshake = try JSONDecoder().decode(
                MacManagedNolaServerHandshake.self,
                from: Data(line.utf8)
            )
            let allowedBindHosts: Set<String> = ["0.0.0.0", "::", "127.0.0.1", "::1"]
            let originHost = handshake.origin.host ?? ""
            let originScheme = handshake.origin.scheme?.lowercased() ?? ""
            let hasValidOriginHost = allowedBindHosts.contains(originHost)
                || (
                    (originScheme == "http" || originScheme == "https")
                    && !originHost.isEmpty
                    && handshake.bindHost.map { allowedBindHosts.contains($0) } == true
                )
            guard handshake.type == "server.started",
                  handshake.protocolVersion == 1,
                  hasValidOriginHost,
                  handshake.clientAPI.path.hasPrefix("/api/mobile"),
                  !handshake.hostID.isEmpty,
                  !handshake.accessToken.isEmpty else {
                throw MacManagedNolaServerError.invalidHandshake
            }
            stdoutTask = Task.detached {
                do {
                    for try await line in output.fileHandleForReading.bytes.lines {
                        guard !Task.isCancelled else { return }
                        await Logger.shared.log(.debug, "MacNolaServer", line)
                    }
                } catch {
                    guard !Task.isCancelled else { return }
                    await Logger.shared.log(
                        .debug,
                        "MacNolaServer",
                        "Server stdout stream closed: \(error.localizedDescription)"
                    )
                }
            }
            let advertisedOrigin: URL
            if handshake.origin.host == "0.0.0.0" || handshake.origin.host == "::" {
                guard let resolved = MacHostAdvertisedAddress.origin(handshake.origin,
                    addresses: MacHostAdvertisedAddress.localAddresses(),
                    localHostName: SCDynamicStoreCopyLocalHostName(nil) as String?) else {
                    throw MacManagedNolaServerError.invalidHandshake
                }
                advertisedOrigin = resolved
            } else {
                advertisedOrigin = handshake.origin
            }
            let advertisedClientAPI = advertisedOrigin
                .appendingPathComponent("api/mobile", isDirectory: false)
            state = .ready(
                MacManagedNolaServerInfo(
                    origin: advertisedOrigin,
                    clientAPI: advertisedClientAPI,
                    hostID: handshake.hostID,
                    accessToken: handshake.accessToken,
                    credentialsURL: URL(fileURLWithPath: handshake.credentialsPath),
                    tailcatIngressActive: tailcatConfig.enabled
                )
            )
            Logger.shared.log(
                .info,
                "MacNolaServer",
                "Server ready {origin=\(advertisedOrigin.absoluteString), bind=\(bindAddress):\(port), tailcat=\(tailcatConfig.enabled)}"
            )
        } catch {
            guard revision == launchRevision else { return }
            Logger.shared.log(.error, "MacNolaServer", "Failed to start server: \(error.localizedDescription)")
            stopProcess()
            state = .failed(error.localizedDescription)
        }
    }

    nonisolated private static func resolveAvailablePort(preferred: Int) -> Int {
        guard preferred > 0 else { return preferred }
        for candidate in preferred..<(preferred + 20) {
            if !isLoopbackPortOccupied(candidate) {
                return candidate
            }
        }
        return preferred
    }

    nonisolated private static func isLoopbackPortOccupied(_ port: Int) -> Bool {
        guard port > 0 && port <= Int(UInt16.max) else { return false }
        let sock = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard sock >= 0 else { return false }
        defer { Darwin.close(sock) }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = in_port_t(port).bigEndian
        addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        let result = withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                Darwin.connect(sock, $0, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        return result == 0
    }

    func stop() {
        launchRevision &+= 1
        stopProcess()
        state = .stopped
        Logger.shared.log(.info, "MacNolaServer", "Server stopped")
    }

    private func stopProcess() {
        try? stdinPipe?.fileHandleForWriting.close()
        stdinPipe = nil
        try? stdoutReadHandle?.close()
        stdoutReadHandle = nil
        try? stderrReadHandle?.close()
        stderrReadHandle = nil
        stdoutTask?.cancel()
        stdoutTask = nil
        stderrTask?.cancel()
        stderrTask = nil
        if let stopping = process {
            process = nil
            // The registry retains ownership while termination is in flight.
            // A subsequent launch waits for this task to release the listen port.
            pendingStop = Task.detached(priority: .userInitiated) {
                MacOwnedChildProcessRegistry.shared.stop(stopping)
                stopping.waitUntilExit()
            }
        }
    }

    private func processDidTerminate(processIdentifier: Int32, status: Int32) {
        guard process?.processIdentifier == processIdentifier else { return }
        if let process {
            MacOwnedChildProcessRegistry.shared.unregister(process)
        }
        process = nil
        try? stdinPipe?.fileHandleForWriting.close()
        stdinPipe = nil
        try? stdoutReadHandle?.close()
        stdoutReadHandle = nil
        try? stderrReadHandle?.close()
        stderrReadHandle = nil
        stdoutTask?.cancel()
        stdoutTask = nil
        stderrTask?.cancel()
        stderrTask = nil
        launchRevision &+= 1
        Logger.shared.log(.warn, "MacNolaServer", "Server exited unexpectedly {pid=\(processIdentifier), status=\(status)}")
        state = .failed(
            String(format: String(localized: "Nola Server stopped unexpectedly with status %d."), status)
        )
    }

    nonisolated private final class StartupStderrBuffer: @unchecked Sendable {
        private let lock = NSLock()
        private var lines: [String] = []

        func append(_ line: String) {
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return }
            lock.lock()
            defer { lock.unlock() }
            if lines.count < 8 {
                lines.append(trimmed)
            }
        }

        func summary() -> String {
            lock.lock()
            defer { lock.unlock() }
            return lines.joined(separator: " | ")
        }
    }

    nonisolated private final class StartupReadCancelFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var cancelled = false

        var isCancelled: Bool {
            lock.lock()
            defer { lock.unlock() }
            return cancelled
        }

        func cancel() {
            lock.lock()
            cancelled = true
            lock.unlock()
        }
    }

    nonisolated private static func readStartupLine(from handle: FileHandle) async throws -> String {
        let fd = handle.fileDescriptor
        let cancelFlag = StartupReadCancelFlag()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<String, Error>) in
                DispatchQueue.global(qos: .userInitiated).async {
                    var lineBytes: [UInt8] = []
                    var byte: UInt8 = 0
                    while !cancelFlag.isCancelled {
                        var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                        let pollResult = Darwin.poll(&pfd, 1, 50)
                        if pollResult == 0 {
                            continue
                        }
                        if pollResult < 0 {
                            if errno == EINTR { continue }
                            continuation.resume(throwing: MacManagedNolaServerError.invalidHandshake)
                            return
                        }
                        if (pfd.revents & Int16(POLLNVAL)) != 0 {
                            continuation.resume(throwing: cancelFlag.isCancelled ? CancellationError() : MacManagedNolaServerError.invalidHandshake)
                            return
                        }
                        let n = Darwin.read(fd, &byte, 1)
                        if n == 0 {
                            if !lineBytes.isEmpty,
                               let text = String(bytes: lineBytes, encoding: .utf8)?
                                   .trimmingCharacters(in: .whitespacesAndNewlines),
                               text.hasPrefix("{") {
                                continuation.resume(returning: text)
                                return
                            }
                            continuation.resume(throwing: MacManagedNolaServerError.invalidHandshake)
                            return
                        }
                        if n < 0 {
                            if errno == EINTR { continue }
                            continuation.resume(throwing: cancelFlag.isCancelled ? CancellationError() : MacManagedNolaServerError.invalidHandshake)
                            return
                        }
                        if byte == 0x0A {
                            if let text = String(bytes: lineBytes, encoding: .utf8)?
                                .trimmingCharacters(in: .whitespacesAndNewlines),
                               text.hasPrefix("{") {
                                continuation.resume(returning: text)
                                return
                            }
                            lineBytes.removeAll(keepingCapacity: true)
                        } else {
                            lineBytes.append(byte)
                        }
                    }
                    continuation.resume(throwing: CancellationError())
                }
            }
        } onCancel: {
            cancelFlag.cancel()
        }
    }
}

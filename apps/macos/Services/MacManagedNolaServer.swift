// SPDX-License-Identifier: AGPL-3.0-only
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
            guard flags & IFF_UP != 0, flags & IFF_RUNNING != 0, flags & IFF_LOOPBACK == 0, flags & IFF_POINTOPOINT == 0,
                  let address = item.pointee.ifa_addr, address.pointee.sa_family == UInt8(AF_INET) else { continue }
            var host = [CChar](repeating: 0, count: Int(NI_MAXHOST))
            if getnameinfo(address, socklen_t(address.pointee.sa_len), &host, socklen_t(host.count), nil, 0, NI_NUMERICHOST) == 0 {
                candidates.append((String(cString: item.pointee.ifa_name), String(cString: host)))
            }
        }
        return prioritizeAddresses(candidates)
    }

    static func prioritizeAddresses(_ candidates: [(interface: String, address: String)]) -> [String] {
        let sorted = candidates.filter {
            guard let o = ipv4Octets($0.address) else { return false }
            return o[0] != 0 && o[0] != 127
        }.sorted { lhs, rhs in
            let lt = addressTier(lhs.address), rt = addressTier(rhs.address)
            if lt != rt { return lt < rt }
            let le = interfaceSortKey(lhs.interface), re = interfaceSortKey(rhs.interface)
            if le != re { return le < re }
            return lhs.address < rhs.address
        }
        var seen: Set<String> = []
        return sorted.compactMap { seen.insert($0.address).inserted ? $0.address : nil }
    }

    private static func addressTier(_ address: String) -> Int {
        guard let o = ipv4Octets(address) else { return 3 }
        if (o[0] == 192 && o[1] == 168) || o[0] == 10 || (o[0] == 172 && (16...31).contains(o[1])) { return 0 }
        return (o[0] == 169 && o[1] == 254) ? 2 : 1
    }

    private static func ipv4Octets(_ address: String) -> [Int]? {
        let labels = address.split(separator: ".", omittingEmptySubsequences: false)
        guard labels.count == 4 else { return nil }
        let parts = labels.compactMap { Int($0) }
        return parts.count == 4 && parts.allSatisfy({ (0...255).contains($0) }) ? parts : nil
    }

    private static func interfaceSortKey(_ name: String) -> (Int, String, Int, String) {
        if name.hasPrefix("en"), let index = Int(name.dropFirst(2)) { return (0, "en", index, name) }
        return name.hasPrefix("en") ? (1, "en", Int.max, name) : (2, name, Int.max, name)
    }
}

nonisolated struct MacManagedTailcatConfiguration: Equatable, Sendable {
    let enabled: Bool
    let helperPath, helperSHA256: String

    var normalizedHelperPath: String { helperPath.trimmingCharacters(in: .whitespacesAndNewlines) }
    var normalizedSHA256: String { helperSHA256.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() }
    var isValidSHA256: Bool { Self.isValidSHA256Digest(normalizedSHA256) }
    var usesCustomHelper: Bool { !normalizedHelperPath.isEmpty }

    private static func isValidSHA256Digest(_ digest: String) -> Bool {
        digest.utf8.count == 64 && digest.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
    }

    static func bundledHelperURL(bundle: Bundle = .main) -> URL? {
        let candidates = [
            bundle.executableURL?.deletingLastPathComponent().appendingPathComponent("nola-tailcat"),
            bundle.bundleURL.appendingPathComponent("Contents/MacOS/nola-tailcat"),
            bundle.bundleURL.appendingPathComponent("Contents/Helpers/nola-tailcat"),
        ].compactMap { $0 }
        return candidates.first { FileManager.default.isExecutableFile(atPath: $0.path) }
    }

    static func bundledHelperSHA256(bundle: Bundle = .main) -> String? {
        let candidates = [
            bundle.resourceURL?.appendingPathComponent("nola-tailcat.sha256"),
            bundle.bundleURL.appendingPathComponent("Contents/Resources/nola-tailcat.sha256"),
        ].compactMap { $0 }
        for c in candidates {
            if let digest = (try? String(contentsOf: c, encoding: .utf8))?.trimmingCharacters(in: .whitespacesAndNewlines),
               isValidSHA256Digest(digest) { return digest }
        }
        return nil
    }

    func resolved(bundle: Bundle = .main) throws -> (helperPath: String, helperSHA256: String)? {
        guard enabled else { return nil }
        if usesCustomHelper { try validate(); return (normalizedHelperPath, normalizedSHA256) }
        guard let bundled = Self.bundledHelperURL(bundle: bundle) else {
            throw MacManagedNolaServerError.launchFailed(
                String(localized: "Built-in nola-tailcat helper is unavailable in this build. Rebuild with Go installed or choose a custom helper binary.")
            )
        }
        let digest = try Self.bundledHelperSHA256(bundle: bundle) ?? Self.computeSHA256(forFileAt: bundled)
        return (bundled.path, digest)
    }

    func validate() throws {
        guard enabled else { return }
        let path = normalizedHelperPath
        guard path.hasPrefix("/"), FileManager.default.isExecutableFile(atPath: path) else {
            throw MacManagedNolaServerError.launchFailed(String(localized: "Select an executable Tailcat helper binary before enabling Tailcat ingress."))
        }
        guard isValidSHA256 else {
            throw MacManagedNolaServerError.launchFailed(String(localized: "Enter a valid 64-character SHA-256 digest for the Tailcat helper binary."))
        }
    }

    static func defaultEnabled(bundle: Bundle = .main) -> Bool { bundledHelperURL(bundle: bundle) != nil }

    static func load(from defaults: UserDefaults = .standard, bundle: Bundle = .main, port: Int = 5001) -> Self {
        let enabled = (defaults.object(forKey: MacManagedNolaServer.tailcatEnabledKey) as? Bool) ?? (port > 0 && defaultEnabled(bundle: bundle))
        return Self(
            enabled: enabled,
            helperPath: defaults.string(forKey: MacManagedNolaServer.tailcatHelperPathKey) ?? "",
            helperSHA256: defaults.string(forKey: MacManagedNolaServer.tailcatHelperSHA256Key) ?? ""
        )
    }

    static func computeSHA256(forFileAt url: URL) throws -> String {
        let handle = try FileHandle(forReadingFrom: url); defer { try? handle.close() }
        var hasher = SHA256()
        while let chunk = try handle.read(upToCount: 65_536), !chunk.isEmpty { hasher.update(data: chunk) }
        return hasher.finalize().map { String(format: "%02x", $0) }.joined()
    }
}

nonisolated struct MacManagedNolaServerInfo: Equatable, Sendable {
    let origin, clientAPI: URL
    let hostID, accessToken: String
    let credentialsURL: URL
    let tailcatIngressActive: Bool
    let bindHost: String?

    init(origin: URL, clientAPI: URL, hostID: String, accessToken: String, credentialsURL: URL, tailcatIngressActive: Bool = false, bindHost: String? = nil) {
        self.origin = origin; self.clientAPI = clientAPI; self.hostID = hostID
        self.accessToken = accessToken; self.credentialsURL = credentialsURL; self.tailcatIngressActive = tailcatIngressActive
        self.bindHost = bindHost
    }

    /// Resolve live LAN origin whenever bound to a wildcard interface so DHCP/Wi-Fi changes take effect immediately.
    var liveOrigin: URL {
        guard bindHost == "0.0.0.0" || bindHost == "::",
              let resolved = MacHostAdvertisedAddress.origin(
                  origin,
                  addresses: MacHostAdvertisedAddress.localAddresses(),
                  localHostName: SCDynamicStoreCopyLocalHostName(nil) as String?
              ) else { return origin }
        return resolved
    }

    var localClient: AppleRemoteHostEndpoint {
        // Control-plane calls from the Mac app itself should always hit loopback so Wi-Fi/DHCP changes never sever them.
        var comps = URLComponents(url: origin, resolvingAgainstBaseURL: false)
        comps?.host = "127.0.0.1"
        let loopback = comps?.url ?? origin
        return AppleRemoteHostEndpoint(baseURL: loopback, token: accessToken, clientName: "nola-macos", useMobilePrefix: true)
    }

    /// The browser on this Mac can still use a local URL. Never export it as another device's host.
    var canConnectDirectly: Bool {
        let host = liveOrigin.host?.lowercased().trimmingCharacters(in: CharacterSet(charactersIn: "[]")) ?? ""
        return !host.isEmpty && !AppleRemoteHostURL.isLoopbackHost(host)
            && !["0.0.0.0", "::", "0:0:0:0:0:0:0:0"].contains(host)
    }

    var connectionSetupText: String? {
        guard canConnectDirectly else { return nil }
        let currentOrigin = liveOrigin
        let currentClientAPI = currentOrigin.appendingPathComponent("api/mobile", isDirectory: false)
        let payload: [String: Any] = [
            "type": "nola.server.connection", "protocol_version": 1,
            "origin": currentOrigin.absoluteString, "client_api": currentClientAPI.absoluteString,
            "host_id": hostID, "access_token": accessToken,
        ]
        guard JSONSerialization.isValidJSONObject(payload),
              let data = try? JSONSerialization.data(withJSONObject: payload, options: [.prettyPrinted, .sortedKeys]) else { return nil }
        return String(data: data, encoding: .utf8)
    }
}

typealias MacNolaServerConnectionSetup = AppleHostConnectionSetup

nonisolated enum MacManagedNolaServerState: Equatable, Sendable {
    case stopped, starting, ready(MacManagedNolaServerInfo), failed(String)
    var isRunning: Bool { if case .ready = self { return true }; return false }
}

private struct MacManagedNolaServerHandshake: Decodable {
    let type: String
    let protocolVersion: Int
    let origin, clientAPI: URL
    let hostID, accessToken, credentialsPath: String
    let bindHost: String?

    enum CodingKeys: String, CodingKey {
        case type, origin
        case protocolVersion = "protocol_version", clientAPI = "client_api", hostID = "host_id"
        case accessToken = "access_token", credentialsPath = "credentials_path", bindHost = "bind_host"
    }
}

enum MacManagedNolaServerError: LocalizedError {
    case executableUnavailable, startupTimedOut, invalidHandshake, launchFailed(String)

    var errorDescription: String? {
        switch self {
        case .executableUnavailable: String(localized: "The Nola Server executable is unavailable. Rebuild the Mac target.")
        case .startupTimedOut: String(localized: "Nola Server did not become ready in time.")
        case .invalidHandshake: String(localized: "Nola Server returned an invalid startup handshake.")
        case .launchFailed(let detail): String(format: String(localized: "Nola Server could not start: %@"), detail)
        }
    }
}

private final class MacManagedNolaServerReference: @unchecked Sendable {
    weak var value: MacManagedNolaServer?
    init(_ value: MacManagedNolaServer) { self.value = value }
}

@MainActor
@Observable
final class MacManagedNolaServer {
    static let shared = MacManagedNolaServer()
    static let enabledKey = "nola.mac.server.enabled"
    static let permissionProfileKey = "nola.mac.server.permissionProfile"
    nonisolated static let tailcatEnabledKey = "nola.mac.server.tailcat.enabled"
    nonisolated static let tailcatHelperPathKey = "nola.mac.server.tailcat.helperPath"
    nonisolated static let tailcatHelperSHA256Key = "nola.mac.server.tailcat.helperSHA256"

    nonisolated static func launchArguments(
        bindAddress: String, port: Int, tailcat: MacManagedTailcatConfiguration?, bundle: Bundle = .main
    ) throws -> [String] {
        if let tailcat, let resolved = try tailcat.resolved(bundle: bundle) {
            guard port > 0 else { throw MacManagedNolaServerError.launchFailed(String(localized: "Tailcat ingress requires a nonzero server port.")) }
            return ["server", "--host", bindAddress, "--port", String(port), "--tailcat-ingress",
                    "--tailcat-helper", resolved.helperPath, "--tailcat-helper-sha256", resolved.helperSHA256, "--json"]
        }
        return ["server", "--host", bindAddress, "--port", String(port), "--json"]
    }

    private(set) var state: MacManagedNolaServerState = .stopped {
        didSet { if case .failed = state { defaults.set(false, forKey: Self.enabledKey) } }
    }

    /// The Core identity belongs to a store. Another server on the same Mac may use its own store and port.
    func isManagedHost(_ endpoint: URL, hostID: String?) -> Bool {
        guard case .ready(let info) = state else { return false }
        return hostID == info.hostID || AppleHostConnectionSetup.sameEndpoint(endpoint, info.origin)
    }

    private var process: Process?
    private var stdinPipe: Pipe?
    @ObservationIgnored private var stdoutReadHandle: FileHandle?
    @ObservationIgnored private var stderrReader: PipeLines?
    @ObservationIgnored private var stdoutReader: PipeLines?
    @ObservationIgnored private var pendingStop: Task<Void, Never>?
    private var launchRevision = 0
    let environment: MacAppEnvironment
    private let executableOverride: URL?
    private let bindAddress: String
    private let port: Int
    private let startupTimeout: Duration
    private let defaults: UserDefaults

    init(environment: MacAppEnvironment = .shared, executable: URL? = nil,
         bindAddress: String = "0.0.0.0", port: Int = 5001, startupTimeout: Duration = .seconds(12),
         defaults: UserDefaults = .standard) {
        self.environment = environment; self.executableOverride = executable; self.bindAddress = bindAddress
        self.port = port; self.startupTimeout = startupTimeout; self.defaults = defaults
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
            await Task.detached(priority: .utility) {
                MacModelConnectionService(application: .shared).syncManualKeychainSecretsToCoreVault()
            }.value
            guard revision == launchRevision else { return }
            guard let executableURL = executableOverride ?? MacAgentHostExecutableLocator.resolve() else {
                throw MacManagedNolaServerError.executableUnavailable
            }
            let bindAddress = self.bindAddress
            let port = self.port > 0 ? Self.resolveAvailablePort(preferred: self.port) : 0
            let tailcatConfig = MacManagedTailcatConfiguration.load(from: defaults, port: port)
            let arguments = try await Task.detached(priority: .userInitiated) {
                try Self.launchArguments(bindAddress: bindAddress, port: port, tailcat: tailcatConfig)
            }.value
            guard revision == launchRevision else { return }
            let process = Process(), output = Pipe(), errors = Pipe(), input = Pipe()
            process.executableURL = executableURL; process.currentDirectoryURL = environment.scratchWorkspaceURL
            process.arguments = arguments; process.standardOutput = output; process.standardError = errors; process.standardInput = input
            var env = self.environment.launchAgentEnvironment(projectURL: self.environment.scratchWorkspaceURL)
            env["NOLA_RELAY_DIAGNOSTICS"] = "1"
            if MacProcessRuntimePolicy.allowsStartupIntegrations { env["NOLA_MAC_SCHEDULER_OWNER"] = "application" }
            let storedProfile = defaults.object(forKey: Self.permissionProfileKey)
            guard storedProfile == nil || storedProfile is String else {
                throw MacManagedNolaServerError.launchFailed("Invalid stored permission profile.")
            }
            env["NOLA_PERMISSION_PROFILE"] = try ApplePermissionMode.configured(storedProfile as? String).rawValue
            process.environment = env
            let serverRef = MacManagedNolaServerReference(self)
            process.terminationHandler = { terminated in
                let pid = terminated.processIdentifier, status = terminated.terminationStatus
                Task { @MainActor in serverRef.value?.processDidTerminate(processIdentifier: pid, status: status) }
            }
            try process.run()
            try? output.fileHandleForWriting.close(); try? errors.fileHandleForWriting.close(); try? input.fileHandleForReading.close()
            MacOwnedChildProcessRegistry.shared.register(process)
            self.process = process; self.stdinPipe = input
            self.stdoutReadHandle = output.fileHandleForReading
            let startupStderr = StartupStderrBuffer()
            stderrReader = try PipeLines(errors.fileHandleForReading) { line in
                // Only the fixed probe fields may leave the detailed log.
                // Never promote arbitrary stderr, peer IDs or invitation URLs.
                if line.utf8.count <= 100, line.hasPrefix("nola-relay "),
                   line.range(of: #"^nola-relay (hello|probe|access|models|directory|pins|configuration|history|ownership|snapshot) node=[0-9]{1,3} result=(queued|failed|[1-5][0-9]{2}) elapsed_ms=[0-9]{1,10}$"#, options: .regularExpression) != nil {
                    Logger.shared.log(.info, "MacNolaServer", line)
                    return
                }
                startupStderr.append(line)
                // Raw subprocess output requires explicit detailed logging.
                if Logger.shared.shouldRecord(.debug) {
                    Logger.shared.log(.debug, "MacNolaServer", line)
                }
            }
            let deadline = Task {
                try await Task.sleep(for: startupTimeout)
                guard revision == launchRevision, state == .starting else { return }
                launchRevision &+= 1; stopProcess()
                let detail = startupStderr.summary()
                state = .failed(detail.isEmpty ? MacManagedNolaServerError.startupTimedOut.localizedDescription : MacManagedNolaServerError.launchFailed(detail).localizedDescription)
            }
            defer { deadline.cancel() }
            let line: String
            do { line = try await Self.readStartupLine(from: output.fileHandleForReading) }
            catch {
                try? await Task.sleep(for: .milliseconds(60))
                let detail = startupStderr.summary()
                if !detail.isEmpty { throw MacManagedNolaServerError.launchFailed(detail) }
                throw error
            }
            guard revision == launchRevision, self.process === process, process.isRunning else { return }
            let handshake = try AppleJSONCodec.decoder.decode(MacManagedNolaServerHandshake.self, from: Data(line.utf8))
            let allowedBindHosts: Set<String> = ["0.0.0.0", "::", "127.0.0.1", "::1"]
            let originHost = handshake.origin.host ?? "", originScheme = handshake.origin.scheme?.lowercased() ?? ""
            let hasValidOriginHost = allowedBindHosts.contains(originHost)
                || ((originScheme == "http" || originScheme == "https") && !originHost.isEmpty && handshake.bindHost.map { allowedBindHosts.contains($0) } == true)
            guard handshake.type == "server.started", handshake.protocolVersion == 1, hasValidOriginHost,
                  handshake.clientAPI.path.hasPrefix("/api/mobile"), !handshake.hostID.isEmpty, !handshake.accessToken.isEmpty else {
                throw MacManagedNolaServerError.invalidHandshake
            }
            stdoutReader = try PipeLines(output.fileHandleForReading) { line in
                if Logger.shared.shouldRecord(.debug) {
                    Logger.shared.log(.debug, "MacNolaServer", line)
                }
            }
            stdoutReadHandle = nil // The reader owns it after the startup handshake.
            let advertisedOrigin: URL
            if handshake.origin.host == "0.0.0.0" || handshake.origin.host == "::" {
                guard let resolved = MacHostAdvertisedAddress.origin(
                    handshake.origin, addresses: MacHostAdvertisedAddress.localAddresses(),
                    localHostName: SCDynamicStoreCopyLocalHostName(nil) as String?
                ) else { throw MacManagedNolaServerError.invalidHandshake }
                advertisedOrigin = resolved
            } else { advertisedOrigin = handshake.origin }
            state = .ready(MacManagedNolaServerInfo(
                origin: advertisedOrigin, clientAPI: advertisedOrigin.appendingPathComponent("api/mobile", isDirectory: false),
                hostID: handshake.hostID, accessToken: handshake.accessToken,
                credentialsURL: URL(fileURLWithPath: handshake.credentialsPath), tailcatIngressActive: tailcatConfig.enabled,
                bindHost: handshake.bindHost ?? bindAddress
            ))
            Logger.shared.log(.info, "MacNolaServer", "Server ready {origin=\(advertisedOrigin.absoluteString), bind=\(bindAddress):\(port), tailcat=\(tailcatConfig.enabled)}")
        } catch {
            guard revision == launchRevision else { return }
            Logger.shared.log(.error, "MacNolaServer", "Failed to start server: \(error.localizedDescription)")
            stopProcess(); state = .failed(error.localizedDescription)
        }
    }

    nonisolated private static func resolveAvailablePort(preferred: Int) -> Int {
        guard preferred > 0 else { return preferred }
        return (preferred..<(preferred + 20)).first { !isLoopbackPortOccupied($0) } ?? preferred
    }

    nonisolated private static func isLoopbackPortOccupied(_ port: Int) -> Bool {
        guard port > 0 && port <= Int(UInt16.max) else { return false }
        let sock = Darwin.socket(AF_INET, SOCK_STREAM, 0)
        guard sock >= 0 else { return false }
        defer { Darwin.close(sock) }
        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size); addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = in_port_t(port).bigEndian; addr.sin_addr = in_addr(s_addr: inet_addr("127.0.0.1"))
        return withUnsafePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) { Darwin.connect(sock, $0, socklen_t(MemoryLayout<sockaddr_in>.size)) }
        } == 0
    }

    func stop() {
        launchRevision &+= 1; stopProcess(); state = .stopped
        Logger.shared.log(.info, "MacNolaServer", "Server stopped")
    }

    // Two FileHandle.AsyncBytes sequences can starve each other on idle pipes.
    // Each pipe owns a reader and partial line. Drop oversized lines in full.
    nonisolated private final class PipeLines: @unchecked Sendable {
        private var bytes = [UInt8]()
        private var oversized = false
        private let source: DispatchSourceRead

        init(_ handle: FileHandle, emit: @escaping @Sendable (String) -> Void) throws {
            let fd = handle.fileDescriptor
            let flags = fcntl(fd, F_GETFL)
            guard flags >= 0, fcntl(fd, F_SETFL, flags | O_NONBLOCK) == 0 else {
                throw POSIXError(POSIXErrorCode(rawValue: errno) ?? .EIO)
            }
            source = DispatchSource.makeReadSource(fileDescriptor: fd,
                queue: DispatchQueue(label: "Nola.managed-host.pipe", qos: .utility))
            source.setEventHandler { [weak self] in self?.drain(fd, emit: emit) }
            // Close only after the last in-flight read, including on stop/restart.
            source.setCancelHandler { try? handle.close() }
            source.resume()
        }

        deinit { source.cancel() }
        func cancel() { source.cancel() }

        private func drain(_ fd: Int32, emit: @Sendable (String) -> Void) {
            var buffer = [UInt8](repeating: 0, count: 4096)
            let count = Darwin.read(fd, &buffer, buffer.count)
            if count < 0 && (errno == EINTR || errno == EAGAIN) { return }
            guard count > 0 else { source.cancel(); return }
            for byte in buffer.prefix(count) {
                if byte == 10 {
                    if !oversized {
                        if bytes.last == 13 { bytes.removeLast() }
                        if let line = String(bytes: bytes, encoding: .utf8) { emit(line) }
                    }
                    bytes.removeAll(keepingCapacity: true)
                    oversized = false
                } else if bytes.count < 16384 {
                    bytes.append(byte)
                } else {
                    oversized = true
                }
            }
        }
    }

    private func closeIO() {
        try? stdinPipe?.fileHandleForWriting.close(); stdinPipe = nil
        stdoutReader?.cancel(); stdoutReader = nil
        stderrReader?.cancel(); stderrReader = nil
        try? stdoutReadHandle?.close(); stdoutReadHandle = nil
    }

    private func stopProcess() {
        closeIO()
        if let stopping = process {
            process = nil
            pendingStop = Task.detached(priority: .userInitiated) {
                MacOwnedChildProcessRegistry.shared.stop(stopping)
                stopping.waitUntilExit()
            }
        }
    }

    private func processDidTerminate(processIdentifier: Int32, status: Int32) {
        guard process?.processIdentifier == processIdentifier else { return }
        if let process { MacOwnedChildProcessRegistry.shared.unregister(process) }
        process = nil; closeIO(); launchRevision &+= 1
        Logger.shared.log(.warn, "MacNolaServer", "Server exited unexpectedly {pid=\(processIdentifier), status=\(status)}")
        state = .failed(String(format: String(localized: "Nola Server stopped unexpectedly with status %d."), status))
    }

    nonisolated private final class StartupStderrBuffer: @unchecked Sendable {
        private let lock = NSLock()
        private var lines: [String] = []
        func append(_ line: String) {
            let trimmed = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !trimmed.isEmpty else { return }
            lock.lock(); defer { lock.unlock() }
            if lines.count < 8 { lines.append(trimmed) }
        }
        func summary() -> String { lock.lock(); defer { lock.unlock() }; return lines.joined(separator: " | ") }
    }

    nonisolated private final class StartupReadCancelFlag: @unchecked Sendable {
        private let lock = NSLock()
        private var cancelled = false
        var isCancelled: Bool { lock.lock(); defer { lock.unlock() }; return cancelled }
        func cancel() { lock.lock(); cancelled = true; lock.unlock() }
    }

    nonisolated private static func readStartupLine(from handle: FileHandle) async throws -> String {
        let fd = handle.fileDescriptor, cancelFlag = StartupReadCancelFlag()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<String, Error>) in
                DispatchQueue.global(qos: .userInitiated).async {
                    var lineBytes: [UInt8] = [], byte: UInt8 = 0
                    while !cancelFlag.isCancelled {
                        var pfd = pollfd(fd: fd, events: Int16(POLLIN), revents: 0)
                        let pollResult = Darwin.poll(&pfd, 1, 50)
                        if pollResult == 0 { continue }
                        if pollResult < 0 {
                            if errno == EINTR { continue }
                            continuation.resume(throwing: MacManagedNolaServerError.invalidHandshake); return
                        }
                        if (pfd.revents & Int16(POLLNVAL)) != 0 {
                            continuation.resume(throwing: cancelFlag.isCancelled ? CancellationError() : MacManagedNolaServerError.invalidHandshake); return
                        }
                        let n = Darwin.read(fd, &byte, 1)
                        if n == 0 {
                            if !lineBytes.isEmpty, let text = String(bytes: lineBytes, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines), text.hasPrefix("{") {
                                continuation.resume(returning: text); return
                            }
                            continuation.resume(throwing: MacManagedNolaServerError.invalidHandshake); return
                        }
                        if n < 0 {
                            if errno == EINTR { continue }
                            continuation.resume(throwing: cancelFlag.isCancelled ? CancellationError() : MacManagedNolaServerError.invalidHandshake); return
                        }
                        if byte == 0x0A {
                            if let text = String(bytes: lineBytes, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines), text.hasPrefix("{") {
                                continuation.resume(returning: text); return
                            }
                            lineBytes.removeAll(keepingCapacity: true)
                        } else { lineBytes.append(byte) }
                    }
                    continuation.resume(throwing: CancellationError())
                }
            }
        } onCancel: { cancelFlag.cancel() }
    }
}

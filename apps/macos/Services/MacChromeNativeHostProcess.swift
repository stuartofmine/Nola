// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import Darwin

nonisolated struct MacChromeMessagingConfiguration: Equatable, Sendable {
    static let defaultPort: UInt16 = 5011
    static let defaultHostID = "chrome-default"
    static let defaultLocalUserID = "mac-local-user"
    static let extensionID = "abebajkkopomanodfidanihmfklgibbo"
    static let chromeWebStoreExtensionID = "jehlokkgfkkahdepoanebeonapkdbbic"
    static let chromeWebStoreURL = URL(string: "https://chromewebstore.google.com/detail/\(chromeWebStoreExtensionID)")!
    static let allowedExtensionIDs = [extensionID, chromeWebStoreExtensionID]

    let serverURL: URL
    let token: String
    let hostID: String
    let localUserID: String
    let fileURL: URL

    static var defaultFileURL: URL {
        MacAppEnvironment.shared.supportRoot
            .appendingPathComponent("Chrome", isDirectory: true)
            .appendingPathComponent("native_browser_host.json")
    }

    static func load(from fileURL: URL = defaultFileURL) -> Self? {
        guard let data = try? Data(contentsOf: fileURL),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let rawServerURL = object["server_url"] as? String,
              let serverURL = URL(string: rawServerURL),
              serverURL.scheme?.lowercased() == "http",
              ["127.0.0.1", "localhost", "::1"].contains(serverURL.host?.lowercased() ?? ""),
              let token = object["token"] as? String,
              !token.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            return nil
        }
        let hostID = nonempty(object["host_id"] as? String) ?? defaultHostID
        let localUserID = nonempty(object["local_user_id"] as? String) ?? defaultLocalUserID
        return Self(
            serverURL: serverURL,
            token: token,
            hostID: hostID,
            localUserID: localUserID,
            fileURL: fileURL
        )
    }

    static func loadOrCreate(
        fileURL: URL = defaultFileURL,
        port: UInt16 = defaultPort
    ) -> Self {
        if let existing = load(from: fileURL),
           existing.serverURL.port == Int(port) {
            return existing
        }
        let token = UUID().uuidString.replacingOccurrences(of: "-", with: "")
            + UUID().uuidString.replacingOccurrences(of: "-", with: "")
        return Self(
            serverURL: URL(string: "http://127.0.0.1:\(port)")!,
            token: token,
            hostID: defaultHostID,
            localUserID: defaultLocalUserID,
            fileURL: fileURL
        )
    }

    static func runtimePort(
        environment: [String: String] = ProcessInfo.processInfo.environment,
        isRunningTests: Bool = MacProcessRuntimePolicy.isRunningTests
    ) -> UInt16 {
        if let configured = environment["NOLA_NATIVE_BROWSER_PORT"].flatMap(UInt16.init) {
            return configured
        }
        return isRunningTests ? 0 : defaultPort
    }

    func persist(fileManager: FileManager = .default) throws {
        try fileManager.createDirectory(
            at: fileURL.deletingLastPathComponent(),
            withIntermediateDirectories: true
        )
        let object: [String: Any] = [
            "server_url": serverURL.absoluteString,
            "token": token,
            "host_id": hostID,
            "local_user_id": localUserID,
            "owner": "NolaMac",
            "owner_pid": getpid()
        ]
        let data = try JSONSerialization.data(
            withJSONObject: object,
            options: [.prettyPrinted, .sortedKeys]
        )
        try data.write(to: fileURL, options: .atomic)
        try fileManager.setAttributes(
            [.posixPermissions: 0o600],
            ofItemAtPath: fileURL.path
        )
    }

    func apply(to environment: inout [String: String]) {
        environment["NOLA_NATIVE_BROWSER_SERVER_URL"] = serverURL.absoluteString
        environment["NOLA_NATIVE_BROWSER_TOKEN"] = token
        environment["NOLA_NATIVE_BROWSER_LOCAL_USER_ID"] = localUserID
        environment["NOLA_NATIVE_BROWSER_HOST_ID"] = hostID
    }

    private static func nonempty(_ value: String?) -> String? {
        let trimmed = value?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? nil : trimmed
    }
}

nonisolated private final class MacChromeHTTPResultBox: @unchecked Sendable {
    var data: Data?
    var response: URLResponse?
    var error: Error?
}

nonisolated enum MacChromeNativeHostProcess {
    static func run(app: Bundle) -> Int32 {
        guard let configuration = loadConfiguration() else {
            log("Native host configuration is unavailable.")
            return 2
        }
        // Chrome owns stdin and can keep it open indefinitely after Nola quits.
        // Bind this host to the GUI instance that published the configuration.
        guard let data = try? Data(contentsOf: configuration.fileURL),
              let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let pid = object["owner_pid"] as? Int32, pid > 1,
              let executable = app.executableURL else { return 0 }
        let owner = DispatchSource.makeProcessSource(identifier: pid, eventMask: .exit, queue: .global())
        owner.setEventHandler { exit(0) }
        owner.activate()
        defer { owner.cancel() }
        var path = [CChar](repeating: 0, count: 4 * Int(MAXPATHLEN))
        guard proc_pidpath(pid, &path, UInt32(path.count)) > 0,
              URL(fileURLWithPath: String(cString: path)).resolvingSymlinksInPath()
                == executable.resolvingSymlinksInPath() else { return 0 }
        let runner = Runner(configuration: configuration)
        return runner.run(app: app)
    }

    private static func loadConfiguration() -> MacChromeMessagingConfiguration? {
        if let rawPath = ProcessInfo.processInfo.environment["NOLA_NATIVE_BROWSER_CONFIG"],
           !rawPath.isEmpty {
            return MacChromeMessagingConfiguration.load(
                from: URL(fileURLWithPath: rawPath)
            )
        }
        return MacChromeMessagingConfiguration.load()
    }

    private static func log(_ message: String) {
        let fileManager = FileManager.default
        let directory = fileManager.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/Logs/Nola", isDirectory: true)
        try? fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        let url = directory.appendingPathComponent("chrome-native-host.log")
        let line = "[\(ISO8601DateFormatter().string(from: .now))] \(message)\n"
        if !fileManager.fileExists(atPath: url.path) {
            try? Data(line.utf8).write(to: url, options: .atomic)
        } else if let handle = try? FileHandle(forWritingTo: url) {
            _ = try? handle.seekToEnd()
            try? handle.write(contentsOf: Data(line.utf8))
            try? handle.close()
        }
    }

    nonisolated private final class Runner: @unchecked Sendable {
        private var configuration: MacChromeMessagingConfiguration
        private let stateLock = NSLock()
        private let writeLock = NSLock()
        private var running = true
        private var capabilities: [String] = []
        private var extensionVersion = ""
        private var lastErrorLogDate: Date = .distantPast
        private let instanceID: String
        private let manifestID: String

        init(configuration: MacChromeMessagingConfiguration) {
            self.configuration = configuration
            let instanceID = UUID().uuidString.replacingOccurrences(of: "-", with: "")
            self.instanceID = instanceID
            self.manifestID = "native-browser:\(configuration.hostID):\(instanceID)"
        }

        func run(app: Bundle) -> Int32 {
            MacChromeNativeHostProcess.log(
                "Starting Mac-owned Chrome Native Messaging host."
            )
            let pollThread = Thread { [weak self] in self?.pollLoop() }
            pollThread.name = "Nola Chrome Native Host Poll"
            pollThread.start()
            while let message = readMessage() {
                let type = (message["type"] as? String)?.lowercased() ?? ""
                switch type {
                case "hello":
                    let values = message["capabilities"] as? [String] ?? []
                    stateLock.lock()
                    capabilities = values
                    extensionVersion = message["extension_version"] as? String ?? ""
                    stateLock.unlock()
                    writeMessage(["type": "host_ready"])
                case "result":
                    guard let commandID = message["command_id"] as? String else { continue }
                    let result = message["result"] as? [String: Any] ?? [
                        "ok": false,
                        "error": String(localized: "Chrome returned an invalid result.", bundle: app)
                    ]
                    _ = post(
                        path: "/api/native-browser/host/result",
                        payload: [
                            "host_id": currentConfiguration().hostID,
                            "instance_id": instanceID,
                            "manifest_id": manifestID,
                            "command_id": commandID,
                            "result": result
                        ],
                        timeout: 12
                    )
                default:
                    continue
                }
            }
            stateLock.lock()
            running = false
            stateLock.unlock()
            MacChromeNativeHostProcess.log("Chrome Native Messaging stream closed.")
            return 0
        }

        private func pollLoop() {
            var backoff = 0.4
            while isRunning {
                stateLock.lock()
                let activeCapabilities = capabilities
                let activeVersion = extensionVersion
                stateLock.unlock()
                guard !activeCapabilities.isEmpty else {
                    Thread.sleep(forTimeInterval: 0.1)
                    continue
                }
                let now = UInt64(Date().timeIntervalSince1970 * 1000)
                let response = post(
                    path: "/api/native-browser/host/poll",
                    payload: [
                        "host_id": currentConfiguration().hostID,
                        "instance_id": instanceID,
                        "manifest_id": manifestID,
                        "manifest_version": 1,
                        "issued_at_ms": now,
                        "expires_at_ms": now + 90_000,
                        "capabilities": activeCapabilities,
                        "extension_version": activeVersion,
                        "wait_sec": 25
                    ],
                    timeout: 35
                )
                if let command = response?["command"] as? [String: Any],
                   response?["type"] as? String == "command" {
                    writeMessage(["type": "command", "command": command])
                    backoff = 0.4
                } else if response != nil {
                    backoff = 0.4
                    Thread.sleep(forTimeInterval: 0.25)
                } else {
                    Thread.sleep(forTimeInterval: backoff)
                    backoff = min(backoff * 1.8, 8)
                }
            }
        }

        private var isRunning: Bool {
            stateLock.lock()
            defer { stateLock.unlock() }
            return running
        }

        private func currentConfiguration() -> MacChromeMessagingConfiguration {
            stateLock.lock()
            defer { stateLock.unlock() }
            return configuration
        }

        private func reloadConfigurationIfChanged() {
            guard let refreshed = MacChromeNativeHostProcess.loadConfiguration() else {
                return
            }
            stateLock.lock()
            let changed = refreshed.token != configuration.token
                || refreshed.serverURL != configuration.serverURL
                || refreshed.hostID != configuration.hostID
            if changed {
                configuration = refreshed
            }
            stateLock.unlock()
            if changed {
                MacChromeNativeHostProcess.log(
                    "Reloaded Chrome Native Messaging host configuration from disk."
                )
            }
        }

        private func logErrorRateLimited(_ message: String) {
            stateLock.lock()
            let now = Date()
            let shouldLog = now.timeIntervalSince(lastErrorLogDate) >= 15
            if shouldLog {
                lastErrorLogDate = now
            }
            stateLock.unlock()
            if shouldLog {
                MacChromeNativeHostProcess.log(message)
            }
        }

        private func post(
            path: String,
            payload: [String: Any],
            timeout: TimeInterval
        ) -> [String: Any]? {
            let activeConfig = currentConfiguration()
            guard let url = URL(string: path, relativeTo: activeConfig.serverURL)?.absoluteURL,
                  let body = try? JSONSerialization.data(withJSONObject: payload) else {
                return nil
            }
            var request = URLRequest(url: url)
            request.httpMethod = "POST"
            request.httpBody = body
            request.timeoutInterval = timeout
            request.setValue("application/json", forHTTPHeaderField: "Content-Type")
            request.setValue(
                activeConfig.token,
                forHTTPHeaderField: "X-Nola-Native-Browser-Token"
            )
            let box = MacChromeHTTPResultBox()
            let semaphore = DispatchSemaphore(value: 0)
            let sessionConfiguration = URLSessionConfiguration.ephemeral
            sessionConfiguration.connectionProxyDictionary = [:]
            let session = URLSession(configuration: sessionConfiguration)
            session.dataTask(with: request) { data, response, error in
                box.data = data
                box.response = response
                box.error = error
                semaphore.signal()
            }.resume()
            guard semaphore.wait(timeout: .now() + timeout + 1) == .success else {
                session.invalidateAndCancel()
                reloadConfigurationIfChanged()
                return nil
            }
            if let error = box.error {
                session.invalidateAndCancel()
                logErrorRateLimited("Chrome bridge request failed: \(error.localizedDescription)")
                reloadConfigurationIfChanged()
                return nil
            }
            guard let http = box.response as? HTTPURLResponse else {
                session.invalidateAndCancel()
                return nil
            }
            if http.statusCode == 401 || http.statusCode == 403 {
                session.invalidateAndCancel()
                logErrorRateLimited("Chrome bridge rejected token (HTTP \(http.statusCode)); reloading configuration.")
                reloadConfigurationIfChanged()
                return nil
            }
            guard (200..<300).contains(http.statusCode),
                  let data = box.data,
                  let object = try? JSONSerialization.jsonObject(with: data)
                    as? [String: Any] else {
                session.invalidateAndCancel()
                logErrorRateLimited("Chrome bridge returned HTTP \(http.statusCode).")
                return nil
            }
            session.finishTasksAndInvalidate()
            return object
        }

        private func readMessage() -> [String: Any]? {
            guard let lengthData = readExactly(4) else { return nil }
            let length = lengthData.withUnsafeBytes {
                UInt32(littleEndian: $0.loadUnaligned(as: UInt32.self))
            }
            guard length > 0, length <= 4 * 1024 * 1024,
                  let body = readExactly(Int(length)),
                  let object = try? JSONSerialization.jsonObject(with: body)
                    as? [String: Any] else {
                return nil
            }
            return object
        }

        private func readExactly(_ count: Int) -> Data? {
            var result = Data()
            while result.count < count {
                guard let chunk = try? FileHandle.standardInput.read(
                    upToCount: count - result.count
                ), !chunk.isEmpty else {
                    return nil
                }
                result.append(chunk)
            }
            return result
        }

        private func writeMessage(_ object: [String: Any]) {
            guard let body = try? JSONSerialization.data(withJSONObject: object),
                  body.count <= 4 * 1024 * 1024 else {
                return
            }
            var length = UInt32(body.count).littleEndian
            let prefix = Data(bytes: &length, count: MemoryLayout<UInt32>.size)
            writeLock.lock()
            defer { writeLock.unlock() }
            try? FileHandle.standardOutput.write(contentsOf: prefix)
            try? FileHandle.standardOutput.write(contentsOf: body)
        }
    }
}

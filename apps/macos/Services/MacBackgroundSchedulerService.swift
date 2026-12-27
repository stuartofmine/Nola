// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Registers the single, bundled, per-user background scheduler agent.

import Foundation
import ServiceManagement

enum MacBackgroundSchedulerService {
    static let label = "com.gaojc.Nola.background-scheduler"
    static let plistName = "\(label).plist"
    private static let registrationIdentityKey = "nola.mac.backgroundScheduler.registrationIdentity"

    private static var foregroundTimer: Timer?
    private static var foregroundProcess: Process?

    static func configure() {
        guard MacProcessRuntimePolicy.allowsStartupIntegrations else { return }
        foregroundTimer?.invalidate()
        foregroundTimer = nil
        // Publish the choice before launchd starts a separate preferences reader.
        if let identifier = Bundle.main.bundleIdentifier {
            CFPreferencesAppSynchronize(identifier as CFString)
        }
        registerIfNeeded()
        if MacProcessRuntimePolicy.backgroundSchedulerEnabled,
           MacProcessRuntimePolicy.allowsPersistentBackgroundSchedulerRegistration,
           status == .enabled { return }

        // Keep schedules working while the GUI is open without a persistent agent.
        foregroundTimer = Timer.scheduledTimer(withTimeInterval: 60, repeats: true) { _ in
            Task { @MainActor in tickIfRunning() }
        }
        tickIfRunning()
    }

    static func stopForeground() {
        foregroundTimer?.invalidate()
        foregroundTimer = nil
        // The application registry terminates the owned tick along with other children.
    }

    @discardableResult
    static func tickIfRunning() -> Bool {
        guard foregroundTimer != nil else { return false }
        if MacProcessRuntimePolicy.backgroundSchedulerEnabled,
           MacProcessRuntimePolicy.allowsPersistentBackgroundSchedulerRegistration,
           status == .enabled {
            // Authorization can arrive later from System Settings.
            stopForeground()
            return false
        }
        guard foregroundProcess?.isRunning != true else { return true }
        guard let host = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime") else { return true }
        let environment = MacAppEnvironment.shared
        let process = Process()
        process.executableURL = host
        process.currentDirectoryURL = environment.scratchWorkspaceURL
        process.arguments = ["scheduler", "tick"]
        process.environment = environment.launchAgentEnvironment(projectURL: environment.scratchWorkspaceURL)
        process.environment?["NOLA_MAC_SCHEDULER_OWNER"] = "worker"
        process.standardInput = FileHandle.nullDevice
        process.standardOutput = FileHandle.nullDevice
        process.terminationHandler = { child in
            MacOwnedChildProcessRegistry.shared.unregister(child)
        }
        do {
            try process.run()
            foregroundProcess = process
            MacOwnedChildProcessRegistry.shared.register(process)
            if !process.isRunning { MacOwnedChildProcessRegistry.shared.unregister(process) }
        } catch {
            record(.warn, "Foreground scheduler failed to start", error: error)
        }
        return true
    }

    static var status: SMAppService.Status {
        SMAppService.agent(plistName: plistName).status
    }

    static func registerIfNeeded() {
        let plistURL = Bundle.main.bundleURL
            .appendingPathComponent("Contents/Library/LaunchAgents", isDirectory: true)
            .appendingPathComponent(plistName)
        let service = SMAppService.agent(plistName: plistName)
        // A development build must never unregister the installed app's job.
        guard MacProcessRuntimePolicy.allowsPersistentBackgroundSchedulerRegistration else { return }
        guard MacProcessRuntimePolicy.backgroundSchedulerEnabled else {
            unregisterStaleService(service)
            return
        }
        guard FileManager.default.fileExists(atPath: plistURL.path) else {
            record(.warn, "Background scheduler plist is missing")
            unregisterStaleService(service)
            return
        }
        guard let appURL = MacBackgroundHelper.executable(in: .main),
              let hostURL = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime"),
              FileManager.default.isExecutableFile(atPath: hostURL.path) else {
            record(.warn, "Background scheduler runtime is incomplete")
            unregisterStaleService(service)
            return
        }
        let identity = registrationIdentity(
            plistURL: plistURL,
            appURL: appURL,
            hostURL: hostURL
        )
        let storedIdentity = UserDefaults.standard.string(forKey: registrationIdentityKey)
        switch service.status {
        case .enabled, .requiresApproval:
            guard storedIdentity != identity else { return }
            do {
                try service.unregister()
                try service.register()
                UserDefaults.standard.set(identity, forKey: registrationIdentityKey)
                record(.info, "Background scheduler registration refreshed")
            } catch {
                record(Self.logLevel(for: error), "Background scheduler refresh failed", error: error)
            }
        case .notRegistered, .notFound:
            do {
                try service.register()
                UserDefaults.standard.set(identity, forKey: registrationIdentityKey)
                record(.info, "Background scheduler registered")
            } catch {
                record(Self.logLevel(for: error), "Background scheduler registration failed", error: error)
            }
        @unknown default:
            return
        }
    }

    private static func unregisterStaleService(_ service: SMAppService) {
        switch service.status {
        case .enabled, .requiresApproval:
            do {
                try service.unregister()
                UserDefaults.standard.removeObject(forKey: registrationIdentityKey)
                record(.info, "Stale background scheduler unregistered")
            } catch {
                record(.warn, "Background scheduler cleanup failed", error: error)
            }
        case .notRegistered, .notFound:
            UserDefaults.standard.removeObject(forKey: registrationIdentityKey)
        @unknown default:
            return
        }
    }

    private static func registrationIdentity(
        plistURL: URL,
        appURL: URL,
        hostURL: URL
    ) -> String {
        let keys: Set<URLResourceKey> = [.contentModificationDateKey, .fileSizeKey]
        let plistValues = try? plistURL.resourceValues(forKeys: keys)
        let hostValues = try? hostURL.resourceValues(forKeys: keys)
        let appValues = try? appURL.resourceValues(forKeys: keys)
        return [
            Bundle.main.bundleURL.standardizedFileURL.path,
            plistURL.standardizedFileURL.path,
            String(plistValues?.fileSize ?? 0),
            String(plistValues?.contentModificationDate?.timeIntervalSince1970 ?? 0),
            appURL.standardizedFileURL.path,
            String(appValues?.fileSize ?? 0),
            String(appValues?.contentModificationDate?.timeIntervalSince1970 ?? 0),
            hostURL.standardizedFileURL.path,
            String(hostValues?.fileSize ?? 0),
            String(hostValues?.contentModificationDate?.timeIntervalSince1970 ?? 0),
        ].joined(separator: "|")
    }

    private static func logLevel(for error: Error) -> Logger.Level {
        let nsError = error as NSError
        // Local ad-hoc / unsigned development builds cannot register SMAppService
        // launch agents (OSStatus -67056 / Codesigning failure loading plist).
        if nsError.code == -67056
            || nsError.localizedDescription.localizedCaseInsensitiveContains("Codesigning failure")
            || nsError.localizedDescription.contains("-67056")
        {
            return .debug
        }
        return .warn
    }

    private static func record(
        _ level: Logger.Level,
        _ message: String,
        error: Error? = nil
    ) {
        var metadata: [String: String]?
        if let error {
            metadata = ["error": error.localizedDescription]
        }
        Logger.shared.log(
            level,
            "MacBackgroundScheduler",
            message,
            metadata: metadata
        )
    }
}

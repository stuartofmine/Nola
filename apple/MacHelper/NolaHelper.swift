// SPDX-License-Identifier: AGPL-3.0-only
import Darwin
import Foundation
import notify

@main
enum NolaHelper {
    static func main() {
        // Resolve runtime and localizations from the outer app, never the current directory.
        let owner = Bundle.main.bundleURL.deletingLastPathComponent()
            .deletingLastPathComponent().deletingLastPathComponent()
        guard let app = Bundle(url: owner), let identifier = app.bundleIdentifier,
              Bundle.main.bundleIdentifier == identifier + ".helper" else { exit(127) }
        switch CommandLine.arguments.dropFirst().first {
        case "--nola-chrome-native-host":
            exit(MacChromeNativeHostProcess.run(app: app))
        case "--nola-background-scheduler", "--nola-background-scheduler-tick":
            guard MacProcessRuntimePolicy.backgroundSchedulerEnabled(forApplication: identifier) else { exit(0) }
            guard let host = app.url(forAuxiliaryExecutable: "nola-runtime") else { exit(127) }
            let scheduler = Scheduler(host: host, identifier: identifier)
            if CommandLine.arguments[1] == "--nola-background-scheduler-tick" {
                scheduler.tick(once: true)
                dispatchMain()
            }
            scheduler.run()
        default:
            exit(EX_USAGE)
        }
    }
}

// All state is confined to the main dispatch queue. Rust owns scheduling,
// occurrence claims and execution. Never keep a GUI, database or model open here.
private final class Scheduler {
    let host: URL
    let identifier: String
    private var child: Process?
    private var pending = false
    private var stopping = false
    private var lastStart = Date.distantPast
    private var token: Int32 = 0
    private let timer = DispatchSource.makeTimerSource(queue: .main)
    private let termination = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)

    init(host: URL, identifier: String) {
        self.host = host
        self.identifier = identifier
    }

    func run() -> Never {
        signal(SIGTERM, SIG_IGN)
        termination.setEventHandler { [self] in stop() }
        termination.activate()
        notify_register_dispatch(MacProcessRuntimePolicy.schedulerWakeNotification, &token, .main) { [self] _ in
            // Notifications are hints only. Limit bursts from other processes.
            if Date().timeIntervalSince(lastStart) >= 5 { tick() }
        }
        // Align checks with cron minute boundaries, even if login was at :59.
        let nextMinute = (Int(Date().timeIntervalSince1970) / 60 + 1) * 60
        timer.schedule(wallDeadline: DispatchWallTime(timespec: timespec(tv_sec: nextMinute, tv_nsec: 0)),
                       repeating: .seconds(60), leeway: .seconds(1))
        timer.setEventHandler { [self] in tick() }
        timer.activate()
        tick()
        dispatchMain()
    }

    private func stop() {
        guard !stopping else { return }
        stopping = true
        guard let child, child.isRunning else { exit(0) }
        // Give Core a chance to persist cancellation before the helper exits.
        child.terminate()
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) {
            if child.isRunning { kill(child.processIdentifier, SIGKILL) }
        }
    }

    func tick(once: Bool = false) {
        guard !stopping else { return }
        guard MacProcessRuntimePolicy.backgroundSchedulerEnabled(forApplication: identifier) else {
            stop()
            return
        }
        guard child == nil else { pending = true; return }
        let environment = MacAppEnvironment.shared
        let process = Process()
        process.executableURL = host
        process.currentDirectoryURL = environment.scratchWorkspaceURL
        process.arguments = ["scheduler", "tick"]
        process.environment = environment.launchAgentEnvironment(projectURL: environment.scratchWorkspaceURL)
        process.environment?["NOLA_MAC_SCHEDULER_OWNER"] = "worker"
        process.standardInput = FileHandle.nullDevice
        if !once { process.standardOutput = FileHandle.nullDevice }
        process.terminationHandler = { [self] finished in
            DispatchQueue.main.async { [self] in
                if stopping { exit(0) }
                if once { exit(finished.terminationStatus) }
                if finished.terminationStatus != 0 {
                    NSLog("Nola scheduler worker exited with status %d", finished.terminationStatus)
                }
                child = nil
                if pending {
                    pending = false
                    tick()
                }
            }
        }
        do {
            try process.run()
            child = process
            lastStart = Date()
        } catch {
            NSLog("Nola background scheduler tick failed: %@", error.localizedDescription)
            if once { exit(126) }
        }
    }
}

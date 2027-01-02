// SPDX-License-Identifier: AGPL-3.0-only
// Wakes the phone for its scheduled tasks and runs them. Core says which ones are due and keeps what came of them.
import BackgroundTasks
import Foundation
import Network
import UIKit

public final class Scheduler {
    public static let taskIdentifier = "com.nola.refresh.daily"
    public static let processingTaskIdentifier = "com.nola.processing.scheduled_url"

    private static let leaseMs: Int64 = 5 * 60 * 1_000
    /// A due task that could not be settled waits this long, so that it does not run in circles.
    private static let pause: TimeInterval = 5 * 60
    private static weak var current: Scheduler?
    private static var registered: Set<String> = []

    /// The system wants one answer for a wake, also when its time runs out.
    nonisolated private final class Answer: @unchecked Sendable {
        private let lock = NSLock()
        private var task: BGTask?
        init(_ task: BGTask) { self.task = task }

        func give(_ success: Bool) {
            lock.withLock { () -> BGTask? in defer { task = nil }; return task }?.setTaskCompleted(success: success)
        }
    }

    private let container: ServiceContainer
    private let network = NWPathMonitor()
    /// Without a network nothing starts. A due task stays due until the phone is online again.
    private var online = true
    private var work: Task<Void, Never>?
    private var tried: [String: Date] = [:]
    private var timer: Task<Void, Never>?
    private var planning = 0
    private var follower: Task<Void, Never>?

    init(container: ServiceContainer) {
        self.container = container
        Self.current = self
        network.pathUpdateHandler = { [weak self] path in
            let online = path.status == .satisfied
            Task { @MainActor in self?.follow(online: online) }
        }
        network.start(queue: .global(qos: .utility))
        // The phone may have slept through a task.
        NotificationCenter.default.addObserver(forName: UIApplication.didBecomeActiveNotification, object: nil, queue: nil) { [weak self] _ in
            Task { @MainActor in await self?.plan() }
        }
        follower = Task { [weak self] in
            let changes = AppleCoreChanges.shared, updates = changes.updates()
            await self?.plan()
            var seen = changes.version(of: [.automations])
            for await _ in updates where changes.version(of: [.automations]) != seen {
                seen = changes.version(of: [.automations])
                await self?.plan()
            }
        }
    }

    /// The system takes these only before the app has launched.
    public static func registerBackgroundTasksEarly() {
        for id in [taskIdentifier, processingTaskIdentifier] where !registered.contains(id) {
            let accepted = BGTaskScheduler.shared.register(forTaskWithIdentifier: id, using: .main) { task in
                if let current { current.wake(task) } else { task.setTaskCompleted(success: false) }
            }
            if accepted { registered.insert(id) } else { Logger.shared.log(.error, "Scheduler", "Background task was not registered", metadata: ["taskId": id]) }
        }
    }

    /// Starts a task now, whatever its schedule says and also while it is off.
    func runNow(_ task: IOSScheduledTask) async throws { try await run(task, due: nil) }

    private func follow(online: Bool) {
        guard self.online != online else { return }
        self.online = online
        Task { await plan() }
    }

    private func wake(_ task: BGTask) {
        let answer = Answer(task)
        task.expirationHandler = {
            answer.give(false)
            Task { @MainActor in await Self.current?.plan() }
        }
        Task {
            await runDue()
            await plan()
            answer.give(true)
        }
    }

    // MARK: - When

    private func tasks() async -> [IOSScheduledTask]? {
        let runtime = container.applicationRuntime
        do { return try await Task.detached { try runtime.scheduledTasks() }.value }
        catch {
            container.logger.log(.error, "Scheduler", "Scheduled tasks could not be read", metadata: ["error": error.localizedDescription])
            return nil
        }
    }

    /// Asks to be woken for the next task. While the app is open a timer does it.
    private func plan() async {
        planning &+= 1
        let mine = planning
        guard let tasks = await tasks(), mine == planning else { return }
        timer?.cancel()
        timer = nil
        let now = Date()
        let next = tasks.compactMap { task -> Date? in
            guard task.dueAtMs != nil else { return task.next }
            return tried[task.id].map { max(now, $0.addingTimeInterval(Self.pause)) } ?? now
        }.min()
        let wakes = BGTaskScheduler.shared
        for id in Self.registered { wakes.cancel(taskRequestWithIdentifier: id) }
        guard let next else { return }
        // What runs now plans again when it is done.
        if online, work == nil {
            timer = Task { [weak self] in
                // Sleeps in parts: the clock can be changed meanwhile, and a phone that wakes up catches up.
                while case let left = next.timeIntervalSinceNow, left > 0 {
                    do { try await Task.sleep(for: .seconds(min(left, 60))) } catch { return }
                }
                guard let self, !Task.isCancelled else { return }
                timer = nil
                await runDue()
                await plan()
            }
        }
        guard UIApplication.shared.backgroundRefreshStatus == .available else { return }
        let refresh = BGAppRefreshTaskRequest(identifier: Self.taskIdentifier)
        // It gets more time than a refresh, for a long answer.
        let processing = BGProcessingTaskRequest(identifier: Self.processingTaskIdentifier)
        processing.requiresNetworkConnectivity = true
        for request in [refresh, processing] as [BGTaskRequest] where Self.registered.contains(request.identifier) {
            request.earliestBeginDate = next
            do { try wakes.submit(request) }
            catch { container.logger.log(.warn, "Scheduler", "The system does not wake Nola", metadata: ["taskId": request.identifier, "error": error.localizedDescription]) }
        }
    }

    // MARK: - Running

    /// A second caller waits for the first.
    private func runDue() async {
        if let work { return await work.value }
        let all = Task { await runAll() }
        work = all
        await all.value
        work = nil
    }

    private func runAll() async {
        guard online else { return }
        for task in await tasks() ?? [] {
            guard let due = task.dueAtMs else { continue }
            if let last = tried[task.id], Date() < last.addingTimeInterval(Self.pause) { continue }
            tried[task.id] = Date()
            do { try await run(task, due: due) }
            catch { container.logger.log(.error, "Scheduler", "Scheduled task did not start", metadata: ["taskId": task.id, "error": error.localizedDescription]) }
        }
        // In the background, the system stops the app as soon as this ends.
        await AppleNotices.shared.take()
    }

    /// Claims one run, looks whether its source has news, and hands it to the agent. It throws only when there is no run.
    private func run(_ task: IOSScheduledTask, due: Int64?) async throws {
        func now() -> Int64 { Int64(Date().timeIntervalSince1970 * 1_000) }
        let runtime = container.applicationRuntime, started = now()
        let run = try runtime.enqueueAutomationRun(AppleCanonicalAutomationRun(
            id: UUID().uuidString, automationID: task.id, definitionRevision: task.revision,
            occurrenceKey: "\(task.id):\(due.map(String.init) ?? UUID().uuidString)", trigger: due == nil ? "manual" : "schedule",
            status: "queued", attempt: 0, workerID: nil, leaseToken: nil, leaseUntilMs: nil, scheduledForMs: due ?? started,
            startedAtMs: nil, finishedAtMs: nil, nextRetryAtMs: nil, resultJSON: nil, errorJSON: nil, createdAtMs: started, updatedAtMs: started))
        let lease = AppleAutomationExecutionLease(occurrenceID: run.id, definitionRevision: run.definitionRevision,
            workerID: "ios:\(ProcessInfo.processInfo.processIdentifier)", leaseToken: UUID().uuidString)
        guard try runtime.claimAutomationRun(id: run.id, workerID: lease.workerID, leaseToken: lease.leaseToken, nowMs: started, leaseUntilMs: started + Self.leaseMs) else { return }
        let heartbeat = Task {
            while !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(30)) } catch { return }
                let at = now()
                guard (try? runtime.heartbeatAutomationRun(id: run.id, leaseToken: lease.leaseToken, nowMs: at, leaseUntilMs: at + Self.leaseMs)) != false else { return }
            }
        }
        defer { heartbeat.cancel() }
        do {
            guard let chat = container.chatManager else { throw AgentCoreRuntimeError.core("ChatManager is unavailable") }
            let identity = try runtime.observeAutomationExecution(occurrenceID: run.id).identity
            guard try await hasNews(task, owner: identity.conversationID) else {
                _ = try runtime.observeAutomationWorker(lease: lease, observation: .skipped, observedAtMs: now())
                return
            }
            let spec = task.spec
            _ = try await chat.processScheduledAction(spec.prompt, execution: identity, lease: lease, spec: spec)
        } catch {
            container.logger.log(.error, "Scheduler", "Scheduled task failed", metadata: ["runId": run.id, "error": error.localizedDescription])
            // Core takes this only before a turn has begun. After that it sees itself how the turn ended.
            let noted = try? runtime.observeAutomationWorker(lease: lease, observation: .launchFailed(detail: error.localizedDescription), observedAtMs: now())
            if noted != true { _ = try? runtime.reconcileAutomationExecution(occurrenceID: run.id, reconciledAtMs: now()) }
        }
    }

    /// A task without a source always has something to do. Of a calendar or a feed only the days around now count.
    private func hasNews(_ task: IOSScheduledTask, owner: String) async throws -> Bool {
        guard let id = task.sourceID else { return true }
        guard let fetcher = container.urlFetcher, let source = fetcher.sources.first(where: { $0.id.uuidString.caseInsensitiveCompare(id) == .orderedSame }) else {
            throw AgentCoreRuntimeError.core("Data source does not exist")
        }
        let runtime = container.applicationRuntime, spec = task.spec
        func check() throws {
            let model = try ChatManager.scheduledModel(for: spec, using: runtime)
            try IOSDataSourceTools(fetcher: fetcher, model: model.coreName, offeredIDs: [id]).requireScheduledRead(sourceID: id, owner: owner, runtime: runtime)
        }
        try check()
        let week: TimeInterval = 7 * 24 * 3_600, now = Date()
        let events = try await fetcher.fetchEvents(from: source)
        // It may have been taken away during the read.
        try check()
        return events.contains { event in event.date.map { abs($0.timeIntervalSince(now)) <= week } ?? true }
    }
}

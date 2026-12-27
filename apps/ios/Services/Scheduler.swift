// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements Scheduler logic in the iOS service layer.
// - Interfaces:
//   - Scheduler
// - APIs:
//   - none
//
//
//  Scheduler.swift
//  Nola
//
//  Background task scheduling and notification management.
//

import Foundation
import CryptoKit

nonisolated struct MemoryWorkerWakeSchedulingPolicy {
    static let minimumLeadTime: TimeInterval = 60
    static let scheduledActionLeadTime: TimeInterval = 10 * 60
    static let retryDelay: TimeInterval = 60
    static let maximumRetryAttempts = 3

    static func nextRefreshDate(now: Date, daily: Date, scheduledAction: Date?, memoryWorker: Date?) -> Date {
        [daily, scheduledAction, memoryWorker].compactMap { $0 }.map { max(now.addingTimeInterval(minimumLeadTime), $0) }.min() ?? daily
    }

    static func nextProcessingDate(now: Date, scheduledAction: Date?, memoryWorker: Date?) -> Date? {
        guard let earliest = [scheduledAction?.addingTimeInterval(-scheduledActionLeadTime), memoryWorker].compactMap({ $0 }).min() else { return nil }
        return max(now.addingTimeInterval(minimumLeadTime), earliest)
    }

    static func nextMemoryWorkerAttempt(now: Date, report: IOSMemoryWorkerRunReport, jobBudget: Int, retryAttemptCount: Int) -> Date? {
        if report.retryScheduled > 0 { return retryAttemptCount <= maximumRetryAttempts ? now.addingTimeInterval(retryDelay) : nil }
        return report.attempted >= jobBudget ? now.addingTimeInterval(retryDelay) : nil
    }
}

nonisolated struct ScheduledURLActionAgentRequest {
    let prompt: String
    let referenceComponent: AgentCoreContextComponent

    static func configuredPrompt(userPrompt: String?) -> String {
        if let prompt = userPrompt?.trimmingCharacters(in: .whitespacesAndNewlines), !prompt.isEmpty { return prompt }
        return "Briefly summarize the supplied data in \(Locale.preferredLanguages.first ?? "en"). Report only facts supported by the source."
    }

    static func make(actionId: String, sourceName: String, sourceURL: String, userPrompt: String?, observedAt: Date, candidates: [ModelInput.Candidate]) throws -> Self {
        struct Reference: Encodable { let sourceName, sourceURL: String; let candidates: [ModelInput.Candidate] }
        let data = try AppleJSONCodec.encoder.encode(Reference(sourceName: sourceName, sourceURL: sourceURL, candidates: candidates))
        guard let content = String(data: data, encoding: .utf8) else { throw AgentCoreRuntimeError.invalidUTF8 }
        return Self(
            prompt: configuredPrompt(userPrompt: userPrompt),
            referenceComponent: AgentCoreContextComponent(
                kind: .document, id: actionId, content: .string(content),
                source: AgentCoreContextComponentSource(platform: .ios, uri: sourceURL, title: sourceName, mimeType: "application/json",
                    observedAt: AppleJSONCodec.iso8601String(from: observedAt), authorization: "available")
            )
        )
    }
}
import BackgroundTasks
import UserNotifications
#if os(iOS)
import UIKit
#endif
import Dispatch

/// Manages daily summary scheduling via BGAppRefreshTask.
public final class Scheduler {
    public static let taskIdentifier = "com.nola.refresh.daily"
    public static let processingTaskIdentifier = "com.nola.processing.scheduled_url"
    
    // Shared handler reference for early registration in NolaApp.init
    private static var sharedHandler: ((BGAppRefreshTask) -> Void)?
    private static var sharedProcessingHandler: ((BGProcessingTask) -> Void)?
    private static var backgroundRegistrationAttempted = false
    private static var refreshTaskRegistered = false
    private static var processingTaskRegistered = false
    private static let memoryWorkerWakeDateKey = "scheduler.memory_worker.wake_date"
    private static let memoryWorkerRetryAttemptCountKey = "scheduler.memory_worker.retry_attempt_count"
    private static let memoryWorkerJobBudget = 2
    
    private let container: ServiceContainer
    private let preprocessor: EventPreprocessor
    private let rules: RulesEngine
    private var foregroundScheduledURLTimer: DispatchSourceTimer?
    private var foregroundScheduledURLFireDate: Date?

    /// Concurrency guard for the heavy pipeline (`performSummary` /
    /// `executeScheduledURLActions`). Background-refresh, background-processing,
    /// and the foreground timer can all fire near-simultaneously; without this
    /// lock the same actions execute multiple times in parallel, double-write the
    /// run history file, and re-fire notifications past the dedup window race.
    private let runLock = NSLock()
    private var isRunning: Bool = false

    /// Acquire run lock or return false if already running. Caller must call
    /// `releaseRunLock()` when the run finishes (success or failure).
    private func tryAcquireRunLock(reason: String) -> Bool {
        runLock.lock(); defer { runLock.unlock() }
        if isRunning {
            container.logger.log(.info, "Scheduler", "Skip overlapping run", metadata: ["reason": reason])
            return false
        }
        isRunning = true
        return true
    }

    private func releaseRunLock() {
        runLock.lock(); defer { runLock.unlock() }
        isRunning = false
    }

    private func backgroundRefreshStatusName() -> String {
        #if canImport(UIKit)
        switch UIApplication.shared.backgroundRefreshStatus {
        case .available: return "available"
        case .denied: return "denied"
        case .restricted: return "restricted"
        @unknown default: return "unknown"
        }
        #else
        return "unknown"
        #endif
    }
    
    public init(
        container: ServiceContainer,
        preprocessor: EventPreprocessor = EventPreprocessor(),
        rules: RulesEngine = RulesEngine()
    ) {
        self.container = container
        self.preprocessor = preprocessor
        self.rules = rules
        
        // Set the shared handler so NolaApp.init can use it
        Self.sharedHandler = { [weak self] task in
            self?.handleBackgroundRefresh(task: task)
        }

        Self.sharedProcessingHandler = { [weak self] task in
            self?.handleBackgroundProcessing(task: task)
        }
    }
    
    private func applicationStateName() -> String {
        #if canImport(UIKit)
        switch UIApplication.shared.applicationState {
        case .active: return "active"; case .inactive: return "inactive"; case .background: return "background"
        @unknown default: return "unknown"
        }
        #else
        return "unknown"
        #endif
    }

    private static func bgTaskErrorDescription(_ error: NSError) -> String {
        switch BGTaskScheduler.Error.Code(rawValue: error.code) {
        case .unavailable: return NSLocalizedString("autogen.Scheduler.84908629", comment: "AUTOGEN")
        case .tooManyPendingTaskRequests: return NSLocalizedString("autogen.Scheduler.8e8892f4", comment: "AUTOGEN")
        case .notPermitted: return NSLocalizedString("autogen.Scheduler.a1191dd3", comment: "AUTOGEN")
        default: return error.localizedDescription
        }
    }

    private static func registerBGTask<T: BGTask>(
        identifier: String, expectedType: T.Type, missingHandlerKey: String,
        successKey: String, failureKey: String, handlerProvider: @escaping () -> ((T) -> Void)?
    ) -> Bool {
        let registered = BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: nil) { task in
            guard let handler = handlerProvider() else {
                Logger().log(.error, "Scheduler", NSLocalizedString(missingHandlerKey, comment: "AUTOGEN"),
                             metadata: ["taskId": task.identifier, "hint": "Ensure ServiceContainer initializes scheduler during app launch"])
                task.setTaskCompleted(success: false); return
            }
            guard let typed = task as? T else {
                Logger().log(.error, "Scheduler", "Registered task returned unexpected BGTask type",
                             metadata: ["taskId": task.identifier, "actualTaskType": String(describing: type(of: task)), "expectedTaskType": String(describing: expectedType)])
                task.setTaskCompleted(success: false); return
            }
            handler(typed)
        }
        Logger().log(registered ? .info : .error, "Scheduler", NSLocalizedString(registered ? successKey : failureKey, comment: "AUTOGEN"), metadata: ["taskId": identifier])
        return registered
    }

    public static func registerBackgroundTasksEarly() {
        guard !backgroundRegistrationAttempted else { return }
        backgroundRegistrationAttempted = true
        refreshTaskRegistered = registerBGTask(identifier: taskIdentifier, expectedType: BGAppRefreshTask.self,
            missingHandlerKey: "autogen.Scheduler.abcf95e0", successKey: "autogen.Scheduler.0f36e286", failureKey: "autogen.Scheduler.bc2069f7") { sharedHandler }
        processingTaskRegistered = registerBGTask(identifier: processingTaskIdentifier, expectedType: BGProcessingTask.self,
            missingHandlerKey: "autogen.Scheduler.e74c7118", successKey: "autogen.Scheduler.f9a58c29", failureKey: "autogen.Scheduler.d7afabe9") { sharedProcessingHandler }
    }

    /// Schedule next background refresh (target time window).
    public func scheduleNextRefresh(targetHour: Int = 8) {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Self.taskIdentifier)
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Self.processingTaskIdentifier)

        let now = Date()
        let nextDaily = nextDailySummaryDate(targetHour: targetHour, from: now)
        let nextScheduled = nextScheduledURLActionDate(from: now)
        let nextMemoryWorker = pendingMemoryWorkerWakeDate()
        let nextRun = MemoryWorkerWakeSchedulingPolicy.nextRefreshDate(now: now, daily: nextDaily, scheduledAction: nextScheduled, memoryWorker: nextMemoryWorker)
        let request = BGAppRefreshTaskRequest(identifier: Self.taskIdentifier)
        request.earliestBeginDate = nextRun

        let bgRefreshStatusName = backgroundRefreshStatusName()
        let appState = applicationStateName()
        #if canImport(UIKit)
        let bgRefreshStatusRaw = String(UIApplication.shared.backgroundRefreshStatus.rawValue)
        let shouldAttemptBGTaskScheduling = UIApplication.shared.backgroundRefreshStatus == .available
        let lowPowerMode = ProcessInfo.processInfo.isLowPowerModeEnabled ? "true" : "false"
        if !shouldAttemptBGTaskScheduling {
            container.logger.log(.warn, "Scheduler", "Background App Refresh is disabled/restricted; BGTask execution is not expected", metadata: [
                "backgroundRefreshStatus": bgRefreshStatusRaw, "backgroundRefreshStatusName": bgRefreshStatusName,
                "lowPowerMode": lowPowerMode, "appState": appState,
                "hint": "Check Settings > General > Background App Refresh (global + per-app), and Low Power Mode"
            ])
        }
        #else
        let bgRefreshStatusRaw = "unknown", shouldAttemptBGTaskScheduling = false, lowPowerMode = "unknown"
        #endif

        container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.dad3a85e", comment: "AUTOGEN"), metadata: [
            "now": AppleJSONCodec.iso8601String(from: now), "nextRun": AppleJSONCodec.iso8601String(from: nextRun),
            "nextRunHuman": nextRun.formatted(date: .abbreviated, time: .shortened),
            "untilNextRunSec": String(Int(max(0, nextRun.timeIntervalSince(now)).rounded())),
            "nextDaily": AppleJSONCodec.iso8601String(from: nextDaily),
            "nextScheduledAction": nextScheduled.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none",
            "nextMemoryWorker": nextMemoryWorker.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none",
            "hasURLFetcher": "\(container.urlFetcher != nil)", "targetHour": "\(targetHour)",
            "backgroundRefreshStatus": bgRefreshStatusRaw, "backgroundRefreshStatusName": bgRefreshStatusName,
            "lowPowerMode": lowPowerMode, "appState": appState
        ])

        if shouldAttemptBGTaskScheduling && Self.refreshTaskRegistered {
            do {
                try BGTaskScheduler.shared.submit(request)
                container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.dc971e08", comment: "AUTOGEN"), metadata: [
                    "target": "\(targetHour):00",
                    "earliestBegin": request.earliestBeginDate?.formatted(date: .abbreviated, time: .shortened) ?? "none",
                    "earliestBeginISO": request.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none"
                ])
                BGTaskScheduler.shared.getPendingTaskRequests { requests in
                    let pendingRefresh = requests.filter { $0.identifier == Self.taskIdentifier }
                    let pendingProcessing = requests.filter { $0.identifier == Self.processingTaskIdentifier }
                    let metadata = [
                        "totalPending": String(requests.count), "pendingRefresh": String(pendingRefresh.count),
                        "nextRefreshEarliestISO": pendingRefresh.first?.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none",
                        "pendingProcessing": String(pendingProcessing.count),
                        "nextProcessingEarliestISO": pendingProcessing.first?.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none"
                    ]
                    Task { @MainActor in self.container.logger.log(.debug, "Scheduler", "BGTask pending requests", metadata: metadata) }
                }
            } catch let error as NSError {
                container.logger.log(.error, "Scheduler", NSLocalizedString("autogen.Scheduler.f88048d7", comment: "AUTOGEN"), metadata: [
                    "error": Self.bgTaskErrorDescription(error), "code": "\(error.code)", "taskId": Self.taskIdentifier,
                    "earliestBeginISO": request.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none"
                ])
            }
        } else {
            container.logger.log(.info, "Scheduler", "Skipped background refresh submission", metadata: [
                "registered": String(Self.refreshTaskRegistered), "target": "\(targetHour):00",
                "earliestBeginISO": request.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none",
                "backgroundRefreshStatus": bgRefreshStatusRaw, "backgroundRefreshStatusName": bgRefreshStatusName
            ])
        }

        if shouldAttemptBGTaskScheduling, Self.processingTaskRegistered,
           let processingDate = MemoryWorkerWakeSchedulingPolicy.nextProcessingDate(now: now, scheduledAction: nextScheduled, memoryWorker: nextMemoryWorker) {
            let processingRequest = BGProcessingTaskRequest(identifier: Self.processingTaskIdentifier)
            processingRequest.requiresNetworkConnectivity = true
            processingRequest.requiresExternalPower = false
            processingRequest.earliestBeginDate = processingDate
            container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.67c471a2", comment: "AUTOGEN"), metadata: [
                "now": AppleJSONCodec.iso8601String(from: now),
                "nextScheduledAction": nextScheduled.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none",
                "nextMemoryWorker": nextMemoryWorker.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none",
                "earliestBeginISO": AppleJSONCodec.iso8601String(from: processingDate),
                "untilEarliestSec": String(Int(max(0, processingDate.timeIntervalSince(now)).rounded())), "requiresNetwork": "true"
            ])
            do {
                try BGTaskScheduler.shared.submit(processingRequest)
                container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.61d32f61", comment: "AUTOGEN"), metadata: [
                    "earliestBegin": processingRequest.earliestBeginDate?.formatted(date: .abbreviated, time: .shortened) ?? "none",
                    "earliestBeginISO": processingRequest.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none"
                ])
            } catch let error as NSError {
                container.logger.log(.warn, "Scheduler", NSLocalizedString("autogen.Scheduler.141780c1", comment: "AUTOGEN"), metadata: [
                    "error": Self.bgTaskErrorDescription(error), "code": "\(error.code)", "taskId": Self.processingTaskIdentifier,
                    "earliestBeginISO": processingRequest.earliestBeginDate.map { AppleJSONCodec.iso8601String(from: $0) } ?? "none"
                ])
            }
        }
        scheduleForegroundScheduledURLTimer(nextScheduled: nextScheduled)
    }

    private func scheduleForegroundScheduledURLTimer(nextScheduled: Date?) {
        guard container.urlFetcher != nil, let nextScheduled else {
            foregroundScheduledURLTimer?.cancel(); foregroundScheduledURLTimer = nil; foregroundScheduledURLFireDate = nil; return
        }
        if let existing = foregroundScheduledURLFireDate, abs(existing.timeIntervalSince(nextScheduled)) < 1 { return }
        foregroundScheduledURLTimer?.cancel()
        foregroundScheduledURLFireDate = nextScheduled
        container.logger.log(.debug, "Scheduler", "Scheduled foreground timer for scheduled URL actions", metadata: [
            "fireAtISO": AppleJSONCodec.iso8601String(from: nextScheduled), "fireAtHuman": nextScheduled.formatted(date: .abbreviated, time: .shortened)
        ])
        let timer = DispatchSource.makeTimerSource(queue: .main)
        timer.schedule(deadline: DispatchTime.now() + max(0, nextScheduled.timeIntervalSinceNow), leeway: .seconds(1))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            self.container.logger.log(.info, "Scheduler", "Foreground timer fired for scheduled URL actions", metadata: [
                "nowISO": AppleJSONCodec.iso8601String(from: Date()), "appState": self.applicationStateName()
            ])
            Task { [weak self] in
                guard let self, self.tryAcquireRunLock(reason: "ForegroundTimer") else { return }
                defer { self.releaseRunLock() }
                let week: TimeInterval = 7 * 24 * 3600
                _ = await self.executeScheduledURLActions(isBackground: false, pastWindow: week, futureWindow: week, sourcesOverride: nil, respectQuietHours: true, dedupeKeyMode: .scheduled)
                self.scheduleNextRefresh()
            }
        }
        foregroundScheduledURLTimer = timer
        timer.resume()
    }

    // MARK: - Next-run calculation

    private func nextDailySummaryDate(targetHour: Int, from now: Date) -> Date {
        let cal = Calendar.current
        var c = cal.dateComponents([.year, .month, .day], from: now)
        c.hour = targetHour; c.minute = 0; c.second = 0
        if let today = cal.date(from: c), today > now { return today }
        let tomorrow = cal.date(byAdding: .day, value: 1, to: now) ?? now.addingTimeInterval(86_400)
        var tc = cal.dateComponents([.year, .month, .day], from: tomorrow)
        tc.hour = targetHour; tc.minute = 0; tc.second = 0
        return cal.date(from: tc) ?? tomorrow
    }

    private func nextScheduledURLActionDate(from now: Date) -> Date? {
        guard let fetcher = container.urlFetcher else { return nil }
        let scheduledSources = fetcher.getConfiguredScheduledSources()
        guard !scheduledSources.isEmpty else { return nil }
        let tz = TimeZone.current
        container.logger.log(.debug, "Scheduler", "Computing scheduled URL candidates", metadata: [
            "now": AppleJSONCodec.iso8601String(from: now), "timeZone": tz.identifier,
            "tzOffsetSec": String(tz.secondsFromGMT(for: now)), "sources": String(scheduledSources.count)
        ])
        var best: Date?
        for source in scheduledSources {
            guard let freq = ScheduledTimeParser.normalizeFrequency(source.scheduleFrequency), freq != "manual" else { continue }
            if freq == "once", let targetDate = source.scheduledDate {
                if let lastFetch = source.lastFetchDate, lastFetch >= targetDate.addingTimeInterval(-300) { continue }
                let candidate = max(targetDate, now)
                if best == nil || candidate < best! { best = candidate }
                continue
            }
            guard let candidate = source.recurringPlan?.next(after: now) else { continue }
            if best == nil || candidate < best! {
                best = candidate
                container.logger.log(.debug, "Scheduler", "Scheduled URL best updated", metadata: [
                    "best": AppleJSONCodec.iso8601String(from: candidate), "sourceId": source.id.uuidString, "sourceName": source.name
                ])
            }
        }
        container.logger.log(.debug, "Scheduler", best == nil ? "No eligible scheduled URL action time" : "Next scheduled URL action computed",
                             metadata: best.map { ["now": AppleJSONCodec.iso8601String(from: now), "best": AppleJSONCodec.iso8601String(from: $0), "sources": String(scheduledSources.count)] } ?? ["sources": String(scheduledSources.count)])
        return best
    }

    public func generateSummaryNow() async throws {
        container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.af60885d", comment: "AUTOGEN"))
        try await performSummary(isBackground: false)
    }

    public func runScheduledURLActionsNow() async -> Bool {
        guard let fetcher = container.urlFetcher else { return false }
        let sources = fetcher.sources.filter { $0.enabled && $0.isScheduledAutomation }
        guard !sources.isEmpty else { container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.0df7a9f3", comment: "AUTOGEN")); return false }
        container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.700374cd", comment: "AUTOGEN"), metadata: ["sources": "\(sources.count)"])
        let week: TimeInterval = 7 * 24 * 3600
        _ = await executeScheduledURLActions(isBackground: false, pastWindow: week, futureWindow: week, sourcesOverride: sources, respectQuietHours: false, dedupeKeyMode: .manualPerRun)
        return true
    }

    public func runScheduledURLActionNow(sourceId: UUID) async -> String? {
        guard let fetcher = container.urlFetcher else { return nil }
        guard let source = fetcher.sources.first(where: { $0.id == sourceId }) else {
            container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.c17e8c5b", comment: "AUTOGEN"), metadata: ["sourceId": sourceId.uuidString]); return nil
        }
        guard source.enabled else {
            container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.f7092ea4", comment: "AUTOGEN"), metadata: ["source": source.name, "sourceId": sourceId.uuidString]); return nil
        }
        guard source.isScheduledAutomation else {
            container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.04018530", comment: "AUTOGEN"), metadata: ["source": source.name, "sourceId": sourceId.uuidString]); return nil
        }
        container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.dfdee7e7", comment: "AUTOGEN"), metadata: ["source": source.name, "sourceId": sourceId.uuidString])
        let week: TimeInterval = 7 * 24 * 3600, runID = UUID().uuidString
        _ = await executeScheduledURLActions(isBackground: false, pastWindow: week, futureWindow: week, sourcesOverride: [source], respectQuietHours: false, dedupeKeyMode: .manualPerRun, manualRunID: runID)
        return runID
    }
    
    // MARK: - Private

    nonisolated private final class BackgroundTaskCompletionState: @unchecked Sendable {
        private let lock = NSLock()
        private var isExpired = false
        private var didComplete = false

        var expired: Bool {
            lock.withLock { isExpired }
        }

        func expire() -> Bool {
            lock.withLock {
                isExpired = true
                guard !didComplete else { return false }
                didComplete = true
                return true
            }
        }

        func completeIfActive() -> Bool {
            lock.withLock {
                guard !didComplete, !isExpired else { return false }
                didComplete = true
                return true
            }
        }
    }

    /// Persist a near-term wake independently of daily summaries and URL actions.
    /// BGTask requests are best-effort, while this deadline survives app relaunches
    /// and is re-submitted whenever the scheduler recalculates its next run.
    public func scheduleMemoryWorkerWake(after delay: TimeInterval = 60) {
        let defaults = UserDefaults.standard
        let requested = Date().addingTimeInterval(max(delay, MemoryWorkerWakeSchedulingPolicy.minimumLeadTime))
        let existing = pendingMemoryWorkerWakeDate()
        defaults.set(min(existing ?? requested, requested).timeIntervalSince1970, forKey: Self.memoryWorkerWakeDateKey)
        defaults.set(0, forKey: Self.memoryWorkerRetryAttemptCountKey)
        scheduleNextRefresh()
    }

    private func pendingMemoryWorkerWakeDate() -> Date? {
        let timestamp = UserDefaults.standard.double(forKey: Self.memoryWorkerWakeDateKey)
        guard timestamp > 0 else { return nil }
        return Date(timeIntervalSince1970: timestamp)
    }

    private func recordMemoryWorkerAttempt(_ report: IOSMemoryWorkerRunReport) {
        guard pendingMemoryWorkerWakeDate() != nil else { return }
        let defaults = UserDefaults.standard
        let retryAttempts = report.retryScheduled > 0
            ? defaults.integer(forKey: Self.memoryWorkerRetryAttemptCountKey) + 1
            : 0
        if let next = MemoryWorkerWakeSchedulingPolicy.nextMemoryWorkerAttempt(
            now: Date(),
            report: report,
            jobBudget: Self.memoryWorkerJobBudget,
            retryAttemptCount: retryAttempts
        ) {
            defaults.set(next.timeIntervalSince1970, forKey: Self.memoryWorkerWakeDateKey)
            defaults.set(retryAttempts, forKey: Self.memoryWorkerRetryAttemptCountKey)
        } else {
            defaults.removeObject(forKey: Self.memoryWorkerWakeDateKey)
            defaults.removeObject(forKey: Self.memoryWorkerRetryAttemptCountKey)
        }
    }
    
    private func runBackgroundTask(
        _ task: BGTask, reason: String, startKey: String, expireKey: String, expiredSkipKey: String,
        body: @escaping () async throws -> Void
    ) {
        container.logger.log(.info, "Scheduler", NSLocalizedString(startKey, comment: "AUTOGEN"),
                             metadata: ["taskId": task.identifier, "time": Date().formatted(date: .omitted, time: .complete)])
        let completionState = BackgroundTaskCompletionState()
        task.expirationHandler = {
            let shouldComplete = completionState.expire()
            self.container.logger.log(.warn, "Scheduler", NSLocalizedString(expireKey, comment: "AUTOGEN"))
            if shouldComplete { task.setTaskCompleted(success: false) }
            self.scheduleNextRefresh()
        }
        Task {
            var success = false
            defer {
                if completionState.completeIfActive() {
                    task.setTaskCompleted(success: success)
                    scheduleNextRefresh()
                }
            }
            guard tryAcquireRunLock(reason: reason) else { success = true; return }
            defer { releaseRunLock() }
            guard !completionState.expired else {
                container.logger.log(.warn, "Scheduler", NSLocalizedString(expiredSkipKey, comment: "AUTOGEN"))
                return
            }
            do { try await body(); success = true }
            catch { container.logger.log(.error, "Scheduler", NSLocalizedString("autogen.Scheduler.3a8e3c6a", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription]) }
        }
    }

    private func handleBackgroundRefresh(task: BGAppRefreshTask) {
        Task {
            let s = await UNUserNotificationCenter.current().notificationSettings()
            self.container.logger.log(.debug, "Scheduler", "Notification settings snapshot", metadata: [
                "authStatus": "\(s.authorizationStatus.rawValue)", "alertSetting": "\(s.alertSetting.rawValue)",
                "soundSetting": "\(s.soundSetting.rawValue)", "badgeSetting": "\(s.badgeSetting.rawValue)"
            ])
        }
        runBackgroundTask(task, reason: "BGAppRefresh", startKey: "autogen.Scheduler.3f737a0e", expireKey: "autogen.Scheduler.6709783d", expiredSkipKey: "autogen.Scheduler.176d4835") {
            self.container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.d5152143", comment: "AUTOGEN"),
                                      metadata: ["quietHours": "\(self.rules.isQuietHours())", "hasURLFetcher": "\(self.container.urlFetcher != nil)"])
            try await self.performSummary(isBackground: true)
            await self.processPendingMemoryWorkers(reason: "BGAppRefresh")
            self.container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.c9e93c9b", comment: "AUTOGEN"))
        }
    }

    private func handleBackgroundProcessing(task: BGProcessingTask) {
        runBackgroundTask(task, reason: "BGProcessing", startKey: "autogen.Scheduler.ed22106a", expireKey: "autogen.Scheduler.7e3b2c88", expiredSkipKey: "autogen.Scheduler.aae7761e") {
            await self.processPendingMemoryWorkers(reason: "BGProcessing")
            let now = Date()
            if let next = self.nextScheduledURLActionDate(from: now), now < next.addingTimeInterval(-60) {
                self.container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.7704a080", comment: "AUTOGEN"),
                                          metadata: ["now": AppleJSONCodec.iso8601String(from: now), "nextScheduledAction": AppleJSONCodec.iso8601String(from: next)])
                return
            }
            self.container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.1c5c5747", comment: "AUTOGEN"),
                                      metadata: ["hasURLFetcher": "\(self.container.urlFetcher != nil)", "quietHours": "\(self.rules.isQuietHours())"])
            let week: TimeInterval = 7 * 24 * 3600
            _ = await self.executeScheduledURLActions(isBackground: true, pastWindow: week, futureWindow: week)
            self.container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.1c099943", comment: "AUTOGEN"))
        }
    }
    
    private func performSummary(isBackground: Bool = false) async throws {
        let pastWindow: TimeInterval = 7 * 24 * 3600
        let futureWindow: TimeInterval = 7 * 24 * 3600

        container.logger.log(.debug, "Scheduler", "performSummary start", metadata: [
            "isBackground": "\(isBackground)",
            "pastWindowSec": String(Int(pastWindow)),
            "futureWindowSec": String(Int(futureWindow)),
            "quietHours": "\(rules.isQuietHours())"
        ])

        // 1) Execute scheduled URL actions first (fetch always; report/notify best-effort)
        let scheduledURLEvents = await executeScheduledURLActions(isBackground: isBackground, pastWindow: pastWindow, futureWindow: futureWindow)

        // 2) Fetch events from non-URL sources (avoid double fetching scheduled URL sources)
        let fetchResult = await container.fetchEventsFromDataSources(
            pastWindow: pastWindow,
            futureWindow: futureWindow,
            urlFetchPolicy: .none
        )

        let allEvents = scheduledURLEvents + fetchResult.events

        container.logger.log(.debug, "Scheduler", "Fetched events for summary", metadata: [
            "scheduledURL": String(scheduledURLEvents.count),
            "otherSources": String(fetchResult.events.count),
            "total": String(allEvents.count)
        ])
        
        guard !allEvents.isEmpty else {
            container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.a43d1f16", comment: "AUTOGEN"))
            return
        }
        
        // Preprocess
        let processed = preprocessor.process(allEvents)
        container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.d01983b8", comment: "AUTOGEN"), metadata: ["processed": "\(processed.count)"])
        
        // Apply rules
        let candidates = rules.filter(processed)
        container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.d157c0c2", comment: "AUTOGEN"), metadata: ["candidates": "\(candidates.count)"])
        let shouldAggregateCalendarNotifications = UserDefaults.standard.object(forKey: "aggregateCalendarNotifications") as? Bool ?? true
        let calendarCandidateKeys = Set(candidates.filter { $0.event.sourceType == .calendar }.map { $0.dedupeKey })
        
        // Generate summary with LLM when notifications can be delivered.
        guard !rules.isQuietHours() else {
            container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.a15945a4", comment: "AUTOGEN"), metadata: [
                "isBackground": "\(isBackground)",
                "candidates": "\(candidates.count)"
            ])
            return
        }

        let dateRange = ModelInput.DateRange(start: AppleJSONCodec.iso8601String(from: Date().addingTimeInterval(-pastWindow)), end: AppleJSONCodec.iso8601String(from: Date().addingTimeInterval(futureWindow)))
        let modelCandidates: [ModelInput.Candidate] = candidates.prefix(20).map {
            ModelInput.Candidate(type: $0.event.sourceType.rawValue, title: $0.event.title, name: nil, date: $0.event.due, start: $0.event.start, due: $0.event.due, relation: nil, notesTag: nil, durationMin: nil)
        }

        let modelInput = ModelInput(dateRange: dateRange, candidates: modelCandidates, userPrefs: [:])

        do {
            let timeout: TimeInterval = isBackground ? 15 : 30
            let llmStart = Date()
            let client = container.llmClient
            let invocation = (client as? ModelService)?.summaryInvocation(ownerID: "local-account", scenario: .eventSummary)
                ?? LLMSummaryInvocation(ownerID: "local-account", provider: client, scenario: .eventSummary)
            let llmOutput = try await invocation.generate(input: modelInput, timeout: timeout)
            try Task.checkCancellation()
            let llmDuration = Date().timeIntervalSince(llmStart)
            
            container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.67db48b7", comment: "AUTOGEN"), metadata: ["durationMs": String(format: "%.2f", llmDuration * 1000), "provider": container.llmClient is LocalProvider ? "local" : "cloud"])
            
            let dailySummary = DailySummary(date: DateFormatter.dayFormatter.string(from: Date()), items: llmOutput.items, explain: llmOutput.explain, generatedAt: Date(), lastRefresh: Date())
            do { try container.summaryStorage.saveSummary(dailySummary); container.logger.log(.info, "Scheduler", "Saved daily summary", metadata: ["items": "\(llmOutput.items.count)"]) }
            catch { container.logger.log(.error, "Scheduler", "Failed to save summary", metadata: ["error": error.localizedDescription]) }

            let processed: [ProcessedEvent] = container.dataTransformer?.transform(modelOutput: llmOutput, sourceId: "scheduler", sourceType: .manual) ?? llmOutput.items.map { item in
                ProcessedEvent(id: UUID().uuidString, source: .reminder, sourceType: .manual, sourceId: "scheduler", title: item.text, date: nil, start: nil, due: nil,
                    priority: item.priority, tags: nil, dedupeKey: item.dedupeKey, provenance: ["llmText": .string(item.text), "explain": .string(llmOutput.explain ?? "")], metadata: [:], notes: nil, hash: item.text.hashValue)
            }
            container.logger.log(.debug, "Scheduler", "Notification pipeline status", metadata: ["hasUnifiedStorage": "\(container.unifiedStorage != nil)"])

            let calendarEvents = processed.filter { calendarCandidateKeys.contains($0.dedupeKey) }
            let aggregatedCalendarEvent: ProcessedEvent? = (shouldAggregateCalendarNotifications && calendarEvents.count > 1) ? makeAggregatedCalendarNotificationEvent(from: calendarEvents) : nil
            let aggregatedCalendarKeys = Set(calendarEvents.map(\.dedupeKey))
            var hasScheduledAggregatedCalendar = false

            func scheduleProcessedEvent(_ event: ProcessedEvent) async throws {
                let date = event.start.flatMap { AppleJSONCodec.parseISO8601Date($0) } ?? event.due.flatMap { AppleJSONCodec.parseISO8601Date($0) }
                let candidate = NotificationCandidate(event: event, dedupeKey: event.dedupeKey, text: notificationText(for: event), actionType: .openCalendar)
                if let nm = container.notificationManager {
                    do { _ = try nm.post(candidate: candidate) } catch { container.logger.log(.warn, "Scheduler", "Failed to persist notification candidate before scheduling", metadata: ["error": error.localizedDescription]) }
                }
                let ok = await container.unifiedNotificationService.scheduleNotification(for: event, at: date)
                if !ok, let queue = container.candidateQueue { queue.enqueue([event]); container.logger.log(.info, "Scheduler", "Queued notification after scheduling failure", metadata: ["dedupeKey": event.dedupeKey]) }
                else { container.logger.log(.debug, "Scheduler", "Scheduled notification", metadata: ["dedupeKey": event.dedupeKey]) }
            }

            for event in processed {
                do { try container.unifiedStorage?.saveProcessedEvent(event) }
                catch { container.logger.log(.warn, "Scheduler", NSLocalizedString("autogen.Scheduler.7cb0753d", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription]) }
                if shouldAggregateCalendarNotifications, aggregatedCalendarKeys.contains(event.dedupeKey) {
                    if !hasScheduledAggregatedCalendar, let aggregatedCalendarEvent {
                        do { try container.unifiedStorage?.saveProcessedEvent(aggregatedCalendarEvent) }
                        catch { container.logger.log(.warn, "Scheduler", "Failed to save aggregated calendar event", metadata: ["error": error.localizedDescription]) }
                        try await scheduleProcessedEvent(aggregatedCalendarEvent)
                        rules.markSent(aggregatedCalendarEvent.dedupeKey); hasScheduledAggregatedCalendar = true
                        for dedupeKey in aggregatedCalendarKeys { rules.markSent(dedupeKey) }
                    }
                    continue
                }
                try await scheduleProcessedEvent(event); rules.markSent(event.dedupeKey)
            }
            if let processedData = try? AppleJSONCodec.encoder.encode(processed), let scheduleRes = RustInterop.schedulerSchedule(processedData, targetHour: 8) {
                for sd in scheduleRes { container.logger.log(.debug, "Scheduler", "Rust scheduler computed time", metadata: ["event": sd.event.id, "scheduledTime": sd.scheduledTime ?? "none"]) }
            }
            if processed.isEmpty, let explain = llmOutput.explain, !explain.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                container.logger.log(.info, "Scheduler", "LLM returned explain-only summary; creating summary notification")
                let digestPrefix = SHA256.hash(data: Data(explain.utf8)).prefix(8).map { String(format: "%02x", $0) }.joined()
                let dedupeKey = "summary:\(DateFormatter.dayFormatter.string(from: Date())):\(digestPrefix)"
                let summaryEvent = ProcessedEvent(id: UUID().uuidString, source: .reminder, sourceType: .manual, sourceId: "scheduler_summary", title: String(explain.prefix(240)),
                    date: nil, start: nil, due: nil, priority: 0.5, tags: nil, dedupeKey: dedupeKey, provenance: ["explain": .string(explain)], metadata: ["generatedBy": "scheduler"], notes: nil, hash: explain.hashValue)
                let ok = await container.unifiedNotificationService.scheduleNotification(for: summaryEvent, at: nil)
                if ok { container.logger.log(.debug, "Scheduler", "Scheduled summary", metadata: ["dedupeKey": dedupeKey]) }
                else if let queue = container.candidateQueue { queue.enqueue([summaryEvent]); container.logger.log(.info, "Scheduler", "Enqueued summary event for replay", metadata: ["dedupeKey": dedupeKey]) }
                else { container.logger.log(.warn, "Scheduler", "Summary notification could not be scheduled", metadata: ["dedupeKey": dedupeKey]) }
            }
        } catch let pending as LLMRemoteAuxiliaryScopeBlocked {
            container.logger.log(.warn, "Scheduler", "Prior auxiliary source still owns the worker slot; no new model request", metadata: [
                "sourceHost": pending.sourceHostID, "operation": pending.operationID, "attempt": pending.attemptID
            ])
        } catch let pending as LLMRemoteAuxiliaryOutcomeUnknown {
            container.logger.log(.warn, "Scheduler", "Auxiliary source outcome remains pending; no automatic model retry or failure fallback", metadata: [
                "sourceHost": pending.sourceHostID, "operation": pending.operationID, "attempt": pending.attemptID
            ])
        } catch {
            container.logger.log(.error, "Scheduler", NSLocalizedString("autogen.Scheduler.30b349b6", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription])
            guard !Task.isCancelled, !(error is CancellationError) else { return }
            // Preserve a bounded notification attempt when summarization fails.
            let fallbackCandidates = aggregateCalendarFallbackCandidates(candidates: Array(candidates.prefix(5)), enabled: shouldAggregateCalendarNotifications)
            for candidate in fallbackCandidates {
                _ = await container.unifiedNotificationService.scheduleNotification(for: candidate.event, at: nil)
                rules.markSent(candidate.dedupeKey)
            }
        }
    }

    private func processPendingMemoryWorkers(reason: String) async {
        do {
            let report = try await container.chatManager.processPendingMemoryWorkerReport(
                maximumJobCount: Self.memoryWorkerJobBudget
            )
            recordMemoryWorkerAttempt(report)
            container.logger.log(
                .debug,
                "Scheduler",
                "Processed deferred Memory Workers",
                metadata: [
                    "reason": reason,
                    "attempted": "\(report.attempted)",
                    "completed": "\(report.completed)",
                    "retryScheduled": "\(report.retryScheduled)",
                ]
            )
        } catch {
            recordMemoryWorkerAttempt(IOSMemoryWorkerRunReport(retryScheduled: 1))
            container.logger.log(
                .warn,
                "Scheduler",
                "Deferred Memory Worker execution failed",
                metadata: ["reason": reason, "error": error.localizedDescription]
            )
        }
    }

    /// Recovery enumerates durable occurrences, not today's due source list.
    /// Unbound work is not re-submitted here; exact Run work remains owned by Application.
    func recoverBoundAutomationExecutions() async {
        guard let store = IOSApplicationRuntime.shared, let chat = container.chatManager else { return }
        var after: String?
        do {
            while true {
                let page = try store.listPendingAutomationExecutions(afterOccurrenceID: after, limit: 128)
                guard !page.isEmpty else { break }
                for occurrenceID in page {
                    do {
                        let observed = try store.observeAutomationExecution(occurrenceID: occurrenceID)
                        guard let binding = observed.binding else { continue }
                        if observed.terminal == nil {
                            // Open user decisions are durable waits, not executable work.
                            // A later answer can make the same exact Run schedulable.
                            if observed.runStatus == "waiting_input" || observed.runStatus == "waiting_permission" { continue }
                            _ = try await chat.resumeScheduledAction(execution: observed.identity, binding: binding)
                        }
                        _ = try store.reconcileAutomationExecution(occurrenceID: occurrenceID,
                            reconciledAtMs: epochMilliseconds(Date()))
                    } catch {
                        container.logger.log(.warn, "Scheduler", "Exact automation recovery remains pending",
                            metadata: ["occurrenceId": occurrenceID, "error": error.localizedDescription])
                    }
                }
                after = page.last
            }
        } catch {
            container.logger.recovery("automation_enumeration", error: error, owner: nil, category: "Scheduler")
        }
    }

    /// Execute URL scheduled actions (URLDataSource with schedule) and produce a single report notification per source.
    ///
    /// Behavior:
    /// - Always fetch scheduled URL sources when due (so summary can include the events).
    /// - Generate report + notify + history best-effort (skips on quiet hours / failures).
    private func executeScheduledURLActions(
        isBackground: Bool,
        pastWindow: TimeInterval,
        futureWindow: TimeInterval
        ,
        sourcesOverride: [URLDataSource]? = nil,
        respectQuietHours: Bool = true,
        dedupeKeyMode: ScheduledActionDedupeKeyMode = .scheduled,
        manualRunID: String? = nil
    ) async -> [RawEvent] {
        await recoverBoundAutomationExecutions()
        guard let fetcher = container.urlFetcher else { return [] }

        let scheduledSources = sourcesOverride ?? fetcher.getConfiguredScheduledSources()
        guard !scheduledSources.isEmpty else { return [] }

        // Even if quiet hours, we still fetch so later summary (if run) has data.
        // Manual runs can override quiet-hour behavior.
        let isQuiet = respectQuietHours ? rules.isQuietHours() : false
        if isQuiet {
            container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.410abcf5", comment: "AUTOGEN"), metadata: ["sources": "\(scheduledSources.count)"])
        }

        var allEvents: [RawEvent] = []
        let now = Date()

        for source in scheduledSources {
            let runStartedAt = Date()
            let actionId = source.id.uuidString
            guard let anchor = dedupeKeyMode == .scheduled ? source.dueOccurrence(at: now) : runStartedAt else { continue }
            let anchorDay = DateFormatter.dayFormatter.string(from: anchor)
            let urlRange = DateInterval(start: anchor.addingTimeInterval(-pastWindow), end: anchor.addingTimeInterval(futureWindow))
            let dedupeKey: String = {
                switch dedupeKeyMode {
                case .scheduled:
                    let frequency = ScheduledTimeParser.normalizeFrequency(source.scheduleFrequency)
                    let multiple = frequency == "hourly" || frequency == "custom_cron" || frequency?.hasPrefix("every_") == true
                    let slot = multiple ? String(epochMilliseconds(anchor)) : anchorDay
                    return "scheduled_action:url:\(actionId):\(slot)"
                case .manualPerRun:
                    return "scheduled_action:url:\(actionId):manual:\(manualRunID ?? UUID().uuidString)"
                }
            }()

            guard let automationStore = IOSApplicationRuntime.shared else {
                container.logger.log(.error, "Scheduler", "Canonical automation Store is unavailable", metadata: ["actionId": actionId])
                continue
            }
            let proposedRunID = manualRunID ?? UUID().uuidString
            let leaseToken = UUID().uuidString
            let workerID = "ios:\(ProcessInfo.processInfo.processIdentifier)"
            let runStartedAtMs = epochMilliseconds(runStartedAt)
            let enqueuedRun: IOSCanonicalAutomationRun
            let executionSpec = IOSAutomationExecutionSpec(
                prompt: ScheduledURLActionAgentRequest.configuredPrompt(userPrompt: source.userPrompt),
                executionScope: .deviceLocal(hostID: AgentCoreRuntimeConfig.localHostID), permissionProfile: "cautious",
                modelSelection: source.preferredModel ?? "use_current_default_at_admission", contextRefs: [.init(kind: "web_source", id: actionId)], skillRefs: [],
                format: source.format.rawValue, cron: source.scheduleCron, notifyChannelId: source.notifyChannelId)
            let definition: IOSCanonicalAutomationDefinition
            let executionIdentity: IOSAutomationExecutionIdentity
            do {
                definition = try automationStore.upsertAutomationDefinition(.init(id: actionId, name: source.name,
                    scheduleFormat: "ios.scheduled_url_report", enabled: true, revision: 0, executionSpec: .agent(executionSpec),
                    metadataJSON: "{}", createdAtMs: runStartedAtMs, updatedAtMs: runStartedAtMs, deletedAtMs: nil))
                enqueuedRun = try automationStore.enqueueAutomationRun(IOSCanonicalAutomationRun(
                    id: proposedRunID, automationID: actionId, definitionRevision: definition.revision, occurrenceKey: dedupeKey,
                    trigger: isBackground ? "background" : (dedupeKeyMode == .manualPerRun ? "manual" : "foreground"),
                    status: "queued", attempt: 0, workerID: nil, leaseToken: nil, leaseUntilMs: nil,
                    scheduledForMs: epochMilliseconds(anchor), startedAtMs: nil, finishedAtMs: nil, nextRetryAtMs: nil,
                    resultJSON: nil, errorJSON: nil, createdAtMs: runStartedAtMs, updatedAtMs: runStartedAtMs
                ))
                let observed = try automationStore.observeAutomationExecution(occurrenceID: enqueuedRun.id)
                executionIdentity = observed.identity
                if let binding = observed.binding {
                    if observed.terminal == nil {
                        guard let chatManager = container.chatManager else { throw AgentCoreRuntimeError.core("ChatManager is unavailable") }
                        _ = try await chatManager.resumeScheduledAction(execution: observed.identity, binding: binding)
                    }
                    _ = try automationStore.reconcileAutomationExecution(occurrenceID: enqueuedRun.id, reconciledAtMs: epochMilliseconds(Date()))
                    continue
                }
                guard try automationStore.claimAutomationRun(id: enqueuedRun.id, workerID: workerID, leaseToken: leaseToken, nowMs: runStartedAtMs, leaseUntilMs: runStartedAtMs + 5 * 60 * 1_000) else {
                    container.logger.log(.debug, "Scheduler", "Automation occurrence is already owned, waiting, or completed", metadata: ["actionId": actionId, "runId": enqueuedRun.id, "occurrenceKey": dedupeKey])
                    continue
                }
            } catch {
                container.logger.log(.error, "Scheduler", "Failed to enqueue canonical automation run", metadata: ["actionId": actionId, "error": error.localizedDescription])
                continue
            }
            let executionLease = IOSAutomationExecutionLease(occurrenceID: enqueuedRun.id, definitionRevision: enqueuedRun.definitionRevision, workerID: workerID, leaseToken: leaseToken)
            let leaseHeartbeat = Task { @MainActor [weak self] in
                while !Task.isCancelled {
                    try? await Task.sleep(nanoseconds: 30_000_000_000)
                    guard !Task.isCancelled, let self else { break }
                    let nowMs = self.epochMilliseconds(Date())
                    do {
                        guard try automationStore.heartbeatAutomationRun(id: enqueuedRun.id, leaseToken: leaseToken, nowMs: nowMs, leaseUntilMs: nowMs + 5 * 60 * 1_000) else {
                            self.container.logger.log(.warn, "Scheduler", "Automation occurrence lease is no longer owned", metadata: ["occurrenceId": enqueuedRun.id]); break
                        }
                    } catch {
                        self.container.logger.log(.warn, "Scheduler", "Automation occurrence heartbeat failed; result requires canonical reconciliation", metadata: ["occurrenceId": enqueuedRun.id, "error": error.localizedDescription]); break
                    }
                }
            }

            func persistRun(
                status: LocalJSONStorage.ScheduledActionRunRecord.Status, reason: String? = nil, failureReason: String? = nil,
                resultEventId: String? = nil, notificationSent: Bool? = nil, notificationError: String? = nil,
                modelUsed: String? = nil, tokensUsed: Int? = nil, processingDurationSec: Double? = nil,
                details: String? = nil, errorMessage: String? = nil, eventsCount: Int? = nil,
                resultJournalId: String? = nil, nextEligibleAt: Date? = nil, shouldRetry: Bool? = nil, retryCount: Int? = nil
            ) {
                leaseHeartbeat.cancel()
                let finishedAt = Date()
                do {
                    let observed = try automationStore.observeAutomationExecution(occurrenceID: enqueuedRun.id)
                    if observed.binding == nil {
                        _ = try automationStore.observeAutomationWorker(lease: executionLease, observation: .launchFailed(detail: errorMessage ?? reason ?? "Scheduled input was not admitted"), observedAtMs: epochMilliseconds(finishedAt))
                    } else if let errorMessage {
                        _ = try automationStore.observeAutomationWorker(lease: executionLease, observation: .disconnected(detail: errorMessage), observedAtMs: epochMilliseconds(finishedAt))
                    }
                    _ = try automationStore.reconcileAutomationExecution(occurrenceID: enqueuedRun.id, reconciledAtMs: epochMilliseconds(finishedAt))
                    if let storage = container.localJSONStorage {
                        try? storage.saveScheduledActionRunMetadata(.init(
                            id: enqueuedRun.id, createdAt: runStartedAt, startedAt: runStartedAt, finishedAt: finishedAt,
                            isBackground: isBackground, actionType: "scheduled_url_report", actionId: actionId, actionName: source.name,
                            actionUrl: source.url, dedupeKey: dedupeKey, status: status, reason: reason, failureReason: failureReason,
                            resultEventId: resultEventId, notificationSent: notificationSent, notificationError: notificationError,
                            modelUsed: modelUsed, tokensUsed: tokensUsed, processingDurationSec: processingDurationSec, details: details,
                            errorMessage: errorMessage, eventsCount: eventsCount, resultJournalId: resultJournalId,
                            nextEligibleAt: nextEligibleAt, shouldRetry: shouldRetry, retryCount: retryCount, trigger: enqueuedRun.trigger, executionPath: "local"
                        ))
                    }
                    NotificationCenter.default.post(name: .nolaScheduledActionRunsUpdated, object: nil)
                } catch {
                    container.logger.log(.warn, "Scheduler", "Automation observation/reconciliation failed", metadata: ["error": error.localizedDescription, "actionId": actionId])
                }
            }

            // Claim eligibility above is the only retry/backoff gate. JSON history
            // remains a UI projection and must not decide whether work executes.
            let computedRetryCount: Int? = (try? automationStore.loadAutomationRun(id: enqueuedRun.id))
                .flatMap { $0 }
                .map { max(0, Int($0.attempt) - 1) }

            let fetched: [RawEvent]
            do {
                fetched = try await fetcher.fetchEvents(from: source)
            } catch {
                container.logger.log(.error, "Scheduler", NSLocalizedString("autogen.Scheduler.9f973728", comment: "AUTOGEN"), metadata: ["source": source.name, "error": error.localizedDescription])
                // Smart retry logic: network/timeout errors are retryable
                let shouldRetry = isRetryableError(error)
                let nextEligible = shouldRetry ? Date().addingTimeInterval(3600) : nil  // retry in 1h if transient
                persistRun(status: .failed, reason: "fetch_failed", details: nil, errorMessage: error.localizedDescription, eventsCount: 0, nextEligibleAt: nextEligible, shouldRetry: shouldRetry, retryCount: shouldRetry ? (computedRetryCount ?? 1) : computedRetryCount)
                continue
            }

                let filtered = fetched.filter { ev in
                    guard let d = ev.date else { return true }
                    return urlRange.contains(d)
                }
                allEvents.append(contentsOf: filtered)

                // Best-effort report generation (skip when quiet hours)
                if isQuiet {
                    persistRun(status: .skipped, reason: "quiet_hours", details: nil, eventsCount: filtered.count, retryCount: computedRetryCount)
                    continue
                }

                // Build model input from fetched URL events
                let preprocessed = preprocessor.process(filtered)
                guard !preprocessed.isEmpty else {
                    container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.1118cd82", comment: "AUTOGEN"), metadata: ["source": source.name])
                    persistRun(status: .skipped, reason: "no_events", details: nil, eventsCount: 0, retryCount: computedRetryCount)
                    continue
                }

                let candidates: [ModelInput.Candidate] = preprocessed.prefix(20).map { ev in
                    let snippet = (ev.source == .url ? ev.notes?.trimmingCharacters(in: .whitespacesAndNewlines) : nil).flatMap { $0.isEmpty ? nil : String($0.prefix(2500)) }
                    return ModelInput.Candidate(
                        type: ev.source.rawValue, title: snippet.map { ev.title + "\n\nCONTENT:\n" + $0 } ?? ev.title, name: nil,
                        date: ev.date.map { AppleJSONCodec.iso8601String(from: $0) }, start: ev.start, due: ev.due,
                        relation: ev.metadata["relation"], notesTag: ev.tags?.first,
                        durationMin: ev.metadata["duration"].flatMap { Int((Double($0) ?? 0.0) / 60.0) }
                    )
                }

                let agentRequest: ScheduledURLActionAgentRequest
                do {
                    agentRequest = try ScheduledURLActionAgentRequest.make(actionId: actionId, sourceName: source.name, sourceURL: source.url, userPrompt: source.userPrompt, observedAt: Date(), candidates: candidates)
                } catch {
                    persistRun(status: .failed, reason: "reference_encoding_failed", details: nil, errorMessage: error.localizedDescription, eventsCount: filtered.count, shouldRetry: false, retryCount: computedRetryCount)
                    continue
                }

                let effectiveModelId = source.preferredModel ?? ModelSelectionManager.getLastSelectedModel()?.id
                let llmStart = Date()
                do {
                    guard let chatManager = container.chatManager else { throw AgentCoreRuntimeError.core("ChatManager is unavailable") }
                    let output = try await chatManager.processScheduledAction(agentRequest.prompt, execution: executionIdentity, lease: executionLease, spec: executionSpec, referenceComponents: [agentRequest.referenceComponent])
                    guard let executionReceipt = try automationStore.reconcileAutomationExecution(occurrenceID: enqueuedRun.id, reconciledAtMs: epochMilliseconds(Date())) else {
                        throw AgentCoreRuntimeError.core("Scheduled Run has no committed result; preserve its binding for recovery")
                    }
                    let duration = Date().timeIntervalSince(llmStart)
                    var journalId: String?
                    if let storage = container.localJSONStorage {
                        let journal = LocalJSONStorage.JournalRecord(id: UUID().uuidString, title: "\(source.name) · \(anchorDay)", content: output, mood: nil, tags: ["scheduled_action", "url_report", source.name], createdAt: runStartedAt, updatedAt: runStartedAt)
                        do { try storage.saveJournal(journal); journalId = journal.id; container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.43565123", comment: "AUTOGEN"), metadata: ["journalId": journal.id, "source": source.name]) }
                        catch { container.logger.log(.warn, "Scheduler", NSLocalizedString("autogen.Scheduler.7db6318f", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription]) }
                    }
                    let trimmedOutput = output.trimmingCharacters(in: .whitespacesAndNewlines)
                    let reportText = trimmedOutput.isEmpty ? NSLocalizedString("autogen.Scheduler.04a28c8c", comment: "AUTOGEN") : trimmedOutput
                    if rules.wasRecentlySent(dedupeKey) {
                        container.logger.log(.debug, "Scheduler", NSLocalizedString("autogen.Scheduler.f7c89d47", comment: "AUTOGEN"), metadata: ["dedupeKey": dedupeKey, "source": source.name])
                        persistRun(status: .skipped, reason: "deduped", details: nil, eventsCount: filtered.count, retryCount: computedRetryCount)
                        continue
                    }
                    let priority = 0.5
                    let reportEvent = ProcessedEvent(
                        id: executionReceipt.notificationID, source: .url, sourceType: .url, sourceId: source.id.uuidString,
                        title: source.name, date: nil, start: nil, due: nil, priority: priority, tags: nil, dedupeKey: dedupeKey,
                        provenance: ["explain": .string(reportText), "summary": .string(reportText)],
                        metadata: ["generatedBy": "scheduler_scheduled_action", "url": source.url, "sourceName": source.name, "sourceId": source.id.uuidString],
                        notes: nil, hash: reportText.hashValue
                    )
                    do { try container.unifiedStorage?.saveProcessedEvent(reportEvent) }
                    catch { container.logger.log(.warn, "Scheduler", NSLocalizedString("autogen.Scheduler.b6c248fa", comment: "AUTOGEN"), metadata: ["error": error.localizedDescription, "dedupeKey": dedupeKey]) }

                    let tokensUsed: Int? = Telemetry.estimateTokens(from: output)
                    fetcher.appendHistoryEntry(forURL: source.url, entry: URLDataSource.HistoryEntry(
                        dedupeKey: dedupeKey, title: String(reportText.prefix(240)), details: nil, eventId: reportEvent.id,
                        priority: priority, tokensUsed: tokensUsed, processingDuration: duration, modelUsed: effectiveModelId, rawResponse: output
                    ))
                    let candidate = NotificationCandidate(event: reportEvent, dedupeKey: dedupeKey, text: reportText, actionType: .openCalendar)
                    if let nm = container.notificationManager {
                        do { _ = try nm.post(candidate: candidate) }
                        catch { container.logger.log(.warn, "Scheduler", "Failed to persist scheduled URL notification candidate", metadata: ["error": error.localizedDescription]) }
                    }
                    let delivered = await container.unifiedNotificationService.scheduleNotification(for: candidate.event, at: nil)
                    if delivered {
                        _ = try automationStore.ackAutomationNotification(occurrenceID: enqueuedRun.id, notificationID: executionReceipt.notificationID, deliveredAtMs: epochMilliseconds(Date()))
                        rules.markSent(dedupeKey)
                    }
                    container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.9046455a", comment: "AUTOGEN"), metadata: ["source": source.name, "dedupeKey": dedupeKey, "durationMs": String(format: "%.2f", duration * 1000)])
                    persistRun(status: .success, resultEventId: reportEvent.id, notificationSent: delivered, modelUsed: effectiveModelId, tokensUsed: tokensUsed, processingDurationSec: duration, details: nil, eventsCount: filtered.count, resultJournalId: journalId, retryCount: computedRetryCount)
                } catch {
                    let duration = Date().timeIntervalSince(llmStart)
                    container.logger.log(.error, "Scheduler", NSLocalizedString("autogen.Scheduler.1876ea54", comment: "AUTOGEN"), metadata: ["source": source.name, "dedupeKey": dedupeKey, "durationMs": String(format: "%.2f", duration * 1000), "error": error.localizedDescription])
                    let shouldRetry = isRetryableError(error)
                    persistRun(status: .failed, reason: "llm_failed", details: nil, errorMessage: error.localizedDescription, eventsCount: filtered.count, nextEligibleAt: shouldRetry ? Date().addingTimeInterval(3600) : nil, shouldRetry: shouldRetry, retryCount: shouldRetry ? (computedRetryCount ?? 1) : computedRetryCount)
                    continue
                }
        }

        return allEvents
    }

    private enum ScheduledActionDedupeKeyMode {
        case scheduled
        case manualPerRun
    }

    nonisolated private func epochMilliseconds(_ date: Date) -> Int64 {
        Int64((date.timeIntervalSince1970 * 1_000).rounded())
    }

    private func makeAggregatedCalendarNotificationEvent(from events: [ProcessedEvent]) -> ProcessedEvent {
        let sorted = events.sorted { ($0.date ?? .distantFuture) < ($1.date ?? .distantFuture) }
        let title = String(format: NSLocalizedString("notification.calendar.aggregate.title_format", comment: "Calendar aggregate notification title"), sorted.count)
        let preview = sorted.map(\.title).prefix(2).joined(separator: "、")
        let bodyTemplate = NSLocalizedString("notification.calendar.aggregate.body_format", comment: "Calendar aggregate notification body")
        let earliestDate = sorted.compactMap(\.date).min()
        let dedupeKey = DedupeKeyGenerator.generate(source: "calendar_aggregate", title: sorted.map(\.dedupeKey).sorted().joined(separator: "|"), date: earliestDate ?? Date(), sourceId: "scheduler")
        return ProcessedEvent(
            id: UUID().uuidString, source: .calendar, sourceType: .calendar, sourceId: "scheduler_calendar_aggregate",
            title: title, date: earliestDate, start: nil, due: nil, priority: sorted.map(\.priority).max() ?? 0.7,
            tags: nil, dedupeKey: dedupeKey,
            provenance: ["summary": .string(preview.isEmpty ? bodyTemplate : String(format: bodyTemplate, preview)), "aggregatedCount": .number(Double(sorted.count))],
            metadata: ["aggregated": "true"], notes: nil, hash: title.hashValue
        )
    }

    private func aggregateCalendarFallbackCandidates(candidates: [NotificationCandidate], enabled: Bool) -> [NotificationCandidate] {
        guard enabled else { return candidates }
        let calendar = candidates.filter { $0.event.sourceType == .calendar }
        guard calendar.count > 1 else { return candidates }
        let aggregatedEvent = makeAggregatedCalendarNotificationEvent(from: calendar.map(\.event))
        return [NotificationCandidate(event: aggregatedEvent, dedupeKey: aggregatedEvent.dedupeKey, text: notificationText(for: aggregatedEvent), actionType: .openCalendar)]
            + candidates.filter { $0.event.sourceType != .calendar }
    }

    private func notificationText(for event: ProcessedEvent) -> String {
        guard let summary = event.provenance?["summary"] else { return event.title }
        switch summary {
        case .string(let v): return v
        case .number(let v): return String(v)
        case .bool(let v): return v ? "true" : "false"
        case .null, .array, .object: return event.title
        }
    }

    private func isRetryableError(_ error: Error) -> Bool {
        if let urlError = error as? URLError {
            return [.timedOut, .cannotFindHost, .cannotConnectToHost, .networkConnectionLost, .notConnectedToInternet].contains(urlError.code)
        }
        if case NolaError.llm(.network) = error { return true }
        if case NolaError.llm(.rateLimited) = error { return true }
        return false
    }

    public func executeScheduledDataSourceAnalysis() async -> Bool {
        container.logger.log(.info, "Scheduler", NSLocalizedString("autogen.Scheduler.7b6411d9", comment: "AUTOGEN"))
        return false
    }

    private func sendNotification(_ candidate: NotificationCandidate) async throws {
        if let nm = container.notificationManager {
            do { _ = try nm.post(candidate: candidate) }
            catch { container.logger.log(.warn, "Scheduler", "Failed to persist notification candidate", metadata: ["error": error.localizedDescription]) }
        }
        _ = await container.unifiedNotificationService.scheduleNotification(for: candidate.event, at: nil)
    }
}

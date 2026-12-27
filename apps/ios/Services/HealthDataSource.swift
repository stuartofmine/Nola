// SPDX-License-Identifier: AGPL-3.0-only
import Foundation
import HealthKit
import Combine

nonisolated final class HealthQueryWait<Value>: @unchecked Sendable {
    private let lock = NSLock()
    private let execution = DispatchQueue(label: "com.nola.health.query")
    private var continuation: CheckedContinuation<Value, Error>?
    private var finished = false
    private var query: HKQuery?
    private var timeout: DispatchWorkItem?

    static func read(from store: HKHealthStore, _ make: (HealthQueryWait<Value>) -> HKQuery) async throws -> Value {
        let wait = HealthQueryWait<Value>()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { wait.start(make(wait), store: store, continuation: $0) }
        } onCancel: { wait.stop(store: store, error: CancellationError()) }
    }

    private func start(_ query: HKQuery, store: HKHealthStore, continuation: CheckedContinuation<Value, Error>) {
        lock.lock()
        if finished { lock.unlock(); continuation.resume(throwing: CancellationError()); return }
        self.continuation = continuation; self.query = query
        let timeout = DispatchWorkItem { [weak self] in self?.stop(store: store, error: URLError(.timedOut)) }
        self.timeout = timeout
        execution.async { store.execute(query) }
        DispatchQueue.global().asyncAfter(deadline: .now() + 4, execute: timeout)
        lock.unlock()
    }

    func resume(returning value: Value) { finish(.success(value)) }
    func resume(throwing error: Error) { finish(.failure(error)) }
    func stop(store: HKHealthStore, error: Error) { finish(.failure(error), stopIn: store) }

    private func finish(_ result: Result<Value, Error>, stopIn store: HKHealthStore? = nil) {
        lock.lock()
        guard !finished else { lock.unlock(); return }
        finished = true
        let waiting = continuation; continuation = nil
        timeout?.cancel(); timeout = nil
        if let store, let query { execution.async { store.stop(query) } }
        query = nil
        lock.unlock()
        waiting?.resume(with: result)
    }
}

private actor HealthDataSyncCoordinator {
    private struct CachedResult { let range: DateInterval; let createdAt: Date; let events: [RawEvent] }
    private struct PendingResult { let id: UUID; let range: DateInterval; let task: Task<[RawEvent], Error> }
    private var cachedResults: [CachedResult] = []
    private var pendingResults: [UUID: PendingResult] = [:]
    private var generation: UInt64 = 0

    func events(for range: DateInterval, loader: @Sendable @escaping () async throws -> [RawEvent]) async throws -> [RawEvent] {
        let now = Date()
        cachedResults.removeAll { now.timeIntervalSince($0.createdAt) >= 45 }
        if let cached = cachedResults.first(where: { matches($0.range, range) }) { return cached.events }
        if let pending = pendingResults.values.first(where: { matches($0.range, range) }) {
            let pendingGeneration = generation
            let events = try await pending.task.value
            guard generation == pendingGeneration else { throw CancellationError() }
            return events
        }
        let id = UUID(); let requestGeneration = generation
        let task = Task { try await loader() }
        pendingResults[id] = PendingResult(id: id, range: range, task: task)
        do {
            let events = try await task.value
            pendingResults.removeValue(forKey: id)
            guard requestGeneration == generation else { throw CancellationError() }
            cachedResults.removeAll { matches($0.range, range) }
            cachedResults.append(CachedResult(range: range, createdAt: Date(), events: events))
            if cachedResults.count > 4 { cachedResults.removeFirst(cachedResults.count - 4) }
            return events
        } catch {
            pendingResults.removeValue(forKey: id)
            throw error
        }
    }

    func invalidate() {
        generation &+= 1
        cachedResults.removeAll()
        pendingResults.values.forEach { $0.task.cancel() }
        pendingResults.removeAll()
    }

    private func matches(_ lhs: DateInterval, _ rhs: DateInterval) -> Bool {
        abs(lhs.duration - rhs.duration) < 60 && abs(lhs.end.timeIntervalSince(rhs.end)) < 60
    }
}

private actor HealthDataChangeNotifier {
    private var pendingNotification: Task<Void, Never>?
    func schedule() {
        pendingNotification?.cancel()
        pendingNotification = Task {
            try? await Task.sleep(nanoseconds: 350_000_000)
            guard !Task.isCancelled else { return }
            await MainActor.run { NotificationCenter.default.post(name: .nolaHealthDataDidChange, object: nil) }
        }
    }
}

public final class HealthDataSource: DataSource, @unchecked Sendable {
    private static let syncCoordinator = HealthDataSyncCoordinator()
    private static let changeNotifier = HealthDataChangeNotifier()
    private static let authorizationRequestCompletedKey = "health.authorization.request_completed"
    private static let requestedTypesKey = "health.authorization.requested_types"

    public static var hasCompletedAuthorizationRequest: Bool {
        let requested = Set(UserDefaults.standard.stringArray(forKey: requestedTypesKey) ?? [])
        return makeDefaultReadTypes().allSatisfy { requested.contains($0.identifier) }
    }

    public enum ReadAuthorizationState: Equatable { case notDetermined, authorized, denied, unavailable }

    private let healthStore = HKHealthStore()
    private let defaultReadTypes = HealthDataSource.makeDefaultReadTypes()
    private let logger = Logger()
    private let observerLock = NSLock()
    private var observerQueries: [HKObserverQuery] = []

    public init() {}

    public func fetchEvents(in range: DateInterval) async throws -> [RawEvent] {
        let normalized = Self.normalizedHealthRange(range)
        return try await Self.syncCoordinator.events(for: normalized) { [self] in try await loadEvents(in: normalized) }
    }

    public func invalidateSyncCache() async { await Self.syncCoordinator.invalidate() }

    private static func normalizedHealthRange(_ range: DateInterval) -> DateInterval {
        let now = Date()
        if range.end > now, range.start >= now.addingTimeInterval(-60) { return DateInterval(start: now.addingTimeInterval(-range.duration), end: now) }
        let end = min(range.end, now)
        return range.start < end ? DateInterval(start: range.start, end: end) : DateInterval(start: end.addingTimeInterval(-7 * 24 * 3600), end: end)
    }

    private static func coveredDayCount(in range: DateInterval) -> Int { max(1, Int(ceil(range.duration / (24 * 60 * 60)))) }

    func loadEvents(in range: DateInterval) async throws -> [RawEvent] {
        guard HKHealthStore.isHealthDataAvailable() else {
            logger.log(.warn, "HealthDataSource", "HealthKit not available on this device")
            return []
        }
        let enableStepGuidance = UserDefaults.standard.object(forKey: "enableStepReminders") as? Bool ?? true
        let days = Self.coveredDayCount(in: range)
        let startEpoch = Int(range.start.timeIntervalSince1970)
        var events: [RawEvent] = []

        if let step = HKObjectType.quantityType(forIdentifier: .stepCount) {
            do {
                let totalSteps = (try await statisticsQuery(step, unit: .count(), options: .cumulativeSum, range: range)) ?? 0
                let avgSteps = totalSteps / Double(days)
                logger.log(.debug, "HealthDataSource", "Steps query completed", metadata: ["total": "\(Int(totalSteps))", "avg": "\(Int(avgSteps))", "days": "\(days)"])
                if avgSteps > 0 {
                    let noteKey = avgSteps < 5000 ? "autogen.HealthDataSource.5609f5e3"
                        : avgSteps < 7000 ? "autogen.HealthDataSource.6c1f3d50"
                        : avgSteps < 10000 ? "autogen.HealthDataSource.b4cd805d"
                        : "autogen.HealthDataSource.7eaff2a0"
                    events.append(RawEvent(
                        id: "health-steps-\(startEpoch)", source: .health,
                        title: String(format: NSLocalizedString("autogen.HealthDataSource.f4335811", comment: "AUTOGEN"), Int(avgSteps)),
                        date: range.end, notes: enableStepGuidance ? NSLocalizedString(noteKey, comment: "AUTOGEN") : nil,
                        metadata: ["avg": "\(Int(avgSteps))", "total": "\(Int(totalSteps))", "days": "\(days)", "unit": "steps", "type": "steps"]
                    ))
                }
            } catch is CancellationError { throw CancellationError() }
            catch let error as URLError where error.code == .timedOut { if events.isEmpty { throw error }; return events }
            catch let error as NSError { logger.log(.warn, "HealthDataSource", "Error fetching steps", metadata: ["code": "\(error.code)", "message": error.localizedDescription]) }
        }

        if let hr = HKObjectType.quantityType(forIdentifier: .heartRate) {
            do {
                let avgHR = (try await statisticsQuery(hr, unit: HKUnit(from: "count/min"), options: .discreteAverage, range: range)) ?? 0
                if avgHR > 0 {
                    let notes: String? = avgHR < 60 ? NSLocalizedString("autogen.HealthDataSource.9856f308", comment: "AUTOGEN")
                        : avgHR > 100 ? NSLocalizedString("autogen.HealthDataSource.fe09efe7", comment: "AUTOGEN")
                        : (avgHR >= 60 && avgHR <= 80) ? NSLocalizedString("autogen.HealthDataSource.eba7d4ca", comment: "AUTOGEN") : nil
                    events.append(RawEvent(
                        id: "health-hr-\(startEpoch)", source: .health,
                        title: String(format: NSLocalizedString("autogen.HealthDataSource.06fb0a82", comment: "AUTOGEN"), Int(avgHR)),
                        date: range.end, notes: notes, metadata: ["value": "\(Int(avgHR))", "unit": "bpm", "type": "heart_rate"]
                    ))
                }
            } catch is CancellationError { throw CancellationError() }
            catch let error as URLError where error.code == .timedOut { if events.isEmpty { throw error }; return events }
            catch { logger.log(.warn, "HealthDataSource", "Error fetching heart rate", metadata: ["error": error.localizedDescription]) }
        }

        if let sleep = HKObjectType.categoryType(forIdentifier: .sleepAnalysis) {
            do {
                let sleepSeconds = (try await sumCategoryDurations(sleep, range: range)) ?? 0
                if sleepSeconds > 0 {
                    let avgHours = (Double(sleepSeconds) / 3600.0) / Double(days)
                    let noteKey = avgHours < 6 ? "autogen.HealthDataSource.71634d69"
                        : avgHours < 7 ? "autogen.HealthDataSource.ad7e29fa"
                        : avgHours <= 9 ? "autogen.HealthDataSource.1bdf2fda"
                        : "autogen.HealthDataSource.769d2c90"
                    events.append(RawEvent(
                        id: "health-sleep-\(startEpoch)", source: .health,
                        title: String(format: NSLocalizedString("autogen.HealthDataSource.7ab5bb3c", comment: "AUTOGEN"), avgHours),
                        date: range.end, notes: NSLocalizedString(noteKey, comment: "AUTOGEN"),
                        metadata: ["avg": String(format: "%.1f", avgHours), "total": String(format: "%.1f", Double(sleepSeconds) / 3600.0), "days": "\(days)", "unit": "hours", "type": "sleep"]
                    ))
                }
            } catch is CancellationError { throw CancellationError() }
            catch let error as URLError where error.code == .timedOut { if events.isEmpty { throw error }; return events }
            catch { logger.log(.warn, "HealthDataSource", "Error fetching sleep", metadata: ["error": error.localizedDescription]) }
        }

        do {
            if let last = try await mostRecentWorkout(range: range), last.duration > 0 {
                let durationMin = Int(last.duration / 60)
                let daysSince = Calendar.current.dateComponents([.day], from: last.startDate, to: Date()).day ?? 0
                let notes: String = daysSince > 3
                    ? String(format: NSLocalizedString("health.workout.inactivity_reminder", value: "You haven't worked out for %d days. Aim for at least 150 minutes of moderate aerobic activity per week to stay active.", comment: "Workout inactivity reminder"), daysSince)
                    : NSLocalizedString(durationMin >= 30 ? "autogen.HealthDataSource.1afa6cc5" : "autogen.HealthDataSource.0be8f3b7", comment: "AUTOGEN")
                events.append(RawEvent(
                    id: "health-workout-\(Int(last.startDate.timeIntervalSince1970))", source: .health,
                    title: String(format: NSLocalizedString("autogen.HealthDataSource.c72bfab1", comment: "AUTOGEN"), last.workoutActivityType.name, durationMin),
                    date: last.startDate, notes: notes,
                    metadata: ["type": last.workoutActivityType.name, "duration": "\(Int(last.duration))", "durationMin": "\(durationMin)", "daysSince": "\(daysSince)"]
                ))
            }
        } catch is CancellationError { throw CancellationError() }
        catch let error as URLError where error.code == .timedOut { if events.isEmpty { throw error }; return events }
        catch { logger.log(.warn, "HealthDataSource", "Error fetching workouts", metadata: ["error": error.localizedDescription]) }

        return events
    }

    private func readQuery<T>(_ make: (HealthQueryWait<T>) -> HKQuery) async throws -> T {
        try await HealthQueryWait.read(from: healthStore, make)
    }

    private func fetchRawSamples(for type: HKSampleType, range: DateInterval, limit: Int, strictStart: Bool = false, sortDescending: Bool = false) async throws -> [HKSample] {
        try await readQuery { cont in
            let predicate = HKQuery.predicateForSamples(withStart: range.start, end: range.end, options: strictStart ? .strictStartDate : [])
            let sort = sortDescending ? [NSSortDescriptor(key: HKSampleSortIdentifierEndDate, ascending: false)] : nil
            return HKSampleQuery(sampleType: type, predicate: predicate, limit: limit, sortDescriptors: sort) { _, samples, error in
                if let error { cont.resume(throwing: error); return }
                cont.resume(returning: samples ?? [])
            }
        }
    }

    static func makeDefaultReadTypes() -> Set<HKObjectType> {
        var types = Set(defaultReadTypeList().map(\.1))
        for identifier: HKQuantityTypeIdentifier in [.bodyMass, .bodyFatPercentage, .oxygenSaturation, .heartRateVariabilitySDNN, .bloodPressureSystolic, .bloodPressureDiastolic] {
            if let type = HKObjectType.quantityType(forIdentifier: identifier) { types.insert(type) }
        }
        return types
    }

    private static func defaultReadTypeList() -> [(String, HKObjectType)] {
        let quantities: [(String, HKQuantityTypeIdentifier)] = [
            ("stepCount", .stepCount), ("distanceWalkingRunning", .distanceWalkingRunning),
            ("activeEnergyBurned", .activeEnergyBurned), ("appleExerciseTime", .appleExerciseTime),
            ("heartRate", .heartRate), ("restingHeartRate", .restingHeartRate)
        ]
        var out: [(String, HKObjectType)] = quantities.compactMap { name, id in HKObjectType.quantityType(forIdentifier: id).map { (name, $0) } }
        if let sleep = HKObjectType.categoryType(forIdentifier: .sleepAnalysis) { out.append(("sleepAnalysis", sleep)) }
        out.append(("workout", HKObjectType.workoutType()))
        return out
    }

    private func isHealthKitReadAuthorizationError(_ error: Error) -> Bool {
        let nsError = error as NSError
        guard nsError.domain == HKErrorDomain, let code = HKError.Code(rawValue: nsError.code) else { return false }
        return code == .errorAuthorizationDenied || code == .errorAuthorizationNotDetermined
    }

    nonisolated static func isHealthKitNoDataError(_ error: Error) -> Bool {
        let nsError = error as NSError
        return nsError.domain == HKErrorDomain && HKError.Code(rawValue: nsError.code) == .errorNoData
    }

    private func canReadAnySampleType(_ types: Set<HKObjectType>) async -> Bool {
        let now = Date()
        let range = DateInterval(start: now.addingTimeInterval(-24 * 60 * 60), end: now)
        for case let sampleType as HKSampleType in types {
            do {
                if !(try await fetchRawSamples(for: sampleType, range: range, limit: 1)).isEmpty { return true }
            } catch is CancellationError { return false }
            catch let error as URLError where error.code == .timedOut { return false }
            catch {
                if !isHealthKitReadAuthorizationError(error) {
                    logger.log(.warn, "HealthDataSource", "Read probe failed (non-auth error)", metadata: ["type": "\(sampleType)", "error": error.localizedDescription])
                }
            }
        }
        return false
    }

    public func requestAuthorization(read types: Set<HKObjectType>) async throws -> Bool {
        logger.log(.info, "HealthDataSource", "Authorization request started", metadata: ["typeCount": "\(types.count)"])
        guard HKHealthStore.isHealthDataAvailable() else {
            logger.log(.error, "HealthDataSource", "HealthKit not available on this device")
            return false
        }
        let completed: Bool = try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.main.async { [weak self] in
                guard let self else {
                    continuation.resume(throwing: NSError(domain: "HealthDataSource", code: -1, userInfo: [NSLocalizedDescriptionKey: L10n.string("health_data_source.error.deallocated")]))
                    return
                }
                self.healthStore.requestAuthorization(toShare: [], read: types) { success, error in
                    if let error {
                        self.logger.log(.error, "HealthDataSource", "Authorization error", metadata: ["message": error.localizedDescription, "code": "\((error as NSError).code)"])
                        continuation.resume(throwing: error); return
                    }
                    guard success else { continuation.resume(returning: false); return }
                    UserDefaults.standard.set(true, forKey: Self.authorizationRequestCompletedKey)
                    if types.isSuperset(of: self.defaultReadTypes) {
                        UserDefaults.standard.set(types.map(\.identifier).sorted(), forKey: Self.requestedTypesKey)
                    }
                    continuation.resume(returning: true)
                }
            }
        }
        if completed { await invalidateSyncCache() }
        return completed
    }

    public func requestAuthorization() async throws -> Bool { try await requestAuthorization(read: defaultReadTypes) }

    public func currentReadAuthorizationState() async -> ReadAuthorizationState {
        guard HKHealthStore.isHealthDataAvailable() else { return .unavailable }
        if !Self.hasCompletedAuthorizationRequest, !(await allReadTypesRequested()) { return .notDetermined }
        return await canReadAnySampleType(defaultReadTypes) ? .authorized : .notDetermined
    }

    public func authorizationSummary() -> [String: HKAuthorizationStatus] {
        Dictionary(uniqueKeysWithValues: defaultReadTypes.map { ("\( $0 )", healthStore.authorizationStatus(for: $0)) })
    }

    public func runDiagnostics(range: DateInterval = DateInterval(start: Date().addingTimeInterval(-7 * 24 * 3600), end: Date())) async -> [String: String] {
        var report: [String: String] = [:]
        for (name, type) in Self.defaultReadTypeList() {
            var entry = "shareStatus=\(healthStore.authorizationStatus(for: type).rawValue)"
            guard let sampleType = type as? HKSampleType else { report[name] = entry + ", not a sample type"; continue }
            do {
                let samples = try await fetchRawSamples(for: sampleType, range: range, limit: HKObjectQueryNoLimit, strictStart: true)
                entry += ", samples=\(samples.count)"
                if let latest = try await fetchRawSamples(for: sampleType, range: range, limit: 1, strictStart: true, sortDescending: true).first {
                    entry += ", detail=\(Self.describeSample(latest, type: type, includeTimestamp: false))"
                }
            } catch { entry += ", error=\((error as NSError).localizedDescription)" }
            report[name] = entry
        }
        return report
    }

    public func fetchRawSamplesDirect(range: DateInterval = DateInterval(start: Date().addingTimeInterval(-7 * 24 * 3600), end: Date()), limit: Int = 10) async -> [String: [String]] {
        var out: [String: [String]] = [:]
        for (name, type) in Self.defaultReadTypeList() {
            guard let sampleType = type as? HKSampleType else { out[name] = ["not a sample type"]; continue }
            do {
                let samples = try await fetchRawSamples(for: sampleType, range: range, limit: limit, strictStart: true, sortDescending: true)
                out[name] = samples.map { Self.describeSample($0, type: type, includeTimestamp: true) }
            } catch { out[name] = ["error=\((error as NSError).localizedDescription)"] }
        }
        return out
    }

    private static func describeSample(_ sample: HKSample, type: HKObjectType, includeTimestamp: Bool) -> String {
        if let q = sample as? HKQuantitySample {
            let unit: HKUnit
            if type == HKObjectType.quantityType(forIdentifier: .heartRate) || type == HKObjectType.quantityType(forIdentifier: .restingHeartRate) { unit = HKUnit(from: "count/min") }
            else if type == HKObjectType.quantityType(forIdentifier: .distanceWalkingRunning) { unit = .meter() }
            else if type == HKObjectType.quantityType(forIdentifier: .activeEnergyBurned) { unit = .kilocalorie() }
            else if type == HKObjectType.quantityType(forIdentifier: .appleExerciseTime) { unit = .minute() }
            else { unit = .count() }
            let suffix = includeTimestamp ? " @\(q.startDate)" : ""
            return "quantity=\(q.quantity.doubleValue(for: unit)) \(unit.unitString)\(suffix)"
        }
        if let c = sample as? HKCategorySample {
            return includeTimestamp ? "category=\(c.value) start=\(c.startDate) end=\(c.endDate)" : "category value=\(c.value), start=\(c.startDate), end=\(c.endDate)"
        }
        if let w = sample as? HKWorkout {
            return includeTimestamp ? "workout=\(w.workoutActivityType.name) duration=\(w.duration) @\(w.startDate)" : "workout type=\(w.workoutActivityType.name), duration=\(w.duration)"
        }
        return includeTimestamp ? "sample unknown @\(sample.startDate)" : "sample type unknown"
    }

    private func statisticsQuery(_ type: HKQuantityType, unit: HKUnit, options: HKStatisticsOptions, range: DateInterval) async throws -> Double? {
        try await readQuery { cont in
            let predicate = HKQuery.predicateForSamples(withStart: range.start, end: range.end, options: .strictStartDate)
            return HKStatisticsQuery(quantityType: type, quantitySamplePredicate: predicate, options: options) { _, result, error in
                if let error {
                    if Self.isHealthKitNoDataError(error) { cont.resume(returning: nil); return }
                    cont.resume(throwing: error); return
                }
                let quantity = options == .cumulativeSum ? result?.sumQuantity() : result?.averageQuantity()
                cont.resume(returning: quantity?.doubleValue(for: unit))
            }
        }
    }

    private func sumCategoryDurations(_ type: HKCategoryType, range: DateInterval) async throws -> TimeInterval? {
        let samples = (try await fetchRawSamples(for: type, range: range, limit: HKObjectQueryNoLimit)) as? [HKCategorySample] ?? []
        guard !samples.isEmpty else { return 0 }
        let asleepValues: Set<Int>
        if #available(iOS 16.0, *) {
            asleepValues = [
                HKCategoryValueSleepAnalysis.asleepUnspecified.rawValue, HKCategoryValueSleepAnalysis.asleepCore.rawValue,
                HKCategoryValueSleepAnalysis.asleepDeep.rawValue, HKCategoryValueSleepAnalysis.asleepREM.rawValue
            ]
        } else { asleepValues = [1] }
        let intervals = samples.filter { asleepValues.contains($0.value) }.compactMap { sample -> DateInterval? in
            let start = max(sample.startDate, range.start), end = min(sample.endDate, range.end)
            return end > start ? DateInterval(start: start, end: end) : nil
        }.sorted { $0.start < $1.start }
        var total: TimeInterval = 0
        var merged: DateInterval?
        for interval in intervals {
            guard let current = merged else { merged = interval; continue }
            if interval.start <= current.end { merged = DateInterval(start: current.start, end: max(current.end, interval.end)) }
            else { total += current.duration; merged = interval }
        }
        return total + (merged?.duration ?? 0)
    }

    private func mostRecentWorkout(range: DateInterval) async throws -> HKWorkout? {
        try await fetchRawSamples(for: HKObjectType.workoutType(), range: range, limit: 1, strictStart: true, sortDescending: true).first as? HKWorkout
    }

    public func hasRequestedReadAuthorization() async -> Bool {
        guard HKHealthStore.isHealthDataAvailable() else { return false }
        if UserDefaults.standard.bool(forKey: Self.authorizationRequestCompletedKey) { return true }
        return await allReadTypesRequested()
    }

    private func allReadTypesRequested() async -> Bool {
        await withCheckedContinuation { cont in
            healthStore.getRequestStatusForAuthorization(toShare: [], read: defaultReadTypes) { status, error in
                cont.resume(returning: error == nil && status == .unnecessary)
            }
        }
    }

    public func startObserverQueries() {
        observerLock.lock()
        let alreadyStarted = !observerQueries.isEmpty
        observerLock.unlock()
        guard !alreadyStarted else { return }
        try? registerObserverQueries(for: defaultReadTypes)
    }

    public func registerObserverQueries(for types: Set<HKObjectType>) throws {
        for case let sampleType as HKSampleType in types {
            let query = HKObserverQuery(sampleType: sampleType, predicate: nil) { _, completionHandler, error in
                if let error {
                    let nsError = error as NSError
                    let isNotDetermined = nsError.domain == HKError.errorDomain && nsError.code == HKError.errorAuthorizationNotDetermined.rawValue
                    Logger.shared.log(isNotDetermined ? .debug : .warn, "HealthDataSource", "Observer query error", metadata: ["error": error.localizedDescription])
                    completionHandler(); return
                }
                Task { await Self.syncCoordinator.invalidate(); await Self.changeNotifier.schedule(); completionHandler() }
            }
            observerLock.lock(); observerQueries.append(query); observerLock.unlock()
            healthStore.execute(query)
        }
    }

    public func stopObserverQueries() {
        observerLock.lock(); let queries = observerQueries; observerQueries.removeAll(); observerLock.unlock()
        queries.forEach(healthStore.stop)
        Logger.shared.log(.debug, "HealthDataSource", "Observer queries stopped")
    }
}

extension Notification.Name {
    static let nolaHealthDataDidChange = Notification.Name("com.gaojc.Nola.healthDataDidChange")
}

private extension HKWorkoutActivityType {
    var name: String {
        switch self {
        case .running: NSLocalizedString("autogen.HealthDataSource.8eb2fcd6", comment: "AUTOGEN")
        case .walking: NSLocalizedString("autogen.HealthDataSource.191f5b40", comment: "AUTOGEN")
        case .cycling: NSLocalizedString("autogen.HealthDataSource.596c5a92", comment: "AUTOGEN")
        case .yoga: NSLocalizedString("autogen.HealthDataSource.9e5ab613", comment: "AUTOGEN")
        case .swimming: NSLocalizedString("autogen.HealthDataSource.b66f447b", comment: "AUTOGEN")
        default: NSLocalizedString("autogen.HealthDataSource.a3350811", comment: "AUTOGEN")
        }
    }
}

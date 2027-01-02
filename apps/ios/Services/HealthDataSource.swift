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

/// Asks for the health data and tells pages when it changes.
public final class HealthDataSource: @unchecked Sendable {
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

    private func hasSample(of type: HKSampleType, in range: DateInterval) async throws -> Bool {
        try await HealthQueryWait<Bool>.read(from: healthStore) { wait in
            let predicate = HKQuery.predicateForSamples(withStart: range.start, end: range.end)
            return HKSampleQuery(sampleType: type, predicate: predicate, limit: 1, sortDescriptors: nil) { _, samples, error in
                if let error { wait.resume(throwing: error) } else { wait.resume(returning: samples?.isEmpty == false) }
            }
        }
    }

    private func canReadAnySampleType(_ types: Set<HKObjectType>) async -> Bool {
        let now = Date()
        let range = DateInterval(start: now.addingTimeInterval(-24 * 60 * 60), end: now)
        for case let sampleType as HKSampleType in types {
            do {
                if try await hasSample(of: sampleType, in: range) { return true }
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
        return completed
    }

    public func requestAuthorization() async throws -> Bool { try await requestAuthorization(read: defaultReadTypes) }

    public func currentReadAuthorizationState() async -> ReadAuthorizationState {
        guard HKHealthStore.isHealthDataAvailable() else { return .unavailable }
        if !Self.hasCompletedAuthorizationRequest, !(await allReadTypesRequested()) { return .notDetermined }
        return await canReadAnySampleType(defaultReadTypes) ? .authorized : .notDetermined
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
                Task { await Self.changeNotifier.schedule(); completionHandler() }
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

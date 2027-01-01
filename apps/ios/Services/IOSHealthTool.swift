// SPDX-License-Identifier: AGPL-3.0-only
// HealthKit reads for Core-approved device tool calls.

import Foundation

@MainActor
struct IOSHealthTool {
    nonisolated enum Metric: String, CaseIterable, Sendable {
        case steps, distance, exercise, sleep
        case activeEnergy = "active_energy"
        case heartRate = "heart_rate"
        case restingHeartRate = "resting_heart_rate"
        case workout, weight, hrv
        case bodyFat = "body_fat"
        case oxygen = "blood_oxygen"
        case systolic = "systolic_pressure"
        case diastolic = "diastolic_pressure"
    }

    nonisolated struct Reading: Sendable {
        let value: Double
        let unit: String
        var observedAt: Date? = nil
        var activity: String? = nil
    }

    private let enabled: () -> Bool
    private let read: @Sendable (Metric, Date, Date) async throws -> Reading?

    init(enabled: @escaping () -> Bool,
         read: @escaping @Sendable (Metric, Date, Date) async throws -> Reading?) {
        self.enabled = enabled
        self.read = read
    }

    init(container: ServiceContainer) {
        let repository = HealthDashboardRepository(runtime: nil)
        self.init(enabled: { [weak container] in
            container?.healthDataSourceEnabled == true && container?.healthDataSource != nil
                && HealthDataSource.hasCompletedAuthorizationRequest
        }, read: { try await repository.readMetric($0, start: $1, end: $2) })
    }

    var isAvailable: Bool { enabled() }

    private var adapter: IOSDataSourceTools { .init(fetcher: nil, model: nil, health: self) }

    func schema(owner: String, runtime: IOSApplicationRuntime) throws -> [String: Any]? {
        try adapter.schemas(owner: owner, runtime: runtime).first {
            $0["name"] as? String == IOSDataSourceTools.Tool.health.rawValue
        }
    }

    func respond(owner: String, runtime: IOSApplicationRuntime, arguments: Any) async -> [String: Any] {
        await adapter.respond(.health, owner: owner, runtime: runtime, arguments: arguments)
    }

    private func days(_ args: [String: Any], now: Date) -> [DateInterval]? {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        let today = calendar.startOfDay(for: now)
        let format = ISO8601DateFormatter()
        format.formatOptions = [.withFullDate]
        format.timeZone = calendar.timeZone
        func parse(_ key: String) -> Date? {
            guard let text = args[key] as? String else { return nil }
            if text == "today" { return today }
            if text.hasPrefix("-"), text.hasSuffix("d"), let n = Int(text.dropFirst().dropLast()) {
                return calendar.date(byAdding: .day, value: -n, to: today)
            }
            guard let date = format.date(from: text), format.string(from: date) == text else { return nil }
            return calendar.startOfDay(for: date)
        }
        // Mixed relative and absolute dates only have a length in this device's time zone.
        guard var start = parse("start_date"), let last = parse("end_date"), start <= last, last <= today,
              let days = calendar.dateComponents([.day], from: start, to: last).day, days < 31 else { return nil }
        var result: [DateInterval] = []
        while start <= last {
            guard let next = calendar.date(byAdding: .day, value: 1, to: start) else { return nil }
            result.append(DateInterval(start: start, end: min(next, now)))
            start = next
        }
        return result
    }

    func readMetrics(_ args: [String: Any]) async -> [String: Any] {
        let unavailable = IOSDataSourceTools.unavailable
        guard isAvailable, let names = args["metrics"] as? [String],
              let ranges = days(args, now: Date()) else { return unavailable }
        let stamp = ISO8601DateFormatter()
        stamp.timeZone = .current
        let day = ISO8601DateFormatter()
        day.formatOptions = [.withFullDate]
        day.timeZone = stamp.timeZone
        var rows: [[String: Any]] = ranges.map { ["date": day.string(from: $0.start)] }
        var units: [String: String] = [:]
        var failed: [String] = []
        // Bound concurrency to one query per metric. A failed metric cannot erase other results.
        await withTaskGroup(of: (Metric, [Int: Reading], Bool).self) { group in
            for metric in names.compactMap(Metric.init(rawValue:)) {
                group.addTask { [read] in
                    var values: [Int: Reading] = [:]
                    for (index, range) in ranges.enumerated() {
                        guard !Task.isCancelled else { break }
                        do {
                            values[index] = try await read(metric, range.start, range.end)
                        } catch {
                            if HealthDataSource.isHealthKitNoDataError(error) { continue }
                            return (metric, values, true)
                        }
                    }
                    return (metric, values, false)
                }
            }
            for await (metric, values, failure) in group {
                if failure { failed.append(metric.rawValue) }
                for (index, reading) in values where reading.value.isFinite {
                    let key = metric.rawValue
                    units[key] = reading.unit
                    rows[index][key] = (reading.value * 100).rounded() / 100
                    if let date = reading.observedAt { rows[index][key + "_at"] = stamp.string(from: date) }
                    if let activity = reading.activity { rows[index]["workout_type"] = activity }
                }
            }
        }
        guard !Task.isCancelled, isAvailable else { return unavailable }
        if units.isEmpty && !failed.isEmpty { return unavailable }
        let output: [String: Any] = ["days": rows, "units": units, "failed_metrics": failed,
                                    "status": units.isEmpty ? "no_readable_data" : "ok"]
        return ["is_error": false, "output": output,
                "summary": units.isEmpty ? HealthDashboardError.noReadableData.localizedDescription : DataSourceType.health.displayName]
    }
}

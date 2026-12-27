// SPDX-License-Identifier: AGPL-3.0-only
// Conversation-scoped HealthKit tool for direct iPhone model turns.

import Foundation

@MainActor
struct IOSHealthTool {
    nonisolated static let name = "device_read_health"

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
        }, read: { try await repository.readMetric($0, start: $1, end: $2) })
    }

    private func allowed(_ owner: String, _ runtime: IOSApplicationRuntime) throws -> Bool {
        guard enabled(), UUID(uuidString: owner) != nil else { return false }
        return try IOSConversationAccess.systemSources(owner, runtime: runtime).allowed
            .contains(DataSourceType.health.conversationSourceKey)
    }

    func schema(owner: String, runtime: IOSApplicationRuntime) throws -> [String: Any]? {
        guard try allowed(owner, runtime) else { return nil }
        let date: [String: Any] = ["type": "string", "description": "Local YYYY-MM-DD, today, or -Nd (e.g. -6d for six days ago)."]
        return [
            "name": Self.name, "read_only": true, "domain": "system", "tier": "core",
            "description": """
                Read Apple Health on this iPhone only when needed for the user's request. Batch relevant metrics and days in one call. \
                Inclusive local dates, up to 31 days per call. For the last week including today use -6d through today. \
                Returns daily totals for steps, walking/running distance, active energy and exercise, latest heart rates, \
                latest sleep session ending each day and latest workout starting each day. Latest daily weight, body fat, blood oxygen, \
                HRV (SDNN) and blood pressure readings include timestamps. Request both pressure metrics and only pair matching times. \
                Missing values are unknown, never zero.
                """,
            "parameters": [
                "type": "object", "additionalProperties": false,
                "properties": [
                    "metrics": ["type": "array", "items": ["type": "string", "enum": Metric.allCases.map(\.rawValue)],
                                "minItems": 1, "maxItems": Metric.allCases.count] as [String: Any],
                    "start_date": date, "end_date": date
                ],
                "required": ["metrics", "start_date", "end_date"]
            ] as [String: Any]
        ]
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
            if text.hasPrefix("-"), text.hasSuffix("d"), let n = Int(text.dropFirst().dropLast()), (0...36500).contains(n) {
                return calendar.date(byAdding: .day, value: -n, to: today)
            }
            guard let date = format.date(from: text), format.string(from: date) == text else { return nil }
            return calendar.startOfDay(for: date)
        }
        guard var start = parse("start_date"), let last = parse("end_date"), start <= last, last <= today else { return nil }
        var result: [DateInterval] = []
        while start <= last {
            guard result.count < 31, let next = calendar.date(byAdding: .day, value: 1, to: start) else { return nil }
            result.append(DateInterval(start: start, end: min(next, now)))
            start = next
        }
        return result
    }

    func respond(owner: String, runtime: IOSApplicationRuntime, arguments: Any) async -> [String: Any] {
        func error(_ code: String, _ message: String) -> [String: Any] {
            ["is_error": true, "error_code": code, "error": message]
        }
        let unavailable = error("health_unavailable", HealthDashboardError.unavailable.localizedDescription)
        guard (try? allowed(owner, runtime)) == true else { return unavailable }
        guard let args = arguments as? [String: Any], args.count == 3,
              let names = args["metrics"] as? [String], (1...Metric.allCases.count).contains(names.count),
              Set(names).count == names.count, let ranges = days(args, now: Date()),
              names.allSatisfy({ Metric(rawValue: $0) != nil }) else {
            return error("invalid_health_metrics_or_date_range", String(format: String(localized: "error.llm.invalid_input"), "metrics, start_date, end_date"))
        }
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
        guard !Task.isCancelled, (try? allowed(owner, runtime)) == true else { return unavailable }
        if units.isEmpty && !failed.isEmpty { return unavailable }
        let output: [String: Any] = ["days": rows, "units": units, "failed_metrics": failed,
                                    "status": units.isEmpty ? "no_readable_data" : "ok"]
        return ["is_error": false, "output": output,
                "summary": units.isEmpty ? HealthDashboardError.noReadableData.localizedDescription : DataSourceType.health.displayName]
    }
}

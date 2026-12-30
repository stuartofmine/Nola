// SPDX-License-Identifier: AGPL-3.0-only
import Foundation

/// Pure Core planning. No history lookup, authorization or task submission during previews.
nonisolated struct AppleAutomationSchedule {
    let frequency: String
    var time: String? = nil
    var weekday: Int? = nil // Foundation and the planner both use Sunday = 1.
    var cron: String? = nil
    var timezone: String? = nil

    static func validCron(_ expression: String) -> Bool {
        Self(frequency: "custom_cron", cron: expression).next(after: .now) != nil
    }

    /// When it runs, in the words of Core. Every client shows the same line.
    var text: String {
        var request = plan
        if let shown = timezone, shown == TimeZone.current.identifier { request["timezone"] = nil } else { request["timezone"] = timezone }
        request["locale"] = ComposerCommand.locale
        return appleCorePlanAutomation(request)?["schedule_text"] as? String ?? frequency
    }

    func next(after: Date) -> Date? {
        runs(after: after, count: 1).first
    }

    private var plan: [String: Any] {
        var request: [String: Any] = ["frequency": frequency]
        if let time { request["time"] = time }
        if let weekday { request["weekday"] = weekday }
        if frequency == "custom_cron", let cron, !cron.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { request["cron"] = cron }
        return request
    }

    private func runs(after: Date, count: Int) -> [Date] {
        var request = plan
        if frequency == "custom_cron", request["cron"] == nil { return [] }
        request["now_ms"] = Int64((after.timeIntervalSince1970 * 1000).rounded(.down))
        request["timezone"] = timezone ?? TimeZone.current.identifier
        request["count"] = count
        let values = appleCorePlanAutomation(request)?["upcoming_runs_ms"] as? [NSNumber] ?? []
        return values.map { Date(timeIntervalSince1970: $0.doubleValue / 1000) }
    }

    /// A full page can end days before the actual wake. Narrow the remaining window
    /// instead of enumerating every minute or treating the first page as the last.
    func latest(after start: Date, through end: Date) -> Date? {
        var lower = start
        var upper = end
        var latest: Date?
        while lower < upper {
            let page = runs(after: lower, count: 20)
            if let last = page.last(where: { $0 <= end }) {
                latest = last
                guard page.count == 20, page.last == last, last < upper else { break }
                lower = last
            } else {
                upper = lower
                guard let latest else { break }
                lower = latest
            }
            guard upper.timeIntervalSince(lower) >= 60 else { break }
            lower = lower.addingTimeInterval(upper.timeIntervalSince(lower) / 2)
        }
        return latest
    }
}

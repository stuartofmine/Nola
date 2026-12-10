// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ScheduledTimeParser logic in the iOS service layer.
// - Interfaces:
//   - ScheduledTimeParser
// - APIs:
//   - none
//
import Foundation

enum ScheduledTimeParser {
    /// Parses a scheduled time representation into (hour, minute).
    ///
    /// Supported inputs:
    /// - "HH:mm" (preferred)
    /// - "HH:mm:ss" (seconds ignored)
    /// - ISO-8601 date-times (e.g. "2026-01-10T08:00:00+08:00")
    /// - Full-width colon variants (e.g. NSLocalizedString("autogen.ScheduledTimeParser.2d4817f7", comment: "AUTOGEN: 08：30"))
    /// - Whitespace/newline padded strings
    /// - "HHmm" (e.g. "0830")
    static func parseHourMinute(_ raw: String) -> (hour: Int, minute: Int)? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        let normalized = trimmed.replacingOccurrences(of: "：", with: ":")

        // Handle localized meridiem formats like NSLocalizedString("autogen.ScheduledTimeParser.e05453c8", comment: "AUTOGEN") / NSLocalizedString("autogen.ScheduledTimeParser.b9ccd93e", comment: "AUTOGEN").
        if let hm = parseLocalizedMeridiemHourMinute(normalized) {
            return hm
        }

        // Try ISO-8601 first if it looks like a date-time.
        if normalized.contains("T") {
            let iso = ISO8601DateFormatter()
            if let date = iso.date(from: normalized) {
                let cal = Calendar.current
                let h = cal.component(.hour, from: date)
                let m = cal.component(.minute, from: date)
                guard (0...23).contains(h), (0...59).contains(m) else { return nil }
                return (h, m)
            }
        }

        // Try HHmm compact form.
        if normalized.count == 4, normalized.allSatisfy({ $0.isNumber }) {
            let hStr = String(normalized.prefix(2))
            let mStr = String(normalized.suffix(2))
            if let h = Int(hStr), let m = Int(mStr), (0...23).contains(h), (0...59).contains(m) {
                return (h, m)
            }
        }

        // Try HH:mm or HH:mm:ss
        let parts = normalized.split(separator: ":", omittingEmptySubsequences: true)
        guard parts.count >= 2 else { return nil }

        let hStr = String(parts[0]).trimmingCharacters(in: .whitespacesAndNewlines)
        let mStr = String(parts[1]).trimmingCharacters(in: .whitespacesAndNewlines)
        guard let h = Int(hStr), let m = Int(mStr) else { return nil }
        guard (0...23).contains(h), (0...59).contains(m) else { return nil }
        return (h, m)
    }

    /// Formats a Date into canonical "HH:mm" for storage (locale-independent).
    static func formatHHmm(from date: Date, timeZone: TimeZone = .current) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = timeZone
        formatter.dateFormat = "HH:mm"
        return formatter.string(from: date)
    }

    /// Normalizes a scheduled time string into canonical "HH:mm".
    static func normalizeToHHmm(_ raw: String) -> String? {
        guard let hm = parseHourMinute(raw) else { return nil }
        return String(format: "%02d:%02d", hm.hour, hm.minute)
    }

    /// All supported automation frequencies in display order.
    static let allAutomationFrequencies: [String] = [
        "daily", "weekdays", "weekly", "monthly", "hourly",
        "every_30m", "every_15m", "every_5m", "custom_cron", "manual"
    ]

    /// Normalizes schedule frequency into canonical values used by the app.
    /// Returns nil if the schedule should be treated as disabled.
    static func normalizeFrequency(_ raw: String?) -> String? {
        guard let raw else { return nil }
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        switch trimmed.lowercased() {
        case "none", "off", "disabled":
            return nil
        case "once", "one_time", "one-time":
            return "once"
        case "daily":
            return "daily"
        case "weekdays", "weekday", "mon-fri", "workdays":
            return "weekdays"
        case "weekly":
            return "weekly"
        case "monthly":
            return "monthly"
        case "hourly", "every_1h", "1h":
            return "hourly"
        case "every_30m", "30m":
            return "every_30m"
        case "every_15m", "15m":
            return "every_15m"
        case "every_5m", "5m":
            return "every_5m"
        case "custom_cron", "cron":
            return "custom_cron"
        case "manual", "on_demand", "webhook":
            return "manual"
        default:
            // Unknown values are treated as disabled to avoid silent mis-scheduling.
            return nil
        }
    }

    /// Returns true if the given canonical frequency uses an HH:mm clock time.
    static func frequencyRequiresTime(_ frequency: String) -> Bool {
        switch frequency {
        case "daily", "weekdays", "weekly", "monthly", "hourly":
            return true
        default:
            return false
        }
    }

    /// Validates a standard 5-field cron expression (minute hour dom month dow).
    static func isValidCronExpression(_ raw: String) -> Bool {
        let fields = raw.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(whereSeparator: { $0.isWhitespace })
        guard fields.count == 5 else { return false }
        let bounds: [(Int, Int)] = [(0, 59), (0, 23), (1, 31), (1, 12), (0, 7)]
        for (field, (minVal, maxVal)) in zip(fields, bounds) {
            let parts = field.split(separator: ",", omittingEmptySubsequences: false)
            guard !parts.isEmpty else { return false }
            for part in parts {
                guard !part.isEmpty else { return false }
                let stepSplit = part.split(separator: "/", omittingEmptySubsequences: false)
                guard stepSplit.count == 1 || stepSplit.count == 2 else { return false }
                if stepSplit.count == 2 {
                    guard let step = Int(stepSplit[1]), step > 0 else { return false }
                }
                let rangePart = stepSplit[0]
                if rangePart == "*" { continue }
                let dashSplit = rangePart.split(separator: "-", omittingEmptySubsequences: false)
                if dashSplit.count == 1 {
                    guard let value = Int(dashSplit[0]), (minVal...maxVal).contains(value) else { return false }
                } else if dashSplit.count == 2 {
                    guard let start = Int(dashSplit[0]), let end = Int(dashSplit[1]),
                          (minVal...maxVal).contains(start), (minVal...maxVal).contains(end),
                          start <= end else { return false }
                } else {
                    return false
                }
            }
        }
        return true
    }

    /// Evaluates whether a single 5-field cron field matches an integer value.
    private static func cronFieldMatches(_ field: Substring, value: Int, isWeekday: Bool = false) -> Bool {
        let normalizedValue = isWeekday && value == 7 ? 0 : value
        for part in field.split(separator: ",") {
            let stepSplit = part.split(separator: "/", maxSplits: 1)
            let step = stepSplit.count == 2 ? (Int(stepSplit[1]) ?? 1) : 1
            guard step > 0 else { continue }
            let rangePart = stepSplit[0]
            if rangePart == "*" {
                if normalizedValue % step == 0 { return true }
                continue
            }
            let dashSplit = rangePart.split(separator: "-", maxSplits: 1)
            if dashSplit.count == 1, let target = Int(dashSplit[0]) {
                let normTarget = isWeekday && target == 7 ? 0 : target
                if normalizedValue == normTarget { return true }
            } else if dashSplit.count == 2, let start = Int(dashSplit[0]), let end = Int(dashSplit[1]) {
                if isWeekday {
                    for day in start...end where (day - start) % step == 0 {
                        if (day == 7 ? 0 : day) == normalizedValue { return true }
                    }
                } else if (start...end).contains(normalizedValue), (normalizedValue - start) % step == 0 {
                    return true
                }
            }
        }
        return false
    }

    /// Checks whether a 5-field cron expression matches the given Date in the provided Calendar.
    static func cronMatches(_ expression: String, date: Date, calendar: Calendar = .current) -> Bool {
        let fields = expression.trimmingCharacters(in: .whitespacesAndNewlines)
            .split(whereSeparator: { $0.isWhitespace })
        guard fields.count == 5, isValidCronExpression(expression) else { return false }
        let comps = calendar.dateComponents([.minute, .hour, .day, .month, .weekday], from: date)
        guard let minute = comps.minute, let hour = comps.hour, let day = comps.day,
              let month = comps.month, let calWeekday = comps.weekday else { return false }
        // Calendar weekday: 1 = Sunday ... 7 = Saturday -> Cron weekday: 0 = Sunday ... 6 = Saturday
        let cronWeekday = calWeekday - 1
        return cronFieldMatches(fields[0], value: minute)
            && cronFieldMatches(fields[1], value: hour)
            && cronFieldMatches(fields[2], value: day)
            && cronFieldMatches(fields[3], value: month)
            && cronFieldMatches(fields[4], value: cronWeekday, isWeekday: true)
    }

    /// Computes the next Date strictly after `after` matching a 5-field cron expression (bounded search up to 35 days).
    static func nextCronDate(expression: String, after: Date, calendar: Calendar = .current) -> Date? {
        guard isValidCronExpression(expression) else { return nil }
        let floorSec = floor(after.timeIntervalSince1970 / 60.0) * 60.0
        var candidate = Date(timeIntervalSince1970: floorSec + 60.0)
        let maxMinutes = 35 * 24 * 60
        for _ in 0..<maxMinutes {
            if cronMatches(expression, date: candidate, calendar: calendar) {
                return candidate
            }
            candidate = candidate.addingTimeInterval(60)
        }
        return nil
    }

    /// Computes the most recent Date at or before `before` matching a 5-field cron expression (bounded search up to 8 days).
    static func mostRecentCronDate(expression: String, atOrBefore reference: Date, calendar: Calendar = .current) -> Date? {
        guard isValidCronExpression(expression) else { return nil }
        let floorSec = floor(reference.timeIntervalSince1970 / 60.0) * 60.0
        var candidate = Date(timeIntervalSince1970: floorSec)
        let maxMinutes = 8 * 24 * 60
        for _ in 0..<maxMinutes {
            if cronMatches(expression, date: candidate, calendar: calendar) {
                return candidate
            }
            candidate = candidate.addingTimeInterval(-60)
        }
        return nil
    }

    /// Localized display label for an automation frequency.
    static func localizedFrequencyLabel(_ frequency: String) -> String {
        switch frequency {
        case "once":
            return NSLocalizedString("scheduled.actions.frequency.once", value: "Once", comment: "One-off scheduled action frequency")
        case "daily":
            return NSLocalizedString("common.frequency.daily", value: "Daily", comment: "Daily frequency")
        case "weekdays":
            return NSLocalizedString("frequency.weekdays", tableName: "AutomationCenter", value: "Weekdays (Mon–Fri)", comment: "Weekdays automation frequency")
        case "weekly":
            return NSLocalizedString("common.frequency.weekly", value: "Weekly", comment: "Weekly frequency")
        case "monthly":
            return NSLocalizedString("frequency.monthly", tableName: "AutomationCenter", value: "Monthly (1st)", comment: "Monthly automation frequency")
        case "hourly":
            return NSLocalizedString("frequency.hourly", tableName: "AutomationCenter", value: "Hourly", comment: "Hourly automation frequency")
        case "every_30m":
            return NSLocalizedString("frequency.every_30m", tableName: "AutomationCenter", value: "Every 30 minutes", comment: "Every 30 minutes automation frequency")
        case "every_15m":
            return NSLocalizedString("frequency.every_15m", tableName: "AutomationCenter", value: "Every 15 minutes", comment: "Every 15 minutes automation frequency")
        case "every_5m":
            return NSLocalizedString("frequency.every_5m", tableName: "AutomationCenter", value: "Every 5 minutes", comment: "Every 5 minutes automation frequency")
        case "custom_cron":
            return NSLocalizedString("frequency.custom_cron", tableName: "AutomationCenter", value: "Custom Cron", comment: "Custom Cron automation frequency")
        case "manual":
            return NSLocalizedString("frequency.manual", tableName: "AutomationCenter", value: "Manual / Webhook only", comment: "Manual or webhook automation frequency")
        default:
            return frequency
        }
    }

    private static func parseLocalizedMeridiemHourMinute(_ normalized: String) -> (hour: Int, minute: Int)? {
        let s = normalized.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !s.isEmpty else { return nil }

        // Prefix forms: NSLocalizedString("autogen.ScheduledTimeParser.1e38b4e4", comment: "AUTOGEN"), NSLocalizedString("autogen.ScheduledTimeParser.ad12f310", comment: "AUTOGEN"), NSLocalizedString("autogen.ScheduledTimeParser.35be2453", comment: "AUTOGEN"), NSLocalizedString("autogen.ScheduledTimeParser.0cb01238", comment: "AUTOGEN")
        if let match = s.firstMatch(of: /^(上午|下午|中午|晚上)\s*(\d{1,2})\s*:\s*(\d{2})(?:\s*:\s*\d{2})?$/) {
            let meridiem = String(match.1)
            guard let hour = Int(match.2), let minute = Int(match.3) else { return nil }
            guard (1...12).contains(hour), (0...59).contains(minute) else { return nil }
            let h: Int
            switch meridiem {
            case NSLocalizedString("autogen.ScheduledTimeParser.e214ee22", comment: "AUTOGEN"):
                h = (hour == 12) ? 0 : hour
            case NSLocalizedString("autogen.ScheduledTimeParser.1dfaab65", comment: "AUTOGEN"), NSLocalizedString("autogen.ScheduledTimeParser.76a41594", comment: "AUTOGEN"):
                h = (hour == 12) ? 12 : (hour + 12)
            case NSLocalizedString("autogen.ScheduledTimeParser.0c5382c1", comment: "AUTOGEN"):
                // Treat NSLocalizedString("autogen.ScheduledTimeParser.637448a8", comment: "AUTOGEN") as 12:xx; for 1-11, prefer PM semantics.
                h = (hour == 12) ? 12 : (hour + 12)
            default:
                return nil
            }
            guard (0...23).contains(h) else { return nil }
            return (h, minute)
        }

        // Suffix forms: "11:31 PM" / "9:05 am"
        if let match = s.firstMatch(of: /^(\d{1,2})\s*:\s*(\d{2})\s*([AaPp][Mm])$/) {
            guard let hour = Int(match.1), let minute = Int(match.2) else { return nil }
            guard (1...12).contains(hour), (0...59).contains(minute) else { return nil }
            let ampm = String(match.3).lowercased()
            let h: Int
            if ampm == "am" {
                h = (hour == 12) ? 0 : hour
            } else {
                h = (hour == 12) ? 12 : (hour + 12)
            }
            return (h, minute)
        }

        // Prefix forms: "PM 11:31" / "am 9:05"
        if let match = s.firstMatch(of: /^([AaPp][Mm])\s*(\d{1,2})\s*:\s*(\d{2})$/) {
            guard let hour = Int(match.2), let minute = Int(match.3) else { return nil }
            guard (1...12).contains(hour), (0...59).contains(minute) else { return nil }
            let ampm = String(match.1).lowercased()
            let h: Int
            if ampm == "am" {
                h = (hour == 12) ? 0 : hour
            } else {
                h = (hour == 12) ? 12 : (hour + 12)
            }
            return (h, minute)
        }

        return nil
    }
}

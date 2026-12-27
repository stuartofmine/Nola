// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements RustInterop logic in the iOS service layer.
// - Interfaces:
//   - RustInterop
// - APIs:
//   - none
//
import Foundation

/// Native iOS helpers for event lookup, scheduling and notification rules.
public struct RustInterop {
    private final class RulesState: @unchecked Sendable {
        let lock = NSLock()
        var config = RulesConfig(priorityThreshold: 0.6, quietHoursStart: 22, quietHoursEnd: 7, throttleWindowHours: 24)
        var recentNotifications: [String: Date] = [:]
    }

    private static let rulesState = RulesState()

    public struct ScheduleDecision: Codable {
        public let event: ProcessedEvent
        public let scheduledTime: String?
    }

    public struct RulesConfig: Codable {
        public var priorityThreshold: Double
        public var quietHoursStart: Int
        public var quietHoursEnd: Int
        public var throttleWindowHours: Int
    }

    public static func generateDedupeKey(source: String, title: String, dateISO: String?, sourceId: String?) -> String? {
        let normalizedTitle = normalizeTitle(title)
        let titleHash = stableHexHash(normalizedTitle)
        let normalizedDate = normalizedDateComponent(from: dateISO)
        let normalizedSourceId = sourceId?.trimmingCharacters(in: .whitespacesAndNewlines)

        if let normalizedSourceId, !normalizedSourceId.isEmpty {
            return "\(source):\(normalizedSourceId):\(titleHash):\(normalizedDate)"
        }
        return "\(source):\(titleHash):\(normalizedDate)"
    }

    public static func schedulerSchedule(_ processedData: Data, targetHour: Int) -> [ScheduleDecision]? {
        guard let processedEvents = tryDecode([ProcessedEvent].self, from: processedData) else {
            Logger.shared.log(.warn, "RustInterop", "Failed to decode payload for schedulerSchedule")
            return nil
        }

        let calendar = Calendar.current
        let decisions = processedEvents.map { event in
            guard let date = event.date else {
                return ScheduleDecision(event: event, scheduledTime: nil)
            }

            var components = calendar.dateComponents([.year, .month, .day], from: date)
            components.hour = max(0, min(targetHour, 23))
            components.minute = 0
            components.second = 0
            let scheduledDate = calendar.date(from: components)
            return ScheduleDecision(event: event, scheduledTime: scheduledDate.map(formatISO8601))
        }

        return decisions
    }

    public static func rulesFilter(_ processedData: Data) -> [NotificationCandidate]? {
        guard let processedEvents = tryDecode([ProcessedEvent].self, from: processedData) else {
            Logger.shared.log(.warn, "RustInterop", "Failed to decode payload for rulesFilter")
            return nil
        }

        let now = Date()
        rulesState.lock.lock()
        let config = rulesState.config
        pruneRecentNotifications(now: now)
        let recent = rulesState.recentNotifications
        rulesState.lock.unlock()

        return processedEvents.compactMap { event in
            // Strict allowlist policy: passive data sources (health/steps, calendar holidays/festivals,
            // reminders) remain readable as Data Sources in chat context, never OS notification alerts.
            let rawSource = event.source.rawValue.lowercased()
            if rawSource == "health" || rawSource == "calendar" || rawSource == "calendars" || rawSource == "reminder" || rawSource == "reminders" {
                return nil
            }
            guard event.priority >= config.priorityThreshold else { return nil }

            let key = event.dedupeKey.isEmpty
                ? (generateDedupeKey(source: event.source.rawValue, title: event.title, dateISO: event.start ?? event.due, sourceId: event.sourceId) ?? event.id)
                : event.dedupeKey

            if let sentAt = recent[key],
               now.timeIntervalSince(sentAt) < TimeInterval(max(0, config.throttleWindowHours)) * 3600 {
                return nil
            }

            return NotificationCandidate(
                event: event,
                dedupeKey: key,
                text: event.title,
                actionType: actionType(for: event)
            )
        }
    }

    public static func rulesMarkSent(_ dedupe: String) {
        rulesState.lock.lock()
        rulesState.recentNotifications[dedupe] = Date()
        pruneRecentNotifications(now: Date())
        rulesState.lock.unlock()
    }

    public static func rulesIsQuietHours() -> Bool {
        rulesState.lock.lock()
        let config = rulesState.config
        rulesState.lock.unlock()

        let hour = Calendar.current.component(.hour, from: Date())
        if config.quietHoursStart == config.quietHoursEnd {
            return false
        }
        if config.quietHoursStart < config.quietHoursEnd {
            return hour >= config.quietHoursStart && hour < config.quietHoursEnd
        }
        return hour >= config.quietHoursStart || hour < config.quietHoursEnd
    }

    public static func rulesClearHistory() {
        rulesState.lock.lock()
        rulesState.recentNotifications.removeAll()
        rulesState.lock.unlock()
    }

    public static func findProcessedEventInList(processed: [ProcessedEvent], key: String) -> ProcessedEvent? {
        if let exact = processed.first(where: { $0.dedupeKey == key || $0.id == key || $0.sourceId == key }) {
            return exact
        }

        return processed.first(where: {
            $0.dedupeKey.contains(key) ||
            key.contains($0.dedupeKey) ||
            $0.title.localizedCaseInsensitiveContains(key)
        })
    }

    private static func actionType(for event: ProcessedEvent) -> ActionType {
        switch event.source {
        case .calendar, .contact, .url:
            return .openCalendar
        case .reminder:
            return .openReminder
        case .health:
            return .openHealth
        }
    }

    private static func pruneRecentNotifications(now: Date) {
        let window = TimeInterval(max(0, rulesState.config.throttleWindowHours)) * 3600
        guard window > 0 else {
            rulesState.recentNotifications.removeAll()
            return
        }

        let cutoff = now.addingTimeInterval(-window)
        rulesState.recentNotifications = rulesState.recentNotifications.filter { $0.value >= cutoff }
    }

    private static func makeJSONDecoder() -> JSONDecoder {
        let decoder = JSONDecoder()
        decoder.dateDecodingStrategy = .iso8601
        return decoder
    }

    private static func tryDecode<T: Decodable>(_ type: T.Type, from data: Data) -> T? {
        try? makeJSONDecoder().decode(type, from: data)
    }

    nonisolated private static func stableHexHash(_ value: String) -> String {
        var hash: UInt64 = 0xcbf29ce484222325
        let prime: UInt64 = 0x00000100000001B3
        for byte in value.utf8 {
            hash ^= UInt64(byte)
            hash &*= prime
        }
        return String(format: "%016llx", hash)
    }

    nonisolated private static func normalizeTitle(_ value: String) -> String {
        let lowercase = value.lowercased()
        let singleSpaces = lowercase.replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression)
        let trimmed = singleSpaces.trimmingCharacters(in: .whitespacesAndNewlines)
        let allowed = CharacterSet.alphanumerics.union(CharacterSet(charactersIn: " "))
        return trimmed.unicodeScalars
            .filter { allowed.contains($0) }
            .map(String.init)
            .joined()
    }

    nonisolated private static func normalizedDateComponent(from dateISO: String?) -> String {
        guard let dateISO = dateISO?.trimmedNilIfEmpty else { return "nodate" }
        if let date = parseFlexibleDate(dateISO) {
            return fullDateString(from: date)
        }
        if dateISO.count >= 10 {
            return String(dateISO.prefix(10))
        }
        return dateISO
    }

    nonisolated fileprivate static func parseFlexibleDate(_ value: String) -> Date? {
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        if let date = iso.date(from: value) { return date }

        iso.formatOptions = [.withInternetDateTime]
        if let date = iso.date(from: value) { return date }

        iso.formatOptions = [.withFullDate]
        if let date = iso.date(from: value) { return date }

        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        if let date = formatter.date(from: value) { return date }

        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.date(from: value)
    }

    nonisolated private static func fullDateString(from date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withFullDate]
        return formatter.string(from: date)
    }

    nonisolated private static func formatISO8601(_ date: Date) -> String {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter.string(from: date)
    }

}

private extension String {
    nonisolated var trimmedNilIfEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

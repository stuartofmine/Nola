// SPDX-License-Identifier: AGPL-3.0-only
import Contacts
import EventKit
import Foundation

/// Converts Core-normalized parameters to native predicates. No permissions,
/// schemas, conversation defaults or Host-supplied URLs belong in this reader.
nonisolated struct MacSourceQuery: Sendable {
    typealias JSON = MacCanonicalJSONValue
    let search, status: String
    let offset, limit: Int
    let month: Int?
    let start, end: Date?

    init(_ args: [String: JSON]) throws {
        search = args["query"]?.journalString ?? ""
        status = args["status"]?.journalString ?? "open"
        offset = Int(args["offset"]?.journalInt64 ?? 0)
        limit = Int(args["limit"]?.journalInt64 ?? 10)
        month = args["birthday_month"]?.journalInt64.map(Int.init)
        func instant(_ key: String) throws -> Date? {
            guard let value = args[key]?.journalString else { return nil }
            let parser = ISO8601DateFormatter()
            if let date = parser.date(from: value) { return date }
            parser.formatOptions.insert(.withFractionalSeconds)
            guard let date = parser.date(from: value) else { throw MacApplicationPortError.invalidResponse }
            return date
        }
        start = try instant("start_iso")
        end = try instant("end_iso")
    }

    private func matches(_ values: [String?]) -> Bool {
        search.isEmpty || values.contains { $0?.localizedCaseInsensitiveContains(search) == true }
    }

    private func page(_ rows: some Sequence<JSON>, events: Bool = false, skipped: Bool = false) -> JSON {
        // Leave space for the tool envelope below the 24 KiB spill threshold.
        var items = [JSON]()
        var remaining = 20 * 1024
        var more = false
        for row in rows.dropFirst(skipped ? 0 : offset) {
            guard items.count < limit else { more = true; break }
            guard let bytes = try? JSONEncoder().encode(row).count, bytes < remaining else {
                more = true
                break
            }
            items.append(row)
            remaining -= bytes + 1
        }
        var output = [events ? "events" : "items": JSON.array(items), "truncated": .bool(more)]
        if more && !items.isEmpty { output["next_offset"] = .number(Double(offset + items.count)) }
        return .object(output)
    }

    func webPage(_ text: String) -> JSON {
        var rows = [JSON]()
        var skip = offset
        text.enumerateLines { line, stop in
            let line = line.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !line.isEmpty else { return }
            var tail = line[...]
            while !tail.isEmpty {
                let chunk = tail.prefix(800)
                tail = tail[chunk.endIndex...]
                guard self.matches([String(chunk)]) else { continue }
                if skip > 0 { skip -= 1; continue }
                rows.append(.object(["content": .string(String(chunk))]))
                if rows.count > self.limit { stop = true; break }
            }
        }
        return page(rows, skipped: true)
    }

    @concurrent
    func read(_ tool: MacDeviceSourceTool) async throws -> JSON {
        try Task.checkCancellation()
        if tool == .contacts { return try contacts() }
        let store = EKEventStore(), now = Date()
        if tool == .calendar {
            let from = start ?? now, until = end ?? from.addingTimeInterval(86_400)
            guard until > from else { throw MacApplicationPortError.invalidResponse }
            let predicate = store.predicateForEvents(withStart: from, end: until, calendars: nil)
            let events = store.events(matching: predicate).filter {
                matches([$0.title, $0.notes, $0.location, $0.calendar.title])
            }.sorted { ($0.startDate, $0.calendarItemIdentifier) < ($1.startDate, $1.calendarItemIdentifier) }
            return page(events.lazy.map { event -> JSON in
                .object(["id": .string(event.calendarItemIdentifier), "title": .string(String((event.title ?? "").prefix(200))),
                         "calendar": .string(String(event.calendar.title.prefix(100))), "all_day": .bool(event.isAllDay),
                         "start_iso": .string(event.startDate.ISO8601Format()), "end_iso": .string(event.endDate.ISO8601Format()),
                         "location": .string(String((event.location ?? "").prefix(150))),
                         "notes": .string(String((event.notes ?? "").prefix(400)))])
            }, events: true)
        }
        guard tool == .reminders else { throw MacApplicationPortError.invalidResponse }
        return try await withCheckedThrowingContinuation { continuation in
            store.fetchReminders(matching: store.predicateForReminders(in: nil)) { [store] items in
                _ = store
                guard let items else { continuation.resume(throwing: MacApplicationPortError.invalidResponse); return }
                let reminders = items.filter { item in
                    let due = item.dueDateComponents?.date
                    if let start, (due ?? .distantPast) < start { return false }
                    if let end, (due ?? .distantFuture) >= end { return false }
                    if status == "completed" && !item.isCompleted { return false }
                    if (status == "open" || status == "overdue") && item.isCompleted { return false }
                    if status == "overdue" {
                        let cutoff = item.dueDateComponents?.hour == nil ? Calendar.current.startOfDay(for: now) : now
                        guard let due, due < cutoff else { return false }
                    }
                    return matches([item.title, item.notes, item.calendar.title])
                }.sorted {
                    ($0.dueDateComponents?.date ?? .distantFuture, $0.calendarItemIdentifier) <
                    ($1.dueDateComponents?.date ?? .distantFuture, $1.calendarItemIdentifier)
                }
                continuation.resume(returning: page(reminders.lazy.map { reminder -> JSON in
                    var row: [String: JSON] = [
                        "title": .string(String((reminder.title ?? "").prefix(200))),
                        "list": .string(String(reminder.calendar.title.prefix(100))),
                        "completed": .string(String(reminder.isCompleted)),
                        "notes": .string(String((reminder.notes ?? "").prefix(500)))
                    ]
                    if let due = reminder.dueDateComponents?.date { row["due_iso"] = .string(due.ISO8601Format()) }
                    return .object(row)
                }))
            }
        }
    }

    private func contacts() throws -> JSON {
        let keys: [CNKeyDescriptor] = [CNContactFormatter.descriptorForRequiredKeys(for: .fullName),
            CNContactOrganizationNameKey as CNKeyDescriptor, CNContactPhoneNumbersKey as CNKeyDescriptor,
            CNContactEmailAddressesKey as CNKeyDescriptor, CNContactBirthdayKey as CNKeyDescriptor]
        let request = CNContactFetchRequest(keysToFetch: keys)
        request.sortOrder = .userDefault
        let digits = search.filter(\.isNumber)
        var rows = [JSON](), skip = offset
        try CNContactStore().enumerateContacts(with: request) { contact, stop in
            if Task.isCancelled { stop.pointee = true; return }
            if let month, contact.birthday?.month != month { return }
            let name = CNContactFormatter.string(from: contact, style: .fullName) ?? ""
            let phones = contact.phoneNumbers.map { $0.value.stringValue }
            let emails = contact.emailAddresses.map { $0.value as String }
            guard matches([name, contact.organizationName] + phones + emails) ||
                    (!digits.isEmpty && !search.contains(where: \.isLetter) &&
                     phones.contains { $0.filter(\.isNumber).contains(digits) }) else { return }
            if skip > 0 { skip -= 1; return }
            var row: [String: JSON] = [
                "name": .string(String(name.prefix(120))), "organization": .string(String(contact.organizationName.prefix(120))),
                "phones": .string(String(phones.joined(separator: ", ").prefix(260))),
                "emails": .string(String(emails.joined(separator: ", ").prefix(360)))
            ]
            if let birth = contact.birthday, let month = birth.month, let day = birth.day {
                row["birthday"] = .string(String(format: "%02d-%02d", month, day))
            }
            rows.append(.object(row))
            if rows.count > limit { stop.pointee = true }
        }
        return page(rows, skipped: true)
    }
}

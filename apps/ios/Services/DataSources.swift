// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements DataSources logic in the iOS service layer.
// - Interfaces:
//   - DataSource
//   - ReadableDataSource
//   - ReadableDataSourceItem
//   - RawEvent
//   - EventSource
//   - ContactsDataSource
//   - CalendarsDataSource
//   - RemindersDataSource
// - APIs:
//   - none
//
//
//  DataSources.swift
//  Nola
//
//  Adapters for Contacts, Calendars, and Reminders with preprocessing.
//

import Foundation
import Contacts
import EventKit
import HealthKit

/// Generic readable-source interface for chat context and scheduled operations.
/// Event-based sources can still expose `RawEvent`, but arbitrary documents,
/// folders, search results, and APIs can provide plain readable items.
public protocol ReadableDataSource {
    var readableSourceID: UUID { get }
    var readableKind: DataSourceKind { get }
    var readableCapabilities: [DataSourceCapability] { get }
    func readContextItems(limit: Int) async throws -> [ReadableDataSourceItem]
}

public struct ReadableDataSourceItem: Identifiable, Hashable, Sendable, Codable {
    public let id: String
    public let title: String
    public let summary: String?
    public let content: String?
    public let sourceURL: String?
    public let metadata: [String: String]

    public init(
        id: String,
        title: String,
        summary: String? = nil,
        content: String? = nil,
        sourceURL: String? = nil,
        metadata: [String: String] = [:]
    ) {
        self.id = id
        self.title = title
        self.summary = summary
        self.content = content
        self.sourceURL = sourceURL
        self.metadata = metadata
    }
}

/// Raw event from any source before preprocessing.
public struct RawEvent: Identifiable, Hashable, Sendable, Codable {
    public let id: String
    public let source: EventSource
    public let title: String
    public let date: Date?       // For calendars: start; for reminders: due
    public let notes: String?
    public let metadata: [String: String]
    
    public nonisolated init(id: String, source: EventSource, title: String, date: Date?, notes: String?, metadata: [String: String] = [:]) {
        self.id = id
        self.source = source
        self.title = title
        self.date = date
        self.notes = notes
        self.metadata = metadata
    }
}

nonisolated public enum EventSource: String, Codable, Hashable, Sendable {
    case contact
    case calendar
    case reminder
    case url
    case health
}

// MARK: - ContactsDataSource

public final class ContactsDataSource: @unchecked Sendable {
    private nonisolated(unsafe) let store = CNContactStore()
    
    public init() {}
    
    /// Fetch contacts with upcoming birthdays in the given range.
    public func fetchEvents(in range: DateInterval) async throws -> [RawEvent] {
        guard DataSourcePermissionManager.shared.getPermissionStatus(for: .contacts).isAuthorized else {
            throw DataSourceError.permissionDenied(source: DataSourceType.contacts.displayName)
        }
        let logger = Logger()
        // Perform contact enumeration on background thread (blocking operation)
        // CNContactStore is safe to use off main thread
        let result = try await Task.detached { [store] in
            let keys: [CNKeyDescriptor] = [
                CNContactGivenNameKey as CNKeyDescriptor,
                CNContactFamilyNameKey as CNKeyDescriptor,
                CNContactBirthdayKey as CNKeyDescriptor
            ]
            
            var events: [RawEvent] = []
            var totalContacts = 0
            var contactsWithBirthday = 0
            let request = CNContactFetchRequest(keysToFetch: keys)
            
            try store.enumerateContacts(with: request) { contact, _ in
                totalContacts += 1
                guard let birthday = contact.birthday else { return }
                contactsWithBirthday += 1
                
                // Convert birthday to Date (approximate, using current year or next)
                var components = DateComponents()
                components.year = Calendar.current.component(.year, from: range.start)
                components.month = birthday.month
                components.day = birthday.day
                
                guard let birthdayDate = Calendar.current.date(from: components) else { return }
                
                // Check if birthday falls in range (this year or next)
                let nextYearDate = Calendar.current.date(byAdding: .year, value: 1, to: birthdayDate)
                let candidates = [birthdayDate, nextYearDate].compactMap { $0 }
                
                for candidate in candidates {
                    if range.contains(candidate) {
                        let name = [contact.givenName, contact.familyName].filter { !$0.isEmpty }.joined(separator: " ")
                        let event = RawEvent(
                            id: contact.identifier,
                            source: .contact,
                            title: L10n.format("data_source.contacts.birthday_title", name),
                            date: candidate,
                            notes: nil,
                            metadata: ["relation": "family"] // Simplified; could infer from name/tags
                        )
                        events.append(event)
                    }
                }
            }
            return (events, totalContacts, contactsWithBirthday)
        }.value

        logger.log(.debug, "ContactsDataSource", NSLocalizedString("autogen.DataSources.33b55947", comment: "AUTOGEN"), metadata: [
            "totalContacts": "\(result.1)",
            "withBirthday": "\(result.2)",
            "inRange": "\(result.0.count)"
        ])

        return result.0
    }
}

// MARK: - CalendarsDataSource

public final class CalendarsDataSource: @unchecked Sendable {
    public init() {}
    
    @MainActor
    public func fetchEvents(in range: DateInterval) async throws -> [RawEvent] {
        guard DataSourcePermissionManager.shared.getPermissionStatus(for: .calendars).isAuthorized else {
            throw DataSourceError.permissionDenied(source: DataSourceType.calendars.displayName)
        }
        let store = EKEventStore()
        let predicate = store.predicateForEvents(withStart: range.start, end: range.end, calendars: nil)
        let ekEvents = store.events(matching: predicate)
        
        Logger().log(.debug, "CalendarsDataSource", "Event query results", metadata: ["count": "\(ekEvents.count)"])
        
        return ekEvents.map { ek in
            RawEvent(
                id: ek.eventIdentifier,
                source: .calendar,
                title: ek.title ?? L10n.string("data_source.calendar.untitled_event"),
                date: ek.startDate,
                notes: ek.notes,
                metadata: [
                    "duration": "\(ek.endDate.timeIntervalSince(ek.startDate))",
                    "calendar": ek.calendar.title
                ]
            )
        }
    }
}

// MARK: - RemindersDataSource

public final class RemindersDataSource: @unchecked Sendable {
    public init() {}
    
    @MainActor
    public func fetchEvents(in range: DateInterval) async throws -> [RawEvent] {
        guard DataSourcePermissionManager.shared.getPermissionStatus(for: .reminders).isAuthorized else {
            throw DataSourceError.permissionDenied(source: DataSourceType.reminders.displayName)
        }
        let store = EKEventStore()
        let predicate = store.predicateForReminders(in: nil) // All calendars
        
        // fetchReminders callback executes on main thread
        return try await withCheckedThrowingContinuation { (continuation: CheckedContinuation<[RawEvent], Error>) in
            store.fetchReminders(matching: predicate) { items in
                let reminders = items ?? []
                
                Logger().log(.debug, "RemindersDataSource", "Fetched reminders", metadata: ["total": "\(reminders.count)"])
                
                let filtered = reminders.filter { reminder in
                    guard let due = reminder.dueDateComponents?.date else { return false }
                    return range.contains(due)
                }
                
                Logger().log(.debug, "RemindersDataSource", "Filtered reminders in range", metadata: ["count": "\(filtered.count)"])
                
                let events = filtered.map { rem in
                    RawEvent(
                        id: rem.calendarItemIdentifier,
                        source: .reminder,
                        title: rem.title ?? L10n.string("data_source.reminder.untitled_reminder"),
                        date: rem.dueDateComponents?.date,
                        notes: rem.notes,
                        metadata: [
                            "priority": "\(rem.priority)",
                            "completed": "\(rem.isCompleted)"
                        ]
                    )
                }
                
                continuation.resume(returning: events)
            }
        }
    }
}

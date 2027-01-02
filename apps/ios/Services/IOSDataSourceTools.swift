// SPDX-License-Identifier: AGPL-3.0-only
// Per-turn, read-only iPhone data sources. Never cache a conversation's grants.

import Foundation
import Contacts
import EventKit

@MainActor
struct IOSDataSourceTools {
    nonisolated enum Tool: String, CaseIterable {
        case contacts = "device_search_contacts"
        case calendar = "device_search_calendar_events"
        case reminders = "device_search_reminders"
        case custom = "data_source_query"
        case health = "device_read_health"

        var source: DataSourceType {
            switch self {
            case .contacts: return .contacts
            case .calendar: return .calendars
            case .reminders: return .reminders
            case .custom: return .url
            case .health: return .health
            }
        }
    }

    let fetcher: URLFetcherService?
    /// The name Core knows the model of this turn by.
    let model: String?

    var health: IOSHealthTool? = nil
    var hostID: String? = nil
    var offeredIDs: Set<String>? = nil

    // Only device availability belongs here. Core owns the conversation, Bot,
    // model privacy, source selection, schemas and argument normalization.
    private var available: [String] {
        var ids = DataSourceType.systemSources.compactMap { type -> String? in
            if type == .health {
                guard health?.isAvailable == true,
                      DataSourcePermissionManager.shared.checkHealthPermission() != .unavailable else { return nil }
                return type.conversationSourceKey
            }
            if #available(iOS 18.0, *), type == .contacts,
               CNContactStore.authorizationStatus(for: .contacts) == .limited { return type.conversationSourceKey }
            return DataSourcePermissionManager.shared.getPermissionStatus(for: type) == .authorized
                ? type.conversationSourceKey : nil
        }
        ids += fetcher?.readableDeviceSourceIDs ?? []
        // A newly selected source belongs to the next submission. Even a
        // Core-generated listing must stay within the original offer.
        if let offeredIDs { return ids.filter(offeredIDs.contains) }
        return ids
    }

    private nonisolated struct Projection: Decodable {
        let tools: [AgentCoreJSONValue]
        let arguments: AgentCoreJSONValue?
        let output: AgentCoreJSONValue?
    }

    private func project(owner: String, runtime: IOSApplicationRuntime, call: AgentCoreJSONValue? = nil,
                         capabilities: [String] = [], sources: Bool = true) throws -> Projection {
        let input = AppleDynamicRPCCommand([
            "conversation_id": owner, "platform": "ios", "available": sources ? available : [],
            "model": model, "host_id": hostID, "call": call, "capabilities": capabilities
        ])
        return try runtime.executeQuery(AppleDomainEnvelope.dataSource(AppleInputCommand(type: "device_tools", input: input)))
    }

    /// A scheduled refresh opens the connector before model admission. Use the
    /// same targeted Core check as the device reader on both sides of that I/O.
    func requireScheduledRead(sourceID: String, owner: String, runtime: IOSApplicationRuntime) throws {
        try Task.checkCancellation()
        let arguments = AgentCoreJSONValue.object(["source_id": .string(sourceID)])
        let call = AgentCoreJSONValue.object(["name": .string(Tool.custom.rawValue), "arguments": arguments])
        guard let projection = try? project(owner: owner, runtime: runtime, call: call),
              projection.arguments == arguments else {
            throw DataSourceError.permissionDenied(source: String(localized: "data_sources.title"))
        }
    }

    func schemas(owner: String, runtime: IOSApplicationRuntime) throws -> [[String: Any]] {
        try project(owner: owner, runtime: runtime).tools.map { item in
            guard let object = try item.foundationValue() as? [String: Any],
                  let name = object["name"] as? String, Tool(rawValue: name) != nil,
                  object["platform"] as? String == "ios", object["capability"] as? String == "data_sources",
                  object["read_only"] as? Bool == true else { throw IOSApplicationRuntimeError.invalidResponse }
            return object
        }
    }

    /// All that this phone offers to a chat on the computer, with its data `sources` or without.
    func offers(owner: String, runtime: IOSApplicationRuntime, capabilities: Set<String>, sources: Bool) throws -> [[String: Any]] {
        try project(owner: owner, runtime: runtime, capabilities: capabilities.sorted(), sources: sources).tools.map { item in
            guard let object = try item.foundationValue() as? [String: Any], object["name"] is String, object["capability"] is String else {
                throw IOSApplicationRuntimeError.invalidResponse
            }
            return object
        }
    }

    static func local(_ data: Self?, health: IOSHealthTool?) -> Self {
        var adapter = data ?? Self(fetcher: nil, model: nil)
        if let health { adapter.health = health }
        return adapter
    }

    static var unavailable: [String: Any] {
        ["is_error": true, "error_code": "source_unavailable",
         "error": String(localized: "data_sources.inline.unavailable.title")]
    }

    func respond(_ tool: Tool, owner: String, runtime: IOSApplicationRuntime, arguments: Any) async -> [String: Any] {
        do {
            try Task.checkCancellation()
            let call = AgentCoreJSONValue.object([
                "name": .string(tool.rawValue), "arguments": try AgentCoreJSONValue(foundationValue: arguments)
            ])
            let before = try project(owner: owner, runtime: runtime, call: call)
            guard let normalized = before.arguments,
                  let args = try normalized.foundationValue() as? [String: Any] else { return Self.unavailable }
            let result: [String: Any]
            if let output = before.output {
                result = ["is_error": false, "output": try output.foundationValue(), "summary": String(localized: "data_sources.title")]
            } else if tool == .health, let health {
                result = await health.readMetrics(args)
            } else {
                result = try await read(tool, owner: owner, arguments: args)
            }
            try Task.checkCancellation()
            let after = try project(owner: owner, runtime: runtime, call: call)
            guard after.arguments == normalized, after.output == before.output else { return Self.unavailable }
            return result
        } catch { return Self.unavailable }
    }

    private func read(_ tool: Tool, owner: String, arguments: [String: Any]) async throws -> [String: Any] {
        guard let query = DeviceSourceQuery(arguments) else { throw IOSApplicationRuntimeError.invalidResponse }
        let page: DeviceSourcePage
        if tool == .custom {
            guard let fetcher, let id = query.sourceID, !id.isEmpty else { return Self.unavailable }
            let source = try await fetcher.canonicalQuerySource(id: id, conversationID: owner,
                model: model, offset: query.offset, limit: query.limit) {
                    query.matches([$0.title, $0.notes])
                }
            let rows = source.events.prefix(query.limit).map { event in
                // Folder event titles can be relative paths. Never send those or
                // file metadata (bookmarks, original URLs) to another computer.
                let title = hostID != nil && source.source.isLocalReadableSource
                    ? (event.metadata["fileName"] ?? (event.title as NSString).lastPathComponent) : event.title
                var row = ["title": String(title.prefix(180)), "content": String((event.notes ?? "").prefix(800))]
                row["date"] = event.date?.ISO8601Format()
                return row
            }
            page = DeviceSourcePage(rows: rows, more: source.events.count > query.limit)
        } else {
            page = try await query.run(tool)
        }
        var output: [String: Any]
        if tool == .calendar {
            // Preserve the existing calendar result contract, including Boolean all_day.
            let events = page.rows.map { row -> [String: Any] in
                var item: [String: Any] = row
                item["all_day"] = row["all_day"] == "true"
                return item
            }
            output = ["events": events, "truncated": page.more]
        } else {
            output = ["items": page.rows]
        }
        if page.more { output["next_offset"] = query.offset + page.rows.count }
        return ["is_error": false, "output": output,
                "summary": tool == .custom ? String(localized: "data_sources.title") : tool.source.displayName]
    }
}

private nonisolated struct DeviceSourcePage: Sendable {
    var rows: [[String: String]] = []
    var more = false
}

private nonisolated struct DeviceSourceQuery: Sendable {
    let text: String
    let offset: Int
    let limit: Int
    let start: Date?
    let end: Date?
    let month: Int?
    let status: String
    let sourceID: String?

    init?(_ args: [String: Any]) {
        text = args["query"] as? String ?? ""
        offset = (args["offset"] as? NSNumber)?.intValue ?? 0
        limit = (args["limit"] as? NSNumber)?.intValue ?? 10
        month = (args["birthday_month"] as? NSNumber)?.intValue
        status = args["status"] as? String ?? "open"
        sourceID = args["source_id"] as? String
        func date(_ key: String) -> Date? {
            guard let string = args[key] as? String else { return nil }
            let parser = ISO8601DateFormatter()
            if let date = parser.date(from: string) { return date }
            parser.formatOptions.insert(.withFractionalSeconds)
            return parser.date(from: string)
        }
        start = date("start_iso")
        end = date("end_iso")
        guard (args["start_iso"] == nil || start != nil), (args["end_iso"] == nil || end != nil) else { return nil }
    }

    func matches(_ values: [String?]) -> Bool {
        text.isEmpty || values.contains { $0?.localizedCaseInsensitiveContains(text) == true }
    }

    func page(_ rows: some Sequence<[String: String]>) -> DeviceSourcePage {
        let result = Array(rows.dropFirst(offset).prefix(limit + 1))
        return DeviceSourcePage(rows: Array(result.prefix(limit)), more: result.count > limit)
    }

    @concurrent
    func run(_ tool: IOSDataSourceTools.Tool) async throws -> DeviceSourcePage {
        try Task.checkCancellation()
        if tool == .contacts { return try contacts() }
        let store = EKEventStore()
        let now = Date()
        if tool == .calendar {
            let from = start ?? now
            let until = end ?? from.addingTimeInterval(86400)
            // An omitted start is resolved against the clock at the EventKit boundary.
            guard until > from, start != nil || until.timeIntervalSince(from) <= 31 * 86400 else {
                throw URLError(.badURL)
            }
            let filter = store.predicateForEvents(withStart: from, end: until, calendars: nil)
            let events = store.events(matching: filter).filter {
                matches([$0.title, $0.notes, $0.location, $0.calendar.title])
            }.sorted { ($0.startDate, $0.calendarItemIdentifier) < ($1.startDate, $1.calendarItemIdentifier) }
            return page(events.lazy.map { event in
                ["id": event.calendarItemIdentifier, "title": String((event.title ?? "").prefix(200)),
                 "calendar": String(event.calendar.title.prefix(100)), "start_iso": event.startDate.ISO8601Format(),
                 "end_iso": event.endDate.ISO8601Format(), "location": String((event.location ?? "").prefix(150)),
                 "all_day": String(event.isAllDay), "notes": String((event.notes ?? "").prefix(400))]
            })
        }
        guard tool == .reminders else { throw URLError(.unsupportedURL) }
        let predicate = store.predicateForReminders(in: nil)
        return try await withCheckedThrowingContinuation { continuation in
            store.fetchReminders(matching: predicate) { [store] reminders in
                _ = store
                guard let reminders else { continuation.resume(throwing: URLError(.cannotLoadFromNetwork)); return }
                let filtered = reminders.filter { item in
                    let due = item.dueDateComponents?.date
                    if let start, (due ?? .distantPast) < start { return false }
                    if let end, (due ?? .distantFuture) >= end { return false }
                    if status == "completed" && !item.isCompleted { return false }
                    if status == "open" || status == "overdue" {
                        if item.isCompleted { return false }
                        if status == "overdue" {
                            let cutoff = item.dueDateComponents?.hour == nil ? Calendar.current.startOfDay(for: now) : now
                            guard let due, due < cutoff else { return false }
                        }
                    }
                    return matches([item.title, item.notes, item.calendar.title])
                }.sorted {
                    ($0.dueDateComponents?.date ?? .distantFuture, $0.calendarItemIdentifier) <
                    ($1.dueDateComponents?.date ?? .distantFuture, $1.calendarItemIdentifier)
                }
                continuation.resume(returning: page(filtered.lazy.map { item in
                    var row = ["title": String((item.title ?? "").prefix(200)), "list": String(item.calendar.title.prefix(100)),
                               "completed": String(item.isCompleted), "notes": String((item.notes ?? "").prefix(500))]
                    row["due_iso"] = item.dueDateComponents?.date?.ISO8601Format()
                    return row
                }))
            }
        }
    }

    private func contacts() throws -> DeviceSourcePage {
        let keys: [CNKeyDescriptor] = [CNContactFormatter.descriptorForRequiredKeys(for: .fullName),
            CNContactOrganizationNameKey as CNKeyDescriptor, CNContactPhoneNumbersKey as CNKeyDescriptor,
            CNContactEmailAddressesKey as CNKeyDescriptor, CNContactBirthdayKey as CNKeyDescriptor]
        let request = CNContactFetchRequest(keysToFetch: keys)
        request.sortOrder = .userDefault
        var result = DeviceSourcePage()
        var skipped = 0
        let digits = text.filter(\.isNumber)
        try CNContactStore().enumerateContacts(with: request) { contact, stop in
            if Task.isCancelled { stop.pointee = true; return }
            if let month, contact.birthday?.month != month { return }
            let name = CNContactFormatter.string(from: contact, style: .fullName) ?? ""
            let phones = contact.phoneNumbers.map { $0.value.stringValue }
            let emails = contact.emailAddresses.map { $0.value as String }
            guard matches([name, contact.organizationName] + phones + emails)
                    || (!digits.isEmpty && digits.count == text.filter({ $0.isLetter || $0.isNumber }).count
                        && phones.contains { $0.filter(\.isNumber).contains(digits) }) else { return }
            if skipped < offset { skipped += 1; return }
            if result.rows.count >= limit { result.more = true; stop.pointee = true; return }
            var row = ["name": String(name.prefix(120)), "organization": String(contact.organizationName.prefix(120)),
                       "phones": String(phones.joined(separator: ", ").prefix(260)),
                       "emails": String(emails.joined(separator: ", ").prefix(360))]
            if let birth = contact.birthday, let month = birth.month, let day = birth.day {
                row["birthday"] = String(format: "%02d-%02d", month, day)
            }
            result.rows.append(row)
        }
        return result
    }
}

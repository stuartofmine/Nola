// SPDX-License-Identifier: AGPL-3.0-only
// Exact scheduled occurrence transport; process observation is not task completion.
import Foundation

nonisolated struct IOSUserTaskSpec: Codable, Equatable, Sendable {
    struct Recurrence: Codable, Equatable, Sendable {
        let frequency: String
        let interval: UInt32
        let daysOfWeek: [UInt32]?
        let daysOfMonth: [UInt32]?
        let monthsOfYear: [UInt32]?
        let cron: String?
        let endsAtMs: Int64?
        enum CodingKeys: String, CodingKey {
            case frequency, interval, cron, daysOfWeek = "days_of_week", daysOfMonth = "days_of_month"
            case monthsOfYear = "months_of_year", endsAtMs = "ends_at_ms"
        }
    }
    let taskType: String
    let description: String?
    let targetAtMs: Int64?
    let recurrence: Recurrence?
    let relatedPerson: String?
    let amountDecimal: String?
    let currency: String?
    let dueAtMs: Int64?
    let completed: Bool
    let notificationIDs: [String]
    enum CodingKeys: String, CodingKey {
        case taskType = "task_type", description, targetAtMs = "target_at_ms", recurrence
        case relatedPerson = "related_person", amountDecimal = "amount_decimal", currency
        case dueAtMs = "due_at_ms", completed, notificationIDs = "notification_ids"
    }

    init(task: UserTask) throws {
        func time(_ value: Date?) -> Int64? { value.map { Int64($0.timeIntervalSince1970 * 1_000) } }
        func values(_ list: [Int]?) throws -> [UInt32]? {
            try list.map { try $0.map { value in
                guard let value = UInt32(exactly: value) else { throw CocoaError(.coderInvalidValue) }; return value
            } }
        }
        taskType = task.type.rawValue
        description = task.description
        targetAtMs = time(task.targetDate)
        if task.isRecurring {
            guard let rule = task.recurrenceRule, let interval = UInt32(exactly: rule.interval), interval > 0 else { throw CocoaError(.coderInvalidValue) }
            recurrence = try .init(frequency: rule.frequency.rawValue, interval: interval, daysOfWeek: values(rule.daysOfWeek), daysOfMonth: values(rule.daysOfMonth), monthsOfYear: values(rule.monthsOfYear), cron: rule.cron, endsAtMs: time(rule.endDate))
        } else { recurrence = nil }
        relatedPerson = task.relatedPerson
        amountDecimal = task.amount.map { NSDecimalNumber(decimal: $0).stringValue }
        currency = task.currency
        dueAtMs = time(task.dueDate)
        completed = task.isCompleted
        notificationIDs = task.notificationIds
    }

    func task(definition: IOSCanonicalAutomationDefinition) throws -> UserTask {
        func date(_ value: Int64?) -> Date? { value.map { Date(timeIntervalSince1970: Double($0) / 1_000) } }
        guard let id = UUID(uuidString: definition.id), let type = TaskType(rawValue: taskType) else { throw CocoaError(.coderInvalidValue) }
        let rule: RecurrenceRule?
        if let recurrence {
            guard let frequency = RecurrenceFrequency(rawValue: recurrence.frequency), recurrence.interval > 0 else { throw CocoaError(.coderInvalidValue) }
            rule = .init(frequency: frequency, interval: Int(recurrence.interval), daysOfWeek: recurrence.daysOfWeek?.map(Int.init), daysOfMonth: recurrence.daysOfMonth?.map(Int.init), monthsOfYear: recurrence.monthsOfYear?.map(Int.init), cron: recurrence.cron, endDate: date(recurrence.endsAtMs))
        } else { rule = nil }
        let amount = amountDecimal.flatMap { Decimal(string: $0, locale: Locale(identifier: "en_US_POSIX")) }
        guard amountDecimal == nil || amount != nil else { throw CocoaError(.coderInvalidValue) }
        return UserTask(id: id, type: type, title: definition.name, description: description, targetDate: date(targetAtMs), isRecurring: rule != nil, recurrenceRule: rule, relatedPerson: relatedPerson, amount: amount, currency: currency, dueDate: date(dueAtMs), isCompleted: completed, createdAt: date(definition.createdAtMs)!, updatedAt: date(definition.updatedAtMs)!, notificationIds: notificationIDs)
    }
}

typealias IOSAutomationExecutionSpec = AppleAutomationExecutionSpec
typealias IOSAutomationExecutionScope = AppleAutomationExecutionScope


nonisolated enum IOSAutomationDefinitionSpec: Codable, Equatable, Sendable {
    case agent(IOSAutomationExecutionSpec)
    case dataSource(IOSAutomationExecutionSpec)
    case webhook(IOSAutomationExecutionSpec)
    case userTask(IOSUserTaskSpec)
    enum CodingKeys: String, CodingKey { case kind, spec, task }
    init(from decoder: Decoder) throws {
        let fields = try decoder.container(keyedBy: CodingKeys.self)
        switch try fields.decode(String.self, forKey: .kind) {
        case "agent": self = .agent(try fields.decode(IOSAutomationExecutionSpec.self, forKey: .spec))
        case "data_source": self = .dataSource(try fields.decode(IOSAutomationExecutionSpec.self, forKey: .spec))
        case "webhook": self = .webhook(try fields.decode(IOSAutomationExecutionSpec.self, forKey: .spec))
        case "user_task": self = .userTask(try fields.decode(IOSUserTaskSpec.self, forKey: .task))
        default: throw DecodingError.dataCorruptedError(forKey: .kind, in: fields, debugDescription: "Unknown automation definition kind")
        }
    }
    func encode(to encoder: Encoder) throws {
        var fields = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .agent(let spec):
            try fields.encode("agent", forKey: .kind)
            try fields.encode(spec, forKey: .spec)
        case .dataSource(let spec):
            try fields.encode("data_source", forKey: .kind)
            try fields.encode(spec, forKey: .spec)
        case .webhook(let spec):
            try fields.encode("webhook", forKey: .kind)
            try fields.encode(spec, forKey: .spec)
        case .userTask(let task):
            try fields.encode("user_task", forKey: .kind)
            try fields.encode(task, forKey: .task)
        }
    }
}

typealias IOSAutomationExecutionLease = AppleAutomationExecutionLease
typealias IOSAutomationExecutionIdentity = AppleAutomationExecutionIdentity
typealias IOSAutomationExecutionBinding = AppleAutomationExecutionBinding
typealias IOSAutomationExecutionObservation = AppleAutomationExecutionObservation
typealias IOSAutomationWorkerObservation = AppleAutomationWorkerObservation
typealias IOSCanonicalAutomationRun = AppleCanonicalAutomationRun
typealias IOSAutomationExecutionReceipt = AppleAutomationExecutionReceipt<AppleCoreJSONValue>

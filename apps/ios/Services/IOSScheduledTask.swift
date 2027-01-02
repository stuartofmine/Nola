// SPDX-License-Identifier: AGPL-3.0-only
// The scheduled tasks of this iPhone. Core keeps them, knows when one is due and what came of it.
import Foundation

nonisolated struct IOSScheduledTask: Decodable, Identifiable, Hashable, Sendable {
    private struct Record: Decodable {
        struct Execution: Decodable { let kind: String; let spec: AppleAutomationExecutionSpec? }
        let id: String
        let revision: Int64?
        let execution_spec: Execution?
        let view: View
    }
    private struct View: Decodable {
        let name, format, userPrompt, frequency: String
        let enabled: Bool
        let time, cron, scheduleText: String?
        let weekday: Int?
        let run_at_ms, next_scheduled_at_ms, overdue_at_ms: Int64?
        let latestResult: AppleAutomationLastRun?
    }

    let id: String
    let revision: Int64
    let name, prompt: String
    let enabled: Bool
    let schedule: IOSTaskSchedule
    /// When it runs, in the words of Core.
    let scheduleText: String
    let sourceID, model: String?
    /// The time at which it should have run while the phone slept.
    let dueAtMs: Int64?
    let next: Date?
    let lastRun: AppleAutomationLastRun?

    /// It was for one time, and that time has passed.
    var isOver: Bool { schedule.frequency == "once" && schedule.runAt.map { $0 <= .now } ?? true }

    init(from decoder: Decoder) throws {
        let record = try Record(from: decoder), view = record.view, spec = record.execution_spec?.spec
        // A library that came from a computer can hold scripts and tasks of other devices. A task from a chat names no device.
        let here = AppleAutomationExecutionScope.deviceLocal(hostID: AgentCoreRuntimeConfig.localHostID)
        guard view.format == "agent", record.execution_spec == nil || (record.execution_spec?.kind == "agent" && spec?.executionScope == here) else {
            throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "Not a task of this iPhone"))
        }
        func date(_ ms: Int64?) -> Date? { ms.map { Date(timeIntervalSince1970: Double($0) / 1_000) } }
        id = record.id
        revision = record.revision ?? 1
        name = view.name
        prompt = view.userPrompt
        enabled = view.enabled
        schedule = IOSTaskSchedule(frequency: view.frequency, time: view.time, weekday: view.weekday, cron: view.cron, runAt: date(view.run_at_ms))
        scheduleText = view.scheduleText ?? view.frequency
        sourceID = spec?.contextRefs.first { $0.kind == "web_source" }?.id
        model = spec.flatMap { $0.modelSelection == Self.defaultModel ? nil : $0.modelSelection }
        dueAtMs = view.overdue_at_ms
        next = date(view.next_scheduled_at_ms)
        lastRun = view.latestResult
    }

    private static let defaultModel = "use_current_default_at_admission"

    /// What the agent is told. A task about a source may leave the words to Nola.
    var spec: AppleAutomationExecutionSpec { Self.spec(prompt: prompt, sourceID: sourceID, model: model) }

    static func spec(prompt: String, sourceID: String?, model: String?) -> AppleAutomationExecutionSpec {
        let words = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let summary = "Briefly summarize the supplied data in \(Locale.preferredLanguages.first ?? "en"). Report only facts supported by the source."
        return .init(
            prompt: words.isEmpty && sourceID != nil ? summary : words,
            executionScope: .deviceLocal(hostID: AgentCoreRuntimeConfig.localHostID), permissionProfile: "cautious",
            modelSelection: model ?? defaultModel, contextRefs: sourceID.map { [.init(kind: "web_source", id: $0)] } ?? [], skillRefs: [])
    }
}

/// When a task runs. Foundation and Core both count weekdays from Sunday = 1.
nonisolated struct IOSTaskSchedule: Hashable, Sendable {
    static let frequencies = ["daily", "weekdays", "weekly", "monthly", "hourly", "every_30m", "every_15m", "every_5m", "once", "custom_cron", "manual"]

    var frequency = "daily"
    var time: String?
    var weekday: Int?
    var cron: String?
    var runAt: Date?

    /// At which time of the day, or in which minute of the hour.
    var hasTime: Bool { ["daily", "weekdays", "weekly", "monthly", "hourly"].contains(frequency) }

    static func title(_ frequency: String) -> String {
        switch frequency {
        case "once": NSLocalizedString("scheduled.actions.frequency.once", comment: "How often a task runs")
        case "daily": NSLocalizedString("common.frequency.daily", comment: "How often a task runs")
        case "weekly": NSLocalizedString("common.frequency.weekly", comment: "How often a task runs")
        default: NSLocalizedString("frequency.\(frequency)", tableName: "AutomationCenter", comment: "How often a task runs")
        }
    }

    fileprivate var fields: [String: (any Encodable)?] {
        let once = frequency == "once"
        let at = (once ? runAt : nil).map { AppleCoreJSONValue.signedInteger(Int64($0.timeIntervalSince1970 * 1_000)) } ?? .null
        return [
            "frequency": frequency, "timezone": "local", "one_shot": once, "oneShot": once, "run_at_ms": at, "runAtMs": at,
            "time": hasTime ? time : nil, "weekday": frequency == "weekly" ? weekday : nil, "cron": frequency == "custom_cron" ? cron : nil,
        ]
    }
}

private nonisolated struct IOSTaskExecution: Encodable { let kind = "agent"; let spec: AppleAutomationExecutionSpec }

private nonisolated struct IOSListedTask: Decodable {
    let task: IOSScheduledTask?
    init(from decoder: Decoder) throws { task = try? IOSScheduledTask(from: decoder) }
}

nonisolated extension IOSApplicationRuntime {
    func scheduledTasks() throws -> [IOSScheduledTask] {
        let rows: [IOSListedTask] = try executeListCommand(definition(AutomationDefinitionListCommand()), wrapperKeys: ["items"])
        return rows.compactMap(\.task)
    }

    /// Writes a new task, or what was changed of one. It fails when somebody else changed it meanwhile.
    func saveScheduledTask(_ task: IOSScheduledTask?, name: String, prompt: String, schedule: IOSTaskSchedule, sourceID: String?, model: String?) throws {
        let words = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        var fields: [String: (any Encodable)?] = [
            "name": name, "format": "agent", "userPrompt": words, "schedule_format": "ios.scheduled_url_report",
            "execution_spec": IOSTaskExecution(spec: IOSScheduledTask.spec(prompt: words, sourceID: sourceID, model: model)),
        ]
        if task?.schedule != schedule {
            fields.merge(schedule.fields) { $1 }
            // A task for one time was switched off when it was done.
            if task == nil || schedule.frequency == "once" { fields["enabled"] = true }
        }
        let record = AppleDynamicRPCCommand(fields)
        let _: AppleCoreJSONValue = if let task {
            try executeCommand(definition(AppleDynamicRPCCommand(type: "update_if_revision", ["id": task.id, "expected_revision": task.revision, "record": record, "locale": ComposerCommand.locale])))
        } else {
            try executeCommand(definition(AppleDynamicRPCCommand(type: "create", ["id": UUID().uuidString.lowercased(), "record": record, "locale": ComposerCommand.locale])))
        }
    }

    func setScheduledTask(_ id: String, enabled: Bool) throws {
        let _: AppleCoreJSONValue = try executeCommand(definition(AppleDynamicRPCCommand(type: enabled ? "resume" : "pause", ["id": id, "locale": ComposerCommand.locale])))
    }

    func deleteScheduledTask(_ id: String) throws {
        _ = try executeBoolCommand(definition(AppleIDCommand(type: "delete", id: id)))
    }

    private func definition<Command: Encodable>(_ command: Command) -> AutomationCommandEnvelope<AutomationObjectCommand<Command>> {
        AutomationCommandEnvelope(command: AutomationObjectCommand(type: "definition", command: command))
    }
}

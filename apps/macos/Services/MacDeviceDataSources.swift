// SPDX-License-Identifier: AGPL-3.0-only
import AppKit
import Foundation

nonisolated enum MacDeviceSourceTool: String {
    case contacts = "device_search_contacts"
    case calendar = "device_search_calendar_events"
    case reminders = "device_search_reminders"
    case health = "device_read_health"
    case web = "data_source_query"
}

nonisolated struct MacDeviceSourceProjection: Decodable, Sendable {
    let tools: [MacCanonicalJSONValue]
    let arguments: MacCanonicalJSONValue?
    let output: MacCanonicalJSONValue?
}

/// One offer per submitted turn. Its source versions are an upper bound.
/// Only Core can decide whether the conversation may read them now.
@MainActor
final class MacDeviceDataSources {
    typealias JSON = MacCanonicalJSONValue
    struct AutomationScope {
        let sourceIDs: Set<String>
        let maximumAgeMinutes: UInt64
    }
    private let automation: AutomationScope?
    private let conversationID: String
    private let model: String?
    private let application: MacApplicationPort
    private let platform: MacPlatformDataService
    private let web: MacWebSourceStore?
    private let target: MacRemoteSubmissionTarget?
    private let grant: UUID?
    private let isCurrent: @MainActor () -> Bool
    private var versions = [String: Int64]()
    private var offered = [String: Set<String>]()
    private var handled = Set<String>()
    private var nonces = Set<String>()

    init(conversationID: String, model: String?, application: MacApplicationPort,
         platform: MacPlatformDataService, web: MacWebSourceStore?, target: MacRemoteSubmissionTarget?,
         automation: AutomationScope? = nil, isCurrent: @escaping @MainActor () -> Bool) {
        self.automation = automation
        self.conversationID = conversationID
        self.model = model
        self.application = application
        self.platform = platform
        self.web = web
        self.target = target
        self.isCurrent = isCurrent
        grant = target.flatMap { MacRemoteHostConfigurationStore.shared.deviceSourceHost($0)?.deviceSourceGrant }
    }

    private var pairedHost: MacSavedRemoteHost? {
        guard let target, let grant, NSApp.isActive,
              let host = MacRemoteHostConfigurationStore.shared.deviceSourceHost(target),
              host.deviceSourceGrant == grant else { return nil }
        return host
    }

    private func check(_ expiry: Int64? = nil) throws {
        try Task.checkCancellation()
        guard isCurrent(), target == nil || pairedHost != nil,
              expiry.map({ $0 > Int64(Date.now.timeIntervalSince1970 * 1000) }) ?? true else {
            throw MacApplicationPortError.invalidResponse
        }
    }

    private func available() -> [String] {
        let available = platform.availableDeviceSources + (web?.availableDeviceSources ?? [])
        guard let automation else { return available }
        return available.filter(automation.sourceIDs.contains)
    }

    func advertise() throws -> [JSON] {
        guard target == nil || (isCurrent() && pairedHost != nil) else { return [] }
        try check()
        let ids = Set(available())
        if let automation, ids != automation.sourceIDs { throw MacApplicationPortError.invalidResponse }
        guard !ids.isEmpty else { return [] }
        let records = try application.listDataSources().filter {
            ids.contains($0.id) && (!$0.id.hasPrefix("web:") || web?.deviceSource($0) != nil)
        }
        versions = Dictionary(uniqueKeysWithValues: records.map { ($0.id, $0.revision) })
        guard !versions.isEmpty else { return [] }
        let result = try application.deviceSourceTools(conversationID: conversationID,
            available: versions.keys.sorted(), model: model, hostID: target?.configuration.expectedHostID)
        for tool in result.tools {
            guard let fields = tool.journalObject, let name = fields["name"]?.journalString,
                  MacDeviceSourceTool(rawValue: name) != nil, offered[name] == nil,
                  fields["platform"] == .string("macos"), fields["capability"] == .string("data_sources"),
                  fields["read_only"] == .bool(true), let sources = fields["source_ids"]?.journalArray,
                  !sources.isEmpty, sources.allSatisfy({ versions[$0.journalString ?? ""] != nil }) else {
                throw MacApplicationPortError.invalidResponse
            }
            offered[name] = Set(sources.compactMap(\.journalString))
        }
        if let automation, Set(offered.values.joined()) != automation.sourceIDs {
            throw MacApplicationPortError.invalidResponse
        }
        return result.tools
    }

    func bridge() throws -> JSON? {
        guard let target, let hostID = target.configuration.expectedHostID else { return nil }
        let tools = try advertise()
        guard !tools.isEmpty else { return nil }
        return .object([
            "protocol_version": .number(1), "host_id": .string(hostID), "client_id": .string(target.clientID),
            "session_id": .string(conversationID), "allow_result_egress": .bool(true),
            "tools": .array(try tools.map {
                guard var fields = $0.journalObject else { throw MacApplicationPortError.invalidResponse }
                fields["allow_result_egress"] = .bool(true)
                return .object(fields)
            })
        ])
    }

    private func project(_ name: String, _ call: JSON) throws -> MacDeviceSourceProjection {
        guard let ids = offered[name] else { throw MacApplicationPortError.invalidResponse }
        let selected = call.journalObject?["arguments"]?.journalObject?["source_id"]?.journalString
        let current = Set(available()).intersection(ids).filter { selected?.isEmpty != false || $0 == selected }
        let valid = try current.filter { id in
            guard let record = try application.dataSource(id: id) else { return false }
            return record.revision == versions[id]
        }
        return try application.deviceSourceTools(conversationID: conversationID, available: valid.sorted(),
            model: model, hostID: target?.configuration.expectedHostID, call: call)
    }

    func read(name: String, arguments: JSON, expiry: Int64? = nil) async throws -> JSON {
        try check(expiry)
        guard let tool = MacDeviceSourceTool(rawValue: name), (target == nil) == (expiry == nil) else {
            throw MacApplicationPortError.invalidResponse
        }
        let call = JSON.object(["name": .string(name), "arguments": arguments])
        let before = try project(name, call)
        guard let normalized = before.arguments, let args = normalized.journalObject else {
            throw MacApplicationPortError.invalidResponse
        }
        if let expiry {
            try await confirm(tool, args: args, expiry: expiry)
            try check(expiry)
            let approved = try project(name, call)
            guard approved.arguments == normalized, approved.output == before.output else {
                throw MacApplicationPortError.invalidResponse
            }
        }
        let result: JSON
        if let listing = before.output {
            result = listing
        } else if tool == .health {
            guard let summary = HealthSummarySync.latest() else { throw MacApplicationPortError.invalidResponse }
            if let automation,
               !(0...TimeInterval(automation.maximumAgeMinutes) * 60).contains(Date.now.timeIntervalSince(summary.generatedAt)) {
                throw MacApplicationPortError.invalidResponse
            }
            result = .object([
                "source": .string(summary.sourceDevice), "generated_at": .string(summary.generatedAt.ISO8601Format()),
                "activity_date": .string(summary.activityDate.ISO8601Format()), "steps": .number(summary.steps),
                "distance_km": .number(summary.distanceKilometers),
                "active_energy_kcal": .number(summary.activeEnergyKilocalories),
                "exercise_minutes": .number(summary.exerciseMinutes)
            ])
        } else if tool == .web {
            guard let id = args["source_id"]?.journalString, let web,
                  let record = try application.dataSource(id: id), record.revision == versions[id],
                  let source = web.deviceSource(record) else {
                throw MacApplicationPortError.invalidResponse
            }
            let maxAge = min(record.freshnessPolicy.maximumAgeMinutes, automation?.maximumAgeMinutes ?? .max)
            let text = try await web.deviceText(source, maximumAgeMinutes: maxAge)
            result = try MacSourceQuery(args).webPage(text)
        } else {
            result = try await MacSourceQuery(args).read(tool)
        }
        try check(expiry)
        let after = try project(name, call)
        guard after.arguments == normalized, after.output == before.output else {
            throw MacApplicationPortError.invalidResponse
        }
        return result
    }
}

extension MacDeviceDataSources {
    func respond(_ frame: JSON, runID: String) async throws -> JSON? {
        guard let target, let hostID = target.configuration.expectedHostID, let data = frame.journalObject,
              data["type"] == .string("device_tool_request"), data["protocol_version"]?.journalInt64 == 1, data["capability"] == .string("data_sources"),
              data["host_id"] == .string(hostID), data["client_id"] == .string(target.clientID),
              data["session_id"] == .string(conversationID), data["conversation_id"] == .string(conversationID),
              data["run_id"] == .string(runID), data["read_only"] == .bool(true),
              let id = data["request_id"]?.journalString, !id.isEmpty, data["id"].map({ $0 == .string(id) }) ?? true,
              let nonce = data["nonce"]?.journalString, !nonce.isEmpty,
              let name = data["tool_name"]?.journalString, offered[name] != nil,
              let args = data["arguments"], args.journalObject != nil,
              let expiry = data["expires_at"]?.journalInt64 else {
            throw MacRemoteHostError.invalidResponse
        }
        // Reserve synchronously on the main actor before approval or any I/O.
        guard handled.insert(id).inserted else { return nil }
        guard nonces.insert(nonce).inserted else { throw MacRemoteHostError.invalidResponse }
        let now = Int64(Date.now.timeIntervalSince1970 * 1000)
        guard expiry > now, expiry <= now + 150_000 else { throw MacRemoteHostError.invalidResponse }
        var reply: [String: JSON] = [
            "host_id": .string(hostID), "client_id": .string(target.clientID), "request_id": .string(id),
            "tool_name": .string(name), "session_id": .string(conversationID),
            "conversation_id": .string(conversationID), "nonce": .string(nonce)
        ]
        do {
            let output = try await read(name: name, arguments: args, expiry: expiry)
            try check(expiry)
            reply["ok"] = .bool(true)
            reply["result"] = output
        } catch {
            try Task.checkCancellation()
            reply["ok"] = .bool(false)
            reply["result"] = .object([:])
            reply["error"] = .string("source_unavailable")
        }
        return .object(reply)
    }

    private func confirm(_ tool: MacDeviceSourceTool, args: [String: JSON], expiry: Int64) async throws {
        guard let host = pairedHost, let window = NSApp.keyWindow, window.isVisible,
              window.attachedSheet == nil, window.sheetParent == nil else { throw MacRemoteHostError.notConfigured }
        let title: String
        switch tool {
        case .contacts: title = String(localized: "Contacts")
        case .calendar: title = String(localized: "Calendar")
        case .reminders: title = String(localized: "Reminders")
        case .health: title = String(localized: "Health")
        case .web:
            title = web?.sources.first { $0.dataSourceID == args["source_id"]?.journalString }?.name
                ?? String(localized: "Data Sources", table: "Chat")
        }
        let alert = NSAlert()
        alert.messageText = String(localized: "mac.sources.approve", table: "Chat")
        let values = JSON.object(args.filter { $0.key != "source_id" }).displayString
        alert.informativeText = [host.displayName, title, values == "{}" ? nil : values].compactMap { $0 }.joined(separator: "\n")
        alert.addButton(withTitle: String(localized: "Deny"))
        alert.addButton(withTitle: String(localized: "Allow Once"))
        let monitor = Task { @MainActor in
            while !Task.isCancelled {
                do { try await Task.sleep(for: .milliseconds(300)) } catch { return }
                guard NSApp.isActive, isCurrent(), Date.now.timeIntervalSince1970 * 1000 < Double(expiry) else {
                    if window.attachedSheet == alert.window { window.endSheet(alert.window, returnCode: .cancel) }
                    return
                }
            }
        }
        defer { monitor.cancel() }
        let response = await withTaskCancellationHandler {
            await alert.beginSheetModal(for: window)
        } onCancel: {
            Task { @MainActor in
                if window.attachedSheet == alert.window { window.endSheet(alert.window, returnCode: .cancel) }
            }
        }
        guard response == .alertSecondButtonReturn else { throw MacApplicationPortError.invalidResponse }
    }
}

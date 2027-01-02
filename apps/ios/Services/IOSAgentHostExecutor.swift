// SPDX-License-Identifier: AGPL-3.0-only
// What only the phone can do: its clipboard, its place, its calendar and a file the person picks.
// Core names and describes the tools, and asks before each one.
import Foundation
import CoreLocation
import EventKit
import UIKit

nonisolated public struct IOSAgentHostCallResult: Sendable {
    public let callId: String
    public let output: AgentCoreJSONValue
    public let isError: Bool
}

nonisolated private struct IOSAgentHostCall: Sendable {
    let callId: String
    let toolName: String
    let arguments: AgentCoreJSONValue
    let grant: AgentCoreJSONValue?
}

public actor IOSAgentHostExecutor {
    /// What this phone can do for a chat. Core makes the tools out of it.
    nonisolated static let capabilities: [AgentCoreCapability] = [.clipboard, .location, .calendar]
    private static let maxFileBytes = 1_000_000

    private let eventStore = EKEventStore()
    private var activeAgentSessions: Set<String> = []
    private var agentSessionWaiters: [String: [CheckedContinuation<Void, Never>]] = [:]

    public init() {}

    public func acquireAgentSession(sessionId: String) async {
        if activeAgentSessions.insert(sessionId).inserted { return }
        await withCheckedContinuation { agentSessionWaiters[sessionId, default: []].append($0) }
    }

    public func releaseAgentSession(sessionId: String) {
        guard var waiters = agentSessionWaiters[sessionId], !waiters.isEmpty else {
            activeAgentSessions.remove(sessionId)
            agentSessionWaiters.removeValue(forKey: sessionId)
            return
        }
        let next = waiters.removeFirst()
        if waiters.isEmpty { agentSessionWaiters.removeValue(forKey: sessionId) } else { agentSessionWaiters[sessionId] = waiters }
        next.resume()
    }

    public func execute(
        callId: String, toolName: String, capability: AgentCoreCapability, arguments: AgentCoreJSONValue, grant: AgentCoreJSONValue? = nil
    ) async -> IOSAgentHostCallResult {
        let request = IOSAgentHostCall(callId: callId, toolName: toolName, arguments: arguments, grant: grant)
        do {
            let output = switch capability {
            case .filesRead: try readScopedFile(request)
            case .filesWrite: try writeScopedFile(request)
            case .clipboard: try await accessClipboard(request)
            case .location: try await currentLocation()
            case .calendar: try accessCalendar(request)
            default: throw HostExecutorError.unsupported(toolName)
            }
            return IOSAgentHostCallResult(callId: callId, output: output, isError: false)
        } catch {
            return IOSAgentHostCallResult(
                callId: callId,
                output: .object(["error": .string(error.localizedDescription), "capability": .string(capability.rawValue), "tool_name": .string(toolName)]),
                isError: true
            )
        }
    }

    private func readScopedFile(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        try withScopedURL(request) { url in
            if let size = try url.resourceValues(forKeys: [.fileSizeKey]).fileSize, size > Self.maxFileBytes { throw HostExecutorError.outputTooLarge }
            let data = try Data(contentsOf: url)
            guard data.count <= Self.maxFileBytes else { throw HostExecutorError.outputTooLarge }
            return .object(["uri": .string(url.absoluteString), "content": .string(String(decoding: data, as: UTF8.self)), "bytes": .number(Double(data.count))])
        }
    }

    private func writeScopedFile(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        guard let content = request.arguments.objectFields?["content"]?.stringScalar else {
            throw HostExecutorError.missingArgument("content")
        }
        let data = Data(content.utf8)
        guard data.count <= Self.maxFileBytes else { throw HostExecutorError.outputTooLarge }
        return try withScopedURL(request) { url in
            try data.write(to: url, options: .atomic)
            return .object(["uri": .string(url.absoluteString), "bytes_written": .number(Double(data.count))])
        }
    }

    private func accessClipboard(_ request: IOSAgentHostCall) async throws -> AgentCoreJSONValue {
        let content = request.arguments.objectFields?["content"]?.stringScalar
        if request.toolName == "device_clipboard_write", content == nil { throw HostExecutorError.missingArgument("content") }
        return await MainActor.run {
            guard let content else { return .object(["content": .string(UIPasteboard.general.string ?? "")]) }
            UIPasteboard.general.string = content
            return .object(["written": .bool(true)])
        }
    }

    private func currentLocation() async throws -> AgentCoreJSONValue {
        let location = try await AgentExecutorLocationRequester().request()
        return .object([
            "latitude": .number(location.coordinate.latitude), "longitude": .number(location.coordinate.longitude),
            "horizontal_accuracy_m": .number(location.horizontalAccuracy),
            "timestamp_iso": .string(AppleJSONCodec.iso8601String(from: location.timestamp))
        ])
    }

    private func accessCalendar(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        if request.toolName == "device_create_calendar_event" { return try createCalendarEvent(request) }
        guard EKEventStore.authorizationStatus(for: .event) == .fullAccess else {
            throw DataSourceError.permissionDenied(source: NSLocalizedString("autogen.DataSourceTypes.2ecbc116", comment: "Calendar"))
        }
        let now = Date()
        let start = try optionalDate(request, key: "start_iso") ?? now
        let end = try optionalDate(request, key: "end_iso") ?? start.addingTimeInterval(86_400)
        guard end > start, end.timeIntervalSince(start) <= 31 * 86_400 else { throw HostExecutorError.invalidTimeRange }
        let events = eventStore.events(matching: eventStore.predicateForEvents(withStart: start, end: end, calendars: nil)).prefix(200).map { item in
            AgentCoreJSONValue.object([
                "id": .string(item.calendarItemIdentifier), "title": .string(item.title ?? ""),
                "start_iso": .string(AppleJSONCodec.iso8601String(from: item.startDate)),
                "end_iso": .string(AppleJSONCodec.iso8601String(from: item.endDate)),
                "all_day": .bool(item.isAllDay), "calendar": .string(item.calendar.title)
            ])
        }
        return .object(["events": .array(Array(events)), "truncated": .bool(events.count == 200)])
    }

    private func createCalendarEvent(_ request: IOSAgentHostCall) throws -> AgentCoreJSONValue {
        guard let title = request.arguments.objectFields?["title"]?.stringScalar?.trimmingCharacters(in: .whitespacesAndNewlines),
              !title.isEmpty else { throw HostExecutorError.missingArgument("title") }
        guard let start = try optionalDate(request, key: "start_iso"),
              let end = try optionalDate(request, key: "end_iso"),
              end > start, end.timeIntervalSince(start) <= 31 * 86_400 else { throw HostExecutorError.invalidTimeRange }
        guard let calendar = eventStore.defaultCalendarForNewEvents else { throw HostExecutorError.calendarUnavailable }
        let item = EKEvent(eventStore: eventStore)
        item.calendar = calendar; item.title = title; item.startDate = start; item.endDate = end
        item.notes = request.arguments.objectFields?["notes"]?.stringScalar
        try eventStore.save(item, span: .thisEvent, commit: true)
        return .object(["created": .bool(true), "id": .string(item.calendarItemIdentifier), "calendar": .string(calendar.title)])
    }

    private func optionalDate(_ request: IOSAgentHostCall, key: String) throws -> Date? {
        guard let raw = request.arguments.objectFields?[key]?.stringScalar else { return nil }
        guard let date = AppleJSONCodec.parseISO8601Date(raw) else { throw HostExecutorError.invalidDate(key) }
        return date
    }

    private func withScopedURL<T>(_ request: IOSAgentHostCall, operation: (URL) throws -> T) throws -> T {
        guard let grant = request.grant?.objectFields else { throw HostExecutorError.missingGrant }
        let resolvedURL: URL?
        if let encoded = grant["bookmark"]?.stringScalar, let data = Data(base64Encoded: encoded) {
            var stale = false
            resolvedURL = try? URL(resolvingBookmarkData: data, options: [], relativeTo: nil, bookmarkDataIsStale: &stale)
        } else if let raw = grant["uri"]?.stringScalar {
            resolvedURL = URL(string: raw)
        } else {
            resolvedURL = nil
        }
        guard let url = resolvedURL, url.isFileURL else { throw HostExecutorError.invalidGrant }
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }
        guard accessing || url.path.hasPrefix(NSHomeDirectory()) else { throw HostExecutorError.invalidGrant }
        return try operation(url)
    }
}

nonisolated private enum HostExecutorError: LocalizedError {
    case missingGrant, invalidGrant, outputTooLarge, invalidTimeRange, calendarUnavailable
    case missingArgument(String), unsupported(String), invalidDate(String)

    var errorDescription: String? {
        switch self {
        case .missingGrant: return "The host call has no scoped resource grant"
        case .invalidGrant: return "The scoped resource grant is invalid"
        case .missingArgument(let name): return "The host call requires \(name)"
        case .outputTooLarge: return "Host output exceeds the mobile size limit"
        case .unsupported(let tool): return "This phone cannot do \(tool)"
        case .invalidDate(let key): return "The host call requires a valid ISO 8601 \(key)"
        case .invalidTimeRange: return "The calendar time range must be positive and no longer than 31 days"
        case .calendarUnavailable: return "No writable default calendar is available"
        }
    }
}

@MainActor
private final class AgentExecutorLocationRequester: NSObject, CLLocationManagerDelegate {
    private static let timeoutNanoseconds: UInt64 = 15_000_000_000
    private let manager = CLLocationManager()
    private var continuation: CheckedContinuation<CLLocation, Error>?
    private var timeoutTask: Task<Void, Never>?

    override init() {
        super.init()
        manager.delegate = self
        manager.desiredAccuracy = kCLLocationAccuracyHundredMeters
    }

    private func finish(with result: Result<CLLocation, Error>) {
        timeoutTask?.cancel(); timeoutTask = nil
        guard let continuation else { return }
        self.continuation = nil
        manager.stopUpdatingLocation()
        continuation.resume(with: result)
    }

    func request() async throws -> CLLocation {
        guard CLLocationManager.locationServicesEnabled(),
              manager.authorizationStatus == .authorizedAlways || manager.authorizationStatus == .authorizedWhenInUse else {
            throw HostExecutorError.unsupported("location permission")
        }
        try Task.checkCancellation()
        return try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                if Task.isCancelled { continuation.resume(throwing: CancellationError()); return }
                self.continuation = continuation
                self.timeoutTask = Task { @MainActor [weak self] in
                    try? await Task.sleep(nanoseconds: Self.timeoutNanoseconds)
                    if !Task.isCancelled { self?.finish(with: .failure(URLError(.timedOut))) }
                }
                manager.requestLocation()
            }
        } onCancel: {
            Task { @MainActor [weak self] in self?.finish(with: .failure(CancellationError())) }
        }
    }

    func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
        if let location = locations.last { finish(with: .success(location)) }
    }

    func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
        finish(with: .failure(error))
    }
}

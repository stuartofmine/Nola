// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements Logger logic in the iOS service layer.
// - Interfaces:
//   - Logger
// - APIs:
//   - none
//
//
//  Logger.swift
//  Nola
//
//  Structured hierarchical logger with in-memory ring buffer.
//

import Foundation
import Combine
import os.log
import CryptoKit

// Runtime settings are lock-protected. Only the debug ring is UI-bound.
nonisolated public final class Logger: ObservableObject, @unchecked Sendable {
    // No actor-bound teardown: queued work holds only weak references and
    // ARC releases the stored values. Avoid synthesized isolated destruction
    // on older Swift runtimes (swiftlang/swift#88036).
    nonisolated deinit {}

    public enum Level: Int, CaseIterable, Comparable, Sendable {
        case error = 0
        case warn = 1
        case info = 2
        case debug = 3
        case trace = 4
        
        public static func < (lhs: Level, rhs: Level) -> Bool { lhs.rawValue < rhs.rawValue }
    }

    public struct Entry: Identifiable, Hashable, Sendable {
        public let id = UUID()
        public let timestamp: Date
        public let level: Level
        public let category: String
        public let message: String
        public let metadata: [String: String]?
    }

    public struct RuntimeLoggingState: Equatable, Sendable {
        public let isDetailedLoggingEnabled: Bool
        public let minimumLevel: Level

        public init(isDetailedLoggingEnabled: Bool, minimumLevel: Level) {
            self.isDetailedLoggingEnabled = isDetailedLoggingEnabled
            self.minimumLevel = minimumLevel
        }
    }

    // One policy for every iOS logger (including service-owned instances).
    static let diagnostics = IOSDiagnosticLogPolicy()
    public static let shared = Logger()

    @MainActor @Published public private(set) var entries: [Entry] = []
    private let capacity: Int
    @MainActor private static let cached = NSHashTable<Logger>.weakObjects()

    @MainActor static func clearCaches() {
        for logger in cached.allObjects { logger.clear() }
    }
    private let runtimeLock = NSLock()
    private var runtimeOverride: RuntimeLoggingState?

    public init(capacity: Int = 300) {
        self.capacity = capacity
    }

    public nonisolated var runtimeLoggingState: RuntimeLoggingState {
        runtimeLock.lock()
        defer { runtimeLock.unlock() }
        if let runtimeOverride {
            return runtimeOverride
        }
        let level = Self.diagnostics.effectiveLevel()
        return RuntimeLoggingState(
            isDetailedLoggingEnabled: level >= .debug,
            minimumLevel: level
        )
    }

    public nonisolated func configureRuntimeLogging(
        detailedLoggingEnabled: Bool,
        minimumLevel: Level
    ) {
        runtimeLock.lock()
        runtimeOverride = RuntimeLoggingState(
            isDetailedLoggingEnabled: detailedLoggingEnabled,
            minimumLevel: minimumLevel
        )
        runtimeLock.unlock()
    }

    func shouldRecord(_ level: Level) -> Bool {
        runtimeLock.lock()
        let overrideState = runtimeOverride
        runtimeLock.unlock()
        if let overrideState {
            let ceiling: Level = overrideState.isDetailedLoggingEnabled ? overrideState.minimumLevel : .warn
            return level.rawValue <= ceiling.rawValue
        }
        return level.rawValue <= Self.diagnostics.effectiveLevel().rawValue
    }

    public func log(_ level: Level, _ category: String, _ message: String, metadata: [String: String]? = nil) {
        let record = shouldRecord(level)
        #if DEBUG
        // Xcode gets diagnostics without escalating file retention or publishing
        // every debug event to SwiftUI. Trace still requires explicit opt-in.
        guard record || level <= .debug else { return }
        #else
        guard record else { return }
        #endif
        let timestamp = Date()
        let capacity = capacity
        LogFileStore.shared.queue.async { [weak self] in
            let entry = Entry(
                timestamp: timestamp,
                level: level,
                category: Self.sanitizeCategory(category),
                message: Self.sanitizeForDiagnostics(message).replacingOccurrences(of: "\n", with: " "),
                metadata: Self.sanitizeMetadata(metadata)
            )
            let line = Self.formatLine(entry)
            #if DEBUG
            print("[Nola]\(line)")
            guard record else { return }
            #endif
            LogFileStore.shared.appendLineSync(line)

            #if DEBUG
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                Self.cached.add(self)
                var copy = self.entries
                copy.append(entry)
                if copy.count > capacity { copy.removeFirst(copy.count - capacity) }
                self.entries = copy
            }
            #else
            let subsystem = "com.nola.app"
            let oslog = OSLog(subsystem: subsystem, category: entry.category)
            switch level {
            case .error:
                os_log("%{private}@", log: oslog, type: .error, entry.message)
            case .warn:
                os_log("%{private}@", log: oslog, type: .default, entry.message)
            case .info:
                os_log("%{private}@", log: oslog, type: .info, entry.message)
            case .debug, .trace:
                os_log("%{private}@", log: oslog, type: .debug, entry.message)
            }
            #endif
        }
    }

    // Convenience overload to match previous usage patterns: Logger.shared.log("msg", level: .info)
    public func log(_ message: String, level: Level, category: String = "app", metadata: [String: String]? = nil) {
        self.log(level, category, message, metadata: metadata)
    }

    @MainActor public func clear() { entries.removeAll() }

    public nonisolated static func sanitizeForDiagnostics(_ text: String) -> String {
        DiagnosticText.clean(text)
    }

    func recovery(_ stage: StaticString, error: Error, owner: String? = nil, category: String = "ChatManager") {
        guard shouldRecord(.warn) else { return }
        var request: String?
        var code = "error_\((error as NSError).code)"
        #if os(macOS)
        if let failure = error as? MacApplicationServiceError {
            switch failure {
            case .outcomePending(let id): request = id; code = "outcome_pending"
            case .invalidResponse: code = "invalid_response"
            case .rejected: code = "rejected"
            case .revisionConflict: code = "revision_conflict"
            case .connectionFailed: code = "connection_failed"
            case .launchFailed: code = "launch_failed"
            case .incompatibleStore: code = "incompatible_store"
            case .executableUnavailable: code = "executable_unavailable"
            case .queuedMessageStale: code = "queued_message_stale"
            }
        }
        #else
        if let failure = error as? IOSApplicationRuntimeError {
            switch failure {
            case .outcomePending(let id): request = id; code = "outcome_pending"
            case .invalidResponse: code = "invalid_response"
            case .rejected: code = "rejected"
            case .revisionConflict: code = "revision_conflict"
            case .applicationUnavailable: code = "unavailable"
            case .openFailed: code = "open_failed"
            case .incompatibleABI: code = "incompatible_abi"
            case .incompatibleServiceProtocol: code = "incompatible_protocol"
            }
        }
        #endif
        let correlation = request.map { "requestHash=\(DiagnosticText.digest($0))" }
            ?? owner.map { "ownerHash=\(DiagnosticText.digest($0))" } ?? "scope=application"
        let key = "stage=\(stage) code=\(code) \(correlation)"
        guard let summary = LogFileStore.shared.failureSummary(key) else { return }
        log(.warn, category, "Recovery \(key) \(summary)")
    }

    private static func formatLine(_ entry: Entry) -> String {
        let ts = DiagnosticText.iso.string(from: entry.timestamp)
        var line = "[\(ts)][\(entry.level)][\(entry.category)] \(entry.message)"
        if let meta = entry.metadata, !meta.isEmpty {
            let metaStr = meta
                .sorted(by: { $0.key < $1.key })
                .map { "\($0.key)=\($0.value)" }
                .joined(separator: ", ")
            line += " {\(metaStr)}"
        }
        return line
    }

    private static func sanitizeCategory(_ category: String) -> String {
        let allowed = category.unicodeScalars.filter {
            CharacterSet.alphanumerics.contains($0) || $0 == "." || $0 == "_" || $0 == "-"
        }
        let value = String(String.UnicodeScalarView(allowed))
        return value.isEmpty ? "app" : String(value.prefix(64))
    }

    private static func sanitizeMetadata(_ metadata: [String: String]?) -> [String: String]? {
        guard let metadata, !metadata.isEmpty else { return nil }
        return metadata.reduce(into: [String: String]()) { result, item in
            let key = sanitizeCategory(item.key)
            let name = DiagnosticText.normalize(key)
            if DiagnosticText.isCount(name, item.value) {
                result[key] = item.value
            } else if DiagnosticText.isSensitive(name) {
                result[key] = "<redacted>"
            } else if ["requestid", "conversationid", "runid", "taskid"].contains(name) {
                result[key + "Hash"] = DiagnosticText.digest(item.value)
            } else if ["count", "bytes", "total", "items", "durationms", "statuscode", "errorcode"].contains(name),
                      Int64(item.value) != nil {
                result[key] = item.value
            } else if [
                "error", "errordomain", "stage", "model", "provider", "protocol",
                "status", "kind", "tool", "category", "phase", "reason",
                "elapsedseconds", "level", "action", "backend", "source"
            ].contains(name) {
                result[key] = DiagnosticText.clean(String(item.value.prefix(240))).replacingOccurrences(of: "\n", with: " ")
            } else {
                result[key] = "<redacted>"
            }
        }
    }
}

nonisolated enum DiagnosticText {
    static let iso: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = TimeZone(secondsFromGMT: 0)
        formatter.dateFormat = "yyyy-MM-dd'T'HH:mm:ss.SSSXXXXX"
        return formatter
    }()

    static func local(_ stamp: String) -> String {
        guard let date = iso.date(from: stamp) else { return stamp }
        return date.formatted(.dateTime.year().month(.twoDigits).day().hour().minute().second().secondFraction(.fractional(3)))
    }

    static func digest(_ value: String) -> String {
        SHA256.hash(data: Data(value.utf8)).prefix(8).map { String(format: "%02x", $0) }.joined()
    }

    static func normalize(_ key: String) -> String {
        key.lowercased().filter { $0.isLetter || $0.isNumber }
    }

    static func isSensitive(_ name: String) -> Bool {
        CorePresentationPolicy.sensitiveKeys.contains { name.contains($0) }
    }

    static func isCount(_ name: String, _ value: String) -> Bool {
        CorePresentationPolicy.countKeys.contains(name) && UInt64(value) != nil
    }

    private static let fields = try! NSRegularExpression(
        pattern: #"(?i)([\w.-]{1,100})\\?["']?\s*(?:\([^)\r\n]{0,80}\))?\s*[:=]\s*"#)
    private static let secrets = try! NSRegularExpression(
        pattern: #"(?i)\b(?:bearer|basic)\s+\S+|https?://\S+|/(?:Users|private|var|tmp|Volumes|Applications|opt|usr|home)/.*|\brequest[ _-]?id\s+[^\s,}]+"#)

    static func redactSecretsOnly(_ input: String) -> String {
        secrets.stringByReplacingMatches(
            in: input,
            range: NSRange(input.startIndex..., in: input),
            withTemplate: "<redacted>"
        )
    }

    // Untrusted free-form values may include nested JSON, quotes or commas.
    // Stop at the first sensitive secret field while keeping safe diagnostic fields (error/reason/stage/model).
    static func clean(_ input: String) -> String {
        var hideContinuation = false
        return input.split(whereSeparator: \Character.isNewline).map { part -> String in
            if hideContinuation && !part.hasPrefix("[") { return "<redacted>" }
            hideContinuation = false
            var line = String(part)
            let range = NSRange(line.startIndex..., in: line)
            for match in fields.matches(in: line, range: range) {
                guard let key = Range(match.range(at: 1), in: line),
                      let field = Range(match.range, in: line) else { continue }
                let name = normalize(String(line[key]))
                guard isSensitive(name) || ["requestid", "conversationid", "path", "file"].contains(name) else { continue }
                let tail = line[field.upperBound...]
                if tail == "<redacted>" || tail.hasPrefix("<redacted>, ") || tail.hasPrefix("<redacted>}") { continue }
                let number = tail.prefix { $0.isASCII && $0.isNumber }
                if isCount(name, String(number)), tail.dropFirst(number.count).first.map({ ",}]".contains($0) }) ?? true { continue }
                hideContinuation = true
                line = String(line[..<field.upperBound]) + "<redacted>"
                break
            }
            return redactSecretsOnly(line)
        }.joined(separator: "\n")
    }
}

// Extension to provide CustomStringConvertible conformance outside of main actor context
extension Logger.Level: CustomStringConvertible {
    public nonisolated var description: String {
        switch self {
        case .error: return "ERROR"
        case .warn: return "WARN"
        case .info: return "INFO"
        case .debug: return "DEBUG"
        case .trace: return "TRACE"
        }
    }
}

/// Stores only the normal minimum. Debug uses a monotonic, process-local deadline.
nonisolated final class IOSDiagnosticLogPolicy: @unchecked Sendable {
    private let lock = NSLock()
    private let defaults: UserDefaults
    private let now: () -> TimeInterval
    private var debugUntil: TimeInterval?
    private static let key = "diagnostics.normalLogLevel"
    static let debugDuration: TimeInterval = 30 * 60

    init(defaults: UserDefaults = .standard, now: @escaping () -> TimeInterval = {
        ProcessInfo.processInfo.systemUptime
    }) {
        self.defaults = defaults
        self.now = now
    }

    func effectiveLevel() -> Logger.Level {
        lock.lock()
        defer { lock.unlock() }
        if let debugUntil, now() < debugUntil { return .debug }
        guard let raw = defaults.object(forKey: Self.key) as? Int,
              let level = Logger.Level(rawValue: raw), level.rawValue <= Logger.Level.info.rawValue
        else { return .warn }
        return level
    }

    func select(_ level: Logger.Level) {
        lock.lock()
        defer { lock.unlock() }
        switch level {
        case .debug: debugUntil = now() + Self.debugDuration
        case .error, .warn, .info:
            defaults.set(level.rawValue, forKey: Self.key)
            debugUntil = nil
        case .trace: break
        }
    }
}

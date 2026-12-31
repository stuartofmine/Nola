// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements LogFileStore logic in the iOS service layer.
// - Interfaces:
//   - LogFileStore
// - APIs:
//   - none
//
//
//  LogFileStore.swift
//  Nola
//
//  Lightweight log file sink with basic rotation and tail-reading.
//

import Foundation
import Darwin

nonisolated public final class LogFileStore: @unchecked Sendable {
    public static let shared = LogFileStore()

    let queue = DispatchQueue(label: "nola.logfilestore", qos: .utility)
    private let fileManager = FileManager.default

    // Keep this modest to avoid storage bloat.
    private let maxBytesPerFile: Int64 = 1_000_000
    private let maxArchives: Int = 2

    private init() {}

    public func logFileURL() -> URL {
        #if os(macOS)
        return MacAppEnvironment.shared.supportRoot
            .appendingPathComponent("Logs", isDirectory: true)
            .appendingPathComponent("nola.log", isDirectory: false)
        #else
        let environment = ProcessInfo.processInfo.environment
        if let configured = environment["NOLA_MAC_APP_SUPPORT"]?
            .trimmingCharacters(in: .whitespacesAndNewlines),
           !configured.isEmpty {
            return URL(fileURLWithPath: configured, isDirectory: true)
                .appendingPathComponent("Logs", isDirectory: true)
                .appendingPathComponent("nola.log", isDirectory: false)
        }
        if environment["XCTestConfigurationFilePath"] != nil
            || environment["XCTestBundlePath"] != nil
            || environment["SWIFT_TESTING"] != nil {
            return fileManager.temporaryDirectory
                .appendingPathComponent(
                    "Nola-Test-Runtime-\(ProcessInfo.processInfo.processIdentifier)",
                    isDirectory: true
                )
                .appendingPathComponent("Logs", isDirectory: true)
                .appendingPathComponent("nola.log", isDirectory: false)
        }
        let base = fileManager.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? fileManager.temporaryDirectory
        // Keep diagnostics inside the product-owned support directory.  The
        // previous `Application Support/Logs` location was both easy to miss
        // and shared a generic namespace with unrelated applications, which
        // made the Mac diagnostics screen appear empty even while logging was
        // enabled.
        let dir = base
            .appendingPathComponent("Nola", isDirectory: true)
            .appendingPathComponent("Logs", isDirectory: true)
        return dir.appendingPathComponent("nola.log", isDirectory: false)
        #endif
    }

    struct Snapshot: Sendable {
        let text: String
        let size: Int64?
        let modified: Date?
        let writeError: String?
    }

    private let stateLock = NSLock()
    private var lastWriteError: String?
    private var failures: [String: (first: Date, last: Date, count: Int)] = [:]

    func failureSummary(_ key: String) -> String? {
        stateLock.withLock {
            let now = Date()
            let previous = failures[key]
            let first = previous?.first ?? now
            let count = (previous?.count ?? 0) + 1
            if previous == nil, failures.count >= 128,
               let oldest = failures.min(by: { $0.value.last < $1.value.last }) {
                failures.removeValue(forKey: oldest.key)
            }
            failures[key] = (first, now, count)
            // Record the first two failures, then sample bursts exponentially.
            // A failure after an idle period always gets a fresh entry.
            if let previous, now.timeIntervalSince(previous.last) < 60, count.nonzeroBitCount != 1 {
                return nil
            }
            return "count=\(count) first=\(DiagnosticText.iso.string(from: first)) last=\(DiagnosticText.iso.string(from: now))"
        }
    }

    static func reason(_ error: Error) -> String {
        let ns = error as NSError
        if ns.domain == NSPOSIXErrorDomain {
            switch Int32(ns.code) {
            case EACCES, EPERM, EROFS: return String(localized: "logs.denied")
            case ENOSPC, EDQUOT: return String(localized: "logs.space")
            default: break
            }
        }
        if let cocoa = error as? CocoaError {
            switch cocoa.code {
            case .fileReadNoPermission, .fileWriteNoPermission, .fileWriteVolumeReadOnly:
                return String(localized: "logs.denied")
            case .fileWriteOutOfSpace: return String(localized: "logs.space")
            case .fileReadInapplicableStringEncoding: return String(localized: "logs.encoding")
            default: break
            }
        }
        return String(localized: "logs.io")
    }

    private func files(_ url: URL) -> [URL] {
        [url] + (1...maxArchives).map { url.appendingPathExtension(String($0)) }
    }

    private func validate(_ fd: Int32) throws {
        var status = stat()
        guard fstat(fd, &status) == 0, status.st_mode & S_IFMT == S_IFREG, status.st_nlink == 1 else {
            throw CocoaError(.fileReadNoPermission)
        }
    }

    private func info(_ url: URL) throws -> (size: Int64, modified: Date?)? {
        var status = stat()
        guard lstat(url.path, &status) == 0 else {
            let code = errno
            if code == ENOENT { return nil }
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(code))
        }
        guard status.st_mode & S_IFMT == S_IFREG, status.st_nlink == 1 else {
            throw CocoaError(.fileReadNoPermission)
        }
        return (status.st_size, Date(timeIntervalSince1970: Double(status.st_mtimespec.tv_sec)))
    }

    private func checkDirectory(_ url: URL) throws {
        var status = stat()
        if lstat(url.deletingLastPathComponent().path, &status) == 0 {
            guard status.st_mode & S_IFMT == S_IFDIR else { throw CocoaError(.fileReadNoPermission) }
        } else if errno != ENOENT {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
        }
    }

    private func clearFilesOnQueue(at url: URL) throws {
        dispatchPrecondition(condition: .onQueue(queue))
        stateLock.withLock { failures.removeAll() }
        DispatchQueue.main.async { Logger.clearCaches() }
        try checkDirectory(url)
        var failure: Error?
        for file in files(url) {
            do {
                if try info(file) != nil {
                    guard unlink(file.path) == 0 else {
                        throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
                    }
                }
                guard try info(file) == nil else { throw CocoaError(.fileWriteUnknown) }
            } catch { failure = failure ?? error }
        }
        if let failure { throw failure }
        stateLock.withLock { lastWriteError = nil }
    }

    func clearFiles(at url: URL) throws {
        try queue.sync {
            try clearFilesOnQueue(at: url)
        }
    }

    public func clear() async throws {
        let url = logFileURL()
        try await withCheckedThrowingContinuation { continuation in
            queue.async {
                do {
                    try self.clearFilesOnQueue(at: url)
                    continuation.resume()
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    public func appendLine(_ line: String) {
        queue.async { self.appendLineSync(DiagnosticText.clean(line)) }
    }

    func appendLineSync(_ line: String) {
        dispatchPrecondition(condition: .onQueue(queue))
        let url = logFileURL()
        do {
            try checkDirectory(url)
            try fileManager.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let data = Data((line + "\n").utf8)
            guard data.count <= maxBytesPerFile else { throw CocoaError(.fileWriteUnknown) }
            if let current = try info(url), current.size > maxBytesPerFile - Int64(data.count) {
                let paths = files(url)
                let present = try paths.map { try info($0) != nil }
                if present[maxArchives], unlink(paths[maxArchives].path) != 0 {
                    throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno))
                }
                for i in (0..<maxArchives).reversed() where present[i] {
                    try fileManager.moveItem(at: paths[i], to: paths[i + 1])
                }
            }
            let fd = open(url.path, O_WRONLY | O_APPEND | O_CREAT | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC, 0o600)
            guard fd >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
            let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
            try validate(fd)
            try handle.write(contentsOf: data)
            try handle.close()
        } catch {
            let msg = String(localized: "logs.lastWrite") + " " + Self.reason(error)
            stateLock.withLock { lastWriteError = msg }
        }
    }

    var writeError: String? { stateLock.withLock { lastWriteError } }

    func snapshot(at url: URL, maxLines: Int, maxBytes: Int) throws -> Snapshot {
        let (data, attributes, warning) = try queue.sync {
            try checkDirectory(url)
            let attributes = try info(url)
            let data = try read(url, size: attributes?.size ?? 0, limit: maxBytes)
            return (data, attributes, self.writeError)
        }
        let text = try decoded(data).split(whereSeparator: \Character.isNewline)
            .suffix(max(0, maxLines)).joined(separator: "\n")
        return Snapshot(text: DiagnosticText.clean(text), size: attributes?.size,
                        modified: attributes?.modified, writeError: warning)
    }

    func export(at url: URL) throws -> String {
        let chunks = try queue.sync {
            try checkDirectory(url)
            return try files(url).reversed().map { file in
                try read(file, size: info(file)?.size ?? 0, limit: nil)
            }
        }
        return try chunks.map { DiagnosticText.clean(try decoded($0)) }
            .filter { !$0.isEmpty }.joined(separator: "\n")
    }

    private func decoded(_ data: Data) throws -> String {
        guard let text = String(data: data, encoding: .utf8) else {
            throw CocoaError(.fileReadInapplicableStringEncoding)
        }
        return text
    }

    private func read(_ url: URL, size: Int64, limit: Int?) throws -> Data {
        guard size > 0 else { return Data() }
        let offset = max(0, size - Int64(limit ?? Int.max))
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno)) }
        let handle = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        try validate(fd)
        try handle.seek(toOffset: UInt64(max(0, offset - 1)))
        var data = try handle.readToEnd() ?? Data()
        try handle.close()
        if offset > 0 {
            guard let newline = data.firstIndex(of: 10) else { throw CocoaError(.fileReadUnknown) }
            data.removeSubrange(...newline)
        }
        return data
    }
}

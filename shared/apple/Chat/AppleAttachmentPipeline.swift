// SPDX-License-Identifier: Apache-2.0
// Unified local-first chat attachment extraction and storage pipeline for macOS and iOS.

import CryptoKit
import Foundation
import UniformTypeIdentifiers
#if os(macOS)
import AppKit
import os
typealias MacAttachmentPipelineError = AppleAttachmentPipelineError
#else
import UIKit
#endif

nonisolated enum AppleAttachmentLimits {
    static let maxFileBytes: Int64 = 30 * 1_024 * 1_024
    static let maxWebHostFileBytes: Int = 80 * 1_024 * 1_024
    static let maxExtractedCharacters: Int = DocumentLimits.MAX_DOCUMENT_CHARS
}

enum AppleAttachmentPipelineError: LocalizedError {
    case unavailable
    case tooLarge(Int64)
    case webHostTooLarge(Int)
    case invalidPDF
    case unreadable
    case unsupported(String)
    case imageNormalizationFailed
    case extractionFailed(String)

    var errorDescription: String? {
        switch self {
        case .unavailable:
            #if os(macOS)
            return String(localized: "The selected file is no longer available.")
            #else
            return NSLocalizedString("chat.attachment.error.not_regular", value: "The selected item is not a regular file.", comment: "Attachment is not a regular file")
            #endif
        case .tooLarge(let bytes):
            #if os(macOS)
            return String(format: String(localized: "The file is too large to import (%@)."), ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file))
            #else
            let format = NSLocalizedString("chat.attachment.error.file_too_large_format", value: "The file exceeds the %d MB attachment limit.", comment: "Attachment file size limit")
            return String(format: format, locale: Locale.current, Int(bytes) / 1024 / 1024)
            #endif
        case .webHostTooLarge(let maxBytes):
            let format = NSLocalizedString("chat.attachment.error.web_host_file_too_large_format", value: "The file exceeds the %d MB host parsing limit, but local parsing may still be available.", comment: "Host attachment parser size limit")
            return String(format: format, locale: Locale.current, maxBytes / 1024 / 1024)
        case .invalidPDF:
            return NSLocalizedString("chat.attachment.error.invalid_pdf", value: "The PDF could not be opened.", comment: "Invalid PDF attachment")
        case .unreadable:
            #if os(macOS)
            return String(localized: "The selected file could not be read.")
            #else
            return NSLocalizedString("chat.attachment.error.unreadable_text", value: "The file does not contain readable text.", comment: "Unreadable text attachment")
            #endif
        case .unsupported(let type):
            return String(format: String(localized: "Text extraction is not available for %@."), type)
        case .imageNormalizationFailed:
            return NSLocalizedString("chat.attachment.error.image_normalization_failed", value: "The image could not be prepared for upload.", comment: "Image attachment normalization failed")
        case .extractionFailed(let detail):
            return detail
        }
    }
}

nonisolated struct AppleValidatedAttachmentFile: Sendable {
    let url: URL
    let filename: String
    let ext: String
    let contentType: UTType?
    let mimeType: String
    let byteCount: Int64

    var typeLabel: String {
        ext.isEmpty ? (contentType?.localizedDescription ?? "File") : ext.uppercased()
    }

    var isImage: Bool { contentType?.conforms(to: .image) == true }

    static func inspect(_ url: URL) throws -> Self {
        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentTypeKey])
        guard values.isRegularFile == true else { throw AppleAttachmentPipelineError.unavailable }
        let byteCount = Int64(values.fileSize ?? 0)
        guard byteCount <= AppleAttachmentLimits.maxFileBytes else {
            throw AppleAttachmentPipelineError.tooLarge(byteCount)
        }
        let ext = url.pathExtension.lowercased()
        let contentType = values.contentType ?? UTType(filenameExtension: ext)
        return Self(
            url: url,
            filename: url.lastPathComponent,
            ext: ext,
            contentType: contentType,
            mimeType: contentType?.preferredMIMEType ?? "application/octet-stream",
            byteCount: byteCount
        )
    }
}

// MARK: - macOS Attachment Pipeline

#if os(macOS)
struct MacAttachmentExtraction: Sendable {
    let text: String
    let method: String
    let byteCount: Int64
}

struct MacPreparedAttachment: Sendable {
    let name: String
    let url: URL
    let extractedText: String
    let extractionMethod: String
}

actor MacAttachmentPipeline {
    static let shared = MacAttachmentPipeline()

    func extract(_ url: URL) async throws -> MacAttachmentExtraction {
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }

        let file = try AppleValidatedAttachmentFile.inspect(url)
        if file.isImage {
            guard NSImage(contentsOf: url) != nil else { throw AppleAttachmentPipelineError.unreadable }
            return MacAttachmentExtraction(text: "", method: "Image", byteCount: file.byteCount)
        }

        let data = try Data(contentsOf: url, options: .mappedIfSafe)
        let parsed = AppleDocumentExtraction.parse(data, name: file.filename, mime: file.mimeType)
        try Task.checkCancellation()
        let extracted: (text: String, method: String)
        if let parsed, parsed.extracted {
            extracted = (parsed.text, parsed.format)
        } else if ["rtfd", "doc", "rtf"].contains(file.ext) {
            extracted = (try await extractAttributedDocument(url, extension: file.ext), file.ext)
        } else if parsed?.status == "unsupported" {
            throw AppleAttachmentPipelineError.unsupported(file.typeLabel)
        } else {
            throw AppleAttachmentPipelineError.unreadable
        }
        guard !extracted.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw AppleAttachmentPipelineError.unreadable
        }
        return MacAttachmentExtraction(
            text: String(extracted.text.prefix(AppleAttachmentLimits.maxExtractedCharacters)),
            method: extracted.method,
            byteCount: file.byteCount
        )
    }

    private func extractAttributedDocument(_ url: URL, extension ext: String) async throws -> String {
        let result = try await Self.runSubprocess(
            "/usr/bin/textutil",
            arguments: ["-convert", "txt", "-stdout", url.path],
            maxStdoutBytes: AppleAttachmentLimits.maxExtractedCharacters * 4
        )
        if result.status == 0,
           let text = [String.Encoding.utf8, .utf16, .utf16LittleEndian, .utf16BigEndian, .isoLatin1]
               .lazy.compactMap({ String(data: result.stdout, encoding: $0) }).first(where: { !$0.isEmpty }),
           !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return text
        }
        if ext == "rtf",
           let data = try? Data(contentsOf: url, options: [.mappedIfSafe]),
           let attributed = try? NSAttributedString(data: data, options: [.documentType: NSAttributedString.DocumentType.rtf], documentAttributes: nil) {
            return attributed.string
        }
        if !result.stderr.isEmpty { throw AppleAttachmentPipelineError.extractionFailed(result.stderr) }
        throw AppleAttachmentPipelineError.unreadable
    }

    nonisolated static func runSubprocess(
        _ executablePath: String,
        arguments: [String],
        maxStdoutBytes: Int = 1_200_000,
        maxStderrBytes: Int = 65_536
    ) async throws -> (status: Int32, stdout: Data, stderr: String) {
        final class BoundedBuffer: @unchecked Sendable {
            private let lock = NSLock()
            private var data = Data()
            private let limit: Int
            init(limit: Int) { self.limit = max(0, limit) }
            func append(_ chunk: Data) {
                guard !chunk.isEmpty else { return }
                lock.lock()
                let remaining = limit - data.count
                if remaining > 0 { data.append(chunk.prefix(remaining)) }
                lock.unlock()
            }
            func snapshot() -> Data { lock.lock(); defer { lock.unlock() }; return data }
        }

        let process = Process()
        process.executableURL = URL(fileURLWithPath: executablePath)
        process.arguments = arguments
        let stdoutPipe = Pipe(), errorPipe = Pipe()
        process.standardOutput = stdoutPipe
        process.standardError = errorPipe
        let stdoutBuf = BoundedBuffer(limit: maxStdoutBytes)
        let stderrBuf = BoundedBuffer(limit: maxStderrBytes)
        let drained = DispatchGroup()

        let status: Int32 = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let didResume = OSAllocatedUnfairLock(initialState: false)
                let resumeOnce: @Sendable (Result<Int32, Error>) -> Void = { result in
                    guard didResume.withLock({ guard !$0 else { return false }; $0 = true; return true }) else { return }
                    continuation.resume(with: result)
                }
                drained.enter(); drained.enter()
                process.terminationHandler = { finished in
                    let code = finished.terminationStatus
                    drained.notify(queue: DispatchQueue.global(qos: .utility)) { resumeOnce(.success(code)) }
                }
                do {
                    try process.run()
                    try? errorPipe.fileHandleForWriting.close()
                    try? stdoutPipe.fileHandleForWriting.close()
                    for (handle, buf) in [(errorPipe.fileHandleForReading, stderrBuf), (stdoutPipe.fileHandleForReading, stdoutBuf)] {
                        DispatchQueue.global(qos: .utility).async {
                            defer { try? handle.close(); drained.leave() }
                            while true {
                                let chunk = handle.availableData
                                if chunk.isEmpty { break }
                                buf.append(chunk)
                            }
                        }
                    }
                } catch {
                    try? errorPipe.fileHandleForWriting.close(); try? errorPipe.fileHandleForReading.close()
                    try? stdoutPipe.fileHandleForWriting.close(); try? stdoutPipe.fileHandleForReading.close()
                    drained.leave(); drained.leave()
                    resumeOnce(.failure(error))
                }
            }
        } onCancel: {
            if process.isRunning { process.terminate() }
        }

        let stderrText = String(decoding: stderrBuf.snapshot(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        return (status, stdoutBuf.snapshot(), stderrText)
    }
}
#endif

// MARK: - iOS Attachment Pipeline & Cache Storage

#if os(iOS)
enum ChatAttachmentPipeline {
    nonisolated private static let universalImageMimeTypes: Set<String> = [
        "image/jpeg", "image/png", "image/gif", "image/webp",
    ]

    static func importFiles(
        from result: Result<[URL], Error>,
        parserHost: ChatAttachmentParserHost?,
        runtime: IOSApplicationRuntime? = nil
    ) async throws -> ChatAttachmentImportResult {
        let urls = try result.get()
        var attachments: [ChatAttachmentDraft] = []
        var failedCount = 0
        var seenDigests = Set<String>()

        for url in urls {
            do {
                let attachment = try await parse(url: url, parserHost: parserHost)
                guard seenDigests.insert(attachment.contentDigest).inserted else { continue }
                attachments.append(attachment)
                recordEvent(
                    runtime: runtime,
                    kind: attachment.isImage ? "image.imported" : "document.imported",
                    subject: attachment.contentDigest,
                    summary: "Imported \(attachment.name) (\(attachment.typeLabel), \(attachment.extractionLabel), \(attachment.sizeBytes) bytes)",
                    importance: 0.35,
                    confidence: attachment.importWarning == nil ? 1.0 : 0.72,
                    tags: ["attachment", "document", "文件", attachment.typeLabel.lowercased(), attachment.name.lowercased()],
                    dedupeKey: "attachment.import.\(attachment.contentDigest)"
                )
            } catch {
                failedCount += 1
                let reason = error.localizedDescription
                recordEvent(
                    runtime: runtime,
                    kind: "document.import_failed",
                    subject: url.lastPathComponent,
                    summary: "Failed to import \(url.lastPathComponent): \(reason)",
                    importance: 0.3,
                    confidence: 1.0,
                    tags: ["attachment", "failure", "文件", url.lastPathComponent.lowercased()],
                    dedupeKey: "attachment.failure.\(url.lastPathComponent).\(reason)"
                )
                Logger.shared.log(.warn, "ChatAttachmentPipeline", "Attachment import failed", metadata: [
                    "filename": url.lastPathComponent, "error": reason
                ])
            }
        }
        return ChatAttachmentImportResult(attachments: attachments, failedCount: failedCount)
    }

    private static func recordEvent(
        runtime: IOSApplicationRuntime?, kind: String, subject: String, summary: String,
        importance: Double, confidence: Double, tags: [String], dedupeKey: String
    ) {
        guard let runtime else { return }
        _ = runtime.ingestIntelligence(IntelligenceIngestRequest(events: [
            IntelligenceEvent(source: "attachment", kind: kind, subject: subject, summary: summary,
                              importance: importance, confidence: confidence, tags: tags, dedupeKey: dedupeKey)
        ]))
    }

    static func contextDocument(from url: URL) async throws -> ChatAttachmentDraft {
        try await parse(url: url, parserHost: nil, contextOnly: true)
    }

    private static func parse(
        url: URL,
        parserHost: ChatAttachmentParserHost?,
        contextOnly: Bool = false
    ) async throws -> ChatAttachmentDraft {
        let didAccess = url.startAccessingSecurityScopedResource()
        defer { if didAccess { url.stopAccessingSecurityScopedResource() } }

        let file = try AppleValidatedAttachmentFile.inspect(url)
        let data = try await Task.detached(priority: .userInitiated) { try Data(contentsOf: url) }.value
        guard Int64(data.count) <= AppleAttachmentLimits.maxFileBytes else {
            throw AppleAttachmentPipelineError.tooLarge(AppleAttachmentLimits.maxFileBytes)
        }
        if contextOnly && file.isImage { throw AppleAttachmentPipelineError.unreadable }

        let (digest, existedBefore) = try await Task.detached(priority: .userInitiated) {
            let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
            if contextOnly { return (digest, false) }
            let existed = ChatAttachmentStorage.existingURL(digest: digest, filename: file.filename) != nil
            _ = try ChatAttachmentStorage.persist(data, digest: digest, filename: file.filename)
            return (digest, existed)
        }.value

        do {
            if file.isImage {
                let payload = try await Task.detached(priority: .userInitiated) {
                    let normalized = try Self.normalizedImagePayload(data: data, contentType: file.contentType)
                    return (base64: normalized.data.base64EncodedString(), mimeType: normalized.mimeType)
                }.value
                return ChatAttachmentDraft(
                    name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                    extractedContent: localized("chat.attachment.image_reference", "Image attached for visual analysis."),
                    isImage: true, imageBase64Data: payload.base64, imageMimeType: payload.mimeType,
                    extractionLabel: localized("chat.attachment.extraction.image", "Image"), contentDigest: digest
                )
            }

            let parsed = await Task.detached(priority: .userInitiated) {
                AppleDocumentExtraction.parse(data, name: file.filename, mime: file.mimeType)
            }.value
            try Task.checkCancellation()
            if let parsed, parsed.extracted {
                let warning = parsed.missingPages > 0
                    ? String(format: localized("chat.attachment.warning.ocr_page_limit", "%d scanned pages were not OCR-processed."), parsed.missingPages)
                    : truncationWarning(for: parsed.text, partial: parsed.truncated)
                return ChatAttachmentDraft(
                    name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                    extractedContent: parsed.text, isImage: false,
                    extractionLabel: localized("chat.attachment.extraction.local_text", "Local text"),
                    contentDigest: digest, importWarning: warning
                )
            }
            let pdf = parsed?.format == "pdf" || data.starts(with: "%PDF-".utf8)
            if !pdf, let parsed, parsed.status != "unsupported" { throw AppleAttachmentPipelineError.unreadable }
            guard let parserHost else { throw pdf ? AppleAttachmentPipelineError.invalidPDF : AppleAttachmentPipelineError.unreadable }
            guard data.count <= AppleAttachmentLimits.maxWebHostFileBytes else {
                throw AppleAttachmentPipelineError.webHostTooLarge(AppleAttachmentLimits.maxWebHostFileBytes)
            }
            let text = try await WebAgentProvider.parseDocumentAttachment(
                baseURL: parserHost.baseURL, token: parserHost.token, filename: file.filename,
                mimeType: file.mimeType, base64Data: data.base64EncodedString(),
                pinnedCertificateSHA256: parserHost.pinnedCertificateSHA256
            )
            return ChatAttachmentDraft(
                name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                extractedContent: String(text.prefix(AppleAttachmentLimits.maxExtractedCharacters)),
                isImage: false, extractionLabel: localized("chat.attachment.extraction.web_host", "Host parser"),
                contentDigest: digest, importWarning: truncationWarning(for: text)
            )
        } catch {
            if !contextOnly && !existedBefore { ChatAttachmentStorage.remove(digest: digest, filename: file.filename) }
            throw error
        }
    }

    nonisolated static func normalizedImagePayload(data: Data, contentType: UTType?) throws -> (data: Data, mimeType: String) {
        let originalMimeType = (contentType?.preferredMIMEType ?? "image/jpeg").lowercased()
        guard let image = UIImage(data: data) else { throw AppleAttachmentPipelineError.imageNormalizationFailed }
        if data.count <= 4 * 1024 * 1024 && universalImageMimeTypes.contains(originalMimeType) {
            return (data, originalMimeType)
        }
        let longestSide = max(image.size.width, image.size.height)
        let scale = min(1, 2_048 / max(longestSide, 1))
        let targetSize = CGSize(width: image.size.width * scale, height: image.size.height * scale)
        let normalized = UIGraphicsImageRenderer(size: targetSize).image { _ in
            image.draw(in: CGRect(origin: .zero, size: targetSize))
        }
        guard let jpeg = normalized.jpegData(compressionQuality: 0.82) else {
            throw AppleAttachmentPipelineError.imageNormalizationFailed
        }
        return (jpeg, "image/jpeg")
    }

    private static func truncationWarning(for text: String, partial: Bool = false) -> String? {
        guard partial || text.count > AppleAttachmentLimits.maxExtractedCharacters else { return nil }
        return localized("chat.attachment.warning.text_truncated", "The extracted text was shortened to fit the conversation context.")
    }

    private static func localized(_ key: String, _ fallback: String) -> String {
        NSLocalizedString(key, value: fallback, comment: "")
    }
}

nonisolated enum ChatAttachmentStorage {
    static let defaultMaxCacheBytes = 200 * 1024 * 1024
    static let defaultMaxAgeSeconds: TimeInterval = 30 * 24 * 60 * 60
    private static let cleanupQueue = DispatchQueue(label: "com.nola.chat-attachments.cleanup", qos: .utility)
    private static let cleanupLock = NSLock()
    private static var lastScheduledPruneAt: Date?

    static func persist(_ data: Data, digest: String, filename: String) throws -> URL {
        let destination = try destinationURL(digest: digest, filename: filename, createDirectory: true)
        if !FileManager.default.fileExists(atPath: destination.path) {
            try data.write(to: destination, options: .atomic)
        }
        let now = Date()
        cleanupLock.lock()
        let shouldRun = lastScheduledPruneAt.map { now.timeIntervalSince($0) >= 600 } ?? true
        if shouldRun { lastScheduledPruneAt = now }
        cleanupLock.unlock()
        if shouldRun { cleanupQueue.async { pruneCache() } }
        return destination
    }

    @discardableResult
    static func pruneCache(
        maxTotalBytes: Int = defaultMaxCacheBytes,
        maxAge: TimeInterval = defaultMaxAgeSeconds,
        now: Date = Date(),
        rootDirectory: URL? = nil
    ) -> Int {
        let fm = FileManager.default
        let cacheRoot: URL
        if let rootDirectory {
            cacheRoot = rootDirectory
        } else {
            guard let supportURL = try? fm.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: false) else { return 0 }
            cacheRoot = supportURL.appendingPathComponent("ChatAttachments", isDirectory: true)
        }
        guard fm.fileExists(atPath: cacheRoot.path) else { return 0 }

        let keys: Set<URLResourceKey> = [.isRegularFileKey, .contentModificationDateKey, .fileSizeKey]
        guard let enumerator = fm.enumerator(at: cacheRoot, includingPropertiesForKeys: Array(keys), options: [.skipsHiddenFiles]) else { return 0 }

        var remaining: [(url: URL, modifiedAt: Date, size: Int)] = []
        var removedCount = 0
        let cutoff = now.addingTimeInterval(-maxAge)

        for case let fileURL as URL in enumerator {
            guard let values = try? fileURL.resourceValues(forKeys: keys), values.isRegularFile == true else { continue }
            let modifiedAt = values.contentModificationDate ?? .distantPast
            let size = values.fileSize ?? 0
            if modifiedAt < cutoff {
                if (try? fm.removeItem(at: fileURL)) != nil { removedCount += 1 }
            } else {
                remaining.append((fileURL, modifiedAt, size))
            }
        }

        var totalBytes = remaining.reduce(0) { $0 + $1.size }
        if totalBytes > maxTotalBytes {
            for entry in remaining.sorted(by: { $0.modifiedAt < $1.modifiedAt }) {
                guard totalBytes > maxTotalBytes else { break }
                if (try? fm.removeItem(at: entry.url)) != nil {
                    totalBytes -= entry.size
                    removedCount += 1
                }
            }
        }

        if let subdirs = try? fm.contentsOfDirectory(at: cacheRoot, includingPropertiesForKeys: [.isDirectoryKey], options: [.skipsHiddenFiles]) {
            for dir in subdirs where (try? dir.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true {
                if let contents = try? fm.contentsOfDirectory(atPath: dir.path), contents.isEmpty { try? fm.removeItem(at: dir) }
            }
        }
        return removedCount
    }

    static func existingURL(digest: String, filename: String) -> URL? {
        guard let destination = try? destinationURL(digest: digest, filename: filename, createDirectory: false),
              FileManager.default.fileExists(atPath: destination.path) else { return nil }
        return destination
    }

    static func remove(digest: String, filename: String) {
        guard let destination = try? destinationURL(digest: digest, filename: filename, createDirectory: false) else { return }
        let fm = FileManager.default
        try? fm.removeItem(at: destination)
        let parentDir = destination.deletingLastPathComponent()
        if let contents = try? fm.contentsOfDirectory(atPath: parentDir.path), contents.isEmpty { try? fm.removeItem(at: parentDir) }
    }

    private static func destinationURL(digest: String, filename: String, createDirectory: Bool) throws -> URL {
        let fm = FileManager.default
        let supportURL = try fm.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: createDirectory)
        let directory = supportURL.appendingPathComponent("ChatAttachments", isDirectory: true).appendingPathComponent(digest, isDirectory: true)
        if createDirectory { try fm.createDirectory(at: directory, withIntermediateDirectories: true) }
        let trimmed = filename.trimmingCharacters(in: .whitespacesAndNewlines)
        let safeFilename = trimmed.isEmpty ? "Attachment" : URL(fileURLWithPath: trimmed).lastPathComponent
        return directory.appendingPathComponent(safeFilename, isDirectory: false)
    }
}
#endif

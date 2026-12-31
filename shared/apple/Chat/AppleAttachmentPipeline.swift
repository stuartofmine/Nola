// SPDX-License-Identifier: AGPL-3.0-only
// Unified local-first chat attachment extraction and storage pipeline for macOS and iOS.

import CryptoKit
import CoreGraphics
import Darwin
import ImageIO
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

nonisolated enum AppleLongPastePolicy {
    static let characterThreshold = 2_500
    static let lineThreshold = 40

    static func shouldConvertToFile(_ text: String) -> Bool {
        var chars = 0, lines = 1
        for ch in text {
            chars += 1
            if chars >= characterThreshold { return true }
            if ch == "\n" || ch == "\r\n" { lines += 1; if lines >= lineThreshold { return true } }
        }
        return false
    }

    static func nextFilename(existingNames: [String]) -> String {
        let existing = Set(existingNames)
        var i = 1
        while existing.contains("pasted-text-\(i).txt") { i += 1 }
        return "pasted-text-\(i).txt"
    }
}

enum AppleAttachmentPipelineError: LocalizedError {
    case unavailable, tooLarge(Int64), webHostTooLarge(Int), invalidPDF, unreadable
    case unsupported(String), imageNormalizationFailed, extractionFailed(String)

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
            let fmt = NSLocalizedString("chat.attachment.error.file_too_large_format", value: "The file exceeds the %d MB attachment limit.", comment: "Attachment file size limit")
            return String(format: fmt, locale: Locale.current, Int(bytes) / 1024 / 1024)
            #endif
        case .webHostTooLarge(let maxBytes):
            let fmt = NSLocalizedString("chat.attachment.error.web_host_file_too_large_format", value: "The file exceeds the %d MB host parsing limit, but local parsing may still be available.", comment: "Host attachment parser size limit")
            return String(format: fmt, locale: Locale.current, maxBytes / 1024 / 1024)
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
        case .extractionFailed(let detail): return detail
        }
    }
}

/// Only these document imports have an original in addition to their local text.
/// Model and protocol eligibility belong to Core.
nonisolated enum AppleAttachmentDocument: String, Codable, Sendable {
    case pdf, docx, xlsx, pptx

    init?(format: String?, filename: String) {
        let ext = URL(fileURLWithPath: filename).pathExtension.lowercased()
        switch format {
        case "pdf": self = .pdf
        case "docx" where ext == "docx": self = .docx
        case "pptx" where ext == "pptx": self = .pptx
        case "spreadsheet" where ext == "xlsx": self = .xlsx
        default: return nil
        }
    }

    var mimeType: String {
        switch self {
        case .pdf: "application/pdf"
        case .docx: "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        case .xlsx: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
        case .pptx: "application/vnd.openxmlformats-officedocument.presentationml.presentation"
        }
    }

    func original(_ data: Data, text: String) throws -> String? {
        let valid: Bool
        switch self {
        case .pdf: valid = AppleValidatedAttachmentFile.isReadablePDF(data)
        case .docx, .xlsx, .pptx: valid = data.starts(with: [0x50, 0x4b, 0x03, 0x04])
        }
        if valid { return data.base64EncodedString() }
        guard !text.isEmpty else { throw AppleAttachmentPipelineError.unreadable }
        return nil
    }
}

nonisolated struct AppleValidatedAttachmentFile: Sendable {
    let url: URL; let filename, ext: String; let contentType: UTType?; let mimeType: String; let byteCount: Int64
    var typeLabel: String { ext.isEmpty ? (contentType?.localizedDescription ?? "File") : ext.uppercased() }
    var isImage: Bool { contentType?.conforms(to: .image) == true }

    /// Identify the bytes rather than trusting the file extension. ImageIO limits
    /// the decoded thumbnail in pixels, independently of the device screen scale.
    static func imagePayload(_ data: Data) throws -> (data: Data, mimeType: String) {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              let type = CGImageSourceGetType(source), CGImageSourceGetCount(source) > 0
        else { throw AppleAttachmentPipelineError.imageNormalizationFailed }
        if let mime = UTType(type as String)?.preferredMIMEType,
           ["image/jpeg", "image/png", "image/webp", "image/gif"].contains(mime), data.count <= 4 * 1024 * 1024 {
            return (data, mime)
        }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 2048
        ]
        let jpeg = NSMutableData()
        guard let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
              let destination = CGImageDestinationCreateWithData(jpeg, UTType.jpeg.identifier as CFString, 1, nil)
        else { throw AppleAttachmentPipelineError.imageNormalizationFailed }
        CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.82] as CFDictionary)
        guard CGImageDestinationFinalize(destination) else { throw AppleAttachmentPipelineError.imageNormalizationFailed }
        return (jpeg as Data, "image/jpeg")
    }

    static func isReadablePDF(_ data: Data) -> Bool {
        guard data.starts(with: "%PDF-".utf8), let provider = CGDataProvider(data: data as CFData),
              let pdf = CGPDFDocument(provider), !pdf.isEncrypted else { return false }
        return pdf.numberOfPages > 0
    }

    /// Only reopen a staged regular file. Its owner and size must still match the draft.
    func stagedData(in root: URL, expectedSize: Int64, digest: String? = nil) throws -> Data {
        let resolved = url.resolvingSymlinksInPath().standardizedFileURL
        guard byteCount == expectedSize, byteCount > 0,
              resolved.path.hasPrefix(root.resolvingSymlinksInPath().standardizedFileURL.path + "/"),
              (try url.resourceValues(forKeys: [.isSymbolicLinkKey])).isSymbolicLink != true else {
            throw AppleAttachmentPipelineError.unavailable
        }
        let descriptor = open(resolved.path, O_RDONLY | O_CLOEXEC | O_NOFOLLOW | O_NONBLOCK)
        guard descriptor >= 0 else { throw AppleAttachmentPipelineError.unavailable }
        let handle = FileHandle(fileDescriptor: descriptor, closeOnDealloc: true)
        defer { try? handle.close() }
        var info = stat()
        guard fstat(descriptor, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              info.st_size == expectedSize, let data = try handle.read(upToCount: Int(expectedSize) + 1),
              data.count == expectedSize, digest == nil || digest == Self.digest(data)
        else { throw AppleAttachmentPipelineError.unavailable }
        return data
    }

    static func digest(_ data: Data) -> String {
        SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
    }

    static func inspect(_ url: URL) throws -> Self {
        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey, .contentTypeKey])
        guard values.isRegularFile == true else { throw AppleAttachmentPipelineError.unavailable }
        let byteCount = Int64(values.fileSize ?? 0)
        guard byteCount <= AppleAttachmentLimits.maxFileBytes else { throw AppleAttachmentPipelineError.tooLarge(byteCount) }
        let ext = url.pathExtension.lowercased()
        let contentType = values.contentType ?? UTType(filenameExtension: ext)
        return Self(url: url, filename: url.lastPathComponent, ext: ext, contentType: contentType,
                    mimeType: contentType?.preferredMIMEType ?? "application/octet-stream", byteCount: byteCount)
    }
}

// MARK: - macOS Attachment Pipeline

#if os(macOS)
struct MacAttachmentExtraction: Sendable {
    let text, method: String
    let byteCount: Int64
    var digest: String? = nil
}
nonisolated struct MacPreparedAttachment: Sendable {
    let name: String
    let url: URL
    let extractedText, extractionMethod: String
    let byteCount: Int64
    var digest: String? = nil

    func payload(local: Bool, environment: MacAppEnvironment = .shared) throws -> [String: Any] {
        var fields: [String: Any] = ["name": name]
        if !extractedText.isEmpty { fields["text"] = extractedText }
        if local { fields["path"] = url.path }
        let mime = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType ?? "application/octet-stream"
        fields["mimeType"] = mime
        fields["byte_count"] = byteCount
        // Text-only documents and unsupported files must not start uploading originals.
        let document = AppleAttachmentDocument(format: extractionMethod, filename: name)
        guard extractionMethod == "Image" || document != nil else { return fields }
        let file = try AppleValidatedAttachmentFile.inspect(url)
        let data = try file.stagedData(in: environment.supportRoot.appendingPathComponent("Attachments/Staged"),
                                       expectedSize: byteCount, digest: digest)
        if let document {
            fields["mimeType"] = document.mimeType
            fields["dataBase64"] = try document.original(data, text: extractedText)
        } else {
            let image = try AppleValidatedAttachmentFile.imagePayload(data)
            fields["mimeType"] = image.mimeType
            fields["dataBase64"] = image.data.base64EncodedString()
        }
        return fields
    }
}

actor MacAttachmentPipeline {
    static let shared = MacAttachmentPipeline()

    func extract(_ url: URL) async throws -> MacAttachmentExtraction {
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }

        let file = try AppleValidatedAttachmentFile.inspect(url)
        let data = try Data(contentsOf: url, options: .mappedIfSafe)
        guard data.count == file.byteCount else { throw AppleAttachmentPipelineError.unavailable }
        if file.isImage {
            guard NSImage(data: data) != nil else { throw AppleAttachmentPipelineError.unreadable }
            return MacAttachmentExtraction(text: "", method: "Image", byteCount: file.byteCount,
                                           digest: AppleValidatedAttachmentFile.digest(data))
        }
        let parsed = AppleDocumentExtraction.parse(data, name: file.filename, mime: file.mimeType)
        try Task.checkCancellation()
        let extracted: (text: String, method: String)
        if let parsed, parsed.extracted { extracted = (parsed.text, parsed.format) }
        else if AppleValidatedAttachmentFile.isReadablePDF(data) { extracted = ("", "pdf") }
        else if ["rtfd", "doc", "rtf"].contains(file.ext) { extracted = (try await extractAttributedDocument(url, extension: file.ext), file.ext) }
        else if parsed?.status == "unsupported" { return MacAttachmentExtraction(text: "", method: "File", byteCount: file.byteCount) }
        else { throw AppleAttachmentPipelineError.unreadable }
        guard extracted.method == "pdf" || !extracted.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { throw AppleAttachmentPipelineError.unreadable }
        return MacAttachmentExtraction(text: String(extracted.text.prefix(AppleAttachmentLimits.maxExtractedCharacters)),
                                       method: extracted.method, byteCount: file.byteCount,
                                       digest: AppleValidatedAttachmentFile.digest(data))
    }

    private func extractAttributedDocument(_ url: URL, extension ext: String) async throws -> String {
        let result = try await Self.runSubprocess("/usr/bin/textutil", arguments: ["-convert", "txt", "-stdout", url.path],
                                                  maxStdoutBytes: AppleAttachmentLimits.maxExtractedCharacters * 4)
        if result.status == 0,
           let text = [String.Encoding.utf8, .utf16, .utf16LittleEndian, .utf16BigEndian, .isoLatin1]
               .lazy.compactMap({ String(data: result.stdout, encoding: $0) }).first(where: { !$0.isEmpty }),
           !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return text }
        if ext == "rtf", let data = try? Data(contentsOf: url, options: [.mappedIfSafe]),
           let attr = try? NSAttributedString(data: data, options: [.documentType: NSAttributedString.DocumentType.rtf], documentAttributes: nil) {
            return attr.string
        }
        if !result.stderr.isEmpty { throw AppleAttachmentPipelineError.extractionFailed(result.stderr) }
        throw AppleAttachmentPipelineError.unreadable
    }

    nonisolated static func runSubprocess(_ executablePath: String, arguments: [String], maxStdoutBytes: Int = 1_200_000, maxStderrBytes: Int = 65_536) async throws -> (status: Int32, stdout: Data, stderr: String) {
        final class BoundedBuffer: @unchecked Sendable {
            private let lock = NSLock(); private var data = Data(); private let limit: Int
            init(limit: Int) { self.limit = max(0, limit) }
            func append(_ chunk: Data) {
                guard !chunk.isEmpty else { return }
                lock.lock(); let rem = limit - data.count; if rem > 0 { data.append(chunk.prefix(rem)) }; lock.unlock()
            }
            func snapshot() -> Data { lock.lock(); defer { lock.unlock() }; return data }
        }
        let process = Process(); process.executableURL = URL(fileURLWithPath: executablePath); process.arguments = arguments
        let stdoutPipe = Pipe(), errorPipe = Pipe(); process.standardOutput = stdoutPipe; process.standardError = errorPipe
        let stdoutBuf = BoundedBuffer(limit: maxStdoutBytes), stderrBuf = BoundedBuffer(limit: maxStderrBytes)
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
                    drained.notify(queue: .global(qos: .utility)) { resumeOnce(.success(code)) }
                }
                do {
                    try process.run()
                    try? errorPipe.fileHandleForWriting.close(); try? stdoutPipe.fileHandleForWriting.close()
                    for (handle, buf) in [(errorPipe.fileHandleForReading, stderrBuf), (stdoutPipe.fileHandleForReading, stdoutBuf)] {
                        DispatchQueue.global(qos: .utility).async {
                            defer { try? handle.close(); drained.leave() }
                            while true { let chunk = handle.availableData; if chunk.isEmpty { break }; buf.append(chunk) }
                        }
                    }
                } catch {
                    for h in [errorPipe.fileHandleForWriting, errorPipe.fileHandleForReading, stdoutPipe.fileHandleForWriting, stdoutPipe.fileHandleForReading] { try? h.close() }
                    drained.leave(); drained.leave(); resumeOnce(.failure(error))
                }
            }
        } onCancel: { if process.isRunning { process.terminate() } }
        return (status, stdoutBuf.snapshot(), String(decoding: stderrBuf.snapshot(), as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines))
    }
}
#endif

// MARK: - iOS Attachment Pipeline & Cache Storage

#if os(iOS)
enum ChatAttachmentPipeline {

    static func importFiles(from result: Result<[URL], Error>, parserHost: ChatAttachmentParserHost?, runtime: IOSApplicationRuntime? = nil) async throws -> ChatAttachmentImportResult {
        var attachments: [ChatAttachmentDraft] = []; var failedCount = 0; var seenDigests = Set<String>()
        for url in try result.get() {
            do {
                let att = try await parse(url: url, parserHost: parserHost)
                guard seenDigests.insert(att.contentDigest).inserted else { continue }
                attachments.append(att)
                recordEvent(runtime: runtime, kind: att.isImage ? "image.imported" : "document.imported", subject: att.contentDigest,
                            summary: "Imported \(att.name) (\(att.typeLabel), \(att.extractionLabel), \(att.sizeBytes) bytes)",
                            importance: 0.35, confidence: att.importWarning == nil ? 1.0 : 0.72,
                            tags: ["attachment", "document", "文件", att.typeLabel.lowercased(), att.name.lowercased()],
                            dedupeKey: "attachment.import.\(att.contentDigest)")
            } catch {
                failedCount += 1; let reason = error.localizedDescription
                recordEvent(runtime: runtime, kind: "document.import_failed", subject: url.lastPathComponent,
                            summary: "Failed to import \(url.lastPathComponent): \(reason)", importance: 0.3, confidence: 1.0,
                            tags: ["attachment", "failure", "文件", url.lastPathComponent.lowercased()],
                            dedupeKey: "attachment.failure.\(url.lastPathComponent).\(reason)")
                Logger.shared.log(.warn, "ChatAttachmentPipeline", "Attachment import failed", metadata: ["filename": url.lastPathComponent, "error": reason])
            }
        }
        return ChatAttachmentImportResult(attachments: attachments, failedCount: failedCount)
    }

    private static func recordEvent(runtime: IOSApplicationRuntime?, kind: String, subject: String, summary: String,
                                    importance: Double, confidence: Double, tags: [String], dedupeKey: String) {
        guard let runtime else { return }
        _ = runtime.ingestIntelligence(IntelligenceIngestRequest(events: [
            IntelligenceEvent(source: "attachment", kind: kind, subject: subject, summary: summary,
                              importance: importance, confidence: confidence, tags: tags, dedupeKey: dedupeKey)
        ]))
    }

    static func contextDocument(from url: URL) async throws -> ChatAttachmentDraft { try await parse(url: url, parserHost: nil, contextOnly: true) }

    private static func parse(url: URL, parserHost: ChatAttachmentParserHost?, contextOnly: Bool = false) async throws -> ChatAttachmentDraft {
        let didAccess = url.startAccessingSecurityScopedResource()
        defer { if didAccess { url.stopAccessingSecurityScopedResource() } }
        let file = try AppleValidatedAttachmentFile.inspect(url)
        let data = try await Task.detached(priority: .userInitiated) { try Data(contentsOf: url) }.value
        guard Int64(data.count) <= AppleAttachmentLimits.maxFileBytes else { throw AppleAttachmentPipelineError.tooLarge(AppleAttachmentLimits.maxFileBytes) }
        if contextOnly && file.isImage { throw AppleAttachmentPipelineError.unreadable }

        let (digest, existedBefore) = try await Task.detached(priority: .userInitiated) {
            let digest = AppleValidatedAttachmentFile.digest(data)
            if contextOnly { return (digest, false) }
            let existed = ChatAttachmentStorage.existingURL(digest: digest, filename: file.filename) != nil
            _ = try ChatAttachmentStorage.persist(data, digest: digest, filename: file.filename)
            return (digest, existed)
        }.value

        do {
            if file.isImage {
                let payload = try await Task.detached(priority: .userInitiated) {
                    let n = try Self.normalizedImagePayload(data: data, contentType: file.contentType)
                    return (base64: n.data.base64EncodedString(), mimeType: n.mimeType)
                }.value
                return ChatAttachmentDraft(name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                    extractedContent: localized("chat.attachment.image_reference", "Image attached for visual analysis."),
                    isImage: true, imageBase64Data: payload.base64, imageMimeType: payload.mimeType,
                    extractionLabel: localized("chat.attachment.extraction.image", "Image"), contentDigest: digest)
            }
            let parsed = await Task.detached(priority: .userInitiated) { AppleDocumentExtraction.parse(data, name: file.filename, mime: file.mimeType) }.value
            try Task.checkCancellation()
            if let parsed, parsed.extracted {
                let warning = parsed.missingPages > 0
                    ? String(format: localized("chat.attachment.warning.ocr_page_limit", "%d scanned pages were not OCR-processed."), parsed.missingPages)
                    : truncationWarning(for: parsed.text, partial: parsed.truncated)
                return ChatAttachmentDraft(name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                    extractedContent: parsed.text, isImage: false, document: AppleAttachmentDocument(format: parsed.format, filename: file.filename),
                    extractionLabel: localized("chat.attachment.extraction.local_text", "Local text"),
                    contentDigest: digest, importWarning: warning)
            }
            let pdf = parsed?.format == "pdf" || data.starts(with: "%PDF-".utf8)
            let originalPDF = !contextOnly && pdf && AppleValidatedAttachmentFile.isReadablePDF(data)
            func pdfWithoutText() -> ChatAttachmentDraft {
                ChatAttachmentDraft(name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                    extractedContent: "", isImage: false, document: .pdf,
                    extractionLabel: localized("chat.attachment.extraction.file", "File"), contentDigest: digest)
            }
            if originalPDF && parserHost == nil { return pdfWithoutText() }
            if !contextOnly && !pdf && parsed?.status == "unsupported" {
                return ChatAttachmentDraft(name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                    extractedContent: "", isImage: false, extractionLabel: localized("chat.attachment.extraction.file", "File"), contentDigest: digest)
            }
            if !pdf, let parsed, parsed.status != "unsupported" { throw AppleAttachmentPipelineError.unreadable }
            guard let parserHost else { throw pdf ? AppleAttachmentPipelineError.invalidPDF : AppleAttachmentPipelineError.unreadable }
            guard data.count <= AppleAttachmentLimits.maxWebHostFileBytes else { throw AppleAttachmentPipelineError.webHostTooLarge(AppleAttachmentLimits.maxWebHostFileBytes) }
            let text = try await WebAgentProvider.parseDocumentAttachment(
                baseURL: parserHost.baseURL, token: parserHost.token, filename: file.filename, mimeType: file.mimeType,
                base64Data: data.base64EncodedString(), pinnedCertificateSHA256: parserHost.pinnedCertificateSHA256,
                allowUnextracted: originalPDF
            )
            if originalPDF && text.isEmpty { return pdfWithoutText() }
            return ChatAttachmentDraft(name: file.filename, typeLabel: file.typeLabel, sizeBytes: data.count,
                extractedContent: String(text.prefix(AppleAttachmentLimits.maxExtractedCharacters)), isImage: false, document: pdf ? .pdf : nil,
                extractionLabel: localized("chat.attachment.extraction.web_host", "Host parser"),
                contentDigest: digest, importWarning: truncationWarning(for: text))
        } catch {
            if !contextOnly && !existedBefore { ChatAttachmentStorage.remove(digest: digest, filename: file.filename) }
            throw error
        }
    }

    nonisolated static func normalizedImagePayload(data: Data, contentType _: UTType?) throws -> (data: Data, mimeType: String) {
        try AppleValidatedAttachmentFile.imagePayload(data)
    }

    private static func truncationWarning(for text: String, partial: Bool = false) -> String? {
        guard partial || text.count > AppleAttachmentLimits.maxExtractedCharacters else { return nil }
        return localized("chat.attachment.warning.text_truncated", "The extracted text was shortened to fit the conversation context.")
    }

    private static func localized(_ key: String, _ fallback: String) -> String { NSLocalizedString(key, value: fallback, comment: "") }
}

#endif

nonisolated enum ChatAttachmentStorage {
    static let defaultMaxCacheBytes = 200 * 1024 * 1024
    static let defaultMaxAgeSeconds: TimeInterval = 30 * 24 * 60 * 60
    #if os(iOS)
    private static let cleanupQueue = DispatchQueue(label: "com.nola.chat-attachments.cleanup", qos: .utility)
    private static let cleanupLock = NSLock()
    private static var lastScheduledPruneAt: Date?

    static func persist(_ data: Data, digest: String, filename: String) throws -> URL {
        let dest = try destinationURL(digest: digest, filename: filename, createDirectory: true)
        if !FileManager.default.fileExists(atPath: dest.path) { try data.write(to: dest, options: .atomic) }
        let now = Date()
        cleanupLock.lock()
        let shouldRun = lastScheduledPruneAt.map { now.timeIntervalSince($0) >= 600 } ?? true
        if shouldRun { lastScheduledPruneAt = now }
        cleanupLock.unlock()
        if shouldRun { cleanupQueue.async { pruneCache() } }
        return dest
    }

    #endif

    @discardableResult
    static func pruneCache(maxTotalBytes: Int = defaultMaxCacheBytes, maxAge: TimeInterval = defaultMaxAgeSeconds,
                           now: Date = Date(), rootDirectory: URL? = nil) -> Int {
        let fm = FileManager.default
        let cacheRoot: URL
        if let rootDirectory { cacheRoot = rootDirectory }
        else {
            guard let support = try? fm.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: false) else { return 0 }
            cacheRoot = support.appendingPathComponent("ChatAttachments", isDirectory: true)
        }
        guard fm.fileExists(atPath: cacheRoot.path) else { return 0 }
        let keys: Set<URLResourceKey> = [.isRegularFileKey, .contentModificationDateKey, .fileSizeKey]
        guard let enumerator = fm.enumerator(at: cacheRoot, includingPropertiesForKeys: Array(keys), options: [.skipsHiddenFiles]) else { return 0 }
        var remaining: [(url: URL, modifiedAt: Date, size: Int)] = []; var removedCount = 0; let cutoff = now.addingTimeInterval(-maxAge)
        for case let fileURL as URL in enumerator {
            guard let values = try? fileURL.resourceValues(forKeys: keys), values.isRegularFile == true else { continue }
            let mod = values.contentModificationDate ?? .distantPast, size = values.fileSize ?? 0
            if mod < cutoff { if (try? fm.removeItem(at: fileURL)) != nil { removedCount += 1 } }
            else { remaining.append((fileURL, mod, size)) }
        }
        var totalBytes = remaining.reduce(0) { $0 + $1.size }
        if totalBytes > maxTotalBytes {
            for entry in remaining.sorted(by: { $0.modifiedAt < $1.modifiedAt }) {
                guard totalBytes > maxTotalBytes else { break }
                if (try? fm.removeItem(at: entry.url)) != nil { totalBytes -= entry.size; removedCount += 1 }
            }
        }
        if let subdirs = try? fm.contentsOfDirectory(at: cacheRoot, includingPropertiesForKeys: [.isDirectoryKey], options: [.skipsHiddenFiles]) {
            for dir in subdirs where (try? dir.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true {
                if let contents = try? fm.contentsOfDirectory(atPath: dir.path), contents.isEmpty { try? fm.removeItem(at: dir) }
            }
        }
        return removedCount
    }

    #if os(iOS)
    static func cachedFile(_ url: URL, size: Int64, digest: String) throws -> Data {
        guard digest.count == 64, digest.allSatisfy(\.isHexDigit),
              let expected = existingURL(digest: digest, filename: url.lastPathComponent),
              expected.standardizedFileURL == url.standardizedFileURL else { throw AppleAttachmentPipelineError.unavailable }
        let file = try AppleValidatedAttachmentFile.inspect(url)
        return try file.stagedData(in: url.deletingLastPathComponent().deletingLastPathComponent(),
                                   expectedSize: size, digest: digest)
    }

    static func existingURL(digest: String, filename: String) -> URL? {
        guard let dest = try? destinationURL(digest: digest, filename: filename, createDirectory: false),
              FileManager.default.fileExists(atPath: dest.path) else { return nil }
        return dest
    }

    static func remove(digest: String, filename: String) {
        guard let dest = try? destinationURL(digest: digest, filename: filename, createDirectory: false) else { return }
        let fm = FileManager.default; try? fm.removeItem(at: dest)
        let parent = dest.deletingLastPathComponent()
        if let contents = try? fm.contentsOfDirectory(atPath: parent.path), contents.isEmpty { try? fm.removeItem(at: parent) }
    }

    private static func destinationURL(digest: String, filename: String, createDirectory: Bool) throws -> URL {
        let fm = FileManager.default
        let support = try fm.url(for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: createDirectory)
        let dir = support.appendingPathComponent("ChatAttachments", isDirectory: true).appendingPathComponent(digest, isDirectory: true)
        if createDirectory { try fm.createDirectory(at: dir, withIntermediateDirectories: true) }
        let trimmed = filename.trimmingCharacters(in: .whitespacesAndNewlines)
        return dir.appendingPathComponent(trimmed.isEmpty ? "Attachment" : URL(fileURLWithPath: trimmed).lastPathComponent, isDirectory: false)
    }
    #endif
}

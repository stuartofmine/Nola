// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Imports chat attachments through a local-first parsing pipeline.
// - Interfaces: ChatAttachmentPipeline

import CryptoKit
import Foundation
import PDFKit
import UIKit
import UniformTypeIdentifiers

enum ChatAttachmentPipeline {
    // Keep the client import contract aligned with Agent Host and the model
    // media pipeline. Images between the legacy 8 MB boundary and 30 MB stay
    // intact; larger files fail before they can be presented as ready.
    nonisolated private static let maximumFileBytes = 30 * 1024 * 1024
    nonisolated private static let maximumWebHostFileBytes = 80 * 1024 * 1024
    nonisolated private static let maximumExtractedCharacters = 80_000
    nonisolated private static let maximumPDFPages = 500
    nonisolated private static let maximumOCRPages = 12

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
                recordImportedAttachment(attachment, runtime: runtime)
            } catch {
                failedCount += 1
                recordAttachmentImportFailure(filename: url.lastPathComponent, error: error, runtime: runtime)
                Logger.shared.log(.warn, "ChatAttachmentPipeline", "Attachment import failed", metadata: [
                    "filename": url.lastPathComponent,
                    "error": error.localizedDescription
                ])
            }
        }

        return ChatAttachmentImportResult(attachments: attachments, failedCount: failedCount)
    }

    private static func recordImportedAttachment(_ attachment: ChatAttachmentDraft, runtime: IOSApplicationRuntime?) {
        guard let runtime else { return }
        let eventID = UUID().uuidString
        let tags = [
            "attachment",
            "document",
            "文件",
            attachment.typeLabel.lowercased(),
            attachment.name.lowercased()
        ]
        let event = IntelligenceEvent(
            id: eventID,
            source: "attachment",
            kind: attachment.isImage ? "image.imported" : "document.imported",
            subject: attachment.contentDigest,
            summary: "Imported \(attachment.name) (\(attachment.typeLabel), \(attachment.extractionLabel), \(attachment.sizeBytes) bytes)",
            importance: 0.35,
            confidence: attachment.importWarning == nil ? 1.0 : 0.72,
            tags: tags,
            dedupeKey: "attachment.import.\(attachment.contentDigest)"
        )
        _ = runtime.ingestIntelligence(
            IntelligenceIngestRequest(events: [event])
        )
    }

    private static func recordAttachmentImportFailure(filename: String, error: Error, runtime: IOSApplicationRuntime?) {
        guard let runtime else { return }
        let reason = error.localizedDescription
        _ = runtime.ingestIntelligence(IntelligenceIngestRequest(events: [
            IntelligenceEvent(
                source: "attachment",
                kind: "document.import_failed",
                subject: filename,
                summary: "Failed to import \(filename): \(reason)",
                importance: 0.3,
                confidence: 1.0,
                tags: ["attachment", "failure", "文件", filename.lowercased()],
                dedupeKey: "attachment.failure.\(filename).\(reason)"
            )
        ]))
    }

    private static func parse(
        url: URL,
        parserHost: ChatAttachmentParserHost?
    ) async throws -> ChatAttachmentDraft {
        let didAccess = url.startAccessingSecurityScopedResource()
        defer {
            if didAccess { url.stopAccessingSecurityScopedResource() }
        }

        let values = try url.resourceValues(forKeys: [.fileSizeKey, .contentTypeKey, .isRegularFileKey])
        guard values.isRegularFile != false else {
            throw AttachmentPipelineError.notARegularFile
        }
        if let fileSize = values.fileSize, fileSize > maximumFileBytes {
            throw AttachmentPipelineError.fileTooLarge(maximumFileBytes)
        }

        let data = try await readData(from: url)
        guard data.count <= maximumFileBytes else {
            throw AttachmentPipelineError.fileTooLarge(maximumFileBytes)
        }

        let filename = url.lastPathComponent
        let contentType = values.contentType ?? UTType(filenameExtension: url.pathExtension)
        let mimeType = contentType?.preferredMIMEType ?? "application/octet-stream"
        let typeLabel = url.pathExtension.isEmpty
            ? (contentType?.localizedDescription ?? "File")
            : url.pathExtension.uppercased()
        let (digest, existedBefore) = try await Task.detached(priority: .userInitiated) {
            let digest = SHA256.hash(data: data).map { String(format: "%02x", $0) }.joined()
            let existed = ChatAttachmentStorage.existingURL(digest: digest, filename: filename) != nil
            _ = try ChatAttachmentStorage.persist(data, digest: digest, filename: filename)
            return (digest, existed)
        }.value

        do {
            if contentType?.conforms(to: .image) == true {
                let payload = try await Task.detached(priority: .userInitiated) {
                    let normalized = try Self.normalizedImagePayload(data: data, contentType: contentType)
                    return (base64: normalized.data.base64EncodedString(), mimeType: normalized.mimeType)
                }.value
                return ChatAttachmentDraft(
                    name: filename,
                    typeLabel: typeLabel,
                    sizeBytes: data.count,
                    extractedContent: localized("chat.attachment.image_reference", "Image attached for visual analysis."),
                    isImage: true,
                    imageBase64Data: payload.base64,
                    imageMimeType: payload.mimeType,
                    extractionLabel: localized("chat.attachment.extraction.image", "Image"),
                    contentDigest: digest
                )
            }

            let parsed = await Task.detached(priority: .userInitiated) {
                AppleDocumentExtraction.parse(data, name: filename, mime: mimeType)
            }.value
            try Task.checkCancellation()
            if let parsed, parsed.extracted, !(parsed.format == "pdf" && parsed.truncated) {
                return ChatAttachmentDraft(
                    name: filename,
                    typeLabel: typeLabel,
                    sizeBytes: data.count,
                    extractedContent: limited(parsed.text),
                    isImage: false,
                    extractionLabel: localized("chat.attachment.extraction.local_text", "Local text"),
                    contentDigest: digest,
                    importWarning: truncationWarning(for: parsed.text, partial: parsed.truncated)
                )
            }
            // Retain Vision for scanned pages and PDFKit for mixed or long PDFs.
            if parsed?.format == "pdf" || isPDFData(data) {
                return try await parsePDF(
                    data: data,
                    filename: filename,
                    typeLabel: url.pathExtension.isEmpty ? "PDF" : typeLabel,
                    mimeType: "application/pdf",
                    digest: digest,
                    parserHost: parserHost
                )
            }
            if let parsed, parsed.status != "unsupported" {
                throw AttachmentPipelineError.unreadableText
            }

            guard let parserHost else { throw AttachmentPipelineError.unreadableText }
            let text = try await parseWithWebHost(
                data: data,
                filename: filename,
                mimeType: mimeType,
                parserHost: parserHost
            )
            return ChatAttachmentDraft(
                name: filename,
                typeLabel: typeLabel,
                sizeBytes: data.count,
                extractedContent: limited(text),
                isImage: false,
                extractionLabel: localized("chat.attachment.extraction.web_host", "Host parser"),
                contentDigest: digest,
                importWarning: truncationWarning(for: text)
            )
        } catch {
            if !existedBefore {
                ChatAttachmentStorage.remove(digest: digest, filename: filename)
            }
            throw error
        }
    }

    private static func parsePDF(
        data: Data,
        filename: String,
        typeLabel: String,
        mimeType: String,
        digest: String,
        parserHost: ChatAttachmentParserHost?
    ) async throws -> ChatAttachmentDraft {
        let pdfResult: (extracted: String, usedOCR: Bool, skippedOCRPages: Int, skippedPDFPages: Int, openedLocally: Bool) = await Task.detached(priority: .userInitiated) {
            guard let document = PDFDocument(data: data) else {
                return ("", false, 0, 0, false)
            }

            var sections: [String] = []
            var usedOCR = false
            var skippedOCRPages = 0
            var ocrPageCount = 0
            var extractedCharacterCount = 0

            let pageLimit = min(document.pageCount, Self.maximumPDFPages)
            for index in 0..<pageLimit {
                guard let page = document.page(at: index) else { continue }
                let selectableText = page.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                if !selectableText.isEmpty {
                    sections.append("[Page \(index + 1)]\n\(selectableText)")
                    extractedCharacterCount += selectableText.count
                    if extractedCharacterCount >= Self.maximumExtractedCharacters { break }
                    continue
                }

                guard ocrPageCount < Self.maximumOCRPages else {
                    skippedOCRPages += 1
                    continue
                }
                ocrPageCount += 1
                if let recognized = try? AppleDocumentExtraction.recognizeText(on: page), !recognized.isEmpty {
                    usedOCR = true
                    sections.append("[Page \(index + 1), OCR]\n\(recognized)")
                    extractedCharacterCount += recognized.count
                    if extractedCharacterCount >= Self.maximumExtractedCharacters { break }
                }
            }

            let skippedPDFPages = max(0, document.pageCount - pageLimit)
            return (
                extracted: sections.joined(separator: "\n\n"),
                usedOCR: usedOCR,
                skippedOCRPages: skippedOCRPages,
                skippedPDFPages: skippedPDFPages,
                openedLocally: true
            )
        }.value

        var extracted = pdfResult.extracted
        let usedOCR = pdfResult.usedOCR
        let skippedOCRPages = pdfResult.skippedOCRPages
        let skippedPDFPages = pdfResult.skippedPDFPages
        if extracted.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, let parserHost {
            do {
                extracted = try await parseWithWebHost(
                    data: data,
                    filename: filename,
                    mimeType: mimeType,
                    parserHost: parserHost
                )
                return ChatAttachmentDraft(
                    name: filename,
                    typeLabel: typeLabel,
                    sizeBytes: data.count,
                    extractedContent: limited(extracted),
                    isImage: false,
                    extractionLabel: localized("chat.attachment.extraction.web_host", "Host parser"),
                    contentDigest: digest,
                    importWarning: truncationWarning(for: extracted)
                )
            } catch {
                if !pdfResult.openedLocally {
                    throw AttachmentPipelineError.invalidPDF
                }
                throw error
            }
        }

        if !pdfResult.openedLocally {
            throw AttachmentPipelineError.invalidPDF
        }

        guard !extracted.isEmpty else { throw AttachmentPipelineError.unreadableText }
        let warning: String?
        if skippedPDFPages > 0 {
            warning = String(
                format: localized("chat.attachment.warning.pdf_page_limit", "%d PDF pages were not processed."),
                skippedPDFPages
            )
        } else if skippedOCRPages > 0 {
            warning = String(
                format: localized("chat.attachment.warning.ocr_page_limit", "%d scanned pages were not OCR-processed."),
                skippedOCRPages
            )
        } else {
            warning = truncationWarning(for: extracted)
        }

        return ChatAttachmentDraft(
            name: filename,
            typeLabel: typeLabel,
            sizeBytes: data.count,
            extractedContent: limited(extracted),
            isImage: false,
            extractionLabel: usedOCR
                ? localized("chat.attachment.extraction.pdf_ocr", "PDF text + OCR")
                : localized("chat.attachment.extraction.pdf_text", "PDF text"),
            contentDigest: digest,
            importWarning: warning
        )
    }

    nonisolated private static func isPDFData(_ data: Data) -> Bool {
        data.starts(with: Data("%PDF-".utf8))
    }

    private static func readData(from url: URL) async throws -> Data {
        try await Task.detached(priority: .userInitiated) {
            try Data(contentsOf: url)
        }.value
    }

    private static func parseWithWebHost(
        data: Data,
        filename: String,
        mimeType: String,
        parserHost: ChatAttachmentParserHost
    ) async throws -> String {
        guard data.count <= maximumWebHostFileBytes else {
            throw AttachmentPipelineError.webHostFileTooLarge(maximumWebHostFileBytes)
        }
        return try await WebAgentProvider.parseDocumentAttachment(
            baseURL: parserHost.baseURL,
            token: parserHost.token,
            filename: filename,
            mimeType: mimeType,
            base64Data: data.base64EncodedString(),
            pinnedCertificateSHA256: parserHost.pinnedCertificateSHA256
        )
    }

    nonisolated private static let universalImageMimeTypes: Set<String> = [
        "image/jpeg",
        "image/png",
        "image/gif",
        "image/webp",
    ]

    nonisolated static func normalizedImagePayload(data: Data, contentType: UTType?) throws -> (data: Data, mimeType: String) {
        let originalMimeType = (contentType?.preferredMIMEType ?? "image/jpeg").lowercased()
        guard let image = UIImage(data: data) else {
            throw AttachmentPipelineError.imageNormalizationFailed
        }
        if data.count <= 4 * 1024 * 1024 && universalImageMimeTypes.contains(originalMimeType) {
            return (data, originalMimeType)
        }

        let longestSide = max(image.size.width, image.size.height)
        let scale = min(1, 2_048 / max(longestSide, 1))
        let targetSize = CGSize(width: image.size.width * scale, height: image.size.height * scale)
        let renderer = UIGraphicsImageRenderer(size: targetSize)
        let normalized = renderer.image { _ in
            image.draw(in: CGRect(origin: .zero, size: targetSize))
        }
        guard let jpeg = normalized.jpegData(compressionQuality: 0.82) else {
            throw AttachmentPipelineError.imageNormalizationFailed
        }
        return (jpeg, "image/jpeg")
    }

    private static func limited(_ text: String) -> String {
        String(text.prefix(maximumExtractedCharacters))
    }

    private static func truncationWarning(for text: String, partial: Bool = false) -> String? {
        guard partial || text.count > maximumExtractedCharacters else { return nil }
        return localized(
            "chat.attachment.warning.text_truncated",
            "The extracted text was shortened to fit the conversation context."
        )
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
        let destination = try destinationURL(
            digest: digest,
            filename: filename,
            createDirectory: true
        )
        if !FileManager.default.fileExists(atPath: destination.path) {
            try data.write(to: destination, options: .atomic)
        }
        scheduleBackgroundPruneIfNeeded()
        return destination
    }

    private static func scheduleBackgroundPruneIfNeeded() {
        let now = Date()
        cleanupLock.lock()
        let shouldRun = lastScheduledPruneAt.map { now.timeIntervalSince($0) >= 600 } ?? true
        if shouldRun {
            lastScheduledPruneAt = now
        }
        cleanupLock.unlock()
        guard shouldRun else { return }
        cleanupQueue.async {
            pruneCache()
        }
    }

    /// Prunes stale attachment cache entries older than `maxAge` and enforces `maxTotalBytes`
    /// by evicting the oldest files first, removing any empty digest directories left behind.
    @discardableResult
    static func pruneCache(
        maxTotalBytes: Int = defaultMaxCacheBytes,
        maxAge: TimeInterval = defaultMaxAgeSeconds,
        now: Date = Date(),
        rootDirectory: URL? = nil
    ) -> Int {
        let fileManager = FileManager.default
        let cacheRoot: URL
        if let rootDirectory {
            cacheRoot = rootDirectory
        } else {
            guard let supportURL = try? fileManager.url(
                for: .applicationSupportDirectory,
                in: .userDomainMask,
                appropriateFor: nil,
                create: false
            ) else {
                return 0
            }
            cacheRoot = supportURL.appendingPathComponent("ChatAttachments", isDirectory: true)
        }
        guard fileManager.fileExists(atPath: cacheRoot.path) else { return 0 }

        struct Entry {
            let url: URL
            let modifiedAt: Date
            let size: Int
        }

        let keys: Set<URLResourceKey> = [.isRegularFileKey, .contentModificationDateKey, .fileSizeKey]
        guard let enumerator = fileManager.enumerator(
            at: cacheRoot,
            includingPropertiesForKeys: Array(keys),
            options: [.skipsHiddenFiles]
        ) else {
            return 0
        }

        var remaining: [Entry] = []
        var removedCount = 0
        let cutoff = now.addingTimeInterval(-maxAge)

        for case let fileURL as URL in enumerator {
            guard let values = try? fileURL.resourceValues(forKeys: keys),
                  values.isRegularFile == true else {
                continue
            }
            let modifiedAt = values.contentModificationDate ?? Date.distantPast
            let size = values.fileSize ?? 0
            if modifiedAt < cutoff {
                if (try? fileManager.removeItem(at: fileURL)) != nil {
                    removedCount += 1
                }
            } else {
                remaining.append(Entry(url: fileURL, modifiedAt: modifiedAt, size: size))
            }
        }

        var totalBytes = remaining.reduce(0) { $0 + $1.size }
        if totalBytes > maxTotalBytes {
            let oldestFirst = remaining.sorted { $0.modifiedAt < $1.modifiedAt }
            for entry in oldestFirst {
                guard totalBytes > maxTotalBytes else { break }
                if (try? fileManager.removeItem(at: entry.url)) != nil {
                    totalBytes -= entry.size
                    removedCount += 1
                }
            }
        }

        if let subdirs = try? fileManager.contentsOfDirectory(
            at: cacheRoot,
            includingPropertiesForKeys: [.isDirectoryKey],
            options: [.skipsHiddenFiles]
        ) {
            for dir in subdirs {
                let isDir = (try? dir.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) == true
                guard isDir else { continue }
                if let contents = try? fileManager.contentsOfDirectory(atPath: dir.path), contents.isEmpty {
                    try? fileManager.removeItem(at: dir)
                }
            }
        }

        return removedCount
    }

    static func existingURL(digest: String, filename: String) -> URL? {
        guard let destination = try? destinationURL(
            digest: digest,
            filename: filename,
            createDirectory: false
        ), FileManager.default.fileExists(atPath: destination.path) else {
            return nil
        }
        return destination
    }

    static func remove(digest: String, filename: String) {
        guard let destination = try? destinationURL(
            digest: digest,
            filename: filename,
            createDirectory: false
        ) else {
            return
        }
        let fileManager = FileManager.default
        try? fileManager.removeItem(at: destination)
        let parentDir = destination.deletingLastPathComponent()
        if let contents = try? fileManager.contentsOfDirectory(atPath: parentDir.path), contents.isEmpty {
            try? fileManager.removeItem(at: parentDir)
        }
    }

    private static func destinationURL(
        digest: String,
        filename: String,
        createDirectory: Bool
    ) throws -> URL {
        let fileManager = FileManager.default
        let supportURL = try fileManager.url(
            for: .applicationSupportDirectory,
            in: .userDomainMask,
            appropriateFor: nil,
            create: createDirectory
        )
        let directory = supportURL
            .appendingPathComponent("ChatAttachments", isDirectory: true)
            .appendingPathComponent(digest, isDirectory: true)
        if createDirectory {
            try fileManager.createDirectory(at: directory, withIntermediateDirectories: true)
        }
        let trimmed = filename.trimmingCharacters(in: .whitespacesAndNewlines)
        let safeFilename = trimmed.isEmpty
            ? "Attachment"
            : URL(fileURLWithPath: trimmed).lastPathComponent
        return directory.appendingPathComponent(safeFilename, isDirectory: false)
    }
}

private enum AttachmentPipelineError: LocalizedError {
    case notARegularFile
    case fileTooLarge(Int)
    case webHostFileTooLarge(Int)
    case invalidPDF
    case unreadableText
    case imageNormalizationFailed

    var errorDescription: String? {
        switch self {
        case .notARegularFile:
            return NSLocalizedString(
                "chat.attachment.error.not_regular",
                value: "The selected item is not a regular file.",
                comment: "Attachment is not a regular file"
            )
        case let .fileTooLarge(maximumBytes):
            let format = NSLocalizedString(
                "chat.attachment.error.file_too_large_format",
                value: "The file exceeds the %d MB attachment limit.",
                comment: "Attachment file size limit"
            )
            return String(format: format, locale: Locale.current, maximumBytes / 1024 / 1024)
        case let .webHostFileTooLarge(maximumBytes):
            let format = NSLocalizedString(
                "chat.attachment.error.web_host_file_too_large_format",
                value: "The file exceeds the %d MB host parsing limit, but local parsing may still be available.",
                comment: "Host attachment parser size limit"
            )
            return String(format: format, locale: Locale.current, maximumBytes / 1024 / 1024)
        case .invalidPDF:
            return NSLocalizedString("chat.attachment.error.invalid_pdf", value: "The PDF could not be opened.", comment: "Invalid PDF attachment")
        case .unreadableText:
            return NSLocalizedString("chat.attachment.error.unreadable_text", value: "The file does not contain readable text.", comment: "Unreadable text attachment")
        case .imageNormalizationFailed:
            return NSLocalizedString("chat.attachment.error.image_normalization_failed", value: "The image could not be prepared for upload.", comment: "Image attachment normalization failed")
        }
    }
}

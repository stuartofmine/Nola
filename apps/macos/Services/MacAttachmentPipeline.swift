// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Extracts local document content for macOS chat using the shared 30 MB transport contract.

import AppKit
import Foundation
import PDFKit
import UniformTypeIdentifiers
import os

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

enum MacAttachmentPipelineError: LocalizedError {
    case unavailable
    case tooLarge(Int64)
    case unreadable
    case unsupported(String)
    case extractionFailed(String)

    var errorDescription: String? {
        switch self {
        case .unavailable:
            return String(localized: "The selected file is no longer available.")
        case .tooLarge(let bytes):
            return String(
                format: String(localized: "The file is too large to import (%@)."),
                ByteCountFormatter.string(fromByteCount: bytes, countStyle: .file)
            )
        case .unreadable:
            return String(localized: "The selected file could not be read.")
        case .unsupported(let type):
            return String(
                format: String(localized: "Text extraction is not available for %@."),
                type
            )
        case .extractionFailed(let detail): return detail
        }
    }
}

actor MacAttachmentPipeline {
    static let shared = MacAttachmentPipeline()

    private let maxFileBytes: Int64 = 30 * 1_024 * 1_024
    private let maxExtractedCharacters = 300_000
    private let maxPDFPages = 500
    private let maxPDFOCRPages = 12

    func extract(_ url: URL) async throws -> MacAttachmentExtraction {
        let accessing = url.startAccessingSecurityScopedResource()
        defer { if accessing { url.stopAccessingSecurityScopedResource() } }

        let values = try url.resourceValues(forKeys: [.isRegularFileKey, .fileSizeKey])
        guard values.isRegularFile == true else { throw MacAttachmentPipelineError.unavailable }
        let byteCount = Int64(values.fileSize ?? 0)
        guard byteCount <= maxFileBytes else { throw MacAttachmentPipelineError.tooLarge(byteCount) }

        let ext = url.pathExtension.lowercased()
        let type = UTType(filenameExtension: ext)
        if type?.conforms(to: .image) == true {
            guard NSImage(contentsOf: url) != nil else { throw MacAttachmentPipelineError.unreadable }
            return MacAttachmentExtraction(text: "", method: "Image", byteCount: byteCount)
        }

        let data = try Data(contentsOf: url, options: .mappedIfSafe)
        let parsed = AppleDocumentExtraction.parse(
            data, name: url.lastPathComponent, mime: type?.preferredMIMEType ?? ""
        )
        try Task.checkCancellation()
        let extracted: (text: String, method: String)
        if let parsed, parsed.extracted, !(parsed.format == "pdf" && parsed.truncated) {
            extracted = (parsed.text, parsed.format)
        } else if parsed?.format == "pdf" || ext == "pdf" {
            extracted = try await extractPDF(url)
        } else if ["rtfd", "doc", "rtf"].contains(ext) {
            extracted = (try await extractAttributedDocument(url, extension: ext), ext)
        } else if parsed?.status == "unsupported" {
            throw MacAttachmentPipelineError.unsupported(ext.isEmpty ? type?.localizedDescription ?? "" : ext.uppercased())
        } else {
            throw MacAttachmentPipelineError.unreadable
        }
        guard !extracted.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw MacAttachmentPipelineError.unreadable
        }
        return MacAttachmentExtraction(
            text: String(extracted.text.prefix(maxExtractedCharacters)),
            method: extracted.method,
            byteCount: byteCount
        )
    }

    private func extractPDF(_ url: URL) async throws -> (text: String, method: String) {
        guard let document = PDFDocument(url: url) else { throw MacAttachmentPipelineError.unreadable }
        var pages: [String] = []
        var characters = 0
        var ocrPages = 0
        let pageLimit = min(document.pageCount, maxPDFPages)
        for index in 0..<pageLimit {
            try Task.checkCancellation()
            guard let pdfPage = document.page(at: index) else { continue }
            var text = pdfPage.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            var usedOCR = false
            if text.isEmpty, ocrPages < maxPDFOCRPages {
                ocrPages += 1
                text = (try? AppleDocumentExtraction.recognizeText(on: pdfPage)) ?? ""
                usedOCR = !text.isEmpty
            }
            guard !text.isEmpty else { continue }
            let page = "[Page \(index + 1)\(usedOCR ? ", OCR" : "")]\n\(text)"
            pages.append(page)
            characters += page.count
            if characters >= maxExtractedCharacters { break }
        }
        let wasPageLimited = document.pageCount > pageLimit
        let method = ocrPages > 0
            ? (wasPageLimited ? "PDF text + OCR (first \(pageLimit) pages)" : "PDF text + OCR")
            : (wasPageLimited ? "PDF text (first \(pageLimit) pages)" : "PDF text")
        return (pages.joined(separator: "\n\n"), method)
    }

    private func extractAttributedDocument(_ url: URL, extension ext: String) async throws -> String {
        // Convert RTF/RTFD/ODT/DOC out-of-process with /usr/bin/textutil so
        // AppKit document parsing never blocks @MainActor.
        let result = try await Self.runSubprocess(
            "/usr/bin/textutil",
            arguments: ["-convert", "txt", "-stdout", url.path],
            captureStdout: true,
            maxStdoutBytes: maxExtractedCharacters * 4
        )
        if result.status == 0,
           let text = decodeTextData(result.stdout),
           !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return text
        }
        if ext == "rtf",
           let data = try? Data(contentsOf: url, options: [.mappedIfSafe]),
           let attributed = try? NSAttributedString(
               data: data,
               options: [.documentType: NSAttributedString.DocumentType.rtf],
               documentAttributes: nil
           ) {
            return attributed.string
        }
        if !result.stderr.isEmpty {
            throw MacAttachmentPipelineError.extractionFailed(result.stderr)
        }
        throw MacAttachmentPipelineError.unreadable
    }

    private func decodeTextData(_ data: Data) -> String? {
        for encoding in [String.Encoding.utf8, .utf16, .utf16LittleEndian, .utf16BigEndian, .isoLatin1] {
            if let text = String(data: data, encoding: encoding), !text.isEmpty { return text }
        }
        return nil
    }

    nonisolated static func runSubprocess(
        _ executablePath: String,
        arguments: [String],
        captureStdout: Bool = false,
        maxStdoutBytes: Int = 1_200_000,
        maxStderrBytes: Int = 65_536
    ) async throws -> (status: Int32, stdout: Data, stderr: String) {
        final class BoundedPipeAccumulator: @unchecked Sendable {
            private let lock = NSLock()
            private var buffer = Data()
            private let limit: Int

            init(limit: Int) { self.limit = max(0, limit) }

            func append(_ chunk: Data) {
                guard !chunk.isEmpty else { return }
                lock.lock()
                let remaining = limit - buffer.count
                if remaining > 0 {
                    buffer.append(chunk.prefix(remaining))
                }
                lock.unlock()
            }

            func snapshot() -> Data {
                lock.lock()
                defer { lock.unlock() }
                return buffer
            }
        }

        let process = Process()
        process.executableURL = URL(fileURLWithPath: executablePath)
        process.arguments = arguments

        let stdoutPipe = captureStdout ? Pipe() : nil
        let errorPipe = Pipe()
        process.standardOutput = stdoutPipe ?? FileHandle.nullDevice
        process.standardError = errorPipe

        let stdoutAccumulator = BoundedPipeAccumulator(limit: maxStdoutBytes)
        let stderrAccumulator = BoundedPipeAccumulator(limit: maxStderrBytes)
        let pipesDrained = DispatchGroup()

        let status: Int32 = try await withTaskCancellationHandler {
            try await withCheckedThrowingContinuation { continuation in
                let didResume = OSAllocatedUnfairLock(initialState: false)
                let resumeOnce: @Sendable (Result<Int32, Error>) -> Void = { result in
                    let shouldResume = didResume.withLock { resumed in
                        guard !resumed else { return false }
                        resumed = true
                        return true
                    }
                    guard shouldResume else { return }
                    continuation.resume(with: result)
                }

                pipesDrained.enter()
                if stdoutPipe != nil { pipesDrained.enter() }

                process.terminationHandler = { finished in
                    let exitCode = finished.terminationStatus
                    pipesDrained.notify(queue: DispatchQueue.global(qos: .utility)) {
                        resumeOnce(.success(exitCode))
                    }
                }

                do {
                    try process.run()
                    try? errorPipe.fileHandleForWriting.close()
                    try? stdoutPipe?.fileHandleForWriting.close()

                    let stderrReader = errorPipe.fileHandleForReading
                    DispatchQueue.global(qos: .utility).async {
                        defer {
                            try? stderrReader.close()
                            pipesDrained.leave()
                        }
                        while true {
                            let chunk = stderrReader.availableData
                            if chunk.isEmpty { break }
                            stderrAccumulator.append(chunk)
                        }
                    }

                    if let stdoutReader = stdoutPipe?.fileHandleForReading {
                        DispatchQueue.global(qos: .utility).async {
                            defer {
                                try? stdoutReader.close()
                                pipesDrained.leave()
                            }
                            while true {
                                let chunk = stdoutReader.availableData
                                if chunk.isEmpty { break }
                                stdoutAccumulator.append(chunk)
                            }
                        }
                    }
                } catch {
                    try? errorPipe.fileHandleForWriting.close()
                    try? errorPipe.fileHandleForReading.close()
                    try? stdoutPipe?.fileHandleForWriting.close()
                    try? stdoutPipe?.fileHandleForReading.close()
                    pipesDrained.leave()
                    if stdoutPipe != nil { pipesDrained.leave() }
                    resumeOnce(.failure(error))
                }
            }
        } onCancel: {
            if process.isRunning { process.terminate() }
        }

        let stderrText = String(decoding: stderrAccumulator.snapshot(), as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)
        return (status, stdoutAccumulator.snapshot(), stderrText)
    }
}

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Extracts local document content for macOS chat using the shared 30 MB transport contract.

import AppKit
import Foundation
import PDFKit
import UniformTypeIdentifiers
import Vision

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
        let extracted: (text: String, method: String)
        switch ext {
        case "pdf": extracted = try await extractPDF(url)
        case "docx", "pptx", "xlsx": extracted = (try await extractOfficeArchive(url, extension: ext), "Office Open XML")
        case "html", "htm": extracted = (try extractHTMLDocument(url), "HTML document")
        case "rtf", "rtfd", "odt", "doc": extracted = (try await extractAttributedDocument(url, extension: ext), "Attributed document")
        case "txt", "md", "markdown", "csv", "tsv", "json", "jsonl", "xml", "yaml", "yml",
             "swift", "m", "mm", "h", "hpp", "c", "cc", "cpp", "rs", "go", "kt", "kts",
             "java", "js", "jsx", "ts", "tsx", "py", "rb", "php", "sh", "zsh", "fish",
             "css", "scss", "less", "sql", "toml", "ini", "log":
            extracted = (try extractPlainText(url), "Text")
        case "png", "jpg", "jpeg", "heic", "heif", "gif", "webp", "tiff", "bmp":
            guard NSImage(contentsOf: url) != nil else { throw MacAttachmentPipelineError.unreadable }
            return MacAttachmentExtraction(text: "", method: "Image", byteCount: byteCount)
        default:
            if let type = UTType(filenameExtension: ext), type.conforms(to: .text) {
                extracted = (try extractPlainText(url), "Text")
            } else {
                throw MacAttachmentPipelineError.unsupported(ext.isEmpty ? "this file type" : ext.uppercased())
            }
        }

        let normalized = normalize(extracted.text)
        guard !normalized.isEmpty else { throw MacAttachmentPipelineError.unreadable }
        return MacAttachmentExtraction(
            text: String(normalized.prefix(maxExtractedCharacters)),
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
            guard let pdfPage = document.page(at: index) else { continue }
            var text = pdfPage.string?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
            var usedOCR = false
            if text.isEmpty, ocrPages < maxPDFOCRPages {
                ocrPages += 1
                text = (try? recognizeText(on: pdfPage)) ?? ""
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

    private func recognizeText(on page: PDFPage) throws -> String {
        let image = page.thumbnail(of: NSSize(width: 1_600, height: 2_200), for: .mediaBox)
        guard let data = image.tiffRepresentation,
              let bitmap = NSBitmapImageRep(data: data),
              let cgImage = bitmap.cgImage else { return "" }
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        request.usesLanguageCorrection = true
        request.automaticallyDetectsLanguage = true
        let handler = VNImageRequestHandler(cgImage: cgImage, options: [:])
        try handler.perform([request])
        return request.results?
            .compactMap { $0.topCandidates(1).first?.string }
            .joined(separator: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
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

    private func extractHTMLDocument(_ url: URL) throws -> String {
        let raw = try extractPlainText(url)
        // Strip script/style/noscript blocks and comments off @MainActor without
        // invoking WebKit or triggering external subresource fetches.
        var stripped = raw
            .replacingOccurrences(of: #"(?is)<!--.*?-->"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"(?is)<(script|style|noscript)\b[^>]*>.*?</\1>"#, with: "\n", options: .regularExpression)
            .replacingOccurrences(of: #"(?i)<br\s*/?>"#, with: "\n", options: .regularExpression)
            .replacingOccurrences(of: #"(?i)</(?:p|div|li|tr|h[1-6]|section|article|blockquote|pre|header|footer|aside|main)>"#, with: "\n", options: .regularExpression)
            .replacingOccurrences(of: #"(?s)<[^>]+>"#, with: " ", options: .regularExpression)
        stripped = decodeHTMLEntities(stripped)
        return stripped
    }

    private func decodeHTMLEntities(_ text: String) -> String {
        var result = text
            .replacingOccurrences(of: "&nbsp;", with: " ")
            .replacingOccurrences(of: "&amp;", with: "&")
            .replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">")
            .replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&apos;", with: "'")
            .replacingOccurrences(of: "&#39;", with: "'")
        guard result.contains("&#"),
              let regex = try? NSRegularExpression(pattern: #"&#(?:x([0-9a-fA-F]+)|([0-9]+));"#) else {
            return result
        }
        let nsRange = NSRange(result.startIndex..<result.endIndex, in: result)
        let matches = regex.matches(in: result, range: nsRange)
        for match in matches.reversed() {
            guard let fullRange = Range(match.range, in: result) else { continue }
            let codePoint: UInt32?
            if match.range(at: 1).location != NSNotFound,
               let hexRange = Range(match.range(at: 1), in: result) {
                codePoint = UInt32(result[hexRange], radix: 16)
            } else if match.range(at: 2).location != NSNotFound,
                      let decRange = Range(match.range(at: 2), in: result) {
                codePoint = UInt32(result[decRange], radix: 10)
            } else {
                codePoint = nil
            }
            if let codePoint, let scalar = UnicodeScalar(codePoint) {
                result.replaceSubrange(fullRange, with: String(scalar))
            }
        }
        return result
    }

    private func decodeTextData(_ data: Data) -> String? {
        for encoding in [String.Encoding.utf8, .utf16, .utf16LittleEndian, .utf16BigEndian, .isoLatin1] {
            if let text = String(data: data, encoding: encoding), !text.isEmpty { return text }
        }
        return nil
    }

    private func extractPlainText(_ url: URL) throws -> String {
        let data = try Data(contentsOf: url, options: [.mappedIfSafe])
        if let text = decodeTextData(data) { return text }
        throw MacAttachmentPipelineError.unreadable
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
                let resumeLock = NSLock()
                var didResume = false
                let resumeOnce: @Sendable (Result<Int32, Error>) -> Void = { result in
                    resumeLock.lock()
                    let shouldResume = !didResume
                    didResume = true
                    resumeLock.unlock()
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

    private func extractOfficeArchive(_ url: URL, extension ext: String) async throws -> String {
        let directory = FileManager.default.temporaryDirectory
            .appendingPathComponent("nola-office-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }

        let result = try await Self.runSubprocess(
            "/usr/bin/ditto",
            arguments: ["-x", "-k", url.path, directory.path]
        )
        guard result.status == 0 else {
            throw MacAttachmentPipelineError.extractionFailed(
                result.stderr.isEmpty ? "The Office document could not be expanded." : result.stderr
            )
        }

        let files: [URL]
        switch ext {
        case "docx":
            let wordDirectory = directory.appendingPathComponent("word", isDirectory: true)
            let supplemental = ["footnotes.xml", "endnotes.xml"]
                .map { wordDirectory.appendingPathComponent($0) }
                .filter { FileManager.default.fileExists(atPath: $0.path) }
            files = officeFiles(in: wordDirectory, prefix: "header")
                + [wordDirectory.appendingPathComponent("document.xml")]
                + supplemental
                + officeFiles(in: wordDirectory, prefix: "footer")
        case "pptx": files = officeFiles(in: directory.appendingPathComponent("ppt/slides"), prefix: "slide")
        case "xlsx":
            files = [directory.appendingPathComponent("xl/sharedStrings.xml")]
                + officeFiles(in: directory.appendingPathComponent("xl/worksheets"), prefix: "sheet")
        default: files = []
        }

        var output: [String] = []
        var characters = 0
        for fileURL in files {
            guard let data = try? Data(contentsOf: fileURL),
                  let xml = String(data: data, encoding: .utf8) else { continue }
            let text = xmlText(xml)
            if !text.isEmpty {
                output.append(text)
                characters += text.count
            }
            if characters >= maxExtractedCharacters { break }
        }
        return output.joined(separator: "\n\n")
    }

    private func officeFiles(in directory: URL, prefix: String) -> [URL] {
        guard let files = try? FileManager.default.contentsOfDirectory(
            at: directory,
            includingPropertiesForKeys: nil,
            options: [.skipsHiddenFiles]
        ) else { return [] }
        return files
            .filter { $0.lastPathComponent.hasPrefix(prefix) && $0.pathExtension == "xml" }
            .sorted { $0.lastPathComponent.localizedStandardCompare($1.lastPathComponent) == .orderedAscending }
    }

    private func xmlText(_ xml: String) -> String {
        xml
            .replacingOccurrences(of: #"<w:tab\s*/>"#, with: "\t", options: .regularExpression)
            .replacingOccurrences(of: #"</(?:w:p|a:p|row|si|c)>"#, with: "\n", options: .regularExpression)
            .replacingOccurrences(of: #"<[^>]+>"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: "&amp;", with: "&")
            .replacingOccurrences(of: "&lt;", with: "<")
            .replacingOccurrences(of: "&gt;", with: ">")
            .replacingOccurrences(of: "&quot;", with: "\"")
            .replacingOccurrences(of: "&apos;", with: "'")
    }

    private func normalize(_ text: String) -> String {
        text
            .replacingOccurrences(of: "\u{0000}", with: "")
            .replacingOccurrences(of: #"[ \t]+"#, with: " ", options: .regularExpression)
            .replacingOccurrences(of: #"\n{3,}"#, with: "\n\n", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

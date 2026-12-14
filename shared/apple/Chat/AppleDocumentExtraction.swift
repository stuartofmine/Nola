// SPDX-License-Identifier: Apache-2.0
// The document is borrowed by Core for this call only. No base64 copy or database access.
import Foundation
import PDFKit
import Vision
#if canImport(NolaCore)
import NolaCore
#endif

nonisolated struct AppleDocumentExtraction: Decodable, Sendable {
    let format: String
    let status: String
    let text: String
    let extracted: Bool
    let truncated: Bool

    static func parse(_ data: Data, name: String, mime: String) -> Self? {
        #if canImport(NolaCore)
        guard !data.isEmpty,
              let meta = try? JSONEncoder().encode(["name": name, "mime": mime]) else { return nil }
        let result = meta.withUnsafeBytes { metadata in
            data.withUnsafeBytes { bytes in
                nola_core_extract_document_json(
                    metadata.bindMemory(to: UInt8.self).baseAddress, metadata.count,
                    bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count
                )
            }
        }
        guard let result else { return nil }
        defer { nola_core_free_c_string(result) }
        return try? JSONDecoder().decode(Self.self, from: Data(bytes: result, count: strlen(result)))
        #else
        return nil
        #endif
    }

    // Render once against white, independent of display scale, appearance or
    // PDFKit's thumbnail cache. Release each page before starting the next one.
    static func recognizeText(on page: PDFPage) throws -> String {
        try autoreleasepool {
            guard let ref = page.pageRef else { return "" }
            var size = ref.getBoxRect(.mediaBox).standardized.size
            if ref.rotationAngle % 180 != 0 { size = CGSize(width: size.height, height: size.width) }
            guard size.width.isFinite, size.height.isFinite, size.width > 0, size.height > 0 else { return "" }
            let longest = max(size.width, size.height)
            let width = max(1, Int(size.width / longest * 2200))
            let height = max(1, Int(size.height / longest * 2200))
            guard let context = CGContext(
                data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
            ) else { return "" }
            let bounds = CGRect(x: 0, y: 0, width: width, height: height)
            context.setFillColor(gray: 1, alpha: 1)
            context.fill(bounds)
            context.concatenate(ref.getDrawingTransform(.mediaBox, rect: bounds, rotate: 0, preserveAspectRatio: true))
            context.drawPDFPage(ref)
            guard let image = context.makeImage() else { return "" }
            // Keep multilingual recognition ahead of the less precise fast pass.
            var requests = [VNRecognizeTextRequest(), VNRecognizeTextRequest()]
            requests[0].recognitionLevel = .accurate
            requests[1].recognitionLevel = .fast
            for request in requests { request.automaticallyDetectsLanguage = true }
            #if os(macOS)
            // Vision's default model can fail to compile on consecutive scans
            // (e5rtError 13). Prefer the bilingual model on Chinese systems,
            // retaining the default recognizer if the first pass fails.
            let bilingualRevision = 2
            if Locale.preferredLanguages.first?.hasPrefix("zh") == true,
               VNRecognizeTextRequest.supportedRevisions.contains(bilingualRevision) {
                let bilingual = VNRecognizeTextRequest()
                bilingual.revision = bilingualRevision
                bilingual.recognitionLevel = .accurate
                bilingual.recognitionLanguages = ["zh-Hans", "en-US", "zh-Hant"]
                requests.insert(bilingual, at: 0)
            }
            #endif
            for request in requests {
                try Task.checkCancellation()
                request.usesLanguageCorrection = true
                do {
                    try VNImageRequestHandler(cgImage: image, options: [:]).perform([request])
                } catch {
                    if request.recognitionLevel == .fast { throw error }
                    continue
                }
                let text = request.results?.compactMap { $0.topCandidates(1).first?.string }
                    .joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                if !text.isEmpty && !text.contains("\u{FFFF}") { return text }
            }
            return ""
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Renders completed assistant Markdown with native typography and desktop code blocks.

import AppKit
import BeautifulMermaid
import SwiftUI
import SwiftMath

enum MacMarkdownTypography {
    static let bodySize: CGFloat = 16
    static let lineSpacing: CGFloat = 6
    static let blockSpacing: CGFloat = 14
    static let listItemSpacing: CGFloat = 8
    static let inlineCodeSize: CGFloat = 14.5
    static let secondaryBodySize: CGFloat = 15
    static func headingSize(_ level: Int) -> CGFloat {
        switch level {
        case 1: return 24
        case 2: return 21
        case 3: return 18
        default: return bodySize
        }
    }
}

@MainActor
enum MacMarkdownTableLayout {
    private final class Entry {
        let widths: [CGFloat]
        init(_ widths: [CGFloat]) { self.widths = widths }
    }

    private static let cache: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 512
        return cache
    }()

    /// Intrinsic, bounded columns; wide tables scroll instead of compressing
    /// to the chat viewport. Widths depend on content, never on scroll offset.
    static func columnWidths(headers: [String], rows: [[String]], maxColumnWidth: CGFloat = 380) -> [CGFloat] {
        var cacheKeyParts: [String] = ["\(Int(maxColumnWidth)):\(headers.count):\(rows.count)"]
        cacheKeyParts.append(contentsOf: headers)
        for row in rows {
            cacheKeyParts.append("\u{1E}")
            cacheKeyParts.append(contentsOf: row)
        }
        let rawKey = cacheKeyParts.joined(separator: "\u{1F}")
        let key: NSString? = rawKey.utf8.count <= 65_536 ? rawKey as NSString : nil
        if let key, let cached = cache.object(forKey: key) {
            return cached.widths
        }

        let widths: [CGFloat] = headers.indices.map { index in
            let values = [headers[index]] + rows.compactMap { row in
                row.indices.contains(index) ? row[index] : nil
            }
            let extent = values.map { value in
                MacMarkdownInlinePreprocessor.plainTextForWidthMeasurement(value)
                    .split(separator: "\n", omittingEmptySubsequences: false)
                    .map { line in
                        line.unicodeScalars.reduce(CGFloat.zero) { width, scalar in
                            width + (scalar.isASCII ? 7.5 : 13.5)
                        }
                    }.max() ?? 0
            }.max() ?? 0
            return min(maxColumnWidth, max(extent <= 28 ? 72 : 148, extent + 26))
        }
        if let key {
            cache.setObject(Entry(widths), forKey: key)
        }
        return widths
    }
}

/// Explicit full-response selection uses one native text storage, so selection
/// can cross semantic paragraphs, tables and code blocks without changing the
/// chat renderer or its layout at completion.
struct MacSelectableResponseText: NSViewRepresentable {
    let text: String

    func makeNSView(context: Context) -> NSScrollView {
        let scroll = NSScrollView()
        scroll.hasVerticalScroller = true
        scroll.drawsBackground = false
        let initialBounds = scroll.contentView.bounds.width > 0
            ? scroll.contentView.bounds
            : NSRect(x: 0, y: 0, width: 480, height: 240)
        let view = MacResponseSelectionTextView(frame: initialBounds)
        view.drawsBackground = false
        view.isVerticallyResizable = true
        view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.textContainer?.widthTracksTextView = true
        view.isEditable = false
        view.isSelectable = true
        view.isRichText = false
        view.font = .systemFont(ofSize: 14)
        view.textColor = .labelColor
        view.appearance = context.environment.colorScheme == .dark
            ? NSAppearance(named: .darkAqua)
            : NSAppearance(named: .aqua)
        view.textContainerInset = NSSize(width: 12, height: 12)
        view.string = text
        scroll.documentView = view
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        let targetAppearance = context.environment.colorScheme == .dark
            ? NSAppearance(named: .darkAqua)
            : NSAppearance(named: .aqua)
        if view.appearance?.name != targetAppearance?.name {
            view.appearance = targetAppearance
        }
        view.textColor = .labelColor
        if view.string != text {
            view.string = text
        }
    }
}

final class MacResponseSelectionTextView: NSTextView {
    override var writablePasteboardTypes: [NSPasteboard.PasteboardType] { [.string] }

    override func writeSelection(to pasteboard: NSPasteboard, type: NSPasteboard.PasteboardType) -> Bool {
        guard type == .string else { return super.writeSelection(to: pasteboard, type: type) }
        let range = selectedRange()
        let source = string as NSString
        guard range.location != NSNotFound, range.length > 0, NSMaxRange(range) <= source.length else { return false }
        return pasteboard.setString(source.substring(with: range), forType: .string)
    }
}

/// Shares immutable inline parsing, not transcript ownership or appearance.
/// Eviction only causes reparsing; text and layout never depend on a cache hit.
@MainActor
enum MacInlineMarkdownCache {
    enum Mode: Int {
        case literal, streaming, document
    }

    private final class Entry {
        let value: AttributedString
        init(_ value: AttributedString) { self.value = value }
    }

    private static let entries: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 4096
        cache.totalCostLimit = 16 * 1_024 * 1_024
        return cache
    }()

    private final class ContentEntry {
        let value: MacInlineMarkdownContent
        init(_ value: MacInlineMarkdownContent) { self.value = value }
    }

    private static let contentEntries: NSCache<NSString, ContentEntry> = {
        let cache = NSCache<NSString, ContentEntry>()
        cache.countLimit = 4096
        cache.totalCostLimit = 16 * 1_024 * 1_024
        return cache
    }()

    static func parse(_ source: String, mode: Mode) -> AttributedString {
        let bytes = source.utf8.count
        // Large individual blocks and mutable streaming tails must not displace the reusable phrase cache.
        let key: NSString? = (mode != .streaming && bytes <= 32_768)
            ? "\(mode.rawValue):\(source)" as NSString : nil
        if let key, let entry = entries.object(forKey: key) { return entry.value }

        var markdown = MacMarkdownFileLinkifier.linkify(MacMarkdownMath.lineBreaks(source))
        switch mode {
        case .literal:
            break
        case .streaming:
            markdown = MacMarkdownInlinePreprocessor.prepare(
                markdown, repairingIncompleteSyntax: true
            )
        case .document:
            markdown = MacMarkdownInlinePreprocessor.prepare(
                MacMarkdownParser.preservingSoftBreaks(in: markdown),
                repairingIncompleteSyntax: false
            )
        }
        var value = (try? AttributedString(
            markdown: markdown,
            options: .init(
                interpretedSyntax: .inlineOnlyPreservingWhitespace,
                failurePolicy: .returnPartiallyParsedIfPossible
            )
        )) ?? AttributedString(source)
        value = MacMarkdownInlinePreprocessor.repairUnparsedStrongEmphasis(value, source: markdown)
        for run in Array(value.runs) where run.inlinePresentationIntent?.contains(.code) == true {
            value[run.range].font = .system(size: MacMarkdownTypography.inlineCodeSize, design: .monospaced)
        }
        value = AppleInlineReferenceStyle.applying(to: value, color: Color("NolaTextSecondary"))
        if let key {
            entries.setObject(
                Entry(value), forKey: key,
                cost: bytes * 2 + markdown.utf8.count * 2 + value.runs.count * 256
            )
        }
        return value
    }

    private final class RenderedMath: @unchecked Sendable {
        let image: NSImage
        let baselineOffset: CGFloat
        init(image: NSImage, baselineOffset: CGFloat) {
            self.image = image
            self.baselineOffset = baselineOffset
        }
    }

    private static let mathCache: NSCache<NSString, RenderedMath> = {
        let cache = NSCache<NSString, RenderedMath>()
        cache.countLimit = 256
        return cache
    }()

    /// Renders LaTeX using SwiftMath's exact typographic ascent/descent metrics (`MathImage.LayoutInfo`)
    /// so inline equations align seamlessly with surrounding SF Pro / CJK text baselines.
    /// When the formula contains CJK / non-Latin text (which Latin Modern Math lacks),
    /// composites SwiftMath math segments with native macOS system-font CJK segments on
    /// one shared baseline so Chinese labels and subscripts never render missing-glyph boxes.
    static func renderMath(latex: String, display: Bool) -> (image: NSImage, baselineOffset: CGFloat)? {
        let key = "\(display ? "D" : "I"):\(latex)" as NSString
        if let cached = mathCache.object(forKey: key) {
            return (cached.image, cached.baselineOffset)
        }
        let rendered: (image: NSImage, baselineOffset: CGFloat)?
        if containsNonLatinMathText(latex) {
            rendered = renderCompositeMathWithCJK(latex: latex, display: display)
        } else {
            rendered = renderPureSwiftMath(latex: latex, display: display)
        }
        guard let rendered else { return nil }
        mathCache.setObject(RenderedMath(image: rendered.image, baselineOffset: rendered.baselineOffset), forKey: key)
        return rendered
    }

    private static func containsNonLatinMathText(_ latex: String) -> Bool {
        latex.unicodeScalars.contains { scalar in
            switch scalar.value {
            case 0x2E80...0x9FFF, 0xAC00...0xD7AF, 0xF900...0xFAFF, 0xFF00...0xFFEF, 0x20000...0x2FA1F:
                return true
            default:
                return false
            }
        }
    }

    private static func renderPureSwiftMath(
        latex: String,
        display: Bool,
        customInsets: MTEdgeInsets? = nil
    ) -> (image: NSImage, baselineOffset: CGFloat)? {
        let fontSize: CGFloat = display ? 19.5 : 15.5
        let insets = customInsets ?? MTEdgeInsets(
            top: display ? 4 : 1,
            left: display ? 4 : 1.5,
            bottom: display ? 4 : 1,
            right: display ? 4 : 1.5
        )
        var mathImage = MathImage(
            latex: latex,
            fontSize: fontSize,
            textColor: NSColor.black,
            labelMode: display ? .display : .text,
            textAlignment: display ? .center : .left
        )
        mathImage.contentInsets = insets
        let (error, image, layoutInfo) = mathImage.asImage()
        guard error == nil, let image else {
            return nil
        }
        image.isTemplate = true
        image.accessibilityDescription = latex

        let baselineOffset: CGFloat
        if let layout = layoutInfo {
            let availableHeight = max(0, image.size.height - insets.bottom - insets.top)
            let contentHeight = max(layout.ascent + layout.descent, fontSize / 2)
            let baselineY = (availableHeight - contentHeight) / 2 + layout.descent + insets.bottom
            baselineOffset = -baselineY
        } else {
            baselineOffset = -3
        }
        return (image, baselineOffset)
    }

    private enum CompositeMathToken {
        enum ScriptStyle { case normal, subscriptText, superscriptText }
        case math(String)
        case text(String, ScriptStyle)
    }

    /// Splits a LaTeX expression containing CJK into SwiftMath chunks and native-font
    /// text chunks (handling `\text{...}`, `\mathrm{...}`, `\textrm{...}`, `\textbf{...}`,
    /// `\operatorname{...}`, `_{\text{...}}`, `^{\text{...}}`, and bare CJK runs).
    private static func tokenizeCompositeLatex(_ latex: String) -> [CompositeMathToken]? {
        let textCommands = ["\\text", "\\textrm", "\\mathrm", "\\textbf", "\\operatorname", "\\mbox"]
        var tokens: [CompositeMathToken] = []
        var mathBuffer = ""
        var index = latex.startIndex
        var braceDepth = 0

        func flushMath() {
            if !mathBuffer.isEmpty {
                tokens.append(.math(mathBuffer))
                mathBuffer = ""
            }
        }

        func readBracedContent(startingAt openBrace: String.Index) -> (content: String, after: String.Index)? {
            guard openBrace < latex.endIndex, latex[openBrace] == "{" else { return nil }
            var depth = 0
            var cursor = openBrace
            let innerStart = latex.index(after: openBrace)
            while cursor < latex.endIndex {
                let ch = latex[cursor]
                if ch == "\\", latex.index(after: cursor) < latex.endIndex {
                    cursor = latex.index(cursor, offsetBy: 2)
                    continue
                }
                if ch == "{" { depth += 1 }
                else if ch == "}" {
                    depth -= 1
                    if depth == 0 {
                        return (String(latex[innerStart..<cursor]), latex.index(after: cursor))
                    }
                }
                cursor = latex.index(after: cursor)
            }
            return nil
        }

        while index < latex.endIndex {
            let ch = latex[index]
            // Handle `_{\text{CJK}}` or `^{\text{CJK}}` at top level
            if braceDepth == 0, (ch == "_" || ch == "^") {
                let nextIdx = latex.index(after: index)
                if nextIdx < latex.endIndex, latex[nextIdx] == "{",
                   let outer = readBracedContent(startingAt: nextIdx) {
                    let innerTrimmed = outer.content.trimmingCharacters(in: .whitespaces)
                    if let cmd = textCommands.first(where: { innerTrimmed.hasPrefix($0 + "{") }),
                       let openIdx = innerTrimmed.firstIndex(of: "{"),
                       let innerEnd = innerTrimmed.lastIndex(of: "}"),
                       innerEnd == innerTrimmed.index(before: innerTrimmed.endIndex) {
                        let textBody = String(innerTrimmed[innerTrimmed.index(after: openIdx)..<innerEnd])
                        if containsNonLatinMathText(textBody) {
                            _ = cmd
                            flushMath()
                            tokens.append(.text(textBody, ch == "_" ? .subscriptText : .superscriptText))
                            index = outer.after
                            continue
                        }
                    } else if containsNonLatinMathText(innerTrimmed), !innerTrimmed.contains("\\") {
                        flushMath()
                        tokens.append(.text(innerTrimmed, ch == "_" ? .subscriptText : .superscriptText))
                        index = outer.after
                        continue
                    }
                }
            }

            // Handle top-level `\text{...}` containing CJK
            if braceDepth == 0, ch == "\\" {
                let tail = latex[index...]
                if let cmd = textCommands.first(where: { tail.hasPrefix($0) }) {
                    let afterCmd = latex.index(index, offsetBy: cmd.count)
                    var bracePos = afterCmd
                    while bracePos < latex.endIndex, latex[bracePos].isWhitespace {
                        bracePos = latex.index(after: bracePos)
                    }
                    if let braced = readBracedContent(startingAt: bracePos),
                       containsNonLatinMathText(braced.content) {
                        flushMath()
                        tokens.append(.text(braced.content, .normal))
                        index = braced.after
                        continue
                    }
                }
            }

            // Handle bare CJK scalar runs at top level
            if braceDepth == 0, containsNonLatinMathText(String(ch)) {
                flushMath()
                var end = latex.index(after: index)
                while end < latex.endIndex,
                      containsNonLatinMathText(String(latex[end])) || latex[end] == " " {
                    end = latex.index(after: end)
                }
                tokens.append(.text(String(latex[index..<end]), .normal))
                index = end
                continue
            }

            if ch == "\\" {
                let nextIdx = latex.index(after: index)
                if nextIdx < latex.endIndex {
                    mathBuffer.append(ch)
                    mathBuffer.append(latex[nextIdx])
                    index = latex.index(after: nextIdx)
                    continue
                }
            }
            if ch == "{" { braceDepth += 1 }
            else if ch == "}" { braceDepth = max(0, braceDepth - 1) }
            mathBuffer.append(ch)
            index = latex.index(after: index)
        }
        flushMath()
        // If any math token still contains nested CJK (e.g. inside `\frac`), bail to fallback.
        for token in tokens {
            if case .math(let src) = token, containsNonLatinMathText(src) {
                return nil
            }
        }
        return tokens
    }

    private static func renderCompositeMathWithCJK(
        latex: String,
        display: Bool
    ) -> (image: NSImage, baselineOffset: CGFloat)? {
        guard let tokens = tokenizeCompositeLatex(latex), !tokens.isEmpty else {
            return renderPlainFallbackMath(latex: latex, display: display)
        }

        struct RenderedPiece {
            let draw: (CGPoint, CGFloat) -> Void
            let width: CGFloat
            let ascent: CGFloat
            let descent: CGFloat
        }

        let baseFontSize: CGFloat = display ? 17.5 : 14.0
        let scriptFontSize: CGFloat = display ? 12.5 : 10.5
        let pieceInsets = MTEdgeInsets(top: 1, left: 0.5, bottom: 1, right: 0.5)
        var pieces: [RenderedPiece] = []

        for token in tokens {
            switch token {
            case .math(let fragment):
                let trimmed = fragment.trimmingCharacters(in: .whitespaces)
                if trimmed.isEmpty {
                    let spaceWidth: CGFloat = display ? 5 : 3.5
                    pieces.append(RenderedPiece(draw: { _, _ in }, width: spaceWidth, ascent: baseFontSize * 0.7, descent: baseFontSize * 0.2))
                    continue
                }
                guard let rendered = renderPureSwiftMath(latex: fragment, display: display, customInsets: pieceInsets) else {
                    return renderPlainFallbackMath(latex: latex, display: display)
                }
                let img = rendered.image
                let baselineY = max(0, -rendered.baselineOffset)
                let ascent = max(1, img.size.height - baselineY)
                let descent = max(0, baselineY)
                pieces.append(RenderedPiece(
                    draw: { origin, baseline in
                        let rect = CGRect(x: origin.x, y: baseline - descent, width: img.size.width, height: img.size.height)
                        img.draw(in: rect)
                    },
                    width: img.size.width,
                    ascent: ascent,
                    descent: descent
                ))
            case .text(let text, let style):
                let font: NSFont
                let yShift: CGFloat
                switch style {
                case .normal:
                    font = .systemFont(ofSize: baseFontSize, weight: .regular)
                    yShift = 0
                case .subscriptText:
                    font = .systemFont(ofSize: scriptFontSize, weight: .regular)
                    yShift = -baseFontSize * 0.22
                case .superscriptText:
                    font = .systemFont(ofSize: scriptFontSize, weight: .regular)
                    yShift = baseFontSize * 0.36
                }
                let attrs: [NSAttributedString.Key: Any] = [
                    .font: font,
                    .foregroundColor: NSColor.black
                ]
                let attrStr = NSAttributedString(string: text, attributes: attrs)
                let bounds = attrStr.size()
                let rawAscent = font.ascender
                let rawDescent = abs(font.descender)
                let ascent = max(1, rawAscent + yShift)
                let descent = max(0, rawDescent - yShift)
                let padX: CGFloat = style == .normal ? 2.0 : 1.0
                pieces.append(RenderedPiece(
                    draw: { origin, baseline in
                        let drawY = baseline - rawDescent + yShift
                        attrStr.draw(at: CGPoint(x: origin.x + padX, y: drawY))
                    },
                    width: ceil(bounds.width) + padX * 2,
                    ascent: ascent,
                    descent: descent
                ))
            }
        }

        let padH: CGFloat = display ? 4 : 1.5
        let padV: CGFloat = display ? 4 : 1
        let maxAscent = pieces.map(\.ascent).max() ?? baseFontSize
        let maxDescent = pieces.map(\.descent).max() ?? 4
        let totalWidth = max(1, ceil(pieces.reduce(0) { $0 + $1.width } + padH * 2))
        let totalHeight = max(1, ceil(maxAscent + maxDescent + padV * 2))
        let baselineY = maxDescent + padV

        let capturedPieces = pieces
        let composite = NSImage(size: NSSize(width: totalWidth, height: totalHeight), flipped: false) { _ in
            var cursorX = padH
            for piece in capturedPieces {
                piece.draw(CGPoint(x: cursorX, y: 0), baselineY)
                cursorX += piece.width
            }
            return true
        }
        composite.isTemplate = true
        composite.accessibilityDescription = latex
        return (composite, -baselineY)
    }

    private static func renderPlainFallbackMath(
        latex: String,
        display: Bool
    ) -> (image: NSImage, baselineOffset: CGFloat)? {
        let cleaned = latex
            .replacingOccurrences(of: "\\text{", with: "")
            .replacingOccurrences(of: "\\mathrm{", with: "")
            .replacingOccurrences(of: "\\cdot", with: "·")
            .replacingOccurrences(of: "\\times", with: "×")
            .replacingOccurrences(of: "\\lambda", with: "λ")
            .replacingOccurrences(of: "\\Delta", with: "Δ")
            .replacingOccurrences(of: "\\approx", with: "≈")
            .replacingOccurrences(of: "\\le", with: "≤")
            .replacingOccurrences(of: "\\ge", with: "≥")
            .replacingOccurrences(of: "{", with: "")
            .replacingOccurrences(of: "}", with: "")
        let font = NSFont.systemFont(ofSize: display ? 17.5 : 14.5, weight: .regular)
        let attrStr = NSAttributedString(string: cleaned, attributes: [
            .font: font,
            .foregroundColor: NSColor.black
        ])
        let size = attrStr.size()
        let padH: CGFloat = display ? 4 : 2
        let padV: CGFloat = display ? 4 : 1
        let totalWidth = max(1, ceil(size.width + padH * 2))
        let totalHeight = max(1, ceil(size.height + padV * 2))
        let image = NSImage(size: NSSize(width: totalWidth, height: totalHeight), flipped: false) { _ in
            attrStr.draw(at: CGPoint(x: padH, y: padV))
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = latex
        let baselineOffset = -(abs(font.descender) + padV)
        return (image, baselineOffset)
    }

    static func text(_ source: String, mode: Mode) -> Text {
        content(source, mode: mode).text(reveals: [])
    }

    static func content(_ source: String, mode: Mode) -> MacInlineMarkdownContent {
        let bytes = source.utf8.count
        let key: NSString? = (mode != .streaming && bytes <= 32_768)
            ? "\(mode.rawValue):\(source)" as NSString : nil
        if let key, let cached = contentEntries.object(forKey: key) {
            return cached.value
        }

        let segments = MacMarkdownMath.segments(source)
        var template = ""
        var replacements: [(String, Text)] = []
        var marker = "\u{E000}math"
        while source.contains(marker) { marker += "_" }
        for segment in segments {
            switch segment {
            case .text(let text):
                template += text
            case .math(let latex, let display, let original):
                let placeholder = "\(marker)\(replacements.count)\u{E001}"
                template += placeholder
                guard let rendered = renderMath(latex: latex, display: display) else {
                    // Unsupported/incomplete LaTeX remains readable and copyable.
                    replacements.append((placeholder, Text(original).font(.system(size: 13.5, design: .monospaced))))
                    continue
                }
                replacements.append((
                    placeholder,
                    Text(Image(nsImage: rendered.image).renderingMode(.template))
                        .baselineOffset(rendered.baselineOffset)
                ))
            }
        }
        // Parse emphasis/links once across math boundaries, not as unrelated
        // fragments (which would leak ** in e.g. **bound $r$ is tight**).
        let attributed = parse(template, mode: mode)
        var start = attributed.startIndex
        var pieces: [MacInlineMarkdownContent.Piece] = []
        for (placeholder, replacement) in replacements {
            guard let range = attributed.range(of: placeholder) else { continue }
            pieces.append(.attributed(AttributedString(attributed[start..<range.lowerBound])))
            pieces.append(.attachment(replacement))
            start = range.upperBound
        }
        pieces.append(.attributed(AttributedString(attributed[start..<attributed.endIndex])))
        let result = MacInlineMarkdownContent(pieces: pieces)
        if let key {
            contentEntries.setObject(
                ContentEntry(result),
                forKey: key,
                cost: bytes * 2 + pieces.count * 256
            )
        }
        return result
    }
}

/// Caches immutable top-level Markdown partitions by source revision. Stable
/// assistant nodes are revisited whenever a later sibling streams, and parsing
/// every old code fence on each parent update makes long transcripts scale
/// with total rendered history. Mutable streaming sources bypass this cache so
/// their growing prefixes cannot evict useful completed blocks.
@MainActor
enum MacMarkdownBlockCache {
    private final class Entry {
        let blocks: [MacMarkdownBlock]
        init(_ blocks: [MacMarkdownBlock]) { self.blocks = blocks }
    }

    private static let entries: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 128
        cache.totalCostLimit = 4 * 1_024 * 1_024
        return cache
    }()

    static func parse(
        _ source: String,
        cacheable: Bool,
        parser: @MainActor (String) -> [MacMarkdownBlock] = MacMarkdownParser.parse
    ) -> [MacMarkdownBlock] {
        let bytes = source.utf8.count
        let key: NSString? = cacheable && bytes <= 128 * 1_024
            ? source as NSString
            : nil
        if let key, let entry = entries.object(forKey: key) {
            return entry.blocks
        }
        let blocks = parser(source)
        if let key {
            entries.setObject(Entry(blocks), forKey: key, cost: max(1, bytes * 2))
        }
        return blocks
    }

    static func removeAll() {
        entries.removeAllObjects()
    }
}

/// Caches the second parsing pass used to turn an immutable Markdown partition
/// into headings, lists, tables and paragraphs. `MacMarkdownBlockCache` avoids
/// rediscovering top-level code fences, but SwiftUI can still reevaluate every
/// completed document view when a later message changes. Keeping this cache
/// separate bounds both workloads and lets mutable streaming text opt out.
@MainActor
enum MacMarkdownTextBlockCache {
    private final class Entry {
        let blocks: [MacMarkdownTextBlock]
        init(_ blocks: [MacMarkdownTextBlock]) { self.blocks = blocks }
    }

    private static let entries: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 192
        cache.totalCostLimit = 4 * 1_024 * 1_024
        return cache
    }()

    static func parse(
        _ source: String,
        cacheable: Bool,
        parser: @MainActor (String) -> [MacMarkdownTextBlock] = MacMarkdownTextParser.parse
    ) -> [MacMarkdownTextBlock] {
        let bytes = source.utf8.count
        let key: NSString? = cacheable && bytes <= 128 * 1_024
            ? source as NSString
            : nil
        if let key, let entry = entries.object(forKey: key) {
            return entry.blocks
        }
        let blocks = parser(source)
        if let key {
            entries.setObject(Entry(blocks), forKey: key, cost: max(1, bytes * 2))
        }
        return blocks
    }

    static func removeAll() {
        entries.removeAllObjects()
    }
}

struct MacInlineMarkdownContent {
    enum Piece {
        case attributed(AttributedString)
        case attachment(Text)
        var count: Int {
            switch self {
            case .attributed(let value): value.characters.count
            case .attachment: 1
            }
        }
    }
    let pieces: [Piece]

    var renderedText: String {
        pieces.map {
            switch $0 {
            case .attributed(let value): String(value.characters)
            case .attachment: "\u{FFFC}"
            }
        }.joined()
    }

    func text(reveals: [AppleInlineAppendRevealState.Segment]) -> Text {
        var output = Text("")
        var offset = 0
        for piece in pieces {
            switch piece {
            case .attachment(let text):
                if let reveal = reveals.first(where: { $0.range.contains(offset) }) {
                    output = output + text.customAttribute(ApplePhraseRevealAttribute(id: reveal.id))
                } else { output = output + text }
            case .attributed(let value):
                let end = offset + piece.count
                var cursor = offset
                for reveal in reveals where reveal.range.overlaps(offset..<end) {
                    let lower = max(cursor, reveal.range.lowerBound)
                    let upper = min(end, reveal.range.upperBound)
                    if cursor < lower {
                        output = output + slice(value, range: (cursor - offset)..<(lower - offset))
                    }
                    if lower < upper {
                        output = output + slice(value, range: (lower - offset)..<(upper - offset))
                            .customAttribute(ApplePhraseRevealAttribute(id: reveal.id))
                    }
                    cursor = max(cursor, upper)
                }
                if cursor < end { output = output + slice(value, range: (cursor - offset)..<(end - offset)) }
            }
            offset += piece.count
        }
        return output
    }

    private func slice(_ value: AttributedString, range: Range<Int>) -> Text {
        let lower = value.characters.index(value.startIndex, offsetBy: range.lowerBound)
        let upper = value.characters.index(value.startIndex, offsetBy: range.upperBound)
        return Text(AttributedString(value[lower..<upper]))
    }
}

private struct MacStreamingInlineText: View {
    let content: MacInlineMarkdownContent
    let streaming: Bool
    var suppressReveal = false
    var visiblePrefixCount = 0

    var body: some View {
        AppleStreamingInlineText(renderedText: content.renderedText,
            streaming: streaming && !suppressReveal,
            visiblePrefixCount: visiblePrefixCount) {
            content.text(reveals: $0)
        }
    }
}

struct MacMarkdownView: View {
    let markdown: String
    let isStreaming: Bool
    let animatesAppends: Bool
    var animatesInitialContent = true
    var suppressReveal = false
    @State private var hasMounted = false
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(markdown: String, isStreaming: Bool, animatesAppends: Bool,
         animatesInitialContent: Bool = true, suppressReveal: Bool = false) {
        self.markdown = markdown
        self.isStreaming = isStreaming
        self.animatesAppends = animatesAppends
        self.animatesInitialContent = animatesInitialContent
        self.suppressReveal = suppressReveal
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: markdown, isStreaming: isStreaming)))
    }

    var body: some View {
        let inputSnapshot = AppleMarkdownRenderSnapshot(content: markdown, isStreaming: isStreaming)
        VStack(alignment: .leading, spacing: MacMarkdownTypography.blockSpacing) {
            ForEach(presentation.buffer.renderBlocks(settleTail: !presentation.snapshot.isStreaming)) { block in
                MacMarkdownDocumentView(
                    source: block.isMutableTail ? AppleStreamingMarkdownTailNormalizer.stabilize(block.markdown) : block.markdown,
                    cacheable: !block.isMutableTail,
                    repairsIncompleteInlineSyntax: block.isMutableTail,
                    animatesAppends: animatesAppends,
                    animatesInitialContent: hasMounted || animatesInitialContent,
                    suppressReveal: suppressReveal)
                .equatable()
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .macFileReferenceLinks()
        .onChange(of: inputSnapshot) { _, next in
            presentation.submit(next)
        }
        .onAppear {
            hasMounted = true
            presentation.submit(inputSnapshot)
        }
        .onDisappear { presentation.cancel() }
        .transaction { $0.animation = nil }
    }
}

struct MacAssistantPresentationView: View {
    let nodes: [MacAssistantTextNode]
    let animateNewNodes: Bool
    let contentIsFinal: Bool
    var suppressReveal = false
    var previouslyRevealedNodeIDs: Set<UUID> = []
    var mutableNodeID: UUID? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: MacMarkdownTypography.blockSpacing) {
            ForEach(renderGroups) { group in
                switch group.content {
                case .phrases(let phrases):
                    MacMarkdownView(markdown: phrases.map(\.text).joined(),
                        isStreaming: !contentIsFinal, animatesAppends: animateNewNodes,
                        animatesInitialContent: !phrases.allSatisfy { previouslyRevealedNodeIDs.contains($0.id) },
                        suppressReveal: suppressReveal)
                case .block(let node):
                    renderedBlock(node)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .macFileReferenceLinks()
    }

    private var renderGroups: [MacAssistantRenderGroup] {
        MacAssistantRenderGroup.make(from: nodes)
    }

    private func inlineText(_ source: String) -> Text {
        MacInlineMarkdownCache.text(source, mode: .literal)
    }

    @ViewBuilder
    private func renderedBlock(_ node: MacAssistantTextNode) -> some View {
        switch node.kind {
        case .phrase:
            inlineText(node.text)
                .font(.system(size: MacMarkdownTypography.bodySize))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
        case .markdownBlock:
            // A live structured node is still mutable. Rendering it with the
            // completed-document path exposes partial `**`, links and other
            // Markdown delimiters until the next transport delta arrives.
            // Keep structure native from its first visible frame and repair
            // only the renderer's transient copy; canonical text is untouched.
            MacMarkdownView(markdown: node.text, isStreaming: !contentIsFinal, animatesAppends: animateNewNodes,
                            animatesInitialContent: !previouslyRevealedNodeIDs.contains(node.id),
                            suppressReveal: suppressReveal)
        case .code(let language):
            if language.lowercased() == "svg", contentIsFinal || node.id != mutableNodeID {
                AppleSafeSvgDiagramView(source: node.text)
            } else {
                MacCodeBlockView(language: language, source: node.text, streaming: animateNewNodes,
                                 animatesInitialContent: !previouslyRevealedNodeIDs.contains(node.id),
                                 suppressReveal: suppressReveal)
            }
        case .mermaid:
            MacMermaidBlockView(source: node.text, isStreaming: !contentIsFinal && node.id == mutableNodeID)
                .modifier(MacStreamingBlockRevealModifier(
                    shouldAnimate: animateNewNodes && !previouslyRevealedNodeIDs.contains(node.id),
                    suppressReveal: suppressReveal))
        }
    }
}

/// Diagrams have no text runs to reveal. Their initial appearance can animate
/// without affecting measurement; textual blocks use append-range rendering.
private struct MacStreamingBlockRevealModifier: ViewModifier {
    let shouldAnimate: Bool
    let suppressReveal: Bool
    @State private var isVisible: Bool

    init(shouldAnimate: Bool, suppressReveal: Bool) {
        self.shouldAnimate = shouldAnimate
        self.suppressReveal = suppressReveal
        _isVisible = State(initialValue: !shouldAnimate || suppressReveal)
    }

    func body(content: Content) -> some View {
        content
            .opacity(isVisible || suppressReveal ? 1 : MacStreamingPresentationTiming.initialRevealOpacity)
            .onAppear {
                guard shouldAnimate, !suppressReveal, !isVisible else {
                    isVisible = true
                    return
                }
                withAnimation(.easeOut(duration: MacStreamingPresentationTiming.revealDuration)) {
                    isVisible = true
                }
            }
            .onChange(of: suppressReveal) { _, enabled in
                if enabled { isVisible = true }
            }
    }
}

struct MacAssistantRenderGroup: Identifiable {
    enum Content {
        case phrases([MacAssistantTextNode])
        case block(MacAssistantTextNode)
    }

    let id: UUID
    let content: Content

    var plainText: String {
        switch content {
        case .phrases(let phrases):
            phrases.map(\.text).joined()
        case .block(let node):
            node.text
        }
    }

    static func make(from nodes: [MacAssistantTextNode]) -> [MacAssistantRenderGroup] {
        var groups: [MacAssistantRenderGroup] = []
        var phrases: [MacAssistantTextNode] = []
        var phraseBlockID: UUID?

        func flushPhrases() {
            guard let id = phraseBlockID, !phrases.isEmpty else { return }
            groups.append(MacAssistantRenderGroup(id: id, content: .phrases(phrases)))
            phrases.removeAll(keepingCapacity: true)
            phraseBlockID = nil
        }

        for node in nodes {
            if node.kind == .phrase {
                if let phraseBlockID, phraseBlockID != node.blockID { flushPhrases() }
                phraseBlockID = node.blockID
                phrases.append(node)
            } else {
                flushPhrases()
                // A phrase group and the structured block immediately after
                // it can share an assembler blockID while Markdown is still
                // streaming. ForEach requires unique identities; reusing that
                // blockID makes SwiftUI display the phrase a second time in
                // place of the table/code block. The node ID is stable across
                // mutable-tail promotion and unique to the rendered block.
                groups.append(MacAssistantRenderGroup(id: node.id, content: .block(node)))
            }
        }
        flushPhrases()
        return groups
    }
}

private struct MacMarkdownDocumentView: View, Equatable {
    let source: String
    let cacheable: Bool
    let repairsIncompleteInlineSyntax: Bool
    let animatesAppends: Bool
    var animatesInitialContent = true
    var suppressReveal = false
    var parsedBlocks: [MacMarkdownTextBlock]? = nil

    private var blocks: [MacMarkdownTextBlock] {
        parsedBlocks ?? MacMarkdownTextBlockCache.parse(source, cacheable: cacheable)
    }

    var body: some View {
        let snapshot = blocks
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(snapshot.enumerated()), id: \.offset) { index, block in
                blockView(block)
                    .padding(.top, index == 0 ? 0 : spacing(before: block, after: snapshot[index - 1]))
            }
        }
        .textSelection(.enabled)
        .tint(MacDesignColor.info)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func spacing(before block: MacMarkdownTextBlock, after previous: MacMarkdownTextBlock) -> CGFloat {
        func isList(_ block: MacMarkdownTextBlock) -> Bool {
            switch block {
            case .listItem: return true
            default: return false
            }
        }
        return isList(block) && isList(previous) ? MacMarkdownTypography.listItemSpacing : MacMarkdownTypography.blockSpacing
    }

    @ViewBuilder
    private func blockView(_ block: MacMarkdownTextBlock) -> some View {
        switch block {
        case .heading(let level, let text):
            inlineText(text)
                .font(.system(size: MacMarkdownTypography.headingSize(level), weight: .semibold))
                .frame(maxWidth: MacDesignTokens.Layout.chatProseMaxWidth, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .padding(.top, level <= 2 ? 3 : 1)
                .padding(.bottom, level <= 2 ? 1 : 0)

        case .paragraph(let text):
            inlineText(text)
                .font(.system(size: MacMarkdownTypography.bodySize))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
                .frame(maxWidth: MacDesignTokens.Layout.chatProseMaxWidth, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)

        case .listItem(let marker, let children):
            HStack(alignment: .top, spacing: 7) {
                Text(marker).font(.system(size: MacMarkdownTypography.bodySize))
                    .foregroundStyle(.secondary).frame(minWidth: 22, alignment: .trailing)
                nested(children)
            }

        case .footnote(let label, let text):
            listRow(marker: "[\(label)]", text: text, depth: 0)
                .font(.system(size: 12.5))
                .foregroundStyle(.secondary)

        case .quote(let children):
            nested(children)
                .font(.system(size: MacMarkdownTypography.secondaryBodySize))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.leading, 15)
                .padding(.trailing, 12)
                .padding(.vertical, 10)
                .background(
                    Color.primary.opacity(0.03),
                    in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                )
                .overlay(alignment: .leading) {
                    Capsule()
                        .fill(MacDesignColor.info.opacity(0.75))
                        .frame(width: 3)
                        .padding(.vertical, 6)
                        .padding(.leading, 2)
                }
                .padding(.vertical, 2)

        case .code(let language, let source):
            if language.lowercased() == "svg", !repairsIncompleteInlineSyntax {
                AppleSafeSvgDiagramView(source: source)
            } else {
                MacCodeBlockView(language: language, source: source, streaming: animatesAppends,
                                 animatesInitialContent: animatesInitialContent, suppressReveal: suppressReveal)
            }

        case .mermaid(let source):
            MacMermaidBlockView(source: source, isStreaming: repairsIncompleteInlineSyntax)

        case .mathBlock(let latex):
            MacMathBlockView(latex: latex)

        case .divider:
            Divider()
                .opacity(0.55)
                .padding(.vertical, 3)

        case .table(let headers, let rows):
            tableView(headers: headers, rows: rows)
        }
    }

    private func inlineText(_ source: String) -> some View {
        let content = MacInlineMarkdownCache.content(
            source,
            mode: repairsIncompleteInlineSyntax ? .streaming : .document
        )
        return MacStreamingInlineText(content: content, streaming: animatesAppends,
                                      suppressReveal: suppressReveal,
                                      visiblePrefixCount: animatesInitialContent ? 0 : content.renderedText.count)
    }

    private func nested(_ children: [MacMarkdownTextBlock]) -> AnyView {
        AnyView(MacMarkdownDocumentView(source: "", cacheable: cacheable,
            repairsIncompleteInlineSyntax: repairsIncompleteInlineSyntax,
            animatesAppends: animatesAppends, animatesInitialContent: animatesInitialContent,
            suppressReveal: suppressReveal, parsedBlocks: children))
    }

    private func listRow(marker: String, text: String, depth: Int) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 7) {
            Text(marker)
                .font(.system(size: 13, weight: .medium, design: .rounded))
                .foregroundStyle(Color.accentColor.opacity(0.82))
                .frame(width: 22, alignment: .trailing)

            inlineText(text)
                .font(.system(size: MacMarkdownTypography.bodySize))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, CGFloat(depth) * 16)
    }

    private func tableView(headers: [String], rows: [[String]]) -> some View {
        MacTableBlockView(headers: headers, rows: rows) { maxColumnWidth in
            tableGrid(headers: headers, rows: rows, maxColumnWidth: maxColumnWidth)
        }
    }

    private func tableGrid(headers: [String], rows: [[String]], maxColumnWidth: CGFloat) -> some View {
        let widths = MacMarkdownTableLayout.columnWidths(headers: headers, rows: rows, maxColumnWidth: maxColumnWidth)
        return Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
            GridRow {
                ForEach(Array(headers.enumerated()), id: \.offset) { index, header in
                    tableCell(header, width: widths[index], isHeader: true, isLastRow: rows.isEmpty)
                }
            }

            ForEach(Array(rows.enumerated()), id: \.offset) { rowIndex, row in
                GridRow {
                    ForEach(Array(normalized(row, count: headers.count).enumerated()), id: \.offset) { index, cell in
                        tableCell(
                            cell,
                            width: widths[index],
                            isHeader: false,
                            isAlternatingRow: !rowIndex.isMultiple(of: 2),
                            isLastRow: rowIndex == rows.count - 1
                        )
                    }
                }
            }
        }
        // The viewport is bounded, not the table. Forcing the Grid to the
        // viewport width made horizontal scrolling inert and crushed long
        // evidence/code columns into unreadable vertical strips.
        .fixedSize(horizontal: true, vertical: true)
        .frame(width: widths.reduce(0, +), alignment: .topLeading)
    }

    private func tableCell(
        _ source: String,
        width: CGFloat,
        isHeader: Bool,
        isAlternatingRow: Bool = false,
        isLastRow: Bool = false
    ) -> some View {
        inlineText(MacMarkdownInlinePreprocessor.normalizeTableCell(source))
            .font(.system(
                size: isHeader ? 12.5 : 13.5,
                weight: isHeader ? .semibold : .regular
            ).monospacedDigit())
            .foregroundStyle(isHeader ? .secondary : .primary)
            .lineSpacing(isHeader ? 1.5 : 3)
            .lineLimit(nil)
            .multilineTextAlignment(.leading)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 14)
            .padding(.vertical, isHeader ? 9 : 10.5)
            .frame(width: width, alignment: .topLeading)
            .frame(minHeight: 36, alignment: .topLeading)
            .gridCellAnchor(.topLeading)
            .background {
                if isHeader {
                    Color.primary.opacity(0.035)
                } else if isAlternatingRow {
                    Color.primary.opacity(0.018)
                } else {
                    Color.clear
                }
            }
            .overlay(alignment: .bottom) {
                if !isLastRow {
                    Rectangle()
                        .fill(Color.primary.opacity(isHeader ? 0.10 : 0.06))
                        .frame(height: isHeader ? 0.75 : 0.5)
                }
            }
    }

    private func normalized(_ row: [String], count: Int) -> [String] {
        if row.count >= count {
            return Array(row.prefix(count))
        }
        return row + Array(repeating: "", count: count - row.count)
    }
}

enum MacMarkdownFileLinkifier {
    // Compiled once; linkify runs on every render pass.
    private static let inlineCodeRegex: NSRegularExpression = {
        // Pattern is a compile-time constant; failure is a programmer error.
        try! NSRegularExpression(pattern: #"`([^`\n]+)`"#)
    }()

    static func linkify(_ source: String) -> String {
        let regex = inlineCodeRegex
        var result = source
        let matches = regex.matches(
            in: source,
            range: NSRange(source.startIndex..<source.endIndex, in: source)
        )
        for match in matches.reversed() {
            guard match.numberOfRanges == 2,
                  let wholeRange = Range(match.range(at: 0), in: result),
                  let pathRange = Range(match.range(at: 1), in: result) else {
                continue
            }
            if wholeRange.lowerBound > result.startIndex,
               result[result.index(before: wholeRange.lowerBound)] == "[" {
                continue
            }
            let rawPath = String(result[pathRange])
            guard let linked = linkDestination(for: rawPath) else {
                continue
            }
            let escapedLabel = linked.label
                .replacingOccurrences(of: "[", with: "\\[")
                .replacingOccurrences(of: "]", with: "\\]")
            result.replaceSubrange(
                wholeRange,
                with: "[\(escapedLabel)](\(linked.destination))"
            )
        }
        return result
    }

    private static func linkDestination(for rawPath: String) -> (label: String, destination: String)? {
        if rawPath.hasPrefix("/") || rawPath.hasPrefix("~/") {
            let expandedPath = NSString(string: rawPath).expandingTildeInPath
            let (pathPart, fragment) = splitFragment(expandedPath)
            var fileURL = URL(fileURLWithPath: pathPart)
            if let fragment, var components = URLComponents(url: fileURL, resolvingAgainstBaseURL: false) {
                components.fragment = fragment
                if let urlWithFragment = components.url {
                    fileURL = urlWithFragment
                }
            }
            guard let reference = MacCodeReferenceParser.parse(fileURL) else {
                return nil
            }
            let hasExtensionOrLine = !reference.url.pathExtension.isEmpty || reference.line != nil
            // Syntax-only validation: never hit the filesystem from the render path.
            // Existence is verified when the user clicks the link.
            guard hasExtensionOrLine else {
                return nil
            }
            var destination = reference.url.absoluteString
            if let locationFragment = fragmentString(line: reference.line, column: reference.column) {
                destination += "#\(locationFragment)"
            }
            return (formattedLabel(for: reference), destination)
        }

        // Workspace-relative paths: require a slash, no scheme, no whitespace, and either
        // a file extension or an explicit line reference. Never hit the filesystem here.
        guard rawPath.contains("/"),
              !rawPath.contains("://"),
              !rawPath.hasPrefix("//"),
              !rawPath.hasPrefix("-"),
              !rawPath.contains(where: \.isWhitespace) else {
            return nil
        }
        let trimmed = rawPath.hasPrefix("./") ? String(rawPath.dropFirst(2)) : rawPath
        guard !trimmed.isEmpty,
              trimmed.contains("/"),
              !trimmed.hasPrefix("/"),
              !trimmed.contains("..") else {
            return nil
        }
        let (pathPart, fragment) = splitFragment(trimmed)
        var syntheticURL = URL(fileURLWithPath: "/" + pathPart)
        if let fragment, var components = URLComponents(url: syntheticURL, resolvingAgainstBaseURL: false) {
            components.fragment = fragment
            if let urlWithFragment = components.url {
                syntheticURL = urlWithFragment
            }
        }
        guard let reference = MacCodeReferenceParser.parse(syntheticURL) else {
            return nil
        }
        let ext = reference.url.pathExtension
        let hasValidExtension = !ext.isEmpty
            && ext.count <= 12
            && ext.contains(where: \.isLetter)
            && ext.allSatisfy { $0.isLetter || $0.isNumber }
        guard reference.line != nil || hasValidExtension else {
            return nil
        }
        let relativePath = String(reference.url.path.dropFirst())
        guard !relativePath.isEmpty, relativePath.contains("/") else {
            return nil
        }
        var components = URLComponents()
        components.path = relativePath
        components.fragment = fragmentString(line: reference.line, column: reference.column)
        guard let destination = components.string, !destination.isEmpty else {
            return nil
        }
        return (formattedLabel(for: reference), destination)
    }

    private static func splitFragment(_ value: String) -> (path: String, fragment: String?) {
        guard let hashIndex = value.lastIndex(of: "#"),
              hashIndex > value.startIndex else {
            return (value, nil)
        }
        let fragment = String(value[value.index(after: hashIndex)...])
        guard !fragment.isEmpty else { return (value, nil) }
        return (String(value[..<hashIndex]), fragment)
    }

    private static func fragmentString(line: Int?, column: Int?) -> String? {
        guard let line else { return nil }
        if let column {
            return "L\(line)C\(column)"
        }
        return "L\(line)"
    }

    private static func formattedLabel(for reference: MacCodeReference) -> String {
        var label = reference.url.lastPathComponent
        if let target = reference.targetDescription {
            label += ":\(target.dropFirst())"
        }
        return label
    }
}

nonisolated indirect enum MacMarkdownTextBlock: Equatable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case mathBlock(String)
    case listItem(marker: String, children: [MacMarkdownTextBlock])
    case footnote(label: String, text: String)
    case quote([MacMarkdownTextBlock])
    case code(language: String, source: String)
    case mermaid(String)
    case divider
    case table(headers: [String], rows: [[String]])
}

private struct MacMathBlockView: View {
    let latex: String
    @State private var copied = false
    @State private var isHovered = false
    @State private var copyResetTask: Task<Void, Never>?

    private var mathContent: some View {
        Group {
            if let rendered = MacInlineMarkdownCache.renderMath(latex: latex, display: true) {
                Image(nsImage: rendered.image)
                    .renderingMode(.template)
                    .foregroundStyle(.primary)
                    .accessibilityLabel(latex)
            } else {
                Text(latex)
                    .font(.system(size: 14, design: .monospaced))
                    .foregroundStyle(.primary)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 14)
    }

    var body: some View {
        ZStack(alignment: .topTrailing) {
            ViewThatFits(in: .horizontal) {
                mathContent
                    .frame(maxWidth: .infinity, alignment: .center)
                ScrollView(.horizontal, showsIndicators: true) {
                    mathContent
                }
            }
            .frame(maxWidth: MacDesignTokens.Layout.chatProseMaxWidth)
            .background(
                Color.primary.opacity(0.028),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.07), lineWidth: 0.75)
            }

            if isHovered || copied {
                Button {
                    NSPasteboard.general.clearContents()
                    if NSPasteboard.general.setString(latex, forType: .string) {
                        copied = true
                        copyResetTask?.cancel()
                        copyResetTask = Task { @MainActor in
                            try? await Task.sleep(for: .seconds(1.4))
                            guard !Task.isCancelled else { return }
                            copied = false
                        }
                    }
                } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .padding(6)
                        .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                }
                .buttonStyle(.plain)
                .padding(6)
                .help(String(localized: "Copy LaTeX"))
                .accessibilityLabel(String(localized: "Copy LaTeX"))
            }
        }
        .onHover { isHovered = $0 }
        .onDisappear {
            copyResetTask?.cancel()
            copyResetTask = nil
        }
        .padding(.vertical, 2)
    }
}

enum MacMarkdownBlock: Equatable {
    case markdown(String)
    case code(language: String, source: String)
    case mermaid(String)
}

enum MacMarkdownParser {
    static func parse(_ source: String) -> [MacMarkdownBlock] {
        var blocks: [MacMarkdownBlock] = []
        var markdownLines: [String] = []
        var codeLines: [String] = []
        var language = ""
        var fenceMarker: Character = "`"
        var fenceCount = 3
        var inCode = false

        func flushMarkdown() {
            let value = markdownLines.joined(separator: "\n").trimmingCharacters(in: .newlines)
            if !value.isEmpty { blocks.append(.markdown(value)) }
            markdownLines.removeAll(keepingCapacity: true)
        }

        func flushCode() {
            let value = codeLines.joined(separator: "\n")
            if language.lowercased() == "mermaid" {
                blocks.append(.mermaid(value))
            } else {
                blocks.append(.code(language: language, source: value))
            }
            codeLines.removeAll(keepingCapacity: true)
            language = ""
        }

        let normalizedSource = source
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")

        for line in normalizedSource.split(separator: "\n", omittingEmptySubsequences: false).map(String.init) {
            if inCode {
                if isClosingFence(line, marker: fenceMarker, minimumCount: fenceCount) {
                    flushCode()
                    inCode = false
                } else {
                    codeLines.append(line)
                }
            } else if let opening = openingFence(line) {
                flushMarkdown()
                language = opening.language
                fenceMarker = opening.marker
                fenceCount = opening.count
                inCode = true
            } else {
                markdownLines.append(line)
            }
        }

        if inCode {
            flushCode()
        } else {
            flushMarkdown()
        }
        return blocks.isEmpty ? [.markdown(source)] : blocks
    }

    private static func openingFence(
        _ line: String
    ) -> (marker: Character, count: Int, language: String)? {
        let indentation = line.prefix { $0 == " " }
        guard indentation.count <= 3 else { return nil }
        let content = line.dropFirst(indentation.count)
        guard let marker = content.first, marker == "`" || marker == "~" else { return nil }
        let run = content.prefix { $0 == marker }
        guard run.count >= 3 else { return nil }
        return (
            marker,
            run.count,
            content.dropFirst(run.count).trimmingCharacters(in: .whitespacesAndNewlines)
        )
    }

    private static func isClosingFence(
        _ line: String,
        marker: Character,
        minimumCount: Int
    ) -> Bool {
        let indentation = line.prefix { $0 == " " }
        guard indentation.count <= 3 else { return false }
        let content = line.dropFirst(indentation.count)
        let run = content.prefix { $0 == marker }
        guard run.count >= minimumCount else { return false }
        return content.dropFirst(run.count).allSatisfy(\.isWhitespace)
    }

    static func preservingSoftBreaks(in source: String) -> String {
        let lines = source.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard lines.count > 1 else { return source }
        return lines.enumerated().map { index, line in
            guard index < lines.count - 1 else { return line }
            if line.trimmingCharacters(in: .whitespaces).isEmpty { return "\n" }
            if lines[index + 1].trimmingCharacters(in: .whitespaces).isEmpty { return line + "\n" }
            if line.hasSuffix("  ") || line.hasSuffix("\\") { return line + "\n" }
            return line + "  \n"
        }.joined()
    }
}

private struct MacTableBlockView<GridContent: View>: View {
    let headers: [String]
    let rows: [[String]]
    @ViewBuilder let makeGrid: (_ maxColumnWidth: CGFloat) -> GridContent
    @State private var copied = false
    @State private var isExpanded = false

    private var markdownSource: String {
        func escapeCell(_ text: String) -> String {
            text.replacingOccurrences(of: "\n", with: "<br>")
                .replacingOccurrences(of: "|", with: "\\|")
                .trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let head = "| " + headers.map(escapeCell).joined(separator: " | ") + " |"
        let sep = "| " + headers.map { _ in "---" }.joined(separator: " | ") + " |"
        let body = rows.map { row in
            let cells = headers.indices.map { idx in
                escapeCell(row.indices.contains(idx) ? row[idx] : "")
            }
            return "| " + cells.joined(separator: " | ") + " |"
        }
        return ([head, sep] + body).joined(separator: "\n")
    }

    private func copyMarkdown() {
        NSPasteboard.general.clearContents()
        if NSPasteboard.general.setString(markdownSource, forType: .string) {
            copied = true
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(1.5))
                copied = false
            }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button {
                    copyMarkdown()
                } label: {
                    Label(
                        copied ? String(localized: "Copied") : String(localized: "Copy"),
                        systemImage: copied ? "checkmark" : "doc.on.doc"
                    )
                    .font(.system(size: 10.5, weight: .medium))
                }
                .buttonStyle(MacActionButtonStyle())
                .foregroundStyle(copied ? MacDesignColor.success : Color.secondary)

                Button {
                    isExpanded = true
                } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 10.5, weight: .medium))
                }
                .buttonStyle(MacActionButtonStyle())
                .foregroundStyle(Color.secondary)
                .help(String(localized: "Expand"))
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 4)
            .frame(minHeight: 32)
            .background(Color.clear)

            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(height: 0.5)

            ScrollView(.horizontal, showsIndicators: true) {
                makeGrid(380)
            }
            .fixedSize(horizontal: false, vertical: true)
        }
        .background(MacDesignColor.panel)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .stroke(MacDesignColor.hairline, lineWidth: 0.75)
        }
        .sheet(isPresented: $isExpanded) {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Spacer(minLength: 0)
                    Button {
                        copyMarkdown()
                    } label: {
                        Label(
                            copied ? String(localized: "Copied") : String(localized: "Copy"),
                            systemImage: copied ? "checkmark" : "doc.on.doc"
                        )
                        .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .foregroundStyle(copied ? MacDesignColor.success : Color.secondary)

                    Button(String(localized: "Close")) {
                        isExpanded = false
                    }
                    .keyboardShortcut(.cancelAction)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(Color.primary.opacity(0.035))

                Divider()

                ScrollView([.horizontal, .vertical], showsIndicators: true) {
                    makeGrid(520)
                        .padding(16)
                }
            }
            .frame(minWidth: 820, idealWidth: 1040, minHeight: 420, idealHeight: 620)
        }
    }
}

struct MacMermaidBlockView: View {
    let source: String
    var isStreaming = false
    @Environment(\.colorScheme) private var colorScheme
    @State private var parseError: Error?
    @State private var diagramBounds: CGRect = .zero
    @State private var measuredSource: String?
    @State private var zoom: CGFloat = 1.0
    @State private var copied = false
    @State private var isExpanded = false

    private var preparing: some View {
        Label { Text("Preparing diagram…", tableName: "Chat") } icon: {
            Image(systemName: "point.3.connected.trianglepath.dotted")
        }
        .font(.callout).foregroundStyle(.secondary)
        .frame(maxWidth: .infinity, minHeight: 190)
        .accessibilityIdentifier("chat.diagram.preparing")
    }

    private func copySource() {
        NSPasteboard.general.clearContents()
        if NSPasteboard.general.setString(source, forType: .string) {
            copied = true
            Task { @MainActor in
                try? await Task.sleep(for: .seconds(1.5))
                copied = false
            }
        }
    }

    var body: some View {
        Group {
            if isStreaming {
                preparing
            } else if source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                MacCodeBlockView(language: "mermaid", source: source)
            } else if AppleMermaidV11Support.isAvailable {
                AppleMermaidV11DiagramView(source: source)
            } else if Self.shouldFallBackToCode(source: source, measuredSource: measuredSource, diagramBounds: diagramBounds) {
                MacCodeBlockView(language: "mermaid", source: source)
            } else if parseError == nil || measuredSource != source {
                VStack(spacing: 0) {
                    HStack(spacing: 6) {
                        Label("Mermaid", systemImage: "point.3.connected.trianglepath.dotted")
                            .font(.system(size: 10.5, weight: .semibold))
                            .foregroundStyle(.secondary)
                        Spacer(minLength: 0)
                        if !diagramBounds.isEmpty && measuredSource == source {
                            Button {
                                zoom = max(0.6, zoom - 0.15)
                            } label: {
                                Image(systemName: "minus")
                                    .font(.system(size: 10, weight: .semibold))
                            }
                            .buttonStyle(MacActionButtonStyle())
                            .foregroundStyle(.secondary)

                            Button("\(Int((zoom * 100).rounded()))%") {
                                zoom = 1.0
                            }
                            .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                            .buttonStyle(MacActionButtonStyle())
                            .foregroundStyle(.secondary)

                            Button {
                                zoom = min(2.0, zoom + 0.15)
                            } label: {
                                Image(systemName: "plus")
                                    .font(.system(size: 10, weight: .semibold))
                            }
                            .buttonStyle(MacActionButtonStyle())
                            .foregroundStyle(.secondary)

                            Button {
                                isExpanded = true
                            } label: {
                                Image(systemName: "arrow.up.left.and.arrow.down.right")
                                    .font(.system(size: 10.5, weight: .medium))
                            }
                            .buttonStyle(MacActionButtonStyle())
                            .foregroundStyle(.secondary)
                            .help(String(localized: "Expand"))
                        }

                        Button {
                            copySource()
                        } label: {
                            Label(
                                copied ? String(localized: "Copied") : String(localized: "Copy"),
                                systemImage: copied ? "checkmark" : "doc.on.doc"
                            )
                            .font(.system(size: 10.5, weight: .medium))
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .foregroundStyle(copied ? MacDesignColor.success : Color.secondary)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 3)
                    .frame(minHeight: 32)
                    .background(Color.primary.opacity(0.038))

                    Rectangle()
                        .fill(Color.primary.opacity(0.08))
                        .frame(height: 0.5)

                    ScrollView(scaledHeight + 28 > 560 ? [.horizontal, .vertical] : .horizontal, showsIndicators: true) {
                        MacStableMermaidDiagram(
                            source: source,
                            theme: mermaidTheme,
                            parseError: $parseError,
                            diagramBounds: $diagramBounds,
                            measuredSource: $measuredSource
                        )
                        .frame(width: diagramSize.width, height: diagramSize.height)
                        .scaleEffect(zoom, anchor: .topLeading)
                        .frame(width: diagramSize.width * zoom, height: diagramSize.height * zoom, alignment: .topLeading)
                        .padding(16)
                        .opacity(diagramBounds.isEmpty || measuredSource != source ? 0 : 1)
                    }
                    .frame(height: containerHeight)
                    .overlay { if diagramBounds.isEmpty || measuredSource != source { preparing } }
                }
            } else {
                MacCodeBlockView(language: "mermaid", source: source)
            }
        }
        .background(
            Color.primary.opacity(0.025),
            in: RoundedRectangle(cornerRadius: 12, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(Color.primary.opacity(0.10), lineWidth: 0.75)
        }
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .onChange(of: source) { _, _ in
            parseError = nil
            diagramBounds = .zero
            zoom = 1.0
        }
        .sheet(isPresented: $isExpanded) {
            VStack(spacing: 0) {
                HStack(spacing: 10) {
                    Label("Mermaid", systemImage: "point.3.connected.trianglepath.dotted")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    Button {
                        copySource()
                    } label: {
                        Label(
                            copied ? String(localized: "Copied") : String(localized: "Copy"),
                            systemImage: copied ? "checkmark" : "doc.on.doc"
                        )
                        .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .foregroundStyle(copied ? MacDesignColor.success : Color.secondary)

                    Button(String(localized: "Close")) {
                        isExpanded = false
                    }
                    .keyboardShortcut(.cancelAction)
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 10)
                .background(Color.primary.opacity(0.035))

                Divider()

                ScrollView([.horizontal, .vertical], showsIndicators: true) {
                    MacStableMermaidDiagram(
                        source: source,
                        theme: mermaidTheme,
                        parseError: .constant(nil),
                        diagramBounds: .constant(diagramBounds),
                        measuredSource: .constant(source)
                    )
                    .frame(width: max(680, diagramSize.width * 1.15), height: max(420, diagramSize.height * 1.15))
                    .padding(24)
                }
            }
            .frame(minWidth: 820, idealWidth: 1040, minHeight: 540, idealHeight: 720)
        }
        .transaction { $0.animation = nil }
    }

    /// A measured diagram with empty bounds never produces output; show the raw source
    /// instead of an endless "Preparing diagram…" placeholder.
    static func shouldFallBackToCode(source: String, measuredSource: String?, diagramBounds: CGRect) -> Bool {
        measuredSource == source && diagramBounds.isEmpty
    }

    private var mermaidTheme: DiagramTheme {
        let theme = colorScheme == .dark
            ? DiagramTheme(
                background: BMColor(hex: "#0b0f17"),
                foreground: BMColor(hex: "#f1f5f9"),
                line: BMColor(hex: "#38bdf8"),
                accent: BMColor(hex: "#38bdf8"),
                muted: BMColor(hex: "#64748b")
            )
            : DiagramTheme(
                background: BMColor(hex: "#fafcff"),
                foreground: BMColor(hex: "#0f172a"),
                line: BMColor(hex: "#0284c7"),
                accent: BMColor(hex: "#0284c7"),
                muted: BMColor(hex: "#64748b")
            )
        return theme.withTransparent(true)
    }

    private var diagramSize: CGSize {
        guard diagramBounds.width > 0, diagramBounds.height > 0 else {
            return CGSize(width: 360, height: 190)
        }
        return CGSize(
            width: max(360, ceil(diagramBounds.width)),
            height: max(190, ceil(diagramBounds.height))
        )
    }

    private var scaledHeight: CGFloat {
        diagramSize.height * zoom
    }

    private var containerHeight: CGFloat {
        min(560, max(190, scaledHeight + 32))
    }
}

/// One rendered value per mounted block. Unrelated layout/copy-button updates
/// must not rerun syntax highlighting; streamed source or appearance changes
/// replace the value, rather than accumulating historical token prefixes.
@MainActor
final class MacInlineCodeHighlightCache {
    private struct Key: Equatable {
        let source: String
        let fileExtension: String
        let dark: Bool
    }
    private var entry: (key: Key, text: AttributedString)?
    private(set) var renderCount = 0

    /// Minimum interval between full highlight passes while a block is still streaming.
    static let streamingInterval: TimeInterval = 0.3
    private var lastRenderAt: Date?

    func text(source: String, fileExtension: String, dark: Bool, streaming: Bool = false,
              now: Date = Date()) -> AttributedString {
        let key = Key(source: source, fileExtension: fileExtension, dark: dark)
        if let entry, entry.key == key { return entry.text }
        // Throttle: reuse the previous highlight while streaming; the final (non-streaming)
        // pass always performs the full highlight.
        if streaming, let entry, entry.key.fileExtension == fileExtension, entry.key.dark == dark,
           let last = lastRenderAt, now.timeIntervalSince(last) < Self.streamingInterval {
            return entry.text
        }
        lastRenderAt = now
        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
        let document = MacCodeReferenceDocument(
            url: URL(fileURLWithPath: "/inline.\(fileExtension)"),
            lines: normalized.components(separatedBy: "\n"),
            byteCount: normalized.utf8.count, encodingName: "UTF-8")
        let text = AttributedString(MacCodeSyntaxHighlighter.attributedText(
            for: document, targetLine: nil,
            appearance: NSAppearance(named: dark ? .darkAqua : .aqua)))
        entry = (key, text)
        renderCount += 1
        return text
    }
}

private struct MacCodeBlockView: View {
    let language: String
    let source: String
    var streaming = false
    var animatesInitialContent = true
    var suppressReveal = false
    @State private var copied = false
    @State private var copyFailed = false
    @State private var feedbackID = UUID()
    @State private var highlightCache = MacInlineCodeHighlightCache()
    @Environment(\.colorScheme) private var colorScheme

    private var fileExtension: String {
        switch language.lowercased() {
        case "python", "py": return "py"
        case "javascript", "js": return "js"
        case "typescript", "ts": return "ts"
        case "jsx": return "jsx"
        case "tsx": return "tsx"
        case "shell", "bash", "zsh", "sh": return "sh"
        case "swift": return "swift"
        case "ruby", "rb": return "rb"
        case "yaml", "yml": return "yaml"
        case "toml": return "toml"
        case "json": return "json"
        case "rust", "rs": return "rs"
        case "c++", "cpp": return "cpp"
        default: return language.lowercased().isEmpty ? "txt" : language.lowercased()
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(language.isEmpty ? "CODE" : language.uppercased())
                    .font(.system(size: 10, weight: .semibold, design: .rounded))
                    .foregroundStyle(.secondary)
                    .tracking(0.6)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2.5)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                Spacer()
                Button {
                    NSPasteboard.general.clearContents()
                    guard NSPasteboard.general.setString(source, forType: .string) else { copied = false; feedbackID = UUID(); copyFailed = true; return }
                    withAnimation(.easeOut(duration: MacDesignTokens.Motion.selection)) {
                        copied = true
                    }
                    feedbackID = UUID()
                    let feedback = feedbackID
                    Task { @MainActor in
                        do { try await Task.sleep(for: .seconds(1.2)) } catch { return }
                        guard feedbackID == feedback else { return }
                        withAnimation(.easeOut(duration: MacDesignTokens.Motion.selection)) {
                            copied = false
                        }
                    }
                } label: {
                    Label(
                        copied ? String(localized: "Copied") : String(localized: "Copy Code"),
                        systemImage: copied ? "checkmark" : "doc.on.doc"
                    )
                        .font(.system(size: 10.5, weight: .medium))
                        .contentTransition(.symbolEffect(.replace))
                }
                .buttonStyle(MacActionButtonStyle())
                .foregroundStyle(copied ? MacDesignColor.success : Color.secondary)
            }
            .padding(.horizontal, 11)
            .padding(.vertical, 4)
            .frame(minHeight: 36)
            .background(Color.primary.opacity(0.045))

            Rectangle()
                .fill(Color.primary.opacity(0.08))
                .frame(height: 0.5)

            ScrollView(.horizontal, showsIndicators: true) {
                let attributed = highlightCache.text(source: source, fileExtension: fileExtension,
                                                     dark: colorScheme == .dark, streaming: streaming)
                MacStreamingInlineText(content: MacInlineMarkdownContent(pieces: [.attributed(attributed)]),
                                       streaming: streaming, suppressReveal: suppressReveal,
                                       visiblePrefixCount: animatesInitialContent ? 0 : attributed.characters.count)
                .textSelection(.enabled)
                .fixedSize(horizontal: true, vertical: true)
                .padding(.horizontal, 13)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .onChange(of: source) { _, _ in feedbackID = UUID(); copied = false }
        .alert(String(localized: "Nola could not update the clipboard."), isPresented: $copyFailed) {
            Button("OK", role: .cancel) {}
        }
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .stroke(Color.primary.opacity(0.10), lineWidth: 0.75)
        }
    }
}


/// Publish only the current native render's measurements. The package wrapper
/// queues uncorrelated callbacks that can reset a newer diagram's geometry.
private struct MacStableMermaidDiagram: NSViewRepresentable {
    let source: String
    let theme: DiagramTheme
    @Binding var parseError: Error?
    @Binding var diagramBounds: CGRect
    @Binding var measuredSource: String?

    final class Coordinator {
        var generation = 0
        var publishedGeneration = -1
    }
    func makeCoordinator() -> Coordinator { Coordinator() }
    func makeNSView(context: Context) -> MermaidView { MermaidView() }
    func updateNSView(_ view: MermaidView, context: Context) {
        var changed = false
        if view.theme != theme { view.theme = theme; changed = true }
        if view.source != source { view.source = source; changed = true }
        if changed { context.coordinator.generation += 1 }
        let generation = context.coordinator.generation
        guard context.coordinator.publishedGeneration != generation else { return }
        context.coordinator.publishedGeneration = generation
        let coordinator = context.coordinator
        let bounds = view.diagramBounds
        let error = view.parseError
        DispatchQueue.main.async {
            guard coordinator.generation == generation else { return }
            parseError = error
            if !bounds.isEmpty, diagramBounds != bounds { diagramBounds = bounds }
            measuredSource = source
        }
    }
    static func dismantleNSView(_ view: MermaidView, coordinator: Coordinator) {
        coordinator.generation += 1
    }
}

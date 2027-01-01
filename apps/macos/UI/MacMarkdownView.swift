// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Renders completed assistant Markdown with native typography and desktop code blocks.

import AppKit
import SwiftUI
import SwiftMath

enum MacMarkdownTypography {
    static let bodySize: CGFloat = 15.5
    private static let serifBodyFonts = Dictionary(uniqueKeysWithValues: Script.allCases.map {
        ($0, serifProseFont(size: 16.5, script: $0))
    })
    static var secondaryFont: Font { proseFont(size: secondaryBodySize) }

    private nonisolated enum Script: CaseIterable {
        case simplified, traditional, japanese, korean

        static func resolve(_ text: String) -> Script {
            // Kana and Hangul disambiguate shared Han characters in a paragraph.
            for scalar in text.unicodeScalars {
                switch scalar.value {
                case 0x3041...0x3096, 0x30A1...0x30FA, 0xFF66...0xFF9D: return .japanese
                case 0xAC00...0xD7A3, 0x1100...0x11FF, 0x3131...0x318E: return .korean
                default: continue
                }
            }
            switch Bundle.main.preferredLocalizations.first ?? "" {
            case "ja": return .japanese
            case "ko": return .korean
            case "zh-Hant", "zh-TW", "zh-HK": return .traditional
            default: return .simplified
            }
        }
    }

    static func bodyFont(_ text: String, preference: AppleReadingFontPreference = .current, scale: CGFloat = AppleFontScalePreference.current.multiplier) -> Font {
        switch preference {
        case .system: .system(size: bodySize * scale, weight: .regular, design: .default)
        case .serif: abs(scale - 1.0) < 0.001
            ? (serifBodyFonts[.resolve(text)] ?? serifProseFont(size: 16.5, script: .resolve(text)))
            : serifProseFont(size: 16.5 * scale, script: .resolve(text))
        case .mono: .system(size: (bodySize - 1) * scale, weight: .regular, design: .monospaced)
        }
    }

    static func proseFont(size: CGFloat, bold: Bool = false, text: String = "", preference: AppleReadingFontPreference = .current, scale: CGFloat = 1.0) -> Font {
        let scaled = size * scale
        switch preference {
        case .system: return .system(size: scaled, weight: bold ? .semibold : .regular, design: .default)
        case .serif: return serifProseFont(size: scaled, bold: bold, script: .resolve(text))
        case .mono: return .system(size: max(12, scaled - 1), weight: bold ? .semibold : .regular, design: .monospaced)
        }
    }

    private nonisolated struct SerifProseCacheKey: Hashable {
        let sizeTenths: Int
        let bold: Bool
        let script: Script
    }

    private nonisolated(unsafe) static var serifProseCache: [SerifProseCacheKey: Font] = [:]
    private static let serifProseCacheLock = NSLock()

    private static func serifProseFont(size: CGFloat, bold: Bool = false, script: Script) -> Font {
        let key = SerifProseCacheKey(sizeTenths: Int((size * 10).rounded()), bold: bold, script: script)
        serifProseCacheLock.lock()
        if let cached = serifProseCache[key] { serifProseCacheLock.unlock(); return cached }
        serifProseCacheLock.unlock()

        let latinNames = bold ? ["TimesNewRomanPS-BoldMT", "Georgia-Bold"] : ["TimesNewRomanPSMT", "Georgia"]
        let cjkNames: [String] = switch script {
        case .japanese: bold ? ["HiraMinProN-W6", "STSongti-SC-Bold", "AppleMyungjo"] : ["HiraMinProN-W3", "STSongti-SC-Regular", "AppleMyungjo"]
        case .korean: bold ? ["NanumMyeongjoBold", "AppleMyungjo", "STSongti-SC-Bold"] : ["NanumMyeongjo", "AppleMyungjo", "STSongti-SC-Regular"]
        case .traditional: bold ? ["STSongti-TC-Bold", "HiraMinProN-W6", "AppleMyungjo"] : ["STSongti-TC-Regular", "HiraMinProN-W3", "AppleMyungjo"]
        case .simplified: bold ? ["STSongti-SC-Bold", "HiraMinProN-W6", "AppleMyungjo"] : ["STSongti-SC-Regular", "HiraMinProN-W3", "AppleMyungjo"]
        }
        let cascade = cjkNames.compactMap { NSFont(name: $0, size: size)?.fontDescriptor }
        let resolved: Font
        if let latinFont = latinNames.lazy.compactMap({ NSFont(name: $0, size: size) }).first {
            let descriptor = cascade.isEmpty ? latinFont.fontDescriptor : latinFont.fontDescriptor.addingAttributes([.cascadeList: cascade])
            resolved = Font(NSFont(descriptor: descriptor, size: size) ?? latinFont)
        } else if let cjkFont = cjkNames.lazy.compactMap({ NSFont(name: $0, size: size) }).first {
            resolved = Font(cjkFont)
        } else {
            // Never fall back to Font.Design.serif (.NewYork), which renders CJK commas/periods at 1.5em.
            resolved = Font(NSFont.systemFont(ofSize: size, weight: bold ? .bold : .regular))
        }
        serifProseCacheLock.lock(); serifProseCache[key] = resolved; serifProseCacheLock.unlock()
        return resolved
    }

    static let lineSpacing: CGFloat = 6
    static let blockSpacing: CGFloat = 14
    static let listItemSpacing: CGFloat = 8
    static let headingBottomSpacing: CGFloat = 6
    static let inlineCodeSize: CGFloat = 13.5
    static let secondaryBodySize: CGFloat = 15
    static func headingSize(_ level: Int) -> CGFloat {
        switch level { case 1: 24; case 2: 21; case 3: 18; default: bodySize }
    }
    static func headingTracking(_ level: Int) -> CGFloat {
        switch level { case 1: -0.45; case 2: -0.32; case 3: -0.20; default: -0.08 }
    }
    static func headingTopSpacing(_ level: Int) -> CGFloat {
        level <= 2 ? 22 : 20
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
        scroll.contentView.drawsBackground = false
        scroll.automaticallyAdjustsContentInsets = false
        scroll.contentInsets = NSEdgeInsetsZero
        let initialBounds = scroll.contentView.bounds.width > 0 ? scroll.contentView.bounds : NSRect(x: 0, y: 0, width: 480, height: 240)
        // Explicit TextKit 1 stack up front (never trigger TextKit 2 -> 1 fallback).
        let textStorage = NSTextStorage()
        let layoutManager = NSLayoutManager()
        layoutManager.allowsNonContiguousLayout = false
        let textContainer = NSTextContainer(size: NSSize(width: max(120, initialBounds.width - 24), height: CGFloat.greatestFiniteMagnitude))
        textContainer.widthTracksTextView = true
        layoutManager.addTextContainer(textContainer)
        textStorage.addLayoutManager(layoutManager)
        let view = MacResponseSelectionTextView(frame: initialBounds, textContainer: textContainer)
        view.drawsBackground = false; view.isVerticallyResizable = true; view.isHorizontallyResizable = false
        view.autoresizingMask = [.width]
        view.isEditable = false; view.isSelectable = true; view.isRichText = false
        let font = NSFont.preferredFont(forTextStyle: .body, options: [:])
        let paragraph = NSMutableParagraphStyle()
        paragraph.lineSpacing = font.pointSize * 0.24
        view.defaultParagraphStyle = paragraph
        view.font = font; view.textColor = .labelColor
        view.markedTextAttributes = [
            .font: font, .foregroundColor: NSColor.labelColor,
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .underlineColor: NSColor.controlAccentColor
        ]
        view.appearance = NSAppearance(named: context.environment.colorScheme == .dark ? .darkAqua : .aqua)
        view.textContainerInset = NSSize(width: 12, height: 12); view.string = text
        layoutManager.ensureLayout(for: textContainer)
        scroll.documentView = view
        return scroll
    }

    func updateNSView(_ scroll: NSScrollView, context: Context) {
        guard let view = scroll.documentView as? NSTextView else { return }
        let targetAppearance = NSAppearance(named: context.environment.colorScheme == .dark ? .darkAqua : .aqua)
        if view.appearance?.name != targetAppearance?.name {
            view.appearance = targetAppearance
            view.textColor = .labelColor
        }
        if view.string != text {
            view.string = text
            if let container = view.textContainer { view.layoutManager?.ensureLayout(for: container) }
            view.scrollRangeToVisible(NSRange(location: 0, length: 0))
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
    enum Mode: Int { case literal, streaming, document }

    private final class Entry {
        let source: String
        let value: AttributedString
        init(_ source: String, _ value: AttributedString) { self.source = source; self.value = value }
    }

    private final class ContentEntry {
        let source: String
        let value: MacInlineMarkdownContent
        init(_ source: String, _ value: MacInlineMarkdownContent) { self.source = source; self.value = value }
    }

    private static let entries: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>(); cache.countLimit = 4096; cache.totalCostLimit = 16 * 1_024 * 1_024; return cache
    }()

    private static let contentEntries: NSCache<NSString, ContentEntry> = {
        let cache = NSCache<NSString, ContentEntry>(); cache.countLimit = 4096; cache.totalCostLimit = 16 * 1_024 * 1_024; return cache
    }()

    private static func cacheKey(mode: Mode, scaleBucket: Int, source: String, bytes: Int) -> NSString? {
        guard mode != .streaming, bytes <= 32_768 else { return nil }
        return "\(mode.rawValue):\(scaleBucket):\(source.hashValue):\(bytes)" as NSString
    }

    static func parse(_ source: String, mode: Mode, fontScale: CGFloat = AppleFontScalePreference.current.multiplier) -> AttributedString {
        let bytes = source.utf8.count
        let key = cacheKey(mode: mode, scaleBucket: Int((fontScale * 100).rounded()), source: source, bytes: bytes)
        if let key, let entry = entries.object(forKey: key), entry.source == source { return entry.value }

        var markdown = MacMarkdownMath.lineBreaks(source)
        switch mode {
        case .literal: break
        case .streaming: markdown = MacMarkdownInlinePreprocessor.prepare(MacMarkdownParser.preservingSoftBreaks(in: markdown), repairingIncompleteSyntax: true)
        case .document: markdown = MacMarkdownInlinePreprocessor.prepare(MacMarkdownParser.preservingSoftBreaks(in: markdown), repairingIncompleteSyntax: false)
        }
        markdown = AppleInlineReferenceStyle.delimitBareWebURLs(markdown)
        var value = AttributedString(inlineMarkdown: markdown) ?? AttributedString(source)
        for run in Array(value.runs) where run.inlinePresentationIntent?.contains(.code) == true {
            value[run.range].font = .system(size: MacMarkdownTypography.inlineCodeSize * fontScale, design: .monospaced)
            value[run.range].backgroundColor = Color.primary.opacity(0.06)
        }
        value = AppleInlineReferenceStyle.applying(to: value, color: AppleInlineReferenceStyle.linkColor)
        if let key {
            entries.setObject(Entry(source, value), forKey: key, cost: bytes * 2 + markdown.utf8.count * 2 + value.runs.count * 256)
        }
        return value
    }

    static func renderMath(latex: String, display: Bool, fontScale: CGFloat = 1.0) -> (image: NSImage, baselineOffset: CGFloat)? {
        AppleMathRenderer.renderMath(latex: latex, display: display, fontScale: fontScale)
    }

    static func text(_ source: String, mode: Mode, fontScale: CGFloat = AppleFontScalePreference.current.multiplier) -> Text {
        content(source, mode: mode, fontScale: fontScale).text(reveals: [])
    }

    static func content(_ source: String, mode: Mode, fontScale: CGFloat = AppleFontScalePreference.current.multiplier) -> MacInlineMarkdownContent {
        let bytes = source.utf8.count
        let key = cacheKey(mode: mode, scaleBucket: Int((fontScale * 100).rounded()), source: source, bytes: bytes)
        if let key, let cached = contentEntries.object(forKey: key), cached.source == source { return cached.value }

        let (template, equations) = MacMarkdownMath.template(source)
        let attributed = parse(template, mode: mode, fontScale: fontScale)
        var start = attributed.startIndex
        var pieces: [MacInlineMarkdownContent.Piece] = []
        for equation in equations {
            guard let range = attributed.range(of: equation.placeholder) else { continue }
            let replacement: Text
            if let rendered = renderMath(latex: equation.latex, display: equation.display, fontScale: fontScale) {
                replacement = Text(Image(nsImage: rendered.image).renderingMode(.template)).baselineOffset(rendered.baselineOffset)
            } else {
                replacement = Text(equation.original).font(.system(size: 13.5 * fontScale, design: .monospaced))
            }
            pieces.append(.attributed(AttributedString(attributed[start..<range.lowerBound])))
            pieces.append(.attachment(replacement))
            start = range.upperBound
        }
        pieces.append(.attributed(AttributedString(attributed[start..<attributed.endIndex])))
        let result = MacInlineMarkdownContent(pieces: pieces)
        if let key { contentEntries.setObject(ContentEntry(source, result), forKey: key, cost: bytes * 2 + pieces.count * 256) }
        return result
    }
}

/// Cache completed text partitions only. Streaming text bypasses this cache.
/// Keyed by `(source.hashValue, source.utf8.count)` with exact source verification
/// to avoid bridging full markdown strings on lookup while preventing collisions.
@MainActor
enum MacMarkdownTextBlockCache {
    private final class Entry {
        let source: String
        let blocks: [MacMarkdownTextBlock]
        init(_ source: String, _ blocks: [MacMarkdownTextBlock]) { self.source = source; self.blocks = blocks }
    }

    private static let entries: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 512
        cache.totalCostLimit = 12 * 1_024 * 1_024
        return cache
    }()

    static func parse(
        _ source: String,
        cacheable: Bool,
        parser: @MainActor (String) -> [MacMarkdownTextBlock] = MacMarkdownTextParser.parse
    ) -> [MacMarkdownTextBlock] {
        let bytes = source.utf8.count
        let key: NSString? = cacheable && bytes <= 128 * 1_024
            ? "\(source.hashValue):\(bytes)" as NSString
            : nil
        if let key, let entry = entries.object(forKey: key), entry.source == source {
            return entry.blocks
        }
        let blocks = parser(source)
        if let key {
            entries.setObject(Entry(source, blocks), forKey: key, cost: max(1, bytes * 2))
        }
        return blocks
    }

    static func removeAll() { entries.removeAllObjects() }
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
    let renderedText: String
    let renderedCharacterCount: Int

    init(pieces: [Piece]) {
        self.pieces = pieces
        let joined = pieces.map {
            switch $0 {
            case .attributed(let value): String(value.characters)
            case .attachment: "\u{FFFC}"
            }
        }.joined()
        self.renderedText = joined
        self.renderedCharacterCount = joined.count
    }

    func text(reveals: [AppleInlineAppendRevealState.Segment]) -> Text {
        var output = Text(verbatim: "")
        var offset = 0
        var remaining = reveals[...]
        for piece in pieces {
            if remaining.isEmpty {
                switch piece {
                case .attachment(let text): output = output + text
                case .attributed(let value): output = output + Text(value)
                }
                continue
            }
            let end = offset + piece.count
            switch piece {
            case .attachment(let text):
                if let reveal = remaining.first, reveal.range.contains(offset) {
                    output = output + text.customAttribute(ApplePhraseRevealAttribute(id: reveal.id))
                } else { output = output + text }
            case .attributed(let value):
                if let next = remaining.first, next.range.lowerBound >= end {
                    output = output + Text(value)
                    offset = end
                    continue
                }
                // Walk forward once, including when a reveal crosses links,
                // emphasized runs or an inline math attachment.
                let characters = value.characters
                var start = value.startIndex
                var cursor = offset
                for reveal in remaining {
                    guard reveal.range.lowerBound < end else { break }
                    let lower = max(cursor, reveal.range.lowerBound)
                    let upper = min(end, reveal.range.upperBound)
                    if cursor < lower {
                        let next = characters.index(start, offsetBy: lower - cursor)
                        output = output + Text(AttributedString(value[start..<next]))
                        start = next
                    }
                    if lower < upper {
                        let next = characters.index(start, offsetBy: upper - lower)
                        output = output + Text(AttributedString(value[start..<next]))
                            .customAttribute(ApplePhraseRevealAttribute(id: reveal.id))
                        start = next
                    }
                    cursor = max(cursor, upper)
                }
                if cursor < end { output = output + Text(AttributedString(value[start...])) }
            }
            offset = end
            while let first = remaining.first, first.range.upperBound <= end { remaining.removeFirst() }
        }
        return output
    }
}

private struct MacStreamingInlineText: View {
    let content: MacInlineMarkdownContent
    let streaming: Bool
    var suppressReveal = false
    var visiblePrefixCount = 0
    @State private var everStreamed = false

    var body: some View {
        if (!streaming && !everStreamed) || suppressReveal {
            content.text(reveals: [])
        } else {
            AppleStreamingInlineText(renderedText: content.renderedText,
                streaming: streaming,
                visiblePrefixCount: visiblePrefixCount) {
                content.text(reveals: $0)
            }
            .onAppear {
                if streaming && !everStreamed { everStreamed = true }
            }
            .onChange(of: streaming, initial: true) { _, active in
                if active && !everStreamed { everStreamed = true }
            }
        }
    }
}

struct MacMarkdownView: View {
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    let markdown: String
    let isStreaming: Bool
    let animatesAppends: Bool
    var animatesInitialContent = true
    var suppressReveal = false
    @State private var usesStreamingHost: Bool

    init(
        markdown: String,
        isStreaming: Bool,
        animatesAppends: Bool,
        animatesInitialContent: Bool = true,
        suppressReveal: Bool = false
    ) {
        self.markdown = markdown
        self.isStreaming = isStreaming
        self.animatesAppends = animatesAppends
        self.animatesInitialContent = animatesInitialContent
        self.suppressReveal = suppressReveal
        _usesStreamingHost = State(initialValue: isStreaming)
    }

    private var readingFont: AppleReadingFontPreference {
        AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system
    }

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    var body: some View {
        let activeFont = readingFont
        let activeScale = fontScale
        // Historical/completed messages take the direct cached document path.
        // Live streaming messages stay inside MacStreamingMarkdownHostView even
        // after `isStreaming` becomes false so completion seals in place with
        // zero subtree teardown and zero vertical jump.
        if !isStreaming && !usesStreamingHost {
            VStack(alignment: .leading, spacing: MacMarkdownTypography.blockSpacing) {
                MacMarkdownDocumentView(source: markdown, cacheable: true,
                    repairsIncompleteInlineSyntax: false, animatesAppends: false,
                    animatesInitialContent: false, suppressReveal: true,
                    readingFont: activeFont, fontScale: activeScale)
                .equatable()
            }
            .fontDesign(nil)
            .frame(maxWidth: .infinity, alignment: .leading)
            .macMarkdownWebLinks()
            .transaction { $0.animation = nil }
        } else {
            MacStreamingMarkdownHostView(
                markdown: markdown,
                isStreaming: isStreaming,
                animatesAppends: animatesAppends,
                animatesInitialContent: animatesInitialContent,
                suppressReveal: suppressReveal,
                readingFont: activeFont,
                fontScale: activeScale
            )
            .onChange(of: isStreaming, initial: true) { _, streaming in
                if streaming && !usesStreamingHost { usesStreamingHost = true }
            }
        }
    }
}

/// Publishing from inside a timeline update can keep SwiftUI laying out the
/// growing paragraph in the same transaction, starving input and Run events.
/// Hand the latest frame time to the main queue after the update has unwound.
@MainActor
private final class MacMarkdownFrameDelivery {
    private var pending: Date?

    func schedule(_ date: Date, for presentation: AppleMarkdownPresentationScheduler) {
        let scheduled = pending != nil
        pending = date
        guard !scheduled else { return }
        DispatchQueue.main.async { [weak self, weak presentation] in
            guard let self, let date = self.pending else { return }
            self.pending = nil
            presentation?.tick(at: date)
        }
    }

    func cancel() { pending = nil }
}

private struct MacStreamingMarkdownHostView: View {
    let markdown: String
    let isStreaming: Bool
    let animatesAppends: Bool
    let animatesInitialContent: Bool
    let suppressReveal: Bool
    let readingFont: AppleReadingFontPreference
    let fontScale: CGFloat
    @State private var hasMounted = false
    @State private var frames = MacMarkdownFrameDelivery()
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(markdown: String, isStreaming: Bool, animatesAppends: Bool, animatesInitialContent: Bool,
         suppressReveal: Bool, readingFont: AppleReadingFontPreference, fontScale: CGFloat) {
        self.markdown = markdown
        self.isStreaming = isStreaming
        self.animatesAppends = animatesAppends
        self.animatesInitialContent = animatesInitialContent
        self.suppressReveal = suppressReveal
        self.readingFont = readingFont
        self.fontScale = fontScale
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: markdown, isStreaming: isStreaming)))
    }

    private func partitionSpacing(before current: String, after previous: String) -> CGFloat {
        let prevTrimmed = previous.trimmingCharacters(in: .whitespacesAndNewlines)
        let currTrimmed = current.trimmingCharacters(in: .whitespacesAndNewlines)
        let prevLines = prevTrimmed.split(separator: "\n", omittingEmptySubsequences: true)
        let prevFirstLine = prevLines.first.map(String.init) ?? ""
        let prevLastLine = prevLines.last.map(String.init) ?? ""
        let currFirstLine = currTrimmed.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init) ?? ""

        func headingLevel(_ line: String) -> Int? {
            let t = line.trimmingCharacters(in: .whitespaces)
            let hashes = t.prefix { $0 == "#" }
            guard (1...6).contains(hashes.count), t.dropFirst(hashes.count).first == " " else { return nil }
            return hashes.count
        }
        func isListLine(_ line: String) -> Bool {
            let t = line.trimmingCharacters(in: .whitespaces)
            if t.hasPrefix("- ") || t.hasPrefix("* ") || t.hasPrefix("+ ") { return true }
            let digits = t.prefix { $0.isASCII && $0.isNumber }
            guard !digits.isEmpty, digits.count <= 9 else { return false }
            let rest = t.dropFirst(digits.count)
            guard let marker = rest.first, marker == "." || marker == ")" else { return false }
            return rest.dropFirst().first == " " || rest.dropFirst().first == "\t"
        }

        if headingLevel(prevLastLine) != nil {
            return MacMarkdownTypography.headingBottomSpacing
        }
        if let level = headingLevel(currFirstLine) {
            return MacMarkdownTypography.headingTopSpacing(level)
        }
        if (isListLine(prevFirstLine) || isListLine(prevLastLine)) && isListLine(currFirstLine) {
            return MacMarkdownTypography.listItemSpacing
        }
        return MacMarkdownTypography.blockSpacing
    }

    var body: some View {
        let inputSnapshot = AppleMarkdownRenderSnapshot(content: markdown, isStreaming: isStreaming)
        let liveStreaming = presentation.snapshot.isStreaming
        let settling = !liveStreaming
        let renderedBlocks = presentation.buffer.renderBlocks(settleTail: settling).compactMap { block -> (id: String, source: String, isMutableTail: Bool)? in
            let stabilizedSource = block.isMutableTail
                ? AppleStreamingMarkdownTailNormalizer.stabilize(block.markdown)
                : block.markdown
            guard !stabilizedSource.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return nil }
            return (block.id, stabilizedSource, block.isMutableTail)
        }
        // Use the exact same inter-block spacing rules as MacMarkdownDocumentView
        // and seal the final partition in place on completion for 0pt vertical jump.
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(renderedBlocks.enumerated()), id: \.element.id) { index, item in
                MacMarkdownDocumentView(
                    source: item.source,
                    cacheable: !item.isMutableTail,
                    repairsIncompleteInlineSyntax: item.isMutableTail,
                    animatesAppends: item.isMutableTail && (animatesAppends || liveStreaming),
                    animatesInitialContent: (hasMounted || animatesInitialContent) && (item.isMutableTail || index >= presentation.initialBlockCount),
                    suppressReveal: suppressReveal,
                    readingFont: readingFont,
                    fontScale: fontScale
                )
                .equatable()
                .padding(.top, index == 0 ? 0 : partitionSpacing(before: item.source, after: renderedBlocks[index - 1].source))
            }
        }
        .fontDesign(nil)
        .frame(maxWidth: .infinity, alignment: .leading)
        .macMarkdownWebLinks()
        .background {
            // Native 60/120Hz display-linked cursor driver. Mounted only while
            // buffered streaming characters remain to reveal (0% CPU when idle).
            if presentation.needsFrameTick {
                TimelineView(.animation) { timeline in
                    Color.clear
                        .onChange(of: timeline.date) { _, now in
                            frames.schedule(now, for: presentation)
                        }
                }
                .frame(width: 0, height: 0)
            }
        }
        .onChange(of: inputSnapshot) { _, next in
            presentation.submit(next)
        }
        .onAppear {
            hasMounted = true
            presentation.submit(inputSnapshot)
        }
        .onDisappear {
            frames.cancel()
            presentation.cancel()
        }
        .transaction { $0.animation = nil }
    }
}

struct MacAssistantPresentationView: View {
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    let nodes: [MacAssistantTextNode]
    let animateNewNodes: Bool
    let contentIsFinal: Bool
    var suppressReveal = false
    var animatesInitialContent = true
    var previouslyRevealedNodeIDs: Set<UUID> = []
    var mutableNodeID: UUID? = nil

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    var body: some View {
        VStack(alignment: .leading, spacing: MacMarkdownTypography.blockSpacing) {
            ForEach(renderGroups) { group in
                switch group.content {
                case .phrases(let phrases):
                    MacMarkdownView(markdown: phrases.map(\.text).joined(),
                        isStreaming: !contentIsFinal, animatesAppends: animateNewNodes && !contentIsFinal,
                        animatesInitialContent: animatesInitialContent && !phrases.allSatisfy { previouslyRevealedNodeIDs.contains($0.id) },
                        suppressReveal: suppressReveal)
                case .block(let node):
                    renderedBlock(node)
                }
            }
        }
        .fontDesign(nil)
        .frame(maxWidth: .infinity, alignment: .leading)
        .macMarkdownWebLinks()
    }

    private var renderGroups: [MacAssistantRenderGroup] {
        MacAssistantRenderGroup.make(from: nodes, settled: contentIsFinal)
    }

    private func inlineText(_ source: String) -> Text {
        MacInlineMarkdownCache.text(source, mode: .literal, fontScale: fontScale)
    }

    @ViewBuilder
    private func renderedBlock(_ node: MacAssistantTextNode) -> some View {
        switch node.kind {
        case .phrase:
            inlineText(node.text)
                .font(MacMarkdownTypography.bodyFont(
                    node.text,
                    preference: AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system,
                    scale: fontScale
                ))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
        case .markdownBlock:
            // A live structured node is still mutable. Rendering it with the
            // completed-document path exposes partial `**`, links and other
            // Markdown delimiters until the next transport delta arrives.
            // Keep structure native from its first visible frame and repair
            // only the renderer's transient copy; canonical text is untouched.
            MacMarkdownView(markdown: node.text, isStreaming: !contentIsFinal, animatesAppends: animateNewNodes && !contentIsFinal,
                            animatesInitialContent: animatesInitialContent && !previouslyRevealedNodeIDs.contains(node.id),
                            suppressReveal: suppressReveal)
        case .code(let language):
            if language.lowercased() == "svg", contentIsFinal || node.id != mutableNodeID {
                AppleSafeSvgDiagramView(source: node.text)
            } else {
                MacCodeBlockView(language: language, source: node.text, streaming: animateNewNodes,
                                 animatesInitialContent: animatesInitialContent && !previouslyRevealedNodeIDs.contains(node.id),
                                 suppressReveal: suppressReveal, fontScale: fontScale)
            }
        case .mermaid:
            MacMermaidBlockView(source: node.text, isStreaming: !contentIsFinal && node.id == mutableNodeID)
                .modifier(MacStreamingBlockRevealModifier(
                    shouldAnimate: animateNewNodes && animatesInitialContent && !previouslyRevealedNodeIDs.contains(node.id),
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

    static func make(from nodes: [MacAssistantTextNode], settled: Bool = false) -> [MacAssistantRenderGroup] {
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
            if node.kind == .phrase || (settled && node.kind == .markdownBlock) {
                if !settled, let phraseBlockID, phraseBlockID != node.blockID { flushPhrases() }
                phraseBlockID = phraseBlockID ?? node.blockID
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
    var readingFont: AppleReadingFontPreference = .system
    var fontScale: CGFloat = 1.0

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
        .fontDesign(nil)
        .textSelection(.enabled)
        .tint(MacDesignColor.info)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func spacing(before block: MacMarkdownTextBlock, after previous: MacMarkdownTextBlock) -> CGFloat {
        if case .heading = previous {
            return MacMarkdownTypography.headingBottomSpacing
        }
        if case .heading(let level, _) = block {
            return MacMarkdownTypography.headingTopSpacing(level)
        }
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
                .font(MacMarkdownTypography.proseFont(size: MacMarkdownTypography.headingSize(level), bold: true, text: text, preference: readingFont, scale: fontScale))
                .tracking(MacMarkdownTypography.headingTracking(level))
                .frame(maxWidth: MacDesignTokens.Layout.chatProseMaxWidth, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)

        case .paragraph(let text):
            inlineText(text)
                .font(MacMarkdownTypography.bodyFont(text, preference: readingFont, scale: fontScale))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
                .frame(maxWidth: MacDesignTokens.Layout.chatProseMaxWidth, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)

        case .listItem(let marker, let children):
            HStack(alignment: .top, spacing: 7) {
                Text(marker)
                    .font(MacMarkdownTypography.bodyFont(marker, preference: readingFont, scale: fontScale).monospacedDigit())
                    .foregroundStyle(.secondary)
                    .frame(minWidth: 22, alignment: .trailing)
                nested(children)
            }

        case .footnote(let label, let text):
            listRow(marker: "[\(label)]", text: text, depth: 0, size: 13)
                .foregroundStyle(.secondary)

        case .quote(let children):
            nested(children)
                .font(MacMarkdownTypography.proseFont(size: MacMarkdownTypography.secondaryBodySize, preference: readingFont, scale: fontScale))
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
            } else if repairsIncompleteInlineSyntax && source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                // Wait for the first code line before mounting an empty fenced box
                // so streaming does not flash a blank line-1 frame.
                EmptyView()
            } else {
                MacCodeBlockView(language: language, source: source, streaming: animatesAppends,
                                 animatesInitialContent: animatesInitialContent, suppressReveal: suppressReveal,
                                 fontScale: fontScale)
            }

        case .mermaid(let source):
            MacMermaidBlockView(source: source, isStreaming: repairsIncompleteInlineSyntax)

        case .mathBlock(let latex):
            MacMathBlockView(latex: latex, fontScale: fontScale)

        case .divider:
            Divider()
                .opacity(0.55)
                .padding(.vertical, 3)

        case .table(let table):
            MacTableBlockView(table: table) { maxColumnWidth in
                tableGrid(table, maxColumnWidth: maxColumnWidth)
            }
        }
    }

    private func inlineText(_ source: String) -> some View {
        let content = MacInlineMarkdownCache.content(
            source,
            mode: repairsIncompleteInlineSyntax ? .streaming : .document,
            fontScale: fontScale
        )
        return MacStreamingInlineText(content: content, streaming: animatesAppends,
                                      suppressReveal: suppressReveal,
                                      visiblePrefixCount: animatesInitialContent ? 0 : content.renderedCharacterCount)
    }

    private func nested(_ children: [MacMarkdownTextBlock]) -> AnyView {
        AnyView(MacMarkdownDocumentView(source: "", cacheable: cacheable,
            repairsIncompleteInlineSyntax: repairsIncompleteInlineSyntax,
            animatesAppends: animatesAppends, animatesInitialContent: animatesInitialContent,
            suppressReveal: suppressReveal, parsedBlocks: children, readingFont: readingFont, fontScale: fontScale))
    }

    private func listRow(marker: String, text: String, depth: Int, size: CGFloat? = nil) -> some View {
        let markerFont: Font = if let size {
            MacMarkdownTypography.proseFont(size: size, bold: false, text: marker, preference: readingFont, scale: fontScale).monospacedDigit()
        } else {
            MacMarkdownTypography.bodyFont(marker, preference: readingFont, scale: fontScale).monospacedDigit()
        }
        let bodyFont: Font = if let size {
            MacMarkdownTypography.proseFont(size: size, bold: false, text: text, preference: readingFont, scale: fontScale)
        } else {
            MacMarkdownTypography.bodyFont(text, preference: readingFont, scale: fontScale)
        }
        return HStack(alignment: .firstTextBaseline, spacing: 7) {
            Text(marker)
                .font(markerFont)
                .foregroundStyle(Color.accentColor.opacity(0.82))
                .frame(minWidth: 22, alignment: .trailing)

            inlineText(text)
                .font(bodyFont)
                .lineSpacing(MacMarkdownTypography.lineSpacing)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.leading, CGFloat(depth) * 16)
    }

    private func tableGrid(_ table: AppleMarkdownTable, maxColumnWidth: CGFloat) -> some View {
        let headers = table.headers, rows = table.rows
        let font = readingFont.nsFont(size: 13.5 * fontScale)
        let widths = table.columnWidths(em: font.pointSize, padding: 14, limit: maxColumnWidth) {
            let title = MacMarkdownInlinePreprocessor.plainTextForWidthMeasurement($0)
            return (title as NSString).size(withAttributes: [.font: font]).width
        }
        return Grid(alignment: .topLeading, horizontalSpacing: 0, verticalSpacing: 0) {
            GridRow {
                ForEach(Array(headers.enumerated()), id: \.offset) { index, header in
                    tableCell(header, width: widths[index], alignment: table.alignment(at: index),
                              isHeader: true, isLastRow: rows.isEmpty)
                }
            }

            ForEach(Array(rows.enumerated()), id: \.offset) { rowIndex, row in
                GridRow {
                    ForEach(headers.indices, id: \.self) { index in
                        tableCell(
                            row.indices.contains(index) ? row[index] : "",
                            width: widths[index],
                            alignment: table.alignment(at: index),
                            isHeader: false,
                            isAlternatingRow: !rowIndex.isMultiple(of: 2),
                            isLastRow: rowIndex == rows.count - 1
                        )
                    }
                }
            }
        }
        // Grow the actual columns to fill the scroll viewport. Intrinsic widths
        // remain the lower bound so a wide table can still scroll horizontally.
        .containerRelativeFrame(.horizontal, alignment: .leading) { viewport, _ in
            max(viewport, widths.reduce(0, +))
        }
    }

    private func tableCell(_ source: String, width: CGFloat, alignment: AppleMarkdownColumnAlignment,
                           isHeader: Bool, isAlternatingRow: Bool = false, isLastRow: Bool = false) -> some View {
        inlineText(MacMarkdownInlinePreprocessor.normalizeTableCell(source))
            .font(MacMarkdownTypography.proseFont(size: isHeader ? 12.5 : 13.5, bold: isHeader, text: source, preference: readingFont, scale: fontScale).monospacedDigit())
            .foregroundStyle(.primary)
            .lineSpacing(isHeader ? 1.5 : 3)
            .lineLimit(nil)
            .multilineTextAlignment(alignment.textAlignment)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 14)
            .padding(.vertical, isHeader ? 9 : 10.5)
            .frame(minWidth: width, maxWidth: .infinity, minHeight: 36,
                   alignment: Alignment(horizontal: alignment.frameAlignment.horizontal, vertical: .top))
            .gridCellAnchor(.topLeading)
            .background(isHeader ? Color.primary.opacity(0.035) : (isAlternatingRow ? Color.primary.opacity(0.018) : Color.clear))
            .overlay(alignment: .bottom) {
                if !isLastRow { Rectangle().fill(Color.primary.opacity(isHeader ? 0.10 : 0.06)).frame(height: isHeader ? 0.75 : 0.5) }
            }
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
    case table(AppleMarkdownTable)
}

private struct MacMathBlockView: View {
    let latex: String
    var fontScale: CGFloat = 1.0
    @State private var copied = false
    @State private var isHovered = false
    @State private var copyResetTask: Task<Void, Never>?

    private var mathContent: some View {
        Group {
            if let rendered = MacInlineMarkdownCache.renderMath(latex: latex, display: true, fontScale: fontScale) {
                Image(nsImage: rendered.image)
                    .renderingMode(.template)
                    .foregroundStyle(.primary)
                    .accessibilityLabel(latex)
            } else {
                Text(latex)
                    .font(.system(size: 14 * fontScale, design: .monospaced))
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
        .onHover { next in
            if next && MacTranscriptScrollActivity.isScrolling { return }
            if isHovered != next { isHovered = next }
        }
        .onDisappear {
            copyResetTask?.cancel()
            copyResetTask = nil
        }
        .padding(.vertical, 2)
    }
}

enum MacMarkdownParser {
    static func preservingSoftBreaks(in source: String) -> String {
        AppleMarkdownDisplayNormalizer.preservingSoftLineBreaks(in: source, normalizeHTMLBreaks: false)
    }
}

private struct MarkdownToolbarButtonStyle: ButtonStyle {
    var copied = false
    @Environment(\.colorScheme) private var colorScheme

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(copied ? MacDesignColor.success :
                (colorScheme == .dark ? Color.white.opacity(0.8) : Color.black.opacity(0.68)))
            .padding(.horizontal, 6)
            .frame(height: 28)
            .contentShape(Rectangle())
            .opacity(configuration.isPressed ? 0.55 : 1)
    }
}

private struct MacTableBlockView<GridContent: View>: View {
    let table: AppleMarkdownTable
    @ViewBuilder let makeGrid: (_ maxColumnWidth: CGFloat) -> GridContent
    @State private var copied = false
    @State private var isExpanded = false
    @State private var copyReset: Task<Void, Never>?

    private var title: some View {
        Text(String(localized: "Table", table: "Chat"))
            .font(.body.weight(.medium))
            .foregroundStyle(.primary)
            .accessibilityAddTraits(.isHeader)
    }

    private func copyMarkdown() {
        if AppleMarkdownClipboard.copy(table.markdownSource) {
            copyReset?.cancel()
            copied = true
            copyReset = Task { @MainActor in
                do { try await Task.sleep(for: .seconds(1.5)) } catch { return }
                copied = false
            }
        }
    }

    private func copyButton(fontSize: CGFloat) -> some View {
        Button(action: copyMarkdown) {
            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                .font(.system(size: fontSize, weight: .medium))
                .contentTransition(.symbolEffect(.replace))
                .frame(width: 28, height: 28)
        }
        .buttonStyle(MarkdownToolbarButtonStyle(copied: copied))
        .help(copied ? String(localized: "Copied") : String(localized: "Copy"))
        .accessibilityLabel(copied ? String(localized: "Copied") : String(localized: "Copy"))
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 4) {
                title.padding(.leading, 4)
                Spacer(minLength: 0)
                copyButton(fontSize: 11.5)
                Button { isExpanded = true } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 11.5, weight: .medium))
                        .frame(width: 28, height: 28)
                }
                .buttonStyle(MarkdownToolbarButtonStyle())
                .help(String(localized: "Expand"))
                .accessibilityLabel(String(localized: "Expand"))
            }
            .padding(.horizontal, 10).padding(.vertical, 3).frame(minHeight: 34)
            Rectangle().fill(MacDesignColor.hairline).frame(height: 0.5)
            ScrollView(.horizontal, showsIndicators: true) { makeGrid(380) }.fixedSize(horizontal: false, vertical: true)
        }
        .background(MacDesignColor.panel)
        .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(MacDesignColor.hairline, lineWidth: 0.75) }
        .onDisappear { copyReset?.cancel(); copied = false }
        .sheet(isPresented: $isExpanded) {
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    title
                    Spacer(minLength: 0)
                    copyButton(fontSize: 12.5)
                    Button { isExpanded = false } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 12.5, weight: .semibold))
                            .frame(width: 28, height: 28)
                    }
                    .buttonStyle(MarkdownToolbarButtonStyle())
                    .help(String(localized: "Close"))
                    .accessibilityLabel(String(localized: "Close"))
                    .keyboardShortcut(.cancelAction)
                }
                .padding(.horizontal, 16).padding(.vertical, 10).background(Color.primary.opacity(0.035))
                Divider()
                ScrollView([.horizontal, .vertical], showsIndicators: true) { makeGrid(520) }
                    .defaultScrollAnchor(.topLeading)
                    .padding(16)
            }
            .presentationSizing(.page)
        }
    }
}

struct MacMermaidBlockView: View {
    let source: String
    var isStreaming = false

    var body: some View {
        AppleMermaidBlockView(source: source, isStreaming: isStreaming) {
            MacCodeBlockView(language: "mermaid", source: source)
        }
    }
}

/// Incremental per-line syntax highlighting cache for mounted code blocks.
/// Completed lines remain frozen in O(1) while streaming so every frame only
/// highlights the active tail line at native 60/120Hz without 300ms freezes.
@MainActor
final class MacInlineCodeHighlightCache {
    private struct Key: Equatable {
        let source: String
        let fileExtension: String
        let dark: Bool
        let scaleBucket: Int
    }
    private struct LineConfig: Equatable {
        let fileExtension: String
        let dark: Bool
        let scaleBucket: Int
        let lineNumberWidth: Int
    }
    private final class CachedEntry: NSObject {
        let source: String
        let text: AttributedString
        init(_ source: String, _ text: AttributedString) { self.source = source; self.text = text }
    }
    private static let sharedCache: NSCache<NSString, CachedEntry> = {
        let cache = NSCache<NSString, CachedEntry>()
        cache.countLimit = 512
        cache.totalCostLimit = 16 * 1_024 * 1_024
        return cache
    }()

    private var entry: (key: Key, text: AttributedString)?
    private var lineConfig: LineConfig?
    private var frozenLines: [(source: String, attributed: AttributedString)] = []
    private var frozenPrefix = AttributedString()
    private(set) var renderCount = 0

    private static func scaleFont(_ source: NSAttributedString, fontScale: CGFloat) -> NSAttributedString {
        guard abs(fontScale - 1.0) > 0.001 else { return source }
        let scaled = NSMutableAttributedString(attributedString: source)
        scaled.enumerateAttribute(.font, in: NSRange(location: 0, length: scaled.length)) { value, range, _ in
            if let font = value as? NSFont {
                scaled.addAttribute(.font, value: NSFont(descriptor: font.fontDescriptor, size: font.pointSize * fontScale) ?? font, range: range)
            }
        }
        return scaled
    }

    func text(source: String, fileExtension: String, dark: Bool, streaming: Bool = false,
              fontScale: CGFloat = 1.0, now: Date = Date()) -> AttributedString {
        _ = now
        let scaleBucket = Int((fontScale * 100).rounded())
        let key = Key(source: source, fileExtension: fileExtension, dark: dark, scaleBucket: scaleBucket)
        if let entry, entry.key == key { return entry.text }
        let cacheKey: NSString? = streaming
            ? nil
            : "\(fileExtension):\(dark ? 1 : 0):\(scaleBucket):\(source.hashValue):\(source.utf8.count)" as NSString
        if let cacheKey, let cached = Self.sharedCache.object(forKey: cacheKey), cached.source == source {
            entry = (key, cached.text)
            return cached.text
        }

        let normalized = source.replacingOccurrences(of: "\r\n", with: "\n").replacingOccurrences(of: "\r", with: "\n")
        let lines = normalized.components(separatedBy: "\n")
        let lineNumberWidth = max(3, String(max(1, lines.count)).count)
        let appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        let config = LineConfig(fileExtension: fileExtension, dark: dark, scaleBucket: scaleBucket, lineNumberWidth: lineNumberWidth)

        if streaming || (!frozenLines.isEmpty && lineConfig == config) {
            if lineConfig != config {
                lineConfig = config
                frozenLines.removeAll(keepingCapacity: true)
                frozenPrefix = AttributedString()
            }
            let freezeTarget = streaming ? max(0, lines.count - 1) : lines.count
            var matchingPrefix = 0
            while matchingPrefix < frozenLines.count && matchingPrefix < freezeTarget && frozenLines[matchingPrefix].source == lines[matchingPrefix] {
                matchingPrefix += 1
            }
            if matchingPrefix < frozenLines.count {
                frozenLines.removeSubrange(matchingPrefix...)
                frozenPrefix = AttributedString()
                for item in frozenLines {
                    frozenPrefix.append(item.attributed)
                    frozenPrefix.append(AttributedString("\n"))
                }
            }
            if matchingPrefix < freezeTarget {
                let newlyFrozenSources = Array(lines[matchingPrefix..<freezeTarget])
                let highlighted = MacCodeSyntaxHighlighter.attributedLines(
                    newlyFrozenSources,
                    startingAt: matchingPrefix + 1,
                    lineNumberWidth: lineNumberWidth,
                    fileExtension: fileExtension,
                    appearance: appearance
                )
                for (offset, attr) in highlighted.enumerated() {
                    let scaled = AttributedString(Self.scaleFont(attr, fontScale: fontScale))
                    frozenLines.append((source: newlyFrozenSources[offset], attributed: scaled))
                    if !frozenPrefix.characters.isEmpty {
                        frozenPrefix.append(AttributedString("\n"))
                    }
                    frozenPrefix.append(scaled)
                }
            }
            var text = frozenPrefix
            let tailStart = frozenLines.count
            if tailStart < lines.count {
                let tailSources = Array(lines[tailStart...])
                let highlightedTail = MacCodeSyntaxHighlighter.attributedLines(
                    tailSources,
                    startingAt: tailStart + 1,
                    lineNumberWidth: lineNumberWidth,
                    fileExtension: fileExtension,
                    appearance: appearance
                )
                for attr in highlightedTail {
                    if !text.characters.isEmpty {
                        text.append(AttributedString("\n"))
                    }
                    text.append(AttributedString(Self.scaleFont(attr, fontScale: fontScale)))
                }
            }
            if !streaming {
                if let cacheKey {
                    Self.sharedCache.setObject(CachedEntry(source, text), forKey: cacheKey, cost: max(1, source.utf8.count * 4))
                }
                frozenLines.removeAll(keepingCapacity: false)
                frozenPrefix = AttributedString()
                lineConfig = nil
            }
            entry = (key, text)
            renderCount += 1
            return text
        }

        // Completed cold code block: highlight once and cache with explicit byte cost.
        frozenLines.removeAll(keepingCapacity: false)
        frozenPrefix = AttributedString()
        lineConfig = nil
        let document = MacCodeReferenceDocument(
            url: URL(fileURLWithPath: "/inline.\(fileExtension)"),
            lines: lines,
            byteCount: normalized.utf8.count, encodingName: "UTF-8")
        let baseHighlighted = MacCodeSyntaxHighlighter.attributedText(
            for: document, targetLine: nil, appearance: appearance)
        let text = AttributedString(Self.scaleFont(baseHighlighted, fontScale: fontScale))
        if let cacheKey { Self.sharedCache.setObject(CachedEntry(source, text), forKey: cacheKey, cost: max(1, source.utf8.count * 4)) }
        entry = (key, text)
        renderCount += 1
        return text
    }
}

private struct MacCodeBlockView: View {
    private static let extensionMap: [String: String] = [
        "python": "py", "py": "py", "javascript": "js", "js": "js", "typescript": "ts", "ts": "ts",
        "jsx": "jsx", "tsx": "tsx", "shell": "sh", "bash": "sh", "zsh": "sh", "sh": "sh",
        "swift": "swift", "ruby": "rb", "rb": "rb", "yaml": "yaml", "yml": "yaml",
        "toml": "toml", "json": "json", "rust": "rs", "rs": "rs", "c++": "cpp", "cpp": "cpp"
    ]
    let language: String
    let source: String
    var streaming = false
    var animatesInitialContent = true
    var suppressReveal = false
    var fontScale: CGFloat = 1.0
    @State private var highlightCache = MacInlineCodeHighlightCache()
    @Environment(\.colorScheme) private var colorScheme

    private var fileExtension: String {
        let lower = language.lowercased()
        return Self.extensionMap[lower] ?? (lower.isEmpty ? "txt" : lower)
    }

    var body: some View {
        AppleMarkdownCodeBlockView(
            language: language,
            source: source,
            copyLabel: String(localized: "Copy Code"),
            copiedLabel: String(localized: "Copied"),
            cornerRadius: 10
        ) {
            let attributed = highlightCache.text(source: source, fileExtension: fileExtension,
                                                 dark: colorScheme == .dark, streaming: streaming,
                                                 fontScale: fontScale)
            Group {
                if !streaming || suppressReveal {
                    Text(attributed)
                } else {
                    MacStreamingInlineText(content: MacInlineMarkdownContent(pieces: [.attributed(attributed)]),
                                           streaming: true, suppressReveal: false,
                                           visiblePrefixCount: animatesInitialContent ? 0 : attributed.characters.count)
                }
            }
            .textSelection(.enabled)
            .fixedSize(horizontal: true, vertical: true)
            .padding(.horizontal, 13)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

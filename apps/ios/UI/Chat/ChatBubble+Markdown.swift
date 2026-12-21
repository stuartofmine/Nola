// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Markdown parsing, caching, streaming, code, table, and Mermaid rendering for ChatBubble.
//
import SwiftUI
import UIKit
import SwiftMath

typealias ChatMarkdownDisplayNormalizer = AppleMarkdownDisplayNormalizer

struct ChatSmoothStreamingMarkdownView: View {
    let content: String
    let isStreaming: Bool
    let showsActivity: Bool
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(content: String, isStreaming: Bool, showsActivity: Bool = true) {
        self.showsActivity = showsActivity
        self.content = content
        self.isStreaming = isStreaming
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: content, isStreaming: isStreaming)))
    }

    var body: some View {
        // The action row is published synchronously. Never show it alongside
        // the scheduler's penultimate (possibly incomplete) Markdown frame.
        let current = isStreaming ? presentation.snapshot :
            AppleMarkdownRenderSnapshot(content: content, isStreaming: false)
        VStack(alignment: .leading, spacing: 6) {
            if !current.isStreaming {
                ChatMarkdownView(content: current.content, isMutableTail: false)
                    .environment(\.appleStreamingRevealMode, presentation.hasStreamed ? .settling : .inactive)
                    .accessibilityIdentifier("chat.assistant.markdown.committed.0")
            } else {
                ForEach(presentation.buffer.renderBlocks(settleTail: false)) { block in
                    let blockSource = block.isMutableTail
                        ? AppleStreamingMarkdownTailNormalizer.stabilize(block.markdown)
                        : block.markdown
                    if !blockSource.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        ChatMarkdownView(content: blockSource, isMutableTail: block.isMutableTail)
                            .environment(\.appleStreamingRevealMode, block.isMutableTail ? .appendOnly : .inactive)
                    }
                }
            }
            if showsActivity && current.isStreaming {
                ChatStreamingActivityIndicator()
                    .frame(height: 8, alignment: .leading)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .onChange(of: AppleMarkdownRenderSnapshot(content: content, isStreaming: isStreaming),
                  initial: true) { _, next in
            presentation.submit(next)
        }
        .onDisappear { presentation.cancel() }
    }
}

struct ChatStreamingActivityIndicator: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false

    private var isPaused: Bool {
        scenePhase != .active || !isVisible
    }

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 20, paused: isPaused)) { context in
            let time = context.date.timeIntervalSinceReferenceDate
            HStack(spacing: 4) {
                ForEach(0..<3, id: \.self) { index in
                    let phase = isPaused ? 0.5 : (sin(time * .pi * 2.0 - Double(index) * 0.85) + 1) / 2
                    Circle()
                        .fill(Color.secondary.opacity(isPaused ? 0.42 : (0.20 + phase * 0.52)))
                        .frame(width: 4, height: 4)
                }
            }
            .frame(height: 8)
            .accessibilityLabel(NSLocalizedString("chat.streaming.active", value: "Generating response", comment: "Streaming response activity"))
        }
        .onAppear { isVisible = true }
        .onDisappear { isVisible = false }
    }
}

/// Bounded NSCache for parsed Markdown blocks so scrolling and re-rendering chat bubbles
/// stays O(1) instead of reparsing every SwiftUI body pass.
final class ChatMarkdownBlockCache: @unchecked Sendable {
    static let shared = ChatMarkdownBlockCache()

    private final class Entry {
        let blocks: [ChatMarkdownRenderedBlock]
        init(_ blocks: [ChatMarkdownRenderedBlock]) {
            self.blocks = blocks
        }
    }

    private let cache: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 256
        cache.totalCostLimit = 4 * 1024 * 1024
        return cache
    }()

    fileprivate func blocks(for content: String) -> [ChatMarkdownRenderedBlock] {
        let key = content as NSString
        if let hit = cache.object(forKey: key) {
            return hit.blocks
        }
        var occurrence: [String: Int] = [:]
        let parsed = ChatMarkdownBlockParser.parse(content).map { block in
            let kind = block.runtimeKind
            let index = occurrence[kind, default: 0]
            occurrence[kind] = index + 1
            return ChatMarkdownRenderedBlock(id: "\(kind)-\(index)", block: block)
        }
        cache.setObject(Entry(parsed), forKey: key, cost: max(64, content.utf8.count))
        return parsed
    }

    func cachedBlockIDs(for content: String) -> [String] {
        blocks(for: content).map(\.id)
    }

    func removeAll() {
        cache.removeAllObjects()
    }
}

struct ChatMarkdownView: View {
    @ScaledMetric(relativeTo: .body) private var listIndent: CGFloat = 20

    private func inset(for depth: Int) -> CGFloat {
        min(88, CGFloat(depth) * listIndent)
    }

    let content: String
    var isMutableTail = false

    private var blocks: [ChatMarkdownRenderedBlock] {
        ChatMarkdownBlockCache.shared.blocks(for: content)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            let renderedBlocks = blocks
            ForEach(renderedBlocks) { rendered in
                blockView(rendered.block, isMutableTail: isMutableTail && rendered.id == renderedBlocks.last?.id)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFontDesign: Font.Design {
        (AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system).swiftUIDesign
    }

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    private func scaledFont(for style: UIFont.TextStyle, weight: Font.Weight = .regular) -> Font {
        .system(size: UIFont.preferredFont(forTextStyle: style).pointSize * fontScale, weight: weight, design: readingFontDesign)
    }

    @ViewBuilder
    private func blockView(_ block: ChatMarkdownBlock, isMutableTail: Bool) -> some View {
        switch block {
        case .heading(let level, let text):
            ChatMarkdownInlineText(text)
                .font(headingFont(level))
                .foregroundColor(.primary)
                .padding(.top, level <= 2 ? 4 : 2)
                .padding(.bottom, 1)
                .accessibilityElement(children: .combine)
                .accessibilityLabel(Text(text))
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("chat.assistant.markdown.heading.\(level)")
        case .paragraph(let text):
            ChatMarkdownInlineText(text)
                .font(scaledFont(for: .body))
                .foregroundColor(.primary)
                .lineSpacing(UIFontMetrics(forTextStyle: .body).scaledValue(for: 5))
        case .unorderedList(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    ChatMarkdownListItemView(item: items[index])
                        .padding(.leading, inset(for: items[index].depth))
                }
            }
            .accessibilityIdentifier("chat.assistant.markdown.unordered-list")
        case .orderedList(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(items[index].number).")
                            .font(scaledFont(for: .body, weight: .semibold))
                            .foregroundColor(.secondary)
                            .monospacedDigit()
                        ChatMarkdownInlineText(items[index].text)
                            .font(scaledFont(for: .body))
                            .foregroundColor(.primary)
                            .lineSpacing(UIFontMetrics(forTextStyle: .body).scaledValue(for: 5))
                    }
                    .padding(.leading, inset(for: items[index].depth))
                }
            }
            .accessibilityIdentifier("chat.assistant.markdown.ordered-list")
        case .quote(let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(DesignTokens.primaryColor.opacity(0.55))
                    .frame(width: 3)
                ChatMarkdownInlineText(text)
                    .font(scaledFont(for: .callout))
                    .foregroundColor(.secondary)
                    .lineSpacing(4.5)
            }
            .padding(.vertical, 2)
        case .code(let language, let text):
            if !isMutableTail, language?.lowercased() == "svg" {
                AppleSafeSvgDiagramView(source: text)
            } else {
                ChatMarkdownCodeBlock(language: language, text: text)
            }
        case .math(let text):
            ChatMarkdownMathBlock(text: text)
        case .mermaid(let text):
            if isMutableTail {
                ChatMarkdownCodeBlock(language: "mermaid", text: text)
            } else {
                AppleMermaidV11DiagramView(source: text)
            }
        case .table(let table):
            ChatMarkdownTableBlock(table: table)
        case .rule:
            NolaDivider()
                .padding(.vertical, 4)
        }
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1:
            return scaledFont(for: .title3, weight: .bold)
        case 2:
            return scaledFont(for: .headline, weight: .bold)
        case 3:
            return scaledFont(for: .subheadline, weight: .bold)
        default:
            return scaledFont(for: .callout, weight: .semibold)
        }
    }
}

fileprivate struct ChatMarkdownRenderedBlock: Identifiable {
    let id: String
    let block: ChatMarkdownBlock
}

private final class ChatMarkdownInlineCacheEntry: NSObject {
    let tokens: [ChatMarkdownInlineToken]
    let attributed: AttributedString?
    init(tokens: [ChatMarkdownInlineToken], attributed: AttributedString?) {
        self.tokens = tokens
        self.attributed = attributed
    }
}

private enum ChatMarkdownInlineCache {
    private static let tokensCache: NSCache<NSString, ChatMarkdownInlineCacheEntry> = {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 1024
        storage.totalCostLimit = 2 * 1024 * 1024
        return storage
    }()

    private static let attributedCache: NSCache<NSString, ChatMarkdownInlineCacheEntry> = {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 1024
        storage.totalCostLimit = 2 * 1024 * 1024
        return storage
    }()

    static func tokens(for text: String) -> [ChatMarkdownInlineToken] {
        let key = text as NSString
        if let hit = tokensCache.object(forKey: key) {
            return hit.tokens
        }
        let parsed = ChatMarkdownInlineMathParser.parse(text)
        tokensCache.setObject(ChatMarkdownInlineCacheEntry(tokens: parsed, attributed: nil), forKey: key)
        return parsed
    }

    static func attributed(for value: String) -> AttributedString {
        let key = value as NSString
        if let hit = attributedCache.object(forKey: key), let cached = hit.attributed {
            return cached
        }
        let breakNormalized = ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(value)
        let normalized = ChatMarkdownDisplayNormalizer.preservingSoftLineBreaks(in: breakNormalized)
        let parsed = (try? AttributedString(
            markdown: normalized,
            options: AttributedString.MarkdownParsingOptions(
                interpretedSyntax: .inlineOnlyPreservingWhitespace,
                failurePolicy: .returnPartiallyParsedIfPossible
            )
        )) ?? AttributedString(breakNormalized)
        var styled = AppleInlineReferenceStyle.applying(to: parsed, color: .accentColor)
        // Keep both line breaks for selection while shrinking the empty line.
        if breakNormalized.contains("\n\n") {
            let characters = styled.characters
            var previousWasBreak = false
            for index in characters.indices {
                let isBreak = characters[index] == "\n"
                if previousWasBreak && isBreak {
                    styled[index..<characters.index(after: index)].font = .system(size: 6)
                }
                previousWasBreak = isBreak
            }
        }
        attributedCache.setObject(ChatMarkdownInlineCacheEntry(tokens: [], attributed: styled), forKey: key)
        return styled
    }
}

private struct ChatMarkdownInlineText: View {
    let text: String
    private let tokens: [ChatMarkdownInlineToken]

    init(_ text: String) {
        self.text = text
        self.tokens = ChatMarkdownInlineCache.tokens(for: text)
    }

    var body: some View {
        if tokens.allSatisfy(\.isPlainText) {
            SelectableMessageText(value: ChatMarkdownInlineCache.attributed(for: text))
        } else {
            ChatInlineFlowLayout(horizontalSpacing: 0, verticalSpacing: 3) {
                ForEach(tokens.indices, id: \.self) { index in
                    switch tokens[index] {
                    case .text(let value):
                        if !value.isEmpty {
                            SelectableMessageText(value: ChatMarkdownInlineCache.attributed(for: value))
                        }
                    case .math(let value):
                        ChatMathLabel(
                            equation: value,
                            mode: .text,
                            fontSize: 17,
                            alignment: .center
                        )
                        .frame(minWidth: 18, minHeight: 22)
                        .padding(.horizontal, 3)
                    }
                }
            }
        }
    }
}

struct ChatMarkdownListItem {
    var depth = 0
    let text: String
    let taskState: TaskState?

    enum TaskState {
        case checked
        case unchecked
    }
}

private struct ChatMarkdownListItemView: View {
    let item: ChatMarkdownListItem
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFontDesign: Font.Design {
        (AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system).swiftUIDesign
    }

    private var scaledBodySize: CGFloat {
        UIFont.preferredFont(forTextStyle: .body).pointSize * (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let taskState = item.taskState {
                Image(systemName: taskState == .checked ? "checkmark.square.fill" : "square")
                    .font(.system(size: scaledBodySize, weight: .semibold, design: readingFontDesign))
                    .foregroundColor(taskState == .checked ? DesignTokens.primaryColor : .secondary)
                    .accessibilityHidden(true)
            } else {
                Text("•")
                    .font(.system(size: scaledBodySize, weight: .semibold, design: readingFontDesign))
                    .foregroundColor(.secondary)
            }
            ChatMarkdownInlineText(item.text)
                .font(.system(size: scaledBodySize, design: readingFontDesign))
                .foregroundColor(.primary)
                .lineSpacing(UIFontMetrics(forTextStyle: .body).scaledValue(for: 5))
        }
        .accessibilityElement(children: .combine)
        .accessibilityValue(item.taskState.map { state in
            NSLocalizedString(state == .checked ? "chat.checklist.checked" : "chat.checklist.unchecked", comment: "Markdown checklist state")
        } ?? "")
    }
}


private struct ChatMarkdownCodeBlock: View {
    let language: String?
    let text: String
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var fontScale: CGFloat {
        (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    var body: some View {
        AppleMarkdownCodeBlockView(
            language: language,
            source: text,
            copyLabel: NSLocalizedString("chat.markdown.code.copy", value: "Copy", comment: "Copy code"),
            copiedLabel: NSLocalizedString("chat.markdown.code.copied", value: "Copied", comment: "Code copied"),
            cornerRadius: DesignTokens.radius_md,
            onCopySuccess: { NolaHaptics.success() }
        ) {
            SelectableMessageText(value: AttributedString(text))
                .font(.system(size: 13.5 * fontScale, design: .monospaced))
                .lineSpacing(4.5)
                .foregroundColor(.primary)
                .fixedSize(horizontal: true, vertical: false)
                .padding(.horizontal, 14)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct ChatMarkdownTableData {
    let headers: [String]
    let alignments: [ChatMarkdownTableAlignment]
    let rows: [[String]]
}

enum ChatMarkdownTableAlignment {
    case leading
    case center
    case trailing

    var frameAlignment: Alignment {
        switch self {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }

    var textAlignment: SwiftUI.TextAlignment {
        switch self {
        case .leading: return .leading
        case .center: return .center
        case .trailing: return .trailing
        }
    }
}

private struct ChatMarkdownTableBlock: View {
    let table: ChatMarkdownTableData
    // Every row shares the same grid, even while an incomplete cell is growing.
    @ScaledMetric(relativeTo: .subheadline) private var columnWidth: CGFloat = 128

    private var columnCount: Int {
        max(1, table.headers.count, table.rows.map(\.count).max() ?? 0)
    }

    private var allRows: [[String]] {
        [table.headers] + table.rows
    }

    var body: some View {
        let count = columnCount
        let minimum = columnWidth + 20
        let rows = allRows
        ScrollView(.horizontal, showsIndicators: true) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(rows.indices, id: \.self) { rowIndex in
                    HStack(alignment: .top, spacing: 0) {
                        let row = rows[rowIndex]
                        ForEach(0..<count, id: \.self) { columnIndex in
                            let alignment = table.alignments.indices.contains(columnIndex)
                                ? table.alignments[columnIndex]
                                : .leading
                            ChatMarkdownInlineText(columnIndex < row.count ? row[columnIndex] : "")
                                .font(rowIndex == 0 ? .subheadline.weight(.semibold) : .subheadline)
                                .foregroundColor(.primary)
                                .lineSpacing(3.5)
                                .multilineTextAlignment(alignment.textAlignment)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.horizontal, 10)
                                .containerRelativeFrame(.horizontal, alignment: alignment.frameAlignment) { viewport, _ in
                                    max(minimum, viewport / CGFloat(count))
                                }
                                .padding(.vertical, 8)
                                .frame(maxHeight: .infinity, alignment: .top)
                                .background(
                                    rowIndex == 0
                                        ? Color.primary.opacity(0.07)
                                        : Color.clear
                                )
                                .overlay(alignment: .topLeading) {
                                    Rectangle()
                                        .fill(DesignTokens.borderColor)
                                        .frame(width: 1)
                                        .opacity(columnIndex == 0 ? 0 : 1)
                                }
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    .overlay(alignment: .top) {
                        Rectangle()
                            .fill(DesignTokens.borderColor)
                            .frame(height: 1)
                            .opacity(rowIndex == 0 ? 0 : 1)
                    }
                }
            }
            .overlay(
                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                    .stroke(DesignTokens.borderColor, lineWidth: 1)
            )
            .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        }
    }
}

enum ChatMarkdownBlock {
    case heading(level: Int, text: String)
    case paragraph(String)
    case unorderedList([ChatMarkdownListItem])
    case orderedList([OrderedItem])
    case quote(String)
    case code(language: String?, text: String)
    case math(String)
    case mermaid(String)
    case table(ChatMarkdownTableData)
    case rule
}

private extension ChatMarkdownBlock {
    var runtimeKind: String {
        switch self {
        case .heading: return "heading"
        case .paragraph: return "paragraph"
        case .unorderedList: return "unordered-list"
        case .orderedList: return "ordered-list"
        case .quote: return "quote"
        case .code: return "code"
        case .math: return "math"
        case .mermaid: return "mermaid"
        case .table: return "table"
        case .rule: return "rule"
        }
    }
}

struct OrderedItem {
    var depth = 0
    let number: Int
    let text: String
}

enum ChatMarkdownBlockParser {
    static func parse(_ markdown: String) -> [ChatMarkdownBlock] {
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard !lines.isEmpty else { return [] }

        var blocks: [ChatMarkdownBlock] = []
        var paragraphLines: [String] = []
        var unorderedItems: [ChatMarkdownListItem] = []
        var orderedItems: [OrderedItem] = []
        // Blank lines can separate siblings. Track marker columns independently
        // of the rendered groups, including changes between numbers and bullets.
        var listColumns: [Int] = []
        func listDepth(_ line: String) -> Int {
            var column = 0
            for character in line.prefix(while: { $0 == " " || $0 == "\t" }) {
                column += character == "\t" ? 4 - column % 4 : 1
            }
            while let previous = listColumns.last, previous > column {
                listColumns.removeLast()
            }
            if listColumns.last != column { listColumns.append(column) }
            return listColumns.count - 1
        }

        var quoteLines: [String] = []
        var codeLines: [String] = []
        var tableHeader: [String]? = nil
        var tableAlignments: [ChatMarkdownTableAlignment] = []
        var tableRows: [[String]] = []
        var skipTableSeparatorIndex: Int? = nil
        var inFence = false
        var fenceMarker: String?
        var currentFenceLanguage: String?
        var mathLines: [String] = []
        var inMathBlock = false
        var mathCloseMarker: String?

        func flushParagraph() {
            let text = paragraphLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { blocks.append(.paragraph(text)) }
            paragraphLines.removeAll()
        }

        func flushUnorderedList() {
            if !unorderedItems.isEmpty { blocks.append(.unorderedList(unorderedItems)) }
            unorderedItems.removeAll()
        }

        func flushOrderedList() {
            if !orderedItems.isEmpty { blocks.append(.orderedList(orderedItems)) }
            orderedItems.removeAll()
        }

        func flushQuote() {
            let text = quoteLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { blocks.append(.quote(text)) }
            quoteLines.removeAll()
        }

        func flushTable() {
            guard let header = tableHeader else { return }
            let columnCount = header.count
            let normalizedRows = tableRows.map { normalizeTableRow($0, columnCount: columnCount) }
            blocks.append(.table(ChatMarkdownTableData(headers: header, alignments: tableAlignments, rows: normalizedRows)))
            tableHeader = nil
            tableAlignments.removeAll()
            tableRows.removeAll()
        }

        func flushTextBlocks(keepListDepth: Bool = false) {
            if !keepListDepth { listColumns.removeAll(keepingCapacity: true) }
            flushTable()
            flushParagraph()
            flushUnorderedList()
            flushOrderedList()
            flushQuote()
        }

        for index in lines.indices {
            if skipTableSeparatorIndex == index {
                skipTableSeparatorIndex = nil
                continue
            }

            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)

            if inMathBlock {
                if isMathClose(trimmed, marker: mathCloseMarker) {
                    blocks.append(.math(mathLines.joined(separator: "\n")))
                    mathLines.removeAll()
                    inMathBlock = false
                    mathCloseMarker = nil
                } else {
                    mathLines.append(line)
                }
                continue
            }

            if inFence {
                if isClosingFence(trimmed, marker: fenceMarker) {
                    let codeText = codeLines.joined(separator: "\n").trimmingCharacters(in: .newlines)
                    if currentFenceLanguage?.lowercased() == "mermaid" {
                        blocks.append(.mermaid(codeText))
                    } else {
                        blocks.append(.code(language: currentFenceLanguage, text: codeText))
                    }
                    codeLines.removeAll()
                    inFence = false
                    fenceMarker = nil
                    currentFenceLanguage = nil
                } else {
                    codeLines.append(line)
                }
                continue
            }

            if tableHeader != nil {
                if let rowCells = tableCells(in: line), !isTableSeparator(trimmed) {
                    tableRows.append(rowCells)
                    continue
                }
                flushTable()
            }

            if let marker = openingFenceMarker(in: trimmed) {
                flushTextBlocks()
                inFence = true
                fenceMarker = marker
                currentFenceLanguage = fenceLanguage(in: trimmed, marker: marker)
                codeLines.removeAll()
                continue
            }

            if let marker = openingMathMarker(in: trimmed) {
                flushTextBlocks()
                let rest = mathOpeningRemainder(in: trimmed, marker: marker)
                if let inlineMath = closedSingleLineMath(rest, marker: marker) {
                    blocks.append(.math(inlineMath))
                } else {
                    inMathBlock = true
                    mathCloseMarker = marker == "$$" ? "$$" : "\\]"
                    mathLines.removeAll()
                    if !rest.isEmpty {
                        mathLines.append(rest)
                    }
                }
                continue
            }

            if trimmed.isEmpty {
                flushTextBlocks(keepListDepth: true)
                continue
            }

            if let headerCells = tableCells(in: line) {
                let nextIndex = index + 1
                if nextIndex < lines.count,
                   let alignments = tableSeparatorAlignments(lines[nextIndex].trimmingCharacters(in: .whitespaces)),
                   alignments.count == headerCells.count {
                    flushTextBlocks()
                    tableHeader = headerCells
                    tableAlignments = alignments
                    tableRows.removeAll()
                    skipTableSeparatorIndex = nextIndex
                    continue
                }
            }

            if isHorizontalRule(trimmed) {
                flushTextBlocks()
                blocks.append(.rule)
                continue
            }

            if let heading = heading(in: trimmed) {
                flushTextBlocks()
                blocks.append(.heading(level: heading.level, text: heading.text))
                continue
            }

            if var item = unorderedItem(in: line) {
                item.depth = listDepth(line)
                flushParagraph()
                flushOrderedList()
                flushQuote()
                unorderedItems.append(item)
                continue
            }

            if var item = orderedItem(in: line) {
                item.depth = listDepth(line)
                flushParagraph()
                flushUnorderedList()
                flushQuote()
                orderedItems.append(item)
                continue
            }

            listColumns.removeAll(keepingCapacity: true)

            if let quote = quoteText(in: line) {
                flushParagraph()
                flushUnorderedList()
                flushOrderedList()
                quoteLines.append(quote)
                continue
            }

            flushUnorderedList()
            flushOrderedList()
            flushQuote()
            paragraphLines.append(line)
        }

        if inFence {
            let codeText = codeLines.joined(separator: "\n").trimmingCharacters(in: .newlines)
            blocks.append(.code(language: currentFenceLanguage, text: codeText))
        }
        if inMathBlock {
            blocks.append(.math(mathLines.joined(separator: "\n")))
        }
        flushTextBlocks()

        return blocks
    }

    private static func heading(in trimmedLine: String) -> (level: Int, text: String)? {
        var level = 0
        for character in trimmedLine {
            if character == "#" {
                level += 1
            } else {
                break
            }
        }
        guard (1...6).contains(level), trimmedLine.dropFirst(level).first == " " else { return nil }
        let text = String(trimmedLine.dropFirst(level + 1)).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : (level, text)
    }

    private static func unorderedItem(in line: String) -> ChatMarkdownListItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.count >= 3 else { return nil }
        let marker = trimmed.first
        guard marker == "-" || marker == "*" || marker == "+", trimmed.dropFirst().first == " " else { return nil }
        let text = String(trimmed.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return nil }
        if let task = taskListItem(from: text) {
            return task
        }
        return ChatMarkdownListItem(text: text, taskState: nil)
    }

    private static func orderedItem(in line: String) -> OrderedItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard let dotIndex = trimmed.firstIndex(of: ".") else { return nil }
        let numberText = String(trimmed[..<dotIndex])
        guard let number = Int(numberText), number > 0 else { return nil }
        let afterDot = trimmed.index(after: dotIndex)
        guard afterDot < trimmed.endIndex, trimmed[afterDot] == " " else { return nil }
        let textStart = trimmed.index(after: afterDot)
        guard textStart < trimmed.endIndex else { return nil }
        let text = String(trimmed[textStart...]).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : OrderedItem(number: number, text: text)
    }

    private static func quoteText(in line: String) -> String? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.first == ">" else { return nil }
        let text = String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : text
    }

    private static func openingFenceMarker(in trimmedLine: String) -> String? {
        guard let first = trimmedLine.first, first == "`" || first == "~" else { return nil }
        let marker = trimmedLine.prefix { $0 == first }
        guard marker.count >= 3 else { return nil }
        if first == "`", trimmedLine.dropFirst(marker.count).contains("`") { return nil }
        return String(marker)
    }

    private static func fenceLanguage(in trimmedLine: String, marker: String) -> String? {
        let info = String(trimmedLine.dropFirst(marker.count))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard !info.isEmpty else { return nil }
        let language = info.split(whereSeparator: { $0.isWhitespace }).first.map(String.init) ?? info
        return language.isEmpty ? nil : language
    }

    private static func taskListItem(from text: String) -> ChatMarkdownListItem? {
        let prefixes: [(String, ChatMarkdownListItem.TaskState)] = [
            ("[x] ", .checked),
            ("[X] ", .checked),
            ("[ ] ", .unchecked),
        ]
        for (prefix, state) in prefixes where text.hasPrefix(prefix) {
            let taskText = String(text.dropFirst(prefix.count)).trimmingCharacters(in: .whitespaces)
            return taskText.isEmpty ? nil : ChatMarkdownListItem(text: taskText, taskState: state)
        }
        return nil
    }

    private static func openingMathMarker(in trimmedLine: String) -> String? {
        if trimmedLine.hasPrefix("$$") { return "$$" }
        if trimmedLine.hasPrefix("\\[") { return "\\[" }
        return nil
    }

    private static func mathOpeningRemainder(in trimmedLine: String, marker: String) -> String {
        String(trimmedLine.dropFirst(marker.count)).trimmingCharacters(in: .whitespaces)
    }

    private static func closedSingleLineMath(_ text: String, marker: String) -> String? {
        guard !text.isEmpty else { return nil }
        if marker == "$$", text.hasSuffix("$$") {
            return String(text.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        if marker == "\\[", text.hasSuffix("\\]") {
            return String(text.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        return nil
    }

    private static func isMathClose(_ trimmedLine: String, marker: String?) -> Bool {
        guard let marker else { return false }
        return trimmedLine == marker
    }

    private static func isClosingFence(_ trimmedLine: String, marker: String?) -> Bool {
        guard let marker else { return false }
        return trimmedLine.hasPrefix(marker) && trimmedLine.dropFirst(marker.count).allSatisfy { $0 == marker.first }
    }

    private static func isHorizontalRule(_ trimmedLine: String) -> Bool {
        let compact = trimmedLine.filter { !$0.isWhitespace }
        guard compact.count >= 3 else { return false }
        guard let first = compact.first, first == "-" || first == "*" || first == "_" else { return false }
        return compact.allSatisfy { $0 == first }
    }

    private static func tableCells(in line: String) -> [String]? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.contains("|") else { return nil }

        let withoutLeadingPipe = trimmed.hasPrefix("|") ? String(trimmed.dropFirst()) : trimmed
        var cells = splitTableCells(withoutLeadingPipe)
        if withoutLeadingPipe.hasSuffix("|"), cells.last == "" { cells.removeLast() }
        guard cells.count >= 2 else { return nil }
        return cells
    }

    private static func tableSeparatorAlignments(_ trimmedLine: String) -> [ChatMarkdownTableAlignment]? {
        guard let cells = tableCells(in: trimmedLine), cells.count >= 2 else { return nil }
        var alignments: [ChatMarkdownTableAlignment] = []
        for cell in cells {
            let token = cell.trimmingCharacters(in: .whitespaces)
            let dashes = token.dropFirst(token.hasPrefix(":") ? 1 : 0).dropLast(token.hasSuffix(":") ? 1 : 0)
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            if token.hasPrefix(":"), token.hasSuffix(":") {
                alignments.append(.center)
            } else if token.hasSuffix(":") {
                alignments.append(.trailing)
            } else {
                alignments.append(.leading)
            }
        }
        return alignments
    }

    private static func isTableSeparator(_ trimmedLine: String) -> Bool {
        tableSeparatorAlignments(trimmedLine) != nil
    }

    private static func splitTableCells(_ row: String) -> [String] {
        var cells: [String] = []
        var current = ""
        var escaping = false
        for character in row {
            if escaping {
                if character != "|" { current.append("\\") }
                current.append(character)
                escaping = false
            } else if character == "\\" {
                escaping = true
            } else if character == "|" {
                cells.append(ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(current.trimmingCharacters(in: .whitespaces)))
                current = ""
            } else {
                current.append(character)
            }
        }
        if escaping { current.append("\\") }
        cells.append(ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(current.trimmingCharacters(in: .whitespaces)))
        return cells
    }

    private static func normalizeTableRow(_ cells: [String], columnCount: Int) -> [String] {
        AppleMarkdownTableSerializer.normalizedRow(cells, columnCount: columnCount)
    }

}


private final class SelectableMessageTextCacheEntry: NSObject {
    let value: AttributedString
    let attributed: NSAttributedString
    let naturalWidth: CGFloat

    init(value: AttributedString, attributed: NSAttributedString, naturalWidth: CGFloat) {
        self.value = value
        self.attributed = attributed
        self.naturalWidth = naturalWidth
    }
}

private enum SelectableMessageTextCache {
    private static let attributedCache: NSCache<NSString, SelectableMessageTextCacheEntry> = {
        let cache = NSCache<NSString, SelectableMessageTextCacheEntry>()
        cache.countLimit = 512
        cache.totalCostLimit = 4 * 1024 * 1024
        return cache
    }()

    private static let sizeCache: NSCache<NSString, NSValue> = {
        let cache = NSCache<NSString, NSValue>()
        cache.countLimit = 1024
        return cache
    }()

    static func attributed(for key: String, matching value: AttributedString) -> SelectableMessageTextCacheEntry? {
        guard let hit = attributedCache.object(forKey: key as NSString), hit.value == value else {
            return nil
        }
        return hit
    }

    static func storeAttributed(
        _ attributed: NSAttributedString,
        value: AttributedString,
        naturalWidth: CGFloat,
        for key: String
    ) {
        let entry = SelectableMessageTextCacheEntry(value: value, attributed: attributed, naturalWidth: naturalWidth)
        attributedCache.setObject(entry, forKey: key as NSString, cost: max(128, attributed.length * 4))
    }

    static func size(for key: String, proposedWidth: CGFloat?) -> CGSize? {
        let widthTag = proposedWidth.map { String(Int($0.rounded())) } ?? "nil"
        return sizeCache.object(forKey: "\(key)|w=\(widthTag)" as NSString)?.cgSizeValue
    }

    static func storeSize(_ size: CGSize, for key: String, proposedWidth: CGFloat?) {
        let widthTag = proposedWidth.map { String(Int($0.rounded())) } ?? "nil"
        sizeCache.setObject(NSValue(cgSize: size), forKey: "\(key)|w=\(widthTag)" as NSString)
    }
}

/// Native selection handles within the transcript, without a message preview.
struct SelectableMessageText: UIViewRepresentable {
    let value: AttributedString
    var userBubble = false
    @Environment(\.appleStreamingRevealMode) private var revealMode
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.font) private var font
    @Environment(\.lineSpacing) private var spacing
    @Environment(\.openURL) private var openURL

    final class Coordinator: NSObject, UITextViewDelegate {
        private var reveal: AppleInlineAppendRevealState?
        private var animation: Task<Void, Never>?
        private var paintedRange: NSRange?

        // Keep the unanimated source separate so a final state update never
        // replaces the text just because its last glyphs are still fading in.
        var source: NSAttributedString?
        var currentCacheKey: String?
        var cachedNaturalWidth: CGFloat?
        private var lastMeasuredKey: String?
        private var lastMeasuredProposedWidth: CGFloat?
        private var lastMeasuredSize: CGSize?

        func cachedSize(for key: String, proposedWidth: CGFloat?) -> CGSize? {
            if lastMeasuredKey == key, lastMeasuredProposedWidth == proposedWidth, let lastMeasuredSize {
                return lastMeasuredSize
            }
            if let shared = SelectableMessageTextCache.size(for: key, proposedWidth: proposedWidth) {
                lastMeasuredKey = key
                lastMeasuredProposedWidth = proposedWidth
                lastMeasuredSize = shared
                return shared
            }
            return nil
        }

        func storeCachedSize(_ size: CGSize, for key: String, proposedWidth: CGFloat?) {
            lastMeasuredKey = key
            lastMeasuredProposedWidth = proposedWidth
            lastMeasuredSize = size
            SelectableMessageTextCache.storeSize(size, for: key, proposedWidth: proposedWidth)
        }

        func updateInk(in view: UITextView, mode: AppleStreamingRevealMode, changed: Bool) {
            guard mode != .inactive else {
                if reveal != nil { stop(in: view) }
                return
            }
            let streaming = mode != .settling
            let now = Date()
            guard changed || (reveal != nil && !streaming && reveal?.completedAt == nil) else { return }
            let text = view.text ?? ""
            reveal = reveal?.updating(text: text, streaming: streaming, at: now)
                ?? AppleInlineAppendRevealState(text: text, streaming: streaming,
                                               visiblePrefixCount: mode == .appendOnly ? Int.max : 0, at: now)
            paint(view, at: now)
            guard animation == nil, reveal?.segments.isEmpty == false else { return }
            animation = Task { @MainActor [weak self, weak view] in
                while !Task.isCancelled {
                    do { try await Task.sleep(for: .milliseconds(16)) } catch { return }
                    guard let self, let view else { return }
                    self.paint(view, at: Date())
                    if self.reveal?.segments.isEmpty != false {
                        self.animation = nil
                        return
                    }
                }
            }
        }

        private func clearInk(_ view: UITextView) {
            guard let paintedRange, let source else { return }
            source.enumerateAttribute(.foregroundColor, in: paintedRange) { color, range, _ in
                view.textStorage.addAttribute(.foregroundColor, value: color ?? UIColor.label, range: range)
            }
            self.paintedRange = nil
        }

        func replace(_ output: NSAttributedString, in view: UITextView) {
            paintedRange = nil
            source = output
            cachedNaturalWidth = nil
            lastMeasuredKey = nil
            lastMeasuredProposedWidth = nil
            lastMeasuredSize = nil
            view.attributedText = output
        }

        func stop(in view: UITextView) {
            animation?.cancel()
            animation = nil
            clearInk(view)
            reveal = nil
        }

        private func paint(_ view: UITextView, at now: Date) {
            guard let source, source.length == view.textStorage.length else { return }
            view.textStorage.beginEditing()
            defer { view.textStorage.endEditing() }
            clearInk(view)
            guard var state = reveal, !state.segments.isEmpty else { return }
            let completion = state.completedAt.map { now.timeIntervalSince($0) }
            state.segments.removeAll {
                now.timeIntervalSince($0.startedAt) >= AppleStreamingRevealTiming.duration ||
                    (completion ?? 0) >= AppleStreamingRevealTiming.completionDuration
            }
            reveal = state
            guard let first = state.segments.first, let last = state.segments.last else { return }
            let text = state.text
            var cursor = text.index(text.endIndex, offsetBy: first.range.lowerBound - last.range.upperBound)
            var previous: TimeInterval?
            for segment in state.segments {
                let elapsed = now.timeIntervalSince(segment.startedAt)
                let step = AppleStreamingRevealTiming.glyphsPerDraw
                for index in stride(from: 0, to: segment.range.count, by: step) {
                    let end = text.index(cursor, offsetBy: min(step, segment.range.count - index), limitedBy: text.endIndex) ?? text.endIndex
                    let range = NSRange(cursor..<end, in: text)
                    cursor = end
                    guard range.length > 0, NSMaxRange(range) <= view.textStorage.length else { continue }
                    let remaining = AppleStreamingRevealTiming.remaining(elapsed: elapsed,
                        position: Double(index) / Double(max(1, segment.range.count - 1)),
                        completionElapsed: completion, precedingElapsed: previous)
                    let color = source.attribute(.foregroundColor, at: range.location, effectiveRange: nil) as? UIColor ?? .label
                    let alpha = 1 - remaining * (1 - AppleStreamingRevealTiming.initialOpacity)
                    view.textStorage.addAttribute(.foregroundColor, value: color.withAlphaComponent(alpha), range: range)
                    paintedRange = paintedRange.map { NSUnionRange($0, range) } ?? range
                }
                previous = elapsed
            }
        }

        private struct RenderSignature: Equatable {
            let value: AttributedString
            let font: Font?
            let spacing: CGFloat
            let userBubble: Bool
            let readingFontRaw: String
            let fontScaleRaw: String
            let isDark: Bool
            let dynamicTypeSize: DynamicTypeSize
        }
        private var lastRenderSignature: RenderSignature?

        func matchesLastRender(
            value: AttributedString,
            font: Font?,
            spacing: CGFloat,
            userBubble: Bool,
            readingFontRaw: String,
            fontScaleRaw: String,
            isDark: Bool,
            dynamicTypeSize: DynamicTypeSize
        ) -> Bool {
            lastRenderSignature == RenderSignature(
                value: value,
                font: font,
                spacing: spacing,
                userBubble: userBubble,
                readingFontRaw: readingFontRaw,
                fontScaleRaw: fontScaleRaw,
                isDark: isDark,
                dynamicTypeSize: dynamicTypeSize
            )
        }

        func recordLastRender(
            value: AttributedString,
            font: Font?,
            spacing: CGFloat,
            userBubble: Bool,
            readingFontRaw: String,
            fontScaleRaw: String,
            isDark: Bool,
            dynamicTypeSize: DynamicTypeSize
        ) {
            lastRenderSignature = RenderSignature(
                value: value,
                font: font,
                spacing: spacing,
                userBubble: userBubble,
                readingFontRaw: readingFontRaw,
                fontScaleRaw: fontScaleRaw,
                isDark: isDark,
                dynamicTypeSize: dynamicTypeSize
            )
        }

        var open: OpenURLAction?

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem,
                      defaultAction: UIAction) -> UIAction? {
            guard case .link(let url) = textItem.content else { return defaultAction }
            guard let destination = AppleInlineReferenceStyle.safeWebURL(url) else { return nil }
            return UIAction { [weak self] _ in self?.open?(destination) }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    static func dismantleUIView(_ view: UITextView, coordinator: Coordinator) {
        coordinator.stop(in: view)
    }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView(usingTextLayoutManager: true)
        view.delegate = context.coordinator
        view.backgroundColor = .clear
        view.isEditable = false
        view.isSelectable = true
        view.isScrollEnabled = false
        view.textContainerInset = .zero
        view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.open = openURL
        let readingFontPref = AppleReadingFontPreference.current
        let fontScalePref = AppleFontScalePreference.current
        let readingFontRaw = readingFontPref.rawValue
        let fontScaleRaw = fontScalePref.rawValue
        let isDark = context.environment.colorScheme == .dark
        let dynamicTypeSize = context.environment.dynamicTypeSize
        let effectiveReveal: AppleStreamingRevealMode = reduceMotion ? .inactive : revealMode
        if context.coordinator.matchesLastRender(
            value: value,
            font: font,
            spacing: spacing,
            userBubble: userBubble,
            readingFontRaw: readingFontRaw,
            fontScaleRaw: fontScaleRaw,
            isDark: isDark,
            dynamicTypeSize: dynamicTypeSize
        ) {
            context.coordinator.updateInk(in: view, mode: effectiveReveal, changed: false)
            return
        }

        let cacheKey = "\(value.characters.count):\(value.hashValue)|f=\(String(describing: font))|s=\(Int((spacing * 10).rounded()))|u=\(userBubble)|rf=\(readingFontRaw)|fs=\(fontScaleRaw)|d=\(isDark)|dt=\(dynamicTypeSize)"
        let color = userBubble ? UIColor(DesignTokens.userBubbleForegroundColor) : UIColor.label
        let output: NSAttributedString
        let naturalWidth: CGFloat

        if let cached = SelectableMessageTextCache.attributed(for: cacheKey, matching: value) {
            output = cached.attributed
            naturalWidth = cached.naturalWidth
        } else {
            let mutable = NSMutableAttributedString(attributedString: NSAttributedString(value))
            let paragraph = NSMutableParagraphStyle()
            paragraph.lineSpacing = spacing
            mutable.addAttribute(.paragraphStyle, value: paragraph, range: NSRange(location: 0, length: mutable.length))
            let baseBodyFont = UIFont.preferredFont(forTextStyle: .body)
            let readingFontDesign = readingFontPref.uiFontDesign
            let fontScaleMultiplier = fontScalePref.multiplier
            var offset = 0
            for run in value.runs {
                let length = String(value[run.range].characters).utf16.count
                let range = NSRange(location: offset, length: length)
                offset += length
                var face = run.swiftUI.font ?? font ?? .body
                let intent = run.inlinePresentationIntent ?? []
                if intent.contains(.code) { face = face.monospaced() }
                if intent.contains(.stronglyEmphasized) { face = face.bold() }
                if intent.contains(.emphasized) { face = face.italic() }
                if run.link != nil {
                    if AppleInlineReferenceStyle.safeWebURL(run.link) != nil {
                        mutable.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: range)
                    } else {
                        mutable.removeAttribute(.link, range: range)
                    }
                }
                if intent.contains(.strikethrough) {
                    mutable.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: range)
                }
                let resolved: UIFont
                if #available(iOS 26, *) {
                    resolved = face.resolve(in: context.environment.fontResolutionContext).ctFont as UIFont
                } else {
                    let design: UIFontDescriptor.SystemDesign = intent.contains(.code) ? .monospaced : readingFontDesign
                    var descriptor = baseBodyFont.fontDescriptor.withDesign(design) ?? baseBodyFont.fontDescriptor
                    var traits = descriptor.symbolicTraits
                    if intent.contains(.stronglyEmphasized) { traits.insert(.traitBold) }
                    if intent.contains(.emphasized) { traits.insert(.traitItalic) }
                    descriptor = descriptor.withSymbolicTraits(traits) ?? descriptor
                    resolved = UIFont(descriptor: descriptor, size: baseBodyFont.pointSize * fontScaleMultiplier)
                }
                mutable.addAttribute(.font, value: resolved, range: range)
                mutable.addAttribute(.foregroundColor, value: run.swiftUI.foregroundColor.map { UIColor($0) } ?? color, range: range)
            }
            output = mutable
            naturalWidth = ceil(mutable.size().width)
            SelectableMessageTextCache.storeAttributed(output, value: value, naturalWidth: naturalWidth, for: cacheKey)
        }

        // Replacing attributedText while the user drags a handle clears the selection.
        let changed = context.coordinator.source?.isEqual(to: output) != true
        if changed { context.coordinator.replace(output, in: view) }
        context.coordinator.currentCacheKey = cacheKey
        context.coordinator.cachedNaturalWidth = naturalWidth
        context.coordinator.recordLastRender(
            value: value,
            font: font,
            spacing: spacing,
            userBubble: userBubble,
            readingFontRaw: readingFontRaw,
            fontScaleRaw: fontScaleRaw,
            isDark: isDark,
            dynamicTypeSize: dynamicTypeSize
        )
        context.coordinator.updateInk(in: view, mode: effectiveReveal, changed: changed)
        if userBubble {
            view.tintColor = color
            view.linkTextAttributes = [.foregroundColor: UIColor(red: 0.58, green: 0.77, blue: 1, alpha: 1)]
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        let key = context.coordinator.currentCacheKey
        let proposedWidth = proposal.width.map { max(1, ceil($0)) }
        if let key, let cached = context.coordinator.cachedSize(for: key, proposedWidth: proposedWidth) {
            return cached
        }
        let natural = context.coordinator.cachedNaturalWidth ?? ceil(uiView.attributedText.size().width)
        context.coordinator.cachedNaturalWidth = natural
        let width = max(1, min(proposal.width ?? natural, natural))
        let size = uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude))
        let result = CGSize(width: width, height: ceil(size.height))
        if let key {
            context.coordinator.storeCachedSize(result, for: key, proposedWidth: proposedWidth)
        }
        return result
    }
}

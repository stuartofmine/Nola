// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Markdown parsing, caching, streaming, code, table, and Mermaid rendering for ChatBubble.
//
import SwiftUI
import UIKit
import BeautifulMermaid
import SwiftMath

enum ChatMarkdownDisplayNormalizer {
    private static let htmlBreakRegex: NSRegularExpression = {
        try! NSRegularExpression(pattern: #"<br\s*/?>"#, options: [.caseInsensitive])
    }()

    static func replaceHTMLBreaks(_ text: String) -> String {
        guard text.contains("<") else { return text }
        guard text.contains("`") else {
            return replaceBreakTags(in: text)
        }

        var result = ""
        result.reserveCapacity(text.count)
        var segmentStart = text.startIndex
        var index = text.startIndex

        while index < text.endIndex {
            if text[index] == "`" {
                let tickStart = index
                while index < text.endIndex, text[index] == "`" {
                    index = text.index(after: index)
                }
                let tickCount = text.distance(from: tickStart, to: index)

                if let closeEnd = findClosingBackticks(in: text, from: index, count: tickCount) {
                    if segmentStart < tickStart {
                        result += replaceBreakTags(in: String(text[segmentStart..<tickStart]))
                    }
                    result += text[tickStart..<closeEnd]
                    index = closeEnd
                    segmentStart = closeEnd
                }
            } else {
                index = text.index(after: index)
            }
        }

        if segmentStart < text.endIndex {
            result += replaceBreakTags(in: String(text[segmentStart..<text.endIndex]))
        }
        return result
    }

    private static func replaceBreakTags(in text: String) -> String {
        guard text.contains("<") else { return text }
        let range = NSRange(text.startIndex..., in: text)
        return htmlBreakRegex.stringByReplacingMatches(in: text, options: [], range: range, withTemplate: "\n")
    }

    private static func findClosingBackticks(
        in text: String,
        from start: String.Index,
        count: Int
    ) -> String.Index? {
        var index = start
        while index < text.endIndex {
            if text[index] == "`" {
                let runStart = index
                while index < text.endIndex, text[index] == "`" {
                    index = text.index(after: index)
                }
                if text.distance(from: runStart, to: index) == count {
                    return index
                }
            } else {
                index = text.index(after: index)
            }
        }
        return nil
    }

    static func preservingSoftLineBreaks(in markdown: String) -> String {
        let breakNormalized = replaceHTMLBreaks(markdown)
        let lines = breakNormalized.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard lines.count > 1 else { return breakNormalized }

        var output = ""
        var inFence = false

        for index in lines.indices {
            let line = lines[index]
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            let isFence = trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~")

            output += line

            guard index < lines.index(before: lines.endIndex) else { continue }

            if isFence {
                inFence.toggle()
                output += "\n"
                continue
            }

            let nextLine = lines[lines.index(after: index)]
            let nextTrimmed = nextLine.trimmingCharacters(in: .whitespaces)
            let alreadyHardBreak = line.hasSuffix("  ") || line.hasSuffix("\\")
            let shouldPreserveAsHardBreak = !inFence && !trimmed.isEmpty && !nextTrimmed.isEmpty && !alreadyHardBreak

            output += shouldPreserveAsHardBreak ? "  \n" : "\n"
        }

        return output
    }
}

struct ChatSmoothStreamingMarkdownView: View {
    let content: String
    let isStreaming: Bool
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(content: String, isStreaming: Bool) {
        self.content = content
        self.isStreaming = isStreaming
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: content, isStreaming: isStreaming)))
    }

    private func revealMode(for block: AppleStreamingMarkdownRenderBlock) -> AppleStreamingRevealMode {
        guard presentation.snapshot.isStreaming else {
            return presentation.hasStreamed ? .settling : .inactive
        }
        return block.ordinal >= presentation.initialBlockCount ? .newBlock : .appendOnly
    }

    var body: some View {
        let current = presentation.snapshot
        let blocks = presentation.buffer.renderBlocks(settleTail: !current.isStreaming)
        VStack(alignment: .leading, spacing: 6) {
            ForEach(blocks) { block in
                ChatStableStreamingMarkdownBlockView(
                    block: block,
                    revealMode: revealMode(for: block)
                )
                    .equatable()
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityElement(children: .contain)
                    .accessibilityIdentifier(block.isMutableTail
                        ? "chat.assistant.markdown.tail"
                        : "chat.assistant.markdown.committed.\(block.ordinal)")
            }
            if current.isStreaming {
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

private struct ChatStableStreamingMarkdownBlockView: View, Equatable {
    let block: AppleStreamingMarkdownRenderBlock
    let revealMode: AppleStreamingRevealMode
    var body: some View {
        ChatMarkdownView(
            content: block.isMutableTail
                ? AppleStreamingMarkdownTailNormalizer.stabilize(block.markdown)
                : block.markdown,
            isMutableTail: block.isMutableTail
        )
        .environment(\.appleStreamingRevealMode, revealMode)
    }
}

private struct ChatStreamingActivityIndicator: View {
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
    let content: String
    var isMutableTail = false

    private var blocks: [ChatMarkdownRenderedBlock] {
        ChatMarkdownBlockCache.shared.blocks(for: content)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ForEach(blocks) { rendered in
                blockView(rendered.block)
            }
        }
        .textSelection(.enabled)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder
    private func blockView(_ block: ChatMarkdownBlock) -> some View {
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
                .font(.body)
                .foregroundColor(.primary)
                .lineSpacing(IOSChatProseMetrics.lineSpacing)
        case .unorderedList(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    ChatMarkdownListItemView(item: items[index])
                }
            }
            .accessibilityIdentifier("chat.assistant.markdown.unordered-list")
        case .orderedList(let items):
            VStack(alignment: .leading, spacing: 4) {
                ForEach(items.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(items[index].number).")
                            .font(.body.weight(.semibold))
                            .foregroundColor(.secondary)
                            .monospacedDigit()
                        ChatMarkdownInlineText(items[index].text)
                            .font(.body)
                            .foregroundColor(.primary)
                            .lineSpacing(IOSChatProseMetrics.lineSpacing)
                    }
                }
            }
            .accessibilityIdentifier("chat.assistant.markdown.ordered-list")
        case .quote(let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5)
                    .fill(DesignTokens.primaryColor.opacity(0.55))
                    .frame(width: 3)
                ChatMarkdownInlineText(text)
                    .font(.callout)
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
                ChatMarkdownMermaidBlock(source: text)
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
            return .title3.weight(.bold)
        case 2:
            return .headline.weight(.bold)
        case 3:
            return .subheadline.weight(.bold)
        default:
            return .callout.weight(.semibold)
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
        storage.countLimit = 4096
        return storage
    }()

    private static let attributedCache: NSCache<NSString, ChatMarkdownInlineCacheEntry> = {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 4096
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
        let styled = AppleInlineReferenceStyle.applying(to: parsed, color: DesignTokens.secondaryContentColor)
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
            AppleStreamingAttributedText(value: ChatMarkdownInlineCache.attributed(for: text))
        } else {
            ChatInlineFlowLayout(horizontalSpacing: 0, verticalSpacing: 3) {
                ForEach(tokens.indices, id: \.self) { index in
                    switch tokens[index] {
                    case .text(let value):
                        if !value.isEmpty {
                            AppleStreamingAttributedText(value: ChatMarkdownInlineCache.attributed(for: value))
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
    let text: String
    let taskState: TaskState?

    enum TaskState {
        case checked
        case unchecked
    }
}

private struct ChatMarkdownListItemView: View {
    let item: ChatMarkdownListItem

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let taskState = item.taskState {
                Image(systemName: taskState == .checked ? "checkmark.square.fill" : "square")
                    .font(.body.weight(.semibold))
                    .foregroundColor(taskState == .checked ? DesignTokens.primaryColor : .secondary)
                    .accessibilityHidden(true)
            } else {
                Text("•")
                    .font(.body.weight(.semibold))
                    .foregroundColor(.secondary)
            }
            ChatMarkdownInlineText(item.text)
                .font(.body)
                .foregroundColor(.primary)
                .lineSpacing(IOSChatProseMetrics.lineSpacing)
        }
        .accessibilityElement(children: .combine)
        .accessibilityValue(item.taskState.map { state in
            NSLocalizedString(state == .checked ? "chat.checklist.checked" : "chat.checklist.unchecked", comment: "Markdown checklist state")
        } ?? "")
    }
}


private struct ChatMarkdownCodeBlock: View {
    @Environment(\.colorScheme) private var colorScheme
    let language: String?
    let text: String
    @State private var showCopiedHint = false
    @State private var copyFeedbackTask: Task<Void, Never>?

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(codeLabel.uppercased())
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .tracking(0.5)
                    .foregroundColor(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                Spacer(minLength: 8)
                Button {
                    copyCode()
                } label: {
                    Label(
                        showCopiedHint
                            ? NSLocalizedString("chat.markdown.code.copied", value: "Copied", comment: "Code copied")
                            : NSLocalizedString("chat.markdown.code.copy", value: "Copy", comment: "Copy code"),
                        systemImage: showCopiedHint ? "checkmark" : "doc.on.doc"
                    )
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(showCopiedHint ? DesignTokens.successColor : DesignTokens.primaryColor)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(
                        (showCopiedHint ? DesignTokens.successColor.opacity(0.14) : Color.primary.opacity(0.07)),
                        in: Capsule()
                    )
                    .overlay {
                        Capsule()
                            .strokeBorder(
                                showCopiedHint
                                    ? DesignTokens.successColor.opacity(0.32)
                                    : DesignTokens.hairlineBorderColor(for: colorScheme),
                                lineWidth: 0.5
                            )
                    }
                    .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(text.isEmpty)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 2)
            .background(Color.primary.opacity(0.035))

            Rectangle()
                .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                .frame(height: 0.5)

            ScrollView(.horizontal, showsIndicators: true) {
                AppleStreamingAttributedText(value: AttributedString(text))
                    .font(.system(size: 13.5, design: .monospaced))
                    .lineSpacing(4.5)
                    .foregroundColor(.primary)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: true, vertical: false)
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.rowFillColor.opacity(colorScheme == .dark ? 0.72 : 0.85))
        )
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
        .onDisappear {
            copyFeedbackTask?.cancel()
            showCopiedHint = false
        }
        .onChange(of: text) { _, _ in
            copyFeedbackTask?.cancel()
            showCopiedHint = false
        }
    }

    private func copyCode() {
        guard !text.isEmpty else { return }
        UIPasteboard.general.string = text
        NolaHaptics.success()
        copyFeedbackTask?.cancel()
        withAnimation(.easeOut(duration: 0.12)) {
            showCopiedHint = true
        }
        copyFeedbackTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.1)) } catch { return }
            withAnimation(.easeIn(duration: 0.16)) {
                showCopiedHint = false
            }
        }
    }

    private var codeLabel: String {
        let normalized = language?.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let normalized, !normalized.isEmpty else {
            return NSLocalizedString("chat.markdown.code", value: "Code", comment: "Code block label")
        }
        return normalized.lowercased()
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

    private var allRows: [[String]] {
        [table.headers] + table.rows
    }

    var body: some View {
        ScrollView(.horizontal, showsIndicators: true) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(allRows.indices, id: \.self) { rowIndex in
                    HStack(alignment: .top, spacing: 0) {
                        let row = allRows[rowIndex]
                        ForEach(row.indices, id: \.self) { columnIndex in
                            let alignment = table.alignments.indices.contains(columnIndex)
                                ? table.alignments[columnIndex]
                                : .leading
                            ChatMarkdownInlineText(row[columnIndex])
                                .font(rowIndex == 0 ? .subheadline.weight(.semibold) : .subheadline)
                                .foregroundColor(.primary)
                                .lineSpacing(3.5)
                                .multilineTextAlignment(alignment.textAlignment)
                                .frame(width: columnWidth, alignment: alignment.frameAlignment)
                                .fixedSize(horizontal: false, vertical: true)
                                .padding(.horizontal, 10)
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


private struct ChatMarkdownMermaidBlock: View {
    let source: String
    @Environment(\.colorScheme) private var colorScheme
    @State private var parseError: Error?
    @State private var diagramBounds: CGRect = .zero
    @State private var copied = false

    private func copySource() {
        UIPasteboard.general.string = source
        copied = true
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }

    var body: some View {
        Group {
            if AppleMermaidV11Support.isAvailable {
                AppleMermaidV11DiagramView(source: source)
            } else if parseError == nil {
                VStack(spacing: 0) {
                    HStack(spacing: 6) {
                        Label {
                            Text(verbatim: "Mermaid")
                        } icon: {
                            Image(systemName: "point.3.connected.trianglepath.dotted")
                        }
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.secondary)
                        Spacer(minLength: 0)
                        Button {
                            copySource()
                        } label: {
                            Label(
                                copied ? String(localized: "Copied") : String(localized: "Copy"),
                                systemImage: copied ? "checkmark" : "doc.on.doc"
                            )
                            .font(.system(size: 11, weight: .medium))
                            .fixedSize(horizontal: true, vertical: false)
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(copied ? Color.green : Color.secondary)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(Color.primary.opacity(0.038))
                    Divider().opacity(0.5)
                    ScrollView(.horizontal, showsIndicators: true) {
                        MermaidDiagramView(
                            source: source,
                            theme: mermaidTheme,
                            parseError: $parseError,
                            diagramBounds: $diagramBounds
                        )
                        .frame(width: renderedDiagramSize.width, height: renderedDiagramSize.height)
                        .padding(12)
                    }
                    .frame(height: containerHeight)
                }
            } else {
                ChatMarkdownCodeBlock(language: "mermaid", text: source)
            }
        }
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.primaryColor.opacity(0.04))
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .stroke(DesignTokens.borderColor, lineWidth: 1)
        )
        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        .onChange(of: source) { _, _ in
            parseError = nil
            diagramBounds = .zero
        }
        .onChange(of: colorScheme) { _, _ in
            diagramBounds = .zero
        }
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
            return CGSize(width: 300, height: 180)
        }
        return CGSize(
            width: max(300, ceil(diagramBounds.width)),
            height: max(180, ceil(diagramBounds.height))
        )
    }

    private var renderedDiagramSize: CGSize {
        let maxContentHeight: CGFloat = 336
        let base = diagramSize
        guard base.height > maxContentHeight else { return base }
        let scale = maxContentHeight / base.height
        return CGSize(
            width: max(300, ceil(base.width * scale)),
            height: maxContentHeight
        )
    }

    private var containerHeight: CGFloat {
        min(360, max(180, diagramSize.height + 24))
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

enum ChatMarkdownRuntimeInspector {
    static func blockKinds(in markdown: String) -> [String] {
        ChatMarkdownBlockParser.parse(markdown).map(\.runtimeKind)
    }
}

struct OrderedItem {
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
            let normalizedAlignments = normalizeTableAlignments(tableAlignments, columnCount: columnCount)
            blocks.append(.table(ChatMarkdownTableData(headers: header, alignments: normalizedAlignments, rows: normalizedRows)))
            tableHeader = nil
            tableAlignments.removeAll()
            tableRows.removeAll()
        }

        func flushTextBlocks() {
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
                flushTextBlocks()
                continue
            }

            if let headerCells = tableCells(in: line) {
                let nextIndex = index + 1
                if nextIndex < lines.count,
                   let alignments = tableSeparatorAlignments(lines[nextIndex].trimmingCharacters(in: .whitespaces)) {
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

            if let item = unorderedItem(in: line) {
                flushParagraph()
                flushOrderedList()
                flushQuote()
                unorderedItems.append(item)
                continue
            }

            if let item = orderedItem(in: line) {
                flushParagraph()
                flushUnorderedList()
                flushQuote()
                orderedItems.append(item)
                continue
            }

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
        if trimmedLine.hasPrefix("```") { return "```" }
        if trimmedLine.hasPrefix("~~~") { return "~~~" }
        return nil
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
        return trimmedLine.hasPrefix(marker)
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
        let withoutEdgePipes = withoutLeadingPipe.hasSuffix("|")
            ? String(withoutLeadingPipe.dropLast())
            : withoutLeadingPipe
        let cells = splitTableCells(withoutEdgePipes)
        guard cells.count >= 2 else { return nil }
        return cells
    }

    private static func tableSeparatorAlignments(_ trimmedLine: String) -> [ChatMarkdownTableAlignment]? {
        guard let cells = tableCells(in: trimmedLine), cells.count >= 2 else { return nil }
        var alignments: [ChatMarkdownTableAlignment] = []
        for cell in cells {
            let token = cell.trimmingCharacters(in: .whitespaces)
            guard token.count >= 3, token.contains("-") else { return nil }
            guard token.allSatisfy({ $0 == "-" || $0 == ":" }) else { return nil }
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
        if cells.count == columnCount {
            return cells
        }
        if cells.count > columnCount {
            return Array(cells.prefix(columnCount))
        }
        return cells + Array(repeating: "", count: columnCount - cells.count)
    }

    private static func normalizeTableAlignments(_ alignments: [ChatMarkdownTableAlignment], columnCount: Int) -> [ChatMarkdownTableAlignment] {
        if alignments.count == columnCount {
            return alignments
        }
        if alignments.count > columnCount {
            return Array(alignments.prefix(columnCount))
        }
        return alignments + Array(repeating: .leading, count: columnCount - alignments.count)
    }
}


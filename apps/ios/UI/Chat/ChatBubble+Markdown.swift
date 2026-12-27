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
    let conversationID: String?
    private let initialWasEmpty: Bool
    @StateObject private var presentation: AppleMarkdownPresentationScheduler

    init(content: String, isStreaming: Bool, showsActivity: Bool = true, conversationID: String? = nil) {
        self.showsActivity = showsActivity
        self.content = content
        self.isStreaming = isStreaming
        self.conversationID = conversationID
        self.initialWasEmpty = content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        _presentation = StateObject(wrappedValue: AppleMarkdownPresentationScheduler(
            .init(content: content, isStreaming: isStreaming),
            pacesBursts: true
        ))
    }

    var body: some View {
        let current = isStreaming ? presentation.snapshot : AppleMarkdownRenderSnapshot(content: content, isStreaming: false)
        VStack(alignment: .leading, spacing: 0) {
            if !current.isStreaming {
                ChatMarkdownView(content: current.content, isMutableTail: false, conversationID: conversationID)
                    .environment(\.appleStreamingRevealMode, presentation.hasStreamed ? .settling : .inactive)
                    .accessibilityIdentifier("chat.assistant.markdown.committed.0")
            } else {
                let visibleBlocks = presentation.buffer.renderBlocks(settleTail: false).compactMap { block -> (block: AppleStreamingMarkdownRenderBlock, source: String)? in
                    let blockSource = block.isMutableTail
                        ? AppleStreamingMarkdownTailNormalizer.stabilize(block.markdown)
                        : block.markdown
                    return blockSource.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? nil : (block, blockSource)
                }
                ForEach(Array(visibleBlocks.enumerated()), id: \.element.block.id) { index, entry in
                    let isNewStreamBlock = initialWasEmpty || entry.block.ordinal >= presentation.initialBlockCount
                    let revealMode: AppleStreamingRevealMode = if entry.block.isMutableTail {
                        isNewStreamBlock ? .newBlock : .appendOnly
                    } else {
                        isNewStreamBlock ? .settling : .inactive
                    }
                    let topGap: CGFloat = index == 0
                        ? 0
                        : ChatMarkdownView.interPartitionTopSpacing(previousSource: visibleBlocks[index - 1].source, currentSource: entry.source)
                    ChatMarkdownView(content: entry.source, isMutableTail: entry.block.isMutableTail, conversationID: conversationID)
                        .environment(\.appleStreamingRevealMode, revealMode)
                        .padding(.top, topGap)
                }
            }
            if showsActivity && current.isStreaming {
                ChatStreamingActivityIndicator()
                    .frame(height: 8, alignment: .leading)
                    .padding(.top, 8)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .transaction { $0.animation = nil }
        .onChange(of: AppleMarkdownRenderSnapshot(content: content, isStreaming: isStreaming), initial: true) { _, next in
            presentation.submit(next)
        }
        .onDisappear { presentation.cancel() }
    }
}

struct ChatStreamingActivityIndicator: View {
    @Environment(\.scenePhase) private var scenePhase
    @State private var isVisible = false
    private var isPaused: Bool { scenePhase != .active || !isVisible }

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

/// Bounded NSCache for finalized parsed Markdown blocks keyed by `(hashValue, utf8.count)`
/// with source verification so scrolling long chats and streaming sibling turns never re-parse
/// or evict finalized Markdown.
final class ChatMarkdownBlockCache: @unchecked Sendable {
    static let shared = ChatMarkdownBlockCache()

    private final class Entry {
        let source: String
        let blocks: [ChatMarkdownRenderedBlock]
        init(source: String, blocks: [ChatMarkdownRenderedBlock]) {
            self.source = source
            self.blocks = blocks
        }
    }

    private let cache: NSCache<NSString, Entry> = {
        let cache = NSCache<NSString, Entry>()
        cache.countLimit = 384
        cache.totalCostLimit = 6 * 1024 * 1024
        return cache
    }()

    fileprivate func blocks(for content: String, cacheable: Bool = true) -> [ChatMarkdownRenderedBlock] {
        let key = "\(content.hashValue):\(content.utf8.count)" as NSString
        if cacheable, let hit = cache.object(forKey: key), hit.source == content {
            return hit.blocks
        }
        var occurrence: [String: Int] = [:]
        let parsed = ChatMarkdownBlockParser.parse(content).map { block in
            let kind = block.runtimeKind
            let index = occurrence[kind, default: 0]
            occurrence[kind] = index + 1
            return ChatMarkdownRenderedBlock(id: "\(kind)-\(index)", block: block)
        }
        if cacheable {
            cache.setObject(Entry(source: content, blocks: parsed), forKey: key, cost: max(64, content.utf8.count))
        }
        return parsed
    }

    func cachedBlockIDs(for content: String) -> [String] { blocks(for: content, cacheable: true).map(\.id) }
    func removeAll() { cache.removeAllObjects() }
}

struct ChatMarkdownView: View {
    @ScaledMetric(relativeTo: .body) private var listIndent: CGFloat = 20
    let content: String
    var isMutableTail = false
    var conversationID: String? = nil

    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFont: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    private var fontScale: CGFloat { (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier }
    private func inset(for depth: Int) -> CGFloat { min(88, CGFloat(depth) * listIndent) }
    private func scaledFont(for style: UIFont.TextStyle, weight: UIFont.Weight = .regular) -> Font {
        let base = UIFont.preferredFont(forTextStyle: style).pointSize
        let editorialBump: CGFloat = style == .body ? 0.5 : 0
        return readingFont.swiftUIFont(size: (base + editorialBump) * fontScale, weight: weight)
    }

    private var blocks: [ChatMarkdownRenderedBlock] {
        ChatMarkdownBlockCache.shared.blocks(for: content, cacheable: !isMutableTail)
    }

    var body: some View {
        let renderedBlocks = blocks
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(renderedBlocks.enumerated()), id: \.element.id) { index, rendered in
                blockView(rendered.block, isMutableTail: isMutableTail && index == renderedBlocks.count - 1)
                    .padding(.top, index == 0 ? 0 : blockTopSpacing(before: rendered.block, after: renderedBlocks[index - 1].block))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fontDesign(nil)
    }

    static func blockTopSpacing(before block: ChatMarkdownBlock, after previous: ChatMarkdownBlock) -> CGFloat {
        if case .heading = previous { return 6 }
        if case .heading(let level, _) = block { return level <= 2 ? 22 : 18 }
        return 10
    }

    static func interPartitionTopSpacing(previousSource: String, currentSource: String) -> CGFloat {
        let prevTrimmed = previousSource.trimmingCharacters(in: .whitespacesAndNewlines)
        let lastPrevLine = prevTrimmed.split(separator: "\n", omittingEmptySubsequences: true).last.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        if lastPrevLine.hasPrefix("#") {
            let level = lastPrevLine.prefix { $0 == "#" }.count
            if (1...6).contains(level), lastPrevLine.dropFirst(level).first == " " {
                return 6
            }
        }
        let currTrimmed = currentSource.trimmingCharacters(in: .whitespacesAndNewlines)
        let firstCurrLine = currTrimmed.split(separator: "\n", omittingEmptySubsequences: true).first.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        if firstCurrLine.hasPrefix("#") {
            let level = firstCurrLine.prefix { $0 == "#" }.count
            if (1...6).contains(level), firstCurrLine.dropFirst(level).first == " " {
                return level <= 2 ? 22 : 18
            }
        }
        return 10
    }

    private func blockTopSpacing(before block: ChatMarkdownBlock, after previous: ChatMarkdownBlock) -> CGFloat {
        Self.blockTopSpacing(before: block, after: previous)
    }

    private func headingTracking(_ level: Int) -> CGFloat {
        switch level { case 1: -0.4; case 2: -0.3; case 3: -0.18; default: -0.08 }
    }

    @ViewBuilder
    private func blockView(_ block: ChatMarkdownBlock, isMutableTail: Bool) -> some View {
        let bodyLineSpacing = UIFontMetrics(forTextStyle: .body).scaledValue(for: 6.5)
        switch block {
        case .heading(let level, let text):
            ChatMarkdownInlineText(text)
                .font(headingFont(level)).tracking(headingTracking(level)).foregroundColor(.primary)
                .accessibilityElement(children: .combine).accessibilityLabel(Text(text)).accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("chat.assistant.markdown.heading.\(level)")
        case .paragraph(let text):
            ChatMarkdownInlineText(text).font(scaledFont(for: .body)).foregroundColor(.primary).lineSpacing(bodyLineSpacing)
        case .unorderedList(let items):
            VStack(alignment: .leading, spacing: 7) {
                ForEach(items.indices, id: \.self) { index in
                    ChatMarkdownListItemView(item: items[index])
                        .padding(.leading, inset(for: items[index].depth))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("chat.assistant.markdown.unordered-list")
        case .orderedList(let items):
            VStack(alignment: .leading, spacing: 5) {
                ForEach(items.indices, id: \.self) { index in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text("\(items[index].number).")
                            .font(scaledFont(for: .body, weight: .semibold))
                            .foregroundColor(.secondary)
                            .monospacedDigit()
                            .fixedSize(horizontal: true, vertical: false)
                            .frame(minWidth: 22, alignment: .trailing)
                        ChatMarkdownInlineText(items[index].text)
                            .font(scaledFont(for: .body))
                            .foregroundColor(.primary)
                            .lineSpacing(bodyLineSpacing)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, inset(for: items[index].depth))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityIdentifier("chat.assistant.markdown.ordered-list")
        case .quote(let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5).fill(DesignTokens.primaryColor.opacity(0.55)).frame(width: 3)
                ChatMarkdownInlineText(text)
                    .font(scaledFont(for: .callout))
                    .foregroundColor(.secondary)
                    .lineSpacing(4.5)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 2)
            .modifier(ChatStreamingBlockEntranceModifier())
        case .code(let language, let text):
            if !isMutableTail, language?.lowercased() == "svg" {
                AppleSafeSvgDiagramView(source: text)
                    .modifier(ChatStreamingBlockEntranceModifier())
            } else {
                ChatMarkdownCodeBlock(language: language, text: text)
                    .modifier(ChatStreamingBlockEntranceModifier())
            }
        case .math(let text):
            ChatMarkdownMathBlock(text: text)
                .modifier(ChatStreamingBlockEntranceModifier())
        case .mermaid(let text):
            if isMutableTail {
                ChatMarkdownCodeBlock(language: "mermaid", text: text)
                    .modifier(ChatStreamingBlockEntranceModifier())
            } else {
                AppleMermaidV11DiagramView(source: text)
                    .modifier(ChatStreamingBlockEntranceModifier())
            }
        case .table(let table):
            ChatMarkdownTableBlock(table: table)
                .modifier(ChatStreamingBlockEntranceModifier())
        case .image(let alt, let url):
            if !isMutableTail {
                ChatResolvedImageView(uri: url, altText: alt.isEmpty ? nil : alt, conversationID: conversationID, maxHeight: 300).padding(.vertical, 2)
            } else {
                HStack(spacing: 6) {
                    Image(systemName: "photo").font(.caption).foregroundStyle(.secondary)
                    Text(alt.isEmpty ? url : alt).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }.padding(.vertical, 2)
            }
        case .rule:
            NolaDivider().padding(.vertical, 4)
        }
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: readingFont.swiftUIFont(size: UIFontMetrics(forTextStyle: .title2).scaledValue(for: 22) * fontScale, weight: .bold)
        case 2: readingFont.swiftUIFont(size: UIFontMetrics(forTextStyle: .title3).scaledValue(for: 19.5) * fontScale, weight: .semibold)
        case 3: readingFont.swiftUIFont(size: UIFontMetrics(forTextStyle: .headline).scaledValue(for: 18) * fontScale, weight: .semibold)
        default: readingFont.swiftUIFont(size: UIFontMetrics(forTextStyle: .callout).scaledValue(for: 16.5) * fontScale, weight: .semibold)
        }
    }
}

fileprivate struct ChatMarkdownRenderedBlock: Identifiable { let id: String; let block: ChatMarkdownBlock }

private final class ChatMarkdownInlineCacheEntry: NSObject {
    let tokens: [ChatMarkdownInlineToken]
    let attributed: AttributedString?
    init(tokens: [ChatMarkdownInlineToken], attributed: AttributedString?) {
        self.tokens = tokens; self.attributed = attributed
    }
}

private enum ChatMarkdownInlineCache {
    private static func makeCache() -> NSCache<NSString, ChatMarkdownInlineCacheEntry> {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 1024; storage.totalCostLimit = 2 * 1024 * 1024
        return storage
    }
    private static let tokensCache = makeCache()
    private static let attributedCache = makeCache()

    static func tokens(for text: String) -> [ChatMarkdownInlineToken] {
        let key = text as NSString
        if let hit = tokensCache.object(forKey: key) { return hit.tokens }
        let parsed = ChatMarkdownInlineMathParser.parse(text)
        tokensCache.setObject(ChatMarkdownInlineCacheEntry(tokens: parsed, attributed: nil), forKey: key)
        return parsed
    }

    static func attributed(for value: String) -> AttributedString {
        let key = value as NSString
        if let hit = attributedCache.object(forKey: key), let cached = hit.attributed { return cached }
        let breakNormalized = ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(value)
        let normalized = AppleInlineReferenceStyle.delimitBareWebURLs(
            ChatMarkdownDisplayNormalizer.preservingSoftLineBreaks(in: breakNormalized))
        let parsed = (try? AttributedString(
            markdown: normalized,
            options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace, failurePolicy: .returnPartiallyParsedIfPossible)
        )) ?? AttributedString(breakNormalized)
        var styled = AppleInlineReferenceStyle.applying(to: parsed, color: AppleInlineReferenceStyle.linkColor)
        if breakNormalized.contains("\n\n") {
            let characters = styled.characters
            var previousWasBreak = false
            for index in characters.indices {
                let isBreak = characters[index] == "\n"
                if previousWasBreak && isBreak { styled[index..<characters.index(after: index)].font = .system(size: 6) }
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
    init(_ text: String) { self.text = text; self.tokens = ChatMarkdownInlineCache.tokens(for: text) }

    var body: some View {
        if tokens.allSatisfy(\.isPlainText) {
            SelectableMessageText(value: ChatMarkdownInlineCache.attributed(for: text))
        } else {
            ChatInlineFlowLayout(horizontalSpacing: 0, verticalSpacing: 3) {
                ForEach(tokens.indices, id: \.self) { index in
                    switch tokens[index] {
                    case .text(let value):
                        if !value.isEmpty { SelectableMessageText(value: ChatMarkdownInlineCache.attributed(for: value)) }
                    case .math(let value):
                        ChatMathLabel(equation: value, mode: .text, fontSize: 17, alignment: .center)
                            .frame(minWidth: 18, minHeight: 22).padding(.horizontal, 3)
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
    enum TaskState { case checked, unchecked }
}

private struct ChatMarkdownListItemView: View {
    let item: ChatMarkdownListItem
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue

    private var readingFont: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    private var scaledBodySize: CGFloat {
        (UIFont.preferredFont(forTextStyle: .body).pointSize + 0.5) * (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let taskState = item.taskState {
                Image(systemName: taskState == .checked ? "checkmark.square.fill" : "square")
                    .font(readingFont.swiftUIFont(size: scaledBodySize, weight: .semibold))
                    .foregroundColor(taskState == .checked ? DesignTokens.primaryColor : .secondary)
                    .fixedSize(horizontal: true, vertical: false)
                    .frame(minWidth: 16, alignment: .center)
                    .accessibilityHidden(true)
            } else {
                Text("•")
                    .font(readingFont.swiftUIFont(size: scaledBodySize, weight: .semibold))
                    .foregroundColor(.secondary)
                    .fixedSize(horizontal: true, vertical: false)
                    .frame(minWidth: 14, alignment: .center)
            }
            ChatMarkdownInlineText(item.text)
                .font(readingFont.swiftUIFont(size: scaledBodySize))
                .foregroundColor(.primary)
                .lineSpacing(UIFontMetrics(forTextStyle: .body).scaledValue(for: 6.5))
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fontDesign(nil)
        .accessibilityElement(children: .combine)
        .accessibilityValue(item.taskState.map {
            NSLocalizedString($0 == .checked ? "chat.checklist.checked" : "chat.checklist.unchecked", comment: "Markdown checklist state")
        } ?? "")
    }
}

private struct ChatMarkdownCodeBlock: View {
    let language: String?
    let text: String
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    private var fontScale: CGFloat { (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier }

    var body: some View {
        AppleMarkdownCodeBlockView(
            language: language, source: text,
            copyLabel: NSLocalizedString("chat.markdown.code.copy", value: "Copy", comment: "Copy code"),
            copiedLabel: NSLocalizedString("chat.markdown.code.copied", value: "Copied", comment: "Code copied"),
            cornerRadius: DesignTokens.radius_md,
            onCopySuccess: { NolaHaptics.success() }
        ) {
            SelectableMessageText(value: AttributedString(text))
                .font(.system(size: 13.5 * fontScale, design: .monospaced))
                .lineSpacing(4.5).foregroundColor(.primary)
                .fixedSize(horizontal: true, vertical: false)
                .padding(.horizontal, 14).padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
    }
}

struct ChatMarkdownTableData {
    let headers: [String]; let alignments: [ChatMarkdownTableAlignment]; let rows: [[String]]
}

enum ChatMarkdownTableAlignment {
    case leading, center, trailing
    var frameAlignment: Alignment { switch self { case .leading: .leading; case .center: .center; case .trailing: .trailing } }
    var textAlignment: SwiftUI.TextAlignment { switch self { case .leading: .leading; case .center: .center; case .trailing: .trailing } }
}

private struct ChatMarkdownTableBlock: View {
    let table: ChatMarkdownTableData
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    @ScaledMetric(relativeTo: .subheadline) private var columnWidth: CGFloat = 128
    @State private var copied = false
    @State private var isExpanded = false
    @State private var copyResetTask: Task<Void, Never>?

    private var readingFont: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    private var scaledSubheadlineSize: CGFloat {
        UIFont.preferredFont(forTextStyle: .callout).pointSize * (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }
    private var columnCount: Int { max(1, table.headers.count, table.rows.map(\.count).max() ?? 0) }
    private var markdownSource: String { AppleMarkdownTableSerializer.markdownSource(headers: table.headers, rows: table.rows) }
    private var copyLabel: String { NSLocalizedString("chat.markdown.code.copy", value: "Copy", comment: "Copy table") }
    private var copiedLabel: String { NSLocalizedString("chat.markdown.code.copied", value: "Copied", comment: "Table copied") }
    private var expandLabel: String { NSLocalizedString("chat.markdown.expand", value: "Expand", comment: "Expand table") }
    private var iconForeground: Color { colorScheme == .dark ? Color.white.opacity(0.82) : Color.black.opacity(0.70) }

    private func copyMarkdown() {
        guard AppleMarkdownClipboard.copy(markdownSource) else { return }
        NolaHaptics.success()
        copyResetTask?.cancel()
        withAnimation(.easeOut(duration: 0.12)) { copied = true }
        copyResetTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.2)) } catch { return }
            guard !Task.isCancelled else { return }
            withAnimation(.easeIn(duration: 0.16)) { copied = false }
        }
    }

    @ViewBuilder
    private func tableGrid(minimum: CGFloat) -> some View {
        let count = columnCount, rows = [table.headers] + table.rows, cellSize = scaledSubheadlineSize
        VStack(alignment: .leading, spacing: 0) {
            ForEach(rows.indices, id: \.self) { rowIndex in
                HStack(alignment: .top, spacing: 0) {
                    let row = rows[rowIndex]
                    ForEach(0..<count, id: \.self) { columnIndex in
                        let alignment = table.alignments.indices.contains(columnIndex) ? table.alignments[columnIndex] : .leading
                        ChatMarkdownInlineText(columnIndex < row.count ? row[columnIndex] : "")
                            .font(readingFont.swiftUIFont(size: cellSize, weight: rowIndex == 0 ? .semibold : .regular).monospacedDigit())
                            .foregroundColor(.primary).lineSpacing(3.5)
                            .multilineTextAlignment(alignment.textAlignment)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.horizontal, 10)
                            .containerRelativeFrame(.horizontal, alignment: alignment.frameAlignment) { width, _ in max(minimum, width / CGFloat(count)) }
                            .padding(.vertical, 8).frame(maxHeight: .infinity, alignment: .top)
                            .background(rowIndex == 0 ? Color.primary.opacity(0.07) : Color.clear)
                            .overlay(alignment: .topLeading) {
                                Rectangle().fill(DesignTokens.borderColor).frame(width: 1).opacity(columnIndex == 0 ? 0 : 1)
                            }
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .overlay(alignment: .top) { Rectangle().fill(DesignTokens.borderColor).frame(height: 1).opacity(rowIndex == 0 ? 0 : 1) }
            }
        }
    }

    private var copyIconButton: some View {
        Button { copyMarkdown() } label: {
            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(copied ? Color.green : iconForeground)
                .contentTransition(.symbolEffect(.replace))
                .frame(minWidth: 44, minHeight: 44)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(copied ? copiedLabel : copyLabel)
    }

    var body: some View {
        let minimum = columnWidth + 20
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Spacer(minLength: 0)
                copyIconButton
                Button { isExpanded = true } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(iconForeground)
                        .frame(minWidth: 44, minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(expandLabel)
            }
            .padding(.horizontal, 4)
            .background(Color.primary.opacity(0.035))
            Rectangle().fill(DesignTokens.borderColor).frame(height: 0.75)
            ScrollView(.horizontal, showsIndicators: true) {
                tableGrid(minimum: minimum)
            }
        }
        .overlay(shape.stroke(DesignTokens.borderColor, lineWidth: 1))
        .clipShape(shape)
        .fontDesign(nil)
        .onDisappear { copyResetTask?.cancel(); copied = false }
        .sheet(isPresented: $isExpanded) {
            VStack(spacing: 0) {
                HStack(spacing: 4) {
                    Spacer(minLength: 0)
                    copyIconButton
                    Button { isExpanded = false } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(iconForeground)
                            .frame(minWidth: 44, minHeight: 44)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(NSLocalizedString("common.close", comment: "Close"))
                }
                .padding(.horizontal, 12)
                .background(Color.primary.opacity(0.035))
                Divider()
                ScrollView([.horizontal, .vertical], showsIndicators: true) {
                    tableGrid(minimum: minimum + 24)
                        .padding(16)
                }
            }
            .presentationDragIndicator(.visible)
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
    case image(alt: String, url: String)
    case rule
}

private extension ChatMarkdownBlock {
    var runtimeKind: String {
        switch self {
        case .heading: "heading"; case .paragraph: "paragraph"; case .unorderedList: "unordered-list"
        case .orderedList: "ordered-list"; case .quote: "quote"; case .code: "code"
        case .math: "math"; case .mermaid: "mermaid"; case .table: "table"; case .image: "image"; case .rule: "rule"
        }
    }
}

struct OrderedItem { var depth = 0; let number: Int; let text: String }

enum ChatMarkdownBlockParser {
    static func parse(_ markdown: String) -> [ChatMarkdownBlock] {
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard !lines.isEmpty else { return [] }

        var blocks: [ChatMarkdownBlock] = []
        var paragraphLines: [String] = [], unorderedItems: [ChatMarkdownListItem] = [], orderedItems: [OrderedItem] = []
        var listColumns: [Int] = [], quoteLines: [String] = [], codeLines: [String] = [], mathLines: [String] = []
        var tableHeader: [String]?, tableAlignments: [ChatMarkdownTableAlignment] = [], tableRows: [[String]] = []
        var skipTableSeparatorIndex: Int?, inFence = false, fenceMarker: String?, currentFenceLanguage: String?
        var inMathBlock = false, mathCloseMarker: String?

        func listDepth(_ line: String) -> Int {
            var column = 0
            for ch in line.prefix(while: { $0 == " " || $0 == "\t" }) { column += ch == "\t" ? 4 - column % 4 : 1 }
            while let previous = listColumns.last, previous > column { listColumns.removeLast() }
            if listColumns.last != column { listColumns.append(column) }
            return listColumns.count - 1
        }
        func flushParagraph() {
            let text = paragraphLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { blocks.append(.paragraph(text)) }
            paragraphLines.removeAll()
        }
        func flushUnorderedList() { if !unorderedItems.isEmpty { blocks.append(.unorderedList(unorderedItems)) }; unorderedItems.removeAll() }
        func flushOrderedList() { if !orderedItems.isEmpty { blocks.append(.orderedList(orderedItems)) }; orderedItems.removeAll() }
        func flushQuote() {
            let text = quoteLines.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
            if !text.isEmpty { blocks.append(.quote(text)) }
            quoteLines.removeAll()
        }
        func flushTable() {
            guard let header = tableHeader else { return }
            let normalizedRows = tableRows.map { AppleMarkdownTableSerializer.normalizedRow($0, columnCount: header.count) }
            blocks.append(.table(ChatMarkdownTableData(headers: header, alignments: tableAlignments, rows: normalizedRows)))
            tableHeader = nil; tableAlignments.removeAll(); tableRows.removeAll()
        }
        func flushTextBlocks(keepListDepth: Bool = false) {
            if !keepListDepth { listColumns.removeAll(keepingCapacity: true) }
            flushTable(); flushParagraph(); flushUnorderedList(); flushOrderedList(); flushQuote()
        }

        for index in lines.indices {
            if skipTableSeparatorIndex == index { skipTableSeparatorIndex = nil; continue }
            let line = lines[index], trimmed = line.trimmingCharacters(in: .whitespaces)

            if inMathBlock {
                if let marker = mathCloseMarker, trimmed == marker {
                    blocks.append(.math(mathLines.joined(separator: "\n")))
                    mathLines.removeAll(); inMathBlock = false; mathCloseMarker = nil
                } else { mathLines.append(line) }
                continue
            }
            if inFence {
                if let marker = fenceMarker, trimmed.hasPrefix(marker), trimmed.dropFirst(marker.count).allSatisfy({ $0 == marker.first }) {
                    let codeText = codeLines.joined(separator: "\n").trimmingCharacters(in: .newlines)
                    blocks.append(currentFenceLanguage?.lowercased() == "mermaid" ? .mermaid(codeText) : .code(language: currentFenceLanguage, text: codeText))
                    codeLines.removeAll(); inFence = false; fenceMarker = nil; currentFenceLanguage = nil
                } else { codeLines.append(line) }
                continue
            }
            if tableHeader != nil {
                if let rowCells = tableCells(in: line), tableSeparatorAlignments(trimmed) == nil {
                    tableRows.append(rowCells); continue
                }
                flushTable()
            }
            if let marker = openingFenceMarker(in: trimmed) {
                flushTextBlocks(); inFence = true; fenceMarker = marker
                currentFenceLanguage = fenceLanguage(in: trimmed, marker: marker); codeLines.removeAll(); continue
            }
            if let marker = openingMathMarker(in: trimmed) {
                flushTextBlocks()
                let rest = String(trimmed.dropFirst(marker.count)).trimmingCharacters(in: .whitespaces)
                if let inlineMath = closedSingleLineMath(rest, marker: marker) {
                    blocks.append(.math(inlineMath))
                } else {
                    inMathBlock = true; mathCloseMarker = marker == "$$" ? "$$" : "\\]"; mathLines.removeAll()
                    if !rest.isEmpty { mathLines.append(rest) }
                }
                continue
            }
            if trimmed.isEmpty { flushTextBlocks(keepListDepth: true); continue }
            if let headerCells = tableCells(in: line), index + 1 < lines.count,
               let alignments = tableSeparatorAlignments(lines[index + 1].trimmingCharacters(in: .whitespaces)),
               alignments.count == headerCells.count {
                flushTextBlocks(); tableHeader = headerCells; tableAlignments = alignments
                tableRows.removeAll(); skipTableSeparatorIndex = index + 1; continue
            }
            if isHorizontalRule(trimmed) { flushTextBlocks(); blocks.append(.rule); continue }
            if let heading = heading(in: trimmed) { flushTextBlocks(); blocks.append(.heading(level: heading.level, text: heading.text)); continue }
            if var item = unorderedItem(in: line) {
                item.depth = listDepth(line); flushParagraph(); flushOrderedList(); flushQuote(); unorderedItems.append(item); continue
            }
            if var item = orderedItem(in: line) {
                item.depth = listDepth(line); flushParagraph(); flushUnorderedList(); flushQuote(); orderedItems.append(item); continue
            }
            listColumns.removeAll(keepingCapacity: true)
            if let quote = quoteText(in: line) { flushParagraph(); flushUnorderedList(); flushOrderedList(); quoteLines.append(quote); continue }
            if let image = standaloneImage(in: trimmed) { flushTextBlocks(); blocks.append(.image(alt: image.alt, url: image.url)); continue }
            flushUnorderedList(); flushOrderedList(); flushQuote(); paragraphLines.append(line)
        }

        if inFence { blocks.append(.code(language: currentFenceLanguage, text: codeLines.joined(separator: "\n").trimmingCharacters(in: .newlines))) }
        if inMathBlock { blocks.append(.math(mathLines.joined(separator: "\n"))) }
        flushTextBlocks()
        return blocks
    }

    private static func standaloneImage(in trimmedLine: String) -> (alt: String, url: String)? {
        if trimmedLine.hasPrefix("[!["), trimmedLine.hasSuffix(")"), let splitRange = trimmedLine.range(of: "](", options: .backwards) {
            let inner = String(trimmedLine[trimmedLine.index(after: trimmedLine.startIndex)..<splitRange.lowerBound])
            if let parsed = parseImageSyntax(inner) { return parsed }
        }
        return parseImageSyntax(trimmedLine)
    }

    private static func parseImageSyntax(_ raw: String) -> (alt: String, url: String)? {
        guard raw.hasPrefix("!["), raw.hasSuffix(")") else { return nil }
        let afterBangBracket = raw.index(raw.startIndex, offsetBy: 2)
        var cursor = afterBangBracket, escaping = false, closeBracketIndex: String.Index?
        while cursor < raw.endIndex {
            let ch = raw[cursor]
            if escaping { escaping = false }
            else if ch == "\\" { escaping = true }
            else if ch == "]" { closeBracketIndex = cursor; break }
            cursor = raw.index(after: cursor)
        }
        guard let closeBracket = closeBracketIndex else { return nil }
        let openParen = raw.index(after: closeBracket)
        guard openParen < raw.endIndex, raw[openParen] == "(" else { return nil }
        let destStart = raw.index(after: openParen), destEnd = raw.index(before: raw.endIndex)
        guard destStart < destEnd else { return nil }
        let alt = String(raw[afterBangBracket..<closeBracket]).trimmingCharacters(in: .whitespaces)
        var dest = String(raw[destStart..<destEnd]).trimmingCharacters(in: .whitespaces)
        guard !dest.isEmpty else { return nil }
        if dest.hasPrefix("<"), let closeAngle = dest.firstIndex(of: ">") {
            dest = String(dest[dest.index(after: dest.startIndex)..<closeAngle])
        } else if let firstSpace = dest.firstIndex(where: \.isWhitespace) {
            dest = String(dest[..<firstSpace])
        }
        let cleanedURL = dest.trimmingCharacters(in: .whitespacesAndNewlines)
        return cleanedURL.isEmpty ? nil : (alt, cleanedURL)
    }

    private static func heading(in trimmedLine: String) -> (level: Int, text: String)? {
        let level = trimmedLine.prefix { $0 == "#" }.count
        guard (1...6).contains(level), trimmedLine.dropFirst(level).first == " " else { return nil }
        let text = String(trimmedLine.dropFirst(level + 1)).trimmingCharacters(in: .whitespaces)
        return text.isEmpty ? nil : (level, text)
    }

    private static func unorderedItem(in line: String) -> ChatMarkdownListItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.count >= 3, let marker = trimmed.first, marker == "-" || marker == "*" || marker == "+",
              trimmed.dropFirst().first == " " else { return nil }
        let text = String(trimmed.dropFirst(2)).trimmingCharacters(in: .whitespaces)
        guard !text.isEmpty else { return nil }
        for (prefix, state) in [("[x] ", ChatMarkdownListItem.TaskState.checked), ("[X] ", .checked), ("[ ] ", .unchecked)] where text.hasPrefix(prefix) {
            let taskText = String(text.dropFirst(prefix.count)).trimmingCharacters(in: .whitespaces)
            return taskText.isEmpty ? nil : ChatMarkdownListItem(text: taskText, taskState: state)
        }
        return ChatMarkdownListItem(text: text, taskState: nil)
    }

    private static func orderedItem(in line: String) -> OrderedItem? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard let dotIndex = trimmed.firstIndex(of: "."), let number = Int(trimmed[..<dotIndex]), number > 0 else { return nil }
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
        guard marker.count >= 3, !(first == "`" && trimmedLine.dropFirst(marker.count).contains("`")) else { return nil }
        return String(marker)
    }

    private static func fenceLanguage(in trimmedLine: String, marker: String) -> String? {
        let info = String(trimmedLine.dropFirst(marker.count)).trimmingCharacters(in: .whitespacesAndNewlines)
        guard !info.isEmpty else { return nil }
        let lang = info.split(whereSeparator: \.isWhitespace).first.map(String.init) ?? info
        return lang.isEmpty ? nil : lang
    }

    private static func openingMathMarker(in trimmedLine: String) -> String? {
        if trimmedLine.hasPrefix("$$") { return "$$" }
        return trimmedLine.hasPrefix("\\[") ? "\\[" : nil
    }

    private static func closedSingleLineMath(_ text: String, marker: String) -> String? {
        guard !text.isEmpty else { return nil }
        let closing = marker == "$$" ? "$$" : "\\]"
        return text.hasSuffix(closing) ? String(text.dropLast(2)).trimmingCharacters(in: .whitespacesAndNewlines) : nil
    }

    private static func isHorizontalRule(_ trimmedLine: String) -> Bool {
        let compact = trimmedLine.filter { !$0.isWhitespace }
        guard compact.count >= 3, let first = compact.first, first == "-" || first == "*" || first == "_" else { return false }
        return compact.allSatisfy { $0 == first }
    }

    private static func tableCells(in line: String) -> [String]? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.contains("|") else { return nil }
        let withoutLeadingPipe = trimmed.hasPrefix("|") ? String(trimmed.dropFirst()) : trimmed
        var cells = splitTableCells(withoutLeadingPipe)
        if withoutLeadingPipe.hasSuffix("|"), cells.last == "" { cells.removeLast() }
        return cells.count >= 2 ? cells : nil
    }

    private static func tableSeparatorAlignments(_ trimmedLine: String) -> [ChatMarkdownTableAlignment]? {
        guard let cells = tableCells(in: trimmedLine), cells.count >= 2 else { return nil }
        var alignments: [ChatMarkdownTableAlignment] = []
        for cell in cells {
            let token = cell.trimmingCharacters(in: .whitespaces)
            let dashes = token.dropFirst(token.hasPrefix(":") ? 1 : 0).dropLast(token.hasSuffix(":") ? 1 : 0)
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            alignments.append(token.hasPrefix(":") && token.hasSuffix(":") ? .center : (token.hasSuffix(":") ? .trailing : .leading))
        }
        return alignments
    }

    private static func splitTableCells(_ row: String) -> [String] {
        var cells: [String] = [], current = "", escaping = false
        for ch in row {
            if escaping { if ch != "|" { current.append("\\") }; current.append(ch); escaping = false }
            else if ch == "\\" { escaping = true }
            else if ch == "|" { cells.append(ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(current.trimmingCharacters(in: .whitespaces))); current = "" }
            else { current.append(ch) }
        }
        if escaping { current.append("\\") }
        cells.append(ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(current.trimmingCharacters(in: .whitespaces)))
        return cells
    }
}

private final class SelectableMessageTextCacheEntry: NSObject {
    let value: AttributedString; let attributed: NSAttributedString; let naturalWidth: CGFloat
    init(value: AttributedString, attributed: NSAttributedString, naturalWidth: CGFloat) {
        self.value = value; self.attributed = attributed; self.naturalWidth = naturalWidth
    }
}

private enum SelectableMessageTextCache {
    private static let attributedCache: NSCache<NSString, SelectableMessageTextCacheEntry> = {
        let c = NSCache<NSString, SelectableMessageTextCacheEntry>(); c.countLimit = 512; c.totalCostLimit = 4 * 1024 * 1024; return c
    }()
    private static let sizeCache: NSCache<NSString, NSValue> = {
        let c = NSCache<NSString, NSValue>(); c.countLimit = 1024; return c
    }()

    static func attributed(for key: String, matching value: AttributedString) -> SelectableMessageTextCacheEntry? {
        guard let hit = attributedCache.object(forKey: key as NSString), hit.value == value else { return nil }
        return hit
    }
    static func storeAttributed(_ attributed: NSAttributedString, value: AttributedString, naturalWidth: CGFloat, for key: String) {
        attributedCache.setObject(.init(value: value, attributed: attributed, naturalWidth: naturalWidth), forKey: key as NSString, cost: max(128, attributed.length * 4))
    }
    private static func sizeKey(_ key: String, _ proposedWidth: CGFloat?) -> NSString {
        let widthToken: String
        if let w = proposedWidth, w.isFinite {
            widthToken = String(Int(max(0, min(w, 1_000_000)).rounded()))
        } else {
            widthToken = "nil"
        }
        return "\(key)|w=\(widthToken)" as NSString
    }
    static func size(for key: String, proposedWidth: CGFloat?) -> CGSize? { sizeCache.object(forKey: sizeKey(key, proposedWidth))?.cgSizeValue }
    static func storeSize(_ size: CGSize, for key: String, proposedWidth: CGFloat?) { sizeCache.setObject(NSValue(cgSize: size), forKey: sizeKey(key, proposedWidth)) }
}

private struct ChatStreamingBlockEntranceModifier: ViewModifier {
    @Environment(\.appleStreamingRevealMode) private var revealMode
    @State private var appeared = false

    private var shouldAnimate: Bool {
        revealMode == .newBlock || revealMode == .appendOnly
    }

    func body(content: Content) -> some View {
        content
            .opacity(!shouldAnimate || appeared ? 1 : 0.55)
            .offset(y: !shouldAnimate || appeared ? 0 : 2.5)
            .onAppear {
                guard shouldAnimate, !appeared else {
                    appeared = true
                    return
                }
                withAnimation(.easeOut(duration: 0.22)) {
                    appeared = true
                }
            }
    }
}

private final class SelectableMessageTextDisplayLinkProxy: NSObject {
    weak var coordinator: SelectableMessageText.Coordinator?
    @objc func tick(_ link: CADisplayLink) {
        MainActor.assumeIsolated {
            coordinator?.handleDisplayLinkTick()
        }
    }
}

/// Native selection handles within the transcript, without a message preview.
struct SelectableMessageText: UIViewRepresentable {
    let value: AttributedString
    var userBubble = false
    @Environment(\.appleStreamingRevealMode) private var revealMode
    @Environment(\.font) private var font
    @Environment(\.lineSpacing) private var spacing
    @Environment(\.openURL) private var openURL

    final class Coordinator: NSObject, UITextViewDelegate {
        struct RenderSignature: Equatable {
            let value: AttributedString; let font: Font?; let spacing: CGFloat; let userBubble: Bool
            let readingFontRaw: String; let fontScaleRaw: String; let isDark: Bool; let dynamicTypeSize: DynamicTypeSize
        }

        private var reveal: AppleInlineAppendRevealState?
        private var displayLink: CADisplayLink?
        private weak var animatedView: UITextView?
        private var paintedRange: NSRange?
        var source: NSAttributedString?
        var currentCacheKey: String?
        var cachedNaturalWidth: CGFloat?
        var lastRenderSignature: RenderSignature?
        private var lastMeasuredKey: String?
        private var lastMeasuredProposedWidth: CGFloat?
        private var lastMeasuredSize: CGSize?
        var open: OpenURLAction?

        func cachedSize(for key: String, proposedWidth: CGFloat?) -> CGSize? {
            if lastMeasuredKey == key, lastMeasuredProposedWidth == proposedWidth, let lastMeasuredSize { return lastMeasuredSize }
            if let shared = SelectableMessageTextCache.size(for: key, proposedWidth: proposedWidth) {
                lastMeasuredKey = key; lastMeasuredProposedWidth = proposedWidth; lastMeasuredSize = shared; return shared
            }
            return nil
        }

        func storeCachedSize(_ size: CGSize, for key: String, proposedWidth: CGFloat?) {
            lastMeasuredKey = key; lastMeasuredProposedWidth = proposedWidth; lastMeasuredSize = size
            SelectableMessageTextCache.storeSize(size, for: key, proposedWidth: proposedWidth)
        }

        func updateInk(in view: UITextView, mode: AppleStreamingRevealMode, changed: Bool) {
            let now = Date()
            if mode == .inactive {
                guard let currentReveal = reveal, !currentReveal.segments.isEmpty else {
                    if reveal != nil { stop(in: view) }
                    return
                }
                if currentReveal.completedAt == nil {
                    reveal = currentReveal.updating(text: view.text ?? "", streaming: false, at: now)
                }
                paint(view, at: now)
                if reveal?.segments.isEmpty == false {
                    startDisplayLink(for: view)
                } else {
                    stopDisplayLink()
                }
                return
            }
            let streaming = mode != .settling
            guard changed || (reveal != nil && !streaming && reveal?.completedAt == nil) else { return }
            let text = view.text ?? ""
            reveal = reveal?.updating(text: text, streaming: streaming, at: now)
                ?? AppleInlineAppendRevealState(text: text, streaming: streaming, visiblePrefixCount: mode == .appendOnly ? Int.max : 0, at: now)
            paint(view, at: now)
            if reveal?.segments.isEmpty == false {
                startDisplayLink(for: view)
            } else {
                stopDisplayLink()
            }
        }

        private func startDisplayLink(for view: UITextView) {
            animatedView = view
            guard displayLink == nil else { return }
            let proxy = SelectableMessageTextDisplayLinkProxy()
            proxy.coordinator = self
            let link = CADisplayLink(target: proxy, selector: #selector(SelectableMessageTextDisplayLinkProxy.tick(_:)))
            link.add(to: .main, forMode: .common)
            displayLink = link
        }

        private func stopDisplayLink() {
            displayLink?.invalidate()
            displayLink = nil
            animatedView = nil
        }

        func handleDisplayLinkTick() {
            guard let view = animatedView else {
                stopDisplayLink()
                return
            }
            paint(view, at: Date())
            if reveal?.segments.isEmpty != false {
                stopDisplayLink()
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
            paintedRange = nil; source = output; cachedNaturalWidth = nil
            lastMeasuredKey = nil; lastMeasuredProposedWidth = nil; lastMeasuredSize = nil
            view.attributedText = output
        }

        func stop(in view: UITextView) { stopDisplayLink(); clearInk(view); reveal = nil }

        private func paint(_ view: UITextView, at now: Date) {
            guard let source, source.length == view.textStorage.length else { return }
            view.textStorage.beginEditing(); defer { view.textStorage.endEditing() }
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
            guard var cursor = text.index(text.endIndex, offsetBy: first.range.lowerBound - last.range.upperBound, limitedBy: text.startIndex) else { return }
            var previous: TimeInterval?
            for segment in state.segments {
                let elapsed = now.timeIntervalSince(segment.startedAt), step = 2
                for index in stride(from: 0, to: segment.range.count, by: step) {
                    let end = text.index(cursor, offsetBy: min(step, segment.range.count - index), limitedBy: text.endIndex) ?? text.endIndex
                    let range = NSRange(cursor..<end, in: text)
                    cursor = end
                    guard range.length > 0, NSMaxRange(range) <= view.textStorage.length, range.location < source.length else { continue }
                    let remaining = AppleStreamingRevealTiming.remaining(elapsed: elapsed,
                        position: Double(index) / Double(max(1, segment.range.count - 1)),
                        completionElapsed: completion, precedingElapsed: previous)
                    let color = source.attribute(.foregroundColor, at: range.location, effectiveRange: nil) as? UIColor ?? .label
                    view.textStorage.addAttribute(.foregroundColor, value: color.withAlphaComponent(1 - remaining * (1 - AppleStreamingRevealTiming.initialOpacity)), range: range)
                    paintedRange = paintedRange.map { NSUnionRange($0, range) } ?? range
                }
                previous = elapsed
            }
        }

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
            guard case .link(let url) = textItem.content else { return defaultAction }
            guard let destination = AppleInlineReferenceStyle.safeWebURL(url) else { return nil }
            return UIAction { [weak self] _ in self?.open?(destination) }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }
    static func dismantleUIView(_ view: UITextView, coordinator: Coordinator) { coordinator.stop(in: view) }

    func makeUIView(context: Context) -> UITextView {
        let view = UITextView(usingTextLayoutManager: true)
        view.delegate = context.coordinator; view.backgroundColor = .clear
        view.isEditable = false; view.isSelectable = true; view.isScrollEnabled = false
        view.textContainerInset = .zero; view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: UITextView, context: Context) {
        context.coordinator.open = openURL
        let readingFontPref = AppleReadingFontPreference.current, fontScalePref = AppleFontScalePreference.current
        let signature = Coordinator.RenderSignature(
            value: value, font: font, spacing: spacing, userBubble: userBubble,
            readingFontRaw: readingFontPref.rawValue, fontScaleRaw: fontScalePref.rawValue,
            isDark: context.environment.colorScheme == .dark, dynamicTypeSize: context.environment.dynamicTypeSize)
        if context.coordinator.lastRenderSignature == signature {
            context.coordinator.updateInk(in: view, mode: revealMode, changed: false)
            return
        }

        let cacheKey = "v2|\(value.characters.count):\(value.hashValue)|f=\(String(describing: font))|s=\(Int((spacing * 10).rounded()))|u=\(userBubble)|rf=\(signature.readingFontRaw)|fs=\(signature.fontScaleRaw)|d=\(signature.isDark)|dt=\(signature.dynamicTypeSize)"
        let color = userBubble ? UIColor(DesignTokens.userBubbleForegroundColor) : UIColor.label
        let output: NSAttributedString, naturalWidth: CGFloat

        if let cached = SelectableMessageTextCache.attributed(for: cacheKey, matching: value) {
            output = cached.attributed; naturalWidth = cached.naturalWidth
        } else {
            let mutable = NSMutableAttributedString(attributedString: NSAttributedString(value))
            let paragraph = NSMutableParagraphStyle(); paragraph.lineSpacing = spacing
            mutable.addAttribute(.paragraphStyle, value: paragraph, range: NSRange(location: 0, length: mutable.length))
            let baseBodyFont = UIFont.preferredFont(forTextStyle: .body), fontScaleMultiplier = fontScalePref.multiplier
            var offset = 0
            for run in value.runs {
                let length = String(value[run.range].characters).utf16.count
                guard offset < mutable.length else { break }
                let clampedLen = min(length, mutable.length - offset)
                let range = NSRange(location: offset, length: clampedLen); offset += length
                guard clampedLen > 0 else { continue }
                var face = run.swiftUI.font ?? font ?? .body
                let intent = run.inlinePresentationIntent ?? []
                if intent.contains(.code) { face = face.monospaced() }
                if intent.contains(.stronglyEmphasized) { face = face.bold() }
                if intent.contains(.emphasized) { face = face.italic() }
                if run.link != nil {
                    if AppleInlineReferenceStyle.safeWebURL(run.link) != nil {
                        mutable.addAttribute(.underlineStyle, value: NSUnderlineStyle.single.rawValue, range: range)
                        mutable.addAttribute(.underlineColor, value: AppleInlineReferenceStyle.uiLinkColor.withAlphaComponent(0.34), range: range)
                    } else { mutable.removeAttribute(.link, range: range) }
                }
                if intent.contains(.strikethrough) {
                    mutable.addAttribute(.strikethroughStyle, value: NSUnderlineStyle.single.rawValue, range: range)
                }
                var traits: UIFontDescriptor.SymbolicTraits = []
                if intent.contains(.stronglyEmphasized) { traits.insert(.traitBold) }
                if intent.contains(.emphasized) { traits.insert(.traitItalic) }
                let resolved: UIFont
                if #available(iOS 26, *) {
                    let baseResolved = face.resolve(in: context.environment.fontResolutionContext).ctFont as UIFont
                    if intent.contains(.code) {
                        let codeSize = max(11, (baseResolved.pointSize * 0.865 * 2).rounded() / 2)
                        resolved = UIFont.monospacedSystemFont(ofSize: codeSize, weight: traits.contains(.traitBold) ? .semibold : .regular)
                    } else if readingFontPref == .serif, !baseResolved.fontDescriptor.symbolicTraits.contains(.traitMonoSpace) {
                        let existingCascade = baseResolved.fontDescriptor.object(forKey: .cascadeList) as? [UIFontDescriptor]
                        if existingCascade != nil && traits.isEmpty { resolved = baseResolved }
                        else {
                            var combinedTraits = traits
                            if baseResolved.fontDescriptor.symbolicTraits.contains(.traitBold) { combinedTraits.insert(.traitBold) }
                            if baseResolved.fontDescriptor.symbolicTraits.contains(.traitItalic) { combinedTraits.insert(.traitItalic) }
                            let baseSize = existingCascade != nil ? max(1, baseResolved.pointSize - 0.5) : baseResolved.pointSize
                            resolved = readingFontPref.uiFont(size: baseSize, weight: combinedTraits.contains(.traitBold) ? .bold : .regular, traits: combinedTraits)
                        }
                    } else { resolved = baseResolved }
                } else {
                    let targetPref: AppleReadingFontPreference = intent.contains(.code) ? .mono : readingFontPref
                    let rawSize = baseBodyFont.pointSize * fontScaleMultiplier
                    let targetSize = intent.contains(.code) ? max(11, (rawSize * 0.865 * 2).rounded() / 2) : rawSize
                    resolved = targetPref.uiFont(size: targetSize, weight: traits.contains(.traitBold) ? .bold : .regular, traits: traits)
                }
                mutable.addAttribute(.font, value: resolved, range: range)
                mutable.addAttribute(.foregroundColor, value: run.swiftUI.foregroundColor.map { UIColor($0) } ?? color, range: range)
                if intent.contains(.code), !userBubble {
                    mutable.addAttribute(.backgroundColor, value: UIColor.label.withAlphaComponent(signature.isDark ? 0.11 : 0.06), range: range)
                }
            }
            output = mutable; naturalWidth = ceil(mutable.size().width)
            SelectableMessageTextCache.storeAttributed(output, value: value, naturalWidth: naturalWidth, for: cacheKey)
        }

        let changed = context.coordinator.source?.isEqual(to: output) != true
        if changed { context.coordinator.replace(output, in: view) }
        context.coordinator.currentCacheKey = cacheKey
        context.coordinator.cachedNaturalWidth = naturalWidth
        context.coordinator.lastRenderSignature = signature
        context.coordinator.updateInk(in: view, mode: revealMode, changed: changed)
        if userBubble { view.tintColor = color }
        view.linkTextAttributes = [
            .foregroundColor: AppleInlineReferenceStyle.uiLinkColor,
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .underlineColor: AppleInlineReferenceStyle.uiLinkColor.withAlphaComponent(0.34),
        ]
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: UITextView, context: Context) -> CGSize? {
        // When SwiftUI probes minimum width (proposal.width == 0 inside HStack/Grid),
        // report a small flexible minimum instead of naturalWidth so list markers never get crushed.
        if let rawWidth = proposal.width, rawWidth.isFinite, rawWidth <= 0 {
            let lineHeight = ceil(uiView.font?.lineHeight ?? UIFont.preferredFont(forTextStyle: .body).lineHeight)
            return CGSize(width: 1, height: max(1, lineHeight))
        }
        let key = context.coordinator.currentCacheKey
        let proposedWidth: CGFloat? = proposal.width.flatMap { $0.isFinite && $0 > 0 ? max(1, ceil($0)) : nil }
        if let key, let cached = context.coordinator.cachedSize(for: key, proposedWidth: proposedWidth) { return cached }
        let rawNatural = context.coordinator.cachedNaturalWidth ?? ceil(uiView.attributedText.size().width)
        let natural = rawNatural.isFinite && rawNatural > 0 ? rawNatural : 1
        context.coordinator.cachedNaturalWidth = natural
        let width = max(1, min(proposedWidth ?? natural, natural))
        let rawHeight = ceil(uiView.sizeThatFits(CGSize(width: width, height: .greatestFiniteMagnitude)).height)
        let height = rawHeight.isFinite && rawHeight >= 0 ? rawHeight : 0
        let result = CGSize(width: width, height: height)
        if let key { context.coordinator.storeCachedSize(result, for: key, proposedWidth: proposedWidth) }
        return result
    }
}

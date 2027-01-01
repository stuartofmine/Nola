// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Markdown parsing, caching, streaming, code, table, and Mermaid rendering for ChatBubble.
//
import Combine
import SwiftUI
import UIKit

typealias ChatMarkdownDisplayNormalizer = AppleMarkdownDisplayNormalizer

struct ChatSmoothStreamingMarkdownView: View {
    let content: String
    let isStreaming: Bool
    var showsActivity = true
    var conversationID: String? = nil
    @StateObject private var presentation = ChatMarkdownPresentation()

    var body: some View {
        let frame = presentation.frame
        let visibleText = frame?.snapshot.content ?? (isStreaming ? "" : content)
        VStack(alignment: .leading, spacing: 0) {
            ChatMarkdownView(content: visibleText, conversationID: conversationID,
                             prepared: frame?.blocks ?? (isStreaming ? [] : nil))
                .environment(\.appleStreamingRevealMode, frame == nil ? .inactive : .settling)
                .accessibilityIdentifier(isStreaming ? "chat.assistant.markdown.live" : "chat.assistant.markdown.committed.0")
            if showsActivity && ChatAssistantPresentation.waitingForFirstPart(
                live: isStreaming, input: false, answer: visibleText.contains { !$0.isWhitespace }
            ) {
                IOSReplyWaitingDot(label: Text("chat.streaming.active"))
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

private nonisolated struct ChatMarkdownFrame: Sendable {
    let snapshot: AppleMarkdownRenderSnapshot
    let blocks: [ChatMarkdownRenderedBlock]
    let needsTick: Bool
}

/// Keep Core pacing, Markdown partitioning and inline parsing on a serial
/// executor. The main actor only installs a completed frame in the live row.
private actor ChatMarkdownRenderer {
    private var stream = AppleMarkdownStream(.init(content: "", isStreaming: false))
    private var cache = ChatStreamingBlockCache()

    func render(_ input: AppleMarkdownRenderSnapshot?) -> ChatMarkdownFrame {
        let now = Date()
        if let input {
            if !stream.hasStreamed {
                stream = AppleMarkdownStream(.init(content: input.content, isStreaming: true))
                if !input.isStreaming { stream.submit(input, at: now) }
            } else {
                stream.submit(input, at: now)
            }
        }
        if stream.needsFrameTick { stream.tick(at: now) }
        let snapshot = stream.snapshot
        let blocks = cache.blocks(for: stream.buffer.renderBlocks(settleTail: !snapshot.isStreaming),
                                  initialBlockCount: stream.initialBlockCount)
        return ChatMarkdownFrame(snapshot: snapshot, blocks: blocks, needsTick: stream.needsFrameTick)
    }
}

/// One in-flight render and at most one newer *complete* input. A slow layout
/// never queues a backlog of token callbacks. Ink animates independently at
/// display refresh rate while the text itself is installed in small batches.
@MainActor private final class ChatMarkdownPresentation: ObservableObject {
    @Published private(set) var frame: ChatMarkdownFrame?
    private var renderer: ChatMarkdownRenderer?
    private var task: Task<Void, Never>?
    private var pending: AppleMarkdownRenderSnapshot?
    private var lastInput: AppleMarkdownRenderSnapshot?
    private var nextFrame: ContinuousClock.Instant?

    func submit(_ next: AppleMarkdownRenderSnapshot) {
        if let previous = lastInput,
           case .replace = AuthoritativeTextReconciliation.reconcile(authoritative: next.content, accepted: previous.content) {
            cancel()
            frame = nil
        }
        guard next.isStreaming || renderer != nil else {
            if let frame, frame.snapshot != next { self.frame = nil }
            return
        }
        lastInput = next
        pending = next
        guard task == nil else { return }
        let worker = renderer ?? ChatMarkdownRenderer()
        renderer = worker
        task = Task { [weak self] in
            while let self, !Task.isCancelled {
                if let deadline = self.nextFrame, self.pending?.isStreaming != false {
                    do { try await Task.sleep(until: deadline, clock: .continuous) } catch { return }
                }
                guard !Task.isCancelled else { return }
                let input = self.pending
                self.pending = nil
                self.nextFrame = .now.advanced(by: .milliseconds(33))
                let nextFrame = await worker.render(input)
                guard !Task.isCancelled else { return }
                if self.frame?.snapshot != nextFrame.snapshot { self.frame = nextFrame }
                if !nextFrame.needsTick && self.pending == nil {
                    self.task = nil
                    if !nextFrame.snapshot.isStreaming { self.renderer = nil }
                    return
                }
            }
        }
    }

    func cancel() {
        task?.cancel()
        task = nil
        pending = nil
        lastInput = nil
        renderer = nil
        nextFrame = nil
    }
}

/// Bounded NSCache for finalized parsed Markdown blocks keyed by `(hashValue, utf8.count)`
/// with source verification so scrolling long chats and streaming sibling turns never re-parse
/// or evict finalized Markdown.
nonisolated final class ChatMarkdownBlockCache: @unchecked Sendable {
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
        let key: NSString? = cacheable ? "\(content.hashValue):\(content.utf8.count)" as NSString : nil
        if let key, let hit = cache.object(forKey: key), hit.source == content {
            return hit.blocks
        }
        var occurrence: [String: Int] = [:]
        let parsed = ChatMarkdownBlockParser.parse(content).map {
            ChatMarkdownRenderedBlock($0, occurrence: &occurrence)
        }
        if let key {
            cache.setObject(Entry(source: content, blocks: parsed), forKey: key, cost: max(64, content.utf8.count))
        }
        return parsed
    }

    func cachedBlockIDs(for content: String) -> [String] { blocks(for: content, cacheable: true).map(\.id) }
    func removeAll() { cache.removeAllObjects() }
}

/// A render cache local to this bubble. Never assume that a retry or a
/// corrected snapshot still has the previous prefix, even at the same length.
private nonisolated struct ChatStreamingBlockCache {
    private var input: [AppleStreamingMarkdownRenderBlock] = []
    private var initialCount = 0
    private var rendered: [ChatMarkdownRenderedBlock] = []
    private var sealedCount = 0
    private var sealedOccurrences: [String: Int] = [:]

    mutating func blocks(for partitions: [AppleStreamingMarkdownRenderBlock], initialBlockCount: Int) -> [ChatMarkdownRenderedBlock] {
        if initialCount == initialBlockCount, input == partitions { return rendered }
        var prefix = input.count - (input.last?.isMutableTail == true ? 1 : 0)
        if initialCount != initialBlockCount || !partitions.starts(with: input.prefix(prefix)) {
            prefix = 0
            sealedCount = 0
            sealedOccurrences.removeAll(keepingCapacity: true)
        }
        let previousTail = rendered.count > sealedCount ? rendered.last?.block : nil
        rendered.removeLast(rendered.count - sealedCount)
        var occurrence = sealedOccurrences
        for partition in partitions.dropFirst(prefix) {
            let mutable = partition.isMutableTail
            let source = mutable ? AppleStreamingMarkdownTailNormalizer.stabilize(partition.markdown) : partition.markdown
            guard source.contains(where: { !$0.isWhitespace }) else { continue }
            let parsed = ChatMarkdownBlockCache.shared.blocks(for: source, cacheable: !mutable)
            let new = partition.ordinal >= initialBlockCount
            let mode: AppleStreamingRevealMode = mutable ? (new ? .newBlock : .appendOnly) : (new ? .settling : .inactive)
            for (index, item) in parsed.enumerated() {
                ChatMarkdownInlineCache.shared.prepare(item.block, previousTail: previousTail)
                rendered.append(ChatMarkdownRenderedBlock(item.block, occurrence: &occurrence,
                    isMutableTail: mutable && index == parsed.count - 1, reveal: mode))
            }
            if !mutable {
                sealedOccurrences = occurrence
                sealedCount = rendered.count
            }
        }
        input = partitions
        initialCount = initialBlockCount
        return rendered
    }
}

struct ChatMarkdownView: View {
    @ScaledMetric(relativeTo: .body) private var listIndent: CGFloat = 20
    let content: String
    @Environment(\.appleStreamingRevealMode) private var revealMode
    var conversationID: String? = nil

    var prepared: [ChatMarkdownRenderedBlock]? = nil
    var prose = IOSChatProseMetrics()

    var body: some View {
        let renderedBlocks = prepared ?? ChatMarkdownRenderedBlock.history(ChatMarkdownBlockCache.shared.blocks(for: content))
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(renderedBlocks.enumerated()), id: \.element.id) { index, rendered in
                let topSpacing = index == 0 ? 0 : blockTopSpacing(before: rendered.block, after: renderedBlocks[index - 1].block)
                ChatMarkdownBlockRow(
                    rendered: rendered,
                    conversationID: conversationID,
                    prose: prose,
                    listIndent: listIndent,
                    fallbackRevealMode: revealMode
                )
                .equatable()
                .padding(.top, topSpacing)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .fontDesign(nil)
    }

    static func blockTopSpacing(before block: ChatMarkdownBlock, after previous: ChatMarkdownBlock) -> CGFloat {
        if case .heading = previous { return 6 }
        if case .heading(let level, _) = block { return level <= 2 ? 22 : 18 }
        if case .unorderedList = block, case .unorderedList = previous { return 7 }
        if case .orderedList = block, case .orderedList = previous { return 5 }
        return 10
    }

    private func blockTopSpacing(before block: ChatMarkdownBlock, after previous: ChatMarkdownBlock) -> CGFloat {
        Self.blockTopSpacing(before: block, after: previous)
    }
}

private struct ChatMarkdownBlockRow: View, Equatable {
    @Environment(\.layoutDirection) private var direction
    let rendered: ChatMarkdownRenderedBlock
    let conversationID: String?
    let prose: IOSChatProseMetrics
    let listIndent: CGFloat
    let fallbackRevealMode: AppleStreamingRevealMode

    static func == (lhs: ChatMarkdownBlockRow, rhs: ChatMarkdownBlockRow) -> Bool {
        lhs.rendered == rhs.rendered
            && lhs.conversationID == rhs.conversationID
            && lhs.prose.face == rhs.prose.face
            && lhs.prose.scale == rhs.prose.scale
            && lhs.listIndent == rhs.listIndent
            && lhs.fallbackRevealMode == rhs.fallbackRevealMode
    }

    private func inset(for depth: Int) -> CGFloat { min(88, CGFloat(depth) * listIndent) }

    private func headingTracking(_ level: Int) -> CGFloat {
        switch level { case 1: -0.4; case 2: -0.3; case 3: -0.18; default: -0.08 }
    }

    private func headingFont(_ level: Int) -> Font {
        switch level {
        case 1: prose.face.swiftUIFont(size: UIFontMetrics(forTextStyle: .title2).scaledValue(for: 22) * prose.scale, weight: .bold)
        case 2: prose.face.swiftUIFont(size: UIFontMetrics(forTextStyle: .title3).scaledValue(for: 19.5) * prose.scale, weight: .semibold)
        case 3: prose.face.swiftUIFont(size: UIFontMetrics(forTextStyle: .headline).scaledValue(for: 18) * prose.scale, weight: .semibold)
        default: prose.face.swiftUIFont(size: UIFontMetrics(forTextStyle: .callout).scaledValue(for: 16.5) * prose.scale, weight: .semibold)
        }
    }

    var body: some View {
        blockView(rendered.block, isMutableTail: rendered.isMutableTail)
            .environment(\.appleStreamingRevealMode, rendered.reveal ?? fallbackRevealMode)
    }

    @ViewBuilder
    private func blockView(_ block: ChatMarkdownBlock, isMutableTail: Bool) -> some View {
        let bodyLineSpacing = prose.lineSpacing
        switch block {
        case .heading(let level, let text):
            ChatMarkdownInlineText(text)
                .font(headingFont(level)).tracking(headingTracking(level)).foregroundColor(.primary)
                .accessibilityElement(children: .combine).accessibilityLabel(Text(text)).accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("chat.assistant.markdown.heading.\(level)")
        case .paragraph(let text):
            ChatMarkdownInlineText(text).font(prose.bodyFont).foregroundColor(.primary).lineSpacing(bodyLineSpacing)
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
            if rendered.reveal == nil, direction == .leftToRight, (4...24).contains(items.count),
               items.allSatisfy({ $0.depth == 0 && !$0.text.contains("\n") && !$0.text.contains("<") }) {
                ChatNumberedText(items: items, prose: prose)
                    .font(prose.bodyFont)
                    .lineSpacing(bodyLineSpacing)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .accessibilityIdentifier("chat.assistant.markdown.ordered-list")
            } else {
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(items.indices, id: \.self) { index in
                        HStack(alignment: .firstTextBaseline, spacing: 8) {
                            Text("\(items[index].number).")
                                .font(prose.font(for: .body, weight: .semibold))
                                .foregroundColor(.secondary)
                                .monospacedDigit()
                                .fixedSize(horizontal: true, vertical: false)
                            ChatMarkdownInlineText(items[index].text)
                                .font(prose.font(for: .body))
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
            }
        case .quote(let text):
            HStack(alignment: .top, spacing: 10) {
                RoundedRectangle(cornerRadius: 1.5).fill(DesignTokens.primaryColor.opacity(0.55)).frame(width: 3)
                ChatMarkdownInlineText(text)
                    .font(prose.font(for: .callout))
                    .foregroundColor(.secondary)
                    .lineSpacing(4.5)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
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
}

nonisolated struct ChatMarkdownRenderedBlock: Identifiable, Equatable, Sendable {
    let id: String
    private(set) var block: ChatMarkdownBlock
    let isMutableTail: Bool
    let reveal: AppleStreamingRevealMode?

    // A blank line ends a Markdown list block. Group adjacent, flat items
    // only in a static transcript, so opening history need not create a
    // separate TextKit stack for every item. Keep live partitions untouched.
    static func history(_ blocks: [Self]) -> [Self] {
        guard blocks.count >= 4 else { return blocks }
        var rows: [Self] = []
        rows.reserveCapacity(blocks.count)
        for row in blocks {
            if case .orderedList(let next) = row.block, next.count == 1, next[0].depth == 0,
               case .orderedList(let prior) = rows.last?.block, prior.count < 24, prior.last?.depth == 0 {
                rows[rows.count - 1].block = .orderedList(prior + next)
            } else {
                rows.append(row)
            }
        }
        return rows
    }

    init(_ block: ChatMarkdownBlock, occurrence: inout [String: Int],
         isMutableTail: Bool = false, reveal: AppleStreamingRevealMode? = nil) {
        let kind = block.runtimeKind
        let index = occurrence[kind, default: 0]
        occurrence[kind] = index + 1
        self.id = "\(kind)-\(index)"
        self.block = block
        self.isMutableTail = isMutableTail
        self.reveal = reveal
    }
}

private nonisolated final class ChatMarkdownInlineCacheEntry: NSObject {
    let text: AttributedString
    let equations: [AppleMarkdownMath.Equation]

    init(text: AttributedString, equations: [AppleMarkdownMath.Equation]) {
        self.text = text
        self.equations = equations
    }
}

/// UIKit attachments are added only when presenting. The worker prepares
/// immutable Foundation data for an entire paragraph, including inline math.
private nonisolated final class ChatMarkdownInlineCache: @unchecked Sendable {
    static let shared = ChatMarkdownInlineCache()
    private let storage: NSCache<NSString, ChatMarkdownInlineCacheEntry> = {
        let storage = NSCache<NSString, ChatMarkdownInlineCacheEntry>()
        storage.countLimit = 1024
        storage.totalCostLimit = 2 * 1024 * 1024
        return storage
    }()

    func prepare(_ block: ChatMarkdownBlock, previousTail: ChatMarkdownBlock?) {
        switch block {
        case .math: _ = ChatInlineFormula.preparedFont
        case .paragraph(let text), .heading(_, let text), .quote(let text): _ = parsedText(text)
        case .orderedList(let items): for item in items { _ = parsedText(item.text) }
        case .unorderedList(let items): for item in items { _ = parsedText(item.text) }
        case .table(let table):
            // Preparse changed cells here, before UIKit installs the next row.
            var start = 0
            if case .table(let old) = previousTail, old.headers == table.headers,
               table.rows.starts(with: old.rows.dropLast()) {
                start = max(0, old.rows.count - 1)
            } else {
                for header in table.headers { _ = parsedText(header) }
            }
            for row in table.rows.dropFirst(start) {
                for cell in row { _ = parsedText(cell) }
            }
        default: break
        }
    }

    private func parsedText(_ value: String) -> ChatMarkdownInlineCacheEntry {
        let key = value as NSString
        if let hit = storage.object(forKey: key) { return hit }
        let (template, equations) = AppleMarkdownMath.template(value)
        if !equations.isEmpty { _ = ChatInlineFormula.preparedFont }
        let breakNormalized = ChatMarkdownDisplayNormalizer.replaceHTMLBreaks(template)
        let normalized = AppleInlineReferenceStyle.delimitBareWebURLs(
            ChatMarkdownDisplayNormalizer.preservingSoftLineBreaks(in: breakNormalized))
        let parsed = AttributedString(inlineMarkdown: normalized) ?? AttributedString(breakNormalized)
        let entry = ChatMarkdownInlineCacheEntry(text: parsed, equations: equations)
        storage.setObject(entry, forKey: key, cost: max(1, value.utf8.count * 4))
        return entry
    }

    @MainActor func attributed(for value: String, dark: Bool) -> AttributedString {
        let parsed = parsedText(value)
        var styled = AppleInlineReferenceStyle.applying(to: parsed.text, color: AppleInlineReferenceStyle.linkColor)
        for equation in parsed.equations.reversed() {
            guard let range = styled.range(of: equation.placeholder) else { continue }
            styled.replaceSubrange(range, with: ChatInlineFormula.render(equation, dark: dark))
        }
        if value.contains("\n\n") || value.contains("<") {
            let characters = styled.characters
            var previousWasBreak = false
            for index in characters.indices {
                let isBreak = characters[index] == "\n"
                if previousWasBreak && isBreak { styled[index..<characters.index(after: index)].font = .system(size: 6) }
                previousWasBreak = isBreak
            }
        }
        return styled
    }
}

private struct ChatNumberedText: View {
    let items: [OrderedItem]
    let prose: IOSChatProseMetrics
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        var value = AttributedString()
        var markers: [NSRange] = []
        var offset = 0
        for item in items {
            if offset > 0 {
                value.append(AttributedString("\n"))
                offset += 1
            }
            let label = "\(item.number)."
            var prefix = AttributedString(label + "\t")
            prefix.swiftUI.font = prose.font(for: .body, weight: .semibold).monospacedDigit()
            prefix.swiftUI.foregroundColor = Color.secondary
            let text = ChatMarkdownInlineCache.shared.attributed(for: item.text, dark: scheme == .dark)
            markers.append(NSRange(location: offset, length: label.utf16.count))
            value.append(prefix)
            value.append(text)
            offset += label.utf16.count + 1 + String(text.characters).utf16.count
        }
        return SelectableMessageText(value: value, markers: markers)
    }
}

private struct ChatMarkdownInlineText: View {
    @Environment(\.colorScheme) private var colorScheme
    let text: String
    init(_ text: String) { self.text = text }

    var body: some View {
        SelectableMessageText(value: ChatMarkdownInlineCache.shared.attributed(for: text, dark: colorScheme == .dark))
    }
}

nonisolated struct ChatMarkdownListItem: Equatable, Sendable {
    var depth = 0
    let text: String
    let taskState: TaskState?
    enum TaskState: Equatable, Sendable { case checked, unchecked }
}

private struct ChatMarkdownListItemView: View {
    let item: ChatMarkdownListItem
    var prose = IOSChatProseMetrics()

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            if let taskState = item.taskState {
                Image(systemName: taskState == .checked ? "checkmark.square.fill" : "square")
                    .font(prose.font(for: .body, weight: .semibold))
                    .foregroundColor(taskState == .checked ? DesignTokens.primaryColor : .secondary)
                    .fixedSize(horizontal: true, vertical: false)
                    .accessibilityHidden(true)
            } else {
                Text("•")
                    .font(prose.font(for: .body, weight: .semibold))
                    .foregroundColor(.secondary)
                    .fixedSize(horizontal: true, vertical: false)
            }
            ChatMarkdownInlineText(item.text)
                .font(prose.bodyFont)
                .foregroundColor(.primary)
                .lineSpacing(prose.lineSpacing)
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

/// A growing table changes only its last row. Keep earlier cells out of the
/// update, including their selection state and TextKit measurements.
private struct ChatMarkdownTableRow: View, Equatable {
    let cells: [String]
    let header: Bool
    let columns: AppleMarkdownTable
    let widths: [CGFloat]
    let font: Font
    let inset: CGFloat

    var body: some View {
        let total = widths.reduce(0, +)
        HStack(alignment: .top, spacing: 0) {
            ForEach(widths.indices, id: \.self) { index in
                let alignment = columns.alignment(at: index)
                ChatMarkdownInlineText(index < cells.count ? cells[index] : "")
                    .font(font).foregroundColor(.primary).lineSpacing(3.5)
                    .multilineTextAlignment(alignment.textAlignment)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, ChatMarkdownTableBlock.cellPadding)
                    .containerRelativeFrame(.horizontal, alignment: alignment.frameAlignment) { width, _ in
                        let extra = max(0, width - inset * 2 - total)
                        return widths[index] + extra / CGFloat(widths.count)
                    }
                    .padding(.vertical, 8).frame(maxHeight: .infinity, alignment: .top)
                    .background(header ? Color.primary.opacity(0.07) : Color.clear)
                    .overlay(alignment: .topLeading) {
                        Rectangle().fill(DesignTokens.borderColor).frame(width: 1).opacity(index == 0 ? 0 : 1)
                    }
            }
        }
        .fixedSize(horizontal: false, vertical: true)
        .overlay(alignment: .top) { Rectangle().fill(DesignTokens.borderColor).frame(height: 1).opacity(header ? 0 : 1) }
    }
}

private struct ChatMarkdownTableBlock: View {
    @Environment(\.appleStreamingRevealMode) private var revealMode
    let table: AppleMarkdownTable
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage(AppleReadingFontPreference.storageKey) private var readingFontRaw = AppleReadingFontPreference.system.rawValue
    @AppStorage(AppleFontScalePreference.storageKey) private var fontScaleRaw = AppleFontScalePreference.standard.rawValue
    @State private var copied = false
    @State private var isExpanded = false
    @State private var copyResetTask: Task<Void, Never>?

    private var readingFont: AppleReadingFontPreference { AppleReadingFontPreference(rawValue: readingFontRaw) ?? .system }
    private var scaledSubheadlineSize: CGFloat {
        UIFont.preferredFont(forTextStyle: .callout).pointSize * (AppleFontScalePreference(rawValue: fontScaleRaw) ?? .standard).multiplier
    }
    static let cellPadding: CGFloat = 10

    private static let columnWidthCache: NSCache<NSString, NSArray> = {
        let cache = NSCache<NSString, NSArray>()
        cache.countLimit = 128
        return cache
    }()

    private func columnWidths(for columns: AppleMarkdownTable, fontSize: CGFloat, expanded: Bool) -> [CGFloat] {
        // Column widths depend on the header and style only. Serializing
        // the body here used to rebuild the full Markdown twice per update.
        let cacheKey = "\(fontSize):\(readingFontRaw):\(expanded):\(columns.markdownSource)" as NSString
        if let cached = Self.columnWidthCache.object(forKey: cacheKey) as? [CGFloat] {
            return cached
        }
        let font = readingFont.uiFont(size: fontSize, weight: .semibold)
        let widths = columns.columnWidths(em: fontSize, padding: Self.cellPadding, limit: fontSize * (expanded ? 22 : 13)) {
            ($0 as NSString).size(withAttributes: [.font: font]).width
        }
        Self.columnWidthCache.setObject(widths as NSArray, forKey: cacheKey)
        return widths
    }
    private var copyLabel: String { NSLocalizedString("chat.markdown.code.copy", value: "Copy", comment: "Copy table") }
    private var title: some View {
        Text(NSLocalizedString("chat.markdown.table.title", value: "Table", comment: "Table toolbar"))
            .font(.subheadline.weight(.medium))
            .foregroundStyle(.primary)
            .accessibilityAddTraits(.isHeader)
    }
    private var copiedLabel: String { NSLocalizedString("chat.markdown.code.copied", value: "Copied", comment: "Table copied") }
    private var expandLabel: String { NSLocalizedString("chat.markdown.expand", value: "Expand", comment: "Expand table") }
    private var iconForeground: Color { colorScheme == .dark ? Color.white.opacity(0.82) : Color.black.opacity(0.70) }

    private func copyMarkdown() {
        guard AppleMarkdownClipboard.copy(table.markdownSource) else { return }
        NolaHaptics.success()
        copyResetTask?.cancel()
        withAnimation(.easeOut(duration: 0.12)) { copied = true }
        copyResetTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.2)) } catch { return }
            guard !Task.isCancelled else { return }
            withAnimation(.easeIn(duration: 0.16)) { copied = false }
        }
    }

    private func tableGrid(inset: CGFloat = 0) -> some View {
        let columns = AppleMarkdownTable(headers: table.headers, alignments: table.alignments, rows: [])
        let cellSize = scaledSubheadlineSize
        let widths = columnWidths(for: columns, fontSize: cellSize, expanded: inset > 0)
        let font = readingFont.swiftUIFont(size: cellSize, weight: .regular).monospacedDigit()
        return VStack(alignment: .leading, spacing: 0) {
            ChatMarkdownTableRow(cells: table.headers, header: true, columns: columns, widths: widths,
                                 font: readingFont.swiftUIFont(size: cellSize, weight: .semibold).monospacedDigit(), inset: inset)
                .equatable()
                .environment(\.appleStreamingRevealMode, .inactive)
            ForEach(table.rows.indices, id: \.self) { index in
                ChatMarkdownTableRow(cells: table.rows[index], header: false, columns: columns, widths: widths,
                                     font: font, inset: inset)
                    .equatable()
                    .environment(\.appleStreamingRevealMode, index == table.rows.count - 1 ? revealMode : .inactive)
            }
        }
    }

    private var copyIconButton: some View {
        Button { copyMarkdown() } label: {
            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(copied ? DesignTokens.successColor : iconForeground)
                .contentTransition(.symbolEffect(.replace))
                .nolaTouchTarget()
        }
        .buttonStyle(.plain)
        .accessibilityLabel(copied ? copiedLabel : copyLabel)
        .accessibilityIdentifier("chat.markdown.table.copy")
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                title.padding(.leading, Self.cellPadding)
                Spacer(minLength: 0)
                copyIconButton
                Button { isExpanded = true } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(iconForeground)
                        .nolaTouchTarget()
                }
                .buttonStyle(.plain)
                .accessibilityLabel(expandLabel)
                .accessibilityIdentifier("chat.markdown.table.expand")
            }
            .padding(.horizontal, 4)
            .background(Color.primary.opacity(0.035))
            Rectangle().fill(DesignTokens.borderColor).frame(height: 0.75)
            ScrollView(.horizontal, showsIndicators: true) {
                tableGrid()
            }
        }
        .overlay(shape.stroke(DesignTokens.borderColor, lineWidth: 1))
        .clipShape(shape)
        .fontDesign(nil)
        .accessibilityElement(children: .contain)
        .onDisappear { copyResetTask?.cancel(); copied = false }
        .sheet(isPresented: $isExpanded) {
            VStack(spacing: 0) {
                HStack(spacing: 4) {
                    title
                    Spacer(minLength: 0)
                    copyIconButton
                    Button { isExpanded = false } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(iconForeground)
                            .nolaTouchTarget()
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(NSLocalizedString("common.close", comment: "Close"))
                    .accessibilityIdentifier("chat.markdown.table.close")
                }
                .padding(.horizontal, 12)
                .background(Color.primary.opacity(0.035))
                Divider()
                ScrollView([.horizontal, .vertical], showsIndicators: true) {
                    let inset: CGFloat = 16
                    tableGrid(inset: inset)
                        .padding(inset)
                }
                .defaultScrollAnchor(.topLeading)
            }
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
    }
}

nonisolated enum ChatMarkdownBlock: Equatable, Sendable {
    case heading(level: Int, text: String)
    case paragraph(String)
    case unorderedList([ChatMarkdownListItem])
    case orderedList([OrderedItem])
    case quote(String)
    case code(language: String?, text: String)
    case math(String)
    case mermaid(String)
    case table(AppleMarkdownTable)
    case image(alt: String, url: String)
    case rule
}

private extension ChatMarkdownBlock {
    nonisolated var runtimeKind: String {
        switch self {
        case .heading: "heading"; case .paragraph: "paragraph"; case .unorderedList: "unordered-list"
        case .orderedList: "ordered-list"; case .quote: "quote"; case .code: "code"
        case .math: "math"; case .mermaid: "mermaid"; case .table: "table"; case .image: "image"; case .rule: "rule"
        }
    }
}

nonisolated struct OrderedItem: Equatable, Sendable { var depth = 0; let number: Int; let text: String }

nonisolated enum ChatMarkdownBlockParser {
    static func parse(_ markdown: String) -> [ChatMarkdownBlock] {
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard !lines.isEmpty else { return [] }

        var blocks: [ChatMarkdownBlock] = []
        var paragraphLines: [String] = [], unorderedItems: [ChatMarkdownListItem] = [], orderedItems: [OrderedItem] = []
        var listColumns: [Int] = [], quoteLines: [String] = [], codeLines: [String] = [], mathLines: [String] = []
        var tableHeader: [String]?, tableAlignments: [AppleMarkdownColumnAlignment] = [], tableRows: [[String]] = []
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
            let normalizedRows = tableRows.map { AppleMarkdownTable.normalizedRow($0, columnCount: header.count) }
            blocks.append(.table(AppleMarkdownTable(headers: header, alignments: tableAlignments, rows: normalizedRows)))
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

    private static func tableSeparatorAlignments(_ trimmedLine: String) -> [AppleMarkdownColumnAlignment]? {
        guard let cells = tableCells(in: trimmedLine), cells.count >= 2 else { return nil }
        var alignments: [AppleMarkdownColumnAlignment] = []
        for cell in cells {
            let token = cell.trimmingCharacters(in: .whitespaces)
            let dashes = token.dropFirst(token.hasPrefix(":") ? 1 : 0).dropLast(token.hasSuffix(":") ? 1 : 0)
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            switch (token.hasPrefix(":"), token.hasSuffix(":")) {
            case (true, true): alignments.append(.center)
            case (true, false): alignments.append(.leading)
            case (false, true): alignments.append(.trailing)
            case (false, false): alignments.append(.unspecified)
            }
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

/// TextKit always draws the final foreground color. A short-lived alpha mask
/// fades in only the new glyphs, without reshaping text or driving SwiftUI on
/// each display tick. The model layers are opaque even if animation is stopped.
final class ChatInkTextView: UITextView {
    private var reveal: AppleInlineAppendRevealState?
    private var paintedBounds: CGRect?
    private weak var inkMask: CALayer?

    func updateInk(text: String, mode: AppleStreamingRevealMode, changed: Bool) {
        guard !UIAccessibility.isReduceMotionEnabled,
              mode != .inactive || reveal?.segments.isEmpty == false else {
            if reveal != nil { stopInk() }
            return
        }
        let streaming = mode == .newBlock || mode == .appendOnly
        guard changed || (reveal != nil && !streaming && reveal?.completedAt == nil) else { return }
        let now = Date()
        reveal = reveal?.updating(text: text, streaming: streaming, at: now)
            ?? AppleInlineAppendRevealState(text: text, streaming: streaming,
                                           visiblePrefixCount: mode == .appendOnly ? Int.max : 0, at: now)
        paintedBounds = nil
        if reveal?.segments.isEmpty == false { setNeedsLayout() }
        else { clearMask() }
    }

    /// A text selection that crosses a formula copies its original Markdown,
    /// so other apps receive usable text instead of an object placeholder.
    override func copy(_ sender: Any?) {
        let selection = selectedRange
        guard selection.location != NSNotFound, selection.length > 0,
              NSMaxRange(selection) <= textStorage.length else { super.copy(sender); return }
        let text = textStorage.attributedSubstring(from: selection)
        var plain: NSMutableString?
        text.enumerateAttribute(.attachment, in: NSRange(location: 0, length: text.length), options: .reverse) { value, range, _ in
            guard let formula = value as? NSTextAttachment, let original = formula.accessibilityLabel else { return }
            if plain == nil { plain = NSMutableString(string: text.string) }
            plain?.replaceCharacters(in: range, with: original)
        }
        if let plain { UIPasteboard.general.string = plain as String }
        else { super.copy(sender) }
    }

    func stopInk() {
        clearMask()
        reveal = nil
        paintedBounds = nil
    }

    private func clearMask() {
        if let inkMask, layer.mask === inkMask { layer.mask = nil }
        inkMask = nil
    }

    override func didMoveToWindow() {
        super.didMoveToWindow()
        if window == nil { stopInk() }
    }

    override func layoutSubviews() {
        super.layoutSubviews()
        guard paintedBounds != bounds, let state = reveal, !state.segments.isEmpty,
              !bounds.isEmpty, window != nil, let layout = textLayoutManager,
              let document = layout.textContentManager else { return }
        paintedBounds = bounds
        let now = Date()
        let completion = state.completedAt.map { now.timeIntervalSince($0) }
        let mask = CAShapeLayer()
        mask.frame = bounds
        mask.fillRule = .evenOdd
        let path = CGMutablePath()
        path.addRect(mask.bounds)
        // Segments are a bounded suffix measured in Characters. TextKit takes
        // UTF-16 offsets, and supplies the actual visual runs for wraps and RTL.
        let text = state.text
        guard let first = state.segments.first, let last = state.segments.last,
              var cursor = text.index(text.endIndex, offsetBy: first.range.lowerBound - last.range.upperBound,
                                      limitedBy: text.startIndex) else { clearMask(); return }
        var location = textStorage.length - text[cursor...].utf16.count
        let step = AppleStreamingRevealTiming.glyphsPerDraw
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        CATransaction.setCompletionBlock { [weak self, weak mask] in
            Task { @MainActor in
                guard let self, let mask, self.inkMask === mask else { return }
                self.clearMask()
                self.reveal?.segments = []
            }
        }
        for segment in state.segments {
            let elapsed = now.timeIntervalSince(segment.startedAt)
            for index in stride(from: 0, to: segment.range.count, by: step) {
                let end = text.index(cursor, offsetBy: min(step, segment.range.count - index), limitedBy: text.endIndex) ?? text.endIndex
                let length = text[cursor..<end].utf16.count
                let offset = location
                cursor = end
                location += length
                let position = Double(index) / Double(max(1, segment.range.count - 1))
                guard length > 0, offset >= 0, location <= textStorage.length,
                      let fade = Self.fade(elapsed: elapsed, position: position, completion: completion),
                      let start = document.location(document.documentRange.location, offsetBy: offset),
                      let finish = document.location(start, offsetBy: length),
                      let range = NSTextRange(location: start, end: finish) else { continue }
                layout.enumerateTextSegments(in: range, type: .standard, options: .rangeNotRequired) { _, rect, _, _ in
                    let box = rect.offsetBy(dx: self.textContainerInset.left - self.bounds.minX,
                                            dy: self.textContainerInset.top - self.bounds.minY).intersection(mask.bounds)
                    guard !box.isEmpty else { return true }
                    path.addRect(box)
                    let band = CALayer()
                    band.frame = box
                    band.backgroundColor = UIColor.black.cgColor
                    mask.addSublayer(band)
                    band.add(fade, forKey: "reveal")
                    return true
                }
            }
        }
        guard mask.sublayers != nil else {
            clearMask()
            reveal?.segments = []
            return
        }
        mask.path = path
        inkMask = mask
        layer.mask = mask
    }

    private static func fade(elapsed: TimeInterval, position: Double, completion: TimeInterval?) -> CAKeyframeAnimation? {
        let duration = min(AppleStreamingRevealTiming.duration - elapsed,
                           completion.map { AppleStreamingRevealTiming.completionDuration - $0 } ?? .infinity)
        guard duration > 0 else { return nil }
        func opacity(_ time: TimeInterval) -> Double {
            let remaining = AppleStreamingRevealTiming.remaining(elapsed: elapsed + time, position: position,
                                                                 completionElapsed: completion.map { $0 + time })
            return 1 - remaining * (1 - AppleStreamingRevealTiming.initialOpacity)
        }
        guard opacity(0) < 1 else { return nil }
        let fade = CAKeyframeAnimation(keyPath: "opacity")
        fade.values = (0...8).map { opacity(Double($0) * duration / 8) }
        fade.duration = duration
        return fade
    }
}

/// Native selection handles within the transcript, without a message preview.
struct SelectableMessageText: UIViewRepresentable {
    let value: AttributedString
    var userBubble = false
    var markers: [NSRange] = []
    @Environment(\.appleStreamingRevealMode) private var revealMode
    @Environment(\.font) private var font
    @Environment(\.lineSpacing) private var spacing
    @Environment(\.openURL) private var openURL

    final class Coordinator: NSObject, UITextViewDelegate {
        struct RenderSignature: Equatable {
            let value: AttributedString; let font: Font?; let spacing: CGFloat; let userBubble: Bool
            let markers: [NSRange]
            let readingFontRaw: String; let fontScaleRaw: String; let isDark: Bool; let dynamicTypeSize: DynamicTypeSize
        }

        // Keep metrics with the exact attributed revision. SwiftUI probes
        // several widths (including an unconstrained size) in a single pass.
        // Only finished revisions are shared between rows.
        final class Revision: NSObject {
            private static let cache: NSCache<NSNumber, Revision> = {
                let cache = NSCache<NSNumber, Revision>()
                cache.countLimit = 512
                cache.totalCostLimit = 4 * 1024 * 1024
                return cache
            }()
            let signature: RenderSignature
            let output: NSAttributedString
            var sizes: [CGFloat?: CGSize] = [:]
            private var shared = false

            init(_ signature: RenderSignature, _ output: NSAttributedString) {
                self.signature = signature
                self.output = output
            }

            static func lookup(_ signature: RenderSignature) -> Revision? {
                let key = NSNumber(value: signature.value.hashValue)
                guard let hit = cache.object(forKey: key), hit.signature == signature else { return nil }
                return hit
            }

            func share() {
                guard !shared else { return }
                shared = true
                Self.cache.setObject(self, forKey: NSNumber(value: signature.value.hashValue), cost: max(128, output.length * 4))
            }
        }

        var revision: Revision?
        var open: OpenURLAction?

        func replace(_ output: NSAttributedString, in view: UITextView) {
            let old = revision?.output
            // A closing Markdown delimiter can restyle earlier text. Append only
            // when both characters and attributes of the prefix are unchanged.
            if let old, old.length > 0, old.length < output.length, old.length == view.textStorage.length,
               old.isEqual(to: output.attributedSubstring(from: NSRange(location: 0, length: old.length))) {
                view.textStorage.append(output.attributedSubstring(from: NSRange(location: old.length, length: output.length - old.length)))
            } else {
                view.attributedText = output
            }
        }

        func textView(_ textView: UITextView, primaryActionFor textItem: UITextItem, defaultAction: UIAction) -> UIAction? {
            guard case .link(let url) = textItem.content else { return defaultAction }
            guard let destination = AppleInlineReferenceStyle.safeWebURL(url) else { return nil }
            return UIAction { [weak self] _ in self?.open?(destination) }
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator() }
    static func dismantleUIView(_ view: ChatInkTextView, coordinator: Coordinator) { view.stopInk() }

    func makeUIView(context: Context) -> ChatInkTextView {
        let view = ChatInkTextView(usingTextLayoutManager: true)
        view.delegate = context.coordinator; view.backgroundColor = .clear
        view.isEditable = false; view.isSelectable = true; view.isScrollEnabled = false
        view.linkTextAttributes = [
            .foregroundColor: AppleInlineReferenceStyle.uiLinkColor,
            .underlineStyle: NSUnderlineStyle.single.rawValue,
            .underlineColor: AppleInlineReferenceStyle.uiLinkColor.withAlphaComponent(0.34),
        ]
        view.textContainerInset = .zero; view.textContainer.lineFragmentPadding = 0
        view.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return view
    }

    func updateUIView(_ view: ChatInkTextView, context: Context) {
        context.coordinator.open = openURL
        let readingFontPref = AppleReadingFontPreference.current, fontScalePref = AppleFontScalePreference.current
        let signature = Coordinator.RenderSignature(
            value: value, font: font, spacing: spacing, userBubble: userBubble, markers: markers,
            readingFontRaw: readingFontPref.rawValue, fontScaleRaw: fontScalePref.rawValue,
            isDark: context.environment.colorScheme == .dark, dynamicTypeSize: context.environment.dynamicTypeSize)
        let isActivelyStreaming = revealMode == .newBlock || revealMode == .appendOnly
        if view.isSelectable != !isActivelyStreaming {
            view.isSelectable = !isActivelyStreaming
        }
        if let current = context.coordinator.revision, current.signature == signature {
            if !isActivelyStreaming { current.share() }
            view.updateInk(text: current.output.string, mode: revealMode, changed: false)
            return
        }

        let color = userBubble ? UIColor(DesignTokens.userBubbleForegroundColor) : UIColor.label
        let revision: Coordinator.Revision
        if !isActivelyStreaming, let cached = Coordinator.Revision.lookup(signature) {
            revision = cached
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
            for (index, marker) in markers.enumerated() {
                let end = index + 1 < markers.count ? markers[index + 1].location : mutable.length
                let column = ceil(mutable.attributedSubstring(from: marker).size().width) + 8
                let style = NSMutableParagraphStyle()
                style.lineSpacing = spacing
                style.headIndent = column
                style.tabStops = [NSTextTab(textAlignment: .left, location: column)]
                style.paragraphSpacing = 5
                mutable.addAttribute(.paragraphStyle, value: style,
                    range: NSRange(location: marker.location, length: end - marker.location))
            }
            revision = Coordinator.Revision(signature, mutable)
            if !isActivelyStreaming { revision.share() }
        }

        let changed = context.coordinator.revision?.output.isEqual(to: revision.output) != true
        if changed { context.coordinator.replace(revision.output, in: view) }
        context.coordinator.revision = revision
        view.updateInk(text: revision.output.string, mode: revealMode, changed: changed)
        if userBubble { view.tintColor = color }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: ChatInkTextView, context: Context) -> CGSize? {
        // When SwiftUI probes minimum width (proposal.width == 0 inside HStack/Grid),
        // report a small flexible minimum instead of naturalWidth so list markers never get crushed.
        if let rawWidth = proposal.width, rawWidth.isFinite, rawWidth <= 0 {
            let lineHeight = ceil(uiView.font?.lineHeight ?? UIFont.preferredFont(forTextStyle: .body).lineHeight)
            return CGSize(width: 1, height: max(1, lineHeight))
        }
        let proposedWidth = proposal.width.flatMap { $0.isFinite && $0 > 0 ? max(1, $0) : nil }
        let revision = context.coordinator.revision
        if let cached = revision?.sizes[proposedWidth] { return cached }
        // Single-pass TextKit measurement: `UITextView.sizeThatFits` returns both the tight
        // usedRect width (<= proposedWidth for short single-line bubbles) and wrapped height
        // without running an extra unbounded single-line `attributedText.size()` pass.
        let fitted = uiView.sizeThatFits(CGSize(width: proposedWidth ?? .greatestFiniteMagnitude, height: .greatestFiniteMagnitude))
        let fittedWidth = fitted.width.isFinite && fitted.width > 0 ? ceil(fitted.width) : 1
        let width = max(1, min(proposedWidth ?? fittedWidth, fittedWidth))
        let height = fitted.height.isFinite && fitted.height >= 0 ? ceil(fitted.height) : 0
        let result = CGSize(width: width, height: height)
        if let revision {
            if revision.sizes.count >= 4 { revision.sizes.removeAll(keepingCapacity: true) }
            revision.sizes[proposedWidth] = result
        }
        return result
    }
}

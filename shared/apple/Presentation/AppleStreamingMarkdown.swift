// SPDX-License-Identifier: Apache-2.0
// Incremental Markdown presentation shared by the native Apple clients.
import Foundation
import Combine
import SwiftUI

/// Model-provided destinations never confer local file access.
enum AppleInlineReferenceStyle {
    nonisolated static func safeWebURL(_ raw: String) -> URL? {
        safeWebURL(URL(string: raw))
    }

    nonisolated static func safeWebURL(_ url: URL?) -> URL? {
        guard let url, url.baseURL == nil,
              let scheme = url.scheme?.lowercased(),
              CorePresentationPolicy.externalWebSchemes.contains(scheme),
              let host = url.host(), !host.isEmpty, !host.contains("%"),
              url.user == nil, url.password == nil else { return nil }
        return url
    }

    static func applying(to original: AttributedString, color: Color) -> AttributedString {
        guard original.runs.contains(where: { $0.link != nil }) else { return original }
        var result = AttributedString()
        // Group by destination so emphasis inside a label doesn't split its domain suffix.
        for (link, range) in original.runs[\.link] {
            var part = AttributedString(original[range])
            if let url = safeWebURL(link), let host = url.host() {
                let label = String(part.characters).trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if label.isEmpty || CorePresentationPolicy.genericLinkLabels.contains(label) {
                    part.append(AttributedString(label.isEmpty ? host : " (\(host))"))
                    part.link = url
                }
                part.foregroundColor = color
                part.underlineStyle = .single
            } else if link != nil {
                part.link = nil
            }
            result.append(part)
        }
        return result
    }
}

/// Only for the gap before the first visible part. Keep motion local to the
/// glyphs so timing changes never invalidate the message or its scroll anchor.
struct AppleReplyWaitingDots: View {
    let label: Text
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        let animates = scenePhase == .active
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !animates)) { timeline in
            let phase = timeline.date.timeIntervalSinceReferenceDate.truncatingRemainder(dividingBy: 1.26) / 1.26
            HStack(spacing: 4) {
                ForEach(0..<3, id: \.self) { index in
                    let wave = animates ? cos((phase - Double(index) * 0.16) * 2 * .pi) : 0
                    Circle()
                        .frame(width: 4, height: 4)
                        .opacity(0.62 + 0.30 * wave)
                        .offset(y: -wave)
                }
            }
            .foregroundStyle(.secondary)
        }
        .frame(width: 20, height: 28)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(label)
        .accessibilityIdentifier("chat.assistant.processing")
    }
}

struct AppleStreamingMarkdownBuffer: Equatable {
    private(set) var source = ""
    private(set) var visible = ""
    private var streamingBlocks: [AppleStreamingMarkdownRenderBlock] = []
    private var mutableTailSource = ""
    /// Testable performance evidence for the most recent partition pass. A
    /// terminal lifecycle update must parse only the mutable suffix rather
    /// than rebuilding every already-rendered Markdown block.
    private(set) var lastParsedCharacterCount = 0

    var isSettled: Bool {
        source == visible
    }

    mutating func receive(
        _ nextContent: String,
        isStreaming: Bool,
        now: Date = Date()
    ) {
        reconcileContent(nextContent)
    }

    mutating func finish(with finalContent: String) {
        reconcileContent(finalContent)
    }

    // A settled snapshot can still receive an authoritative extension. A view's
    // lifecycle must not introduce a paragraph boundary in the source Markdown.
    private mutating func reconcileContent(_ nextContent: String) {
        switch AuthoritativeTextReconciliation.reconcile(authoritative: nextContent, accepted: source) {
        case .unchanged:
            lastParsedCharacterCount = 0
        case .append(let delta):
            source = nextContent
            visible = nextContent
            appendStreamingMarkdown(delta)
        case .replace(let replacement):
            source = replacement
            visible = replacement
            lastParsedCharacterCount = replacement.count
            streamingBlocks = AppleStreamingMarkdownPartitioner.partition(replacement, settleTail: false)
            mutableTailSource = streamingBlocks.last?.isMutableTail == true
                ? streamingBlocks.last?.markdown ?? "" : ""
        }
    }

    mutating func prepareForCompletion(
        _ finalContent: String,
        now: Date = Date()
    ) {
        finish(with: finalContent)
    }

    func renderBlocks(settleTail: Bool) -> [AppleStreamingMarkdownRenderBlock] {
        guard settleTail, let tail = streamingBlocks.last, tail.isMutableTail else {
            return streamingBlocks
        }
        var blocks = streamingBlocks
        blocks[blocks.count - 1] = AppleStreamingMarkdownRenderBlock(
            ordinal: tail.ordinal, markdown: tail.markdown, isMutableTail: false)
        return blocks
    }

    private mutating func appendStreamingMarkdown(_ appended: String) {
        guard !appended.isEmpty else { return }
        let stableCount = streamingBlocks.last?.isMutableTail == true
            ? streamingBlocks.count - 1
            : streamingBlocks.count
        let stableBlocks = Array(streamingBlocks.prefix(stableCount))
        let updatedTail = mutableTailSource + appended
        lastParsedCharacterCount = updatedTail.count
        let reparsedTail = AppleStreamingMarkdownPartitioner.partition(
            updatedTail,
            settleTail: false
        ).map { block in
            AppleStreamingMarkdownRenderBlock(
                ordinal: stableCount + block.ordinal,
                markdown: block.markdown,
                isMutableTail: block.isMutableTail
            )
        }
        streamingBlocks = stableBlocks + reparsedTail
        mutableTailSource = reparsedTail.last?.isMutableTail == true
            ? reparsedTail.last?.markdown ?? ""
            : ""
    }
}

nonisolated struct AppleStreamingMarkdownRenderBlock: Identifiable, Equatable, Sendable {
    let ordinal: Int
    let markdown: String
    let isMutableTail: Bool

    var id: String { "stream-markdown-\(ordinal)" }
}

enum AppleStreamingMarkdownPartitioner {
    static func partition(
        _ markdown: String,
        settleTail: Bool
    ) -> [AppleStreamingMarkdownRenderBlock] {
        guard !markdown.isEmpty else { return [] }

        let lines = markdown.split(
            separator: "\n",
            omittingEmptySubsequences: false
        ).map(String.init)
        var completed: [String] = []
        var current = ""
        var fenceMarker: Character?
        var fenceLength = 0

        for index in lines.indices {
            let line = lines[index]
            let hasFollowingLine = index < lines.index(before: lines.endIndex)
            current += line
            if hasFollowingLine {
                current += "\n"
            }

            let trimmed = line.trimmingCharacters(in: .whitespaces)
            let marker = trimmed.first.flatMap { $0 == "`" || $0 == "~" ? $0 : nil }
            let markerLength = marker.map { marker in trimmed.prefix(while: { $0 == marker }).count } ?? 0
            if markerLength >= 3 {
                if fenceMarker == nil {
                    fenceMarker = marker
                    fenceLength = markerLength
                } else if marker == fenceMarker, markerLength >= fenceLength,
                          trimmed.dropFirst(markerLength).trimmingCharacters(in: .whitespaces).isEmpty {
                    fenceMarker = nil
                    fenceLength = 0
                }
            }

            // `split(omittingEmptySubsequences: false)` represents a single
            // trailing newline as a final empty element. That is not a blank
            // line yet: committing here would detach a table header or list
            // prefix from rows arriving in the next Core delta.
            if fenceMarker == nil,
               trimmed.isEmpty,
               hasFollowingLine,
               !current.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                completed.append(current)
                current = ""
            }
        }

        var blocks = completed.enumerated().map { index, content in
            AppleStreamingMarkdownRenderBlock(ordinal: index, markdown: content, isMutableTail: false)
        }
        if !current.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            blocks.append(AppleStreamingMarkdownRenderBlock(
                ordinal: blocks.count, markdown: current, isMutableTail: !settleTail))
        }
        return blocks
    }
}

enum AppleStreamingMarkdownTailNormalizer {
    static func stabilize(_ source: String) -> String {
        guard !source.isEmpty else { return source }
        let inlineSource = markdownOutsideFences(source)
        var suffix = ""
        if inlineSource.filter({ $0 == "`" }).count.isMultiple(of: 2) == false {
            suffix += "`"
        }
        if occurrenceCount(of: "**", in: inlineSource).isMultiple(of: 2) == false {
            suffix += "**"
        }
        if occurrenceCount(of: "__", in: inlineSource).isMultiple(of: 2) == false {
            suffix += "__"
        }
        if occurrenceCount(of: "~~", in: inlineSource).isMultiple(of: 2) == false {
            suffix += "~~"
        }
        return source + suffix
    }

    private static func markdownOutsideFences(_ source: String) -> String {
        var output: [String] = []
        var openFence: Character?
        var openFenceCount = 0

        for line in source.components(separatedBy: "\n") {
            let trimmed = line.drop(while: { $0 == " " || $0 == "\t" })
            let marker = trimmed.first.flatMap { character in
                (character == "`" || character == "~") ? character : nil
            }
            let markerCount = marker.map { character in
                trimmed.prefix(while: { $0 == character }).count
            } ?? 0
            let isFenceLine = marker != nil && markerCount >= 3

            if openFence == nil {
                if isFenceLine {
                    openFence = marker
                    openFenceCount = markerCount
                } else {
                    output.append(line)
                }
            } else if marker == openFence,
                      markerCount >= openFenceCount,
                      String(trimmed.dropFirst(markerCount))
                        .trimmingCharacters(in: .whitespacesAndNewlines)
                        .isEmpty {
                openFence = nil
                openFenceCount = 0
            }
        }
        return output.joined(separator: "\n")
    }

    private static func occurrenceCount(of marker: String, in source: String) -> Int {
        guard !marker.isEmpty else { return 0 }
        var count = 0
        var searchRange = source.startIndex..<source.endIndex
        while let range = source.range(of: marker, range: searchRange) {
            count += 1
            searchRange = range.upperBound..<source.endIndex
        }
        return count
    }
}

struct AppleMarkdownRenderSnapshot: Equatable {
    let content: String
    let isStreaming: Bool
}

/// One owner per message view. Native update delivery accepts inputs without
/// mutating observable state during SwiftUI's render transaction.
@MainActor
final class AppleMarkdownPresentationScheduler: ObservableObject {
    @Published private(set) var snapshot: AppleMarkdownRenderSnapshot
    private(set) var buffer = AppleStreamingMarkdownBuffer()
    // A recreated lazy row already displayed these blocks before it left the viewport.
    private(set) var initialBlockCount = 0
    private(set) var hasStreamed = false
    private var pending: AppleMarkdownRenderSnapshot?
    private var scheduled: Task<Void, Never>?
    private var generation = 0

    init(_ snapshot: AppleMarkdownRenderSnapshot) {
        self.snapshot = snapshot
        buffer.receive(snapshot.content, isStreaming: snapshot.isStreaming)
        initialBlockCount = buffer.renderBlocks(settleTail: false).count
        hasStreamed = snapshot.isStreaming
    }

    func submit(_ next: AppleMarkdownRenderSnapshot) {
        guard next != (pending ?? snapshot) else { return }
        pending = next
        guard scheduled == nil else { return }
        let revision = generation
        scheduled = Task { @MainActor [weak self] in
            do { try await Task.sleep(nanoseconds: 16_000_000) } catch { return }
            guard let self, self.generation == revision, !Task.isCancelled else { return }
            self.scheduled = nil
            guard let latest = self.pending else { return }
            self.pending = nil
            guard latest != self.snapshot else { return }
            var transaction = Transaction(animation: nil)
            transaction.disablesAnimations = true
            withTransaction(transaction) {
                self.buffer.receive(latest.content, isStreaming: latest.isStreaming)
                self.hasStreamed = self.hasStreamed || latest.isStreaming
                self.snapshot = latest
            }
        }
    }

    func cancel() {
        generation += 1
        scheduled?.cancel()
        scheduled = nil
        pending = nil
    }
}

// The original Mac ink reveal: a soft head travels through newly appended
// glyphs. It affects drawing only; accepted text and layout are never delayed.
nonisolated enum AppleStreamingRevealTiming {
    static let duration = 0.42
    static let completionDuration = 0.12
    static let maximumAnimatedCharacters = 384
    static let glyphsPerDraw = 3
    static let initialOpacity = 0.14
    static let rise: CGFloat = 2.5
    static func remaining(elapsed: TimeInterval, position: Double, completionElapsed: TimeInterval? = nil,
                          precedingElapsed: TimeInterval? = nil) -> Double {
        let elapsed = if let completionElapsed {
            max(0, elapsed - completionElapsed) +
                max(0, duration - max(0, elapsed - completionElapsed)) * min(1, max(0, completionElapsed) / completionDuration)
        } else { elapsed }
        let progress = min(1, max(0, elapsed / duration))
        let localProgress = min(1, max(0, (progress - position * 0.45) / 0.55))
        let value = (1 - localProgress) * (1 - localProgress)
        guard let precedingElapsed else { return value }
        // Later network batches must not light up ahead of the previous tail.
        // They still settle within the same bounded reveal window.
        return max(value, remaining(elapsed: precedingElapsed, position: 1, completionElapsed: completionElapsed))
    }
}

/// Reveals belong to appended rendered characters, not node IDs. A mutable
/// journal node can grow many times without changing identity.
struct AppleInlineAppendRevealState {
    struct Segment {
        let id: UUID
        let range: Range<Int>
        let startedAt: Date
    }
    var text: String
    var segments: [Segment]
    var hasStreamed: Bool
    var completedAt: Date?

    init(text: String, streaming: Bool, visiblePrefixCount: Int = 0, at now: Date) {
        self.text = text
        hasStreamed = streaming
        let start = min(text.count, max(0, visiblePrefixCount))
        let boundedStart = max(start, text.count - AppleStreamingRevealTiming.maximumAnimatedCharacters)
        segments = streaming && boundedStart < text.count
            ? [Segment(id: UUID(), range: boundedStart..<text.count, startedAt: now)] : []
    }

    func updating(text newText: String, streaming: Bool, at now: Date) -> Self {
        var result = self
        result.hasStreamed = hasStreamed || streaming
        result.segments.removeAll {
            now.timeIntervalSince($0.startedAt) >= AppleStreamingRevealTiming.duration
        }
        if streaming { result.completedAt = nil }
        else if result.hasStreamed && result.completedAt == nil { result.completedAt = now }
        if let completed = result.completedAt, now.timeIntervalSince(completed) >= AppleStreamingRevealTiming.completionDuration {
            result.segments = []
        }
        guard newText != text else { return result }
        result.text = newText
        // Corrections and structure replacements become readable immediately;
        // they must not replay already-visible text.
        guard newText.hasPrefix(text) else {
            result.segments = []
            return result
        }
        if result.hasStreamed, newText.count > text.count {
            result.segments.append(.init(id: UUID(), range: text.count..<newText.count, startedAt: now))
            // Only a short animation window is retained, even under burst input.
            let floor = max(0, newText.count - AppleStreamingRevealTiming.maximumAnimatedCharacters)
            result.segments = result.segments.suffix(128).compactMap { segment in
                guard segment.range.upperBound > floor else { return nil }
                return Segment(id: segment.id, range: max(floor, segment.range.lowerBound)..<segment.range.upperBound,
                               startedAt: segment.startedAt)
            }
        }
        return result
    }
}


struct ApplePhraseRevealAttribute: TextAttribute { let id: UUID }

private struct ApplePhraseTextRenderer: TextRenderer {
    let now: Date
    let startedAt: [UUID: Date]
    let segmentOrder: [UUID]
    let completedAt: Date?

    func draw(layout: Text.Layout, in context: inout GraphicsContext) {
        var preceding: [UUID: Date] = [:]
        var previous: Date?
        for id in segmentOrder {
            guard let start = startedAt[id] else { continue }
            preceding[id] = previous
            previous = start
        }
        var totals: [UUID: Int] = [:]
        for line in layout {
            for run in line {
                if let mark = run[ApplePhraseRevealAttribute.self], startedAt[mark.id] != nil {
                    totals[mark.id, default: 0] += run.count
                }
            }
        }
        var offsets: [UUID: Int] = [:]
        for line in layout {
            let active = line.contains { run in
                guard let mark = run[ApplePhraseRevealAttribute.self], let start = startedAt[mark.id] else { return false }
                return now.timeIntervalSince(start) < AppleStreamingRevealTiming.duration
            }
            if !active { context.draw(line); continue }
            for run in line {
                if let mark = run[ApplePhraseRevealAttribute.self], let start = startedAt[mark.id] {
                    let step = AppleStreamingRevealTiming.glyphsPerDraw
                    for index in stride(from: run.startIndex, to: run.endIndex, by: step) {
                        let end = min(run.endIndex, index + step)
                        let glyphs = run[index..<end]
                        let offset = offsets[mark.id, default: 0]
                        offsets[mark.id] = offset + glyphs.count
                        let position = Double(offset) / Double(max(1, (totals[mark.id] ?? run.count) - 1))
                        let remaining = AppleStreamingRevealTiming.remaining(elapsed: now.timeIntervalSince(start), position: position,
                            completionElapsed: completedAt.map { now.timeIntervalSince($0) },
                            precedingElapsed: preceding[mark.id].map { now.timeIntervalSince($0) })
                        var ink = context
                        ink.opacity *= 1 - (1 - AppleStreamingRevealTiming.initialOpacity) * remaining
                        ink.translateBy(x: 0, y: AppleStreamingRevealTiming.rise * remaining)
                        ink.draw(glyphs)
                    }
                } else { context.draw(run) }
            }
        }
    }
}

struct AppleStreamingInlineText: View {
    private struct Update: Hashable { let text: String; let streaming: Bool }
    let renderedText: String
    let streaming: Bool
    let visiblePrefixCount: Int
    let render: ([AppleInlineAppendRevealState.Segment]) -> Text
    @State private var reveal: AppleInlineAppendRevealState?

    init(renderedText: String, streaming: Bool, visiblePrefixCount: Int = 0,
         render: @escaping ([AppleInlineAppendRevealState.Segment]) -> Text) {
        self.renderedText = renderedText
        self.streaming = streaming
        self.visiblePrefixCount = visiblePrefixCount
        self.render = render
    }

    var body: some View {
        let active = streaming || !(reveal?.segments.isEmpty ?? true)
        let projection: AppleInlineAppendRevealState? = active ? {
            if let current = reveal {
                if current.text == renderedText,
                   streaming == (current.completedAt == nil),
                   current.segments.isEmpty {
                    return current
                }
                return current.updating(text: renderedText, streaming: streaming, at: Date())
            }
            return AppleInlineAppendRevealState(
                text: renderedText,
                streaming: streaming,
                visiblePrefixCount: visiblePrefixCount,
                at: Date()
            )
        }() : nil
        let segments = projection?.segments ?? []
        let starts = Dictionary(uniqueKeysWithValues: segments.map { ($0.id, $0.startedAt) })
        let segmentOrder = segments.map(\.id)
        let text = render(segments)
        return TimelineView(.animation(minimumInterval: 1.0 / 60, paused: starts.isEmpty)) { timeline in
            if #available(iOS 18.0, macOS 15.0, *) {
                if !starts.isEmpty {
                    // SwiftUI's `.textSelection(.enabled)` wraps Text in an AppKit/UIKit
                    // selectable host that bypasses `TextRenderer.draw(layout:in:)` completely.
                    // Temporarily disable selection only during the active ~0.42s water-wave
                    // reveal window so `ApplePhraseTextRenderer` actually renders, then
                    // automatically inherit `.textSelection(.enabled)` once settled.
                    text
                        .textRenderer(ApplePhraseTextRenderer(now: timeline.date, startedAt: starts,
                            segmentOrder: segmentOrder, completedAt: projection?.completedAt))
                        .textSelection(.disabled)
                } else {
                    text
                }
            } else {
                text
            }
        }
        .transaction { $0.animation = nil }
        .task(id: Update(text: renderedText, streaming: streaming)) {
            guard let projection else {
                reveal?.segments = []
                return
            }
            reveal = projection
            guard let latest = projection.segments.map(\.startedAt).max() else { return }
            do { try await Task.sleep(for: .seconds(max(0, min(latest.addingTimeInterval(AppleStreamingRevealTiming.duration), projection.completedAt?.addingTimeInterval(AppleStreamingRevealTiming.completionDuration) ?? .distantFuture).timeIntervalSinceNow))) }
            catch { return }
            reveal?.segments = []
        }
    }
}

enum AppleStreamingRevealMode {
    case inactive, appendOnly, newBlock, settling
}

private struct AppleStreamingRevealActiveKey: EnvironmentKey {
    static let defaultValue = AppleStreamingRevealMode.inactive
}
extension EnvironmentValues {
    var appleStreamingRevealMode: AppleStreamingRevealMode {
        get { self[AppleStreamingRevealActiveKey.self] }
        set { self[AppleStreamingRevealActiveKey.self] = newValue }
    }
}

struct AppleStreamingAttributedText: View {
    let value: AttributedString
    @Environment(\.appleStreamingRevealMode) private var mode
    var body: some View {
        if mode == .inactive {
            Text(value)
        } else {
            liveText
        }
    }

    private var liveText: some View {
        AppleStreamingInlineText(renderedText: String(value.characters), streaming: mode != .settling,
                                 visiblePrefixCount: mode == .appendOnly ? Int.max : 0) { segments in
            if segments.isEmpty { return Text(value) }
            let characters = value.characters
            var text = Text("")
            var cursor = 0
            var cursorIndex = value.startIndex
            func slice(to target: Int) -> Text {
                guard target > cursor else { return Text("") }
                let nextIndex = characters.index(cursorIndex, offsetBy: target - cursor, limitedBy: value.endIndex) ?? value.endIndex
                let result = Text(AttributedString(value[cursorIndex..<nextIndex]))
                cursor = target
                cursorIndex = nextIndex
                return result
            }
            for segment in segments {
                if cursor < segment.range.lowerBound { text = text + slice(to: segment.range.lowerBound) }
                text = text + slice(to: segment.range.upperBound).customAttribute(ApplePhraseRevealAttribute(id: segment.id))
            }
            if cursorIndex < value.endIndex {
                text = text + Text(AttributedString(value[cursorIndex..<value.endIndex]))
            }
            return text
        }
    }
}

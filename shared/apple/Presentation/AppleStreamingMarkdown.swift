// SPDX-License-Identifier: Apache-2.0
// Incremental Markdown presentation shared by the native Apple clients.
import Foundation
import Combine
import SwiftUI
#if os(macOS)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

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
    // Keep loose lists together. A detached indented child can become a
    // top-level bullet or a four-space code block in the CommonMark parser.
    private static func startsList(_ line: String, partial: Bool) -> Bool {
        var rest = line[...]
        let digits = rest.prefix(while: { $0.isASCII && $0.isNumber })
        guard digits.count <= 9 else { return false }
        rest = rest.dropFirst(digits.count)
        guard let marker = rest.first else { return partial && !digits.isEmpty }
        guard (digits.isEmpty ? "-+*" : ".)").contains(marker) else { return false }
        rest = rest.dropFirst()
        return rest.isEmpty || rest.first == " " || rest.first == "\t"
    }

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
        var containsList = false
        var pendingListBreak = false

        for index in lines.indices {
            let line = lines[index]
            let hasFollowingLine = index < lines.index(before: lines.endIndex)
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if fenceMarker == nil, !trimmed.isEmpty {
                let listMarker = startsList(trimmed, partial: !hasFollowingLine)
                if pendingListBreak, !listMarker, line.first != " ", line.first != "\t" {
                    completed.append(current)
                    current = ""
                    containsList = false
                }
                pendingListBreak = false
                containsList = containsList || listMarker
            }
            current += line
            if hasFollowingLine {
                current += "\n"
            }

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
            guard fenceMarker == nil, trimmed.isEmpty, hasFollowingLine else { continue }
            if containsList {
                // The next delta may be just indentation. Wait until the next
                // nonblank line establishes whether this list has ended.
                pendingListBreak = true
            } else if !current.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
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
    private struct OpenFence {
        let marker: Character
        let count: Int
    }

    private struct InlineScanState {
        var openBacktickCount: Int = 0
        var openBacktickHasContent: Bool = false
        var strongStarOpen: Bool = false
        var strongUnderOpen: Bool = false
        var strikeOpen: Bool = false
        var emStarOpen: Bool = false
    }

    static func stabilize(_ source: String) -> String {
        guard !source.isEmpty else { return source }

        // If the tail ends inside an unclosed fenced code block (``` or ~~~),
        // auto-close it with the matching fence so it renders as a formatted
        // code block immediately instead of flashing raw fence characters.
        if let openFence = unclosedFence(in: source) {
            return closeOpenFence(in: source, fence: openFence.marker, count: openFence.count)
        }

        // Outside code fences, normalize only the active suffix after the last
        // closed fence so completed fenced code blocks stay untouched.
        let (prefix, activeTail) = splitAfterLastClosedFence(source)
        guard !activeTail.isEmpty else { return source }

        var tail = replaceIncompleteTailLink(in: activeTail)
        tail = stripIncompleteTrailingSyntax(in: tail)
        tail = closeOpenInlineSpans(in: tail)
        return prefix + tail
    }

    private static func unclosedFence(in source: String) -> OpenFence? {
        var openFence: OpenFence?
        for line in source.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.drop(while: { $0 == " " || $0 == "\t" })
            guard let first = trimmed.first, first == "`" || first == "~" else { continue }
            let count = trimmed.prefix(while: { $0 == first }).count
            guard count >= 3 else { continue }

            if let current = openFence {
                if first == current.marker,
                   count >= current.count,
                   trimmed.dropFirst(count).allSatisfy({ $0 == " " || $0 == "\t" || $0 == "\r" }) {
                    openFence = nil
                }
            } else {
                openFence = OpenFence(marker: first, count: count)
            }
        }
        return openFence
    }

    private static func closeOpenFence(in source: String, fence: Character, count: Int) -> String {
        if let lastNewline = source.lastIndex(of: "\n") {
            let lastLine = source[source.index(after: lastNewline)...]
            let trimmed = lastLine.drop(while: { $0 == " " || $0 == "\t" })
            if !trimmed.isEmpty,
               trimmed.count < count,
               trimmed.allSatisfy({ $0 == fence }) {
                return source + String(repeating: fence, count: count - trimmed.count)
            }
        }
        let separator = source.hasSuffix("\n") ? "" : "\n"
        return source + separator + String(repeating: fence, count: count)
    }

    private static func splitAfterLastClosedFence(_ source: String) -> (prefix: String, tail: String) {
        var openFence: OpenFence?
        var splitIndex = source.startIndex
        var lineStart = source.startIndex

        while lineStart < source.endIndex {
            let lineEnd = source[lineStart...].firstIndex(of: "\n") ?? source.endIndex
            let line = source[lineStart..<lineEnd]
            let nextLineStart = lineEnd < source.endIndex ? source.index(after: lineEnd) : source.endIndex

            let trimmed = line.drop(while: { $0 == " " || $0 == "\t" })
            if let first = trimmed.first, first == "`" || first == "~" {
                let count = trimmed.prefix(while: { $0 == first }).count
                if count >= 3 {
                    if let current = openFence {
                        if first == current.marker,
                           count >= current.count,
                           trimmed.dropFirst(count).allSatisfy({ $0 == " " || $0 == "\t" || $0 == "\r" }) {
                            openFence = nil
                            splitIndex = nextLineStart
                        }
                    } else {
                        openFence = OpenFence(marker: first, count: count)
                    }
                }
            }
            lineStart = nextLineStart
        }
        return (String(source[..<splitIndex]), String(source[splitIndex...]))
    }

    private static func replaceIncompleteTailLink(in source: String) -> String {
        var index = source.startIndex
        var openBackticks = 0

        while index < source.endIndex {
            let ch = source[index]
            if openBackticks == 0, ch == "\\" {
                let next = source.index(after: index)
                index = next < source.endIndex ? source.index(after: next) : source.endIndex
                continue
            }
            if ch == "`" {
                let runEnd = source[index...].firstIndex(where: { $0 != "`" }) ?? source.endIndex
                let runCount = source.distance(from: index, to: runEnd)
                if openBackticks == 0 {
                    openBackticks = runCount
                } else if runCount == openBackticks {
                    openBackticks = 0
                }
                index = runEnd
                continue
            }
            if openBackticks == 0, ch == "[" {
                if let label = matchIncompleteTailLink(from: index, in: source) {
                    var replaceStart = index
                    if index > source.startIndex {
                        let prev = source.index(before: index)
                        if source[prev] == "!", !isEscaped(at: prev, in: source) {
                            replaceStart = prev
                        }
                    }
                    return String(source[..<replaceStart]) + label
                }
            }
            index = source.index(after: index)
        }
        return source
    }

    private static func matchIncompleteTailLink(
        from openBracket: String.Index,
        in source: String
    ) -> String? {
        var cursor = source.index(after: openBracket)
        var bracketDepth = 1
        var closeBracket: String.Index?

        while cursor < source.endIndex {
            let ch = source[cursor]
            if ch == "\n" { return nil }
            if ch == "\\" {
                let next = source.index(after: cursor)
                cursor = next < source.endIndex ? source.index(after: next) : source.endIndex
                continue
            }
            if ch == "[" {
                bracketDepth += 1
            } else if ch == "]" {
                bracketDepth -= 1
                if bracketDepth == 0 {
                    closeBracket = cursor
                    break
                }
            }
            cursor = source.index(after: cursor)
        }

        guard let closeBracket else { return nil }
        let afterClose = source.index(after: closeBracket)
        guard afterClose < source.endIndex, source[afterClose] == "(" else { return nil }

        var parenDepth = 1
        var urlCursor = source.index(after: afterClose)
        while urlCursor < source.endIndex {
            let ch = source[urlCursor]
            if ch == "\n" { return nil }
            if ch == "\\" {
                let next = source.index(after: urlCursor)
                urlCursor = next < source.endIndex ? source.index(after: next) : source.endIndex
                continue
            }
            if ch == "(" {
                parenDepth += 1
            } else if ch == ")" {
                parenDepth -= 1
                if parenDepth == 0 {
                    return nil
                }
            }
            urlCursor = source.index(after: urlCursor)
        }

        guard parenDepth > 0 else { return nil }
        return String(source[source.index(after: openBracket)..<closeBracket])
    }

    private static func stripIncompleteTrailingSyntax(in source: String) -> String {
        var result = source

        while !result.isEmpty {
            if let stripped = stripTrailingIncompleteHeading(in: result) {
                result = stripped
                continue
            }

            let state = scanInlineState(result)

            if state.openBacktickCount > 0, !state.openBacktickHasContent {
                result.removeLast(min(state.openBacktickCount, result.count))
                continue
            }

            guard state.openBacktickCount == 0 else { break }

            // Strip trailing two-backtick opener with no content (e.g. partial ``` fence
            // or empty `` opener) when not closing an earlier code span.
            if result.hasSuffix("``") {
                let start = result.index(result.endIndex, offsetBy: -2)
                if !isEscaped(at: start, in: result),
                   start == result.startIndex || result[result.index(before: start)] != "`" {
                    let prefixState = scanInlineState(String(result[..<start]))
                    if prefixState.openBacktickCount == 0 {
                        result.removeLast(2)
                        continue
                    }
                }
            }

            if let lastChar = result.last {
                let runCount = trailingUnescapedRunCount(of: lastChar, in: result)
                if runCount > 0 {
                    switch lastChar {
                    case "*":
                        if state.strongStarOpen, runCount >= 2 {
                            result.removeLast(2)
                            continue
                        }
                        if state.emStarOpen || state.strongStarOpen {
                            result.removeLast(1)
                            continue
                        }
                    case "_":
                        if state.strongUnderOpen, runCount >= 2 {
                            result.removeLast(2)
                            continue
                        }
                        if state.strongUnderOpen {
                            result.removeLast(1)
                            continue
                        }
                        if runCount == 1 {
                            let idx = result.index(before: result.endIndex)
                            let precededByBoundary = idx == result.startIndex
                                || result[result.index(before: idx)].isWhitespace
                            if precededByBoundary {
                                result.removeLast(1)
                                continue
                            }
                        }
                    case "~":
                        if state.strikeOpen, runCount >= 2 {
                            result.removeLast(2)
                            continue
                        }
                        if state.strikeOpen {
                            result.removeLast(1)
                            continue
                        }
                    default:
                        break
                    }
                }
            }
            break
        }

        return result
    }

    private static func stripTrailingIncompleteHeading(in source: String) -> String? {
        let lineStart: String.Index
        let stripFrom: String.Index
        if let lastNewline = source.lastIndex(of: "\n") {
            lineStart = source.index(after: lastNewline)
            stripFrom = lastNewline
        } else {
            lineStart = source.startIndex
            stripFrom = source.startIndex
        }

        let tail = source[lineStart...]
        let afterLeadingSpaces = tail.drop(while: { $0 == " " || $0 == "\t" })
        let hashes = afterLeadingSpaces.prefix(while: { $0 == "#" })
        guard (1...6).contains(hashes.count) else { return nil }
        let remainder = afterLeadingSpaces.dropFirst(hashes.count)
        guard remainder.allSatisfy({ $0 == " " || $0 == "\t" }) else { return nil }
        return String(source[..<stripFrom])
    }

    private static func closeOpenInlineSpans(in source: String) -> String {
        guard !source.isEmpty else { return source }
        let state = scanInlineState(source)
        var suffix = ""
        if state.openBacktickCount > 0 {
            suffix += String(repeating: "`", count: state.openBacktickCount)
        }
        if state.emStarOpen {
            suffix += "*"
        }
        if state.strongStarOpen {
            suffix += "**"
        }
        if state.strongUnderOpen {
            suffix += "__"
        }
        if state.strikeOpen {
            suffix += "~~"
        }
        return source + suffix
    }

    private static func scanInlineState(_ source: String) -> InlineScanState {
        var state = InlineScanState()
        var index = source.startIndex
        var atLineStart = true

        while index < source.endIndex {
            let ch = source[index]
            if state.openBacktickCount == 0, ch == "\\" {
                let next = source.index(after: index)
                index = next < source.endIndex ? source.index(after: next) : source.endIndex
                atLineStart = false
                continue
            }

            if ch == "`" {
                let runEnd = source[index...].firstIndex(where: { $0 != "`" }) ?? source.endIndex
                let runCount = source.distance(from: index, to: runEnd)
                atLineStart = false
                if state.openBacktickCount == 0 {
                    state.openBacktickCount = runCount
                    state.openBacktickHasContent = false
                } else if runCount == state.openBacktickCount {
                    state.openBacktickCount = 0
                    state.openBacktickHasContent = false
                } else {
                    state.openBacktickHasContent = true
                }
                index = runEnd
                continue
            }

            if state.openBacktickCount > 0 {
                state.openBacktickHasContent = true
                if ch == "\n" {
                    atLineStart = true
                } else if ch != " " && ch != "\t" {
                    atLineStart = false
                }
                index = source.index(after: index)
                continue
            }

            if ch == "\n" {
                atLineStart = true
                index = source.index(after: index)
                continue
            }
            if atLineStart, ch == " " || ch == "\t" {
                index = source.index(after: index)
                continue
            }
            if atLineStart, ch == "*" {
                let next = source.index(after: index)
                if next < source.endIndex, source[next] == " " || source[next] == "\t" {
                    // Markdown list bullet, not inline emphasis.
                    atLineStart = false
                    index = next
                    continue
                }
            }

            atLineStart = false
            let next = source.index(after: index)
            switch ch {
            case "*":
                if next < source.endIndex, source[next] == "*" {
                    state.strongStarOpen.toggle()
                    index = source.index(after: next)
                } else {
                    state.emStarOpen.toggle()
                    index = next
                }
            case "_":
                if next < source.endIndex, source[next] == "_" {
                    state.strongUnderOpen.toggle()
                    index = source.index(after: next)
                } else {
                    index = next
                }
            case "~":
                if next < source.endIndex, source[next] == "~" {
                    state.strikeOpen.toggle()
                    index = source.index(after: next)
                } else {
                    index = next
                }
            default:
                index = next
            }
        }
        return state
    }

    private static func trailingUnescapedRunCount(of character: Character, in source: String) -> Int {
        var cursor = source.endIndex
        var count = 0
        while cursor > source.startIndex {
            let prev = source.index(before: cursor)
            guard source[prev] == character else { break }
            if isEscaped(at: prev, in: source) { break }
            count += 1
            cursor = prev
        }
        return count
    }

    private static func isEscaped(at index: String.Index, in source: String) -> Bool {
        var slashCount = 0
        var cursor = index
        while cursor > source.startIndex {
            let prev = source.index(before: cursor)
            guard source[prev] == "\\" else { break }
            slashCount += 1
            cursor = prev
        }
        return !slashCount.isMultiple(of: 2)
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

// MARK: - Shared Display Normalization, Math Tokenization, Code Block, Mermaid & Table Helpers

nonisolated enum AppleMarkdownDisplayNormalizer {
    private static let htmlBreakRegex: NSRegularExpression = {
        try! NSRegularExpression(pattern: #"<br\s*/?>"#, options: [.caseInsensitive])
    }()

    /// Interpret only HTML `<br>` line breaks outside backtick spans, never arbitrary HTML.
    static func replaceHTMLBreaks(_ source: String) -> String {
        guard source.contains("<") else { return source }
        if !source.contains("`") {
            let range = NSRange(source.startIndex..., in: source)
            return htmlBreakRegex.stringByReplacingMatches(in: source, options: [], range: range, withTemplate: "\n")
        }
        var result = ""
        result.reserveCapacity(source.count)
        var index = source.startIndex
        var codeFence = 0
        while index < source.endIndex {
            let tail = source[index...]
            if tail.first == "`" {
                let run = tail.prefix { $0 == "`" }
                if codeFence == 0 { codeFence = run.count }
                else if codeFence == run.count { codeFence = 0 }
                result += run
                index = source.index(index, offsetBy: run.count)
                continue
            }
            if codeFence == 0, tail.first == "<",
               let match = tail.range(of: #"^<br\s*/?>"#, options: [.regularExpression, .caseInsensitive]) {
                result += "\n"
                index = match.upperBound
            } else {
                result.append(source[index])
                index = source.index(after: index)
            }
        }
        return result
    }

    static func preservingSoftLineBreaks(in markdown: String, normalizeHTMLBreaks: Bool = true) -> String {
        let source = normalizeHTMLBreaks ? replaceHTMLBreaks(markdown) : markdown
        let lines = source.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard lines.count > 1 else { return source }

        var output = ""
        output.reserveCapacity(source.count + lines.count * 2)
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

            let nextTrimmed = lines[lines.index(after: index)].trimmingCharacters(in: .whitespaces)
            let alreadyHardBreak = line.hasSuffix("  ") || line.hasSuffix("\\")
            let shouldPreserve = !inFence && !trimmed.isEmpty && !nextTrimmed.isEmpty && !alreadyHardBreak
            output += shouldPreserve ? "  \n" : "\n"
        }
        return output
    }
}

nonisolated enum AppleMarkdownMath {
    enum Segment: Equatable {
        case text(String)
        case math(source: String, display: Bool, original: String)
    }

    static func segments(_ source: String) -> [Segment] {
        var result: [Segment] = []
        var plain = ""
        var index = source.startIndex
        var codeFence = 0
        while index < source.endIndex {
            let tail = source[index...]
            if tail.first == "`" {
                let run = tail.prefix { $0 == "`" }
                if codeFence == 0 { codeFence = run.count }
                else if codeFence == run.count { codeFence = 0 }
                plain += run
                index = source.index(index, offsetBy: run.count)
                continue
            }
            if codeFence == 0 {
                let delimiters = [("$$", "$$", true), ("\\[", "\\]", true),
                                  ("\\(", "\\)", false), ("$", "$", false)]
                if let (open, close, display) = delimiters.first(where: { tail.hasPrefix($0.0) }) {
                    let start = source.index(index, offsetBy: open.count)
                    if let end = source.range(of: close, range: start..<source.endIndex) {
                        let body = String(source[start..<end.lowerBound])
                        let validSingleDollar = open != "$" ||
                            (!body.contains("\n") && body.first?.isWhitespace == false && body.last?.isWhitespace == false)
                        if !body.isEmpty, body.count <= 8192, validSingleDollar {
                            if !plain.isEmpty { result.append(.text(plain)); plain = "" }
                            result.append(.math(source: body, display: display,
                                                original: String(source[index..<end.upperBound])))
                            index = end.upperBound
                            continue
                        }
                    }
                }
            }
            let character = source[index]
            plain.append(character)
            index = source.index(after: index)
            if character == "\\", index < source.endIndex {
                plain.append(source[index])
                index = source.index(after: index)
            }
        }
        if !plain.isEmpty { result.append(.text(plain)) }
        return result
    }

    static func lineBreaks(_ source: String) -> String {
        AppleMarkdownDisplayNormalizer.replaceHTMLBreaks(source)
    }
}

nonisolated enum AppleMarkdownTableSerializer {
    static func markdownSource(headers: [String], rows: [[String]]) -> String {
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

    static func normalizedRow(_ cells: [String], columnCount: Int) -> [String] {
        if cells.count >= columnCount { return Array(cells.prefix(columnCount)) }
        return cells + Array(repeating: "", count: columnCount - cells.count)
    }
}

enum AppleMarkdownClipboard {
    @discardableResult
    static func copy(_ text: String) -> Bool {
        guard !text.isEmpty else { return false }
        #if os(macOS)
        NSPasteboard.general.clearContents()
        return NSPasteboard.general.setString(text, forType: .string)
        #elseif canImport(UIKit)
        UIPasteboard.general.string = text
        return true
        #else
        return false
        #endif
    }
}

struct AppleMarkdownCodeBlockView<CodeContent: View>: View {
    let language: String?
    let source: String
    let copyLabel: String
    let copiedLabel: String
    let cornerRadius: CGFloat
    var onCopySuccess: (() -> Void)? = nil
    @ViewBuilder let codeContent: () -> CodeContent

    @Environment(\.colorScheme) private var colorScheme
    @State private var copied = false
    @State private var copyFailed = false
    @State private var copyResetTask: Task<Void, Never>?

    private var badgeText: String {
        let trimmed = language?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return trimmed.isEmpty ? "CODE" : trimmed.uppercased()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(badgeText)
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .tracking(0.5)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 3)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                Spacer(minLength: 8)
                Button {
                    copySource()
                } label: {
                    Label(copied ? copiedLabel : copyLabel, systemImage: copied ? "checkmark" : "doc.on.doc")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(copied ? Color.green : (colorScheme == .dark ? Color.white.opacity(0.82) : Color.black.opacity(0.70)))
                        .contentTransition(.symbolEffect(.replace))
                        .padding(.horizontal, 8)
                        #if os(iOS)
                        .frame(minWidth: 44, minHeight: 44, alignment: .trailing)
                        #else
                        .frame(height: 28)
                        #endif
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(source.isEmpty)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 3)
            .frame(minHeight: 36)
            .background(Color.primary.opacity(0.04))

            Rectangle()
                .fill(Color.primary.opacity(0.08))
                .frame(height: 0.5)

            ScrollView(.horizontal, showsIndicators: true) {
                codeContent()
            }
        }
        .background(
            RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                .fill(Color.primary.opacity(colorScheme == .dark ? 0.06 : 0.035))
        )
        .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75)
        )
        .onDisappear {
            copyResetTask?.cancel()
            copied = false
        }
        .onChange(of: source) { _, _ in
            copyResetTask?.cancel()
            copied = false
        }
        .alert(String(localized: "Nola could not update the clipboard."), isPresented: $copyFailed) {
            Button("OK", role: .cancel) {}
        }
    }

    private func copySource() {
        guard !source.isEmpty else { return }
        guard AppleMarkdownClipboard.copy(source) else {
            copied = false
            copyFailed = true
            return
        }
        onCopySuccess?()
        copyResetTask?.cancel()
        withAnimation(.easeOut(duration: 0.12)) { copied = true }
        copyResetTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(1.2)) } catch { return }
            guard !Task.isCancelled else { return }
            withAnimation(.easeIn(duration: 0.16)) { copied = false }
        }
    }
}

struct AppleMermaidBlockView<FallbackContent: View>: View {
    let source: String
    var isStreaming = false
    @ViewBuilder let fallback: () -> FallbackContent

    var body: some View {
        if isStreaming {
            Label {
                Text("Preparing diagram…", tableName: "Chat")
            } icon: {
                Image(systemName: "point.3.connected.trianglepath.dotted")
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            .frame(maxWidth: .infinity, minHeight: 190)
            .accessibilityIdentifier("chat.diagram.preparing")
        } else if source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            fallback()
        } else {
            AppleMermaidV11DiagramView(source: source)
        }
    }
}


// SPDX-License-Identifier: AGPL-3.0-only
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
    nonisolated static func safeWebURL(_ raw: String) -> URL? { safeWebURL(URL(string: raw)) }
    nonisolated static func safeWebURL(_ url: URL?) -> URL? {
        guard let url, url.baseURL == nil, let scheme = url.scheme?.lowercased(),
              CorePresentationPolicy.externalWebSchemes.contains(scheme),
              let host = url.host(), !host.isEmpty, !host.contains("%"),
              url.user == nil, url.password == nil else { return nil }
        return url
    }
    static var linkColor: Color {
        #if os(macOS)
        Color(nsColor: nsLinkColor)
        #elseif canImport(UIKit)
        Color(uiColor: uiLinkColor)
        #else
        Color(red: 0.184, green: 0.388, blue: 0.616)
        #endif
    }
    #if os(macOS)
    static let nsLinkColor: NSColor = NSColor(name: nil) { appearance in
        appearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua
            ? NSColor(srgbRed: 0.482, green: 0.702, blue: 0.941, alpha: 1.0)
            : NSColor(srgbRed: 0.184, green: 0.388, blue: 0.616, alpha: 1.0)
    }
    #elseif canImport(UIKit)
    static let uiLinkColor: UIColor = UIColor { traits in
        traits.userInterfaceStyle == .dark
            ? UIColor(red: 0.482, green: 0.702, blue: 0.941, alpha: 1.0)
            : UIColor(red: 0.184, green: 0.388, blue: 0.616, alpha: 1.0)
    }
    #endif
    nonisolated static func compactBareURLDisplay(_ rawLabel: String, destination: URL) -> String? {
        let lower = rawLabel.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard (lower.hasPrefix("https://") || lower.hasPrefix("http://")),
              let host = destination.host(), !host.isEmpty else { return nil }
        var display = host.lowercased().hasPrefix("www.") ? String(host.dropFirst(4)) : host
        let path = destination.path
        if !path.isEmpty && path != "/" { display += path.hasSuffix("/") ? String(path.dropLast()) : path }
        if let query = destination.query, !query.isEmpty { display += "?\(query)" }
        return display.count > 44 ? String(display.prefix(43)) + "…" : display
    }
    static func applying(to original: AttributedString, color: Color = linkColor) -> AttributedString {
        guard original.runs.contains(where: { $0.link != nil }) else { return original }
        var result = AttributedString()
        for (link, range) in original.runs[\.link] {
            var part = AttributedString(original[range])
            if let url = safeWebURL(link), let host = url.host() {
                let rawText = String(part.characters)
                let label = rawText.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
                if label.isEmpty || CorePresentationPolicy.genericLinkLabels.contains(label) {
                    part.append(AttributedString(label.isEmpty ? host : " (\(host))"))
                    part.link = url
                } else if let compact = compactBareURLDisplay(rawText, destination: url) {
                    var replaced = AttributedString(compact); replaced.link = url; part = replaced
                }
                part.foregroundColor = color
                part.underlineStyle = Text.LineStyle(pattern: .solid, color: color.opacity(0.32))
            } else if link != nil { part.link = nil }
            result.append(part)
        }
        return result
    }
    nonisolated static func delimitBareWebURLs(_ source: String) -> String {
        guard source.range(of: "http://", options: .caseInsensitive) != nil
            || source.range(of: "https://", options: .caseInsensitive) != nil else { return source }
        let scalars = Array(source.unicodeScalars), count = scalars.count
        var output = String.UnicodeScalarView(); output.reserveCapacity(count + 16)
        func isSpaceOrTab(_ s: Unicode.Scalar) -> Bool { s == " " || s == "\t" }
        func isAsciiAlnum(_ s: Unicode.Scalar) -> Bool {
            let v = s.value
            return (v >= 0x30 && v <= 0x39) || (v >= 0x41 && v <= 0x5A) || (v >= 0x61 && v <= 0x7A)
        }
        func isForbiddenPreceding(_ s: Unicode.Scalar) -> Bool {
            isAsciiAlnum(s) || [0x3D, 0x22, 0x27, 0x3C, 0x28, 0x5F, 0x2D].contains(s.value)
        }
        func isURLTerminator(_ s: Unicode.Scalar) -> Bool {
            let v = s.value
            if v <= 0x20 || v == 0x7F || v == 0xA0 { return true }
            switch v {
            case 0x3C, 0x3E, 0x22, 0x27, 0x60, 0x2000...0x206F, 0x3000...0x30FF, 0x3400...0x4DBF,
                 0x4E00...0x9FFF, 0xAC00...0xD7AF, 0xF900...0xFAFF, 0xFE30...0xFE4F, 0xFF00...0xFFEF:
                return true
            default: return s.properties.isWhitespace
            }
        }
        func matchSchemeLength(at idx: Int) -> Int {
            guard idx + 7 <= count, (scalars[idx].value | 0x20) == 0x68, (scalars[idx + 1].value | 0x20) == 0x74,
                  (scalars[idx + 2].value | 0x20) == 0x74, (scalars[idx + 3].value | 0x20) == 0x70 else { return 0 }
            if scalars[idx + 4].value == 0x3A, scalars[idx + 5].value == 0x2F, scalars[idx + 6].value == 0x2F { return 7 }
            if idx + 8 <= count, (scalars[idx + 4].value | 0x20) == 0x73, scalars[idx + 5].value == 0x3A,
               scalars[idx + 6].value == 0x2F, scalars[idx + 7].value == 0x2F { return 8 }
            return 0
        }
        func skipBacktickSpan(from start: Int) -> Int {
            var run = 1; while start + run < count && scalars[start + run] == "`" { run += 1 }
            var k = start + run
            while k < count {
                if scalars[k] == "`" {
                    var closeRun = 1; while k + closeRun < count && scalars[k + closeRun] == "`" { closeRun += 1 }
                    if closeRun == run { return k + closeRun }
                    k += closeRun
                } else { k += 1 }
            }
            return start + run
        }
        func findBalancedParenEnd(from openParen: Int) -> Int? {
            var depth = 0, j = openParen
            while j < count {
                let s = scalars[j]
                if s == "\\" && j + 1 < count { j += 2; continue }
                if s == "\n" && j + 1 < count && scalars[j + 1] == "\n" { return nil }
                if s == "(" { depth += 1 }
                else if s == ")" { depth -= 1; if depth == 0 { return j + 1 } }
                j += 1
            }
            return nil
        }
        func findInlineLinkEnd(from openBracket: Int) -> Int? {
            var depth = 0, j = openBracket
            while j < count {
                let s = scalars[j]
                if s == "\\" && j + 1 < count { j += 2; continue }
                if s == "\n" && j + 1 < count && scalars[j + 1] == "\n" { return nil }
                if s == "`" { j = skipBacktickSpan(from: j); continue }
                if s == "[" { depth += 1 }
                else if s == "]" {
                    depth -= 1
                    if depth == 0 { return (j + 1 < count && scalars[j + 1] == "(") ? findBalancedParenEnd(from: j + 1) : nil }
                }
                j += 1
            }
            return nil
        }
        func trimTrailingPunctuation(start: Int, end: Int) -> Int {
            var trimmedEnd = end
            while trimmedEnd > start {
                let last = scalars[trimmedEnd - 1]
                switch last.value {
                case 0x2E, 0x2C, 0x3B, 0x3A, 0x21, 0x3F: trimmedEnd -= 1
                case 0x29, 0x5D, 0x7D:
                    let open: Unicode.Scalar = last.value == 0x29 ? "(" : (last.value == 0x5D ? "[" : "{")
                    var opens = 0, closes = 0
                    for k in start..<trimmedEnd { if scalars[k] == open { opens += 1 } else if scalars[k] == last { closes += 1 } }
                    if closes > opens { trimmedEnd -= 1 } else { return trimmedEnd }
                default: return trimmedEnd
                }
            }
            return trimmedEnd
        }
        func hasValidHost(afterSchemeStart: Int, end: Int) -> Bool {
            var hostEnd = afterSchemeStart
            while hostEnd < end && scalars[hostEnd] != "/" && scalars[hostEnd] != "?" && scalars[hostEnd] != "#" { hostEnd += 1 }
            return hostEnd > afterSchemeStart && (afterSchemeStart..<hostEnd).contains { isAsciiAlnum(scalars[$0]) }
        }
        var i = 0, atLineStart = true, fenceChar: Unicode.Scalar? = nil, fenceLen = 0
        while i < count {
            if atLineStart {
                var lineEnd = i; while lineEnd < count && scalars[lineEnd] != "\n" { lineEnd += 1 }
                let nextLine = lineEnd < count ? lineEnd + 1 : lineEnd
                var indentEnd = i; while indentEnd < lineEnd && indentEnd - i < 3 && isSpaceOrTab(scalars[indentEnd]) { indentEnd += 1 }
                if let activeFence = fenceChar {
                    if indentEnd < lineEnd && scalars[indentEnd] == activeFence {
                        var run = 0; while indentEnd + run < lineEnd && scalars[indentEnd + run] == activeFence { run += 1 }
                        if run >= fenceLen {
                            var rest = indentEnd + run
                            while rest < lineEnd && (isSpaceOrTab(scalars[rest]) || scalars[rest] == "\r") { rest += 1 }
                            if rest == lineEnd { fenceChar = nil; fenceLen = 0 }
                        }
                    }
                    output.append(contentsOf: scalars[i..<nextLine]); i = nextLine; atLineStart = true; continue
                } else if indentEnd < lineEnd && (scalars[indentEnd] == "`" || scalars[indentEnd] == "~") {
                    let marker = scalars[indentEnd]
                    var run = 0; while indentEnd + run < lineEnd && scalars[indentEnd + run] == marker { run += 1 }
                    if run >= 3 && (marker != "`" || !((indentEnd + run)..<lineEnd).contains { scalars[$0] == "`" }) {
                        fenceChar = marker; fenceLen = run
                        output.append(contentsOf: scalars[i..<nextLine]); i = nextLine; atLineStart = true; continue
                    }
                }
            }
            let s = scalars[i]
            if s == "\n" { output.append(s); i += 1; atLineStart = true; continue }
            atLineStart = false
            if s == "\\" && i + 1 < count {
                output.append(s); output.append(scalars[i + 1]); atLineStart = scalars[i + 1] == "\n"; i += 2; continue
            }
            if s == "`" {
                let spanEnd = skipBacktickSpan(from: i)
                output.append(contentsOf: scalars[i..<spanEnd]); atLineStart = scalars[spanEnd - 1] == "\n"; i = spanEnd; continue
            }
            if s == "<" && matchSchemeLength(at: i + 1) > 0 {
                var j = i + 1; while j < count && scalars[j] != ">" && scalars[j] != "<" && !scalars[j].properties.isWhitespace { j += 1 }
                if j < count && scalars[j] == ">" { output.append(contentsOf: scalars[i...j]); i = j + 1; continue }
            }
            if s == "[", let linkEnd = findInlineLinkEnd(from: i) {
                output.append(contentsOf: scalars[i..<linkEnd]); atLineStart = scalars[linkEnd - 1] == "\n"; i = linkEnd; continue
            }
            if s == "]" && i + 1 < count && scalars[i + 1] == "(", let destEnd = findBalancedParenEnd(from: i + 1) {
                output.append(contentsOf: scalars[i..<destEnd]); atLineStart = scalars[destEnd - 1] == "\n"; i = destEnd; continue
            }
            let schemeLen = matchSchemeLength(at: i)
            if schemeLen > 0 {
                if !(i > 0 && isForbiddenPreceding(scalars[i - 1])) {
                    var urlEnd = i + schemeLen
                    while urlEnd < count && !isURLTerminator(scalars[urlEnd]) { urlEnd += 1 }
                    urlEnd = trimTrailingPunctuation(start: i + schemeLen, end: urlEnd)
                    if hasValidHost(afterSchemeStart: i + schemeLen, end: urlEnd) {
                        output.append("<"); output.append(contentsOf: scalars[i..<urlEnd]); output.append(">"); i = urlEnd; continue
                    }
                }
                output.append(contentsOf: scalars[i..<(i + schemeLen)]); i += schemeLen; continue
            }
            output.append(s); i += 1
        }
        return String(output)
    }
}

/// A single, quiet placeholder at the future first line of the reply.
struct AppleReplyWaitingDots: View {
    let label: Text
    @Environment(\.scenePhase) private var scenePhase

    @State private var appeared = false

    var body: some View {
        // An em space carries the same line metrics as the reply's first
        // character, including the current reading font and dynamic type.
        Text(verbatim: "\u{2003}")
            .foregroundStyle(.clear)
            .overlay {
                let dot = Circle().fill(.primary).scaleEffect(NolaReplyMotion.dotEm)
                if appeared && scenePhase == .active {
                    dot.phaseAnimator([true, false]) { view, inhale in
                        view.scaleEffect(inhale ? 1 : NolaReplyMotion.pulseScale)
                            .opacity(inhale ? 1 : NolaReplyMotion.pulseOpacity)
                    } animation: { _ in .easeInOut(duration: NolaReplyMotion.pulse / 2) }
                } else if appeared {
                    dot
                }
            }
            .task {
                do { try await Task.sleep(for: .seconds(NolaReplyMotion.delay)) } catch { return }
                withAnimation(.easeOut(duration: NolaReplyMotion.leave)) { appeared = true }
            }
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
    private(set) var lastParsedCharacterCount = 0
    var isSettled: Bool { source == visible }
    mutating func receive(_ nextContent: String, isStreaming: Bool, now: Date = Date()) { reconcileContent(nextContent) }
    mutating func finish(with finalContent: String) { reconcileContent(finalContent) }
    mutating func prepareForCompletion(_ finalContent: String, now: Date = Date()) { finish(with: finalContent) }
    private mutating func reconcileContent(_ nextContent: String) {
        switch AuthoritativeTextReconciliation.reconcile(authoritative: nextContent, accepted: source) {
        case .unchanged: lastParsedCharacterCount = 0
        case .append(let delta):
            source = nextContent; visible = nextContent
            appendStreamingMarkdown(delta)
        case .replace(let replacement):
            source = replacement; visible = replacement
            lastParsedCharacterCount = replacement.count
            streamingBlocks = AppleStreamingMarkdownPartitioner.partition(replacement, settleTail: false)
            mutableTailSource = streamingBlocks.last?.isMutableTail == true ? streamingBlocks.last?.markdown ?? "" : ""
        }
    }
    func renderBlocks(settleTail: Bool) -> [AppleStreamingMarkdownRenderBlock] {
        guard settleTail, let tail = streamingBlocks.last, tail.isMutableTail else { return streamingBlocks }
        var blocks = streamingBlocks
        blocks[blocks.count - 1] = AppleStreamingMarkdownRenderBlock(ordinal: tail.ordinal, markdown: tail.markdown, isMutableTail: false)
        return blocks
    }
    private mutating func appendStreamingMarkdown(_ appended: String) {
        guard !appended.isEmpty else { return }
        let stableCount = streamingBlocks.last?.isMutableTail == true ? streamingBlocks.count - 1 : streamingBlocks.count
        if stableCount < streamingBlocks.count { streamingBlocks.removeLast() }
        let updatedTail = mutableTailSource + appended
        lastParsedCharacterCount = updatedTail.count
        let reparsedTail = AppleStreamingMarkdownPartitioner.partition(updatedTail, settleTail: false).map {
            AppleStreamingMarkdownRenderBlock(ordinal: stableCount + $0.ordinal, markdown: $0.markdown, isMutableTail: $0.isMutableTail)
        }
        streamingBlocks.append(contentsOf: reparsedTail)
        mutableTailSource = reparsedTail.last?.isMutableTail == true ? reparsedTail.last?.markdown ?? "" : ""
    }
}

nonisolated struct AppleStreamingMarkdownRenderBlock: Identifiable, Equatable, Sendable {
    let ordinal: Int; let markdown: String; let isMutableTail: Bool
    var id: String { "stream-markdown-\(ordinal)" }
}

enum AppleStreamingMarkdownPartitioner {
    private enum TopLevelListMarker {
        case unordered
        case ordered(Int)
    }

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

    private static func topLevelCompleteListMarker(_ line: String) -> TopLevelListMarker? {
        var leadingSpaces = 0
        for ch in line {
            if ch == " " { leadingSpaces += 1 }
            else if ch == "\t" { return nil }
            else { break }
        }
        guard leadingSpaces < 2 else { return nil }
        let rest = line.dropFirst(leadingSpaces)
        guard let first = rest.first else { return nil }
        if first == "-" || first == "*" || first == "+" {
            let after = rest.dropFirst()
            guard let sep = after.first, sep == " " || sep == "\t" else { return nil }
            return .unordered
        }
        let digits = rest.prefix(while: { $0.isASCII && $0.isNumber })
        guard !digits.isEmpty, digits.count <= 9, let number = Int(digits) else { return nil }
        let afterDigits = rest.dropFirst(digits.count)
        guard let marker = afterDigits.first, marker == "." || marker == ")" else { return nil }
        let afterMarker = afterDigits.dropFirst()
        guard let sep = afterMarker.first, sep == " " || sep == "\t" else { return nil }
        return .ordered(number)
    }

    static func partition(_ markdown: String, settleTail: Bool) -> [AppleStreamingMarkdownRenderBlock] {
        guard !markdown.isEmpty else { return [] }
        let lines = markdown.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        var completed: [String] = [], current = "", fenceMarker: Character? = nil, fenceLength = 0
        var containsList = false, pendingListBreak = false
        var lastOrderedNumber: Int? = nil
        for index in lines.indices {
            let line = lines[index], hasFollowingLine = index < lines.index(before: lines.endIndex)
            let trimmed = line.trimmingCharacters(in: .whitespaces)
            if fenceMarker == nil, !trimmed.isEmpty {
                let listMarker = startsList(trimmed, partial: !hasFollowingLine)
                let completeTopLevel = topLevelCompleteListMarker(line)
                if pendingListBreak, !listMarker, line.first != " ", line.first != "\t" {
                    completed.append(current); current = ""; containsList = false; lastOrderedNumber = nil
                } else if containsList,
                          let completeTopLevel,
                          !current.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    // Freeze each completed top-level list item into its own immutable
                    // partition so streaming a long list only parses the active tail item.
                    switch completeTopLevel {
                    case .unordered:
                        completed.append(current); current = ""; lastOrderedNumber = nil
                    case .ordered(let number):
                        if let previous = lastOrderedNumber, number > previous {
                            completed.append(current); current = ""
                        }
                        lastOrderedNumber = number
                    }
                } else if let completeTopLevel {
                    if case .ordered(let number) = completeTopLevel {
                        lastOrderedNumber = number
                    } else {
                        lastOrderedNumber = nil
                    }
                }
                pendingListBreak = false; containsList = containsList || listMarker
            }
            current += line; if hasFollowingLine { current += "\n" }
            let marker = trimmed.first.flatMap { $0 == "`" || $0 == "~" ? $0 : nil }
            let markerLength = marker.map { m in trimmed.prefix(while: { $0 == m }).count } ?? 0
            if markerLength >= 3 {
                if fenceMarker == nil { fenceMarker = marker; fenceLength = markerLength }
                else if marker == fenceMarker, markerLength >= fenceLength,
                        trimmed.dropFirst(markerLength).trimmingCharacters(in: .whitespaces).isEmpty {
                    fenceMarker = nil; fenceLength = 0
                }
            }
            guard fenceMarker == nil, trimmed.isEmpty, hasFollowingLine else { continue }
            if containsList { pendingListBreak = true }
            else if !current.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { completed.append(current); current = ""; lastOrderedNumber = nil }
        }
        var blocks = completed.enumerated().map { AppleStreamingMarkdownRenderBlock(ordinal: $0, markdown: $1, isMutableTail: false) }
        if !current.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            blocks.append(AppleStreamingMarkdownRenderBlock(ordinal: blocks.count, markdown: current, isMutableTail: !settleTail))
        }
        return blocks
    }
}

enum AppleStreamingMarkdownTailNormalizer {
    private struct OpenFence { let marker: Character; let count: Int }
    private struct InlineScanState {
        var openBacktickCount = 0; var openBacktickHasContent = false
        var strongStarOpen = false; var strongUnderOpen = false; var strikeOpen = false; var emStarOpen = false
    }
    static func stabilize(_ source: String) -> String {
        guard !source.isEmpty else { return source }
        let (openFence, lastClosedSplit) = scanFences(in: source)
        if let openFence { return closeOpenFence(in: source, fence: openFence.marker, count: openFence.count) }
        let prefix = String(source[..<lastClosedSplit]), activeTail = String(source[lastClosedSplit...])
        guard !activeTail.isEmpty else { return source }
        var tail = replaceIncompleteTailLink(in: activeTail)
        tail = stripIncompleteTrailingSyntax(in: tail)
        tail = closeOpenInlineSpans(in: tail)
        return prefix + tail
    }
    private static func scanFences(in source: String) -> (openFence: OpenFence?, lastClosedEnd: String.Index) {
        var openFence: OpenFence?
        var splitIndex = source.startIndex, lineStart = source.startIndex
        while lineStart < source.endIndex {
            let lineEnd = source[lineStart...].firstIndex(of: "\n") ?? source.endIndex
            let nextLineStart = lineEnd < source.endIndex ? source.index(after: lineEnd) : source.endIndex
            let trimmed = source[lineStart..<lineEnd].drop(while: { $0 == " " || $0 == "\t" })
            if let first = trimmed.first, first == "`" || first == "~" {
                let count = trimmed.prefix(while: { $0 == first }).count
                if count >= 3 {
                    if let current = openFence {
                        if first == current.marker, count >= current.count,
                           trimmed.dropFirst(count).allSatisfy({ $0 == " " || $0 == "\t" || $0 == "\r" }) {
                            openFence = nil; splitIndex = nextLineStart
                        }
                    } else { openFence = OpenFence(marker: first, count: count) }
                }
            }
            lineStart = nextLineStart
        }
        return (openFence, splitIndex)
    }
    private static func closeOpenFence(in source: String, fence: Character, count: Int) -> String {
        if let lastNewline = source.lastIndex(of: "\n") {
            let trimmed = source[source.index(after: lastNewline)...].drop(while: { $0 == " " || $0 == "\t" })
            if !trimmed.isEmpty, trimmed.count < count, trimmed.allSatisfy({ $0 == fence }) {
                return source + String(repeating: fence, count: count - trimmed.count)
            }
        }
        return source + (source.hasSuffix("\n") ? "" : "\n") + String(repeating: fence, count: count)
    }
    private static func replaceIncompleteTailLink(in source: String) -> String {
        var index = source.startIndex, openBackticks = 0
        while index < source.endIndex {
            let ch = source[index]
            if openBackticks == 0, ch == "\\" {
                let next = source.index(after: index)
                index = next < source.endIndex ? source.index(after: next) : source.endIndex; continue
            }
            if ch == "`" {
                let runEnd = source[index...].firstIndex(where: { $0 != "`" }) ?? source.endIndex
                let runCount = source.distance(from: index, to: runEnd)
                if openBackticks == 0 { openBackticks = runCount } else if runCount == openBackticks { openBackticks = 0 }
                index = runEnd; continue
            }
            if openBackticks == 0, ch == "[", let label = matchIncompleteTailLink(from: index, in: source) {
                var replaceStart = index
                if index > source.startIndex {
                    let prev = source.index(before: index)
                    if source[prev] == "!", !isEscaped(at: prev, in: source) { replaceStart = prev }
                }
                return String(source[..<replaceStart]) + label
            }
            index = source.index(after: index)
        }
        return source
    }
    private static func matchIncompleteTailLink(from openBracket: String.Index, in source: String) -> String? {
        var cursor = source.index(after: openBracket), bracketDepth = 1, closeBracket: String.Index?
        while cursor < source.endIndex {
            let ch = source[cursor]
            if ch == "\n" { return nil }
            if ch == "\\" {
                let next = source.index(after: cursor); cursor = next < source.endIndex ? source.index(after: next) : source.endIndex; continue
            }
            if ch == "[" { bracketDepth += 1 }
            else if ch == "]" { bracketDepth -= 1; if bracketDepth == 0 { closeBracket = cursor; break } }
            cursor = source.index(after: cursor)
        }
        guard let closeBracket else { return nil }
        let afterClose = source.index(after: closeBracket)
        guard afterClose < source.endIndex, source[afterClose] == "(" else { return nil }
        var parenDepth = 1, urlCursor = source.index(after: afterClose)
        while urlCursor < source.endIndex {
            let ch = source[urlCursor]
            if ch == "\n" { return nil }
            if ch == "\\" {
                let next = source.index(after: urlCursor); urlCursor = next < source.endIndex ? source.index(after: next) : source.endIndex; continue
            }
            if ch == "(" { parenDepth += 1 }
            else if ch == ")" { parenDepth -= 1; if parenDepth == 0 { return nil } }
            urlCursor = source.index(after: urlCursor)
        }
        return parenDepth > 0 ? String(source[source.index(after: openBracket)..<closeBracket]) : nil
    }
    private static func stripIncompleteTrailingSyntax(in source: String) -> String {
        var result = source
        while !result.isEmpty {
            if let stripped = stripTrailingIncompleteHeading(in: result) { result = stripped; continue }
            if let stripped = stripTrailingIncompleteListMarker(in: result) { result = stripped; continue }
            let state = scanInlineState(result)
            if state.openBacktickCount > 0, !state.openBacktickHasContent { result.removeLast(min(state.openBacktickCount, result.count)); continue }
            guard state.openBacktickCount == 0 else { break }
            if result.hasSuffix("``") {
                let start = result.index(result.endIndex, offsetBy: -2)
                if !isEscaped(at: start, in: result), start == result.startIndex || result[result.index(before: start)] != "`",
                   scanInlineState(String(result[..<start])).openBacktickCount == 0 {
                    result.removeLast(2); continue
                }
            }
            if let lastChar = result.last {
                let runCount = trailingUnescapedRunCount(of: lastChar, in: result)
                if runCount > 0 {
                    switch lastChar {
                    case "*":
                        if state.strongStarOpen, runCount >= 2 { result.removeLast(2); continue }
                        if state.emStarOpen || state.strongStarOpen { result.removeLast(1); continue }
                    case "_":
                        if state.strongUnderOpen, runCount >= 2 { result.removeLast(2); continue }
                        if state.strongUnderOpen { result.removeLast(1); continue }
                        if runCount == 1 {
                            let idx = result.index(before: result.endIndex)
                            if idx == result.startIndex || result[result.index(before: idx)].isWhitespace { result.removeLast(1); continue }
                        }
                    case "~":
                        if state.strikeOpen, runCount >= 2 { result.removeLast(2); continue }
                        if state.strikeOpen { result.removeLast(1); continue }
                    default: break
                    }
                }
            }
            break
        }
        return result
    }
    private static func stripTrailingIncompleteHeading(in source: String) -> String? {
        let lastNewline = source.lastIndex(of: "\n")
        let lineStart = lastNewline.map { source.index(after: $0) } ?? source.startIndex
        let stripFrom = lastNewline ?? source.startIndex
        let afterSpaces = source[lineStart...].drop(while: { $0 == " " || $0 == "\t" })
        let hashes = afterSpaces.prefix(while: { $0 == "#" })
        guard (1...6).contains(hashes.count), afterSpaces.dropFirst(hashes.count).allSatisfy({ $0 == " " || $0 == "\t" }) else { return nil }
        return String(source[..<stripFrom])
    }
    private static func stripTrailingIncompleteListMarker(in source: String) -> String? {
        let lastNewline = source.lastIndex(of: "\n")
        let lineStart = lastNewline.map { source.index(after: $0) } ?? source.startIndex
        let stripFrom = lastNewline ?? source.startIndex
        let afterSpaces = source[lineStart...].drop(while: { $0 == " " || $0 == "\t" })
        guard let first = afterSpaces.first else { return nil }
        if first == "-" || first == "*" || first == "+" {
            guard afterSpaces.dropFirst().allSatisfy({ $0 == " " || $0 == "\t" }) else { return nil }
            return String(source[..<stripFrom])
        }
        let digits = afterSpaces.prefix(while: { $0.isASCII && $0.isNumber })
        guard (1...9).contains(digits.count) else { return nil }
        let afterDigits = afterSpaces.dropFirst(digits.count)
        guard let punct = afterDigits.first, punct == "." || punct == ")",
              afterDigits.dropFirst().allSatisfy({ $0 == " " || $0 == "\t" }) else { return nil }
        return String(source[..<stripFrom])
    }
    private static func closeOpenInlineSpans(in source: String) -> String {
        guard !source.isEmpty else { return source }
        let state = scanInlineState(source)
        var suffix = ""
        if state.openBacktickCount > 0 { suffix += String(repeating: "`", count: state.openBacktickCount) }
        if state.emStarOpen { suffix += "*" }
        if state.strongStarOpen { suffix += "**" }
        if state.strongUnderOpen { suffix += "__" }
        if state.strikeOpen { suffix += "~~" }
        return source + suffix
    }
    private static func scanInlineState(_ source: String) -> InlineScanState {
        var state = InlineScanState(), index = source.startIndex, atLineStart = true
        while index < source.endIndex {
            let ch = source[index]
            if state.openBacktickCount == 0, ch == "\\" {
                let next = source.index(after: index); index = next < source.endIndex ? source.index(after: next) : source.endIndex
                atLineStart = false; continue
            }
            if ch == "`" {
                let runEnd = source[index...].firstIndex(where: { $0 != "`" }) ?? source.endIndex
                let runCount = source.distance(from: index, to: runEnd)
                atLineStart = false
                if state.openBacktickCount == 0 { state.openBacktickCount = runCount; state.openBacktickHasContent = false }
                else if runCount == state.openBacktickCount { state.openBacktickCount = 0; state.openBacktickHasContent = false }
                else { state.openBacktickHasContent = true }
                index = runEnd; continue
            }
            if state.openBacktickCount > 0 {
                state.openBacktickHasContent = true
                if ch == "\n" { atLineStart = true } else if ch != " " && ch != "\t" { atLineStart = false }
                index = source.index(after: index); continue
            }
            if ch == "\n" { atLineStart = true; index = source.index(after: index); continue }
            if atLineStart, ch == " " || ch == "\t" { index = source.index(after: index); continue }
            let next = source.index(after: index)
            if atLineStart, ch == "*", next < source.endIndex, source[next] == " " || source[next] == "\t" {
                atLineStart = false; index = next; continue
            }
            atLineStart = false
            switch ch {
            case "*":
                if next < source.endIndex, source[next] == "*" { state.strongStarOpen.toggle(); index = source.index(after: next) }
                else { state.emStarOpen.toggle(); index = next }
            case "_":
                if next < source.endIndex, source[next] == "_" { state.strongUnderOpen.toggle(); index = source.index(after: next) }
                else { index = next }
            case "~":
                if next < source.endIndex, source[next] == "~" { state.strikeOpen.toggle(); index = source.index(after: next) }
                else { index = next }
            default: index = next
            }
        }
        return state
    }
    private static func trailingUnescapedRunCount(of character: Character, in source: String) -> Int {
        var cursor = source.endIndex, count = 0
        while cursor > source.startIndex {
            let prev = source.index(before: cursor)
            guard source[prev] == character, !isEscaped(at: prev, in: source) else { break }
            count += 1; cursor = prev
        }
        return count
    }
    private static func isEscaped(at index: String.Index, in source: String) -> Bool {
        var slashCount = 0, cursor = index
        while cursor > source.startIndex {
            let prev = source.index(before: cursor)
            guard source[prev] == "\\" else { break }
            slashCount += 1; cursor = prev
        }
        return !slashCount.isMultiple(of: 2)
    }
}

struct AppleMarkdownRenderSnapshot: Equatable { let content: String; let isStreaming: Bool }

@MainActor
final class AppleMarkdownPresentationScheduler: ObservableObject {
    @Published private(set) var snapshot: AppleMarkdownRenderSnapshot
    @Published private(set) var needsFrameTick = false
    private(set) var buffer = AppleStreamingMarkdownBuffer()
    private(set) var initialBlockCount = 0
    private(set) var hasStreamed = false

    // Adaptive display-synced pacer: decouples bursty network arrival from
    // smooth 60/120Hz frame-aligned character reveal.
    private var authoritativeContent: String
    private var authoritativeStreaming: Bool
    private var displayedText: String
    private var displayedCount: Int
    private var authoritativeCount: Int
    private var fractionalCarry: Double = 0
    private var lastTickDate: Date?

    init(_ snapshot: AppleMarkdownRenderSnapshot) {
        self.snapshot = snapshot
        self.authoritativeContent = snapshot.content
        self.authoritativeStreaming = snapshot.isStreaming
        self.displayedText = snapshot.content
        let initialCount = snapshot.content.count
        self.displayedCount = initialCount
        self.authoritativeCount = initialCount
        if snapshot.isStreaming { buffer.receive(snapshot.content, isStreaming: true) }
        initialBlockCount = buffer.renderBlocks(settleTail: false).count
        hasStreamed = snapshot.isStreaming
    }

    private func commitVisible(_ visibleContent: String, isStreaming: Bool) {
        let next = AppleMarkdownRenderSnapshot(content: visibleContent, isStreaming: isStreaming)
        let pendingTick = authoritativeStreaming && displayedCount < authoritativeCount
        guard next != snapshot || pendingTick != needsFrameTick else { return }
        var transaction = Transaction(animation: nil); transaction.disablesAnimations = true
        withTransaction(transaction) {
            if next.isStreaming {
                self.buffer.receive(next.content, isStreaming: true)
            } else if self.hasStreamed {
                // Seal the existing streaming partitions in place so settling never
                // tears down the document tree or shifts vertical spacing.
                self.buffer.finish(with: next.content)
            } else {
                self.buffer = AppleStreamingMarkdownBuffer()
            }
            self.hasStreamed = self.hasStreamed || next.isStreaming
            self.snapshot = next
            self.needsFrameTick = pendingTick
        }
    }

    private func advanceDisplayed(by step: Int) {
        guard step > 0, displayedCount < authoritativeCount else { return }
        let remaining = authoritativeCount - displayedCount
        let clampedStep = min(step, remaining)
        if clampedStep == remaining {
            displayedText = authoritativeContent
            displayedCount = authoritativeCount
            return
        }
        // O(1) seek into contiguous UTF-8 backing storage + O(step) grapheme advance.
        let utf8Offset = displayedText.utf8.count
        if utf8Offset <= authoritativeContent.utf8.count {
            let start = authoritativeContent.utf8.index(authoritativeContent.startIndex, offsetBy: utf8Offset)
            var cursor = start
            var moved = 0
            while moved < clampedStep, cursor < authoritativeContent.endIndex {
                cursor = authoritativeContent.index(after: cursor)
                moved += 1
            }
            displayedText.append(contentsOf: authoritativeContent[start..<cursor])
            displayedCount += moved
        } else {
            displayedText = authoritativeContent
            displayedCount = authoritativeCount
        }
    }

    func submit(_ next: AppleMarkdownRenderSnapshot, at now: Date = Date()) {
        if !next.isStreaming {
            authoritativeContent = next.content
            authoritativeCount = next.content.count
            authoritativeStreaming = false
            displayedText = next.content
            displayedCount = authoritativeCount
            fractionalCarry = 0
            lastTickDate = nil
            commitVisible(next.content, isStreaming: false)
            return
        }

        authoritativeStreaming = true
        let wasIdle = !needsFrameTick

        if next.content == authoritativeContent {
            if !snapshot.isStreaming {
                commitVisible(displayedText, isStreaming: true)
            }
            return
        }

        // Fast-path monotonic append check using UTF-8 prefix comparison.
        if next.content.utf8.count >= displayedText.utf8.count,
           next.content.hasPrefix(displayedText) {
            let added = next.content.count - authoritativeCount
            authoritativeContent = next.content
            authoritativeCount = added > 0 ? authoritativeCount + added : next.content.count
        } else {
            // Non-monotonic replacement (e.g. StreamReset or upstream edit).
            authoritativeContent = next.content
            authoritativeCount = next.content.count
            displayedText = ""
            displayedCount = 0
            fractionalCarry = 0
        }

        let backlog = authoritativeCount - displayedCount
        guard backlog > 0 else {
            commitVisible(displayedText, isStreaming: true)
            return
        }

        if displayedCount == 0 {
            // Zero-latency first-token reveal: show initial 1-2 graphemes immediately,
            // then let the display-linked cursor glide through the rest of the burst.
            advanceDisplayed(by: min(2, backlog))
            lastTickDate = now
            fractionalCarry = 0
            commitVisible(displayedText, isStreaming: true)
        } else if wasIdle {
            // Waking from an idle pause between network chunks: immediately step 1-2
            // characters if enough time elapsed, and arm the native display link.
            let elapsedSinceLast = lastTickDate.map { now.timeIntervalSince($0) } ?? 1.0
            if elapsedSinceLast >= 0.012 {
                let immediateStep = min(backlog, max(1, Int(floor(Double(backlog) * 0.12))))
                advanceDisplayed(by: min(immediateStep, 3))
            }
            lastTickDate = now
            fractionalCarry = 0
            commitVisible(displayedText, isStreaming: true)
        } else if !needsFrameTick {
            lastTickDate = now
            commitVisible(displayedText, isStreaming: true)
        }
    }

    func tick(at now: Date) {
        guard authoritativeStreaming else {
            if needsFrameTick { needsFrameTick = false }
            return
        }
        let backlog = authoritativeCount - displayedCount
        guard backlog > 0 else {
            fractionalCarry = 0
            lastTickDate = now
            if needsFrameTick { needsFrameTick = false }
            return
        }
        let rawDelta = lastTickDate.map { now.timeIntervalSince($0) } ?? (1.0 / 60.0)
        // On iOS, commit SwiftUI streaming snapshots at ~30Hz (~33ms) so ProMotion 120Hz
        // displays don't execute 120 full SwiftUI/TextKit layout passes per second while the
        // native CADisplayLink ink fade still glides at full 60/120Hz inside UITextView.
        #if os(iOS)
        let minCommitInterval: TimeInterval = 0.032
        #else
        let minCommitInterval: TimeInterval = 0.001
        #endif
        guard rawDelta >= minCommitInterval else { return }
        let dt = min(0.064, max(0.004, rawDelta))
        lastTickDate = now

        // Adaptive velocity curve (ChatGPT-style liquid glide):
        // - Gentle 60 chars/sec floor when backlog is small (1 char @ 60Hz, smooth on 120Hz)
        // - Proportional catch-up (backlog * 7.5 chars/sec) so bursty 40-200 char SSE
        //   chunks stream smoothly over ~130ms without single-frame dumps or falling behind.
        let charsPerSecond = max(60.0, Double(backlog) * 7.5)
        let exactStep = charsPerSecond * dt + fractionalCarry
        let step = min(backlog, Int(floor(exactStep)))
        fractionalCarry = exactStep - Double(step)

        if step > 0 {
            advanceDisplayed(by: step)
            commitVisible(displayedText, isStreaming: true)
        }
    }

    func cancel() {
        authoritativeStreaming = false
        fractionalCarry = 0
        lastTickDate = nil
        if needsFrameTick { needsFrameTick = false }
    }
}

nonisolated enum AppleStreamingRevealTiming {
    static let duration: TimeInterval = 0.20
    static let completionDuration: TimeInterval = 0.08
    #if os(iOS)
    static let maximumAnimatedCharacters = 96
    static let glyphsPerDraw = 4
    #else
    static let maximumAnimatedCharacters = 192
    static let glyphsPerDraw = 1
    #endif
    static let initialOpacity: Double = 0.18
    static func remaining(elapsed: TimeInterval, position: Double, completionElapsed: TimeInterval? = nil, precedingElapsed: TimeInterval? = nil) -> Double {
        _ = precedingElapsed
        if elapsed >= duration || (completionElapsed ?? 0) >= completionDuration { return 0 }
        let effectiveElapsed = if let completionElapsed {
            max(0, elapsed - completionElapsed) +
                max(0, duration - max(0, elapsed - completionElapsed)) * min(1, max(0, completionElapsed) / completionDuration)
        } else { elapsed }
        let progress = min(1, max(0, effectiveElapsed / duration))
        let localProgress = min(1, max(0, (progress - position * 0.28) / 0.72))
        let remaining = 1 - localProgress
        return remaining * remaining
    }
}

struct AppleInlineAppendRevealState {
    struct Segment { let id: UUID; let range: Range<Int>; let startedAt: Date }
    private(set) var text: String
    private var characterCount: Int
    var segments: [Segment]
    var hasStreamed: Bool
    var completedAt: Date?
    init(text: String, streaming: Bool, visiblePrefixCount: Int = 0, at now: Date) {
        self.text = text; hasStreamed = streaming
        let count = text.count
        characterCount = count
        let start = min(count, max(0, visiblePrefixCount))
        let boundedStart = max(start, count - AppleStreamingRevealTiming.maximumAnimatedCharacters)
        segments = streaming && boundedStart < count ? [Segment(id: UUID(), range: boundedStart..<count, startedAt: now)] : []
    }
    func updating(text newText: String, streaming: Bool, at now: Date) -> Self {
        var result = self
        result.hasStreamed = hasStreamed || streaming
        result.segments.removeAll { now.timeIntervalSince($0.startedAt) >= AppleStreamingRevealTiming.duration }
        if streaming { result.completedAt = nil }
        else if result.hasStreamed && result.completedAt == nil { result.completedAt = now }
        if let completed = result.completedAt, now.timeIntervalSince(completed) >= AppleStreamingRevealTiming.completionDuration { result.segments = [] }
        switch AuthoritativeTextReconciliation.reconcile(authoritative: newText, accepted: text) {
        case .unchanged: return result
        case .replace:
            var oldIdx = text.startIndex
            var newIdx = newText.startIndex
            var commonCount = 0
            while oldIdx < text.endIndex && newIdx < newText.endIndex && text[oldIdx] == newText[newIdx] {
                oldIdx = text.index(after: oldIdx)
                newIdx = newText.index(after: newIdx)
                commonCount += 1
            }
            let nextCount = newText.count
            if result.hasStreamed && commonCount >= max(0, characterCount - 16) && nextCount > commonCount {
                result.text = newText
                result.characterCount = nextCount
                result.segments = result.segments.compactMap { seg in
                    guard seg.range.lowerBound < commonCount else { return nil }
                    let clampedUpper = min(seg.range.upperBound, commonCount)
                    return clampedUpper > seg.range.lowerBound
                        ? Segment(id: seg.id, range: seg.range.lowerBound..<clampedUpper, startedAt: seg.startedAt)
                        : nil
                }
                result.segments.append(.init(id: UUID(), range: commonCount..<nextCount, startedAt: now))
                let floor = max(0, nextCount - AppleStreamingRevealTiming.maximumAnimatedCharacters)
                result.segments = result.segments.suffix(128).compactMap { seg in
                    seg.range.upperBound > floor ? Segment(id: seg.id, range: max(floor, seg.range.lowerBound)..<seg.range.upperBound, startedAt: seg.startedAt) : nil
                }
                return result
            }
            result.text = newText
            result.characterCount = nextCount
            result.segments = []
            return result
        case .append(let suffix):
            result.text = newText
            result.characterCount += suffix.count
        }
        if result.hasStreamed {
            result.segments.append(.init(id: UUID(), range: characterCount..<result.characterCount, startedAt: now))
            let floor = max(0, result.characterCount - AppleStreamingRevealTiming.maximumAnimatedCharacters)
            result.segments = result.segments.suffix(128).compactMap { seg in
                seg.range.upperBound > floor ? Segment(id: seg.id, range: max(floor, seg.range.lowerBound)..<seg.range.upperBound, startedAt: seg.startedAt) : nil
            }
        }
        return result
    }
}

struct ApplePhraseRevealAttribute: TextAttribute { let id: UUID }

private struct ApplePhraseTextRenderer: TextRenderer {
    struct Timing {
        let start: Date
        let previous: Date?
    }
    let now: Date
    let timings: [UUID: Timing]
    let completedAt: Date?

    static func timings(for segments: [AppleInlineAppendRevealState.Segment]) -> [UUID: Timing] {
        var timings = [UUID: Timing](minimumCapacity: segments.count)
        var previous: Date?
        for segment in segments {
            timings[segment.id] = Timing(start: segment.startedAt, previous: previous)
            previous = segment.startedAt
        }
        return timings
    }

    func draw(layout: Text.Layout, in context: inout GraphicsContext) {
        let completion = completedAt.map { now.timeIntervalSince($0) }
        var totals = [UUID: Int](minimumCapacity: timings.count)
        var offsets = [UUID: Int](minimumCapacity: timings.count)
        var firstAnimatedLine = Int.max
        // Count actual glyphs (which can span multiple Characters or lines).
        // Old lines can then be drawn whole, without a second scan of their runs.
        for (index, line) in layout.enumerated() {
            for run in line {
                guard let mark = run[ApplePhraseRevealAttribute.self], let timing = timings[mark.id],
                      now.timeIntervalSince(timing.start) < AppleStreamingRevealTiming.duration else { continue }
                totals[mark.id, default: 0] += run.count
                firstAnimatedLine = min(firstAnimatedLine, index)
            }
        }
        for (lineIndex, line) in layout.enumerated() {
            if lineIndex < firstAnimatedLine { context.draw(line); continue }
            for run in line {
                if let mark = run[ApplePhraseRevealAttribute.self], let count = totals[mark.id], let timing = timings[mark.id] {
                    let elapsed = now.timeIntervalSince(timing.start)
                    let previous = timing.previous.map { now.timeIntervalSince($0) }
                    let denominator = Double(max(1, count - 1))
                    var offset = offsets[mark.id, default: 0]
                    for index in stride(from: run.startIndex, to: run.endIndex, by: AppleStreamingRevealTiming.glyphsPerDraw) {
                        let glyphs = run[index..<min(run.endIndex, index + AppleStreamingRevealTiming.glyphsPerDraw)]
                        let remaining = AppleStreamingRevealTiming.remaining(
                            elapsed: elapsed, position: Double(offset) / denominator,
                            completionElapsed: completion, precedingElapsed: previous)
                        var ink = context
                        ink.opacity *= 1 - (1 - AppleStreamingRevealTiming.initialOpacity) * remaining
                        ink.draw(glyphs)
                        offset += glyphs.count
                    }
                    offsets[mark.id] = offset
                } else { context.draw(run) }
            }
        }
    }
}

struct AppleStreamingInlineText: View {
    private struct Update: Hashable { let text: String; let streaming: Bool }
    let renderedText: String; let streaming: Bool; let visiblePrefixCount: Int
    let render: ([AppleInlineAppendRevealState.Segment]) -> Text
    @State private var reveal: AppleInlineAppendRevealState
    @State private var settleTask: Task<Void, Never>?

    init(renderedText: String, streaming: Bool, visiblePrefixCount: Int = 0, render: @escaping ([AppleInlineAppendRevealState.Segment]) -> Text) {
        self.renderedText = renderedText; self.streaming = streaming; self.visiblePrefixCount = visiblePrefixCount; self.render = render
        _reveal = State(initialValue: AppleInlineAppendRevealState(
            text: renderedText, streaming: streaming, visiblePrefixCount: visiblePrefixCount, at: Date()))
    }

    var body: some View {
        // Pure body evaluation: never mint fresh UUIDs or timestamps during layout.
        // Only apply active segments whose character ranges still fit `renderedText`.
        let maxCount = renderedText.count
        let segments: [AppleInlineAppendRevealState.Segment] = reveal.segments.compactMap { seg in
            guard seg.range.lowerBound < maxCount else { return nil }
            let upper = min(seg.range.upperBound, maxCount)
            return upper > seg.range.lowerBound
                ? AppleInlineAppendRevealState.Segment(id: seg.id, range: seg.range.lowerBound..<upper, startedAt: seg.startedAt)
                : nil
        }
        let timings = ApplePhraseTextRenderer.timings(for: segments)
        let text = render(segments)
        // Keep the TextRenderer branch mounted throughout active streaming so brief
        // network pauses never swap CoreText rendering paths and cause subpixel flicker.
        // TimelineView still pauses when `timings.isEmpty`, costing 0% CPU while idle.
        let keepRendererMounted = streaming || !timings.isEmpty
        return TimelineView(.animation(paused: timings.isEmpty)) { timeline in
            if #available(iOS 18.0, macOS 15.0, *), keepRendererMounted {
                text.textRenderer(ApplePhraseTextRenderer(now: timeline.date, timings: timings, completedAt: reveal.completedAt))
                    .textSelection(.disabled)
            } else { text }
        }
        .transaction { $0.animation = nil }
        .onChange(of: Update(text: renderedText, streaming: streaming), initial: true) { _, next in
            let now = Date()
            if reveal.text != next.text || (next.streaming != (reveal.completedAt == nil) && reveal.hasStreamed) {
                reveal = reveal.updating(text: next.text, streaming: next.streaming, at: now)
            }
            settleTask?.cancel()
            guard let latest = reveal.segments.last?.startedAt else {
                settleTask = nil
                return
            }
            let deadline = min(
                latest.addingTimeInterval(AppleStreamingRevealTiming.duration),
                reveal.completedAt?.addingTimeInterval(AppleStreamingRevealTiming.completionDuration) ?? .distantFuture
            )
            let delay = max(0, deadline.timeIntervalSinceNow)
            settleTask = Task { @MainActor in
                do { try await Task.sleep(for: .seconds(delay + 0.01)) } catch { return }
                guard !Task.isCancelled else { return }
                reveal.segments = []
            }
        }
        .onDisappear { settleTask?.cancel(); settleTask = nil }
    }
}

enum AppleStreamingRevealMode { case inactive, appendOnly, newBlock, settling }

private struct AppleStreamingRevealActiveKey: EnvironmentKey { static let defaultValue = AppleStreamingRevealMode.inactive }
extension EnvironmentValues {
    var appleStreamingRevealMode: AppleStreamingRevealMode {
        get { self[AppleStreamingRevealActiveKey.self] }
        set { self[AppleStreamingRevealActiveKey.self] = newValue }
    }
}

// MARK: - Shared Display Normalization, Math Tokenization, Code Block, Mermaid & Table Helpers

nonisolated enum AppleMarkdownDisplayNormalizer {
    private static let htmlBreakRegex = try! NSRegularExpression(pattern: #"<br\s*/?>"#, options: [.caseInsensitive])
    static func replaceHTMLBreaks(_ source: String) -> String {
        guard source.contains("<") else { return source }
        if !source.contains("`") {
            return htmlBreakRegex.stringByReplacingMatches(in: source, options: [], range: NSRange(source.startIndex..., in: source), withTemplate: "\n")
        }
        var result = ""; result.reserveCapacity(source.count)
        var index = source.startIndex, codeFence = 0
        while index < source.endIndex {
            let tail = source[index...]
            if tail.first == "`" {
                let run = tail.prefix { $0 == "`" }
                if codeFence == 0 { codeFence = run.count } else if codeFence == run.count { codeFence = 0 }
                result += run; index = source.index(index, offsetBy: run.count); continue
            }
            if codeFence == 0, tail.first == "<", let match = tail.range(of: #"^<br\s*/?>"#, options: [.regularExpression, .caseInsensitive]) {
                result += "\n"; index = match.upperBound
            } else { result.append(source[index]); index = source.index(after: index) }
        }
        return result
    }
    static func preservingSoftLineBreaks(in markdown: String, normalizeHTMLBreaks: Bool = true) -> String {
        let source = normalizeHTMLBreaks ? replaceHTMLBreaks(markdown) : markdown
        let lines = source.split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        guard lines.count > 1 else { return source }
        var output = ""; output.reserveCapacity(source.count + lines.count * 2)
        var inFence = false
        for index in lines.indices {
            let line = lines[index], trimmed = line.trimmingCharacters(in: .whitespaces)
            output += line
            guard index < lines.index(before: lines.endIndex) else { continue }
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") { inFence.toggle(); output += "\n"; continue }
            let nextTrimmed = lines[lines.index(after: index)].trimmingCharacters(in: .whitespaces)
            let preserve = !inFence && !trimmed.isEmpty && !nextTrimmed.isEmpty && !line.hasSuffix("  ") && !line.hasSuffix("\\")
            output += preserve ? "  \n" : "\n"
        }
        return output
    }
}

nonisolated enum AppleMarkdownMath {
    enum Segment: Equatable { case text(String); case math(source: String, display: Bool, original: String) }
    static func segments(_ source: String) -> [Segment] {
        var result: [Segment] = [], plain = "", index = source.startIndex, codeFence = 0
        let delimiters = [("$$", "$$", true), ("\\[", "\\]", true), ("\\(", "\\)", false), ("$", "$", false)]
        while index < source.endIndex {
            let tail = source[index...]
            if tail.first == "`" {
                let run = tail.prefix { $0 == "`" }
                if codeFence == 0 { codeFence = run.count } else if codeFence == run.count { codeFence = 0 }
                plain += run; index = source.index(index, offsetBy: run.count); continue
            }
            if codeFence == 0, let (open, close, display) = delimiters.first(where: { tail.hasPrefix($0.0) }) {
                let start = source.index(index, offsetBy: open.count)
                if open == "$" {
                    if isValidOpeningSingleDollar(at: index, in: source), let endLower = closingSingleDollar(in: source, from: start) {
                        let body = String(source[start..<endLower])
                        if !body.isEmpty, body.count <= 8192, !isLikelyCurrencySpan(body) {
                            if !plain.isEmpty { result.append(.text(plain)); plain = "" }
                            let endUpper = source.index(after: endLower)
                            result.append(.math(source: body, display: false, original: String(source[index..<endUpper])))
                            index = endUpper; continue
                        }
                    }
                } else if let end = source.range(of: close, range: start..<source.endIndex) {
                    let body = String(source[start..<end.lowerBound])
                    if !body.isEmpty, body.count <= 8192 {
                        if !plain.isEmpty { result.append(.text(plain)); plain = "" }
                        result.append(.math(source: body, display: display, original: String(source[index..<end.upperBound])))
                        index = end.upperBound; continue
                    }
                }
            }
            let character = source[index]; plain.append(character); index = source.index(after: index)
            if character == "\\", index < source.endIndex { plain.append(source[index]); index = source.index(after: index) }
        }
        if !plain.isEmpty { result.append(.text(plain)) }
        return result
    }
    static func lineBreaks(_ source: String) -> String { AppleMarkdownDisplayNormalizer.replaceHTMLBreaks(source) }
    private static func isValidOpeningSingleDollar(at index: String.Index, in text: String) -> Bool {
        guard !isEscaped(index, in: text) else { return false }
        let after = text.index(after: index)
        guard after < text.endIndex, text[after] != "$" else { return false }
        if index > text.startIndex {
            let before = text[text.index(before: index)]
            if before == "$" || isASCIIDigit(before) { return false }
        }
        return !text[after].isWhitespace
    }
    private static func closingSingleDollar(in text: String, from start: String.Index) -> String.Index? {
        var index = start
        while index < text.endIndex {
            let ch = text[index]
            if ch == "\n" { return nil }
            if ch == "$", !isEscaped(index, in: text) {
                guard index > start else { return nil }
                let after = text.index(after: index)
                if (after < text.endIndex && (text[after] == "$" || isASCIIDigit(text[after]))) || text[text.index(before: index)].isWhitespace { return nil }
                return index
            }
            index = text.index(after: index)
        }
        return nil
    }
    private static func isLikelyCurrencySpan(_ body: String) -> Bool {
        guard let first = body.first, isASCIIDigit(first), !body.contains("\\") else { return false }
        return body.unicodeScalars.contains(where: isCJKScalar)
            || body.contains("~") || body.contains("–") || body.contains("—") || body.contains("/月") || body.contains("/年")
    }
    private static func isEscaped(_ index: String.Index, in text: String) -> Bool {
        var backslashes = 0, cursor = index
        while cursor > text.startIndex {
            cursor = text.index(before: cursor)
            if text[cursor] == "\\" { backslashes += 1 } else { break }
        }
        return backslashes % 2 == 1
    }
    private static func isASCIIDigit(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first, character.unicodeScalars.count == 1 else { return false }
        return scalar.value >= 0x30 && scalar.value <= 0x39
    }
    private static func isCJKScalar(_ scalar: UnicodeScalar) -> Bool {
        switch scalar.value {
        case 0x2E80...0x2EFF, 0x3000...0x303F, 0x3040...0x309F, 0x30A0...0x30FF, 0x31F0...0x31FF,
             0x3400...0x4DBF, 0x4E00...0x9FFF, 0xAC00...0xD7AF, 0xF900...0xFAFF, 0xFF00...0xFFEF, 0x20000...0x2FA1F: return true
        default: return false
        }
    }
}

/// A missing alignment and an explicit left alignment render alike but must
/// round-trip to distinct Markdown delimiters when a table is copied.
nonisolated enum AppleMarkdownColumnAlignment: String, Sendable {
    case unspecified = "---"
    case leading = ":---"
    case center = ":---:"
    case trailing = "---:"

    var frameAlignment: Alignment {
        switch self {
        case .unspecified, .leading: .leading
        case .center: .center
        case .trailing: .trailing
        }
    }

    var textAlignment: SwiftUI.TextAlignment {
        switch self {
        case .unspecified, .leading: .leading
        case .center: .center
        case .trailing: .trailing
        }
    }
}

nonisolated struct AppleMarkdownTable: Equatable, Sendable {
    let headers: [String]
    let alignments: [AppleMarkdownColumnAlignment]
    let rows: [[String]]

    func alignment(at column: Int) -> AppleMarkdownColumnAlignment {
        alignments.indices.contains(column) ? alignments[column] : .unspecified
    }

    // Only the header is immutable as a model appends rows. Re-reading every
    // cell here shifts earlier columns and makes a streamed table quadratic.
    func columnWidths(em: CGFloat, padding: CGFloat, limit: CGFloat, measure: (String) -> CGFloat) -> [CGFloat] {
        headers.indices.map { index in
            let header = headers[index]
            let minimum: CGFloat
            switch alignment(at: index) {
            case .center, .trailing: minimum = 3 * em
            case .leading, .unspecified: minimum = 5 * em
            }
            let width = header.utf8.dropFirst(256).isEmpty ? measure(header) : limit
            return ceil(min(max(minimum, width), limit) + 2 * padding)
        }
    }

    var markdownSource: String {
        func escapeCell(_ text: String) -> String {
            text.replacingOccurrences(of: "\n", with: "<br>").replacingOccurrences(of: "|", with: "\\|").trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let head = "| " + headers.map(escapeCell).joined(separator: " | ") + " |"
        let sep = "| " + headers.indices.map { alignment(at: $0).rawValue }.joined(separator: " | ") + " |"
        let body = rows.map { row in "| " + headers.indices.map { escapeCell(row.indices.contains($0) ? row[$0] : "") }.joined(separator: " | ") + " |" }
        return ([head, sep] + body).joined(separator: "\n")
    }
    static func normalizedRow(_ cells: [String], columnCount: Int) -> [String] {
        if cells.count == columnCount { return cells }
        return cells.count > columnCount ? Array(cells.prefix(columnCount)) : cells + Array(repeating: "", count: columnCount - cells.count)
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
    let language: String?; let source: String; let copyLabel: String; let copiedLabel: String; let cornerRadius: CGFloat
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
        let shape = RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Text(badgeText).font(.system(size: 10.5, weight: .semibold, design: .rounded)).tracking(0.5)
                    .foregroundStyle(.secondary).padding(.horizontal, 7).padding(.vertical, 3)
                    .background(Color.primary.opacity(0.06), in: Capsule())
                Spacer(minLength: 8)
                Button { copySource() } label: {
                    Image(systemName: copied ? "checkmark" : "doc.on.doc")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(copied ? Color.green : (colorScheme == .dark ? Color.white.opacity(0.82) : Color.black.opacity(0.70)))
                        .contentTransition(.symbolEffect(.replace))
                        #if os(iOS)
                        .frame(minWidth: 44, minHeight: 44)
                        #else
                        .frame(width: 28, height: 28)
                        #endif
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .disabled(source.isEmpty)
                .accessibilityLabel(copied ? copiedLabel : copyLabel)
                #if os(macOS)
                .help(copied ? copiedLabel : copyLabel)
                #endif
            }
            .padding(.horizontal, 12).padding(.vertical, 3).frame(minHeight: 36).background(Color.primary.opacity(0.04))
            Rectangle().fill(Color.primary.opacity(0.08)).frame(height: 0.5)
            ScrollView(.horizontal, showsIndicators: true) { codeContent() }
        }
        .background(shape.fill(Color.primary.opacity(colorScheme == .dark ? 0.06 : 0.035)))
        .clipShape(shape)
        .overlay(shape.strokeBorder(Color.primary.opacity(0.10), lineWidth: 0.75))
        .onDisappear { copyResetTask?.cancel(); copied = false }
        .onChange(of: source) { _, _ in copyResetTask?.cancel(); copied = false }
        .alert(String(localized: "Nola could not update the clipboard."), isPresented: $copyFailed) { Button("OK", role: .cancel) {} }
    }
    private func copySource() {
        guard !source.isEmpty else { return }
        guard AppleMarkdownClipboard.copy(source) else { copied = false; copyFailed = true; return }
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
    let source: String; var isStreaming = false
    @ViewBuilder let fallback: () -> FallbackContent
    var body: some View {
        if isStreaming {
            Label { Text("Preparing diagram…", tableName: "Chat") } icon: { Image(systemName: "point.3.connected.trianglepath.dotted") }
                .font(.callout).foregroundStyle(.secondary).frame(maxWidth: .infinity, minHeight: 190)
                .accessibilityIdentifier("chat.diagram.preparing")
        } else if source.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { fallback() }
        else { AppleMermaidV11DiagramView(source: source) }
    }
}

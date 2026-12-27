// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Inline and block LaTeX/Math parsing, flow layout, and SwiftMath + CJK rendering for ChatBubble.
//
import SwiftUI
import UIKit
import SwiftMath

enum ChatMarkdownInlineToken: Equatable {
    case text(String)
    case math(String)

    var isPlainText: Bool {
        if case .text = self { return true }
        return false
    }
}

enum ChatMarkdownInlineMathParser {
    static func parse(_ text: String) -> [ChatMarkdownInlineToken] {
        guard text.contains("$") || text.contains("\\(") else {
            return [.text(text)]
        }

        var tokens: [ChatMarkdownInlineToken] = []
        var scan = text.startIndex
        var textStart = text.startIndex
        var foundMath = false

        func appendText(upTo index: String.Index) {
            guard textStart < index else { return }
            tokens.append(.text(String(text[textStart..<index])))
        }

        while scan < text.endIndex {
            // Skip inline code spans (`...`) so literal `$` inside code is never parsed as math.
            if text[scan] == "`", !isEscaped(scan, in: text) {
                var ticksEnd = scan
                while ticksEnd < text.endIndex, text[ticksEnd] == "`" {
                    ticksEnd = text.index(after: ticksEnd)
                }
                let delimiter = String(text[scan..<ticksEnd])
                if let closingRange = text[ticksEnd...].range(of: delimiter) {
                    scan = closingRange.upperBound
                    continue
                }
                scan = ticksEnd
                continue
            }

            if text[scan] == "$", isValidOpeningSingleDollar(at: scan, in: text) {
                let start = text.index(after: scan)
                if let close = closingSingleDollar(in: text, from: start) {
                    let body = String(text[start..<close]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !body.isEmpty {
                        appendText(upTo: scan)
                        tokens.append(.math(body))
                        foundMath = true
                        scan = text.index(after: close)
                        textStart = scan
                        continue
                    }
                }
            }

            if text[scan...].starts(with: "\\("), !isEscaped(scan, in: text) {
                let start = text.index(scan, offsetBy: 2)
                if let close = text[start...].range(of: "\\)")?.lowerBound {
                    let body = String(text[start..<close]).trimmingCharacters(in: .whitespacesAndNewlines)
                    if !body.isEmpty {
                        appendText(upTo: scan)
                        tokens.append(.math(body))
                        foundMath = true
                        scan = text.index(close, offsetBy: 2)
                        textStart = scan
                        continue
                    }
                }
            }

            scan = text.index(after: scan)
        }

        guard foundMath else {
            return [.text(text)]
        }

        if textStart < text.endIndex {
            tokens.append(.text(String(text[textStart...])))
        }

        return tokens.isEmpty ? [.text(text)] : splitPlainTextTokens(tokens)
    }

    static func splitPlainTextTokens(_ tokens: [ChatMarkdownInlineToken]) -> [ChatMarkdownInlineToken] {
        tokens.flatMap { token -> [ChatMarkdownInlineToken] in
            guard case .text(let value) = token else { return [token] }
            var parts: [ChatMarkdownInlineToken] = []
            var current = ""
            var index = value.startIndex

            func flushCurrent() {
                guard !current.isEmpty else { return }
                parts.append(.text(current))
                current = ""
            }

            while index < value.endIndex {
                let character = value[index]
                let nextIndex = value.index(after: index)

                // Keep short inline code spans (`...`) and bold spans (**...**) intact for markdown rendering.
                if character == "`", let close = value[nextIndex...].firstIndex(of: "`") {
                    flushCurrent()
                    let end = value.index(after: close)
                    parts.append(.text(String(value[index..<end])))
                    index = end
                    continue
                }
                if value[index...].starts(with: "**"),
                   let afterOpen = value.index(index, offsetBy: 2, limitedBy: value.endIndex),
                   let closeRange = value[afterOpen...].range(of: "**") {
                    flushCurrent()
                    parts.append(.text(String(value[index..<closeRange.upperBound])))
                    index = closeRange.upperBound
                    continue
                }

                current.append(character)
                let nextCharacter = nextIndex < value.endIndex ? value[nextIndex] : nil

                if character.isWhitespace {
                    flushCurrent()
                } else if isOpeningPunctuation(character) {
                    // Keep opening brackets/quotes attached to the following character.
                } else if isCJKBreakable(character) || isClosingPunctuation(character) {
                    if let nextCharacter, isClosingPunctuation(nextCharacter) {
                        // Keep consecutive closing punctuation attached to this character.
                    } else {
                        flushCurrent()
                    }
                } else if let nextCharacter, isCJKScalar(nextCharacter) || isOpeningPunctuation(nextCharacter) {
                    flushCurrent()
                }

                index = nextIndex
            }
            flushCurrent()
            return parts
        }
    }

    private static func isValidOpeningSingleDollar(at index: String.Index, in text: String) -> Bool {
        guard !isEscaped(index, in: text) else { return false }
        let after = text.index(after: index)
        guard after < text.endIndex else { return false }
        // Reject `$$` (display math / empty dollar pair).
        if text[after] == "$" { return false }
        if index > text.startIndex {
            let before = text[text.index(before: index)]
            if before == "$" { return false }
            // Reject postfix currency like `250$–180$`.
            if isASCIIDigit(before) { return false }
        }
        // Pandoc/CommonMark rule: opening `$` must not be followed by whitespace.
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
                if after < text.endIndex, text[after] == "$" {
                    return nil
                }
                // Pandoc/CommonMark rule: closing `$` must not be preceded by whitespace
                // and must not be followed by an ASCII digit (e.g. `$250 ... $180`).
                let before = text[text.index(before: index)]
                if before.isWhitespace {
                    return nil
                }
                if after < text.endIndex, isASCIIDigit(text[after]) {
                    return nil
                }
                return index
            }
            index = text.index(after: index)
        }
        return nil
    }

    private static func isASCIIDigit(_ character: Character) -> Bool {
        guard let scalar = character.unicodeScalars.first, character.unicodeScalars.count == 1 else {
            return false
        }
        return scalar.value >= 0x30 && scalar.value <= 0x39
    }

    private static func isCJKScalar(_ character: Character) -> Bool {
        character.unicodeScalars.contains { scalar in
            switch scalar.value {
            case 0x2E80...0x2EFF, // CJK Radicals Supplement
                 0x3040...0x309F, // Hiragana
                 0x30A0...0x30FF, // Katakana
                 0x31F0...0x31FF, // Katakana Phonetic Extensions
                 0x3400...0x4DBF, // CJK Unified Ideographs Extension A
                 0x4E00...0x9FFF, // CJK Unified Ideographs
                 0xAC00...0xD7AF, // Hangul Syllables
                 0xF900...0xFAFF, // CJK Compatibility Ideographs
                 0x20000...0x2FA1F: // CJK Extension B-F & Compatibility Supplement
                return true
            default:
                return false
            }
        }
    }

    private static func isCJKBreakable(_ character: Character) -> Bool {
        isCJKScalar(character)
    }

    private static func isOpeningPunctuation(_ character: Character) -> Bool {
        switch character {
        case "（", "【", "《", "「", "『", "“", "‘", "〈", "〔", "｛":
            return true
        default:
            return false
        }
    }

    private static func isClosingPunctuation(_ character: Character) -> Bool {
        switch character {
        case "，", "。", "、", "；", "：", "？", "！", "）", "】", "》", "」", "』", "”", "’", "〉", "〕", "｝", "…", "—",
             ",", ".", ";", ":", "?", "!", ")", "]", "}":
            return true
        default:
            return false
        }
    }

    private static func isEscaped(_ index: String.Index, in text: String) -> Bool {
        guard index > text.startIndex else { return false }
        var slashCount = 0
        var current = text.index(before: index)
        while true {
            if text[current] == "\\" {
                slashCount += 1
            } else {
                break
            }
            if current == text.startIndex { break }
            current = text.index(before: current)
        }
        return slashCount % 2 == 1
    }
}

struct ChatInlineFlowLayout: Layout {
    let horizontalSpacing: CGFloat
    let verticalSpacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? 320
        let rows = rows(for: subviews, maxWidth: width)
        let height = rows.reduce(CGFloat.zero) { partial, row in
            partial + row.height
        } + CGFloat(max(0, rows.count - 1)) * verticalSpacing
        let widest = rows.map(\.width).max() ?? 0
        return CGSize(width: proposal.width ?? min(width, widest), height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let rows = rows(for: subviews, maxWidth: bounds.width)
        var y = bounds.minY
        for row in rows {
            var x = bounds.minX
            for item in row.items {
                let size = item.size
                item.subview.place(
                    at: CGPoint(x: x, y: y + (row.height - size.height) / 2),
                    proposal: ProposedViewSize(width: min(size.width, max(1, bounds.width)), height: size.height)
                )
                x += size.width + horizontalSpacing
            }
            y += row.height + verticalSpacing
        }
    }

    private func rows(for subviews: Subviews, maxWidth: CGFloat) -> [Row] {
        var rows: [Row] = []
        var current = Row()
        let widthLimit = max(1, maxWidth)

        for subview in subviews {
            let natural = subview.sizeThatFits(.unspecified)
            let size: CGSize
            if natural.width > widthLimit {
                let wrapped = subview.sizeThatFits(ProposedViewSize(width: widthLimit, height: nil))
                size = CGSize(width: min(wrapped.width, widthLimit), height: wrapped.height)
            } else {
                size = natural
            }
            let nextWidth = current.items.isEmpty
                ? size.width
                : current.width + horizontalSpacing + size.width
            if !current.items.isEmpty, nextWidth > widthLimit {
                rows.append(current)
                current = Row()
            }
            current.append(subview: subview, size: size, spacing: horizontalSpacing)
        }

        if !current.items.isEmpty {
            rows.append(current)
        }
        return rows
    }

    private struct Row {
        var items: [Item] = []
        var width: CGFloat = 0
        var height: CGFloat = 0

        mutating func append(subview: LayoutSubview, size: CGSize, spacing: CGFloat) {
            if !items.isEmpty {
                width += spacing
            }
            items.append(Item(subview: subview, size: size))
            width += size.width
            height = max(height, size.height)
        }
    }

    private struct Item {
        let subview: LayoutSubview
        let size: CGSize
    }
}


struct ChatMarkdownMathBlock: View {
    @Environment(\.colorScheme) private var colorScheme
    let text: String

    private var mathContent: some View {
        ChatMathLabel(
            equation: text.trimmingCharacters(in: .whitespacesAndNewlines),
            mode: .display,
            fontSize: 21,
            alignment: .center
        )
        .padding(.horizontal, 18)
        .padding(.vertical, 14)
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            mathContent
                .frame(maxWidth: .infinity, minHeight: 52, alignment: .center)
            ScrollView(.horizontal, showsIndicators: true) {
                mathContent
                    .frame(minHeight: 52, alignment: .center)
            }
        }
        .frame(maxWidth: .infinity)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .fill(DesignTokens.rowFillColor.opacity(colorScheme == .dark ? 0.65 : 0.72))
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
    }
}


private struct ChatSwiftMathUILabel: UIViewRepresentable {
    let equation: String
    let mode: MTMathUILabelMode
    let fontSize: CGFloat
    let alignment: MTTextAlignment

    func makeUIView(context: Context) -> MTMathUILabel {
        let label = MTMathUILabel()
        label.contentInsets = UIEdgeInsets(top: 2, left: 2, bottom: 2, right: 2)
        label.displayErrorInline = true
        label.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        label.setContentHuggingPriority(.defaultHigh, for: .vertical)
        return label
    }

    func updateUIView(_ label: MTMathUILabel, context: Context) {
        label.latex = equation
        label.labelMode = mode
        label.textAlignment = alignment
        label.fontSize = fontSize
        label.textColor = UIColor.label
        label.backgroundColor = .clear
    }

    func sizeThatFits(_ proposal: ProposedViewSize, uiView: MTMathUILabel, context: Context) -> CGSize? {
        let measured = uiView.sizeThatFits(CGSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude))
        guard measured.width > 0, measured.height > 0 else { return nil }
        return CGSize(width: ceil(measured.width) + 4, height: max(28, ceil(measured.height) + 4))
    }
}

struct ChatMathLabel: View {
    let equation: String
    let mode: MTMathUILabelMode
    let fontSize: CGFloat
    let alignment: MTTextAlignment

    var body: some View {
        if IOSMathRenderer.containsNonLatinMathText(equation),
           let image = IOSMathRenderer.renderCompositeImage(latex: equation, display: mode == .display, fontSize: fontSize) {
            Image(uiImage: image)
                .renderingMode(.template)
                .foregroundStyle(.primary)
                .accessibilityLabel(equation)
        } else {
            ChatSwiftMathUILabel(equation: equation, mode: mode, fontSize: fontSize, alignment: alignment)
        }
    }
}


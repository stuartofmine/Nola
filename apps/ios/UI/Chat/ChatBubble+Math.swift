// SPDX-License-Identifier: Apache-2.0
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


/// Renders LaTeX with SwiftMath and seamlessly composites CJK text (`\text{...}`,
/// `_{\text{...}}`, `^{\text{...}}`, and bare CJK runs) with native iOS PingFang/SF
/// glyphs on one shared Retina baseline so Chinese formulas never show tofu boxes.
@MainActor
enum IOSMathRenderer {
    private static let cache: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.countLimit = 256
        return c
    }()

    static func containsNonLatinMathText(_ latex: String) -> Bool {
        latex.unicodeScalars.contains { scalar in
            switch scalar.value {
            case 0x2E80...0x9FFF, 0xAC00...0xD7AF, 0xF900...0xFAFF, 0xFF00...0xFFEF, 0x20000...0x2FA1F:
                return true
            default:
                return false
            }
        }
    }

    private enum Token {
        enum ScriptStyle { case normal, subscriptText, superscriptText }
        case math(String)
        case text(String, ScriptStyle)
    }

    private static func tokenize(_ latex: String) -> [Token]? {
        let textCommands = ["\\text", "\\textrm", "\\mathrm", "\\textbf", "\\operatorname", "\\mbox"]
        var tokens: [Token] = []
        var mathBuf = ""
        var idx = latex.startIndex
        var depth = 0

        func flushMath() {
            if !mathBuf.isEmpty { tokens.append(.math(mathBuf)); mathBuf = "" }
        }

        func readBraced(from open: String.Index) -> (String, String.Index)? {
            guard open < latex.endIndex, latex[open] == "{" else { return nil }
            var d = 0
            var cur = open
            let inner = latex.index(after: open)
            while cur < latex.endIndex {
                let ch = latex[cur]
                if ch == "\\", latex.index(after: cur) < latex.endIndex {
                    cur = latex.index(cur, offsetBy: 2)
                    continue
                }
                if ch == "{" { d += 1 }
                else if ch == "}" {
                    d -= 1
                    if d == 0 { return (String(latex[inner..<cur]), latex.index(after: cur)) }
                }
                cur = latex.index(after: cur)
            }
            return nil
        }

        while idx < latex.endIndex {
            let ch = latex[idx]
            if depth == 0, (ch == "_" || ch == "^") {
                let next = latex.index(after: idx)
                if next < latex.endIndex, latex[next] == "{", let outer = readBraced(from: next) {
                    let trimmed = outer.0.trimmingCharacters(in: .whitespaces)
                    if let cmd = textCommands.first(where: { trimmed.hasPrefix($0 + "{") }),
                       let openIdx = trimmed.firstIndex(of: "{"),
                       let endIdx = trimmed.lastIndex(of: "}"),
                       endIdx == trimmed.index(before: trimmed.endIndex) {
                        let body = String(trimmed[trimmed.index(after: openIdx)..<endIdx])
                        if containsNonLatinMathText(body) {
                            _ = cmd
                            flushMath()
                            tokens.append(.text(body, ch == "_" ? .subscriptText : .superscriptText))
                            idx = outer.1
                            continue
                        }
                    } else if containsNonLatinMathText(trimmed), !trimmed.contains("\\") {
                        flushMath()
                        tokens.append(.text(trimmed, ch == "_" ? .subscriptText : .superscriptText))
                        idx = outer.1
                        continue
                    }
                }
            }
            if depth == 0, ch == "\\" {
                let tail = latex[idx...]
                if let cmd = textCommands.first(where: { tail.hasPrefix($0) }) {
                    var pos = latex.index(idx, offsetBy: cmd.count)
                    while pos < latex.endIndex, latex[pos].isWhitespace { pos = latex.index(after: pos) }
                    if let braced = readBraced(from: pos), containsNonLatinMathText(braced.0) {
                        flushMath()
                        tokens.append(.text(braced.0, .normal))
                        idx = braced.1
                        continue
                    }
                }
            }
            if depth == 0, containsNonLatinMathText(String(ch)) {
                flushMath()
                var end = latex.index(after: idx)
                while end < latex.endIndex, containsNonLatinMathText(String(latex[end])) || latex[end] == " " {
                    end = latex.index(after: end)
                }
                tokens.append(.text(String(latex[idx..<end]), .normal))
                idx = end
                continue
            }
            if ch == "\\" {
                let next = latex.index(after: idx)
                if next < latex.endIndex {
                    mathBuf.append(ch); mathBuf.append(latex[next])
                    idx = latex.index(after: next)
                    continue
                }
            }
            if ch == "{" { depth += 1 } else if ch == "}" { depth = max(0, depth - 1) }
            mathBuf.append(ch)
            idx = latex.index(after: idx)
        }
        flushMath()
        for token in tokens {
            if case .math(let s) = token, containsNonLatinMathText(s) { return nil }
        }
        return tokens
    }

    static func renderCompositeImage(latex: String, display: Bool, fontSize: CGFloat) -> UIImage? {
        let key = "\(display ? "D" : "I"):\(Int(fontSize)):\(latex)" as NSString
        if let cached = cache.object(forKey: key) { return cached }

        guard let tokens = tokenize(latex), !tokens.isEmpty else {
            return renderFallbackImage(latex: latex, fontSize: fontSize)
        }

        struct Piece {
            let draw: (CGPoint, CGFloat) -> Void
            let width: CGFloat
            let ascent: CGFloat
            let descent: CGFloat
        }

        let baseTextSize = max(13, fontSize * 0.88)
        let scriptTextSize = max(10, fontSize * 0.64)
        let pieceInsets = MTEdgeInsets(top: 1, left: 0.5, bottom: 1, right: 0.5)
        var pieces: [Piece] = []

        for token in tokens {
            switch token {
            case .math(let fragment):
                if fragment.trimmingCharacters(in: .whitespaces).isEmpty {
                    pieces.append(Piece(draw: { _, _ in }, width: display ? 5 : 3.5, ascent: baseTextSize * 0.7, descent: baseTextSize * 0.2))
                    continue
                }
                var mathImage = MathImage(
                    latex: fragment,
                    fontSize: fontSize,
                    textColor: UIColor.black,
                    labelMode: display ? .display : .text,
                    textAlignment: .left
                )
                mathImage.contentInsets = pieceInsets
                let (error, image, layout) = mathImage.asImage()
                guard error == nil, let image else {
                    return renderFallbackImage(latex: latex, fontSize: fontSize)
                }
                let ascent = layout.map { $0.ascent + pieceInsets.top } ?? (image.size.height * 0.78)
                let descent = layout.map { $0.descent + pieceInsets.bottom } ?? (image.size.height * 0.22)
                pieces.append(Piece(
                    draw: { origin, baselineY in
                        let rect = CGRect(x: origin.x, y: baselineY - ascent, width: image.size.width, height: image.size.height)
                        image.draw(in: rect)
                    },
                    width: image.size.width,
                    ascent: max(1, ascent),
                    descent: max(0, descent)
                ))
            case .text(let value, let style):
                let font: UIFont
                let yShift: CGFloat
                switch style {
                case .normal:
                    font = .systemFont(ofSize: baseTextSize, weight: .regular)
                    yShift = 0
                case .subscriptText:
                    font = .systemFont(ofSize: scriptTextSize, weight: .regular)
                    yShift = baseTextSize * 0.22
                case .superscriptText:
                    font = .systemFont(ofSize: scriptTextSize, weight: .regular)
                    yShift = -baseTextSize * 0.34
                }
                let attr = NSAttributedString(string: value, attributes: [
                    .font: font,
                    .foregroundColor: UIColor.black
                ])
                let size = attr.size()
                let rawAscent = font.ascender
                let rawDescent = abs(font.descender)
                let padX: CGFloat = style == .normal ? 2.0 : 1.0
                pieces.append(Piece(
                    draw: { origin, baselineY in
                        let drawY = baselineY - rawAscent + yShift
                        attr.draw(at: CGPoint(x: origin.x + padX, y: drawY))
                    },
                    width: ceil(size.width) + padX * 2,
                    ascent: max(1, rawAscent - yShift),
                    descent: max(0, rawDescent + yShift)
                ))
            }
        }

        let padH: CGFloat = display ? 4 : 2
        let padV: CGFloat = display ? 4 : 2
        let maxAscent = pieces.map(\.ascent).max() ?? baseTextSize
        let maxDescent = pieces.map(\.descent).max() ?? 4
        let totalWidth = max(1, ceil(pieces.reduce(0) { $0 + $1.width } + padH * 2))
        let totalHeight = max(1, ceil(maxAscent + maxDescent + padV * 2))
        let baselineY = padV + maxAscent

        let format = UIGraphicsImageRendererFormat()
        format.opaque = false
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: totalWidth, height: totalHeight), format: format)
        let image = renderer.image { _ in
            var x = padH
            for piece in pieces {
                piece.draw(CGPoint(x: x, y: 0), baselineY)
                x += piece.width
            }
        }.withRenderingMode(.alwaysTemplate)
        cache.setObject(image, forKey: key)
        return image
    }

    private static func renderFallbackImage(latex: String, fontSize: CGFloat) -> UIImage? {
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
        let font = UIFont.systemFont(ofSize: max(13, fontSize * 0.88), weight: .regular)
        let attr = NSAttributedString(string: cleaned, attributes: [.font: font, .foregroundColor: UIColor.black])
        let size = attr.size()
        let pad: CGFloat = 3
        let format = UIGraphicsImageRendererFormat()
        format.opaque = false
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: ceil(size.width + pad * 2), height: ceil(size.height + pad * 2)), format: format)
        return renderer.image { _ in
            attr.draw(at: CGPoint(x: pad, y: pad))
        }.withRenderingMode(.alwaysTemplate)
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


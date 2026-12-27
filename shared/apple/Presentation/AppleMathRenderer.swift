// SPDX-License-Identifier: AGPL-3.0-only
// Unified SwiftMath + CJK composite LaTeX renderer for macOS and iOS.

import Foundation
import SwiftMath
#if os(macOS)
import AppKit
#else
import UIKit
typealias IOSMathRenderer = AppleMathRenderer
#endif

@MainActor
enum AppleMathRenderer {
    #if os(macOS)
    typealias PlatformImage = NSImage
    typealias PlatformFont = NSFont
    typealias PlatformColor = NSColor
    #else
    typealias PlatformImage = UIImage
    typealias PlatformFont = UIFont
    typealias PlatformColor = UIColor
    #endif

    private final class CachedEntry: NSObject {
        let image: PlatformImage
        let baselineOffset: CGFloat
        init(image: PlatformImage, baselineOffset: CGFloat) {
            self.image = image
            self.baselineOffset = baselineOffset
        }
    }

    private static let cache: NSCache<NSString, CachedEntry> = {
        let c = NSCache<NSString, CachedEntry>()
        c.countLimit = 256
        return c
    }()

    enum CompositeToken {
        enum ScriptStyle { case normal, subscriptText, superscriptText }
        case math(String)
        case text(String, ScriptStyle)
    }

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

    /// Splits LaTeX containing CJK into SwiftMath chunks and native-font text chunks.
    static func tokenize(_ latex: String) -> [CompositeToken]? {
        let textCommands = ["\\text", "\\textrm", "\\mathrm", "\\textbf", "\\operatorname", "\\mbox"]
        var tokens: [CompositeToken] = []
        var mathBuf = ""
        var idx = latex.startIndex
        var depth = 0

        func flushMath() {
            if !mathBuf.isEmpty { tokens.append(.math(mathBuf)); mathBuf = "" }
        }

        func readBraced(from open: String.Index) -> (String, String.Index)? {
            guard open < latex.endIndex, latex[open] == "{" else { return nil }
            var d = 0, cur = open
            let inner = latex.index(after: open)
            while cur < latex.endIndex {
                let ch = latex[cur]
                if ch == "\\", latex.index(after: cur) < latex.endIndex {
                    cur = latex.index(cur, offsetBy: 2); continue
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
                    if textCommands.contains(where: { trimmed.hasPrefix($0 + "{") }),
                       let openIdx = trimmed.firstIndex(of: "{"),
                       let endIdx = trimmed.lastIndex(of: "}"),
                       endIdx == trimmed.index(before: trimmed.endIndex) {
                        let body = String(trimmed[trimmed.index(after: openIdx)..<endIdx])
                        if containsNonLatinMathText(body) {
                            flushMath()
                            tokens.append(.text(body, ch == "_" ? .subscriptText : .superscriptText))
                            idx = outer.1; continue
                        }
                    } else if containsNonLatinMathText(trimmed), !trimmed.contains("\\") {
                        flushMath()
                        tokens.append(.text(trimmed, ch == "_" ? .subscriptText : .superscriptText))
                        idx = outer.1; continue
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
                        idx = braced.1; continue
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
                idx = end; continue
            }
            if ch == "\\" {
                let next = latex.index(after: idx)
                if next < latex.endIndex {
                    mathBuf.append(ch); mathBuf.append(latex[next])
                    idx = latex.index(after: next); continue
                }
            }
            if ch == "{" { depth += 1 } else if ch == "}" { depth = max(0, depth - 1) }
            mathBuf.append(ch)
            idx = latex.index(after: idx)
        }
        flushMath()
        return tokens.contains { if case .math(let s) = $0 { return containsNonLatinMathText(s) }; return false } ? nil : tokens
    }

    static func plainFallbackText(_ latex: String) -> String {
        let replacements: [(String, String)] = [
            ("\\text{", ""), ("\\mathrm{", ""), ("\\cdot", "·"), ("\\times", "×"),
            ("\\lambda", "λ"), ("\\Delta", "Δ"), ("\\approx", "≈"), ("\\le", "≤"), ("\\ge", "≥"),
            ("{", ""), ("}", ""),
        ]
        return replacements.reduce(latex) { $0.replacingOccurrences(of: $1.0, with: $1.1) }
    }

    #if os(macOS)
    static func renderMath(latex: String, display: Bool, fontScale: CGFloat = 1.0) -> (image: NSImage, baselineOffset: CGFloat)? {
        let clampedScale = max(0.5, fontScale)
        let fontSize: CGFloat = (display ? 19.5 : 15.5) * clampedScale
        let scaleKey = Int((clampedScale * 100).rounded())
        let key = "\(display ? "D" : "I"):\(scaleKey):\(latex)" as NSString
        if let cached = cache.object(forKey: key) { return (cached.image, cached.baselineOffset) }
        let rendered = containsNonLatinMathText(latex)
            ? renderComposite(latex: latex, display: display, fontSize: fontSize)
            : renderPureSwiftMath(latex: latex, display: display, fontSize: fontSize)
        guard let rendered else { return nil }
        cache.setObject(CachedEntry(image: rendered.image, baselineOffset: rendered.baselineOffset), forKey: key)
        return rendered
    }
    #else
    static func renderCompositeImage(latex: String, display: Bool, fontSize: CGFloat) -> UIImage? {
        let key = "\(display ? "D" : "I"):\(Int(fontSize)):\(latex)" as NSString
        if let cached = cache.object(forKey: key) { return cached.image }
        guard let rendered = renderComposite(latex: latex, display: display, fontSize: fontSize) else { return nil }
        cache.setObject(CachedEntry(image: rendered.image, baselineOffset: rendered.baselineOffset), forKey: key)
        return rendered.image
    }
    #endif

    private static func renderPureSwiftMath(
        latex: String,
        display: Bool,
        fontSize: CGFloat,
        customInsets: MTEdgeInsets? = nil
    ) -> (image: PlatformImage, baselineOffset: CGFloat)? {
        let insets = customInsets ?? MTEdgeInsets(
            top: display ? 4 : 1, left: display ? 4 : 1.5,
            bottom: display ? 4 : 1, right: display ? 4 : 1.5
        )
        var mathImage = MathImage(
            latex: latex,
            fontSize: fontSize,
            textColor: PlatformColor.black,
            labelMode: display ? .display : .text,
            textAlignment: display ? .center : .left
        )
        mathImage.contentInsets = insets
        let (error, image, layoutInfo) = mathImage.asImage()
        guard error == nil, let image else { return nil }
        #if os(macOS)
        image.isTemplate = true
        image.accessibilityDescription = latex
        #endif
        let baselineOffset: CGFloat
        if let layout = layoutInfo {
            let availableHeight = max(0, image.size.height - insets.bottom - insets.top)
            let contentHeight = max(layout.ascent + layout.descent, fontSize / 2)
            baselineOffset = -((availableHeight - contentHeight) / 2 + layout.descent + insets.bottom)
        } else {
            baselineOffset = -3
        }
        return (image, baselineOffset)
    }

    private static func renderComposite(
        latex: String,
        display: Bool,
        fontSize: CGFloat
    ) -> (image: PlatformImage, baselineOffset: CGFloat)? {
        guard let tokens = tokenize(latex), !tokens.isEmpty else {
            return renderFallback(latex: latex, display: display, fontSize: fontSize)
        }

        struct Piece {
            let draw: (CGPoint, CGFloat) -> Void
            let width: CGFloat
            let ascent: CGFloat
            let descent: CGFloat
        }

        #if os(macOS)
        let scale = fontSize / (display ? 19.5 : 15.5)
        let baseFontSize: CGFloat = (display ? 17.5 : 14.0) * scale
        let scriptFontSize: CGFloat = (display ? 12.5 : 10.5) * scale
        #else
        let baseFontSize = max(13, fontSize * 0.88)
        let scriptFontSize = max(10, fontSize * 0.64)
        #endif
        let pieceInsets = MTEdgeInsets(top: 1, left: 0.5, bottom: 1, right: 0.5)
        var pieces: [Piece] = []

        for token in tokens {
            switch token {
            case .math(let fragment):
                if fragment.trimmingCharacters(in: .whitespaces).isEmpty {
                    pieces.append(Piece(draw: { _, _ in }, width: display ? 5 : 3.5, ascent: baseFontSize * 0.7, descent: baseFontSize * 0.2))
                    continue
                }
                guard let rendered = renderPureSwiftMath(latex: fragment, display: display, fontSize: fontSize, customInsets: pieceInsets) else {
                    return renderFallback(latex: latex, display: display, fontSize: fontSize)
                }
                let img = rendered.image
                let baselineFromBottom = max(0, -rendered.baselineOffset)
                let ascent = max(1, img.size.height - baselineFromBottom)
                let descent = max(0, baselineFromBottom)
                pieces.append(Piece(
                    draw: { origin, baseline in
                        #if os(macOS)
                        let y = baseline - descent
                        #else
                        let y = baseline - ascent
                        #endif
                        img.draw(in: CGRect(x: origin.x, y: y, width: img.size.width, height: img.size.height))
                    },
                    width: img.size.width, ascent: ascent, descent: descent
                ))
            case .text(let value, let style):
                let font = PlatformFont.systemFont(ofSize: style == .normal ? baseFontSize : scriptFontSize, weight: .regular)
                #if os(macOS)
                let yShift: CGFloat = style == .subscriptText ? -baseFontSize * 0.22 : (style == .superscriptText ? baseFontSize * 0.36 : 0)
                #else
                let yShift: CGFloat = style == .subscriptText ? baseFontSize * 0.22 : (style == .superscriptText ? -baseFontSize * 0.34 : 0)
                #endif
                let attr = NSAttributedString(string: value, attributes: [.font: font, .foregroundColor: PlatformColor.black])
                let size = attr.size()
                let rawAscent = font.ascender, rawDescent = abs(font.descender)
                let padX: CGFloat = style == .normal ? 2.0 : 1.0
                #if os(macOS)
                let ascent = max(1, rawAscent + yShift), descent = max(0, rawDescent - yShift)
                #else
                let ascent = max(1, rawAscent - yShift), descent = max(0, rawDescent + yShift)
                #endif
                pieces.append(Piece(
                    draw: { origin, baseline in
                        #if os(macOS)
                        let drawY = baseline - rawDescent + yShift
                        #else
                        let drawY = baseline - rawAscent + yShift
                        #endif
                        attr.draw(at: CGPoint(x: origin.x + padX, y: drawY))
                    },
                    width: ceil(size.width) + padX * 2, ascent: ascent, descent: descent
                ))
            }
        }

        let padH: CGFloat = display ? 4 : 1.5
        let padV: CGFloat = display ? 4 : 1
        let maxAscent = pieces.map(\.ascent).max() ?? baseFontSize
        let maxDescent = pieces.map(\.descent).max() ?? 4
        let totalWidth = max(1, ceil(pieces.reduce(0) { $0 + $1.width } + padH * 2))
        let totalHeight = max(1, ceil(maxAscent + maxDescent + padV * 2))

        #if os(macOS)
        let baselineY = maxDescent + padV
        let captured = pieces
        let image = NSImage(size: NSSize(width: totalWidth, height: totalHeight), flipped: false) { _ in
            var x = padH
            for piece in captured { piece.draw(CGPoint(x: x, y: 0), baselineY); x += piece.width }
            return true
        }
        image.isTemplate = true
        image.accessibilityDescription = latex
        return (image, -baselineY)
        #else
        let baselineY = padV + maxAscent
        let format = UIGraphicsImageRendererFormat()
        format.opaque = false
        let image = UIGraphicsImageRenderer(size: CGSize(width: totalWidth, height: totalHeight), format: format).image { _ in
            var x = padH
            for piece in pieces { piece.draw(CGPoint(x: x, y: 0), baselineY); x += piece.width }
        }.withRenderingMode(.alwaysTemplate)
        return (image, -(maxDescent + padV))
        #endif
    }

    private static func renderFallback(
        latex: String,
        display: Bool,
        fontSize: CGFloat
    ) -> (image: PlatformImage, baselineOffset: CGFloat)? {
        let cleaned = plainFallbackText(latex)
        #if os(macOS)
        let scale = fontSize / (display ? 19.5 : 15.5)
        let font = NSFont.systemFont(ofSize: (display ? 17.5 : 14.5) * scale, weight: .regular)
        let attr = NSAttributedString(string: cleaned, attributes: [.font: font, .foregroundColor: NSColor.black])
        let size = attr.size()
        let padH: CGFloat = display ? 4 : 2, padV: CGFloat = display ? 4 : 1
        let image = NSImage(size: NSSize(width: max(1, ceil(size.width + padH * 2)), height: max(1, ceil(size.height + padV * 2))), flipped: false) { _ in
            attr.draw(at: CGPoint(x: padH, y: padV)); return true
        }
        image.isTemplate = true
        image.accessibilityDescription = latex
        return (image, -(abs(font.descender) + padV))
        #else
        let font = UIFont.systemFont(ofSize: max(13, fontSize * 0.88), weight: .regular)
        let attr = NSAttributedString(string: cleaned, attributes: [.font: font, .foregroundColor: UIColor.black])
        let size = attr.size()
        let pad: CGFloat = 3
        let format = UIGraphicsImageRendererFormat(); format.opaque = false
        let image = UIGraphicsImageRenderer(size: CGSize(width: ceil(size.width + pad * 2), height: ceil(size.height + pad * 2)), format: format).image { _ in
            attr.draw(at: CGPoint(x: pad, y: pad))
        }.withRenderingMode(.alwaysTemplate)
        return (image, -(abs(font.descender) + pad))
        #endif
    }
}

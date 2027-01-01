// SPDX-License-Identifier: AGPL-3.0-only
// Inline math uses the same TextKit paragraph as the surrounding prose.
import SwiftUI
import UIKit
import SwiftMath

@MainActor
enum ChatInlineFormula {
    // SwiftMath lazily registers the bundled font and parses its math table.
    // Do that work once on the Markdown worker before UIKit sees a formula.
    nonisolated static let preparedFont: Void = {
        _ = MathFont.latinModernFont.cgFont()
    }()
    private static let cache: NSCache<NSString, NSTextAttachment> = {
        let cache = NSCache<NSString, NSTextAttachment>()
        cache.countLimit = 192
        cache.totalCostLimit = 6 * 1024 * 1024
        return cache
    }()

    static func render(_ equation: AppleMarkdownMath.Equation, dark: Bool) -> AttributedString {
        let size = UIFont.preferredFont(forTextStyle: .body).pointSize * AppleFontScalePreference.current.multiplier
        let key = "\(dark):\(size):\(equation.original)" as NSString
        let attachment: NSTextAttachment
        if let cached = cache.object(forKey: key) {
            attachment = cached
        } else {
            guard let rendered = AppleMathRenderer.renderMath(
                latex: equation.latex, display: equation.display, fontSize: size
            ) else { return AttributedString(equation.original) }
            let image = rendered.image.withTintColor(dark ? .white : .black, renderingMode: .alwaysOriginal)
            attachment = NSTextAttachment()
            attachment.image = image
            attachment.bounds = CGRect(origin: CGPoint(x: 0, y: rendered.baselineOffset), size: image.size)
            attachment.accessibilityLabel = equation.original
            let bytes = image.cgImage.map { $0.bytesPerRow * $0.height } ?? 1024
            cache.setObject(attachment, forKey: key, cost: bytes)
        }
        return AttributedString(NSAttributedString(attachment: attachment))
    }
}

struct ChatMarkdownMathBlock: View {
    @Environment(\.colorScheme) private var colorScheme
    let text: String

    private var mathContent: some View {
        let equation = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return Group {
            if let rendered = AppleMathRenderer.renderMath(latex: equation, display: true, fontSize: 21) {
                Image(uiImage: rendered.image)
                    .renderingMode(.template)
                    .foregroundStyle(.primary)
                    .accessibilityLabel(equation)
            } else {
                Text(verbatim: equation)
                    .font(.body.monospaced())
                    .textSelection(.enabled)
            }
        }
        .fixedSize()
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

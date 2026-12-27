// SPDX-License-Identifier: AGPL-3.0-only
// Expert color is a local presentation preference, never an execution capability.
import SwiftUI
import AppKit

/// Bound the native text reader's proposal before it expands to infinity. The
/// measured prose width can grow during streaming; its leading edge stays fixed.
enum MacExpertBubbleLayout {
    static func contentWidth(text: String, maximumWidth: CGFloat, requiresFullWidth: Bool) -> CGFloat {
        let available = max(0, maximumWidth - 36)
        guard !requiresFullWidth, !text.isEmpty, text.utf8.prefix(1_025).count <= 1_024 else { return available }
        let font = NSFont.systemFont(ofSize: MacMarkdownTypography.bodySize)
        let width = text.split(separator: "\n", omittingEmptySubsequences: false).reduce(CGFloat.zero) { width, line in
            max(width, (String(line) as NSString).size(withAttributes: [.font: font]).width)
        }
        // Allow emphasis and inline-code metrics without exposing Markdown to a
        // second parser. Long prose and rich surfaces receive the available width.
        return min(available, max(32, ceil(width * 1.12) + 4))
    }
}

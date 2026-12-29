// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Shared macOS & iOS safe inline SVG sanitizer and zero-JS vector diagram viewer.

import SwiftUI
import WebKit
#if os(macOS)
import AppKit
#elseif os(iOS)
import UIKit
#endif

struct AppleSanitizedSvg: Equatable, Sendable {
    let svg: String
    let width: CGFloat
    let height: CGFloat
}

enum AppleSafeSvgSanitizer {
    private static let forbiddenElementsRegex = try! NSRegularExpression(
        pattern: #"(?is)<\s*(script|foreignobject|iframe|object|embed|applet|audio|video|meta|link|base|form|input|button|textarea|select)\b[^>]*>[\s\S]*?<\s*/\s*\1\s*>|<\s*(script|foreignobject|iframe|object|embed|applet|audio|video|meta|link|base|form|input|button|textarea|select)\b[^>]*/?>"#,
        options: []
    )
    private static let eventHandlerRegex = try! NSRegularExpression(
        pattern: #"(?i)\s+on[a-z0-9_-]+\s*=\s*(?:"[^"]*"|'[^']*'|[^\s>]+)"#,
        options: []
    )
    private static let dangerousHrefRegex = try! NSRegularExpression(
        pattern: #"(?i)\s+(?:xlink:)?(?:href|src|action|formaction)\s*=\s*(?:"\s*(?:javascript:|vbscript:|data:|https?:|//)[^"]*"|'\s*(?:javascript:|vbscript:|data:|https?:|//)[^']*'|[^\s>]*?(?:javascript:|vbscript:|data:|https?:|//)[^\s>]*)"#,
        options: []
    )
    private static let externalCssUrlRegex = try! NSRegularExpression(
        pattern: #"(?i)url\(\s*['"]?\s*(?!#)[^)]+\)"#,
        options: []
    )
    private static let cssImportRegex = try! NSRegularExpression(
        pattern: #"(?i)@import\b[^;]*;?"#,
        options: []
    )
    private static let viewBoxRegex = try! NSRegularExpression(
        pattern: #"(?i)\bviewBox\s*=\s*["']\s*([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)[,\s]+([+-]?[\d.]+)\s*["']"#,
        options: []
    )
    private static let widthAttrRegex = try! NSRegularExpression(pattern: #"(?i)\bwidth\s*=\s*["']\s*([\d.]+)"#)
    private static let heightAttrRegex = try! NSRegularExpression(pattern: #"(?i)\bheight\s*=\s*["']\s*([\d.]+)"#)

    static func sanitize(_ raw: String) -> AppleSanitizedSvg? {
        guard !raw.isEmpty, raw.utf8.count <= 512_000 else { return nil }
        var cleaned = raw
            .replacingOccurrences(of: #"<\?xml[\s\S]*?\?>"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"<!DOCTYPE[\s\S]*?>"#, with: "", options: .regularExpression)
            .replacingOccurrences(of: #"<!--[\s\S]*?-->"#, with: "", options: .regularExpression)
            .trimmingCharacters(in: .whitespacesAndNewlines)

        guard let startRange = cleaned.range(of: #"(?i)<svg\b"#, options: .regularExpression),
              let endRange = cleaned.range(of: #"(?i)</svg\s*>"#, options: .regularExpression, range: startRange.lowerBound..<cleaned.endIndex)
        else {
            return nil
        }

        cleaned = String(cleaned[startRange.lowerBound..<endRange.upperBound])

        for _ in 0..<4 {
            let range = NSRange(cleaned.startIndex..<cleaned.endIndex, in: cleaned)
            let next = forbiddenElementsRegex.stringByReplacingMatches(in: cleaned, range: range, withTemplate: "")
            if next == cleaned { break }
            cleaned = next
        }

        func strip(_ regex: NSRegularExpression, template: String = "") {
            let range = NSRange(cleaned.startIndex..<cleaned.endIndex, in: cleaned)
            cleaned = regex.stringByReplacingMatches(in: cleaned, range: range, withTemplate: template)
        }
        strip(eventHandlerRegex)
        strip(dangerousHrefRegex)
        strip(cssImportRegex)
        strip(externalCssUrlRegex, template: "none")

        if let openEnd = cleaned.firstIndex(of: ">") {
            let openTag = String(cleaned[cleaned.startIndex...openEnd])
            if openTag.range(of: #"(?i)\bxmlns\s*="#, options: .regularExpression) == nil,
               let svgTagRange = cleaned.range(of: #"(?i)<svg\b"#, options: .regularExpression) {
                cleaned.replaceSubrange(svgTagRange, with: #"<svg xmlns="http://www.w3.org/2000/svg""#)
            }
        }

        let dims = extractDimensions(from: cleaned)
        return AppleSanitizedSvg(svg: cleaned, width: dims.width, height: dims.height)
    }

    private static func extractDimensions(from svg: String) -> (width: CGFloat, height: CGFloat) {
        let openTag: String
        if let end = svg.firstIndex(of: ">") {
            openTag = String(svg[svg.startIndex...end])
        } else {
            openTag = svg
        }
        let range = NSRange(openTag.startIndex..<openTag.endIndex, in: openTag)
        if let match = viewBoxRegex.firstMatch(in: openTag, range: range),
           let wRange = Range(match.range(at: 3), in: openTag),
           let hRange = Range(match.range(at: 4), in: openTag),
           let w = Double(openTag[wRange]),
           let h = Double(openTag[hRange]),
           w > 0, h > 0 {
            return (CGFloat(min(2400, max(240, w))), CGFloat(min(1800, max(140, h))))
        }
        let w = widthAttrRegex.firstMatch(in: openTag, range: range)
            .flatMap { Range($0.range(at: 1), in: openTag) }
            .flatMap { Double(openTag[$0]) } ?? 720
        let h = heightAttrRegex.firstMatch(in: openTag, range: range)
            .flatMap { Range($0.range(at: 1), in: openTag) }
            .flatMap { Double(openTag[$0]) } ?? 420
        return (CGFloat(min(2400, max(240, w))), CGFloat(min(1800, max(140, h))))
    }

    static func htmlDocument(sanitizedSvg: String, dark: Bool) -> String {
        let bg = dark ? "#0b0f17" : "#fafcff"
        let dot = dark ? "rgba(148,163,184,0.14)" : "rgba(15,23,42,0.08)"
        let fg = dark ? "#f1f5f9" : "#0f172a"
        return """
        <!doctype html><html><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1.0">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
        <style>
        html,body{margin:0;padding:0;width:100%;min-height:100%;background-color:\(bg);background-image:radial-gradient(\(dot) 1px,transparent 1px);background-size:18px 18px;color:\(fg);display:flex;align-items:center;justify-content:center;font-family:-apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased}
        .stage{padding:16px;box-sizing:border-box;display:flex;align-items:center;justify-content:center;width:100%}
        svg{max-width:100%;height:auto;display:block}
        a{pointer-events:none}
        </style></head><body><div class="stage">\(sanitizedSvg)</div></body></html>
        """
    }
}

#if os(macOS)
private final class NonScrollingSvgWKWebView: WKWebView {
    var allowsScrollWheel = false
    override func scrollWheel(with event: NSEvent) {
        if allowsScrollWheel {
            super.scrollWheel(with: event)
        } else {
            nextResponder?.scrollWheel(with: event)
        }
    }
}

private struct AppleSafeSvgWebView: NSViewRepresentable {
    let html: String
    var allowsScroll: Bool = false

    func makeNSView(context: Context) -> NonScrollingSvgWKWebView {
        let config = WKWebViewConfiguration()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        let webView = NonScrollingSvgWKWebView(frame: .zero, configuration: config)
        webView.allowsScrollWheel = allowsScroll
        webView.setValue(false, forKey: "drawsBackground")
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: nil)
        return webView
    }

    func updateNSView(_ webView: NonScrollingSvgWKWebView, context: Context) {
        webView.allowsScrollWheel = allowsScroll
        guard context.coordinator.lastHTML != html else { return }
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: nil)
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var lastHTML: String = ""
        func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            if navigationAction.navigationType == .other {
                decisionHandler(.allow)
            } else {
                decisionHandler(.cancel)
            }
        }
    }
}
#elseif os(iOS)
private struct AppleSafeSvgWebView: UIViewRepresentable {
    let html: String
    var allowsScroll: Bool = false

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.defaultWebpagePreferences.allowsContentJavaScript = false
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.isScrollEnabled = allowsScroll
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: nil)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        webView.scrollView.isScrollEnabled = allowsScroll
        guard context.coordinator.lastHTML != html else { return }
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: nil)
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var lastHTML: String = ""
        func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            if navigationAction.navigationType == .other {
                decisionHandler(.allow)
            } else {
                decisionHandler(.cancel)
            }
        }
    }
}
#endif

struct AppleSafeSvgDiagramView: View {
    let source: String
    @Environment(\.colorScheme) private var colorScheme
    @State private var zoom: CGFloat = 1.0
    @State private var backdropOverride: Bool?
    @State private var copied = false
    @State private var isExpanded = false

    private var sanitized: AppleSanitizedSvg? {
        AppleSafeSvgSanitizer.sanitize(source)
    }

    private var effectiveDark: Bool {
        backdropOverride ?? (colorScheme == .dark)
    }

    private func copySource() {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        guard NSPasteboard.general.setString(source, forType: .string) else { return }
        #elseif os(iOS)
        UIPasteboard.general.string = source
        #endif
        copied = true
        Task { @MainActor in
            try? await Task.sleep(for: .seconds(1.5))
            copied = false
        }
    }

    var body: some View {
        if let item = sanitized {
            let html = AppleSafeSvgSanitizer.htmlDocument(sanitizedSvg: item.svg, dark: effectiveDark)
            let aspectRatio = item.height / max(1, item.width)
            // Preserve the SVG's full vertical aspect ratio at fit-to-width instead of clipping tall diagrams.
            let fullHeight = max(200, min(920, item.height + 36))
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    Label { Text(verbatim: "SVG") } icon: { Image(systemName: "sparkles.rectangle.stack") }
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    Button {
                        zoom = max(0.6, zoom - 0.15)
                    } label: {
                        Image(systemName: "minus")
                            .font(.system(size: 10, weight: .semibold))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)

                    Button("\(Int((zoom * 100).rounded()))%") {
                        zoom = 1.0
                    }
                    .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button {
                        zoom = min(2.0, zoom + 0.15)
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 10, weight: .semibold))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)

                    Button {
                        backdropOverride = !effectiveDark
                    } label: {
                        Image(systemName: effectiveDark ? "sun.max" : "moon")
                            .font(.system(size: 11, weight: .medium))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)

                    Button {
                        isExpanded = true
                    } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 11.5, weight: .medium))
                            #if os(iOS)
                            .frame(minWidth: 34, minHeight: 34)
                            #else
                            .frame(minWidth: 26, minHeight: 26)
                            #endif
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.80) : Color.black.opacity(0.68))
                    .accessibilityLabel(String(localized: "Expand"))
                    #if os(macOS)
                    .help(String(localized: "Expand"))
                    #endif

                    Button {
                        copySource()
                    } label: {
                        Image(systemName: copied ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11.5, weight: .medium))
                            .contentTransition(.symbolEffect(.replace))
                            #if os(iOS)
                            .frame(minWidth: 34, minHeight: 34)
                            #else
                            .frame(minWidth: 26, minHeight: 26)
                            #endif
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(copied ? Color("NolaSuccess") : (colorScheme == .dark ? Color.white.opacity(0.80) : Color.black.opacity(0.68)))
                    .accessibilityLabel(copied ? String(localized: "Copied") : String(localized: "Copy"))
                    #if os(macOS)
                    .help(copied ? String(localized: "Copied") : String(localized: "Copy"))
                    #endif
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(0.038))

                Divider().opacity(0.5)

                if zoom == 1.0 {
                    AppleSafeSvgWebView(html: html, allowsScroll: false)
                        .frame(maxWidth: .infinity)
                        .aspectRatio(1 / max(0.25, aspectRatio), contentMode: .fit)
                        .frame(minHeight: 200, maxHeight: min(860, fullHeight))
                } else {
                    ScrollView([.horizontal, .vertical], showsIndicators: true) {
                        AppleSafeSvgWebView(html: html, allowsScroll: false)
                            .frame(
                                width: max(320, item.width * zoom),
                                height: max(200, (item.height + 36) * zoom)
                            )
                    }
                    .frame(height: min(680, max(220, fullHeight * zoom)))
                }
            }
            .background(Color.primary.opacity(0.02), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(Color.primary.opacity(0.10), lineWidth: 0.75)
            }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .sheet(isPresented: $isExpanded) {
                VStack(spacing: 0) {
                    HStack(spacing: 10) {
                        Label { Text(verbatim: "SVG") } icon: { Image(systemName: "sparkles.rectangle.stack") }
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(.secondary)
                        Spacer(minLength: 0)
                        Button {
                            backdropOverride = !effectiveDark
                        } label: {
                            Image(systemName: effectiveDark ? "sun.max" : "moon")
                                .font(.system(size: 12.5, weight: .medium))
                                #if os(iOS)
                                .frame(minWidth: 34, minHeight: 34)
                                #else
                                .frame(minWidth: 26, minHeight: 26)
                                #endif
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.80) : Color.black.opacity(0.68))

                        Button {
                            copySource()
                        } label: {
                            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                                .font(.system(size: 12.5, weight: .medium))
                                .contentTransition(.symbolEffect(.replace))
                                #if os(iOS)
                                .frame(minWidth: 34, minHeight: 34)
                                #else
                                .frame(minWidth: 26, minHeight: 26)
                                #endif
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(copied ? Color("NolaSuccess") : (colorScheme == .dark ? Color.white.opacity(0.80) : Color.black.opacity(0.68)))
                        .accessibilityLabel(copied ? String(localized: "Copied") : String(localized: "Copy"))
                        #if os(macOS)
                        .help(copied ? String(localized: "Copied") : String(localized: "Copy"))
                        #endif

                        Button {
                            isExpanded = false
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 12.5, weight: .semibold))
                                #if os(iOS)
                                .frame(minWidth: 34, minHeight: 34)
                                #else
                                .frame(minWidth: 26, minHeight: 26)
                                #endif
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.80) : Color.black.opacity(0.68))
                        .accessibilityLabel(String(localized: "Close"))
                        #if os(macOS)
                        .help(String(localized: "Close"))
                        #endif
                        .keyboardShortcut(.cancelAction)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(Color.primary.opacity(0.035))

                    Divider()

                    AppleSafeSvgWebView(html: html, allowsScroll: true)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
                #if os(macOS)
                .frame(minWidth: 820, idealWidth: 1040, minHeight: 540, idealHeight: 720)
                #endif
            }
        } else {
            Text(source)
                .font(.system(size: 12, design: .monospaced))
                .padding(10)
        }
    }
}

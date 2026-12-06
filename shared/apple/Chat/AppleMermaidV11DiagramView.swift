// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared macOS & iOS offline Mermaid v11 Neo tech-theme renderer with automatic
//   classDef/style stripping, fit-to-width proportional sizing, zoom, copy, and fullscreen sheet.

import SwiftUI
import WebKit
#if os(macOS)
import AppKit
#elseif os(iOS)
import UIKit
#endif

enum AppleMermaidV11Support {
    static var bundledScriptURL: URL? {
        Bundle.main.url(forResource: "mermaid.min", withExtension: "js")
            ?? Bundle.main.url(forResource: "mermaid.min", withExtension: "js", subdirectory: "Resources")
    }

    static var isAvailable: Bool {
        bundledScriptURL != nil
    }

    /// Strips model-hardcoded `classDef`, `style`, `linkStyle`, and `class` directives so
    /// Nola's Mermaid v11 Neo light/dark tech theme always styles nodes cohesively.
    static func stripHardcodedStyles(_ source: String) -> String {
        let pattern = try! NSRegularExpression(pattern: #"^\s*(classDef|style|linkStyle|class)\s+"#, options: [.caseInsensitive])
        return source
            .components(separatedBy: .newlines)
            .filter { line in
                let range = NSRange(line.startIndex..<line.endIndex, in: line)
                return pattern.firstMatch(in: line, range: range) == nil
            }
            .joined(separator: "\n")
            .trimmingCharacters(in: .whitespacesAndNewlines)
    }

    static func htmlDocument(source: String, dark: Bool, fitToWidth: Bool) -> String {
        let cleaned = stripHardcodedStyles(source)
        let jsonData = (try? JSONEncoder().encode(cleaned)) ?? Data("\"\"".utf8)
        let literal = (String(data: jsonData, encoding: .utf8) ?? "\"\"")
            .replacingOccurrences(of: "<", with: "\\u003c")
            .replacingOccurrences(of: ">", with: "\\u003e")

        let bg = dark ? "#0b0f17" : "#fafcff"
        let dot = dark ? "rgba(148,163,184,0.14)" : "rgba(15,23,42,0.08)"
        let fg = dark ? "#f1f5f9" : "#0f172a"
        let nodeShadow = dark
            ? "drop-shadow(0 4px 12px rgba(2,6,23,0.55)) drop-shadow(0 0 1px rgba(56,189,248,0.28))"
            : "drop-shadow(0 3px 10px rgba(15,23,42,0.08))"

        let themeVars = dark
            ? ##"{"darkMode":true,"background":"transparent","fontFamily":"-apple-system,BlinkMacSystemFont,'SF Pro Text',sans-serif","fontSize":"13.5px","primaryColor":"#151c2c","primaryTextColor":"#f1f5f9","primaryBorderColor":"#38bdf8","secondaryColor":"#131926","secondaryTextColor":"#e2e8f0","secondaryBorderColor":"#6366f1","tertiaryColor":"#111622","tertiaryTextColor":"#cbd5e1","tertiaryBorderColor":"#334155","lineColor":"#38bdf8","textColor":"#e2e8f0","mainBkg":"#151c2c","nodeBorder":"#38bdf8","clusterBkg":"#0f1420","clusterBorder":"#334155","edgeLabelBackground":"#0d111a","actorBkg":"#151c2c","actorBorder":"#38bdf8","actorTextColor":"#f1f5f9","signalColor":"#7dd3fc","signalTextColor":"#e2e8f0"}"##
            : ##"{"darkMode":false,"background":"transparent","fontFamily":"-apple-system,BlinkMacSystemFont,'SF Pro Text',sans-serif","fontSize":"13.5px","primaryColor":"#f0f7ff","primaryTextColor":"#0f172a","primaryBorderColor":"#0284c7","secondaryColor":"#f5f3ff","secondaryTextColor":"#1e1b4b","secondaryBorderColor":"#6366f1","tertiaryColor":"#f8fafc","tertiaryTextColor":"#334155","tertiaryBorderColor":"#cbd5e1","lineColor":"#0284c7","textColor":"#0f172a","mainBkg":"#f0f7ff","nodeBorder":"#0284c7","clusterBkg":"#f8fafc","clusterBorder":"#cbd5e1","edgeLabelBackground":"#ffffff","actorBkg":"#f0f7ff","actorBorder":"#0284c7","actorTextColor":"#0f172a","signalColor":"#0369a1","signalTextColor":"#0f172a"}"##

        let svgRule = fitToWidth
            ? "svg{max-width:100%!important;width:auto!important;height:auto!important;display:block;overflow:visible}"
            : "svg{max-width:none!important;height:auto!important;display:block;overflow:visible}"

        return """
        <!doctype html><html><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1.0">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' file: 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
        <style>
        html,body{margin:0;padding:0;width:100%;background-color:\(bg);background-image:radial-gradient(\(dot) 1px,transparent 1px);background-size:18px 18px;color:\(fg);font:13.5px -apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased}
        #diagram{padding:20px;box-sizing:border-box;display:flex;justify-content:center;align-items:flex-start;width:100%}
        \(svgRule)
        .node rect,.node polygon,.node path{rx:10px;ry:10px;stroke-width:1.45px;filter:\(nodeShadow)}
        .cluster rect{rx:14px;ry:14px;stroke-width:1.15px;stroke-dasharray:5 4}
        .edgePath path.path,.flowchart-link{stroke-width:1.65px;stroke-linecap:round}
        .edgeLabel{font-size:12px;font-weight:500}
        a{pointer-events:none}
        </style>
        <script src="mermaid.min.js"></script>
        </head><body><div id="diagram"></div><script>
        const source = \(literal);
        function post(status, w, h) {
          try {
            window.webkit.messageHandlers.nolaMermaid.postMessage({ status, width: Math.ceil(w || 0), height: Math.ceil(h || 0) });
          } catch {}
        }
        try {
          mermaid.initialize({
            startOnLoad: false,
            securityLevel: 'strict',
            look: 'neo',
            theme: 'base',
            themeVariables: \(themeVars),
            suppressErrorRendering: true,
            flowchart: { htmlLabels: false, curve: 'basis', nodeSpacing: 44, rankSpacing: 52, padding: 14, useMaxWidth: \(fitToWidth ? "true" : "false") },
            sequence: { useMaxWidth: \(fitToWidth ? "true" : "false"), actorMargin: 48, boxMargin: 10, mirrorActors: false }
          });
          mermaid.render('nola-m11', source).then(result => {
            const el = document.getElementById('diagram');
            el.innerHTML = result.svg;
            const svg = el.querySelector('svg');
            if (svg && \(fitToWidth ? "true" : "false")) {
              const vb = svg.viewBox && svg.viewBox.baseVal;
              if (vb && vb.width > 0 && vb.height > 0) {
                svg.style.aspectRatio = vb.width + ' / ' + vb.height;
              }
            }
            requestAnimationFrame(() => {
              const rect = el.getBoundingClientRect();
              const svgRect = svg ? svg.getBoundingClientRect() : rect;
              post('ready', Math.max(rect.width, svgRect.width + 40), Math.max(rect.height, svgRect.height + 40));
            });
          }).catch(() => post('failed', 0, 0));
        } catch {
          post('failed', 0, 0);
        }
        </script></body></html>
        """
    }
}

#if os(macOS)
/// Non-scroll-stealing WKWebView for macOS so trackpad scrolling passes smoothly to the chat transcript.
private final class NonScrollingMermaidWKWebView: WKWebView {
    var allowsScrollWheel = false
    override func scrollWheel(with event: NSEvent) {
        if allowsScrollWheel {
            super.scrollWheel(with: event)
        } else {
            nextResponder?.scrollWheel(with: event)
        }
    }
}

private struct AppleMermaidV11WebView: NSViewRepresentable {
    let html: String
    let baseURL: URL?
    let allowsScroll: Bool
    let onStatus: @MainActor (String, CGFloat, CGFloat) -> Void

    func makeNSView(context: Context) -> NonScrollingMermaidWKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = NonScrollingMermaidWKWebView(frame: .zero, configuration: config)
        webView.allowsScrollWheel = allowsScroll
        webView.setValue(false, forKey: "drawsBackground")
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: baseURL)
        return webView
    }

    func updateNSView(_ webView: NonScrollingMermaidWKWebView, context: Context) {
        webView.allowsScrollWheel = allowsScroll
        context.coordinator.onStatus = onStatus
        guard context.coordinator.lastHTML != html else { return }
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: baseURL)
    }

    static func dismantleNSView(_ webView: NonScrollingMermaidWKWebView, coordinator: Coordinator) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var onStatus: @MainActor (String, CGFloat, CGFloat) -> Void
        init(onStatus: @escaping @MainActor (String, CGFloat, CGFloat) -> Void) {
            self.onStatus = onStatus
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any],
                  let status = body["status"] as? String else { return }
            let w = (body["width"] as? NSNumber)?.doubleValue ?? 0
            let h = (body["height"] as? NSNumber)?.doubleValue ?? 0
            let callback = onStatus
            Task { @MainActor in
                callback(status, CGFloat(w), CGFloat(h))
            }
        }

        func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            decisionHandler(navigationAction.navigationType == .other ? .allow : .cancel)
        }
    }
}
#elseif os(iOS)
private struct AppleMermaidV11WebView: UIViewRepresentable {
    let html: String
    let baseURL: URL?
    let allowsScroll: Bool
    let onStatus: @MainActor (String, CGFloat, CGFloat) -> Void

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.isScrollEnabled = allowsScroll
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: baseURL)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        webView.scrollView.isScrollEnabled = allowsScroll
        context.coordinator.onStatus = onStatus
        guard context.coordinator.lastHTML != html else { return }
        context.coordinator.lastHTML = html
        webView.loadHTMLString(html, baseURL: baseURL)
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var onStatus: @MainActor (String, CGFloat, CGFloat) -> Void
        init(onStatus: @escaping @MainActor (String, CGFloat, CGFloat) -> Void) {
            self.onStatus = onStatus
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any],
                  let status = body["status"] as? String else { return }
            let w = (body["width"] as? NSNumber)?.doubleValue ?? 0
            let h = (body["height"] as? NSNumber)?.doubleValue ?? 0
            let callback = onStatus
            Task { @MainActor in
                callback(status, CGFloat(w), CGFloat(h))
            }
        }

        func webView(
            _ webView: WKWebView,
            decidePolicyFor navigationAction: WKNavigationAction,
            decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void
        ) {
            decisionHandler(navigationAction.navigationType == .other ? .allow : .cancel)
        }
    }
}
#endif

struct AppleMermaidV11DiagramView: View {
    let source: String
    @Environment(\.colorScheme) private var colorScheme
    @State private var measuredHeight: CGFloat = 240
    @State private var failed = false
    @State private var zoom: CGFloat = 1.0
    @State private var copied = false
    @State private var isExpanded = false

    private var baseURL: URL? {
        AppleMermaidV11Support.bundledScriptURL?.deletingLastPathComponent()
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
        if failed {
            Text(source)
                .font(.system(size: 12, design: .monospaced))
                .textSelection(.enabled)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(12)
                .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        } else {
            let html = AppleMermaidV11Support.htmlDocument(source: source, dark: colorScheme == .dark, fitToWidth: true)
            let displayHeight = min(840, max(190, measuredHeight))
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    Label("Mermaid", systemImage: "point.3.connected.trianglepath.dotted")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)

                    Button {
                        zoom = max(0.7, zoom - 0.15)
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
                        isExpanded = true
                    } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 10.5, weight: .medium))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 4)

                    Button {
                        copySource()
                    } label: {
                        Label(
                            copied ? String(localized: "Copied") : String(localized: "Copy"),
                            systemImage: copied ? "checkmark" : "doc.on.doc"
                        )
                        .font(.system(size: 10.5, weight: .medium))
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(copied ? Color.green : Color.secondary)
                    .padding(.leading, 4)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(0.038))

                Divider().opacity(0.5)

                if zoom == 1.0 {
                    AppleMermaidV11WebView(
                        html: html,
                        baseURL: baseURL,
                        allowsScroll: false,
                        onStatus: { status, _, h in
                            if status == "failed" {
                                failed = true
                            } else if status == "ready", h > 0 {
                                measuredHeight = h
                            }
                        }
                    )
                    .frame(maxWidth: .infinity)
                    .frame(height: displayHeight)
                } else {
                    ScrollView([.horizontal, .vertical], showsIndicators: true) {
                        AppleMermaidV11WebView(
                            html: html,
                            baseURL: baseURL,
                            allowsScroll: false,
                            onStatus: { status, _, h in
                                if status == "failed" {
                                    failed = true
                                } else if status == "ready", h > 0 {
                                    measuredHeight = h
                                }
                            }
                        )
                        .frame(minWidth: 640 * zoom, minHeight: displayHeight * zoom)
                    }
                    .frame(height: min(680, displayHeight * zoom))
                }
            }
            .background(Color.primary.opacity(0.02), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(Color.primary.opacity(0.10), lineWidth: 0.75)
            }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .onChange(of: source) { _, _ in
                failed = false
                zoom = 1.0
            }
            .sheet(isPresented: $isExpanded) {
                let modalHTML = AppleMermaidV11Support.htmlDocument(source: source, dark: colorScheme == .dark, fitToWidth: false)
                VStack(spacing: 0) {
                    HStack(spacing: 10) {
                        Label("Mermaid", systemImage: "point.3.connected.trianglepath.dotted")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(.secondary)
                        Spacer(minLength: 0)
                        Button {
                            copySource()
                        } label: {
                            Label(
                                copied ? String(localized: "Copied") : String(localized: "Copy"),
                                systemImage: copied ? "checkmark" : "doc.on.doc"
                            )
                            .font(.system(size: 12, weight: .medium))
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(copied ? Color.green : Color.secondary)

                        Button(String(localized: "Close")) {
                            isExpanded = false
                        }
                        .keyboardShortcut(.cancelAction)
                    }
                    .padding(.horizontal, 16)
                    .padding(.vertical, 10)
                    .background(Color.primary.opacity(0.035))

                    Divider()

                    AppleMermaidV11WebView(
                        html: modalHTML,
                        baseURL: baseURL,
                        allowsScroll: true,
                        onStatus: { _, _, _ in }
                    )
                }
                #if os(macOS)
                .frame(minWidth: 860, idealWidth: 1080, minHeight: 580, idealHeight: 760)
                #endif
            }
        }
    }
}

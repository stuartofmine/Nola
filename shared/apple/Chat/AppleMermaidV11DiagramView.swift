// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared macOS & iOS offline Mermaid v11 Neo tech-theme renderer with automatic
//   classDef/style stripping, exact viewBox fit-to-width sizing, instant JS zoom (no reload),
//   copy, and fullscreen viewer (fullScreenCover on iOS, resizable sheet on macOS).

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

    static func htmlDocument(source: String, dark: Bool, interactiveViewport: Bool) -> String {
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

        let viewportMeta = interactiveViewport
            ? "width=device-width, initial-scale=1.0, minimum-scale=0.4, maximum-scale=4.0, user-scalable=yes"
            : "width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no"

        return """
        <!doctype html><html><head><meta charset="utf-8">
        <meta name="viewport" content="\(viewportMeta)">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' file: 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
        <style>
        html,body{margin:0;padding:0;width:100%;min-height:100%;background-color:\(bg);background-image:radial-gradient(\(dot) 1px,transparent 1px);background-size:18px 18px;color:\(fg);font:13.5px -apple-system,BlinkMacSystemFont,"SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased;overflow-x:auto;overflow-y:\(interactiveViewport ? "auto" : "auto");-webkit-overflow-scrolling:touch}
        #stage{padding:16px;box-sizing:border-box;min-width:100%;display:flex;justify-content:center;align-items:flex-start}
        #diagram{display:inline-block;line-height:0}
        #diagram svg{display:block;max-width:none!important;overflow:visible}
        .node rect,.node polygon,.node path{rx:10px;ry:10px;stroke-width:1.45px;filter:\(nodeShadow)}
        .cluster rect{rx:14px;ry:14px;stroke-width:1.15px;stroke-dasharray:5 4}
        .edgePath path.path,.flowchart-link{stroke-width:1.65px;stroke-linecap:round}
        .edgeLabel{font-size:12px;font-weight:500}
        a{pointer-events:none}
        </style>
        <script src="mermaid.min.js"></script>
        </head><body><div id="stage"><div id="diagram"></div></div><script>
        const source = \(literal);
        let intrinsicW = 0, intrinsicH = 0, currentZoom = 1.0;

        function post(status, w, h) {
          try {
            window.webkit.messageHandlers.nolaMermaid.postMessage({
              status,
              width: Math.ceil(w || 0),
              height: Math.ceil(h || 0)
            });
          } catch {}
        }

        function applyLayout(zoom) {
          currentZoom = Math.max(0.5, Math.min(3.0, Number(zoom) || 1.0));
          const svg = document.querySelector('#diagram svg');
          if (!svg || intrinsicW <= 0 || intrinsicH <= 0) return;
          const viewportW = Math.max(240, (window.innerWidth || document.documentElement.clientWidth || 340) - 32);
          // At zoom 1.0, fit cleanly inside the viewport width without ever upscaling tiny graphs excessively
          const baseScale = Math.min(1.0, viewportW / intrinsicW);
          const w = Math.max(120, Math.round(intrinsicW * baseScale * currentZoom));
          const h = Math.max(100, Math.round(intrinsicH * baseScale * currentZoom));
          svg.setAttribute('width', String(w));
          svg.setAttribute('height', String(h));
          svg.style.width = w + 'px';
          svg.style.height = h + 'px';
          svg.style.maxWidth = 'none';
          const stage = document.getElementById('stage');
          stage.style.justifyContent = w <= viewportW ? 'center' : 'flex-start';
          post('ready', w + 32, h + 32);
        }

        window.__setZoom = function(z) { applyLayout(z); };
        window.addEventListener('resize', () => applyLayout(currentZoom));

        try {
          mermaid.initialize({
            startOnLoad: false,
            securityLevel: 'strict',
            look: 'neo',
            theme: 'base',
            themeVariables: \(themeVars),
            suppressErrorRendering: true,
            flowchart: { htmlLabels: false, curve: 'basis', nodeSpacing: 40, rankSpacing: 48, padding: 14, useMaxWidth: false },
            sequence: { useMaxWidth: false, actorMargin: 44, boxMargin: 10, mirrorActors: false }
          });
          mermaid.render('nola-m11', source).then(result => {
            const el = document.getElementById('diagram');
            el.innerHTML = result.svg;
            const svg = el.querySelector('svg');
            if (svg) {
              const vb = svg.viewBox && svg.viewBox.baseVal;
              if (vb && vb.width > 0 && vb.height > 0) {
                intrinsicW = vb.width;
                intrinsicH = vb.height;
              } else {
                const r = svg.getBoundingClientRect();
                intrinsicW = r.width || 480;
                intrinsicH = r.height || 260;
                svg.setAttribute('viewBox', '0 0 ' + intrinsicW + ' ' + intrinsicH);
              }
              svg.removeAttribute('style');
            }
            requestAnimationFrame(() => applyLayout(currentZoom));
          }).catch(() => post('failed', 0, 0));
        } catch {
          post('failed', 0, 0);
        }
        </script></body></html>
        """
    }
}

#if os(macOS)
/// Non-scroll-stealing WKWebView for macOS when diagram fits at 100% zoom.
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
    let zoom: CGFloat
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
        context.coordinator.lastZoom = zoom
        webView.loadHTMLString(html, baseURL: baseURL)
        return webView
    }

    func updateNSView(_ webView: NonScrollingMermaidWKWebView, context: Context) {
        webView.allowsScrollWheel = allowsScroll
        context.coordinator.onStatus = onStatus
        if context.coordinator.lastHTML != html {
            context.coordinator.lastHTML = html
            context.coordinator.lastZoom = zoom
            webView.loadHTMLString(html, baseURL: baseURL)
        } else if abs(context.coordinator.lastZoom - zoom) > 0.001 {
            context.coordinator.lastZoom = zoom
            webView.evaluateJavaScript("window.__setZoom && window.__setZoom(\(zoom));", completionHandler: nil)
        }
    }

    static func dismantleNSView(_ webView: NonScrollingMermaidWKWebView, coordinator: Coordinator) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var lastZoom: CGFloat = 1.0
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
    let zoom: CGFloat
    let allowsScroll: Bool
    let allowsPinchZoom: Bool
    let onStatus: @MainActor (String, CGFloat, CGFloat) -> Void

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.isScrollEnabled = allowsScroll
        webView.scrollView.bouncesZoom = allowsPinchZoom
        webView.scrollView.showsHorizontalScrollIndicator = allowsScroll
        webView.scrollView.showsVerticalScrollIndicator = allowsScroll
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        context.coordinator.lastZoom = zoom
        webView.loadHTMLString(html, baseURL: baseURL)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        webView.scrollView.isScrollEnabled = allowsScroll
        webView.scrollView.showsHorizontalScrollIndicator = allowsScroll
        webView.scrollView.showsVerticalScrollIndicator = allowsScroll
        context.coordinator.onStatus = onStatus
        if context.coordinator.lastHTML != html {
            context.coordinator.lastHTML = html
            context.coordinator.lastZoom = zoom
            webView.loadHTMLString(html, baseURL: baseURL)
        } else if abs(context.coordinator.lastZoom - zoom) > 0.001 {
            context.coordinator.lastZoom = zoom
            webView.evaluateJavaScript("window.__setZoom && window.__setZoom(\(zoom));", completionHandler: nil)
        }
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var lastZoom: CGFloat = 1.0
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
    @State private var modalZoom: CGFloat = 1.0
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

    @ViewBuilder
    private func fullscreenViewer() -> some View {
        let modalHTML = AppleMermaidV11Support.htmlDocument(
            source: source,
            dark: colorScheme == .dark,
            interactiveViewport: true
        )
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Label("Mermaid", systemImage: "point.3.connected.trianglepath.dotted")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)

                Button {
                    modalZoom = max(0.6, (modalZoom - 0.2 * 1).rounded(toPlaces: 2))
                } label: {
                    Image(systemName: "minus")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(minWidth: 28, minHeight: 28)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)

                Button("\(Int((modalZoom * 100).rounded()))%") {
                    modalZoom = 1.0
                }
                .font(.system(size: 12, weight: .medium).monospacedDigit())
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)

                Button {
                    modalZoom = min(2.6, (modalZoom + 0.2).rounded(toPlaces: 2))
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(minWidth: 28, minHeight: 28)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)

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

            #if os(iOS)
            AppleMermaidV11WebView(
                html: modalHTML,
                baseURL: baseURL,
                zoom: modalZoom,
                allowsScroll: true,
                allowsPinchZoom: true,
                onStatus: { _, _, _ in }
            )
            #else
            AppleMermaidV11WebView(
                html: modalHTML,
                baseURL: baseURL,
                zoom: modalZoom,
                allowsScroll: true,
                onStatus: { _, _, _ in }
            )
            #endif
        }
        #if os(macOS)
        .frame(minWidth: 860, idealWidth: 1080, minHeight: 580, idealHeight: 760)
        #endif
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
            let html = AppleMermaidV11Support.htmlDocument(
                source: source,
                dark: colorScheme == .dark,
                interactiveViewport: false
            )
            #if os(iOS)
            let maxInlineHeight: CGFloat = 520
            #else
            let maxInlineHeight: CGFloat = 840
            #endif
            let displayHeight = min(maxInlineHeight, max(190, measuredHeight))
            let needsInlineScroll = zoom > 1.01 || measuredHeight > maxInlineHeight

            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    Label("Mermaid", systemImage: "point.3.connected.trianglepath.dotted")
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)

                    Button {
                        zoom = max(0.6, (zoom - 0.2).rounded(toPlaces: 2))
                    } label: {
                        Image(systemName: "minus")
                            .font(.system(size: 10, weight: .semibold))
                            .frame(minWidth: 24, minHeight: 24)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button("\(Int((zoom * 100).rounded()))%") {
                        zoom = 1.0
                    }
                    .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button {
                        zoom = min(2.4, (zoom + 0.2).rounded(toPlaces: 2))
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 10, weight: .semibold))
                            .frame(minWidth: 24, minHeight: 24)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button {
                        modalZoom = 1.0
                        isExpanded = true
                    } label: {
                        Image(systemName: "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 10.5, weight: .medium))
                            .frame(minWidth: 24, minHeight: 24)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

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

                #if os(iOS)
                AppleMermaidV11WebView(
                    html: html,
                    baseURL: baseURL,
                    zoom: zoom,
                    allowsScroll: needsInlineScroll,
                    allowsPinchZoom: false,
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
                #else
                AppleMermaidV11WebView(
                    html: html,
                    baseURL: baseURL,
                    zoom: zoom,
                    allowsScroll: needsInlineScroll,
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
                #endif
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
            #if os(iOS)
            .fullScreenCover(isPresented: $isExpanded) {
                fullscreenViewer()
            }
            #else
            .sheet(isPresented: $isExpanded) {
                fullscreenViewer()
            }
            #endif
        }
    }
}

private extension CGFloat {
    func rounded(toPlaces places: Int) -> CGFloat {
        let divisor = pow(10.0, CGFloat(places))
        return (self * divisor).rounded() / divisor
    }
}

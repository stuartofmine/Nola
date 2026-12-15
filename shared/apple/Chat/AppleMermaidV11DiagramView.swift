// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Shared macOS & iOS offline Mermaid v11 Neo tech-theme renderer with automatic
//   classDef/style stripping, crisp HTML-label layout, GPU-accelerated pan/zoom canvas
//   (drag-to-pan, cursor-anchored pinch / Cmd+scroll zoom, Fit & 1:1 controls, double-click toggle),
//   zero layout-recursion height stability, copy, and fullscreen viewer.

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
        let labelBg = dark ? "rgba(13,17,26,0.92)" : "rgba(255,255,255,0.94)"

        let themeVars = dark
            ? ##"{"darkMode":true,"background":"transparent","fontFamily":"-apple-system,BlinkMacSystemFont,'PingFang SC','SF Pro Text',sans-serif","fontSize":"13.5px","primaryColor":"#151c2c","primaryTextColor":"#f1f5f9","primaryBorderColor":"#38bdf8","secondaryColor":"#131926","secondaryTextColor":"#e2e8f0","secondaryBorderColor":"#6366f1","tertiaryColor":"#111622","tertiaryTextColor":"#cbd5e1","tertiaryBorderColor":"#334155","lineColor":"#38bdf8","textColor":"#e2e8f0","mainBkg":"#151c2c","nodeBorder":"#38bdf8","clusterBkg":"#0f1420","clusterBorder":"#334155","edgeLabelBackground":"#0d111a","actorBkg":"#151c2c","actorBorder":"#38bdf8","actorTextColor":"#f1f5f9","signalColor":"#7dd3fc","signalTextColor":"#e2e8f0"}"##
            : ##"{"darkMode":false,"background":"transparent","fontFamily":"-apple-system,BlinkMacSystemFont,'PingFang SC','SF Pro Text',sans-serif","fontSize":"13.5px","primaryColor":"#f0f7ff","primaryTextColor":"#0f172a","primaryBorderColor":"#0284c7","secondaryColor":"#f5f3ff","secondaryTextColor":"#1e1b4b","secondaryBorderColor":"#6366f1","tertiaryColor":"#f8fafc","tertiaryTextColor":"#334155","tertiaryBorderColor":"#cbd5e1","lineColor":"#0284c7","textColor":"#0f172a","mainBkg":"#f0f7ff","nodeBorder":"#0284c7","clusterBkg":"#f8fafc","clusterBorder":"#cbd5e1","edgeLabelBackground":"#ffffff","actorBkg":"#f0f7ff","actorBorder":"#0284c7","actorTextColor":"#0f172a","signalColor":"#0369a1","signalTextColor":"#0f172a"}"##

        let isModalJS = interactiveViewport ? "true" : "false"

        return """
        <!doctype html><html><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' file: 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
        <style>
        *{box-sizing:border-box}
        html,body{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background-color:\(bg);background-image:radial-gradient(\(dot) 1px,transparent 1px);background-size:18px 18px;color:\(fg);font:13.5px -apple-system,BlinkMacSystemFont,"PingFang SC","SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased;user-select:none;-webkit-user-select:none}
        #viewport{position:fixed;inset:0;overflow:hidden;cursor:grab;touch-action:none}
        #viewport.dragging{cursor:grabbing}
        #canvas{position:absolute;left:0;top:0;transform-origin:0 0;will-change:transform}
        #diagram{display:inline-block;line-height:0}
        #diagram svg{display:block;max-width:none!important;overflow:visible}
        .node rect,.node polygon{rx:10px;ry:10px;stroke-width:1.45px}
        .cluster rect{rx:14px;ry:14px;stroke-width:1.15px;stroke-dasharray:5 4}
        .edgePath path.path,.flowchart-link{stroke-width:1.65px;stroke-linecap:round}
        .nodeLabel,.label,.cluster-label{font-family:-apple-system,BlinkMacSystemFont,"PingFang SC","SF Pro Text",system-ui,sans-serif;line-height:1.35;color:\(fg)}
        .edgeLabel{font-size:12px;font-weight:500;line-height:1.25}
        .edgeLabel rect,.edgeLabel .labelBkg{background:\(labelBg)!important;fill:\(labelBg)!important;rx:4px;ry:4px}
        foreignObject{overflow:visible}
        a{pointer-events:none}
        </style>
        <script src="mermaid.min.js"></script>
        </head><body>
        <div id="viewport"><div id="canvas"><div id="diagram"></div></div></div>
        <script>
        const source = \(literal);
        const isModal = \(isModalJS);
        const viewport = document.getElementById('viewport');
        const canvas = document.getElementById('canvas');
        const diagram = document.getElementById('diagram');

        let intrinsicW = 0, intrinsicH = 0;
        let scale = 1.0, fitScale = 1.0, tx = 0, ty = 0;
        let hasReportedReady = false;
        let userInteracted = false;
        let zoomPostScheduled = false;

        function postMessage(payload) {
          try {
            window.webkit.messageHandlers.nolaMermaid.postMessage(payload);
          } catch {}
        }

        function scheduleZoomSync() {
          if (zoomPostScheduled) return;
          zoomPostScheduled = true;
          requestAnimationFrame(() => {
            zoomPostScheduled = false;
            postMessage({
              status: 'zoom',
              scale: Math.round(scale * 100),
              fitScale: Math.round(fitScale * 100),
              width: Math.ceil(intrinsicW),
              height: Math.ceil(intrinsicH)
            });
          });
        }

        function minScale() {
          return Math.max(0.15, Math.min(0.4, fitScale * 0.5));
        }

        function maxScale() {
          return 4.0;
        }

        function clampTranslation() {
          const vpW = viewport.clientWidth || window.innerWidth || 600;
          const vpH = viewport.clientHeight || window.innerHeight || 360;
          const scaledW = intrinsicW * scale;
          const scaledH = intrinsicH * scale;
          const margin = Math.min(80, Math.max(36, Math.min(vpW, vpH) * 0.2));

          if (scaledW <= vpW - 24) {
            tx = (vpW - scaledW) / 2;
          } else {
            tx = Math.min(vpW - margin, Math.max(margin - scaledW, tx));
          }
          if (scaledH <= vpH - 24) {
            ty = (vpH - scaledH) / 2;
          } else {
            ty = Math.min(vpH - margin, Math.max(margin - scaledH, ty));
          }
        }

        function applyTransform(syncZoom = true) {
          if (intrinsicW <= 0 || intrinsicH <= 0) return;
          clampTranslation();
          canvas.style.transform = `translate3d(${tx.toFixed(2)}px, ${ty.toFixed(2)}px, 0) scale(${scale.toFixed(4)})`;
          if (syncZoom) scheduleZoomSync();
        }

        function computeFitScale(vpW, vpH) {
          const pad = isModal ? 40 : 28;
          const availW = Math.max(120, vpW - pad * 2);
          const availH = Math.max(120, vpH - pad * 2);
          return Math.min(1.0, availW / intrinsicW, availH / intrinsicH);
        }

        function fitToViewport(resetInteraction = true) {
          if (intrinsicW <= 0 || intrinsicH <= 0) return;
          const vpW = viewport.clientWidth || window.innerWidth || 600;
          const vpH = viewport.clientHeight || window.innerHeight || 360;
          fitScale = computeFitScale(vpW, vpH);
          scale = fitScale;
          tx = (vpW - intrinsicW * scale) / 2;
          ty = (vpH - intrinsicH * scale) / 2;
          if (resetInteraction) userInteracted = false;
          applyTransform(true);
        }

        function zoomAt(nextScale, cx, cy) {
          if (intrinsicW <= 0 || intrinsicH <= 0) return;
          const clamped = Math.max(minScale(), Math.min(maxScale(), nextScale));
          if (Math.abs(clamped - scale) < 0.0005) return;
          const ratio = clamped / scale;
          tx = cx - (cx - tx) * ratio;
          ty = cy - (cy - ty) * ratio;
          scale = clamped;
          userInteracted = true;
          applyTransform(true);
        }

        function setActualSize() {
          if (intrinsicW <= 0 || intrinsicH <= 0) return;
          const vpW = viewport.clientWidth || window.innerWidth || 600;
          const vpH = viewport.clientHeight || window.innerHeight || 360;
          const pad = isModal ? 32 : 20;
          scale = 1.0;
          tx = intrinsicW <= vpW - pad * 2 ? (vpW - intrinsicW) / 2 : pad;
          ty = intrinsicH <= vpH - pad * 2 ? (vpH - intrinsicH) / 2 : pad;
          userInteracted = true;
          applyTransform(true);
        }

        window.__zoomStep = function(factor) {
          const vpW = viewport.clientWidth || window.innerWidth || 600;
          const vpH = viewport.clientHeight || window.innerHeight || 360;
          zoomAt(scale * factor, vpW / 2, vpH / 2);
        };

        window.__zoomBy = function(factor, cx, cy) {
          zoomAt(scale * factor, cx, cy);
        };

        window.__fit = function() {
          fitToViewport(true);
        };

        window.__actualSize = function() {
          setActualSize();
        };

        // Drag-to-pan (mouse & touch single-finger) + two-finger pinch on touch
        const activePointers = new Map();
        let dragStartX = 0, dragStartY = 0, dragOriginTx = 0, dragOriginTy = 0;
        let isDragging = false;
        let pinchStartDist = 0, pinchStartScale = 1.0, pinchCenterX = 0, pinchCenterY = 0;

        viewport.addEventListener('pointerdown', (e) => {
          if (e.button !== 0 && e.pointerType === 'mouse') return;
          viewport.setPointerCapture(e.pointerId);
          activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
          if (activePointers.size === 1) {
            isDragging = true;
            viewport.classList.add('dragging');
            dragStartX = e.clientX;
            dragStartY = e.clientY;
            dragOriginTx = tx;
            dragOriginTy = ty;
          } else if (activePointers.size === 2) {
            isDragging = false;
            viewport.classList.remove('dragging');
            const pts = Array.from(activePointers.values());
            pinchStartDist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
            pinchStartScale = scale;
            pinchCenterX = (pts[0].x + pts[1].x) / 2;
            pinchCenterY = (pts[0].y + pts[1].y) / 2;
          }
        });

        viewport.addEventListener('pointermove', (e) => {
          if (!activePointers.has(e.pointerId)) return;
          activePointers.set(e.pointerId, { x: e.clientX, y: e.clientY });
          if (activePointers.size === 2) {
            const pts = Array.from(activePointers.values());
            const dist = Math.hypot(pts[1].x - pts[0].x, pts[1].y - pts[0].y) || 1;
            const cx = (pts[0].x + pts[1].x) / 2;
            const cy = (pts[0].y + pts[1].y) / 2;
            zoomAt(pinchStartScale * (dist / pinchStartDist), cx, cy);
            return;
          }
          if (!isDragging) return;
          const dx = e.clientX - dragStartX;
          const dy = e.clientY - dragStartY;
          if (Math.abs(dx) > 2 || Math.abs(dy) > 2) userInteracted = true;
          tx = dragOriginTx + dx;
          ty = dragOriginTy + dy;
          applyTransform(false);
        });

        function endPointer(e) {
          activePointers.delete(e.pointerId);
          if (activePointers.size === 0) {
            isDragging = false;
            viewport.classList.remove('dragging');
          } else if (activePointers.size === 1) {
            const pt = Array.from(activePointers.values())[0];
            isDragging = true;
            dragStartX = pt.x;
            dragStartY = pt.y;
            dragOriginTx = tx;
            dragOriginTy = ty;
          }
        }
        viewport.addEventListener('pointerup', endPointer);
        viewport.addEventListener('pointercancel', endPointer);

        // Double-click toggles between Fit and 1:1 (or 1.5x if already >= 1:1) anchored at cursor
        viewport.addEventListener('dblclick', (e) => {
          e.preventDefault();
          const nearFit = Math.abs(scale - fitScale) < 0.04;
          if (nearFit) {
            const target = fitScale < 0.85 ? 1.0 : Math.min(2.0, fitScale * 1.6);
            zoomAt(target, e.clientX, e.clientY);
          } else {
            fitToViewport(true);
          }
        });

        // Wheel handling: Ctrl/Cmd + Wheel zooms around cursor; in modal, regular wheel pans smoothly
        viewport.addEventListener('wheel', (e) => {
          if (e.ctrlKey || e.metaKey) {
            e.preventDefault();
            const factor = Math.exp(-e.deltaY * 0.008);
            zoomAt(scale * factor, e.clientX, e.clientY);
          } else if (isModal) {
            e.preventDefault();
            tx -= e.deltaX;
            ty -= e.deltaY;
            userInteracted = true;
            applyTransform(false);
          }
        }, { passive: false });

        window.addEventListener('resize', () => {
          if (intrinsicW <= 0 || intrinsicH <= 0) return;
          const vpW = viewport.clientWidth || window.innerWidth || 600;
          const vpH = viewport.clientHeight || window.innerHeight || 360;
          fitScale = computeFitScale(vpW, vpH);
          if (!userInteracted) {
            fitToViewport(false);
          } else {
            applyTransform(true);
          }
        });

        try {
          mermaid.initialize({
            startOnLoad: false,
            securityLevel: 'strict',
            look: 'neo',
            theme: 'base',
            themeVariables: \(themeVars),
            suppressErrorRendering: true,
            flowchart: { htmlLabels: true, curve: 'basis', nodeSpacing: 44, rankSpacing: 52, padding: 14, useMaxWidth: false },
            sequence: { useMaxWidth: false, actorMargin: 44, boxMargin: 10, mirrorActors: false }
          });
          mermaid.render('nola-m11', source).then(result => {
            diagram.innerHTML = result.svg;
            const svg = diagram.querySelector('svg');
            if (svg) {
              svg.removeAttribute('style');
              const vb = svg.viewBox && svg.viewBox.baseVal;
              if (vb && vb.width > 0 && vb.height > 0) {
                intrinsicW = vb.width;
                intrinsicH = vb.height;
              } else {
                const r = svg.getBoundingClientRect();
                intrinsicW = r.width || 640;
                intrinsicH = r.height || 320;
                svg.setAttribute('viewBox', `0 0 ${intrinsicW} ${intrinsicH}`);
              }
              svg.setAttribute('width', String(Math.ceil(intrinsicW)));
              svg.setAttribute('height', String(Math.ceil(intrinsicH)));
              svg.style.width = Math.ceil(intrinsicW) + 'px';
              svg.style.height = Math.ceil(intrinsicH) + 'px';
            }
            requestAnimationFrame(() => {
              const vpW = viewport.clientWidth || window.innerWidth || 680;
              if (!isModal && !hasReportedReady) {
                hasReportedReady = true;
                const widthFit = Math.min(1.0, Math.max(240, vpW - 56) / Math.max(1, intrinsicW));
                const idealH = Math.min(540, Math.max(240, Math.ceil(intrinsicH * widthFit) + 48));
                postMessage({
                  status: 'ready',
                  width: Math.ceil(intrinsicW),
                  height: idealH
                });
              }
              fitToViewport(true);
            });
          }).catch(() => postMessage({ status: 'failed', width: 0, height: 0 }));
        } catch {
          postMessage({ status: 'failed', width: 0, height: 0 });
        }
        </script></body></html>
        """
    }
}

private enum MermaidViewportAction: Equatable {
    case zoomIn
    case zoomOut
    case fit
    case actualSize
}

private struct MermaidViewportCommand: Equatable {
    let id = UUID()
    let action: MermaidViewportAction
}

#if os(macOS)
/// WKWebView tailored for macOS Mermaid diagrams:
/// - Supports native trackpad pinch-to-zoom (`magnify(with:)`) anchored at cursor.
/// - In inline mode, passes regular scroll-wheel events to the parent chat `ScrollView`
///   so scrolling never gets hijacked, while letting `Cmd/Ctrl + Scroll` zoom smoothly.
/// - In fullscreen modal mode, captures scroll-wheel events for smooth 2D panning & zoom.
private final class InteractiveMermaidWKWebView: WKWebView {
    var isModalViewport = false

    override func scrollWheel(with event: NSEvent) {
        let isZoomModifier = event.modifierFlags.contains(.command) || event.modifierFlags.contains(.control)
        if isModalViewport || isZoomModifier {
            super.scrollWheel(with: event)
        } else {
            nextResponder?.scrollWheel(with: event)
        }
    }

    override func magnify(with event: NSEvent) {
        let location = convert(event.locationInWindow, from: nil)
        let cx = location.x
        let cy = isFlipped ? location.y : (bounds.height - location.y)
        let factor = max(0.5, min(2.0, 1.0 + event.magnification))
        evaluateJavaScript("window.__zoomBy && window.__zoomBy(\(factor), \(cx), \(cy));", completionHandler: nil)
    }
}

private struct AppleMermaidV11WebView: NSViewRepresentable {
    let html: String
    let baseURL: URL?
    let isModal: Bool
    let command: MermaidViewportCommand?
    let onStatus: @MainActor (String, CGFloat, CGFloat, Int) -> Void

    func makeNSView(context: Context) -> InteractiveMermaidWKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = InteractiveMermaidWKWebView(frame: .zero, configuration: config)
        webView.isModalViewport = isModal
        webView.setValue(false, forKey: "drawsBackground")
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        context.coordinator.lastCommandID = command?.id
        webView.loadHTMLString(html, baseURL: baseURL)
        return webView
    }

    func updateNSView(_ webView: InteractiveMermaidWKWebView, context: Context) {
        webView.isModalViewport = isModal
        context.coordinator.onStatus = onStatus
        if context.coordinator.lastHTML != html {
            context.coordinator.lastHTML = html
            context.coordinator.lastCommandID = command?.id
            webView.loadHTMLString(html, baseURL: baseURL)
        } else if let cmd = command, context.coordinator.lastCommandID != cmd.id {
            context.coordinator.lastCommandID = cmd.id
            let js: String
            switch cmd.action {
            case .zoomIn:
                js = "window.__zoomStep && window.__zoomStep(1.25);"
            case .zoomOut:
                js = "window.__zoomStep && window.__zoomStep(0.8);"
            case .fit:
                js = "window.__fit && window.__fit();"
            case .actualSize:
                js = "window.__actualSize && window.__actualSize();"
            }
            webView.evaluateJavaScript(js, completionHandler: nil)
        }
    }

    static func dismantleNSView(_ webView: InteractiveMermaidWKWebView, coordinator: Coordinator) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var lastCommandID: UUID?
        var onStatus: @MainActor (String, CGFloat, CGFloat, Int) -> Void
        init(onStatus: @escaping @MainActor (String, CGFloat, CGFloat, Int) -> Void) {
            self.onStatus = onStatus
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any],
                  let status = body["status"] as? String else { return }
            let w = (body["width"] as? NSNumber)?.doubleValue ?? 0
            let h = (body["height"] as? NSNumber)?.doubleValue ?? 0
            let scalePct = (body["scale"] as? NSNumber)?.intValue ?? 0
            let callback = onStatus
            Task { @MainActor in
                callback(status, CGFloat(w), CGFloat(h), scalePct)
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
    let isModal: Bool
    let command: MermaidViewportCommand?
    let onStatus: @MainActor (String, CGFloat, CGFloat, Int) -> Void

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.isScrollEnabled = false
        webView.scrollView.bouncesZoom = false
        webView.navigationDelegate = context.coordinator
        context.coordinator.lastHTML = html
        context.coordinator.lastCommandID = command?.id
        webView.loadHTMLString(html, baseURL: baseURL)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        context.coordinator.onStatus = onStatus
        if context.coordinator.lastHTML != html {
            context.coordinator.lastHTML = html
            context.coordinator.lastCommandID = command?.id
            webView.loadHTMLString(html, baseURL: baseURL)
        } else if let cmd = command, context.coordinator.lastCommandID != cmd.id {
            context.coordinator.lastCommandID = cmd.id
            let js: String
            switch cmd.action {
            case .zoomIn:
                js = "window.__zoomStep && window.__zoomStep(1.25);"
            case .zoomOut:
                js = "window.__zoomStep && window.__zoomStep(0.8);"
            case .fit:
                js = "window.__fit && window.__fit();"
            case .actualSize:
                js = "window.__actualSize && window.__actualSize();"
            }
            webView.evaluateJavaScript(js, completionHandler: nil)
        }
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }

    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }

    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var lastCommandID: UUID?
        var onStatus: @MainActor (String, CGFloat, CGFloat, Int) -> Void
        init(onStatus: @escaping @MainActor (String, CGFloat, CGFloat, Int) -> Void) {
            self.onStatus = onStatus
        }

        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any],
                  let status = body["status"] as? String else { return }
            let w = (body["width"] as? NSNumber)?.doubleValue ?? 0
            let h = (body["height"] as? NSNumber)?.doubleValue ?? 0
            let scalePct = (body["scale"] as? NSNumber)?.intValue ?? 0
            let callback = onStatus
            Task { @MainActor in
                callback(status, CGFloat(w), CGFloat(h), scalePct)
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
    @State private var measuredHeight: CGFloat = 320
    @State private var failed = false
    @State private var inlineZoomPercent: Int = 100
    @State private var modalZoomPercent: Int = 100
    @State private var inlineCommand: MermaidViewportCommand?
    @State private var modalCommand: MermaidViewportCommand?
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
                Label {
                    Text(verbatim: "Mermaid")
                } icon: {
                    Image(systemName: "point.3.connected.trianglepath.dotted")
                }
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.secondary)
                Spacer(minLength: 0)

                Button {
                    modalCommand = MermaidViewportCommand(action: .zoomOut)
                } label: {
                    Image(systemName: "minus")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(minWidth: 28, minHeight: 28)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                #if os(macOS)
                .keyboardShortcut("-", modifiers: .command)
                #endif

                Button("\(modalZoomPercent)%") {
                    modalCommand = MermaidViewportCommand(action: .fit)
                }
                .font(.system(size: 12, weight: .medium).monospacedDigit())
                .frame(minWidth: 42)
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                #if os(macOS)
                .keyboardShortcut("0", modifiers: .command)
                #endif

                Button {
                    modalCommand = MermaidViewportCommand(action: .zoomIn)
                } label: {
                    Image(systemName: "plus")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(minWidth: 28, minHeight: 28)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)
                #if os(macOS)
                .keyboardShortcut("=", modifiers: .command)
                #endif

                Button {
                    modalCommand = MermaidViewportCommand(action: .actualSize)
                } label: {
                    Text(verbatim: "1:1")
                }
                .font(.system(size: 11.5, weight: .semibold).monospacedDigit())
                .padding(.horizontal, 6)
                .padding(.vertical, 3)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)

                Button {
                    modalCommand = MermaidViewportCommand(action: .fit)
                } label: {
                    Image(systemName: "viewfinder")
                        .font(.system(size: 12, weight: .medium))
                        .frame(minWidth: 28, minHeight: 28)
                }
                .buttonStyle(.plain)
                .foregroundStyle(.secondary)

                Divider()
                    .frame(height: 14)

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
                isModal: true,
                command: modalCommand,
                onStatus: { status, _, _, scalePct in
                    if status == "zoom", scalePct > 0 {
                        modalZoomPercent = scalePct
                    }
                }
            )
        }
        #if os(macOS)
        .frame(minWidth: 920, idealWidth: 1180, minHeight: 620, idealHeight: 800)
        #endif
    }

    var body: some View {
        if failed {
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    Label {
                        Text(verbatim: "Mermaid")
                    } icon: {
                        Image(systemName: "point.3.connected.trianglepath.dotted")
                    }
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    Spacer(minLength: 0)
                    Button {
                        copySource()
                    } label: {
                        Label(
                            copied ? String(localized: "Copied") : String(localized: "Copy"),
                            systemImage: copied ? "checkmark" : "doc.on.doc"
                        )
                        .font(.system(size: 10.5, weight: .medium))
                        .fixedSize(horizontal: true, vertical: false)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(copied ? Color.green : Color.secondary)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(0.038))
                Divider().opacity(0.5)
                Text(source)
                    .font(.system(size: 12, design: .monospaced))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(12)
            }
            .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .stroke(Color.primary.opacity(0.10), lineWidth: 0.75)
            }
        } else {
            let html = AppleMermaidV11Support.htmlDocument(
                source: source,
                dark: colorScheme == .dark,
                interactiveViewport: false
            )
            #if os(iOS)
            let maxInlineHeight: CGFloat = 460
            #else
            let maxInlineHeight: CGFloat = 540
            #endif
            let displayHeight = min(maxInlineHeight, max(240, measuredHeight))

            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    Label {
                        Text(verbatim: "Mermaid")
                    } icon: {
                        Image(systemName: "point.3.connected.trianglepath.dotted")
                    }
                        .font(.system(size: 10.5, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer(minLength: 0)

                    Button {
                        inlineCommand = MermaidViewportCommand(action: .zoomOut)
                    } label: {
                        Image(systemName: "minus")
                            .font(.system(size: 10, weight: .semibold))
                            .frame(minWidth: 24, minHeight: 24)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button("\(inlineZoomPercent)%") {
                        inlineCommand = MermaidViewportCommand(action: .fit)
                    }
                    .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                    .frame(minWidth: 36)
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button {
                        inlineCommand = MermaidViewportCommand(action: .zoomIn)
                    } label: {
                        Image(systemName: "plus")
                            .font(.system(size: 10, weight: .semibold))
                            .frame(minWidth: 24, minHeight: 24)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    #if os(macOS)
                    Button {
                        inlineCommand = MermaidViewportCommand(action: .actualSize)
                    } label: {
                        Text(verbatim: "1:1")
                    }
                    .font(.system(size: 10, weight: .semibold).monospacedDigit())
                    .padding(.horizontal, 5)
                    .padding(.vertical, 2)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 5, style: .continuous))
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)

                    Button {
                        inlineCommand = MermaidViewportCommand(action: .fit)
                    } label: {
                        Image(systemName: "viewfinder")
                            .font(.system(size: 10.5, weight: .medium))
                            .frame(minWidth: 24, minHeight: 24)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    #endif

                    Button {
                        modalZoomPercent = 100
                        modalCommand = nil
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
                        .fixedSize(horizontal: true, vertical: false)
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(copied ? Color.green : Color.secondary)
                    .padding(.leading, 4)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(0.038))

                Divider().opacity(0.5)

                AppleMermaidV11WebView(
                    html: html,
                    baseURL: baseURL,
                    isModal: false,
                    command: inlineCommand,
                    onStatus: { status, _, h, scalePct in
                        if status == "failed" {
                            failed = true
                        } else if status == "ready", h > 0 {
                            if abs(measuredHeight - h) > 2 {
                                measuredHeight = h
                            }
                        } else if status == "zoom", scalePct > 0 {
                            inlineZoomPercent = scalePct
                        }
                    }
                )
                .frame(maxWidth: .infinity)
                .frame(height: displayHeight)
            }
            .background(Color.primary.opacity(0.02), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(Color.primary.opacity(0.10), lineWidth: 0.75)
            }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .onChange(of: source) { _, _ in
                failed = false
                inlineZoomPercent = 100
                inlineCommand = nil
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

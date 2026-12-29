// SPDX-License-Identifier: AGPL-3.0-only
// Shared macOS & iOS offline Mermaid v11 Neo tech-theme renderer with GPU pan/zoom canvas & fullscreen viewer.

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
    private static let hardcodedStylePattern = try! NSRegularExpression(
        pattern: #"^\s*(classDef|style|linkStyle|class)\s+"#, options: [.caseInsensitive]
    )
    static func stripHardcodedStyles(_ source: String) -> String {
        source.components(separatedBy: .newlines).filter { line in
            hardcodedStylePattern.firstMatch(in: line, range: NSRange(line.startIndex..<line.endIndex, in: line)) == nil
        }.joined(separator: "\n").trimmingCharacters(in: .whitespacesAndNewlines)
    }
    static func htmlDocument(source: String, dark: Bool, interactiveViewport: Bool) -> String {
        let cleaned = stripHardcodedStyles(source)
        let jsonData = (try? AppleJSONCodec.encoder.encode(cleaned)) ?? Data("\"\"".utf8)
        let literal = (String(data: jsonData, encoding: .utf8) ?? "\"\"")
            .replacingOccurrences(of: "<", with: "\\u003c").replacingOccurrences(of: ">", with: "\\u003e")
        let bg = dark ? "#0b0f17" : "#fafcff"
        let dot = dark ? "rgba(148,163,184,0.14)" : "rgba(15,23,42,0.08)"
        let fg = dark ? "#f1f5f9" : "#0f172a"
        let labelBg = dark ? "rgba(13,17,26,0.92)" : "rgba(255,255,255,0.94)"
        let themeVars = dark
            ? ##"{"darkMode":true,"background":"transparent","fontFamily":"-apple-system,BlinkMacSystemFont,'PingFang SC','SF Pro Text',sans-serif","fontSize":"13.5px","primaryColor":"#151c2c","primaryTextColor":"#f1f5f9","primaryBorderColor":"#38bdf8","secondaryColor":"#131926","secondaryTextColor":"#e2e8f0","secondaryBorderColor":"#6366f1","tertiaryColor":"#111622","tertiaryTextColor":"#cbd5e1","tertiaryBorderColor":"#334155","lineColor":"#38bdf8","textColor":"#e2e8f0","mainBkg":"#151c2c","nodeBorder":"#38bdf8","clusterBkg":"#0f1420","clusterBorder":"#334155","edgeLabelBackground":"#0d111a","actorBkg":"#151c2c","actorBorder":"#38bdf8","actorTextColor":"#f1f5f9","signalColor":"#7dd3fc","signalTextColor":"#e2e8f0"}"##
            : ##"{"darkMode":false,"background":"transparent","fontFamily":"-apple-system,BlinkMacSystemFont,'PingFang SC','SF Pro Text',sans-serif","fontSize":"13.5px","primaryColor":"#f0f7ff","primaryTextColor":"#0f172a","primaryBorderColor":"#0284c7","secondaryColor":"#f5f3ff","secondaryTextColor":"#1e1b4b","secondaryBorderColor":"#6366f1","tertiaryColor":"#f8fafc","tertiaryTextColor":"#334155","tertiaryBorderColor":"#cbd5e1","lineColor":"#0284c7","textColor":"#0f172a","mainBkg":"#f0f7ff","nodeBorder":"#0284c7","clusterBkg":"#f8fafc","clusterBorder":"#cbd5e1","edgeLabelBackground":"#ffffff","actorBkg":"#f0f7ff","actorBorder":"#0284c7","actorTextColor":"#0f172a","signalColor":"#0369a1","signalTextColor":"#0f172a"}"##
        return """
        <!doctype html><html><head><meta charset="utf-8">
        <meta name="viewport" content="width=device-width, initial-scale=1.0, maximum-scale=1.0, user-scalable=no">
        <meta http-equiv="Content-Security-Policy" content="default-src 'none'; script-src 'self' file: 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; base-uri 'none'; form-action 'none'">
        <style>
        *{box-sizing:border-box}
        html,body{margin:0;padding:0;width:100%;height:100%;overflow:hidden;background-color:\(bg);background-image:radial-gradient(\(dot) 1px,transparent 1px);background-size:18px 18px;color:\(fg);font:13.5px -apple-system,BlinkMacSystemFont,"PingFang SC","SF Pro Text",system-ui,sans-serif;-webkit-font-smoothing:antialiased;user-select:none;-webkit-user-select:none}
        #viewport{position:absolute;inset:0;overflow:hidden;cursor:grab;touch-action:none}#viewport.dragging{cursor:grabbing}
        #canvas{position:absolute;left:0;top:0;transform-origin:0 0;will-change:transform}
        #diagram{display:inline-block;line-height:0}#diagram svg{display:block;max-width:none!important;overflow:visible}
        .node rect,.node polygon{rx:10px;ry:10px;stroke-width:1.45px}.cluster rect{rx:14px;ry:14px;stroke-width:1.15px;stroke-dasharray:5 4}
        .edgePath path.path,.flowchart-link{stroke-width:1.65px;stroke-linecap:round}
        .nodeLabel,.label,.cluster-label{font-family:-apple-system,BlinkMacSystemFont,"PingFang SC","SF Pro Text",system-ui,sans-serif;line-height:1.35;color:\(fg)}
        .edgeLabel{font-size:12px;font-weight:500;line-height:1.25}.edgeLabel rect,.edgeLabel .labelBkg{background:\(labelBg)!important;fill:\(labelBg)!important;rx:4px;ry:4px}
        foreignObject{overflow:visible}a{pointer-events:none}
        </style><script src="mermaid.min.js"></script></head><body>
        <div id="viewport"><div id="canvas"><div id="diagram"></div></div></div>
        <script>
        const source=\(literal),isModal=\(interactiveViewport ? "true" : "false");
        const vp=document.getElementById('viewport'),cv=document.getElementById('canvas'),dg=document.getElementById('diagram');
        let iw=0,ih=0,sc=1,fs=1,tx=0,ty=0,ui=false,zs=false;
        const post=p=>{try{window.webkit.messageHandlers.nolaMermaid.postMessage(p);}catch{}};
        const vpSize=()=>[vp.clientWidth||innerWidth||600,vp.clientHeight||innerHeight||360];
        const syncZoom=()=>{if(zs)return;zs=true;requestAnimationFrame(()=>{zs=false;post({status:'zoom',scale:Math.round(sc*100),fitScale:Math.round(fs*100),width:Math.ceil(iw),height:Math.ceil(ih)});});};
        const minSc=()=>Math.max(0.15,Math.min(0.4,fs*0.5));
        function clamp(){
          const [w,h]=vpSize(),sw=iw*sc,sh=ih*sc,m=Math.min(80,Math.max(36,Math.min(w,h)*0.2));
          tx=sw<=w-24?(w-sw)/2:Math.min(w-m,Math.max(m-sw,tx));
          ty=sh<=h-24?(h-sh)/2:Math.min(h-m,Math.max(m-sh,ty));
        }
        function apply(sync=true){if(iw<=0||ih<=0)return;clamp();cv.style.transform=`translate3d(${tx.toFixed(2)}px,${ty.toFixed(2)}px,0) scale(${sc.toFixed(4)})`;if(sync)syncZoom();}
        function computeFit(w,h){const p=isModal?40:28;return Math.min(1,Math.max(120,w-p*2)/iw,Math.max(120,h-p*2)/ih);}
        function fit(reset=true){if(iw<=0||ih<=0)return;const [w,h]=vpSize();fs=computeFit(w,h);sc=fs;tx=(w-iw*sc)/2;ty=(h-ih*sc)/2;if(reset)ui=false;apply(true);}
        function zoomAt(ns,cx,cy){if(iw<=0||ih<=0)return;const c=Math.max(minSc(),Math.min(4,ns));if(Math.abs(c-sc)<5e-4)return;const r=c/sc;tx=cx-(cx-tx)*r;ty=cy-(cy-ty)*r;sc=c;ui=true;apply(true);}
        function actual(){if(iw<=0||ih<=0)return;const [w,h]=vpSize(),p=isModal?32:20;sc=1;tx=iw<=w-p*2?(w-iw)/2:p;ty=ih<=h-p*2?(h-ih)/2:p;ui=true;apply(true);}
        window.__zoomStep=f=>{const [w,h]=vpSize();zoomAt(sc*f,w/2,h/2);};
        window.__zoomBy=(f,cx,cy)=>zoomAt(sc*f,cx,cy);
        window.__fit=()=>fit(true);window.__actualSize=actual;
        const pts=new Map();let sx=0,sy=0,otx=0,oty=0,drag=false,pd=0,ps=1;
        vp.addEventListener('pointerdown',e=>{
          if(e.button!==0&&e.pointerType==='mouse')return;
          vp.setPointerCapture(e.pointerId);pts.set(e.pointerId,{x:e.clientX,y:e.clientY});
          if(pts.size===1){drag=true;vp.classList.add('dragging');sx=e.clientX;sy=e.clientY;otx=tx;oty=ty;}
          else if(pts.size===2){drag=false;vp.classList.remove('dragging');const a=[...pts.values()];pd=Math.hypot(a[1].x-a[0].x,a[1].y-a[0].y)||1;ps=sc;}
        });
        vp.addEventListener('pointermove',e=>{
          if(!pts.has(e.pointerId))return;pts.set(e.pointerId,{x:e.clientX,y:e.clientY});
          if(pts.size===2){const a=[...pts.values()],d=Math.hypot(a[1].x-a[0].x,a[1].y-a[0].y)||1;zoomAt(ps*(d/pd),(a[0].x+a[1].x)/2,(a[0].y+a[1].y)/2);return;}
          if(!drag)return;const dx=e.clientX-sx,dy=e.clientY-sy;if(Math.abs(dx)>2||Math.abs(dy)>2)ui=true;tx=otx+dx;ty=oty+dy;apply(false);
        });
        function endPt(e){
          pts.delete(e.pointerId);
          if(pts.size===0){drag=false;vp.classList.remove('dragging');}
          else if(pts.size===1){const p=[...pts.values()][0];drag=true;sx=p.x;sy=p.y;otx=tx;oty=ty;}
        }
        vp.addEventListener('pointerup',endPt);vp.addEventListener('pointercancel',endPt);
        vp.addEventListener('dblclick',e=>{e.preventDefault();if(Math.abs(sc-fs)<0.04)zoomAt(fs<0.85?1:Math.min(2,fs*1.6),e.clientX,e.clientY);else fit(true);});
        vp.addEventListener('wheel',e=>{
          if(e.ctrlKey||e.metaKey){e.preventDefault();zoomAt(sc*Math.exp(-e.deltaY*0.008),e.clientX,e.clientY);}
          else if(isModal){e.preventDefault();tx-=e.deltaX;ty-=e.deltaY;ui=true;apply(false);}
        },{passive:false});
        new ResizeObserver(()=>{if(iw<=0||ih<=0)return;const [w,h]=vpSize();fs=computeFit(w,h);if(!ui)fit(false);else apply(true);}).observe(vp);
        try{
          mermaid.initialize({startOnLoad:false,securityLevel:'strict',look:'neo',theme:'base',themeVariables:\(themeVars),suppressErrorRendering:true,flowchart:{htmlLabels:true,curve:'basis',nodeSpacing:44,rankSpacing:52,padding:14,useMaxWidth:false},sequence:{useMaxWidth:false,actorMargin:44,boxMargin:10,mirrorActors:false}});
          mermaid.render('nola-m11',source).then(res=>{
            dg.innerHTML=res.svg;const svg=dg.querySelector('svg');if(!svg)throw new Error('Missing SVG');
            svg.removeAttribute('style');const vb=svg.viewBox&&svg.viewBox.baseVal;
            if(vb&&vb.width>0&&vb.height>0){iw=vb.width;ih=vb.height;}
            else{const r=svg.getBoundingClientRect();iw=r.width||640;ih=r.height||320;svg.setAttribute('viewBox',`0 0 ${iw} ${ih}`);}
            const cw=Math.ceil(iw),ch=Math.ceil(ih);
            svg.setAttribute('width',String(cw));svg.setAttribute('height',String(ch));svg.style.width=cw+'px';svg.style.height=ch+'px';
            fit();
            if(!isModal){const w=vp.clientWidth||innerWidth||680,wf=Math.min(1,Math.max(240,w-56)/Math.max(1,iw));post({status:'ready',width:cw,height:Math.min(540,Math.max(240,Math.ceil(ih*wf)+48))});}
          }).catch(()=>post({status:'failed',width:0,height:0}));
        }catch{post({status:'failed',width:0,height:0});}
        </script></body></html>
        """
    }
}

private enum MermaidViewportAction: Equatable { case zoomIn, zoomOut, fit, actualSize }

private struct MermaidViewportCommand: Equatable {
    let id = UUID()
    let action: MermaidViewportAction
}

#if os(macOS)
private final class InteractiveMermaidWKWebView: WKWebView {
    var isModalViewport = false
    override func scrollWheel(with event: NSEvent) {
        let isZoomModifier = event.modifierFlags.contains(.command) || event.modifierFlags.contains(.control)
        if isModalViewport || isZoomModifier { super.scrollWheel(with: event) }
        else { nextResponder?.scrollWheel(with: event) }
    }
    override func magnify(with event: NSEvent) {
        let loc = convert(event.locationInWindow, from: nil)
        let cy = isFlipped ? loc.y : (bounds.height - loc.y)
        let factor = max(0.5, min(2.0, 1.0 + event.magnification))
        evaluateJavaScript("window.__zoomBy && window.__zoomBy(\(factor), \(loc.x), \(cy));", completionHandler: nil)
    }
}
private typealias MermaidRepresentable = NSViewRepresentable
#else
private typealias MermaidRepresentable = UIViewRepresentable
#endif

private struct AppleMermaidV11WebView: MermaidRepresentable {
    let html: String
    let baseURL: URL?
    let isModal: Bool
    let command: MermaidViewportCommand?
    let onStatus: @MainActor (String, CGFloat, CGFloat, Int) -> Void
    #if os(macOS)
    func makeNSView(context: Context) -> InteractiveMermaidWKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = InteractiveMermaidWKWebView(frame: .zero, configuration: config)
        webView.setValue(false, forKey: "drawsBackground")
        webView.navigationDelegate = context.coordinator
        updateNSView(webView, context: context)
        return webView
    }
    func updateNSView(_ webView: InteractiveMermaidWKWebView, context: Context) {
        webView.isModalViewport = isModal
        update(webView, context: context)
    }
    static func dismantleNSView(_ webView: InteractiveMermaidWKWebView, coordinator: Coordinator) { dismantle(webView) }
    #else
    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.userContentController.add(context.coordinator, name: "nolaMermaid")
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.isOpaque = false
        webView.backgroundColor = .clear
        webView.scrollView.isScrollEnabled = false
        webView.scrollView.bouncesZoom = false
        webView.navigationDelegate = context.coordinator
        update(webView, context: context)
        return webView
    }
    func updateUIView(_ webView: WKWebView, context: Context) { update(webView, context: context) }
    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) { dismantle(webView) }
    #endif
    private func update(_ webView: WKWebView, context: Context) {
        context.coordinator.onStatus = onStatus
        if context.coordinator.lastHTML != html {
            context.coordinator.lastHTML = html
            context.coordinator.lastCommandID = command?.id
            webView.loadHTMLString(html, baseURL: baseURL)
        } else if let cmd = command, context.coordinator.lastCommandID != cmd.id {
            context.coordinator.lastCommandID = cmd.id
            let js: String = switch cmd.action {
            case .zoomIn: "window.__zoomStep && window.__zoomStep(1.25);"
            case .zoomOut: "window.__zoomStep && window.__zoomStep(0.8);"
            case .fit: "window.__fit && window.__fit();"
            case .actualSize: "window.__actualSize && window.__actualSize();"
            }
            webView.evaluateJavaScript(js, completionHandler: nil)
        }
    }
    private static func dismantle(_ webView: WKWebView) {
        webView.configuration.userContentController.removeScriptMessageHandler(forName: "nolaMermaid")
        webView.stopLoading()
    }
    func makeCoordinator() -> Coordinator { Coordinator(onStatus: onStatus) }
    final class Coordinator: NSObject, WKNavigationDelegate, WKScriptMessageHandler {
        var lastHTML = ""
        var lastCommandID: UUID?
        var onStatus: @MainActor (String, CGFloat, CGFloat, Int) -> Void
        init(onStatus: @escaping @MainActor (String, CGFloat, CGFloat, Int) -> Void) { self.onStatus = onStatus }
        func userContentController(_ userContentController: WKUserContentController, didReceive message: WKScriptMessage) {
            guard let body = message.body as? [String: Any], let status = body["status"] as? String else { return }
            let w = (body["width"] as? NSNumber)?.doubleValue ?? 0
            let h = (body["height"] as? NSNumber)?.doubleValue ?? 0
            let scalePct = (body["scale"] as? NSNumber)?.intValue ?? 0
            let callback = onStatus
            Task { @MainActor in callback(status, CGFloat(w), CGFloat(h), scalePct) }
        }
        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
                     decisionHandler: @escaping @MainActor (WKNavigationActionPolicy) -> Void) {
            decisionHandler(navigationAction.navigationType == .other ? .allow : .cancel)
        }
    }
}

struct AppleMermaidV11DiagramView: View {
    let source: String
    @Environment(\.colorScheme) private var colorScheme
    @State private var measuredHeight: CGFloat = 320
    @State private var failedSource: String?
    @State private var inlineZoomPercent = 100
    @State private var modalZoomPercent = 100
    @State private var inlineCommand: MermaidViewportCommand?
    @State private var modalCommand: MermaidViewportCommand?
    @State private var copied = false
    @State private var isExpanded = false
    private var baseURL: URL? { AppleMermaidV11Support.bundledScriptURL?.deletingLastPathComponent() }
    private func copySource() {
        #if os(macOS)
        NSPasteboard.general.clearContents()
        guard NSPasteboard.general.setString(source, forType: .string) else { return }
        #elseif os(iOS)
        UIPasteboard.general.string = source
        #endif
        copied = true
        Task { @MainActor in try? await Task.sleep(for: .seconds(1.5)); copied = false }
    }
    private func titleLabel(fontSize: CGFloat) -> some View {
        Label { Text(verbatim: "Mermaid") } icon: { Image(systemName: "point.3.connected.trianglepath.dotted") }
            .font(.system(size: fontSize, weight: .semibold))
            .foregroundStyle(.secondary)
    }
    private func copyButton(fontSize: CGFloat) -> some View {
        Button { copySource() } label: {
            Image(systemName: copied ? "checkmark" : "doc.on.doc")
                .font(.system(size: fontSize, weight: .medium))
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
    @ViewBuilder
    private func zoomControls(modal: Bool, zoomPercent: Int, command: Binding<MermaidViewportCommand?>) -> some View {
        let iconSize: CGFloat = modal ? 12 : 10
        let btnSize: CGFloat = modal ? 28 : 24
        Button { command.wrappedValue = MermaidViewportCommand(action: .zoomOut) } label: {
            Image(systemName: "minus").font(.system(size: iconSize, weight: .semibold)).frame(minWidth: btnSize, minHeight: btnSize)
        }
        .buttonStyle(.plain).foregroundStyle(.secondary)
        #if os(macOS)
        .keyboardShortcut(modal ? KeyboardShortcut("-", modifiers: .command) : nil)
        #endif
        Button("\(zoomPercent)%") { command.wrappedValue = MermaidViewportCommand(action: .fit) }
            .font(.system(size: modal ? 12 : 10.5, weight: .medium).monospacedDigit())
            .frame(minWidth: modal ? 42 : 36)
            .buttonStyle(.plain).foregroundStyle(.secondary)
            #if os(macOS)
            .keyboardShortcut(modal ? KeyboardShortcut("0", modifiers: .command) : nil)
            #endif
        Button { command.wrappedValue = MermaidViewportCommand(action: .zoomIn) } label: {
            Image(systemName: "plus").font(.system(size: iconSize, weight: .semibold)).frame(minWidth: btnSize, minHeight: btnSize)
        }
        .buttonStyle(.plain).foregroundStyle(.secondary)
        #if os(macOS)
        .keyboardShortcut(modal ? KeyboardShortcut("=", modifiers: .command) : nil)
        #endif
        #if os(macOS)
        let showExtraControls = true
        #else
        let showExtraControls = modal
        #endif
        if showExtraControls {
            Button { command.wrappedValue = MermaidViewportCommand(action: .actualSize) } label: { Text(verbatim: "1:1") }
                .font(.system(size: modal ? 11.5 : 10, weight: .semibold).monospacedDigit())
                .padding(.horizontal, modal ? 6 : 5).padding(.vertical, modal ? 3 : 2)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: modal ? 6 : 5, style: .continuous))
                .buttonStyle(.plain).foregroundStyle(.secondary)
            Button { command.wrappedValue = MermaidViewportCommand(action: .fit) } label: {
                Image(systemName: "viewfinder").font(.system(size: modal ? 12 : 10.5, weight: .medium)).frame(minWidth: btnSize, minHeight: btnSize)
            }
            .buttonStyle(.plain).foregroundStyle(.secondary)
        }
    }
    @ViewBuilder
    private func fullscreenViewer() -> some View {
        let modalHTML = AppleMermaidV11Support.htmlDocument(source: source, dark: colorScheme == .dark, interactiveViewport: true)
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                titleLabel(fontSize: 13)
                Spacer(minLength: 0)
                zoomControls(modal: true, zoomPercent: modalZoomPercent, command: $modalCommand)
                Divider().frame(height: 14)
                copyButton(fontSize: 12.5)
                Button { isExpanded = false } label: {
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
            .padding(.horizontal, 16).padding(.vertical, 10).background(Color.primary.opacity(0.035))
            Divider()
            AppleMermaidV11WebView(html: modalHTML, baseURL: baseURL, isModal: true, command: modalCommand) { status, _, _, scalePct in
                if status == "zoom", scalePct > 0 { modalZoomPercent = scalePct }
            }
        }
        #if os(macOS)
        .frame(minWidth: 920, idealWidth: 1180, minHeight: 620, idealHeight: 800)
        #endif
    }
    var body: some View {
        if baseURL == nil || failedSource == source {
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    titleLabel(fontSize: 10.5)
                    Spacer(minLength: 0)
                    copyButton(fontSize: 10.5)
                }
                .padding(.horizontal, 10).padding(.vertical, 6).background(Color.primary.opacity(0.038))
                Divider().opacity(0.5)
                Text(source).font(.system(size: 12, design: .monospaced)).textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading).padding(12)
            }
            .background(Color.primary.opacity(0.03), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(Color.primary.opacity(0.10), lineWidth: 0.75) }
        } else {
            let html = AppleMermaidV11Support.htmlDocument(source: source, dark: colorScheme == .dark, interactiveViewport: false)
            #if os(iOS)
            let maxInlineHeight: CGFloat = 460
            #else
            let maxInlineHeight: CGFloat = 540
            #endif
            let displayHeight = min(maxInlineHeight, max(240, measuredHeight))
            VStack(spacing: 0) {
                HStack(spacing: 6) {
                    titleLabel(fontSize: 10.5)
                    Spacer(minLength: 0)
                    zoomControls(modal: false, zoomPercent: inlineZoomPercent, command: $inlineCommand)
                    Button { modalZoomPercent = 100; modalCommand = nil; isExpanded = true } label: {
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
                    copyButton(fontSize: 11.5)
                }
                .padding(.horizontal, 10).padding(.vertical, 6).background(Color.primary.opacity(0.038))
                Divider().opacity(0.5)
                AppleMermaidV11WebView(html: html, baseURL: baseURL, isModal: false, command: inlineCommand) { status, _, h, scalePct in
                    if status == "failed" { failedSource = source }
                    else if status == "ready", h > 0, abs(measuredHeight - h) > 2 { measuredHeight = h }
                    else if status == "zoom", scalePct > 0 { inlineZoomPercent = scalePct }
                }
                .frame(maxWidth: .infinity).frame(height: displayHeight)
            }
            .background(Color.primary.opacity(0.02), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Color.primary.opacity(0.10), lineWidth: 0.75) }
            .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            .onChange(of: source) { _, _ in failedSource = nil; inlineZoomPercent = 100; inlineCommand = nil }
            #if os(iOS)
            .fullScreenCover(isPresented: $isExpanded) { fullscreenViewer() }
            #else
            .sheet(isPresented: $isExpanded) { fullscreenViewer() }
            #endif
        }
    }
}

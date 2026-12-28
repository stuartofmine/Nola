// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Sandboxed macOS plugin page host with 44pt chrome, WKWebView window.nola bridge, and DSH/HTML/A2UI/local_service rendering.

import AppKit
import SwiftUI
import WebKit

extension EnvironmentValues {
    @Entry var desktopPluginClient = MacDesktopPluginClient()
}

@MainActor
private enum MacPluginPageDocumentCache {
    static var byPageID: [String: MacPluginPageDocument] = [:]
}

struct MacPluginPageHostView: View {
    let page: MacPluginPageSummary
    var applicationPort: MacApplicationPort = .shared
    var onSendToChat: (_ prompt: String, _ newConversation: Bool) -> Void = { _, _ in }
    var onSetBadge: (_ pageID: String, _ count: Int?) -> Void = { _, _ in }

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.desktopPluginClient) private var legacyPluginClient

    @State private var document: MacPluginPageDocument?
    @State private var loadError: String?
    @State private var reloadToken = 0
    @State private var toastMessage: String?
    @State private var toastLevel = "info"
    @State private var toastDismissTask: Task<Void, Never>?
    @State private var copiedInstallCommand = false

    init(
        page: MacPluginPageSummary, applicationPort: MacApplicationPort = .shared,
        onSendToChat: @escaping (_ prompt: String, _ newConversation: Bool) -> Void = { _, _ in },
        onSetBadge: @escaping (_ pageID: String, _ count: Int?) -> Void = { _, _ in }
    ) {
        self.page = page; self.applicationPort = applicationPort
        self.onSendToChat = onSendToChat; self.onSetBadge = onSetBadge
        _document = State(initialValue: MacPluginPageDocumentCache.byPageID[page.id])
    }

    private var effectiveRenderMode: String {
        let docMode = document?.renderMode.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        return (docMode.isEmpty ? page.renderMode : docMode).lowercased()
    }

    private var effectiveURLString: String? {
        for candidate in [document?.url, page.url] {
            if let trimmed = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !trimmed.isEmpty { return trimmed }
        }
        return nil
    }

    private var effectiveDshCliAvailable: Bool? { document?.dshCliAvailable ?? page.dshCliAvailable }

    private var modeBadgeLabel: String {
        switch effectiveRenderMode {
        case "dsh_cordis": "DSH"
        case "a2ui": "A2UI"
        case "local_service": "LOCAL"
        default: "HTML"
        }
    }

    private var resolvedSymbolName: String {
        let candidate = page.resolvedSymbolName
        return NSImage(systemSymbolName: candidate, accessibilityDescription: nil) != nil ? candidate : "puzzlepiece.extension"
    }

    private var localizedPageTitle: String { page.localizedTitle() }

    var body: some View {
        VStack(spacing: 0) {
            topBar
            Rectangle().fill(MacDesignColor.hairline).frame(height: 1)
            ZStack(alignment: .bottom) {
                contentBody.frame(maxWidth: .infinity, maxHeight: .infinity).background(MacDesignColor.canvas)
                if let toastMessage {
                    toastBanner(message: toastMessage, level: toastLevel)
                        .padding(.bottom, 16).padding(.horizontal, 20)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(MacDesignColor.canvas)
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if loadError != nil { reloadToken += 1 }
        }
        .onReceive(NotificationCenter.default.publisher(for: .macDesktopPluginsChanged)) { _ in reloadToken += 1 }
        .onDisappear { toastDismissTask?.cancel() }
        .task(id: "\(page.id):\(reloadToken)") { await loadDocument() }
    }

    private var topBar: some View {
        HStack(spacing: 10) {
            Image(systemName: resolvedSymbolName).font(.system(size: 14, weight: .medium)).foregroundStyle(MacDesignColor.brand).frame(width: 20, height: 20)
            Text(verbatim: localizedPageTitle).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Color("NolaTextPrimary")).lineLimit(1).truncationMode(.tail)
            Text(verbatim: modeBadgeLabel)
                .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.82) : Color("NolaTextSecondary"))
                .padding(.horizontal, 7).padding(.vertical, 2.5)
                .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
                .overlay { Capsule(style: .continuous).strokeBorder(MacDesignColor.hairline, lineWidth: 0.75) }
            Spacer(minLength: 8)
            Button { reloadToken += 1 } label: {
                Image(systemName: "arrow.clockwise").font(.system(size: 12.5, weight: .medium))
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.85) : Color("NolaTextPrimary"))
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 28))
            .help(String(localized: "mac.plugin.refresh")).accessibilityLabel(String(localized: "mac.plugin.refresh"))
            .accessibilityIdentifier("plugin.host.refresh")
            Button {
                onSendToChat(String(format: String(localized: "mac.plugin.send_to_chat.default_prompt"), localizedPageTitle), false)
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "bubble.left.and.text.bubble.right").font(.system(size: 11.5, weight: .medium))
                    Text(String(localized: "mac.plugin.send_to_chat")).font(.system(size: 12, weight: .medium))
                }
                .foregroundStyle(MacDesignColor.brand).padding(.horizontal, 10).frame(height: 28)
                .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
                .overlay { Capsule(style: .continuous).strokeBorder(MacDesignColor.brand.opacity(0.32), lineWidth: 0.75) }
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("plugin.host.send_to_chat")
        }
        .padding(.horizontal, 14).frame(height: 44).background(MacDesignColor.surfaceRaised)
    }

    @ViewBuilder
    private var contentBody: some View {
        if effectiveRenderMode == "dsh_cordis" && effectiveDshCliAvailable == false && effectiveURLString == nil && (document?.html?.isEmpty ?? true) {
            dshInstallGuidanceView
        } else if let document, document.id == page.id {
            renderedDocumentView(document)
        } else if let loadError {
            VStack(spacing: 12) {
                Image(systemName: "exclamationmark.triangle").font(.system(size: 24, weight: .regular)).foregroundStyle(Color("NolaWarning"))
                Text(loadError).font(.system(size: 13)).foregroundStyle(Color("NolaTextSecondary"))
                    .multilineTextAlignment(.center).textSelection(.enabled).frame(maxWidth: 420)
                Button(String(localized: "Retry")) { reloadToken += 1 }.buttonStyle(MacActionButtonStyle())
            }.padding(24)
        } else {
            ProgressView().controlSize(.small)
        }
    }

    @ViewBuilder
    private func renderedDocumentView(_ doc: MacPluginPageDocument) -> some View {
        let mode = effectiveRenderMode
        if mode == "dsh_cordis" || mode == "local_service" {
            if let urlString = effectiveURLString {
                if let url = Self.validatedLoopbackURL(urlString) {
                    webView(for: .url(url))
                } else {
                    VStack(spacing: 10) {
                        Image(systemName: "shield.slash").font(.system(size: 24)).foregroundStyle(Color("NolaDanger"))
                        Text(String(localized: "mac.plugin.error.invalid_loopback")).font(.system(size: 13))
                            .foregroundStyle(Color("NolaTextSecondary")).multilineTextAlignment(.center).frame(maxWidth: 420)
                    }.padding(24)
                }
            } else if let html = doc.html, !html.isEmpty { webView(for: .html(html)) }
            else if mode == "dsh_cordis" { dshInstallGuidanceView }
            else { emptyDocumentPlaceholder }
        } else if mode == "a2ui" {
            if let html = doc.html, !html.isEmpty { webView(for: .html(html)) }
            else if let a2ui = doc.a2ui { a2uiNativeView(a2ui) }
            else { a2uiNativeFallbackView }
        } else if let html = doc.html, !html.isEmpty {
            webView(for: .html(html))
        } else if let urlString = effectiveURLString, let url = Self.validatedLoopbackURL(urlString) {
            webView(for: .url(url))
        } else {
            emptyDocumentPlaceholder
        }
    }

    private func webView(for content: MacPluginWebViewContent) -> some View {
        MacPluginWebView(
            page: page, content: content, reloadToken: reloadToken, colorScheme: colorScheme,
            applicationPort: applicationPort, onSendToChat: onSendToChat, onSetBadge: onSetBadge, onToast: showToast
        ).accessibilityLabel(localizedPageTitle)
    }

    private var dshInstallGuidanceView: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "terminal").font(.system(size: 20, weight: .medium)).foregroundStyle(MacDesignColor.brand)
                Text(String(localized: "mac.plugin.dsh.missing_title")).font(.system(size: 15, weight: .semibold)).foregroundStyle(Color("NolaTextPrimary"))
            }
            Text(String(localized: "mac.plugin.dsh.missing_body")).font(.system(size: 13)).foregroundStyle(Color("NolaTextSecondary")).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Text(verbatim: "npm install -g @deepseek-ai/dsh").font(.system(size: 12.5, design: .monospaced))
                    .foregroundStyle(Color("NolaTextPrimary")).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                Button(copiedInstallCommand ? String(localized: "mac.plugin.dsh.copied") : String(localized: "mac.plugin.dsh.copy_command")) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString("npm install -g @deepseek-ai/dsh", forType: .string)
                    copiedInstallCommand = true
                    Task { @MainActor in try? await Task.sleep(for: .seconds(2)); copiedInstallCommand = false }
                }.buttonStyle(MacActionButtonStyle())
            }
            .padding(.horizontal, 12).padding(.vertical, 10)
            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(MacDesignColor.hairline, lineWidth: 0.75) }
            HStack(spacing: 10) {
                Button(String(localized: "mac.plugin.dsh.open_guide")) {
                    if let url = URL(string: "https://github.com/deepseek-ai/deepseek-harness#run-from-npm") { NSWorkspace.shared.open(url) }
                }.buttonStyle(MacActionButtonStyle())
                Button(String(localized: "Retry")) { reloadToken += 1 }.buttonStyle(MacActionButtonStyle())
            }
        }
        .padding(22).frame(maxWidth: 480)
        .background(MacDesignColor.surfaceRaised, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(MacDesignColor.hairline, lineWidth: 0.75) }
        .padding(24).accessibilityIdentifier("plugin.host.dsh_guidance")
    }

    private static func a2uiString(_ value: MacCanonicalJSONValue?) -> String? {
        guard case .string(let s) = value else { return nil }
        return s.isEmpty ? nil : s
    }

    private static func a2uiScalar(_ value: MacCanonicalJSONValue?) -> String? {
        switch value {
        case .string(let s): return s.isEmpty ? nil : s
        case .signedInteger(let n): return String(n)
        case .unsignedInteger(let n): return String(n)
        case .number(let d): return String(d)
        case .bool(let b): return b ? "true" : "false"
        default: return nil
        }
    }

    private static func a2uiObjects(_ value: MacCanonicalJSONValue?) -> [[String: MacCanonicalJSONValue]] {
        guard case .array(let arr) = value else { return [] }
        return arr.compactMap { if case .object(let m) = $0 { return m } else { return nil } }
    }

    @ViewBuilder
    private func a2uiCardView(_ card: [String: MacCanonicalJSONValue]) -> some View {
        let cardTitle = Self.a2uiString(card["title"]) ?? Self.a2uiString(card["label"]) ?? Self.a2uiString(card["name"])
        let cardValue = Self.a2uiScalar(card["value"]) ?? Self.a2uiScalar(card["metric"])
        let cardBody = Self.a2uiString(card["description"]) ?? Self.a2uiString(card["detail"]) ?? Self.a2uiString(card["summary"]) ?? Self.a2uiString(card["body"])
        let cardPrompt = Self.a2uiString(card["prompt"])
        let cardActionLabel = Self.a2uiString(card["action_label"]) ?? String(localized: "Send")
        VStack(alignment: .leading, spacing: 6) {
            if let cardTitle {
                Text(verbatim: cardTitle).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(Color("NolaTextPrimary"))
            }
            if let cardValue {
                Text(verbatim: cardValue).font(.system(size: 20, weight: .bold)).foregroundStyle(MacDesignColor.brand)
            }
            if let cardBody {
                Text(verbatim: cardBody).font(.system(size: 12.5)).foregroundStyle(Color("NolaTextSecondary")).fixedSize(horizontal: false, vertical: true)
            }
            if let cardPrompt {
                Button(cardActionLabel) { onSendToChat(cardPrompt, false) }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small).padding(.top, 2)
            }
        }
        .padding(14).frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.surfaceRaised, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(MacDesignColor.hairline, lineWidth: 0.75) }
    }

    @ViewBuilder
    private func a2uiNativeView(_ surface: MacCanonicalJSONValue) -> some View {
        if case .object(let obj) = surface {
            let title = Self.a2uiString(obj["title"]) ?? localizedPageTitle
            let subtitle = Self.a2uiString(obj["subtitle"])
            let summary = Self.a2uiString(obj["summary"])
            let cards = Self.a2uiObjects(obj["cards"] ?? obj["items"] ?? obj["sections"] ?? obj["metrics"])
            let actions = Self.a2uiObjects(obj["actions"])
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(verbatim: title).font(.system(size: 18, weight: .semibold)).foregroundStyle(Color("NolaTextPrimary"))
                        if let subtitle {
                            Text(verbatim: subtitle).font(.system(size: 13.5)).foregroundStyle(Color("NolaTextSecondary"))
                        }
                        if let summary {
                            Text(verbatim: summary).font(.system(size: 13.5)).foregroundStyle(Color("NolaTextPrimary")).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    if !cards.isEmpty {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 220), spacing: 12)], alignment: .leading, spacing: 12) {
                            ForEach(Array(cards.enumerated()), id: \.offset) { _, card in
                                a2uiCardView(card)
                            }
                        }
                    }
                    if !actions.isEmpty {
                        HStack(spacing: 10) {
                            ForEach(Array(actions.enumerated()), id: \.offset) { _, act in
                                if let prompt = Self.a2uiString(act["prompt"]) {
                                    let label = Self.a2uiString(act["label"]) ?? Self.a2uiString(act["title"]) ?? prompt
                                    let newChat: Bool = {
                                        if case .bool(let b) = (act["newConversation"] ?? act["new_conversation"]) { return b }
                                        return false
                                    }()
                                    Button(label) { onSendToChat(prompt, newChat) }.buttonStyle(.nolaProminent)
                                }
                            }
                        }
                    }
                }
                .padding(24)
                .frame(maxWidth: 880, alignment: .leading)
                .frame(maxWidth: .infinity, alignment: .center)
            }
        } else {
            a2uiNativeFallbackView
        }
    }

    private var a2uiNativeFallbackView: some View {
        VStack(spacing: 12) {
            Image(systemName: resolvedSymbolName).font(.system(size: 26, weight: .regular)).foregroundStyle(MacDesignColor.brand)
            Text(verbatim: localizedPageTitle).font(.system(size: 15, weight: .semibold)).foregroundStyle(Color("NolaTextPrimary"))
            Text(String(localized: "mac.plugin.a2ui.ready")).font(.system(size: 13)).foregroundStyle(Color("NolaTextSecondary")).multilineTextAlignment(.center).frame(maxWidth: 380)
        }.padding(24)
    }

    private var emptyDocumentPlaceholder: some View {
        VStack(spacing: 10) {
            Text(String(localized: "mac.plugin.empty_document")).font(.system(size: 13)).foregroundStyle(Color("NolaTextSecondary"))
            Button(String(localized: "Retry")) { reloadToken += 1 }.buttonStyle(MacActionButtonStyle())
        }.padding(24)
    }

    private func toastBanner(message: String, level: String) -> some View {
        let accent: Color = switch level.lowercased() {
        case "error", "danger": Color("NolaDanger")
        case "warning": Color("NolaWarning")
        case "success": Color("NolaSuccess")
        default: MacDesignColor.brand
        }
        return HStack(spacing: 8) {
            Circle().fill(accent).frame(width: 7, height: 7)
            Text(verbatim: message).font(.system(size: 12.5, weight: .medium)).foregroundStyle(Color("NolaTextPrimary")).lineLimit(2)
        }
        .padding(.horizontal, 14).padding(.vertical, 9)
        .background(MacDesignColor.surfaceRaised, in: Capsule(style: .continuous))
        .overlay { Capsule(style: .continuous).strokeBorder(MacDesignColor.hairline, lineWidth: 0.75) }
        .shadow(color: .black.opacity(0.14), radius: 10, y: 4)
    }

    private func showToast(message: String, level: String) {
        toastDismissTask?.cancel()
        withAnimation(.easeOut(duration: 0.18)) { toastMessage = message; toastLevel = level }
        toastDismissTask = Task { @MainActor in
            try? await Task.sleep(for: .seconds(3.2))
            guard !Task.isCancelled else { return }
            withAnimation(.easeOut(duration: 0.18)) { toastMessage = nil }
        }
    }

    private func loadDocument() async {
        loadError = nil
        if document?.id != page.id { document = MacPluginPageDocumentCache.byPageID[page.id] }
        let port = applicationPort, pageID = page.id
        do {
            let loaded = try await Task.detached(priority: .userInitiated) { try port.readPluginPageDocument(id: pageID) }.value
            guard !Task.isCancelled else { return }
            document = loaded; MacPluginPageDocumentCache.byPageID[pageID] = loaded
        } catch {
            do {
                let legacy = try await legacyPluginClient.document(pageID)
                guard !Task.isCancelled else { return }
                let wrapped = MacPluginPageDocument(
                    id: legacy.id, pluginId: page.pluginId, title: page.title,
                    renderMode: page.renderMode, html: legacy.html, url: page.url, dshCliAvailable: page.dshCliAvailable
                )
                document = wrapped; MacPluginPageDocumentCache.byPageID[pageID] = wrapped
            } catch {
                guard !Task.isCancelled else { return }
                if page.renderMode.lowercased() == "dsh_cordis" && page.dshCliAvailable == false {
                    let missingDoc = MacPluginPageDocument(
                        id: page.id, pluginId: page.pluginId, title: page.title,
                        renderMode: page.renderMode, html: nil, url: page.url, dshCliAvailable: false
                    )
                    document = missingDoc; MacPluginPageDocumentCache.byPageID[pageID] = missingDoc
                } else {
                    document = nil; loadError = error.localizedDescription
                }
            }
        }
    }

    static func validatedLoopbackURL(_ raw: String) -> URL? {
        guard let c = URLComponents(string: raw),
              let scheme = c.scheme?.lowercased(), scheme == "http" || scheme == "https",
              let host = c.host?.lowercased(), ["127.0.0.1", "localhost", "::1", "[::1]"].contains(host) else { return nil }
        return c.url
    }
}

private enum MacPluginWebViewContent: Equatable { case html(String), url(URL) }

private final class MacPluginWeakScriptMessageHandler: NSObject, WKScriptMessageHandler {
    weak var target: WKScriptMessageHandler?
    init(target: WKScriptMessageHandler) { self.target = target }
    func userContentController(_ ucc: WKUserContentController, didReceive message: WKScriptMessage) {
        target?.userContentController(ucc, didReceive: message)
    }
}

private struct MacPluginWebView: NSViewRepresentable {
    let page: MacPluginPageSummary
    let content: MacPluginWebViewContent
    let reloadToken: Int
    let colorScheme: ColorScheme
    let applicationPort: MacApplicationPort
    let onSendToChat: (_ prompt: String, _ newConversation: Bool) -> Void
    let onSetBadge: (_ pageID: String, _ count: Int?) -> Void
    let onToast: (_ message: String, _ level: String) -> Void
    static let bridgeMessageName = "nolaBridge"

    final class Coordinator: NSObject, WKNavigationDelegate, WKUIDelegate, WKScriptMessageHandler {
        var page: MacPluginPageSummary
        var applicationPort: MacApplicationPort
        var colorScheme: ColorScheme
        var onSendToChat: (_ prompt: String, _ newConversation: Bool) -> Void
        var onSetBadge: (_ pageID: String, _ count: Int?) -> Void
        var onToast: (_ message: String, _ level: String) -> Void
        var lastLoadedContent: MacPluginWebViewContent?
        var lastReloadToken = -1
        var lastAppliedTheme: String?
        var allowedOriginURL: URL?
        weak var webView: WKWebView?

        init(
            page: MacPluginPageSummary, applicationPort: MacApplicationPort, colorScheme: ColorScheme,
            onSendToChat: @escaping (_ prompt: String, _ newConversation: Bool) -> Void,
            onSetBadge: @escaping (_ pageID: String, _ count: Int?) -> Void,
            onToast: @escaping (_ message: String, _ level: String) -> Void
        ) {
            self.page = page; self.applicationPort = applicationPort; self.colorScheme = colorScheme
            self.onSendToChat = onSendToChat; self.onSetBadge = onSetBadge; self.onToast = onToast
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            guard let url = navigationAction.request.url else { decisionHandler(.cancel); return }
            if url.absoluteString == "about:blank" || url.absoluteString == "about:srcdoc" { decisionHandler(.allow); return }
            let scheme = url.scheme?.lowercased() ?? ""
            guard scheme == "http" || scheme == "https" else { decisionHandler(.cancel); return }
            if let origin = allowedOriginURL, origin.scheme?.lowercased() == scheme,
               origin.host?.lowercased() == url.host?.lowercased(), origin.port == url.port,
               navigationAction.targetFrame != nil { decisionHandler(.allow); return }
            if navigationAction.navigationType == .linkActivated || navigationAction.targetFrame == nil { NSWorkspace.shared.open(url) }
            decisionHandler(.cancel)
        }

        func webView(_ webView: WKWebView, createWebViewWith configuration: WKWebViewConfiguration, for navigationAction: WKNavigationAction, windowFeatures: WKWindowFeatures) -> WKWebView? {
            if let url = navigationAction.request.url, let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" {
                NSWorkspace.shared.open(url)
            }
            return nil
        }

        func userContentController(_ ucc: WKUserContentController, didReceive message: WKScriptMessage) {
            guard message.name == MacPluginWebView.bridgeMessageName,
                  let body = message.body as? [String: Any],
                  let requestID = body["id"] as? String,
                  let method = body["method"] as? String else { return }
            let params = body["params"] as? [String: Any] ?? [:]

            switch method {
            case "context.get":
                resolveBridge(requestID: requestID, ok: true, payload: [
                    "theme": colorScheme == .dark ? "dark" : "light",
                    "locale": Locale.preferredLanguages.first ?? Locale.current.identifier,
                    "pluginId": page.pluginId, "pageId": page.id, "renderMode": page.renderMode
                ])
            case "ui.setBadge":
                let raw = (params["count"] as? Int) ?? (params["count"] as? NSNumber)?.intValue
                let count = raw.flatMap { $0 > 0 ? $0 : nil }
                let pageID = page.id, cb = onSetBadge
                Task { @MainActor in cb(pageID, count) }
                resolveBridge(requestID: requestID, ok: true, payload: true)
            case "ui.toast":
                let text = (params["message"] as? String)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                let level = (params["level"] as? String) ?? "info"
                if !text.isEmpty { let cb = onToast; Task { @MainActor in cb(text, level) } }
                resolveBridge(requestID: requestID, ok: true, payload: true)
            case "chat.openWithPrompt":
                let prompt = (params["prompt"] as? String) ?? "", newConv = (params["newConversation"] as? Bool) ?? false
                let cb = onSendToChat
                Task { @MainActor in cb(prompt, newConv) }
                resolveBridge(requestID: requestID, ok: true, payload: true)
            case "storage.get":
                runStorageBridge(requestID: requestID, params: params) { port, pluginID, key in
                    if let value = try port.pluginStorageGet(pluginID: pluginID, key: key) { return value }
                    return NSNull()
                }
            case "storage.set":
                let raw = params["value"]
                let encoded: String
                if let str = raw as? String { encoded = str }
                else if let raw, JSONSerialization.isValidJSONObject(raw), let data = try? JSONSerialization.data(withJSONObject: raw), let s = String(data: data, encoding: .utf8) { encoded = s }
                else if let num = raw as? NSNumber { encoded = num.stringValue }
                else { encoded = "" }
                runStorageBridge(requestID: requestID, params: params) { port, pluginID, key in
                    try port.pluginStorageSet(pluginID: pluginID, key: key, value: encoded); return true
                }
            case "storage.delete":
                runStorageBridge(requestID: requestID, params: params) { port, pluginID, key in
                    try port.pluginStorageDelete(pluginID: pluginID, key: key); return true
                }
            default:
                resolveBridge(requestID: requestID, ok: false, payload: "Unsupported bridge method: \(method)")
            }
        }

        private func runStorageBridge(requestID: String, params: [String: Any], operation: @escaping @Sendable (MacApplicationPort, String, String) throws -> Any) {
            guard let key = params["key"] as? String, !key.isEmpty else {
                resolveBridge(requestID: requestID, ok: false, payload: "Missing storage key"); return
            }
            let port = applicationPort, pluginID = page.pluginId
            Task.detached(priority: .userInitiated) { [weak self] in
                do {
                    let result = try operation(port, pluginID, key)
                    await MainActor.run { [weak self] in self?.resolveBridge(requestID: requestID, ok: true, payload: result) }
                } catch {
                    await MainActor.run { [weak self] in self?.resolveBridge(requestID: requestID, ok: false, payload: error.localizedDescription) }
                }
            }
        }

        @MainActor
        func resolveBridge(requestID: String, ok: Bool, payload: Any) {
            guard let webView,
                  let data = try? JSONSerialization.data(withJSONObject: ["id": requestID, "ok": ok, "payload": payload is NSNull ? NSNull() : payload], options: [.fragmentsAllowed]),
                  let json = String(data: data, encoding: .utf8) else { return }
            webView.evaluateJavaScript("window.__nolaResolveBridge && window.__nolaResolveBridge(\(json));", completionHandler: nil)
        }

        @MainActor
        func applyThemeIfNeeded(colorScheme: ColorScheme, on webView: WKWebView) {
            let theme = colorScheme == .dark ? "dark" : "light"
            guard theme != lastAppliedTheme else { return }
            lastAppliedTheme = theme
            webView.evaluateJavaScript("window.__nolaApplyTheme && window.__nolaApplyTheme('\(theme)');", completionHandler: nil)
        }
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(page: page, applicationPort: applicationPort, colorScheme: colorScheme, onSendToChat: onSendToChat, onSetBadge: onSetBadge, onToast: onToast)
    }

    func makeNSView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = true
        let controller = WKUserContentController()
        controller.add(MacPluginWeakScriptMessageHandler(target: context.coordinator), name: Self.bridgeMessageName)
        let theme = colorScheme == .dark ? "dark" : "light"
        let locale = Locale.preferredLanguages.first ?? Locale.current.identifier
        controller.addUserScript(WKUserScript(
            source: Self.bridgeBootstrapScript(theme: theme, locale: locale, pluginID: page.pluginId, pageID: page.id, renderMode: page.renderMode),
            injectionTime: .atDocumentStart, forMainFrameOnly: true
        ))
        config.userContentController = controller
        let view = WKWebView(frame: .zero, configuration: config)
        view.setValue(false, forKey: "drawsBackground")
        view.navigationDelegate = context.coordinator; view.uiDelegate = context.coordinator
        context.coordinator.webView = view; context.coordinator.lastAppliedTheme = theme
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        context.coordinator.page = page; context.coordinator.colorScheme = colorScheme
        context.coordinator.onSendToChat = onSendToChat; context.coordinator.onSetBadge = onSetBadge; context.coordinator.onToast = onToast
        if context.coordinator.lastLoadedContent != content || context.coordinator.lastReloadToken != reloadToken {
            context.coordinator.lastLoadedContent = content; context.coordinator.lastReloadToken = reloadToken
            switch content {
            case let .html(html): context.coordinator.allowedOriginURL = nil; view.loadHTMLString(html, baseURL: nil)
            case let .url(url): context.coordinator.allowedOriginURL = url; view.load(URLRequest(url: url))
            }
        }
        context.coordinator.applyThemeIfNeeded(colorScheme: colorScheme, on: view)
    }

    static func dismantleNSView(_ nsView: WKWebView, coordinator: Coordinator) {
        nsView.configuration.userContentController.removeScriptMessageHandler(forName: bridgeMessageName)
        nsView.navigationDelegate = nil; nsView.uiDelegate = nil
    }

    private static func jsStringLiteral(_ value: String) -> String {
        guard let data = try? JSONSerialization.data(withJSONObject: [value]),
              let s = String(data: data, encoding: .utf8), s.count >= 2 else { return "\"\"" }
        return String(s.dropFirst().dropLast())
    }

    private static func bridgeBootstrapScript(theme: String, locale: String, pluginID: String, pageID: String, renderMode: String) -> String {
        let jsTheme = jsStringLiteral(theme), jsLocale = jsStringLiteral(locale)
        let jsPluginID = jsStringLiteral(pluginID), jsPageID = jsStringLiteral(pageID), jsRenderMode = jsStringLiteral(renderMode)
        return """
        (function(){if(window.nola)return;var currentTheme=\(jsTheme),currentLocale=\(jsLocale),listeners={themeChange:[],localeChange:[],workspaceChange:[]},pending=Object.create(null),seq=0;
        function applyThemeVars(m){currentTheme=m==='dark'?'dark':'light';var r=document.documentElement;if(!r)return;r.setAttribute('data-appearance',currentTheme);r.style.colorScheme=currentTheme;var d=currentTheme==='dark';
        r.style.setProperty('--nola-theme',currentTheme);r.style.setProperty('--nola-bg',d?'#161618':'#fafaf9');r.style.setProperty('--nola-surface',d?'#1f1f23':'#ffffff');
        r.style.setProperty('--nola-surface-raised',d?'#27272c':'#f4f4f2');r.style.setProperty('--nola-text',d?'#f4f4f5':'#18181b');r.style.setProperty('--nola-text-secondary',d?'#a1a1aa':'#52525b');
        r.style.setProperty('--nola-border',d?'rgba(255,255,255,0.12)':'rgba(24,24,27,0.10)');r.style.setProperty('--nola-accent',d?'#d4a276':'#c15f3c');}
        window.__nolaApplyTheme=function(m){applyThemeVars(m);var cbs=listeners.themeChange||[];for(var i=0;i<cbs.length;i++){try{cbs[i](currentTheme);}catch(_){}}};
        window.__nolaResolveBridge=function(e){if(!e||!e.id)return;var x=pending[e.id];if(!x)return;delete pending[e.id];if(e.ok){x.resolve(e.payload===undefined?null:e.payload);}else{x.reject(new Error(String(e.payload||'Bridge error')));}};
        function invoke(method,params){return new Promise(function(resolve,reject){var id='nola_'+(++seq);pending[id]={resolve:resolve,reject:reject};
        try{window.webkit.messageHandlers.\(bridgeMessageName).postMessage({id:id,method:method,params:params||{}});}catch(err){delete pending[id];reject(err);}});}
        var sdk=Object.freeze({
        context:Object.freeze({get:function(){return invoke('context.get',{});}}),
        storage:Object.freeze({get:function(k){return invoke('storage.get',{key:String(k)});},set:function(k,v){return invoke('storage.set',{key:String(k),value:v});},delete:function(k){return invoke('storage.delete',{key:String(k)});}}),
        ui:Object.freeze({setBadge:function(c){return invoke('ui.setBadge',{count:c==null?null:Number(c)});},toast:function(m,l){return invoke('ui.toast',{message:String(m||''),level:String(l||'info')});}}),
        chat:Object.freeze({openWithPrompt:function(o){var opts=typeof o==='string'?{prompt:o}:(o||{});return invoke('chat.openWithPrompt',{prompt:String(opts.prompt||''),newConversation:Boolean(opts.newConversation)});}}),
        on:function(ev,cb){if(typeof cb!=='function')return function(){};if(!listeners[ev])listeners[ev]=[];listeners[ev].push(cb);return function(){var l=listeners[ev];if(!l)return;var i=l.indexOf(cb);if(i>=0)l.splice(i,1);};},
        meta:Object.freeze({pluginId:\(jsPluginID),pageId:\(jsPageID),renderMode:\(jsRenderMode),locale:currentLocale})});
        Object.defineProperty(window,'nola',{value:sdk,writable:false,configurable:false});
        if(document.documentElement){applyThemeVars(currentTheme);}else{document.addEventListener('DOMContentLoaded',function(){applyThemeVars(currentTheme);},{once:true});}})();
        """
    }
}

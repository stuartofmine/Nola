// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents the conversation-scoped managed browser and Chrome connection controls.

import Observation
import SwiftUI
import WebKit

struct MacInspectorBrowserView: View {
    @Bindable var model: MacWorkspaceModel
    @Bindable var chrome: MacInspectorChromeModel
    @State private var showsExpandedBrowser = false

    var body: some View {
        browserContent
            .accessibilityIdentifier("mac-inspector-browser")
            .sheet(isPresented: $showsExpandedBrowser) {
                MacExpandedManagedBrowserView(
                    model: model,
                    onSelectPage: { index in
                        Task { await model.switchManagedBrowserPage(to: index) }
                    }
                )
            }
    }

    private var browserContent: some View {
        VStack(alignment: .leading, spacing: 12) {
            MacInspectorSection(
                title: String(localized: "Managed Browser", table: "Chat"),
                showsDivider: false
            ) {
                HStack(spacing: 10) {
                    Image(systemName: "rectangle.connected.to.line.below")
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(MacDesignColor.brand)
                        .frame(width: 30, height: 30)
                        .background(
                            MacDesignColor.brand.opacity(0.09),
                            in: Circle()
                        )
                    VStack(alignment: .leading, spacing: 3) {
                        Text(String(localized: "One persistent browser session is shared by this conversation.", table: "Chat"))
                            .font(.system(size: MacDesignTokens.Typography.inspectorCaption))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 4)
                    if let browser = model.selectedConversationBrowserSnapshot,
                       browser.pages.count > 1 {
                        Text(browser.pages.count.formatted())
                            .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .frame(height: 22)
                            .background(Color.primary.opacity(0.055), in: Capsule())
                    }
                    Text(
                        model.selectedConversationHasManagedBrowser
                            ? String(localized: "Connected", table: "Chat")
                            : String(localized: "Available", table: "Chat")
                    )
                        .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .semibold))
                        .foregroundStyle(
                            model.selectedConversationHasManagedBrowser
                                ? MacDesignColor.success
                                : Color.secondary
                        )
                }
            }

            if let browser = model.selectedConversationBrowserSnapshot {
                if !browser.pages.isEmpty {
                    browserPageTabs(browser.pages)
                }

                if !showsExpandedBrowser,
                   let previewURL = browser.previewURL,
                   let url = URL(string: previewURL) {
                    ZStack(alignment: .topTrailing) {
                        MacManagedBrowserSurface(url: url, owner: model.selectedConversationID ?? "", sessionID: browser.sessionID)
                            .frame(minHeight: 300, idealHeight: 390, maxHeight: 500)
                        Button {
                            showsExpandedBrowser = true
                        } label: {
                            Image(systemName: "arrow.up.left.and.arrow.down.right")
                                .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                                .foregroundStyle(Color("NolaTextPrimary"))
                                .frame(width: 28, height: 28)
                                .background(MacDesignColor.panel, in: Circle())
                                .overlay(Circle().strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
                        }
                        .buttonStyle(.plain)
                        .padding(10)
                        .help(String(localized: "Expand"))
                        .accessibilityLabel(String(localized: "Expand"))
                    }
                    .clipShape(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                            .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                    }
                }

                if browser.activePage == nil {
                    Text(
                        String.localizedStringWithFormat(
                            String(localized: "Last updated %@", table: "Chat"),
                            browser.updatedAt.formatted(date: .omitted, time: .shortened)
                        )
                    )
                    .font(.system(size: MacDesignTokens.Typography.inspectorCaption))
                    .foregroundStyle(.tertiary)
                }
            }

            MacInspectorSection(
                title: "Chrome",
                showsDivider: false
            ) {
                toolStatus(
                    String(localized: "Chrome Extension", table: "Chat"),
                    symbol: "puzzlepiece.extension",
                    available: chrome.snapshot.isExtensionConnected,
                    status: browserStatusTitle
                )
                Text(browserStatusDetail)
                    .font(.system(size: 12.5))
                    .foregroundStyle(.primary.opacity(0.86))
                    .fixedSize(horizontal: false, vertical: true)
                if !chrome.snapshot.isExtensionConnected || chrome.snapshot.errorMessage != nil {
                    ViewThatFits(in: .horizontal) {
                        chromeActions(horizontal: true)
                        chromeActions(horizontal: false)
                    }
                }
                if let error = chrome.actionError {
                    Label(error, systemImage: "exclamationmark.triangle.fill")
                        .font(.callout).foregroundStyle(MacDesignColor.danger)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
    }

    @ViewBuilder private func chromeActions(horizontal: Bool) -> some View {
        let layout = horizontal
            ? AnyLayout(HStackLayout(spacing: 8))
            : AnyLayout(VStackLayout(alignment: .leading, spacing: 8))
        layout {
            switch chrome.snapshot.presentationState {
            case .connected:
                EmptyView()
            case .browserNotRunning:
                Button {
                    chrome.openBrowser()
                } label: {
                    Label(String(localized: "Open Browser", table: "Chat"), systemImage: "arrow.up.right.square")
                }
            case .extensionIdle:
                Button {
                    chrome.checkConnection()
                } label: {
                    HStack(spacing: 6) {
                        if chrome.isCheckingConnection {
                            ProgressView().controlSize(.small)
                        } else {
                            Image(systemName: "arrow.clockwise")
                        }
                        Text(String(localized: "Check Connection", table: "Chat"))
                    }
                }
                .disabled(chrome.isCheckingConnection)
                Button {
                    chrome.openExtensions()
                } label: {
                    Label(String(localized: "Open Extensions", table: "Chat"), systemImage: "puzzlepiece.extension")
                }
            case .needsSetup, .browserUnavailable, .failed:
                Button {
                    chrome.installAndOpenExtensions()
                } label: {
                    Label(String(localized: "Install Extension", table: "Chat"), systemImage: "square.and.arrow.down")
                }
                Button {
                    chrome.openBrowser()
                } label: {
                    Label(String(localized: "Open Browser", table: "Chat"), systemImage: "arrow.up.right.square")
                }
            }
        }
        .buttonStyle(MacActionButtonStyle())
        .controlSize(.small)
    }

    private func browserPageTabs(_ pages: [MacConversationBrowserPage]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(pages) { page in
                    Button {
                        guard !page.isActive else { return }
                        Task { await model.switchManagedBrowserPage(to: page.index) }
                    } label: {
                        HStack(spacing: 6) {
                            Image(systemName: "globe")
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .semibold))
                            Text(page.displayTitle)
                                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: page.isActive ? .semibold : .medium))
                                .lineLimit(1)
                                .truncationMode(.tail)
                        }
                        .foregroundStyle(page.isActive ? MacDesignColor.brand : Color.secondary)
                        .padding(.horizontal, 12)
                        .frame(maxWidth: 190)
                        .frame(height: 29)
                        .background(
                            page.isActive ? MacDesignColor.brand.opacity(0.11) : MacDesignColor.subtleFill,
                            in: Capsule(style: .continuous)
                        )
                        .overlay {
                            Capsule(style: .continuous)
                                .strokeBorder(
                                    page.isActive ? MacDesignColor.brand.opacity(0.28) : MacDesignColor.glassRim,
                                    lineWidth: 1
                                )
                        }
                    }
                    .buttonStyle(.plain)
                    .help(page.url)
                }
            }
        }
    }
    private var browserStatusTitle: String {
        if model.executionLocation == .connectedHost {
            return String(localized: "Connected Host", table: "Chat")
        }
        switch chrome.snapshot.presentationState {
        case .connected:
            return NSLocalizedString("mac.extensions.status.connected", value: "Connected", comment: "Chrome connection state")
        case .browserNotRunning:
            return String(localized: "Browser Not Running", table: "Chat")
        case .extensionIdle:
            return String(localized: "Extension Idle", table: "Chat")
        case .browserUnavailable:
            return String(localized: "Browser Unavailable", table: "Chat")
        case .needsSetup, .failed:
            return String(localized: "Setup Required", table: "Chat")
        }
    }

    private var browserStatusDetail: String {
        if model.executionLocation == .connectedHost {
            return String(localized: "Browser actions are provided by the connected host.", table: "Chat")
        }
        switch chrome.snapshot.presentationState {
        case .connected:
            return NSLocalizedString("mac.extensions.chrome.detail.connected", value: "Nola can inspect and operate your active Chrome tabs.", comment: "Chrome connection detail")
        case .browserNotRunning:
            return String(localized: "Browser is not running. It will connect automatically when opened.", table: "Chat")
        case .extensionIdle:
            return String(localized: "Browser extension is idle or waiting to wake.", table: "Chat")
        case .browserUnavailable:
            return String(localized: "Install Chrome, Edge, Brave, or Arc to use the browser extension.", table: "Chat")
        case .failed:
            return chrome.snapshot.errorMessage
                ?? NSLocalizedString("mac.extensions.chrome.detail.waiting", value: "Open Chrome and enable the Nola extension to finish connecting.", comment: "Chrome connection detail")
        case .needsSetup:
            return NSLocalizedString("mac.extensions.chrome.detail.waiting", value: "Open Chrome and enable the Nola extension to finish connecting.", comment: "Chrome connection detail")
        }
    }

    private func toolStatus(
        _ title: String,
        symbol: String,
        available: Bool,
        status: String? = nil
    ) -> some View {
        HStack(spacing: 9) {
            Image(systemName: symbol)
                .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                .frame(width: 26, height: 26)
                .foregroundStyle(available ? Color.accentColor : Color.secondary)
                .background(
                    (available ? Color.accentColor : Color.primary).opacity(available ? 0.075 : 0.028),
                    in: Circle()
                )
            Text(title)
            Spacer()
            Text(status ?? (available ? String(localized: "Enabled") : String(localized: "Disabled")))
                .font(.system(size: MacDesignTokens.Typography.inspectorCaption, weight: .medium))
                .foregroundStyle(available ? MacDesignColor.success : Color.secondary)
        }
        .font(.system(size: MacDesignTokens.Typography.inspectorBody))
        .frame(minHeight: 34)
        .accessibilityElement(children: .combine)
        .accessibilityLabel(Text(LocalizedStringKey(title)))
        .accessibilityValue(
            Text(
                available
                    ? String(localized: "Enabled")
                    : String(localized: "Disabled")
            )
        )
    }
}

struct MacManagedBrowserSurface: NSViewRepresentable {
    let url: URL
    let owner: String
    let sessionID: String?

    var documentIdentity: MacManagedBrowserDocumentIdentity {
        .init(owner: owner, sessionID: sessionID, endpoint: url)
    }

    final class Coordinator {
        var documentIdentity: MacManagedBrowserDocumentIdentity?
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeNSView(context: Context) -> WKWebView {
        let configuration = WKWebViewConfiguration()
        configuration.websiteDataStore = .nonPersistent()
        let view = WKWebView(frame: .zero, configuration: configuration)
        view.setValue(false, forKey: "drawsBackground")
        view.load(URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData))
        context.coordinator.documentIdentity = documentIdentity
        return view
    }

    func updateNSView(_ view: WKWebView, context: Context) {
        // The preview document owns its frame stream. Frame timestamps never
        // navigate WebKit or reset focus, scrolling and reconnect state.
        guard context.coordinator.documentIdentity != documentIdentity else { return }
        context.coordinator.documentIdentity = documentIdentity
        view.load(URLRequest(url: url, cachePolicy: .reloadIgnoringLocalCacheData))
    }
}

struct MacManagedBrowserDocumentIdentity: Equatable {
    let owner: String
    let sessionID: String?
    let endpoint: URL
}

private struct MacExpandedManagedBrowserView: View {
    @Bindable var model: MacWorkspaceModel
    let onSelectPage: (Int) -> Void
    @Environment(\.dismiss) private var dismiss

    private var browser: MacConversationBrowserSnapshot? { model.selectedConversationBrowserSnapshot }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 10) {
                Image(systemName: "safari")
                    .foregroundStyle(MacDesignColor.brand)
                Text(String(localized: "Managed Browser", table: "Chat"))
                    .font(.system(size: 13.5, weight: .semibold))
                Spacer()
                Button {
                    dismiss()
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .semibold))
                        .foregroundStyle(Color("NolaTextPrimary"))
                        .frame(width: 28, height: 28)
                }
                .buttonStyle(.plain)
                .keyboardShortcut(.cancelAction)
                .help(String(localized: "Close"))
                .accessibilityLabel(String(localized: "Close"))
            }
            .padding(.horizontal, 16)
            .frame(height: 50)

            Divider().opacity(0.55)

            if let browser, browser.pages.count > 1 {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(browser.pages) { page in
                            Button {
                                guard !page.isActive else { return }
                                onSelectPage(page.index)
                            } label: {
                                HStack(spacing: 6) {
                                    Image(systemName: "globe")
                                    Text(page.displayTitle)
                                        .lineLimit(1)
                                }
                                .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: page.isActive ? .semibold : .medium))
                                .foregroundStyle(page.isActive ? MacDesignColor.brand : Color.secondary)
                                .padding(.horizontal, 12)
                                .frame(maxWidth: 240)
                                .frame(height: 31)
                                .background(
                                    page.isActive ? MacDesignColor.brand.opacity(0.11) : MacDesignColor.subtleFill,
                                    in: Capsule(style: .continuous)
                                )
                                .overlay {
                                    Capsule(style: .continuous)
                                        .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                                }
                            }
                            .buttonStyle(.plain)
                            .help(page.url)
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                }
            }

            if let browser, let previewURL = browser.previewURL.flatMap(URL.init(string:)) {
                MacManagedBrowserSurface(url: previewURL, owner: model.selectedConversationID ?? "", sessionID: browser.sessionID)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .clipShape(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                            .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                    }
                    .padding([.horizontal, .bottom], 14)
            } else {
                ContentUnavailableView(
                    String(localized: "Managed Browser", table: "Chat"),
                    systemImage: "safari"
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 560, idealWidth: 1120, minHeight: 420, idealHeight: 760)
        .background(MacDesignColor.inspector)
    }
}

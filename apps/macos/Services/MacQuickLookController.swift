// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides native Quick Look previews for chat attachments and generated files.

import AppKit
import Foundation
import ImageIO
import Quartz
import SwiftUI

@MainActor
final class MacQuickLookController: NSObject, NSWindowDelegate {
    static let shared = MacQuickLookController()

    private var previewURLs: [URL] = []
    private var currentIndex = 0
    private var window: NSWindow?
    private var scopedURLs: [URL] = []

    func preview(_ file: AppleConversationResource, mimeType: String?) async throws {
        // Import may normalize a large PNG to JPEG while preserving its original name.
        // Quick Look can then select the wrong decoder from the filename.
        let image = try await Self.staticImage(file, mimeType: mimeType)
        try Task.checkCancellation()
        preview([file.url], image: image)
    }

    @concurrent private static func staticImage(_ file: AppleConversationResource, mimeType: String?) async throws -> CGImage? {
        guard mimeType == "image/png" || mimeType == "image/jpeg" else { return nil }
        let data = try file.contents()
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) == 1 else { return nil }
        return AppleInlineImage.thumbnail(data: data, maxPixels: 4096)
    }

    func preview(_ urls: [URL], startingAt index: Int = 0) {
        preview(urls, startingAt: index, image: nil)
    }

    private func preview(_ urls: [URL], startingAt index: Int = 0, image: CGImage?) {
        let requestedURL = urls.indices.contains(index) ? urls[index] : nil
        window?.close()
        let localURLs = urls.filter { MacFilePreviewPolicy.isLocalFileURL($0) }
        scopedURLs = localURLs.filter { $0.startAccessingSecurityScopedResource() }
        let readableURLs = localURLs.filter { url in
            FileManager.default.isReadableFile(atPath: url.path)
        }
        guard !readableURLs.isEmpty else {
            releaseAccess()
            let alert = NSAlert()
            alert.messageText = String(localized: "Unable to Preview File")
            alert.informativeText = String(localized: "The file could not be read.")
            if let host = NSApp.keyWindow { alert.beginSheetModal(for: host) }
            else { alert.runModal() }
            return
        }
        previewURLs = readableURLs
        currentIndex = requestedURL.flatMap { readableURLs.firstIndex(of: $0) } ?? 0
        let preview = NSHostingView(rootView: MacDocumentPreviewGallery(
            urls: readableURLs, index: currentIndex, image: image, close: { [weak self] in self?.window?.close() }
        ) { [weak self] index in
            self?.currentIndex = index
            self?.window?.title = readableURLs[index].lastPathComponent
        })
        preview.frame = NSRect(x: 0, y: 0, width: 800, height: 680)
        let panel = NSWindow(contentRect: preview.frame, styleMask: [.titled, .closable, .resizable, .miniaturizable], backing: .buffered, defer: false)
        panel.isReleasedWhenClosed = false
        panel.title = readableURLs[currentIndex].lastPathComponent
        panel.contentView = preview
        panel.delegate = self
        window = panel
        panel.center()
        panel.makeKeyAndOrderFront(nil)
    }

    func windowWillClose(_ notification: Notification) {
        (notification.object as? NSWindow)?.contentView = nil
        window = nil
        releaseAccess()
    }

    private func releaseAccess() {
        scopedURLs.forEach { $0.stopAccessingSecurityScopedResource() }
        scopedURLs = []
        previewURLs.removeAll(keepingCapacity: false)
        currentIndex = 0
    }
}

private struct MacDocumentPreviewGallery: View {
    let urls: [URL]
    @State var index: Int
    let image: CGImage?
    let close: () -> Void
    let onSelectionChanged: (Int) -> Void
    @State private var copiedPath = false
    @State private var copyFeedbackTask: Task<Void, Never>?

    private var currentURL: URL { urls[index] }

    var body: some View {
        VStack(spacing: 0) {
            if image == nil && MacFilePreviewPolicy.isMarkdown(currentURL) {
                if urls.count > 1 {
                    navigation.padding(8)
                }
                MacCodeReferenceInspector(
                    reference: MacCodeReference(url: currentURL, line: nil, column: nil),
                    canReadLocally: true,
                    close: close
                )
                .id(currentURL)
            } else {
                nativePreview
            }
        }
        .onChange(of: index) { _, value in
            copiedPath = false
            onSelectionChanged(value)
        }
        .onDisappear {
            copyFeedbackTask?.cancel()
        }
    }

    private var navigation: some View {
        HStack(spacing: 4) {
            Button { index -= 1 } label: { Image(systemName: "chevron.backward") }
                .buttonStyle(.borderless)
                .disabled(index == 0)
                .accessibilityLabel(String(localized: "Previous File"))
                .keyboardShortcut(.leftArrow, modifiers: .command)
            Text("\(index + 1) / \(urls.count)")
                .font(.system(size: 11, weight: .medium, design: .monospaced))
                .foregroundStyle(.secondary)
            Button { index += 1 } label: { Image(systemName: "chevron.forward") }
                .buttonStyle(.borderless)
                .disabled(index == urls.count - 1)
                .accessibilityLabel(String(localized: "Next File"))
                .keyboardShortcut(.rightArrow, modifiers: .command)
        }
    }

    @ViewBuilder private var nativePreview: some View {
        HStack(spacing: 8) {
            if urls.count > 1 {
                navigation
                Divider()
                    .frame(height: 14)
            }

            Text(currentURL.lastPathComponent)
                .font(.system(size: 12, weight: .medium))
                .foregroundStyle(.primary)
                .lineLimit(1)
                .truncationMode(.middle)
                .help(currentURL.path)

            Spacer(minLength: 12)

            HStack(spacing: 4) {
                Button {
                    NSWorkspace.shared.activateFileViewerSelecting([currentURL])
                } label: {
                    Label(String(localized: "Reveal in Finder"), systemImage: "folder")
                        .font(.system(size: 11.5, weight: .medium))
                }
                .buttonStyle(.borderless)
                .help(String(localized: "Reveal in Finder"))

                Divider()
                    .frame(height: 12)

                Button {
                    NSWorkspace.shared.open(currentURL)
                } label: {
                    Label(String(localized: "Open"), systemImage: "arrow.up.forward.app")
                        .font(.system(size: 11.5, weight: .medium))
                }
                .buttonStyle(.borderless)
                .help(String(localized: "Open with Default App"))

                Divider()
                    .frame(height: 12)

                Button {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(currentURL.path, forType: .string)
                    copiedPath = true
                    copyFeedbackTask?.cancel()
                    copyFeedbackTask = Task { @MainActor in
                        try? await Task.sleep(for: .seconds(1.5))
                        guard !Task.isCancelled else { return }
                        copiedPath = false
                    }
                } label: {
                    Label(
                        copiedPath ? String(localized: "Copied") : String(localized: "Copy Path"),
                        systemImage: copiedPath ? "checkmark" : "doc.on.doc"
                    )
                    .font(.system(size: 11.5, weight: .medium))
                }
                .buttonStyle(.borderless)
                .help(String(localized: "Copy Path"))
            }
            .foregroundStyle(.secondary)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(MacDesignColor.canvas)

        Divider()

        if let image {
            Image(image, scale: 1, label: Text(currentURL.lastPathComponent))
                .resizable().scaledToFit().frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            MacNativeDocumentPreview(url: currentURL).id(currentURL)
        }
    }
}

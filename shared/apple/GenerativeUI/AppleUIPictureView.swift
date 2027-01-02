// SPDX-License-Identifier: AGPL-3.0-only
// A picture of an interface. Core decides which addresses may be loaded (`StoredUiSurface.pictures`).
import ImageIO
import SwiftUI

/// How the app that shows an interface gets its pictures. The iPhone also knows the files of a paired host.
struct AppleUIPictures {
    var load: @Sendable (String) async throws -> CGImage = { try await AppleUIWebPicture.load($0) }
    var viewer: ((CGImage, String) -> AnyView)?
}

extension EnvironmentValues {
    @Entry var appleUIPictures = AppleUIPictures()
}

/// Pictures from the web, without cookies and with nothing kept on disk.
private nonisolated enum AppleUIWebPicture {
    private static let maximumBytes = 24 * 1024 * 1024
    private static let session: URLSession = {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.timeoutIntervalForRequest = 20
        configuration.timeoutIntervalForResource = 60
        configuration.httpShouldSetCookies = false
        configuration.httpCookieAcceptPolicy = .never
        return URLSession(configuration: configuration)
    }()
    private static let ready: NSCache<NSString, CGImage> = {
        let cache = NSCache<NSString, CGImage>(); cache.totalCostLimit = 64 * 1024 * 1024; return cache
    }()

    static func load(_ address: String) async throws -> CGImage {
        if let image = ready.object(forKey: address as NSString) { return image }
        guard let url = URL(string: address), ["http", "https"].contains(url.scheme?.lowercased() ?? "") else { throw URLError(.badURL) }
        let (file, response) = try await session.download(from: url)
        defer { try? FileManager.default.removeItem(at: file) }
        guard let status = (response as? HTTPURLResponse)?.statusCode, (200..<300).contains(status) else { throw URLError(.badServerResponse) }
        guard let size = try file.resourceValues(forKeys: [.fileSizeKey]).fileSize, size <= maximumBytes else { throw URLError(.dataLengthExceedsMaximum) }
        // Never more points than a screen shows, so that a large photo does not fill the memory.
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true, kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true, kCGImageSourceThumbnailMaxPixelSize: 1600,
        ]
        guard let source = CGImageSourceCreateWithURL(file as CFURL, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { throw URLError(.cannotDecodeContentData) }
        ready.setObject(image, forKey: address as NSString, cost: image.bytesPerRow * image.height)
        return image
    }
}

/// Its room is there before the picture is, so nothing moves when it arrives.
struct AppleUIPictureView: View {
    let source, alt, caption: String
    let ratio: CGFloat
    let contain: Bool
    let width: CGFloat?
    let opens: Bool
    @State private var image: CGImage?
    @State private var failed = false
    @State private var attempt = 0
    @State private var viewing = false
    @Environment(\.appleUIPictures) private var pictures
    @Environment(\.openURL) private var openURL
    @Environment(\.colorScheme) private var colorScheme

    private struct Request: Equatable { let source: String; let attempt: Int }
    private var label: String { alt.isEmpty ? caption : alt }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        VStack(alignment: .leading, spacing: 6) {
            Group {
                if image != nil, opens { Button(action: open) { frame }.buttonStyle(.plain) }
                else if failed, !source.isEmpty, opens { Button { failed = false; attempt += 1 } label: { frame }.buttonStyle(.plain) }
                else { frame }
            }
            .background(Color.primary.opacity(0.04), in: shape).clipShape(shape)
            .overlay { shape.strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10), lineWidth: 0.75) }
            .accessibilityLabel(label)
            if !caption.isEmpty { Text(caption).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
        .frame(width: width)
        .task(id: Request(source: source, attempt: attempt)) {
            image = nil
            guard !source.isEmpty else { failed = true; return }
            failed = false
            do {
                let loaded = try await pictures.load(source)
                try Task.checkCancellation()
                withAnimation(.easeOut(duration: 0.26)) { image = loaded }
            } catch { if !Task.isCancelled { failed = true } }
        }
        #if os(iOS)
        .fullScreenCover(isPresented: $viewing) { if let image, let viewer = pictures.viewer { viewer(image, label) } }
        #endif
    }

    private var frame: some View {
        AppleUIPictureFrame(ratio: ratio) {
            ZStack {
                Color.clear
                if let image {
                    Image(decorative: image, scale: 1).resizable().aspectRatio(contentMode: contain ? .fit : .fill).transition(.opacity)
                } else if failed {
                    VStack(spacing: 6) {
                        Image(systemName: "photo").font(.body)
                        if width == nil, !label.isEmpty { Text(label).font(.caption).multilineTextAlignment(.center).lineLimit(2) }
                    }
                    .foregroundStyle(.secondary).padding(10)
                }
            }
        }
        .contentShape(Rectangle())
    }

    private func open() {
        if pictures.viewer != nil { viewing = true }
        else if let url = URL(string: source), url.scheme != nil { openURL(url) }
    }
}

/// As wide as its room, as high as the ratio says and never higher than 420 points, whatever the picture measures.
private struct AppleUIPictureFrame: Layout {
    let ratio: CGFloat
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width.flatMap { $0.isFinite ? max(0, $0) : nil } ?? 320
        return CGSize(width: width, height: min(width / ratio, 420))
    }
    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for view in subviews { view.place(at: CGPoint(x: bounds.midX, y: bounds.midY), anchor: .center, proposal: ProposedViewSize(bounds.size)) }
    }
}

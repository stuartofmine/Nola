// SPDX-License-Identifier: AGPL-3.0-only
import AVFoundation
import CoreImage
import Foundation
import ImageIO
import PhotosUI
import SwiftUI
import UIKit
import Vision
import VisionKit

nonisolated enum IOSMobilePairingFailure: Error {
    case invalid, worker, expired, denied, unavailable

    var message: String {
        switch self {
        case .invalid: String(localized: "model.web_host.scan.invalid")
        case .worker: String(localized: "model.web_host.scan.worker")
        case .expired: String(localized: "model.web_host.scan.expired")
        case .denied: String(localized: "model.web_host.scan.denied")
        case .unavailable: String(localized: "model.web_host.scan.unavailable")
        }
    }
}

/// Only a local format check. Core authenticates the ticket and its expiry when
/// the user confirms. Never navigate to the URL or bind it to an address field.
nonisolated struct IOSMobilePairingLink: Sendable, CustomStringConvertible {
    let value: String
    let invitationID: String
    let expiresAt: Date
    var description: String { "<Nola mobile invitation>" }

    private struct Ticket: Decodable {
        let v: Int
        let room_id: String
        let role: String
        let device_id: String
        let exp: Int64
    }

    init(_ raw: String) throws(IOSMobilePairingFailure) {
        guard raw.utf8.count <= 8192 else { throw .invalid }
        let text = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if text.lowercased().hasPrefix("nola-worker-relay:") { throw .worker }
        let pieces = text.split(separator: "#", omittingEmptySubsequences: false)
        guard pieces.count == 2, !text.contains(where: { $0.isWhitespace || $0 == "\\" }),
              let origin = AppleHostConnectionSetup.endpoint(String(pieces[0])),
              origin.scheme?.lowercased() == "https" ||
                (origin.scheme?.lowercased() == "http" && ["localhost", "127.0.0.1", "[::1]", "::1"].contains(origin.host?.lowercased())) else { throw .invalid }

        let allowed: Set<Substring> = ["v", "r", "ct", "pk", "psk", "relays", "probe_ms"]
        var fields: [Substring: Substring] = [:]
        for pair in pieces[1].split(separator: "&", omittingEmptySubsequences: false) {
            let parts = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
            guard parts.count == 2, allowed.contains(parts[0]), fields[parts[0]] == nil else { throw .invalid }
            fields[parts[0]] = parts[1]
        }
        guard fields["v"] == "1",
              let room = fields["r"], room.utf8.count == 52,
              room.utf8.allSatisfy({ (97...122).contains($0) || (50...55).contains($0) }),
              let pk = fields["pk"], Self.decode(pk)?.count == 32,
              let psk = fields["psk"], Self.decode(psk)?.count == 32,
              let ticket = fields["ct"]?.split(separator: ".", omittingEmptySubsequences: false),
              ticket.count == 2, Self.decode(ticket[1])?.count == 64,
              let data = Self.decode(ticket[0]),
              let payload = try? JSONDecoder().decode(Ticket.self, from: data),
              payload.v == 1, payload.role == "mobile", payload.room_id == room,
              payload.device_id.hasPrefix("mob_"), payload.device_id.utf8.count == 16,
              payload.device_id.utf8.dropFirst(4).allSatisfy({ (48...57).contains($0) || (97...102).contains($0) }) else { throw .invalid }
        if let relays = fields["relays"], !relays.isEmpty, relays != "default", Self.decode(relays) == nil { throw .invalid }
        if let probe = fields["probe_ms"], UInt64(probe) == nil { throw .invalid }
        expiresAt = Date(timeIntervalSince1970: TimeInterval(payload.exp))
        guard expiresAt > Date() else { throw .expired }
        value = text
        // This short reference is for comparing screens, never authentication.
        invitationID = payload.device_id.suffix(6).uppercased()
    }

    private static func decode(_ text: Substring) -> Data? {
        guard !text.isEmpty, text.utf8.allSatisfy({
            (65...90).contains($0) || (97...122).contains($0) || (48...57).contains($0) || $0 == 45 || $0 == 95
        }) else { return nil }
        let base64 = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/")
        return Data(base64Encoded: base64 + String(repeating: "=", count: (4 - base64.utf8.count % 4) % 4))
    }

    /// The system picker supplies just the selected image. Downsample before
    /// decoding and keep both the image and barcode payload off the main actor.
    @concurrent static func readPhoto(_ data: Data) async throws -> Self? {
        try Task.checkCancellation()
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 2560,
        ]
        guard data.count <= 50 * 1024 * 1024,
              let source = CGImageSourceCreateWithData(data as CFData, nil),
              let image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary) else { return nil }
        let request = VNDetectBarcodesRequest()
        request.symbologies = [.qr]
        try Task.checkCancellation()
        let detected: [VNBarcodeObservation]
        do {
            #if targetEnvironment(simulator)
            // Some simulator runtimes advertise an unavailable accelerator.
            for (stage, devices) in try request.supportedComputeStageDevices {
                if let cpu = devices.first(where: { if case .cpu = $0 { return true }; return false }) {
                    request.setComputeDevice(cpu, for: stage)
                }
            }
            #endif
            try VNImageRequestHandler(cgImage: image).perform([request])
            detected = request.results ?? []
        } catch {
            detected = []
        }
        try Task.checkCancellation()
        if !detected.isEmpty {
            guard detected.count == 1, let value = detected.first?.payloadStringValue else { return nil }
            return try Self(value)
        }
        // Vision can also return zero observations for a valid dense QR.
        // Never retry a detected but ambiguous or rejected result.
        let context = CIContext(options: [.useSoftwareRenderer: true, .cacheIntermediates: false])
        guard let detector = CIDetector(ofType: CIDetectorTypeQRCode, context: context,
                                        options: [CIDetectorAccuracy: CIDetectorAccuracyHigh]) else { return nil }
        let codes = detector.features(in: CIImage(cgImage: image))
        guard codes.count == 1, let value = (codes.first as? CIQRCodeFeature)?.messageString else { return nil }
        return try Self(value)
    }
}

struct IOSMobilePairingInput: View {
    var showHandoffGuide = false
    var compactHeader = false
    let onRead: (IOSMobilePairingLink) -> Void
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.openURL) private var openURL
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @State private var photo: PhotosPickerItem?
    @State private var choosingPhoto = false
    @State private var requestingCamera = false
    @State private var scanning = false
    @State private var scannedLink: IOSMobilePairingLink?
    @State private var failure: Failure?

    private typealias Failure = IOSMobilePairingFailure

    var body: some View {
        let controlsLayout = dynamicTypeSize.isAccessibilitySize
            ? AnyLayout(VStackLayout(spacing: 8)) : AnyLayout(HStackLayout(spacing: 8))
        VStack(alignment: .leading, spacing: DesignTokens.spacing_md) {
            if !compactHeader || showHandoffGuide {
                Label {
                    if showHandoffGuide {
                        Text("navigation.directoryPairFirst").accessibilityIdentifier("connections.handoff.guide")
                    } else {
                        Text("model.web_host.scan.direction")
                    }
                } icon: {
                    Image(systemName: "laptopcomputer.and.iphone").accessibilityHidden(true)
                }
                .font(compactHeader ? .subheadline.weight(.medium) : .headline)
                .foregroundStyle(DesignTokens.contentColor)
                .fixedSize(horizontal: false, vertical: true)
            }
            if !compactHeader {
                Text("model.web_host.setup.start")
                    .font(.subheadline)
                    .foregroundStyle(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("model.web_host.first_steps")
            }
            controlsLayout { controls }
                .font(.subheadline.weight(.semibold))
                .multilineTextAlignment(.center)
                .disabled(requestingCamera || photo != nil)
            if !compactHeader {
                HStack(alignment: .firstTextBaseline, spacing: DesignTokens.spacing_sm) {
                    Image(systemName: "checkmark.shield").accessibilityHidden(true)
                    Text("model.web_host.scan.role").fixedSize(horizontal: false, vertical: true)
                }
                .font(.subheadline)
                .foregroundStyle(DesignTokens.secondaryContentColor)
            }
            if photo != nil {
                HStack {
                    ProgressView("model.web_host.scan.reading")
                    Spacer()
                    Button("common.cancel") { photo = nil }
                        .buttonStyle(.borderless).frame(minHeight: 44)
                }
            } else if let failure {
                Label(failure.message, systemImage: "exclamationmark.triangle")
                    .font(.subheadline)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityElement(children: .combine)
                    .accessibilityIdentifier("model.web_host.scan_error")
                if failure == .denied {
                    Button("data_source_detail.open_system_settings") {
                        if let settings = URL(string: UIApplication.openSettingsURLString) { openURL(settings) }
                    }
                    .buttonStyle(.borderless).frame(minHeight: 44)
                }
            }
        }
        .padding(.vertical, DesignTokens.spacing_sm)
        .photosPicker(isPresented: $choosingPhoto, selection: $photo, matching: .images, preferredItemEncoding: .current)
        .task(id: photo) {
            guard let photo else { return }
            failure = nil
            let image = try? await photo.loadTransferable(type: Data.self)
            guard !Task.isCancelled else { return }
            do {
                guard let image, let link = try await IOSMobilePairingLink.readPhoto(image) else {
                    throw Failure.invalid
                }
                guard !Task.isCancelled else { return }
                self.photo = nil
                onRead(link)
            } catch {
                guard !Task.isCancelled else { return }
                self.photo = nil
                failure = error as? Failure ?? .invalid
            }
        }
        .task(id: requestingCamera) {
            guard requestingCamera else { return }
            defer { requestingCamera = false }
            guard DataScannerViewController.isSupported, AVCaptureDevice.default(for: .video) != nil else {
                failure = .unavailable
                return
            }
            if AVCaptureDevice.authorizationStatus(for: .video) == .notDetermined {
                _ = await AVCaptureDevice.requestAccess(for: .video)
            }
            guard !Task.isCancelled else { return }
            let status = AVCaptureDevice.authorizationStatus(for: .video)
            guard status != .denied else { failure = .denied; return }
            guard status == .authorized, DataScannerViewController.isAvailable else { failure = .unavailable; return }
            scanning = true
        }
        .sheet(isPresented: $scanning, onDismiss: {
            guard let link = scannedLink else { return }
            scannedLink = nil
            onRead(link)
        }) {
            NavigationStack {
                MobilePairingCamera { result in
                    guard scanning else { return }
                    switch result {
                    case .success(let link): scannedLink = link
                    case .failure(let problem): failure = problem
                    }
                    scanning = false
                }
                .privacySensitive()
                .safeAreaInset(edge: .bottom) {
                    Text("model.web_host.scan.guide")
                        .font(.subheadline).foregroundStyle(.primary)
                        .frame(maxWidth: .infinity)
                        .padding()
                        .background(.regularMaterial)
                }
                .navigationTitle("model.web_host.scan")
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) {
                        Button("common.cancel") { scanning = false }
                            .accessibilityIdentifier("model.web_host.scan.cancel")
                    }
                }
            }
        }
        .onChange(of: scenePhase) { _, phase in
            if phase == .background { scanning = false; scannedLink = nil }
        }
    }

    @ViewBuilder private var controls: some View {
        Button {
            failure = nil
            requestingCamera = true
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "qrcode.viewfinder").accessibilityHidden(true)
                Text("model.web_host.scan")
            }
            .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 6))
        .accessibilityIdentifier("model.web_host.scan")
        Button { choosingPhoto = true } label: {
            HStack(spacing: 6) {
                Image(systemName: "photo").accessibilityHidden(true)
                Text("model.web_host.photo")
            }
            .frame(maxWidth: .infinity, minHeight: 44)
        }
        .buttonStyle(NolaSecondaryButtonStyle(horizontalPadding: 6))
        .accessibilityIdentifier("model.web_host.photo")
    }

    private struct MobilePairingCamera: UIViewControllerRepresentable {
        let finish: (Result<IOSMobilePairingLink, Failure>) -> Void

        func makeCoordinator() -> Coordinator { Coordinator(finish: finish) }

        func makeUIViewController(context: Context) -> DataScannerViewController {
            let scanner = DataScannerViewController(
                recognizedDataTypes: [.barcode(symbologies: [.qr])],
                qualityLevel: .accurate, recognizesMultipleItems: true,
                isHighFrameRateTrackingEnabled: false, isGuidanceEnabled: false,
                isHighlightingEnabled: true
            )
            scanner.delegate = context.coordinator
            Task { @MainActor [weak scanner] in
                guard let scanner, let delegate = scanner.delegate as? Coordinator else { return }
                do { try scanner.startScanning() }
                catch { delegate.complete(scanner, .failure(.unavailable)) }
            }
            return scanner
        }

        func updateUIViewController(_ scanner: DataScannerViewController, context: Context) {}

        static func dismantleUIViewController(_ scanner: DataScannerViewController, coordinator: Coordinator) {
            scanner.delegate = nil
            scanner.stopScanning()
        }

        final class Coordinator: DataScannerViewControllerDelegate {
            let finish: (Result<IOSMobilePairingLink, Failure>) -> Void
            init(finish: @escaping (Result<IOSMobilePairingLink, Failure>) -> Void) { self.finish = finish }

            func dataScanner(_ scanner: DataScannerViewController, didAdd added: [RecognizedItem], allItems: [RecognizedItem]) {
                guard allItems.count == 1, case let .barcode(code) = added.first,
                      let value = code.payloadStringValue else {
                    complete(scanner, .failure(.invalid))
                    return
                }
                do { complete(scanner, .success(try IOSMobilePairingLink(value))) }
                catch { complete(scanner, .failure(error)) }
            }

            func dataScanner(_ scanner: DataScannerViewController, becameUnavailableWithError error: DataScannerViewController.ScanningUnavailable) {
                complete(scanner, .failure(.unavailable))
            }

            func complete(_ scanner: DataScannerViewController, _ result: Result<IOSMobilePairingLink, Failure>) {
                guard scanner.delegate != nil else { return }
                scanner.delegate = nil
                scanner.stopScanning()
                finish(result)
            }
        }
    }
}

/// Reject an invitation before UIKit draws it, adds it to the undo stack,
/// or makes its contents available to accessibility and text services.
struct IOSComputerAddressField: UIViewRepresentable {
    @Binding var address: String
    @Binding var focused: Bool
    let receiveSetup: (String) -> Void
    let onSubmit: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(self) }

    // Form creates an off-screen row before attaching it to a window. Preserve
    // an explicit focus request from the Add button until UIKit can honor it.
    final class AddressField: UITextField {
        var focusOnAttach = false

        override func didMoveToWindow() {
            super.didMoveToWindow()
            if window != nil, focusOnAttach, isEnabled, !isFirstResponder {
                focusOnAttach = false
                becomeFirstResponder()
            }
        }
    }

    func makeUIView(context: Context) -> AddressField {
        let field = AddressField()
        field.delegate = context.coordinator
        field.addTarget(context.coordinator, action: #selector(Coordinator.edited), for: .editingChanged)
        field.accessibilityIdentifier = "model.web_host.url_field"
        field.attributedPlaceholder = NSAttributedString(
            string: String(localized: "model.web_host.url"),
            attributes: [.foregroundColor: UIColor(DesignTokens.mutedContentColor)]
        )
        field.textContentType = .URL
        field.keyboardType = .URL
        field.autocapitalizationType = .none
        field.autocorrectionType = .no
        field.spellCheckingType = .no
        field.returnKeyType = .next
        field.font = .preferredFont(forTextStyle: .body)
        field.adjustsFontForContentSizeCategory = true
        field.setContentCompressionResistancePriority(.defaultLow, for: .horizontal)
        return field
    }

    func updateUIView(_ field: AddressField, context: Context) {
        context.coordinator.parent = self
        let enabled = context.environment.isEnabled
        field.isEnabled = enabled
        if field.markedTextRange == nil, field.text != address, !field.isFirstResponder || !focused {
            field.text = address
        }
        let requestedFocus = enabled && focused
        let previousFocus = context.coordinator.lastSyncedFocus
        context.coordinator.lastSyncedFocus = requestedFocus
        field.focusOnAttach = requestedFocus && field.window == nil
        let shouldResign = field.isFirstResponder && (!enabled || (previousFocus && !requestedFocus))
        let shouldFocus = !field.isFirstResponder && requestedFocus
        guard field.window != nil, shouldResign || shouldFocus else { return }
        DispatchQueue.main.async { [weak field, weak coordinator = context.coordinator] in
            guard let field, let coordinator, field.window != nil, field.delegate === coordinator else { return }
            let wantsFocus = field.isEnabled && coordinator.parent.focused
            if shouldResign && !wantsFocus && field.isFirstResponder { field.resignFirstResponder() }
            if shouldFocus && wantsFocus && !field.isFirstResponder { field.becomeFirstResponder() }
        }
    }

    final class Coordinator: NSObject, UITextFieldDelegate {
        var parent: IOSComputerAddressField
        var lastSyncedFocus = false
        init(_ parent: IOSComputerAddressField) { self.parent = parent }

        private func accept(_ replacement: String) -> Bool {
            guard replacement.contains("#") || replacement.contains("?") || replacement.contains("{") ||
                    replacement.contains("psk=") || replacement.hasPrefix("nola-worker") else { return true }
            parent.receiveSetup(replacement)
            return false
        }

        func textField(_ field: UITextField, shouldChangeCharactersIn range: NSRange, replacementString string: String) -> Bool {
            accept(string)
        }

        @available(iOS 26, *)
        func textField(_ field: UITextField, shouldChangeCharactersInRanges ranges: [NSValue], replacementString string: String) -> Bool {
            accept(string)
        }

        @objc func edited(_ field: UITextField) {
            guard field.markedTextRange == nil else { return }
            let value = field.text ?? ""
            if accept(value) { parent.address = value } else { field.text = parent.address }
        }

        func textFieldDidBeginEditing(_ field: UITextField) {
            if !parent.focused { parent.focused = true }
        }

        func textFieldDidEndEditing(_ field: UITextField) {
            if parent.focused { parent.focused = false }
        }

        func textFieldShouldReturn(_ field: UITextField) -> Bool {
            guard field.markedTextRange == nil else { return false }
            parent.onSubmit()
            return false
        }
    }
}

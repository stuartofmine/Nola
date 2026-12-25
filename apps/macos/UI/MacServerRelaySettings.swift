// SPDX-License-Identifier: Apache-2.0
import AppKit
import CoreImage.CIFilterBuiltins
import SwiftUI

private nonisolated struct MacRelayNodeHealth: Decodable, Equatable, Identifiable, Sendable {
    let id: String
    let url: String
    let connected: Bool
}

private nonisolated struct MacRelayPairedDevice: Decodable, Equatable, Identifiable, Sendable {
    let device_id: String
    let role: String
    let label: String
    var id: String { device_id }
}

private nonisolated struct MacRelayStatusPayload: Decodable, Equatable, Sendable {
    let enabled: Bool
    let room_id: String
    let relay_health: [MacRelayNodeHealth]
    let paired_devices: [MacRelayPairedDevice]
}

private nonisolated struct MacRelayPairPayload: Decodable, Equatable, Sendable {
    let device_id: String
    let role: String
    let pairing_url: String
}

struct MacServerRelaySettings: View {
    let info: MacManagedNolaServerInfo
    @Environment(\.locale) private var locale
    @State private var expanded = false
    @State private var status: MacRelayStatusPayload?
    @State private var latestPair: MacRelayPairPayload?
    @State private var loading = false
    @State private var busy = false
    @State private var copied = false
    @State private var failedKey: String?

    private var relayLabel: AppleRelayText { AppleRelayText(locale) }

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 10) {
                Text(relayLabel("subtitle"))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)

                if let failedKey {
                    Text(relayLabel(failedKey)).font(.caption).foregroundStyle(.red)
                }

                if let status {
                    Toggle(relayLabel("enable"), isOn: Binding(
                        get: { status.enabled },
                        set: { next in Task { await setEnabled(next) } }
                    ))
                    .font(.callout)
                    .toggleStyle(.macSwitch)
                    .disabled(busy)

                    LabeledContent(relayLabel("roomId")) {
                        Text(status.room_id)
                            .font(.caption.monospaced())
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .textSelection(.enabled)
                    }

                    if !status.relay_health.isEmpty {
                        HStack(spacing: 6) {
                            ForEach(status.relay_health) { node in
                                let stateText = node.connected ? relayLabel("connected") : relayLabel("offline")
                                HStack(spacing: 4) {
                                    Circle()
                                        .fill(node.connected ? Color.green : Color.secondary)
                                        .frame(width: 6, height: 6)
                                    Text("\(node.id.uppercased()) · \(stateText)")
                                        .font(.caption2)
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 3)
                                .background(MacDesignColor.subtleFill, in: Capsule())
                            }
                        }
                    }

                    HStack(spacing: 8) {
                        Button(relayLabel("pairMobile")) { Task { await mintPairing("mobile") } }
                            .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(busy)
                        Button(relayLabel("pairWorker")) { Task { await mintPairing("worker") } }
                            .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(busy)
                        Button(relayLabel("rotateRoom")) { Task { await rotateRoom() } }
                            .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(busy)
                    }

                    if let pair = latestPair {
                        HStack(alignment: .center, spacing: 12) {
                            if let qrImage = renderQRImage(pair.pairing_url) {
                                Image(nsImage: qrImage)
                                    .interpolation(.none)
                                    .resizable()
                                    .frame(width: 112, height: 112)
                                    .padding(6)
                                    .background(Color.white, in: RoundedRectangle(cornerRadius: 8))
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                Text(pair.pairing_url)
                                    .font(.caption2.monospaced())
                                    .lineLimit(3)
                                    .truncationMode(.middle)
                                    .textSelection(.enabled)
                                let copyTitle = copied ? relayLabel("copied") : relayLabel("copyLink")
                                Button(copyTitle) {
                                    NSPasteboard.general.clearContents()
                                    NSPasteboard.general.setString(pair.pairing_url, forType: .string)
                                    copied = true
                                    Task {
                                        try? await Task.sleep(for: .seconds(2))
                                        copied = false
                                    }
                                }
                                .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                            }
                        }
                        .padding(8)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8))
                    }

                    if !status.paired_devices.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(relayLabel("devices")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            ForEach(status.paired_devices) { dev in
                                HStack {
                                    Text(dev.label).font(.caption)
                                    Text(dev.role).font(.caption2).foregroundStyle(.secondary)
                                    Spacer()
                                    Button(relayLabel("revoke")) { Task { await revoke(dev.device_id) } }
                                        .buttonStyle(.borderless).foregroundStyle(.red).controlSize(.small).disabled(busy)
                                }
                                .padding(.horizontal, 8).padding(.vertical, 4)
                                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 6))
                            }
                        }
                    }
                }
            }
            .padding(.vertical, 4)
        } label: {
            Label(relayLabel("title"), systemImage: "network.badge.shield.half.filled")
                .font(.callout.weight(.semibold))
            if loading || busy { ProgressView().controlSize(.small) }
        }
        .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac.server.relay"))
        .task(id: expanded) {
            if expanded { await load() }
        }
    }

    private func endpoint() -> AppleRemoteHostEndpoint {
        AppleRemoteHostEndpoint(baseURL: info.origin, token: info.accessToken, clientName: "NolaMac", useMobilePrefix: false)
    }

    private func load() async {
        loading = true
        failedKey = nil
        defer { loading = false }
        do {
            let ep = endpoint()
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/status"), timeout: 10
            )
        } catch {
            failedKey = "loadFailed"
        }
    }

    private func setEnabled(_ enabled: Bool) async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint()
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/config"),
                method: "POST", timeout: 15, jsonBody: ["enabled": enabled]
            )
        } catch { failedKey = "actionFailed" }
    }

    private func mintPairing(_ role: String) async {
        busy = true; failedKey = nil; copied = false; defer { busy = false }
        do {
            let ep = endpoint()
            latestPair = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayPairPayload.self, endpoint: ep, url: ep.url(path: "relay/pairings"),
                method: "POST", timeout: 15, jsonBody: ["role": role]
            )
            await load()
        } catch { failedKey = "actionFailed" }
    }

    private func revoke(_ deviceId: String) async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint()
            _ = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/pairings/\(deviceId)/revoke"),
                method: "POST", timeout: 15, jsonBody: [:]
            )
            if latestPair?.device_id == deviceId { latestPair = nil }
            await load()
        } catch { failedKey = "actionFailed" }
    }

    private func rotateRoom() async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint()
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/rotate"),
                method: "POST", timeout: 15, jsonBody: [:]
            )
            latestPair = nil
            await load()
        } catch { failedKey = "actionFailed" }
    }

    private func renderQRImage(_ text: String) -> NSImage? {
        guard let data = text.data(using: .utf8) else { return nil }
        let filter = CIFilter.qrCodeGenerator()
        filter.message = data
        filter.correctionLevel = "L"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 6, y: 6))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: rep.size)
        img.addRepresentation(rep)
        return img
    }
}

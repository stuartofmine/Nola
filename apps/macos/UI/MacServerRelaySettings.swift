// SPDX-License-Identifier: AGPL-3.0-only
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
    let bound: Bool?
    let worker_node_id: String?
    var id: String { device_id }
}

private nonisolated struct MacRelayStatusPayload: Decodable, Equatable, Sendable {
    let enabled: Bool
    let room_id: String
    let relays: [String]?
    let app_url: String?
    let relay_health: [MacRelayNodeHealth]
    let paired_devices: [MacRelayPairedDevice]
}

private nonisolated struct MacRelayPairPayload: Decodable, Equatable, Sendable {
    let device_id: String
    let role: String
    let pairing_url: String
    let worker_node_id: String?
    let worker_os: String?
    let worker_posix_command: String?
    let worker_powershell_command: String?
}

/// Concise launcher placed inside Settings -> Nola Server so the full multi-step
/// relay & mobile pairing experience opens in a conversation-sized browser tab.
struct MacServerRelaySettingsLauncherCard: View {
    let onOpenRelayTab: () -> Void
    @Environment(\.locale) private var locale

    private var relayLabel: AppleRelayText { AppleRelayText(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Label(relayLabel("connections.nav.sharing"), systemImage: "iphone")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(.primary)
            Text(relayLabel("connections.share.mobile.before"))
                .font(.system(size: 14))
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
            Button {
                onOpenRelayTab()
            } label: {
                Label(relayLabel("connections.share.mobile.step2Title"), systemImage: "arrow.up.right.square")
            }
            .buttonStyle(.nolaProminent)
            .accessibilityIdentifier("mac.server.relay.openTab")
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// Full conversation-sized peer tab page for Distributed Zero-Config Relay (RFC-002),
/// matching the main conversation page's typography scale (15.5pt prose / 15pt controls / 14pt monospace).
struct MacServerRelayWorkspacePage: View {
    var managedServer: MacManagedNolaServer
    var embeddedInScrollPage: Bool = false
    var onOpenWorkerPairingTab: (() -> Void)? = nil
    @Environment(\.locale) private var locale
    @State private var advancedExpanded = false
    @State private var status: MacRelayStatusPayload?
    @State private var latestMobilePair: MacRelayPairPayload?
    @State private var latestWorkerPair: MacRelayPairPayload?
    @State private var workerOS = "auto"
    @State private var workerCap = "default"
    @State private var customRelaysText = ""
    @State private var customAppURL = ""
    @State private var loading = false
    @State private var busy = false
    @State private var copiedKey: String?
    @State private var failedKey: String?

    init(
        managedServer: MacManagedNolaServer? = nil,
        embeddedInScrollPage: Bool = false,
        onOpenWorkerPairingTab: (() -> Void)? = nil
    ) {
        self.managedServer = managedServer ?? .shared
        self.embeddedInScrollPage = embeddedInScrollPage
        self.onOpenWorkerPairingTab = onOpenWorkerPairingTab
    }

    private var relayLabel: AppleRelayText { AppleRelayText(locale) }
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }

    // Unified main-conversation typography scale.
    private let titleFont: Font = .system(size: 20, weight: .semibold)
    private let cardTitleFont: Font = .system(size: 16.5, weight: .semibold)
    private let bodyFont: Font = .system(size: 15.5)
    private let labelFont: Font = .system(size: 15, weight: .semibold)
    private let controlFont: Font = .system(size: 15)
    private let codeFont: Font = .system(size: 14, design: .monospaced)
    private let metaFont: Font = .system(size: 13.5)

    var body: some View {
        Group {
            if embeddedInScrollPage {
                VStack(alignment: .leading, spacing: 20) {
                    if case .ready(let info) = managedServer.state {
                        readyContent(info: info, useTwoColumns: true)
                    } else {
                        serverStoppedCard
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            } else {
                GeometryReader { proxy in
                    let useTwoColumns = proxy.size.width >= 780
                    ScrollView {
                        VStack(alignment: .leading, spacing: 22) {
                            pageHeader

                            if case .ready(let info) = managedServer.state {
                                readyContent(info: info, useTwoColumns: useTwoColumns)
                            } else {
                                serverStoppedCard
                            }
                        }
                        .frame(maxWidth: 1040, alignment: .leading)
                        .padding(.horizontal, 28)
                        .padding(.vertical, 24)
                        .frame(maxWidth: .infinity, alignment: .center)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(MacDesignColor.canvas)
            }
        }
        .task(id: serverReadyKey) {
            if case .ready(let info) = managedServer.state {
                await load(info: info)
            } else {
                status = nil
                latestMobilePair = nil
                latestWorkerPair = nil
            }
        }
        .onCoreChange([.devices]) { followDevices() }
    }

    private var serverReadyKey: String {
        if case .ready(let info) = managedServer.state { return info.hostID }
        return "stopped"
    }

    private var pageHeader: some View {
        HStack(alignment: .center, spacing: 14) {
            Image(systemName: "network.badge.shield.half.filled")
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(.tint)
                .frame(width: 40, height: 40)
                .background(.tint.opacity(0.11), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(relayLabel("title"))
                    .font(titleFont)
                    .foregroundStyle(.primary)
                    .accessibilityAddTraits(.isHeader)
                Text(relayLabel("subtitle"))
                    .font(bodyFont)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 12)
            if let onOpenWorkerPairingTab {
                Button { onOpenWorkerPairingTab() } label: {
                    Label(workerLabel("deviceSetup"), systemImage: "point.3.connected.trianglepath.dotted")
                        .font(.system(size: 14, weight: .medium))
                }
                .controlSize(.large)
            }
            if case .ready(let info) = managedServer.state {
                Button { Task { await load(info: info) } } label: {
                    Label(workerLabel("refresh"), systemImage: "arrow.clockwise")
                        .font(.system(size: 14, weight: .medium))
                }
                .controlSize(.large)
                .disabled(loading || busy)
            }
        }
    }

    private var serverStoppedCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(workerLabel("serverStoppedTitle"), systemImage: "server.rack")
                .font(cardTitleFont)
                .foregroundStyle(.primary)
            Text(workerLabel("serverStoppedBody"))
                .font(bodyFont)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Button {
                UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey)
                Task { await managedServer.start() }
            } label: {
                Label(workerLabel("startLocalServer"), systemImage: "play.fill")
                    .font(.system(size: 15, weight: .semibold))
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.large)
            .accessibilityIdentifier("mac.server.relay.startServer")
        }
        .padding(24)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    @ViewBuilder
    private func readyContent(info: MacManagedNolaServerInfo, useTwoColumns: Bool) -> some View {
        if let failedKey {
            Label(relayLabel(failedKey), systemImage: "exclamationmark.triangle.fill")
                .font(bodyFont)
                .foregroundStyle(MacDesignColor.danger)
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(MacDesignColor.danger.opacity(0.09), in: RoundedRectangle(cornerRadius: 12))
        }

        if let status {
            statusCard(info: info, status: status)

            if useTwoColumns {
                HStack(alignment: .top, spacing: 20) {
                    mobilePairingCard(info: info)
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                    workerPairingCard(info: info)
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                }
            } else {
                VStack(alignment: .leading, spacing: 20) {
                    mobilePairingCard(info: info)
                    workerPairingCard(info: info)
                }
            }

            pairedDevicesCard(info: info, devices: status.paired_devices)
            advancedServersCard(info: info)
        } else if loading {
            ProgressView()
                .controlSize(.regular)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 48)
        }
    }

    private func statusCard(info: MacManagedNolaServerInfo, status: MacRelayStatusPayload) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Toggle(relayLabel("enable"), isOn: Binding(
                    get: { status.enabled },
                    set: { next in Task { await setEnabled(info: info, next) } }
                ))
                .font(labelFont)
                .toggleStyle(.macSwitch)
                .disabled(busy)
                Spacer()
                Button(role: .destructive) { Task { await rotateRoom(info: info) } } label: {
                    Label(relayLabel("rotateRoom"), systemImage: "arrow.triangle.2.circlepath")
                        .font(.system(size: 14, weight: .medium))
                }
                .controlSize(.large)
                .disabled(busy)
            }

            Divider()

            HStack(alignment: .center, spacing: 12) {
                Text(relayLabel("roomId"))
                    .font(labelFont)
                    .foregroundStyle(.primary)
                Text(verbatim: status.room_id)
                    .font(codeFont)
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 8)
                Button(copiedKey == "room" ? relayLabel("copied") : relayLabel("copyLink")) {
                    copyToPasteboard(status.room_id, tag: "room")
                }
                .buttonStyle(MacActionButtonStyle())
            }

            if !status.relay_health.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(relayLabel("nodes"))
                        .font(labelFont)
                        .foregroundStyle(.primary)
                    HStack(spacing: 10) {
                        ForEach(status.relay_health) { node in
                            let stateText = node.connected ? relayLabel("connected") : relayLabel("offline")
                            HStack(spacing: 6) {
                                Circle()
                                    .fill(node.connected ? MacDesignColor.success : Color.secondary)
                                    .frame(width: 8, height: 8)
                                Text("\(node.id.uppercased()) · \(stateText)")
                                    .font(metaFont.weight(.medium))
                                    .foregroundStyle(node.connected ? .primary : .secondary)
                            }
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .background(Color.primary.opacity(0.05), in: Capsule())
                        }
                    }
                }
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func mobilePairingCard(info: MacManagedNolaServerInfo) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(relayLabel("mobileCardTitle"), systemImage: "qrcode")
                .font(cardTitleFont)
                .foregroundStyle(.primary)
            Text(relayLabel("mobileCardBody"))
                .font(bodyFont)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            Button { Task { await mintPairing(info: info, role: "mobile") } } label: {
                Label(relayLabel("pairMobile"), systemImage: "qrcode.viewfinder")
                    .font(.system(size: 15, weight: .semibold))
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.large)
            .disabled(busy)
            .accessibilityIdentifier("mac.server.relay.pairMobile")

            if let pair = latestMobilePair {
                VStack(alignment: .leading, spacing: 12) {
                    if let qrImage = renderQRImage(pair.pairing_url) {
                        Image(nsImage: qrImage)
                            .interpolation(.none)
                            .resizable()
                            .frame(width: 184, height: 184)
                            .padding(10)
                            .background(Color.white, in: RoundedRectangle(cornerRadius: 12))
                    }
                    Text(verbatim: pair.pairing_url)
                        .font(codeFont)
                        .foregroundStyle(.primary)
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .padding(12)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
                    Button {
                        copyToPasteboard(pair.pairing_url, tag: "link")
                    } label: {
                        Label(
                            copiedKey == "link" ? relayLabel("copied") : relayLabel("copyLink"),
                            systemImage: copiedKey == "link" ? "checkmark" : "doc.on.doc"
                        )
                        .font(.system(size: 14.5, weight: .medium))
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 12))
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func workerPairingCard(info: MacManagedNolaServerInfo) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(relayLabel("workerCardTitle"), systemImage: "desktopcomputer")
                .font(cardTitleFont)
                .foregroundStyle(.primary)
            Text(relayLabel("workerCardBody"))
                .font(bodyFont)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            HStack(spacing: 10) {
                Picker(relayLabel("workerOS"), selection: $workerOS) {
                    Text(relayLabel("osAuto")).tag("auto")
                    Text(verbatim: "Windows").tag("windows")
                    Text(verbatim: "macOS").tag("macos")
                    Text(verbatim: "Linux").tag("linux")
                }
                .pickerStyle(.menu)
                .controlSize(.large)
                .disabled(busy)

                Picker(relayLabel("workerCap"), selection: $workerCap) {
                    Text(verbatim: "default").tag("default")
                    Text(verbatim: "gui").tag("gui")
                    Text(verbatim: "headless").tag("headless")
                }
                .pickerStyle(.menu)
                .controlSize(.large)
                .disabled(busy)
            }

            Button { Task { await mintPairing(info: info, role: "worker") } } label: {
                Label(relayLabel("pairWorker"), systemImage: "terminal")
                    .font(.system(size: 15, weight: .semibold))
            }
            .buttonStyle(.nolaProminent)
            .controlSize(.large)
            .disabled(busy)
            .accessibilityIdentifier("mac.server.relay.pairWorker")

            if let pair = latestWorkerPair {
                VStack(alignment: .leading, spacing: 12) {
                    Text("\(pair.worker_node_id ?? pair.device_id) · \(pair.worker_os ?? workerOS)")
                        .font(labelFont)
                    if let posix = pair.worker_posix_command, !posix.isEmpty {
                        commandBlock(title: "macOS / Linux", command: posix, tag: "posix")
                    }
                    if let ps = pair.worker_powershell_command, !ps.isEmpty {
                        commandBlock(title: "Windows (PowerShell)", command: ps, tag: "ps")
                    }
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 12))
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func commandBlock(title: String, command: String, tag: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(verbatim: title).font(labelFont).foregroundStyle(.primary)
                Spacer()
                Button {
                    copyToPasteboard(command, tag: tag)
                } label: {
                    Label(
                        copiedKey == tag ? relayLabel("copied") : relayLabel("copyCmd"),
                        systemImage: copiedKey == tag ? "checkmark" : "doc.on.doc"
                    )
                    .font(.system(size: 14, weight: .medium))
                }
                .buttonStyle(MacActionButtonStyle())
            }
            Text(verbatim: command)
                .font(codeFont)
                .foregroundStyle(.primary)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
        }
    }

    private func pairedDevicesCard(info: MacManagedNolaServerInfo, devices: [MacRelayPairedDevice]) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(relayLabel("devices"))
                .font(cardTitleFont)
                .foregroundStyle(.primary)
            if devices.isEmpty {
                Text(relayLabel("noDevices"))
                    .font(bodyFont)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(devices) { dev in
                    HStack(spacing: 10) {
                        Image(systemName: dev.role == "worker" ? "desktopcomputer" : "iphone")
                            .font(.system(size: 16))
                            .foregroundStyle(.secondary)
                        Text(dev.worker_node_id ?? dev.label)
                            .font(controlFont.weight(.medium))
                        Text(dev.role)
                            .font(metaFont)
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 8)
                            .padding(.vertical, 2)
                            .background(Color.primary.opacity(0.06), in: Capsule())
                        Spacer()
                        Button(relayLabel("revoke"), role: .destructive) {
                            Task { await revoke(info: info, deviceId: dev.device_id) }
                        }
                        .font(.system(size: 14, weight: .medium))
                        .disabled(busy)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 10)
                    .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: 10))
                }
            }
        }
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func advancedServersCard(info: MacManagedNolaServerInfo) -> some View {
        DisclosureGroup(isExpanded: $advancedExpanded) {
            VStack(alignment: .leading, spacing: 12) {
                Text(relayLabel("customRelaysHint"))
                    .font(bodyFont)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                TextField(relayLabel("customRelayAddresses"), text: $customRelaysText, prompt: Text(verbatim: "wss://r1.example.com/ws, wss://r2.example.com/ws"))
                    .textFieldStyle(.roundedBorder)
                    .font(codeFont)
                    .disabled(busy)
                TextField(relayLabel("webAppURL"), text: $customAppURL, prompt: Text(verbatim: "https://app.nola.top"))
                    .textFieldStyle(.roundedBorder)
                    .font(codeFont)
                    .disabled(busy)
                HStack(spacing: 10) {
                    Button(relayLabel("saveServers")) { Task { await saveCustomRelays(info: info) } }
                        .buttonStyle(.nolaProminent)
                        .controlSize(.large)
                        .disabled(busy)
                    Button(relayLabel("resetServers")) { Task { await resetRelays(info: info) } }
                        .buttonStyle(MacActionButtonStyle())
                        .controlSize(.large)
                        .disabled(busy)
                }
            }
            .padding(.top, 12)
        } label: {
            Text(relayLabel("advancedServers"))
                .font(cardTitleFont)
                .foregroundStyle(.primary)
        }
        .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac.server.relay.advanced"))
        .padding(20)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }

    private func endpoint(_ info: MacManagedNolaServerInfo) -> AppleRemoteHostEndpoint {
        let baseURL = info.origin.port.flatMap { URL(string: "http://127.0.0.1:\($0)") } ?? info.origin
        return AppleRemoteHostEndpoint(baseURL: baseURL, token: info.accessToken, clientName: "NolaMac", useMobilePrefix: false)
    }

    private func load(info: MacManagedNolaServerInfo) async {
        loading = true
        failedKey = nil
        defer { loading = false }
        do {
            let ep = endpoint(info)
            let loaded = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/status"), timeout: 10
            )
            status = loaded
            if customRelaysText.isEmpty, let relays = loaded.relays {
                customRelaysText = relays.joined(separator: ", ")
            }
            if customAppURL.isEmpty, let appURL = loaded.app_url {
                customAppURL = appURL
            }
        } catch {
            failedKey = "loadFailed"
        }
    }

    /// A phone finished pairing or another client changed the relay. Text being
    /// typed stays, and an action in progress already returns the new status.
    private func followDevices() {
        guard !busy, !loading, case .ready(let info) = managedServer.state else { return }
        Task {
            let ep = endpoint(info)
            guard let latest = try? await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/status"), timeout: 10
            ), !busy, !loading, case .ready(let current) = managedServer.state, current.hostID == info.hostID else { return }
            status = latest
        }
    }

    private func setEnabled(info: MacManagedNolaServerInfo, _ enabled: Bool) async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint(info)
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/config"),
                method: "POST", timeout: 15, jsonBody: ["enabled": enabled], encryptBody: true
            )
        } catch { failedKey = "actionFailed" }
    }

    private func saveCustomRelays(info: MacManagedNolaServerInfo) async {
        busy = true; failedKey = nil; defer { busy = false }
        let relays = customRelaysText
            .split(whereSeparator: { $0 == "," || $0.isNewline })
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        var body: [String: Any] = [:]
        if !relays.isEmpty { body["relays"] = relays }
        let app = customAppURL.trimmingCharacters(in: .whitespacesAndNewlines)
        if !app.isEmpty { body["app_url"] = app }
        guard !body.isEmpty else { return }
        do {
            let ep = endpoint(info)
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/config"),
                method: "POST", timeout: 15, jsonBody: body, encryptBody: true
            )
            if let next = status?.relays { customRelaysText = next.joined(separator: ", ") }
            if let nextApp = status?.app_url { customAppURL = nextApp }
        } catch { failedKey = "actionFailed" }
    }

    private func resetRelays(info: MacManagedNolaServerInfo) async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint(info)
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/config"),
                method: "POST", timeout: 15, jsonBody: ["reset_relays": true], encryptBody: true
            )
            if let next = status?.relays { customRelaysText = next.joined(separator: ", ") }
            if let nextApp = status?.app_url { customAppURL = nextApp }
        } catch { failedKey = "actionFailed" }
    }

    private func mintPairing(info: MacManagedNolaServerInfo, role: String) async {
        busy = true; failedKey = nil; copiedKey = nil; defer { busy = false }
        var payload: [String: Any] = ["role": role, "auto_enable": true]
        if role == "worker" {
            payload["os"] = workerOS
            payload["allowed_caps"] = [workerCap]
        }
        do {
            let ep = endpoint(info)
            let created = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayPairPayload.self, endpoint: ep, url: ep.url(path: "relay/pairings"),
                method: "POST", timeout: 15, jsonBody: payload, encryptBody: true
            )
            if role == "worker" {
                latestWorkerPair = created
            } else {
                latestMobilePair = created
            }
            await load(info: info)
        } catch { failedKey = "actionFailed" }
    }

    private func copyToPasteboard(_ value: String, tag: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(value, forType: .string)
        copiedKey = tag
        Task {
            try? await Task.sleep(for: .seconds(2))
            if copiedKey == tag { copiedKey = nil }
        }
    }

    private func revoke(info: MacManagedNolaServerInfo, deviceId: String) async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint(info)
            _ = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/pairings/\(deviceId)/revoke"),
                method: "POST", timeout: 15, jsonBody: [:], encryptBody: true
            )
            if latestMobilePair?.device_id == deviceId { latestMobilePair = nil }
            if latestWorkerPair?.device_id == deviceId { latestWorkerPair = nil }
            await load(info: info)
        } catch { failedKey = "actionFailed" }
    }

    private func rotateRoom(info: MacManagedNolaServerInfo) async {
        busy = true; failedKey = nil; defer { busy = false }
        do {
            let ep = endpoint(info)
            status = try await AppleRemoteHostHTTP.sendDecodable(
                MacRelayStatusPayload.self, endpoint: ep, url: ep.url(path: "relay/rotate"),
                method: "POST", timeout: 15, jsonBody: [:], encryptBody: true
            )
            latestMobilePair = nil
            latestWorkerPair = nil
            await load(info: info)
        } catch { failedKey = "actionFailed" }
    }

    private func renderQRImage(_ text: String) -> NSImage? {
        guard let data = text.data(using: .utf8) else { return nil }
        let filter = CIFilter.qrCodeGenerator()
        filter.message = data
        filter.correctionLevel = "L"
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 7, y: 7))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: rep.size)
        img.addRepresentation(rep)
        return img
    }
}

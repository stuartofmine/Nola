// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Native iOS Liquid Glass host-invocation & cross-OS worker node status pill + bottom sheet.

import SwiftUI

struct IOSVerifyHostEndpoint: Equatable, Sendable {
    let baseURL: URL
    let token: String
    let pinnedSHA256: String?
}

nonisolated struct IOSVerifyActiveJob: Decodable, Identifiable, Sendable {
    let job_id: String
    let run_id: String
    let subtask_id: String
    let command: String?
    let slot_id: Int?
    var id: String { job_id }
}

nonisolated struct IOSVerifyNodeItem: Decodable, Identifiable, Sendable {
    let node_id: String
    let os: String
    let capabilities: [String]
    let max_slots: Int
    let busy_slots: Int
    let online: Bool
    let invoked: Bool?
    let active_job_count: Int?
    let active_jobs: [IOSVerifyActiveJob]?
    var id: String { node_id }
    var isInvoked: Bool { invoked ?? ((active_job_count ?? 0) > 0 || (online && busy_slots > 0)) }
}

nonisolated struct IOSVerifyHostInfo: Decodable, Sendable {
    let os: String
    let invoked: Bool
    let active_runs: Int
    let active_jobs: Int
    let online_nodes: Int
    let busy_nodes: Int
    let total_nodes: Int
}

nonisolated struct IOSVerifyNodesPayload: Decodable, Sendable {
    let ok: Bool
    let host: IOSVerifyHostInfo?
    let nodes: [IOSVerifyNodeItem]?
}

nonisolated struct IOSVerifyRunSummary: Decodable, Identifiable, Sendable {
    struct Run: Decodable, Sendable {
        let run_id: String
        let epoch: Int
        let snapshot_oid: String
        let phase: String
    }
    struct Approval: Decodable, Sendable {
        let action: String
        let verified_ref: String?
    }
    let run: Run
    let approvals: [Approval]?
    var id: String { run.run_id }
}

nonisolated struct IOSVerifyRunsPayload: Decodable, Sendable {
    let ok: Bool
    let runs: [IOSVerifyRunSummary]?
}

private enum IOSVerifyHostAPI {
    static func fetchNodes(_ endpoint: IOSVerifyHostEndpoint) async throws -> IOSVerifyNodesPayload {
        let url = WebAgentProvider.mobileURL(baseURL: endpoint.baseURL, path: "/api/verify/nodes")
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: url, method: "GET", token: endpoint.token, clientName: "nola-ios",
            timeout: 12, clearAuthorizationHeader: true
        )
        let session = WebAgentProvider.makeURLSession(pinnedCertificateSHA256: endpoint.pinnedSHA256)
        let (data, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw URLError(.badServerResponse)
        }
        return try JSONDecoder().decode(IOSVerifyNodesPayload.self, from: data)
    }

    static func fetchRuns(_ endpoint: IOSVerifyHostEndpoint) async throws -> [IOSVerifyRunSummary] {
        let url = WebAgentProvider.mobileURL(baseURL: endpoint.baseURL, path: "/api/verify/runs")
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: url, method: "GET", token: endpoint.token, clientName: "nola-ios",
            timeout: 12, clearAuthorizationHeader: true
        )
        let session = WebAgentProvider.makeURLSession(pinnedCertificateSHA256: endpoint.pinnedSHA256)
        let (data, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw URLError(.badServerResponse)
        }
        return try JSONDecoder().decode(IOSVerifyRunsPayload.self, from: data).runs ?? []
    }

    static func approve(
        _ endpoint: IOSVerifyHostEndpoint,
        runID: String,
        epoch: Int,
        oid: String,
        action: String,
        feedback: String = ""
    ) async throws {
        let encodedRunID = runID.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? runID
        let url = WebAgentProvider.mobileURL(baseURL: endpoint.baseURL, path: "/api/verify/runs/\(encodedRunID)/approve")
        let body: [String: Any] = [
            "epoch": epoch,
            "oid": oid,
            "action": action,
            "feedback": feedback,
            "actor": "ios-client",
        ]
        let req = try AppleRemoteHostHTTP.makeRequest(
            url: url, method: "POST", token: endpoint.token, clientName: "nola-ios",
            timeout: 15, jsonBody: body, encryptBody: true, clearAuthorizationHeader: true
        )
        let session = WebAgentProvider.makeURLSession(pinnedCertificateSHA256: endpoint.pinnedSHA256)
        let (_, resp) = try await session.data(for: req)
        if let http = resp as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
            throw URLError(.badServerResponse)
        }
    }
}

private func iosVerifyOSIcon(_ os: String) -> String {
    switch os.lowercased() {
    case "windows": return "square.grid.2x2.fill"
    case "linux": return "terminal.fill"
    default: return "laptopcomputer"
    }
}

private func iosVerifyOSAccent(_ os: String, dark: Bool) -> Color {
    switch os.lowercased() {
    case "windows": return dark ? Color(red: 56/255, green: 189/255, blue: 248/255) : Color(red: 2/255, green: 132/255, blue: 199/255)
    case "linux": return dark ? Color(red: 52/255, green: 211/255, blue: 153/255) : Color(red: 5/255, green: 150/255, blue: 105/255)
    default: return dark ? Color(red: 165/255, green: 180/255, blue: 252/255) : Color(red: 79/255, green: 70/255, blue: 229/255)
    }
}

struct IOSVerifyNodesStatusIndicator: View {
    let endpoint: IOSVerifyHostEndpoint
    @Environment(\.colorScheme) private var colorScheme
    @State private var hostInfo: IOSVerifyHostInfo?
    @State private var nodes: [IOSVerifyNodeItem] = []
    @State private var runs: [IOSVerifyRunSummary] = []
    @State private var showingSheet = false
    @State private var actionBusy = false
    @State private var errorText: String?

    private var isDark: Bool { colorScheme == .dark }
    private var hostInvoked: Bool { hostInfo?.invoked ?? false }

    var body: some View {
        Button {
            showingSheet = true
            Task { await reloadAll() }
        } label: {
            HStack(spacing: 6) {
                ZStack(alignment: .topTrailing) {
                    Image(systemName: iosVerifyOSIcon(hostInfo?.os ?? "macos"))
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(hostInvoked ? Color.orange : iosVerifyOSAccent(hostInfo?.os ?? "macos", dark: isDark))
                    if hostInvoked {
                        Image(systemName: "bolt.fill")
                            .font(.system(size: 8, weight: .bold))
                            .foregroundStyle(Color.orange)
                            .offset(x: 4, y: -3)
                    } else {
                        Circle()
                            .fill(Color.green)
                            .frame(width: 6, height: 6)
                            .offset(x: 3, y: 8)
                    }
                }
                .frame(width: 18, height: 18)

                if !nodes.isEmpty {
                    Rectangle()
                        .fill(isDark ? Color.white.opacity(0.16) : Color.black.opacity(0.12))
                        .frame(width: 1, height: 12)

                    HStack(spacing: 5) {
                        ForEach(nodes.prefix(3)) { node in
                            ZStack(alignment: .bottomTrailing) {
                                Image(systemName: iosVerifyOSIcon(node.os))
                                    .font(.system(size: 12, weight: .semibold))
                                    .foregroundStyle(node.online ? iosVerifyOSAccent(node.os, dark: isDark) : Color.secondary.opacity(0.45))
                                Circle()
                                    .fill(node.isInvoked ? Color.orange : (node.online ? Color.green : Color.secondary.opacity(0.45)))
                                    .frame(width: 5.5, height: 5.5)
                                    .offset(x: 2, y: 2)
                            }
                            .frame(width: 16, height: 16)
                        }
                    }
                }
            }
            .padding(.horizontal, 10)
            .frame(height: 34)
            .glassSurface(in: Capsule(style: .continuous))
            .overlay(
                Capsule(style: .continuous)
                    .strokeBorder(
                        hostInvoked
                            ? Color.orange.opacity(isDark ? 0.55 : 0.45)
                            : (isDark ? Color(red: 148/255, green: 179/255, blue: 255/255).opacity(0.24) : Color.black.opacity(0.08)),
                        lineWidth: 1
                    )
            )
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("chat.verify.nodes.indicator")
        .task(id: endpoint) {
            await reloadNodes()
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(5))
                guard !Task.isCancelled else { break }
                await reloadNodes()
            }
        }
        .sheet(isPresented: $showingSheet) {
            sheetContent
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
                .presentationBackground(.ultraThinMaterial)
        }
    }

    private var sheetContent: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    if let errorText {
                        Text(errorText)
                            .font(.footnote)
                            .foregroundStyle(.red)
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color.red.opacity(0.12), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }

                    // Current Host Card
                    hostCard

                    // Other Nodes
                    Text(String(localized: "Online Workers") + " (\(hostInfo?.online_nodes ?? 0)/\(hostInfo?.total_nodes ?? nodes.count))")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                        .padding(.top, 2)

                    if nodes.isEmpty {
                        Text(String(localized: "No worker nodes connected yet."))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .padding(14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(cardFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                    } else {
                        ForEach(nodes) { node in
                            nodeRow(node)
                        }
                    }

                    // Active Verification Runs
                    if !runs.isEmpty {
                        Text(String(localized: "Verification Runs"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.top, 4)

                        ForEach(runs.prefix(5)) { entry in
                            runCard(entry)
                        }
                    }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
            }
            .navigationTitle(String(localized: "Host & Nodes"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) {
                    Button {
                        Task { await reloadAll() }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                            .foregroundStyle(isDark ? Color(red: 147/255, green: 197/255, blue: 253/255) : Color.accentColor)
                    }
                }
            }
        }
    }

    private var cardFill: Color {
        isDark
            ? Color(red: 24/255, green: 34/255, blue: 56/255).opacity(0.62)
            : Color.white.opacity(0.68)
    }

    private var cardRim: Color {
        isDark
            ? Color(red: 148/255, green: 179/255, blue: 255/255).opacity(0.22)
            : Color.black.opacity(0.08)
    }

    private var hostCard: some View {
        HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill((hostInvoked ? Color.orange : iosVerifyOSAccent(hostInfo?.os ?? "macos", dark: isDark)).opacity(0.16))
                    .frame(width: 36, height: 36)
                Image(systemName: iosVerifyOSIcon(hostInfo?.os ?? "macos"))
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(hostInvoked ? Color.orange : iosVerifyOSAccent(hostInfo?.os ?? "macos", dark: isDark))
            }
            VStack(alignment: .leading, spacing: 2) {
                Text("\(String(localized: "Host")) (\((hostInfo?.os ?? "macos").uppercased()))")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(isDark ? Color.white : Color.primary)
                Text(hostInvoked ? "Active runs: \(max(hostInfo?.active_runs ?? 1, 1))" : "Idle")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer()
            HStack(spacing: 5) {
                Image(systemName: hostInvoked ? "bolt.fill" : "circle.fill")
                    .font(.system(size: hostInvoked ? 10 : 7))
                Text(hostInvoked ? "Invoked" : "Idle")
                    .font(.caption.weight(.semibold))
            }
            .foregroundStyle(hostInvoked ? Color.orange : Color.green)
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background((hostInvoked ? Color.orange : Color.green).opacity(0.16), in: Capsule())
        }
        .padding(12)
        .background(
            hostInvoked ? Color.orange.opacity(isDark ? 0.14 : 0.10) : cardFill,
            in: RoundedRectangle(cornerRadius: 16, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 16, style: .continuous)
                .strokeBorder(hostInvoked ? Color.orange.opacity(0.45) : cardRim, lineWidth: 1)
        )
    }

    private func nodeRow(_ node: IOSVerifyNodeItem) -> some View {
        let accent = node.isInvoked ? Color.orange : iosVerifyOSAccent(node.os, dark: isDark)
        return HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(accent.opacity(0.16))
                    .frame(width: 36, height: 36)
                Image(systemName: iosVerifyOSIcon(node.os))
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(node.online ? accent : .secondary)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(node.node_id)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(isDark ? Color.white : Color.primary)
                Text("\(node.os.capitalized) · \(node.capabilities.joined(separator: ", ")) · \(node.busy_slots)/\(node.max_slots)")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                if let cmd = node.active_jobs?.first?.command, !cmd.isEmpty {
                    Text(cmd)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(isDark ? Color(red: 199/255, green: 210/255, blue: 254/255) : Color.secondary)
                        .lineLimit(1)
                }
            }
            Spacer()
            Text(node.isInvoked ? "Invoked" : (node.online ? "Online" : "Offline"))
                .font(.caption.weight(.semibold))
                .foregroundStyle(node.isInvoked ? Color.orange : (node.online ? Color.green : Color.secondary))
                .padding(.horizontal, 9)
                .padding(.vertical, 4)
                .background((node.isInvoked ? Color.orange : (node.online ? Color.green : Color.secondary)).opacity(0.15), in: Capsule())
        }
        .padding(12)
        .background(node.isInvoked ? Color.orange.opacity(isDark ? 0.12 : 0.08) : cardFill, in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(node.isInvoked ? Color.orange.opacity(0.4) : cardRim, lineWidth: 1))
        .opacity(node.online ? 1 : 0.6)
    }

    private func runCard(_ entry: IOSVerifyRunSummary) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(String(entry.run.run_id.prefix(12)))
                    .font(.system(size: 12, weight: .semibold, design: .monospaced))
                    .foregroundStyle(isDark ? Color.white : Color.primary)
                Text("Epoch \(entry.run.epoch)")
                    .font(.caption2.weight(.semibold))
                    .padding(.horizontal, 7).padding(.vertical, 3)
                    .background(Color.indigo.opacity(0.18), in: Capsule())
                    .foregroundStyle(isDark ? Color(red: 199/255, green: 210/255, blue: 254/255) : Color.indigo)
                Spacer()
                Text(entry.run.phase)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(entry.run.phase == "APPROVED" ? Color.green : (entry.run.phase == "AWAITING_APPROVAL" ? Color.orange : Color.blue))
            }
            if let verifiedRef = entry.approvals?.first(where: { $0.action == "APPROVE" && $0.verified_ref != nil })?.verified_ref {
                Text("✓ \(verifiedRef)")
                    .font(.system(size: 11.5, design: .monospaced))
                    .foregroundStyle(Color.green)
            } else if entry.run.phase == "AWAITING_APPROVAL" {
                HStack(spacing: 10) {
                    Button {
                        Task { await decide(entry, action: "REQUEST_CHANGES") }
                    } label: {
                        Text("Request Changes")
                            .font(.subheadline.weight(.medium))
                            .frame(maxWidth: .infinity)
                            .frame(height: 40)
                    }
                    .buttonStyle(.bordered)
                    .disabled(actionBusy)

                    Button {
                        Task { await decide(entry, action: "APPROVE") }
                    } label: {
                        Text("Approve")
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity)
                            .frame(height: 40)
                    }
                    .buttonStyle(.borderedProminent)
                    .tint(.green)
                    .disabled(actionBusy)
                }
            }
        }
        .padding(12)
        .background(cardFill, in: RoundedRectangle(cornerRadius: 15, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(cardRim, lineWidth: 1))
    }

    private func reloadNodes() async {
        if let payload = try? await IOSVerifyHostAPI.fetchNodes(endpoint) {
            hostInfo = payload.host
            nodes = payload.nodes ?? []
        }
    }

    private func reloadAll() async {
        await reloadNodes()
        if let fetchedRuns = try? await IOSVerifyHostAPI.fetchRuns(endpoint) {
            runs = fetchedRuns
        }
    }

    private func decide(_ entry: IOSVerifyRunSummary, action: String) async {
        actionBusy = true
        errorText = nil
        defer { actionBusy = false }
        do {
            try await IOSVerifyHostAPI.approve(
                endpoint,
                runID: entry.run.run_id,
                epoch: entry.run.epoch,
                oid: entry.run.snapshot_oid,
                action: action
            )
            await reloadAll()
        } catch {
            errorText = error.localizedDescription
        }
    }
}

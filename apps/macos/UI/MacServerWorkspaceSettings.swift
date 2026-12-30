// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

struct MacServerWorkspaceSettings: View {
    let info: MacManagedNolaServerInfo
    var embedded: Bool = false
    @State private var expanded = false
    @State private var settings: MacHostWorkspaceSettings?
    @State private var loading = false
    @State private var saving = false
    @State private var issue: String?
    @State private var saved = false
    @State private var generation = 0
    @Environment(\.locale) private var locale

    var body: some View {
        if embedded {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 8) {
                    Image(systemName: "folder.badge.gearshape")
                        .font(.system(size: 15, weight: .semibold))
                        .foregroundStyle(MacDesignColor.brand)
                    Text(String(localized: "Host Workspace Settings"))
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(.primary)
                    if loading || saving { ProgressView().controlSize(.small) }
                    Spacer()
                }
                contentBody
            }
            .task(id: info.hostID) {
                if !saving { await load() }
            }
        } else {
            DisclosureGroup(isExpanded: $expanded) {
                contentBody.padding(.vertical, 4)
            } label: {
                Label(String(localized: "Host Workspace Settings"), systemImage: "folder.badge.gearshape")
                    .font(.callout.weight(.semibold))
                if loading || saving { ProgressView().controlSize(.small) }
            }
            .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac.server.workspace"))
            .task(id: expanded) {
                if expanded && !saving { await load() }
            }
        }
    }

    @ViewBuilder
    private var contentBody: some View {
        let feedbackFont: Font = embedded ? .system(size: 14) : .caption
        let buttonSize: ControlSize = embedded ? .regular : .small
        VStack(alignment: .leading, spacing: embedded ? 14 : 12) {
            if let issue {
                HStack {
                    Text(issue).font(feedbackFont).foregroundStyle(MacDesignColor.danger).fixedSize(horizontal: false, vertical: true)
                        .accessibilityIdentifier("mac.server.workspaceError")
                    Spacer()
                    Button(AppleWorkerText(locale)("refresh")) { Task { await load() } }
                        .buttonStyle(MacActionButtonStyle()).controlSize(buttonSize).disabled(loading || saving)
                }
            }
            if saved {
                Label(String(localized: "Host workspace settings saved."), systemImage: "checkmark.circle.fill")
                    .font(feedbackFont).foregroundStyle(MacDesignColor.success)
            }
            if let settings {
                directories(settings).disabled(loading || saving || issue != nil)
            }
        }
    }

    @ViewBuilder
    private func directories(_ settings: MacHostWorkspaceSettings) -> some View {
        let labelFont: Font = embedded ? .system(size: 15, weight: .semibold) : .caption.weight(.medium)
        let labelColor: Color = embedded ? Color.primary : Color.secondary
        let pathFont: Font = embedded ? .system(size: 14, design: .monospaced) : .caption.monospaced()
        let emptyFont: Font = embedded ? .system(size: 14.5) : .caption
        let emptyColor: Color = embedded ? Color.primary.opacity(0.78) : Color.secondary
        let buttonSize: ControlSize = embedded ? .regular : .small
        let boxRadius: CGFloat = embedded ? 10 : 6

        VStack(alignment: .leading, spacing: embedded ? 8 : 6) {
            Text(String(localized: "Default Workspace Directory")).font(labelFont).foregroundStyle(labelColor)
            HStack(spacing: 8) {
                Text(settings.defaultWorkspaceDir ?? String(localized: "Sandbox Default"))
                    .font(pathFont)
                    .foregroundStyle(settings.defaultWorkspaceDir == nil ? (embedded ? Color.primary.opacity(0.72) : Color.secondary) : Color.primary)
                    .lineLimit(1).truncationMode(.middle)
                    .help(settings.defaultWorkspaceDir ?? String(localized: "Sandbox Default"))
                    .frame(maxWidth: .infinity, minHeight: embedded ? 22 : nil, alignment: .leading)
                    .padding(.horizontal, embedded ? 12 : 8).padding(.vertical, embedded ? 8 : 6)
                    .background(Color.primary.opacity(embedded ? 0.045 : 0.03), in: RoundedRectangle(cornerRadius: boxRadius))
                Button(String(localized: "Choose Folder…")) {
                    if let path = pickDirectory(title: String(localized: "Choose Default Host Workspace Directory")) {
                        save(.defaultDirectory(path))
                    }
                }.buttonStyle(MacActionButtonStyle()).controlSize(buttonSize)
                if settings.defaultWorkspaceDir != nil {
                    Button(String(localized: "Use Sandbox Default")) { save(.defaultDirectory(nil)) }
                        .buttonStyle(MacActionButtonStyle()).controlSize(buttonSize)
                }
            }
        }
        VStack(alignment: .leading, spacing: embedded ? 8 : 6) {
            HStack {
                Text(String(localized: "Shared Root Directories")).font(labelFont).foregroundStyle(labelColor)
                Spacer()
                Button {
                    if let path = pickDirectory(title: String(localized: "Add Shared Root Directory")),
                       !settings.sharedRootDirs.contains(path) {
                        save(.sharedDirectories(settings.sharedRootDirs + [path], from: settings.sharedRootDirs))
                    }
                } label: { Label(String(localized: "Add Folder…"), systemImage: "plus") }
                .buttonStyle(MacActionButtonStyle()).controlSize(buttonSize)
                .accessibilityIdentifier("mac.server.addSharedRoot")
            }
            if settings.sharedRootDirs.isEmpty {
                Text(String(localized: "No shared folders configured. Remote clients can only use the default workspace."))
                    .font(emptyFont).foregroundStyle(emptyColor)
            } else {
                ForEach(settings.sharedRootDirs, id: \.self) { root in
                    HStack(spacing: 8) {
                        Image(systemName: "folder").font(embedded ? .system(size: 14) : .caption).foregroundStyle(.secondary).accessibilityHidden(true)
                        Text(root).font(pathFont).lineLimit(1).truncationMode(.middle).help(root)
                        Spacer(minLength: 4)
                        Button { save(.sharedDirectories(settings.sharedRootDirs.filter { $0 != root }, from: settings.sharedRootDirs)) } label: {
                            Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).frame(width: 24, height: 24)
                        }
                        .buttonStyle(.borderless).foregroundStyle(.secondary)
                        .accessibilityLabel(Text(String(localized: "Remove") + " " + root))
                        .help(String(localized: "Remove"))
                    }
                    .padding(.horizontal, embedded ? 12 : 8).padding(.vertical, embedded ? 6 : 4)
                    .background(Color.primary.opacity(embedded ? 0.045 : 0.03), in: RoundedRectangle(cornerRadius: boxRadius))
                }
            }
        }
    }

    private func pickDirectory(title: String) -> String? {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.title = title
        return panel.runModal() == .OK ? panel.url?.path : nil
    }

    private func load() async {
        generation += 1
        let revision = generation
        loading = true
        saved = false
        defer { if revision == generation { loading = false } }
        do {
            let snapshot = try await MacRemoteHostService.shared.localHostWorkspaceSettings(info)
            guard revision == generation, !Task.isCancelled else { return }
            settings = snapshot
            issue = nil
        } catch {
            if revision == generation && !Task.isCancelled { issue = macRemoteHostUserFacingError(error) }
        }
    }

    private func save(_ change: MacHostWorkspaceChange) {
        guard settings?.hostID == info.hostID, !loading, !saving, issue == nil else { return }
        saving = true
        saved = false
        Task {
            defer { saving = false }
            do {
                settings = try await MacRemoteHostService.shared.localHostWorkspaceSettings(info, change: change)
                saved = true
            } catch {
                issue = macRemoteHostUserFacingError(error)
            }
        }
    }
}

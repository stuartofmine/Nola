// SPDX-License-Identifier: Apache-2.0
import SwiftUI

struct MacServerWorkspaceSettings: View {
    let info: MacManagedNolaServerInfo
    @State private var expanded = false
    @State private var settings: MacHostWorkspaceSettings?
    @State private var loading = false
    @State private var saving = false
    @State private var issue: String?
    @State private var saved = false
    @State private var generation = 0
    @Environment(\.locale) private var locale

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 12) {
                if let issue {
                    HStack {
                        Text(issue).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                            .accessibilityIdentifier("mac.server.workspaceError")
                        Spacer()
                        Button(AppleWorkerText(locale)("refresh")) { Task { await load() } }
                            .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(loading || saving)
                    }
                }
                if saved {
                    Label(String(localized: "Host workspace settings saved."), systemImage: "checkmark.circle.fill")
                        .font(.caption).foregroundStyle(.green)
                }
                if let settings {
                    directories(settings).disabled(loading || saving || issue != nil)
                }
            }.padding(.vertical, 4)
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

    @ViewBuilder
    private func directories(_ settings: MacHostWorkspaceSettings) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(String(localized: "Default Workspace Directory")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
            HStack(spacing: 8) {
                Text(settings.defaultWorkspaceDir ?? String(localized: "Sandbox Default"))
                    .font(.caption.monospaced())
                    .foregroundStyle(settings.defaultWorkspaceDir == nil ? .secondary : .primary)
                    .lineLimit(1).truncationMode(.middle)
                    .help(settings.defaultWorkspaceDir ?? String(localized: "Sandbox Default"))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.horizontal, 8).padding(.vertical, 6)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 6))
                Button(String(localized: "Choose Folder…")) {
                    if let path = pickDirectory(title: String(localized: "Choose Default Host Workspace Directory")) {
                        save(.defaultDirectory(path))
                    }
                }.buttonStyle(MacActionButtonStyle()).controlSize(.small)
                if settings.defaultWorkspaceDir != nil {
                    Button(String(localized: "Use Sandbox Default")) { save(.defaultDirectory(nil)) }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                }
            }
        }
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(String(localized: "Shared Root Directories")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                Spacer()
                Button {
                    if let path = pickDirectory(title: String(localized: "Add Shared Root Directory")),
                       !settings.sharedRootDirs.contains(path) {
                        save(.sharedDirectories(settings.sharedRootDirs + [path]))
                    }
                } label: { Label(String(localized: "Add Folder…"), systemImage: "plus") }
                .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                .accessibilityIdentifier("mac.server.addSharedRoot")
            }
            if settings.sharedRootDirs.isEmpty {
                Text(String(localized: "No shared folders configured. Remote clients can only use the default workspace."))
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                ForEach(settings.sharedRootDirs, id: \.self) { root in
                    HStack(spacing: 6) {
                        Image(systemName: "folder").font(.caption).foregroundStyle(.secondary).accessibilityHidden(true)
                        Text(root).font(.caption.monospaced()).lineLimit(1).truncationMode(.middle).help(root)
                        Spacer(minLength: 4)
                        Button { save(.sharedDirectories(settings.sharedRootDirs.filter { $0 != root })) } label: {
                            Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)).frame(width: 22, height: 22)
                        }
                        .buttonStyle(.borderless).foregroundStyle(.secondary)
                        .accessibilityLabel(Text(String(localized: "Remove") + " " + root))
                        .help(String(localized: "Remove"))
                    }
                    .padding(.horizontal, 8).padding(.vertical, 4)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 6))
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

// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Native macOS UI for browsing, creating, testing, exporting, importing,
//   and managing Nola Custom Tools & Toolsets backed by Rust Core commands.

import AppKit
import Observation
import SwiftUI

private func macToolsText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if keyed != key { return keyed }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

struct MacCustomToolsAndToolsetsView: View {
    private enum Section: String, CaseIterable, Identifiable {
        case toolsets
        case customTools

        var id: String { rawValue }
    }

    private enum ActiveSheet: Identifiable {
        case createToolset(AppleToolsetDef?)
        case importToolset
        case createCustomTool
        case testCustomTool(AppleCustomToolDef)

        var id: String {
            switch self {
            case .createToolset: return "create-toolset"
            case .importToolset: return "import-toolset"
            case .createCustomTool: return "create-custom-tool"
            case .testCustomTool(let tool): return "test-tool-\(tool.id)"
            }
        }
    }

    @Environment(\.colorScheme) private var colorScheme
    @State private var selectedSection: Section = .toolsets
    @State private var directory: AppleToolsetsListResponse?
    @State private var toolsets: [AppleToolsetDef] = []
    @State private var customTools: [AppleCustomToolDef] = []
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var noticeMessage: String?
    @State private var activeSheet: ActiveSheet?
    @State private var pendingDeleteToolset: AppleToolsetDef?
    @State private var pendingDeleteTool: AppleCustomToolDef?

    var body: some View {
        VStack(spacing: 0) {
            topActionBar

            Rectangle()
                .fill(MacDesignColor.borderSubtle)
                .frame(height: 1)

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) {
                    if let errorMessage {
                        statusBanner(message: errorMessage, isError: true) {
                            self.errorMessage = nil
                        }
                    }
                    if let noticeMessage {
                        statusBanner(message: noticeMessage, isError: false) {
                            self.noticeMessage = nil
                        }
                    }

                    if isLoading && toolsets.isEmpty && customTools.isEmpty {
                        HStack(spacing: 10) {
                            ProgressView().controlSize(.small)
                            Text(macToolsText("tools.loading", "Loading tools and toolsets…"))
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.vertical, 24)
                    } else {
                        switch selectedSection {
                        case .toolsets:
                            toolsetsContent
                        case .customTools:
                            customToolsContent
                        }
                    }
                }
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.vertical, MacDesignTokens.Spacing.xl)
                .frame(maxWidth: MacDesignTokens.Layout.contentWidth)
                .frame(maxWidth: .infinity)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MacPageBackground())
        .task {
            await reloadAll()
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .createToolset(let original):
                MacCreateToolsetSheet(original: original, directory: directory, customTools: customTools) { newToolset in
                    try await createToolset(newToolset)
                }
            case .importToolset:
                MacImportToolsetSheet { bundle in
                    try await importToolset(bundle)
                }
            case .createCustomTool:
                MacCreateCustomToolSheet { tool, secret in
                    try await createCustomTool(tool, secret: secret)
                }
            case .testCustomTool(let tool):
                MacTestCustomToolSheet(tool: tool)
            }
        }
        .confirmationDialog(
            macToolsText("tools.delete_toolset.confirm_title", "Delete toolset?"),
            isPresented: Binding(
                get: { pendingDeleteToolset != nil },
                set: { if !$0 { pendingDeleteToolset = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let ts = pendingDeleteToolset {
                Button(macToolsText("tools.action.delete", "Delete"), role: .destructive) {
                    pendingDeleteToolset = nil
                    Task { await deleteToolset(ts) }
                }
            }
            Button(macToolsText("tools.action.cancel", "Cancel"), role: .cancel) {
                pendingDeleteToolset = nil
            }
        } message: {
            if let ts = pendingDeleteToolset {
                Text(ts.name)
            }
        }
        .confirmationDialog(
            macToolsText("tools.delete_tool.confirm_title", "Delete custom tool?"),
            isPresented: Binding(
                get: { pendingDeleteTool != nil },
                set: { if !$0 { pendingDeleteTool = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let tool = pendingDeleteTool {
                Button(macToolsText("tools.action.delete", "Delete"), role: .destructive) {
                    pendingDeleteTool = nil
                    Task { await deleteCustomTool(tool) }
                }
            }
            Button(macToolsText("tools.action.cancel", "Cancel"), role: .cancel) {
                pendingDeleteTool = nil
            }
        } message: {
            if let tool = pendingDeleteTool {
                Text(tool.displayName.isEmpty ? tool.name : tool.displayName)
            }
        }
    }

    private var topActionBar: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                sectionPill(
                    title: "\(macToolsText("tools.section.toolsets", "Toolsets")) (\(toolsets.count))",
                    symbol: "square.stack.3d.up",
                    isSelected: selectedSection == .toolsets,
                    accessibilityID: "mac.tools.section.toolsets"
                ) {
                    selectedSection = .toolsets
                }
                sectionPill(
                    title: "\(macToolsText("tools.section.custom_tools", "Custom Tools")) (\(customTools.count))",
                    symbol: "wrench.and.screwdriver",
                    isSelected: selectedSection == .customTools,
                    accessibilityID: "mac.tools.section.custom_tools"
                ) {
                    selectedSection = .customTools
                }
            }

            Spacer(minLength: 8)

            if selectedSection == .toolsets {
                Button {
                    activeSheet = .importToolset
                } label: {
                    Label(macToolsText("tools.action.import_json", "Import JSON"), systemImage: "square.and.arrow.down")
                }
                .accessibilityIdentifier("mac.tools.import_toolset")

                Button {
                    activeSheet = .createToolset(nil)
                } label: {
                    Label(macToolsText("tools.action.new_toolset", "New Toolset"), systemImage: "plus")
                }
                .buttonStyle(.nolaProminent)
                .accessibilityIdentifier("mac.tools.new_toolset")
            } else {
                Button {
                    activeSheet = .createCustomTool
                } label: {
                    Label(macToolsText("tools.action.new_tool", "New Custom Tool"), systemImage: "plus")
                }
                .buttonStyle(.nolaProminent)
                .accessibilityIdentifier("mac.tools.new_custom_tool")
            }

            Button {
                Task { await reloadAll() }
            } label: {
                Image(systemName: "arrow.clockwise")
            }
            .macToolbarIcon()
            .help(macToolsText("tools.action.refresh", "Refresh"))
            .accessibilityLabel(macToolsText("tools.action.refresh", "Refresh"))
        }
        .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
        .padding(.vertical, 10)
        .background(MacDesignColor.canvas)
    }

    private func sectionPill(
        title: String,
        symbol: String,
        isSelected: Bool,
        accessibilityID: String,
        action: @escaping () -> Void
    ) -> some View {
        let fg: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white : Color.primary
            }
            return colorScheme == .dark ? Color.white.opacity(0.62) : Color.secondary
        }()
        let bg: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white.opacity(0.14) : Color.black.opacity(0.08)
            }
            return Color.clear
        }()
        return Button(action: action) {
            Label(title, systemImage: symbol)
                .font(.system(size: 12.5, weight: isSelected ? .semibold : .medium))
                .foregroundStyle(fg)
                .padding(.horizontal, 11)
                .padding(.vertical, 6)
                .background(bg, in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(accessibilityID)
    }

    @ViewBuilder
    private var toolsetsContent: some View {
        if toolsets.isEmpty {
            emptyStateCard(
                symbol: "square.stack.3d.up",
                title: macToolsText("tools.empty.toolsets.title", "No Toolsets Yet"),
                subtitle: macToolsText("tools.empty.toolsets.subtitle", "Bundle built-in tools, MCP servers, and custom tools into reusable toolsets.")
            )
        } else {
            ForEach(toolsets) { toolset in
                toolsetCard(toolset)
            }
        }
    }

    private func toolsetCard(_ toolset: AppleToolsetDef) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: toolset.builtinPreset ? "sparkles" : "square.stack.3d.up")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .frame(width: 28, height: 28)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(toolset.localizedName)
                            .font(.system(size: 14, weight: .semibold))
                        if toolset.builtinPreset {
                            badgePill(
                                macToolsText("tools.badge.preset", "Built-in Preset"),
                                tint: .blue
                            )
                        }
                        badgePill(
                            toolset.activationMode == .alwaysActive
                                ? macToolsText("tools.activation.always_active", "Always Active")
                                : macToolsText("tools.activation.on_demand", "On Demand"),
                            tint: toolset.activationMode == .alwaysActive ? .purple : .teal
                        )
                        if toolset.readOnlyOnly {
                            badgePill(
                                macToolsText("tools.badge.read_only", "Read-Only"),
                                tint: .orange
                            )
                        }
                    }

                    if !toolset.localizedDescription.isEmpty {
                        Text(toolset.localizedDescription)
                            .font(.system(size: 12.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    HStack(spacing: 12) {
                        Label(
                            String(format: macToolsText("tools.count.builtin", "%d built-in"), toolset.builtinTools.count),
                            systemImage: "hammer"
                        )
                        Label(
                            String(format: macToolsText("tools.count.custom", "%d custom"), toolset.customToolIds.count),
                            systemImage: "wrench"
                        )
                        Label(
                            String(format: macToolsText("tools.count.mcp", "%d MCP"), toolset.mcpServers.count),
                            systemImage: "puzzlepiece.extension"
                        )
                    }
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .padding(.top, 2)
                }

                Spacer(minLength: 8)

                HStack(spacing: 6) {
                    Menu {
                    if !toolset.builtinPreset {
                        Button("tools.ui.edit") { activeSheet = .createToolset(toolset) }
                    }
                    Button("tools.ui.duplicate") {
                        var copy = toolset
                        copy.name = toolset.localizedName + " · " + String(localized: "tools.ui.duplicate")
                        copy.description = toolset.localizedDescription
                        copy.id = ""
                        copy.builtinPreset = false
                        copy.createdAtMs = 0
                        activeSheet = .createToolset(copy)
                    }
                } label: {
                    Image(systemName: "ellipsis.circle").frame(minWidth: 28, minHeight: 28)
                }
                .accessibilityLabel(String(localized: "tools.ui.sets"))
                    Button {
                        Task { await exportToolsetToClipboard(toolset) }
                    } label: {
                        Label(macToolsText("tools.action.export_json", "Export JSON"), systemImage: "doc.on.doc")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    if !toolset.builtinPreset {
                        Button(role: .destructive) {
                            pendingDeleteToolset = toolset
                        } label: {
                            Image(systemName: "trash")
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .help(macToolsText("tools.action.delete", "Delete"))
                        .accessibilityLabel(macToolsText("tools.action.delete", "Delete"))
                    }
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            NolaSurfaceBackground(
                fill: MacDesignColor.subtleFill,
                border: MacDesignColor.borderSubtle,
                cornerRadius: 12
            )
        )
    }

    @ViewBuilder
    private var customToolsContent: some View {
        if customTools.isEmpty {
            emptyStateCard(
                symbol: "wrench.and.screwdriver",
                title: macToolsText("tools.empty.custom_tools.title", "No Custom Tools Yet"),
                subtitle: macToolsText("tools.empty.custom_tools.subtitle", "Create HTTP, Shell, QuickJS, or SQLite tools backed by Nola's sandbox and Vault.")
            )
        } else {
            ForEach(customTools) { tool in
                customToolCard(tool)
            }
        }
    }

    private func customToolCard(_ tool: AppleCustomToolDef) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: tool.driver.kind.systemImage)
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .frame(width: 28, height: 28)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 6) {
                        Text(tool.displayName.isEmpty ? tool.name : tool.displayName)
                            .font(.system(size: 14, weight: .semibold))
                        Text(tool.name)
                            .font(.system(size: 11.5, design: .monospaced))
                            .foregroundStyle(.secondary)
                        badgePill(tool.driver.kind.badgeLabel, tint: driverTint(tool.driver.kind))
                        if tool.readOnly {
                            badgePill(macToolsText("tools.badge.read_only", "Read-Only"), tint: .orange)
                        }
                        if tool.hasSecret {
                            badgePill(macToolsText("tools.badge.vault_secret", "Vault Secret"), tint: .green)
                        }
                    }

                    if !tool.description.isEmpty {
                        Text(tool.description)
                            .font(.system(size: 12.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }

                    if !tool.driver.summaryLine.isEmpty {
                        Text(tool.driver.summaryLine)
                            .font(.system(size: 11.5, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                }

                Spacer(minLength: 8)

                HStack(spacing: 8) {
                    Toggle("", isOn: Binding(
                        get: { tool.enabled },
                        set: { newValue in
                            Task { await setToolEnabled(tool, enabled: newValue) }
                        }
                    ))
                    .labelsHidden()
                    .toggleStyle(.macSwitchControl)
                    .controlSize(.small)

                    Button {
                        activeSheet = .testCustomTool(tool)
                    } label: {
                        Label(macToolsText("tools.action.test", "Test"), systemImage: "play.fill")
                            .font(.system(size: 12, weight: .medium))
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)

                    Button(role: .destructive) {
                        pendingDeleteTool = tool
                    } label: {
                        Image(systemName: "trash")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .help(macToolsText("tools.action.delete", "Delete"))
                    .accessibilityLabel(macToolsText("tools.action.delete", "Delete"))
                }
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            NolaSurfaceBackground(
                fill: MacDesignColor.subtleFill,
                border: MacDesignColor.borderSubtle,
                cornerRadius: 12
            )
        )
    }

    private func badgePill(_ text: String, tint: Color) -> some View {
        Text(text)
            .font(.system(size: 11, weight: .medium))
            .foregroundStyle(colorScheme == .dark ? tint.opacity(0.95) : tint)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(tint.opacity(colorScheme == .dark ? 0.22 : 0.12), in: Capsule())
    }

    private func driverTint(_ kind: AppleCustomToolDriverKind) -> Color {
        switch kind {
        case .http: return .blue
        case .shell: return .purple
        case .quickJs: return .orange
        case .sqlite: return .teal
        }
    }

    private func emptyStateCard(symbol: String, title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Label(title, systemImage: symbol)
                .font(.system(size: 14, weight: .semibold))
            Text(subtitle)
                .font(.system(size: 12.5))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(18)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            NolaSurfaceBackground(
                fill: MacDesignColor.subtleFill,
                border: MacDesignColor.borderSubtle,
                cornerRadius: 12
            )
        )
    }

    private func statusBanner(message: String, isError: Bool, dismiss: @escaping () -> Void) -> some View {
        HStack(spacing: 10) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(isError ? Color.red : Color.green)
            Text(message)
                .font(.system(size: 12.5))
                .foregroundStyle(.primary)
                .textSelection(.enabled)
            Spacer()
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.7) : Color.secondary)
            }
            .buttonStyle(.plain)
        }
        .padding(12)
        .background(
            NolaSurfaceBackground(
                fill: (isError ? Color.red : Color.green).opacity(colorScheme == .dark ? 0.18 : 0.10),
                border: (isError ? Color.red : Color.green).opacity(0.35),
                cornerRadius: 10
            )
        )
    }

    // MARK: - Core Actions

    @MainActor
    private func reloadAll() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                let port = MacApplicationPort.shared
                let loadedToolsets = try port.toolsetDirectory()
                let loadedTools = try port.listCustomTools()
                return (loadedToolsets, loadedTools)
            }.value
            directory = result.0
            toolsets = result.0.toolsets
            customTools = result.1
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func createToolset(_ toolset: AppleToolsetDef) async throws {
        _ = try await Task.detached(priority: .userInitiated) {
            let port = MacApplicationPort.shared
            return try toolset.id.isEmpty ? port.createToolset(toolset) : port.updateToolset(id: toolset.id, toolset: toolset)
        }.value
        noticeMessage = toolset.id.isEmpty ? macToolsText("tools.notice.toolset_created", "Toolset created.") : nil
        errorMessage = nil
        await reloadAll()
    }

    @MainActor
    private func deleteToolset(_ toolset: AppleToolsetDef) async {
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                try MacApplicationPort.shared.deleteToolset(id: toolset.id)
            }.value
            noticeMessage = macToolsText("tools.notice.toolset_deleted", "Toolset deleted.")
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func exportToolsetToClipboard(_ toolset: AppleToolsetDef) async {
        do {
            let jsonText = try await Task.detached(priority: .userInitiated) {
                let bundle = try MacApplicationPort.shared.exportToolset(id: toolset.id)
                return try bundle.prettyPrintedJSON()
            }.value
            NSPasteboard.general.clearContents()
            let copied = NSPasteboard.general.setString(jsonText, forType: .string)
            if copied {
                noticeMessage = macToolsText("tools.notice.exported_clipboard", "Toolset JSON copied to clipboard.")
                errorMessage = nil
            } else {
                errorMessage = macToolsText("tools.error.clipboard_failed", "Could not copy JSON to clipboard.")
            }
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func importToolset(_ bundle: AppleToolsetExportBundle) async throws {
        _ = try await Task.detached(priority: .userInitiated) {
            try MacApplicationPort.shared.importToolset(bundle: bundle)
        }.value
        noticeMessage = macToolsText("tools.notice.toolset_imported", "Toolset imported.")
        errorMessage = nil
        await reloadAll()
    }

    @MainActor
    private func createCustomTool(_ tool: AppleCustomToolDef, secret: String?) async throws {
        _ = try await Task.detached(priority: .userInitiated) {
            try MacApplicationPort.shared.createCustomTool(tool, secret: secret)
        }.value
        noticeMessage = macToolsText("tools.notice.tool_created", "Custom tool created.")
        errorMessage = nil
        await reloadAll()
    }

    @MainActor
    private func setToolEnabled(_ tool: AppleCustomToolDef, enabled: Bool) async {
        var updated = tool
        updated.enabled = enabled
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                try MacApplicationPort.shared.updateCustomTool(id: tool.id, tool: updated, secret: nil)
            }.value
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func deleteCustomTool(_ tool: AppleCustomToolDef) async {
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                try MacApplicationPort.shared.deleteCustomTool(id: tool.id)
            }.value
            noticeMessage = macToolsText("tools.notice.tool_deleted", "Custom tool deleted.")
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

// MARK: - Create Toolset Sheet

@MainActor
@Observable
private final class MacToolSubmission {
    private(set) var isSaving = false
    var failure: String?

    func run(_ dismiss: DismissAction, save: @escaping @MainActor () async throws -> Void) {
        guard !isSaving else { return }
        isSaving = true
        failure = nil
        Task {
            defer { isSaving = false }
            do {
                try await save()
                dismiss()
            } catch {
                failure = String(localized: "error.storage.save_failed") + "\n" + error.localizedDescription
            }
        }
    }

    @ViewBuilder var status: some View {
        if isSaving {
            ProgressView().controlSize(.small)
        } else if let failure {
            ScrollView {
                Text(verbatim: failure)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(height: 48)
            .padding(.horizontal)
        }
    }
}

private struct MacCreateToolsetSheet: View {
    let original: AppleToolsetDef?
    let directory: AppleToolsetsListResponse?
    let customTools: [AppleCustomToolDef]
    let onCreate: @MainActor (AppleToolsetDef) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var submission = MacToolSubmission()
    @State private var name = ""
    @State private var description = ""
    @State private var activationMode: AppleToolsetActivationMode = .onDemand
    @State private var readOnlyOnly = false
    @State private var builtins = Set<String>()
    @State private var servers = Set<String>()
    @State private var excludedToolsCSV = ""
    @State private var selectedCustomToolIDs: Set<String> = []

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(original?.id.isEmpty == false ? String(localized: "tools.ui.edit") : macToolsText("tools.sheet.new_toolset.title", "New Toolset"))
                    .font(.headline)
                Spacer()
                Button(macToolsText("tools.action.cancel", "Cancel")) { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(16)

            Divider()

            Form {
                TextField(macToolsText("tools.field.name", "Name"), text: $name)
                TextField(macToolsText("tools.field.description", "Description"), text: $description)
                Picker(macToolsText("tools.field.activation_mode", "Activation Mode"), selection: $activationMode) {
                    Text(macToolsText("tools.activation.on_demand", "On Demand"))
                        .tag(AppleToolsetActivationMode.onDemand)
                    Text(macToolsText("tools.activation.always_active", "Always Active"))
                        .tag(AppleToolsetActivationMode.alwaysActive)
                }
                Toggle(macToolsText("tools.field.read_only_only", "Read-Only Tools Only"), isOn: $readOnlyOnly)
                    .toggleStyle(.macSwitch)
                AppleToolsetMembers(directory: directory, builtins: $builtins, servers: $servers)
                TextField(
                    macToolsText("tools.field.excluded_tools", "Excluded Tools (comma-separated)"),
                    text: $excludedToolsCSV
                )

                if !customTools.isEmpty {
                    Section(macToolsText("tools.section.custom_tools", "Custom Tools")) {
                        ForEach(customTools) { tool in
                            Toggle(tool.displayName.isEmpty ? tool.name : tool.displayName, isOn: Binding(
                                get: { selectedCustomToolIDs.contains(tool.id) },
                                set: { included in
                                    if included { selectedCustomToolIDs.insert(tool.id) }
                                    else { selectedCustomToolIDs.remove(tool.id) }
                                }
                            ))
                            .toggleStyle(.macSwitch)
                        }
                    }
                }
            }
            .formStyle(.grouped)

            Divider()

            submission.status
            HStack {
                Spacer()
                Button(macToolsText("tools.action.create", "Create")) {
                    let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
                    guard !trimmedName.isEmpty else { return }
                    var toolset = AppleToolsetDef(
                        name: trimmedName,
                        description: description.trimmingCharacters(in: .whitespacesAndNewlines),
                        builtinTools: builtins.sorted(),
                        mcpServers: servers.sorted(),
                        customToolIds: Array(selectedCustomToolIDs).sorted(),
                        excludedTools: AppleCustomToolsHelpers.parseCSVList(excludedToolsCSV),
                        activationMode: activationMode,
                        readOnlyOnly: readOnlyOnly
                    )
                    if let original {
                        toolset.id = original.id
                        toolset.icon = original.icon
                        toolset.enabled = original.enabled
                        toolset.createdAtMs = original.createdAtMs
                    }
                    submission.run(dismiss) { [toolset] in try await onCreate(toolset) }
                }
                .buttonStyle(.nolaProminent)
                .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(16)
        }
        .disabled(submission.isSaving)
        .interactiveDismissDisabled(submission.isSaving)
        .frame(width: 500, height: 520)
        .task {
            guard let original else { return }
            name = original.name
            description = original.description
            activationMode = original.activationMode
            readOnlyOnly = original.readOnlyOnly
            builtins = Set(original.builtinTools)
            servers = Set(original.mcpServers)
            excludedToolsCSV = original.excludedTools.joined(separator: ", ")
            selectedCustomToolIDs = Set(original.customToolIds)
        }
    }
}

// MARK: - Import Toolset Sheet

private struct MacImportToolsetSheet: View {
    let onImport: @MainActor (AppleToolsetExportBundle) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var submission = MacToolSubmission()
    @State private var rawJSON = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text(macToolsText("tools.sheet.import_toolset.title", "Import Toolset JSON"))
                    .font(.headline)
                Spacer()
                Button(macToolsText("tools.action.cancel", "Cancel")) { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            Text(macToolsText("tools.sheet.import_toolset.hint", "Paste an exported Nola toolset JSON bundle below."))
                .font(.callout)
                .foregroundStyle(.secondary)

            TextEditor(text: $rawJSON)
                .font(.system(size: 12, design: .monospaced))
                .frame(minHeight: 140)
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(MacDesignColor.borderSubtle, lineWidth: 1)
                )

            submission.status
            HStack {
                Spacer()
                Button(macToolsText("tools.action.import", "Import")) {
                    do {
                        guard let data = rawJSON.data(using: .utf8) else {
                            submission.failure = macToolsText("tools.error.invalid_json", "Invalid JSON input.")
                            return
                        }
                        let bundle = try JSONDecoder().decode(AppleToolsetExportBundle.self, from: data)
                        submission.run(dismiss) { try await onImport(bundle) }
                    } catch {
                        submission.failure = macToolsText("tools.error.invalid_json", "Invalid JSON input.") + "\n" + error.localizedDescription
                    }
                }
                .buttonStyle(.nolaProminent)
                .disabled(rawJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(18)
        .disabled(submission.isSaving)
        .interactiveDismissDisabled(submission.isSaving)
        .frame(width: 520, height: 420)
    }
}

// MARK: - Create Custom Tool Sheet

private struct MacCreateCustomToolSheet: View {
    let onCreate: @MainActor (AppleCustomToolDef, String?) async throws -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var submission = MacToolSubmission()
    @State private var name = ""
    @State private var displayName = ""
    @State private var description = ""
    @State private var readOnly = true
    @State private var domain = "external"
    @State private var parametersSchemaJSON = "{\n  \"type\": \"object\",\n  \"properties\": {},\n  \"required\": []\n}"
    @State private var driverKind: AppleCustomToolDriverKind = .http
    // HTTP
    @State private var httpMethod = "GET"
    @State private var httpURLTemplate = "https://"
    @State private var httpBodyTemplate = ""
    @State private var httpAuthHeader = ""
    @State private var httpAuthPrefix = "Bearer "
    @State private var vaultSecret = ""
    // Shell
    @State private var shellCommandTemplate = ""
    // QuickJS
    @State private var quickJsScript = "return { ok: true, input: args };"
    // SQLite
    @State private var sqliteDbPath = ""
    @State private var sqliteQueryTemplate = "SELECT 1"
    @State private var sqliteParamOrderCSV = ""
    @State private var sqliteMaxRows = 100
    // Shared
    @State private var timeoutSecs = 30

    private let httpMethods = ["GET", "POST", "PUT", "PATCH", "DELETE"]
    private let domains = ["external", "network", "process", "data", "filesystem", "system"]

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text(macToolsText("tools.sheet.new_tool.title", "New Custom Tool"))
                    .font(.headline)
                Spacer()
                Button(macToolsText("tools.action.cancel", "Cancel")) { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }
            .padding(16)

            Divider()

            Form {
                Section(macToolsText("tools.section.general", "General")) {
                    TextField(macToolsText("tools.field.identifier", "Identifier (e.g. fetch_weather)"), text: $name)
                    TextField(macToolsText("tools.field.display_name", "Display Name"), text: $displayName)
                    TextField(macToolsText("tools.field.description", "Description"), text: $description)
                    Picker(macToolsText("tools.field.domain", "Domain"), selection: $domain) {
                        ForEach(domains, id: \.self) { item in
                            Text(item).tag(item)
                        }
                    }
                    Toggle(macToolsText("tools.badge.read_only", "Read-Only"), isOn: $readOnly)
                        .toggleStyle(.macSwitch)
                }

                Section(macToolsText("tools.section.driver", "Execution Driver")) {
                    Picker(macToolsText("tools.field.driver", "Driver"), selection: $driverKind) {
                        ForEach(AppleCustomToolDriverKind.allCases) { kind in
                            Text(kind.badgeLabel).tag(kind)
                        }
                    }
                    .pickerStyle(.segmented)

                    switch driverKind {
                    case .http:
                        Picker(macToolsText("tools.field.http_method", "HTTP Method"), selection: $httpMethod) {
                            ForEach(httpMethods, id: \.self) { m in Text(m).tag(m) }
                        }
                        TextField(macToolsText("tools.field.url_template", "URL Template"), text: $httpURLTemplate)
                        TextField(macToolsText("tools.field.body_template", "Body Template (optional)"), text: $httpBodyTemplate)
                        TextField(macToolsText("tools.field.auth_header", "Auth Header (optional)"), text: $httpAuthHeader)
                        TextField(macToolsText("tools.field.auth_prefix", "Auth Prefix"), text: $httpAuthPrefix)
                        SecureField(macToolsText("tools.field.vault_secret", "Vault Secret (optional)"), text: $vaultSecret)
                        Stepper(value: $timeoutSecs, in: 1...300) {
                            Text(String(format: macToolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs))
                        }
                    case .shell:
                        TextField(macToolsText("tools.field.command_template", "Command Template"), text: $shellCommandTemplate)
                        Stepper(value: $timeoutSecs, in: 1...300) {
                            Text(String(format: macToolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs))
                        }
                    case .quickJs:
                        Text(macToolsText("tools.field.js_script", "JavaScript Script"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        TextEditor(text: $quickJsScript)
                            .font(.system(size: 12, design: .monospaced))
                            .frame(minHeight: 90)
                        Stepper(value: $timeoutSecs, in: 1...120) {
                            Text(String(format: macToolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs))
                        }
                    case .sqlite:
                        TextField(macToolsText("tools.field.db_path", "SQLite Database Path"), text: $sqliteDbPath)
                        TextField(macToolsText("tools.field.query_template", "Read-Only SQL Query"), text: $sqliteQueryTemplate)
                        TextField(macToolsText("tools.field.param_order", "Parameter Order (comma-separated)"), text: $sqliteParamOrderCSV)
                        Stepper(value: $sqliteMaxRows, in: 1...1000, step: 10) {
                            Text(String(format: macToolsText("tools.field.max_rows", "Max Rows: %d"), sqliteMaxRows))
                        }
                    }
                }

                Section(macToolsText("tools.field.parameters_schema", "Parameters JSON Schema")) {
                    TextEditor(text: $parametersSchemaJSON)
                        .font(.system(size: 11.5, design: .monospaced))
                        .frame(minHeight: 80)
                }
            }
            .formStyle(.grouped)

            Divider()

            submission.status
            HStack {
                Spacer()
                Button(macToolsText("tools.action.create", "Create")) {
                    submit()
                }
                .buttonStyle(.nolaProminent)
                .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            .padding(16)
        }
        .disabled(submission.isSaving)
        .interactiveDismissDisabled(submission.isSaving)
        .frame(width: 560, height: 640)
    }

    private func submit() {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else { return }
        let schema: AppleCustomToolJSONValue
        do {
            schema = try AppleCustomToolJSONValue.parse(parametersSchemaJSON)
        } catch {
            submission.failure = macToolsText("tools.error.invalid_json", "Invalid JSON input.")
            return
        }

        let driver: AppleCustomToolDriver
        switch driverKind {
        case .http:
            let body = httpBodyTemplate.trimmingCharacters(in: .whitespacesAndNewlines)
            let auth = httpAuthHeader.trimmingCharacters(in: .whitespacesAndNewlines)
            driver = .http(
                method: httpMethod,
                urlTemplate: httpURLTemplate.trimmingCharacters(in: .whitespacesAndNewlines),
                headers: [:],
                bodyTemplate: body.isEmpty ? nil : body,
                authHeader: auth.isEmpty ? nil : auth,
                authPrefix: httpAuthPrefix,
                timeoutSecs: UInt64(timeoutSecs)
            )
        case .shell:
            driver = .shell(
                commandTemplate: shellCommandTemplate.trimmingCharacters(in: .whitespacesAndNewlines),
                timeoutSecs: UInt64(timeoutSecs),
                expectedDurationSecs: nil
            )
        case .quickJs:
            driver = .quickJs(
                script: quickJsScript,
                timeoutSecs: UInt64(timeoutSecs)
            )
        case .sqlite:
            driver = .sqlite(
                dbPath: sqliteDbPath.trimmingCharacters(in: .whitespacesAndNewlines),
                queryTemplate: sqliteQueryTemplate.trimmingCharacters(in: .whitespacesAndNewlines),
                paramOrder: AppleCustomToolsHelpers.parseCSVList(sqliteParamOrderCSV),
                maxRows: sqliteMaxRows
            )
        }

        let tool = AppleCustomToolDef(
            name: trimmedName,
            displayName: displayName.trimmingCharacters(in: .whitespacesAndNewlines),
            description: description.trimmingCharacters(in: .whitespacesAndNewlines),
            parametersSchema: schema,
            driver: driver,
            readOnly: readOnly,
            domain: domain
        )
        let secret = vaultSecret.trimmingCharacters(in: .whitespacesAndNewlines)
        submission.run(dismiss) { try await onCreate(tool, secret.isEmpty ? nil : secret) }
    }
}

// MARK: - Dry-Run Test Sheet

private struct MacTestCustomToolSheet: View {
    let tool: AppleCustomToolDef

    @Environment(\.dismiss) private var dismiss
    @State private var argumentsJSON = "{}"
    @State private var isRunning = false
    @State private var result: AppleCustomToolTestResponse?
    @State private var errorMessage: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                VStack(alignment: .leading, spacing: 2) {
                    Text(macToolsText("tools.sheet.test.title", "Dry-Run Test"))
                        .font(.headline)
                    Text("\(tool.displayName.isEmpty ? tool.name : tool.displayName) (\(tool.name))")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button(macToolsText("tools.action.close", "Close")) { dismiss() }
                    .keyboardShortcut(.cancelAction)
            }

            Text(macToolsText("tools.field.test_arguments", "Arguments (JSON Object)"))
                .font(.caption.weight(.semibold))
                .foregroundStyle(.secondary)

            TextEditor(text: $argumentsJSON)
                .font(.system(size: 12, design: .monospaced))
                .frame(height: 110)
                .overlay(
                    RoundedRectangle(cornerRadius: 8, style: .continuous)
                        .stroke(MacDesignColor.borderSubtle, lineWidth: 1)
                )

            HStack {
                Button {
                    Task { await runTest() }
                } label: {
                    if isRunning {
                        ProgressView().controlSize(.small)
                    } else {
                        Label(macToolsText("tools.action.run_test", "Run Test"), systemImage: "play.fill")
                    }
                }
                .buttonStyle(.nolaProminent)
                .disabled(isRunning)
                Spacer()
            }

            if let errorMessage {
                Text(errorMessage)
                    .font(.callout)
                    .foregroundStyle(.red)
                    .textSelection(.enabled)
            }

            if let result {
                HStack(spacing: 8) {
                    Image(systemName: result.ok ? "checkmark.circle.fill" : "xmark.octagon.fill")
                        .foregroundStyle(result.ok ? Color.green : Color.red)
                    Text(result.ok
                         ? macToolsText("tools.test.passed", "Succeeded")
                         : macToolsText("tools.test.failed", "Failed"))
                        .font(.subheadline.weight(.semibold))
                    if !result.display.isEmpty {
                        Text("· \(result.display)")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }

                ScrollView {
                    Text(result.formattedOutput)
                        .font(.system(size: 12, design: .monospaced))
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .textSelection(.enabled)
                        .padding(10)
                }
                .frame(minHeight: 160)
                .background(
                    NolaSurfaceBackground(
                        fill: MacDesignColor.subtleFill,
                        border: MacDesignColor.borderSubtle,
                        cornerRadius: 8
                    )
                )
            }

            Spacer(minLength: 0)
        }
        .padding(18)
        .frame(width: 540, height: 500)
    }

    @MainActor
    private func runTest() async {
        isRunning = true
        errorMessage = nil
        defer { isRunning = false }
        let parsed: AppleCustomToolJSONValue
        do {
            parsed = try AppleCustomToolJSONValue.parse(argumentsJSON)
        } catch {
            errorMessage = macToolsText("tools.error.invalid_json", "Invalid JSON input.")
            return
        }
        let toolID = tool.id
        do {
            result = try await Task.detached(priority: .userInitiated) {
                try MacApplicationPort.shared.testCustomTool(id: toolID, arguments: parsed)
            }.value
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

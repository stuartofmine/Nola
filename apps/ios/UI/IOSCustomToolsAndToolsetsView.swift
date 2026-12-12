// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Native iOS SwiftUI view for Nola Custom Tools & Toolsets backed by
//   `IOSApplicationRuntime` authoritative Rust Core commands.

import SwiftUI
import UIKit

private func iosToolsText(_ key: String, _ fallback: String) -> String {
    let localized = NSLocalizedString(key, value: fallback, comment: "")
    return localized == key ? fallback : localized
}

struct IOSCustomToolsAndToolsetsView: View {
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
            case .createToolset: return "ios-create-toolset"
            case .importToolset: return "ios-import-toolset"
            case .createCustomTool: return "ios-create-custom-tool"
            case .testCustomTool(let tool): return "ios-test-tool-\(tool.id)"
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
        VStack(alignment: .leading, spacing: 14) {
            sectionHeaderBar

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
                    ProgressView()
                    Text(iosToolsText("tools.loading", "Loading tools and toolsets…"))
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                }
                .padding(.vertical, 16)
            } else {
                switch selectedSection {
                case .toolsets:
                    toolsetsSection
                case .customTools:
                    customToolsSection
                }
            }
        }
        .task {
            await reloadAll()
        }
        .sheet(item: $activeSheet) { sheet in
            switch sheet {
            case .createToolset(let original):
                IOSCreateToolsetSheet(original: original, directory: directory, customTools: customTools) { toolset in
                    Task { await createToolset(toolset) }
                }
            case .importToolset:
                IOSImportToolsetSheet { bundle in
                    Task { await importToolset(bundle) }
                }
            case .createCustomTool:
                IOSCreateCustomToolSheet { tool, secret in
                    Task { await createCustomTool(tool, secret: secret) }
                }
            case .testCustomTool(let tool):
                IOSTestCustomToolSheet(tool: tool)
            }
        }
        .confirmationDialog(
            iosToolsText("tools.delete_toolset.confirm_title", "Delete toolset?"),
            isPresented: Binding(
                get: { pendingDeleteToolset != nil },
                set: { if !$0 { pendingDeleteToolset = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let ts = pendingDeleteToolset {
                Button(iosToolsText("tools.action.delete", "Delete"), role: .destructive) {
                    pendingDeleteToolset = nil
                    Task { await deleteToolset(ts) }
                }
            }
            Button(iosToolsText("tools.action.cancel", "Cancel"), role: .cancel) {
                pendingDeleteToolset = nil
            }
        } message: {
            if let ts = pendingDeleteToolset {
                Text(ts.name)
            }
        }
        .confirmationDialog(
            iosToolsText("tools.delete_tool.confirm_title", "Delete custom tool?"),
            isPresented: Binding(
                get: { pendingDeleteTool != nil },
                set: { if !$0 { pendingDeleteTool = nil } }
            ),
            titleVisibility: .visible
        ) {
            if let tool = pendingDeleteTool {
                Button(iosToolsText("tools.action.delete", "Delete"), role: .destructive) {
                    pendingDeleteTool = nil
                    Task { await deleteCustomTool(tool) }
                }
            }
            Button(iosToolsText("tools.action.cancel", "Cancel"), role: .cancel) {
                pendingDeleteTool = nil
            }
        } message: {
            if let tool = pendingDeleteTool {
                Text(tool.displayName.isEmpty ? tool.name : tool.displayName)
            }
        }
    }

    private var sectionHeaderBar: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                sectionPill(
                    title: "\(iosToolsText("tools.section.toolsets", "Toolsets")) (\(toolsets.count))",
                    symbol: "square.stack.3d.up",
                    isSelected: selectedSection == .toolsets,
                    id: "ios.tools.section.toolsets"
                ) {
                    selectedSection = .toolsets
                }

                sectionPill(
                    title: "\(iosToolsText("tools.section.custom_tools", "Custom Tools")) (\(customTools.count))",
                    symbol: "wrench.and.screwdriver",
                    isSelected: selectedSection == .customTools,
                    id: "ios.tools.section.custom_tools"
                ) {
                    selectedSection = .customTools
                }

                Spacer(minLength: 0)

                Button {
                    Task { await reloadAll() }
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.82) : DesignTokens.primaryColor)
                        .frame(width: 34, height: 34)
                        .background(DesignTokens.rowFillColor, in: Circle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(iosToolsText("tools.action.refresh", "Refresh"))
            }

            HStack(spacing: 10) {
                if selectedSection == .toolsets {
                    Button {
                        activeSheet = .createToolset(nil)
                    } label: {
                        Label(iosToolsText("tools.action.new_toolset", "New Toolset"), systemImage: "plus")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(colorScheme == .dark ? Color.black : Color.white)
                            .frame(maxWidth: .infinity, minHeight: 36)
                            .background(colorScheme == .dark ? Color.white : Color.black, in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("ios.tools.new_toolset")

                    Button {
                        activeSheet = .importToolset
                    } label: {
                        Label(iosToolsText("tools.action.import_json", "Import JSON"), systemImage: "square.and.arrow.down")
                            .font(.subheadline.weight(.medium))
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("ios.tools.import_toolset")
                } else {
                    Button {
                        activeSheet = .createCustomTool
                    } label: {
                        Label(iosToolsText("tools.action.new_tool", "New Custom Tool"), systemImage: "plus")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(colorScheme == .dark ? Color.black : Color.white)
                            .frame(maxWidth: .infinity, minHeight: 36)
                            .background(colorScheme == .dark ? Color.white : Color.black, in: Capsule())
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("ios.tools.new_custom_tool")
                }
            }
        }
    }

    private func sectionPill(
        title: String,
        symbol: String,
        isSelected: Bool,
        id: String,
        action: @escaping () -> Void
    ) -> some View {
        let fg: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white : Color.white
            }
            return colorScheme == .dark ? Color.white.opacity(0.68) : DesignTokens.secondaryContentColor
        }()
        let bg: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white.opacity(0.20) : DesignTokens.primaryColor
            }
            return DesignTokens.rowFillColor
        }()
        return Button(action: action) {
            Label(title, systemImage: symbol)
                .font(.caption.weight(isSelected ? .semibold : .medium))
                .foregroundStyle(fg)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .background(bg, in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(id)
    }

    @ViewBuilder
    private var toolsetsSection: some View {
        if toolsets.isEmpty {
            emptyCard(
                symbol: "square.stack.3d.up",
                title: iosToolsText("tools.empty.toolsets.title", "No Toolsets Yet"),
                subtitle: iosToolsText("tools.empty.toolsets.subtitle", "Bundle built-in tools, MCP servers, and custom tools into reusable toolsets.")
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
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.actionColor)
                    .frame(width: 30, height: 30)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                VStack(alignment: .leading, spacing: 4) {
                    Text(toolset.localizedName)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)

                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            if toolset.builtinPreset {
                                badgePill(iosToolsText("tools.badge.preset", "Built-in Preset"), tint: .blue)
                            }
                            badgePill(
                                toolset.activationMode == .alwaysActive
                                    ? iosToolsText("tools.activation.always_active", "Always Active")
                                    : iosToolsText("tools.activation.on_demand", "On Demand"),
                                tint: toolset.activationMode == .alwaysActive ? .purple : .teal
                            )
                            if toolset.readOnlyOnly {
                                badgePill(iosToolsText("tools.badge.read_only", "Read-Only"), tint: .orange)
                            }
                        }
                    }
                }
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
                    Button {
                        Task { await exportToolsetToClipboard(toolset) }
                    } label: {
                        Label(iosToolsText("tools.action.export_json", "Export JSON"), systemImage: "doc.on.doc")
                    }
                    if !toolset.builtinPreset {
                        Divider()
                        Button(role: .destructive) {
                            pendingDeleteToolset = toolset
                        } label: {
                            Label(iosToolsText("tools.action.delete", "Delete"), systemImage: "trash")
                        }
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityLabel(toolset.localizedName + " · " + String(localized: "tools.ui.sets"))
            }

            if !toolset.localizedDescription.isEmpty {
                Text(toolset.localizedDescription)
                    .font(.footnote)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
            }

            HStack(spacing: 12) {
                Label(
                    String(format: iosToolsText("tools.count.builtin", "%d built-in"), toolset.builtinTools.count),
                    systemImage: "hammer"
                )
                Label(
                    String(format: iosToolsText("tools.count.custom", "%d custom"), toolset.customToolIds.count),
                    systemImage: "wrench"
                )
                Label(
                    String(format: iosToolsText("tools.count.mcp", "%d MCP"), toolset.mcpServers.count),
                    systemImage: "puzzlepiece.extension"
                )
            }
            .font(.caption)
            .foregroundStyle(DesignTokens.secondaryContentColor)
        }
        .padding(14)
        .background(DesignTokens.cardBackgroundColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
    }

    @ViewBuilder
    private var customToolsSection: some View {
        if customTools.isEmpty {
            emptyCard(
                symbol: "wrench.and.screwdriver",
                title: iosToolsText("tools.empty.custom_tools.title", "No Custom Tools Yet"),
                subtitle: iosToolsText("tools.empty.custom_tools.subtitle", "Create HTTP, Shell, QuickJS, or SQLite tools backed by Nola's sandbox and Vault.")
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
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.actionColor)
                    .frame(width: 30, height: 30)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                VStack(alignment: .leading, spacing: 3) {
                    Text(tool.displayName.isEmpty ? tool.name : tool.displayName)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                    Text(tool.name)
                        .font(.caption.monospaced())
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                }

                Spacer(minLength: 0)

                Toggle("", isOn: Binding(
                    get: { tool.enabled },
                    set: { newValue in
                        Task { await setToolEnabled(tool, enabled: newValue) }
                    }
                ))
                .labelsHidden()
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    badgePill(tool.driver.kind.badgeLabel, tint: driverTint(tool.driver.kind))
                    if tool.readOnly {
                        badgePill(iosToolsText("tools.badge.read_only", "Read-Only"), tint: .orange)
                    }
                    if tool.hasSecret {
                        badgePill(iosToolsText("tools.badge.vault_secret", "Vault Secret"), tint: .green)
                    }
                }
            }

            if !tool.description.isEmpty {
                Text(tool.description)
                    .font(.footnote)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
            }

            if !tool.driver.summaryLine.isEmpty {
                Text(tool.driver.summaryLine)
                    .font(.caption.monospaced())
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            HStack(spacing: 10) {
                Button {
                    activeSheet = .testCustomTool(tool)
                } label: {
                    Label(iosToolsText("tools.action.test", "Test"), systemImage: "play.fill")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                Button(role: .destructive) {
                    pendingDeleteTool = tool
                } label: {
                    Label(iosToolsText("tools.action.delete", "Delete"), systemImage: "trash")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                Spacer(minLength: 0)
            }
        }
        .padding(14)
        .background(DesignTokens.cardBackgroundColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
    }

    private func badgePill(_ text: String, tint: Color) -> some View {
        Text(text)
            .font(.caption2.weight(.medium))
            .foregroundStyle(colorScheme == .dark ? tint.opacity(0.95) : tint)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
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

    private func emptyCard(symbol: String, title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: symbol)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(DesignTokens.contentColor)
            Text(subtitle)
                .font(.footnote)
                .foregroundStyle(DesignTokens.secondaryContentColor)
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(DesignTokens.cardBackgroundColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
        )
    }

    private func statusBanner(message: String, isError: Bool, dismiss: @escaping () -> Void) -> some View {
        HStack(spacing: 8) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(isError ? Color.red : Color.green)
            Text(message)
                .font(.footnote)
                .foregroundStyle(DesignTokens.contentColor)
            Spacer(minLength: 0)
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.7) : DesignTokens.secondaryContentColor)
            }
            .buttonStyle(.plain)
        }
        .padding(12)
        .background(
            (isError ? Color.red : Color.green).opacity(colorScheme == .dark ? 0.20 : 0.10),
            in: RoundedRectangle(cornerRadius: 10, style: .continuous)
        )
    }

    // MARK: - Core Actions

    @MainActor
    private func reloadAll() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                let loadedToolsets = try runtime.toolsetDirectory()
                let loadedTools = try runtime.listCustomTools()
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
    private func createToolset(_ toolset: AppleToolsetDef) async {
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                return try toolset.id.isEmpty ? runtime.createToolset(toolset) : runtime.updateToolset(id: toolset.id, toolset: toolset)
            }.value
            noticeMessage = toolset.id.isEmpty ? iosToolsText("tools.notice.toolset_created", "Toolset created.") : nil
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func deleteToolset(_ toolset: AppleToolsetDef) async {
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                return try runtime.deleteToolset(id: toolset.id)
            }.value
            noticeMessage = iosToolsText("tools.notice.toolset_deleted", "Toolset deleted.")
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
                let runtime = try IOSApplicationRuntime.requireShared()
                let bundle = try runtime.exportToolset(id: toolset.id)
                return try bundle.prettyPrintedJSON()
            }.value
            UIPasteboard.general.string = jsonText
            noticeMessage = iosToolsText("tools.notice.exported_clipboard", "Toolset JSON copied to clipboard.")
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func importToolset(_ bundle: AppleToolsetExportBundle) async {
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                return try runtime.importToolset(bundle: bundle)
            }.value
            noticeMessage = iosToolsText("tools.notice.toolset_imported", "Toolset imported.")
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func createCustomTool(_ tool: AppleCustomToolDef, secret: String?) async {
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                return try runtime.createCustomTool(tool, secret: secret)
            }.value
            noticeMessage = iosToolsText("tools.notice.tool_created", "Custom tool created.")
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func setToolEnabled(_ tool: AppleCustomToolDef, enabled: Bool) async {
        var updated = tool
        updated.enabled = enabled
        do {
            _ = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                return try runtime.updateCustomTool(id: tool.id, tool: updated, secret: nil)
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
                let runtime = try IOSApplicationRuntime.requireShared()
                return try runtime.deleteCustomTool(id: tool.id)
            }.value
            noticeMessage = iosToolsText("tools.notice.tool_deleted", "Custom tool deleted.")
            errorMessage = nil
            await reloadAll()
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

// MARK: - Create Toolset Sheet

private struct IOSCreateToolsetSheet: View {
    let original: AppleToolsetDef?
    let directory: AppleToolsetsListResponse?
    let customTools: [AppleCustomToolDef]
    let onCreate: (AppleToolsetDef) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var description = ""
    @State private var activationMode: AppleToolsetActivationMode = .onDemand
    @State private var readOnlyOnly = false
    @State private var builtins = Set<String>()
    @State private var servers = Set<String>()
    @State private var excludedToolsCSV = ""
    @State private var selectedCustomToolIDs: Set<String> = []

    var body: some View {
        NavigationStack {
            Form {
                Section(iosToolsText("tools.section.general", "General")) {
                    TextField(iosToolsText("tools.field.name", "Name"), text: $name)
                    TextField(iosToolsText("tools.field.description", "Description"), text: $description)
                    Picker(iosToolsText("tools.field.activation_mode", "Activation Mode"), selection: $activationMode) {
                        Text(iosToolsText("tools.activation.on_demand", "On Demand"))
                            .tag(AppleToolsetActivationMode.onDemand)
                        Text(iosToolsText("tools.activation.always_active", "Always Active"))
                            .tag(AppleToolsetActivationMode.alwaysActive)
                    }
                    Toggle(iosToolsText("tools.field.read_only_only", "Read-Only Tools Only"), isOn: $readOnlyOnly)
                }

                Section(iosToolsText("tools.section.toolsets", "Toolsets")) {
                    AppleToolsetMembers(directory: directory, builtins: $builtins, servers: $servers)
                    TextField(iosToolsText("tools.field.excluded_tools", "Excluded Tools (comma-separated)"), text: $excludedToolsCSV)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                }

                if !customTools.isEmpty {
                    Section(iosToolsText("tools.section.custom_tools", "Custom Tools")) {
                        ForEach(customTools) { tool in
                            Toggle(tool.displayName.isEmpty ? tool.name : tool.displayName, isOn: Binding(
                                get: { selectedCustomToolIDs.contains(tool.id) },
                                set: { included in
                                    if included { selectedCustomToolIDs.insert(tool.id) }
                                    else { selectedCustomToolIDs.remove(tool.id) }
                                }
                            ))
                        }
                    }
                }
            }
            .navigationTitle(original?.id.isEmpty == false ? String(localized: "tools.ui.edit") : iosToolsText("tools.sheet.new_toolset.title", "New Toolset"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(iosToolsText("tools.action.cancel", "Cancel")) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(iosToolsText("tools.action.create", "Create")) {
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
                        onCreate(toolset)
                        dismiss()
                    }
                    .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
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

private struct IOSImportToolsetSheet: View {
    let onImport: (AppleToolsetExportBundle) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var rawJSON = ""
    @State private var parseError: String?

    var body: some View {
        NavigationStack {
            Form {
                Section(iosToolsText("tools.sheet.import_toolset.hint", "Paste an exported Nola toolset JSON bundle below.")) {
                    TextEditor(text: $rawJSON)
                        .font(.caption.monospaced())
                        .frame(minHeight: 220)
                }
                if let parseError {
                    Section {
                        Text(parseError)
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
            }
            .navigationTitle(iosToolsText("tools.sheet.import_toolset.title", "Import Toolset JSON"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(iosToolsText("tools.action.cancel", "Cancel")) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(iosToolsText("tools.action.import", "Import")) {
                        do {
                            guard let data = rawJSON.data(using: .utf8) else {
                                parseError = iosToolsText("tools.error.invalid_json", "Invalid JSON input.")
                                return
                            }
                            let bundle = try JSONDecoder().decode(AppleToolsetExportBundle.self, from: data)
                            onImport(bundle)
                            dismiss()
                        } catch {
                            parseError = error.localizedDescription
                        }
                    }
                    .disabled(rawJSON.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
    }
}

// MARK: - Create Custom Tool Sheet

private struct IOSCreateCustomToolSheet: View {
    let onCreate: (AppleCustomToolDef, String?) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var displayName = ""
    @State private var description = ""
    @State private var readOnly = true
    @State private var domain = "external"
    @State private var parametersSchemaJSON = "{\n  \"type\": \"object\",\n  \"properties\": {},\n  \"required\": []\n}"
    @State private var driverKind: AppleCustomToolDriverKind = .http
    @State private var httpMethod = "GET"
    @State private var httpURLTemplate = "https://"
    @State private var httpBodyTemplate = ""
    @State private var httpAuthHeader = ""
    @State private var httpAuthPrefix = "Bearer "
    @State private var vaultSecret = ""
    @State private var shellCommandTemplate = ""
    @State private var quickJsScript = "return { ok: true, input: args };"
    @State private var sqliteDbPath = ""
    @State private var sqliteQueryTemplate = "SELECT 1"
    @State private var sqliteParamOrderCSV = ""
    @State private var sqliteMaxRows = 100
    @State private var timeoutSecs = 30
    @State private var validationError: String?

    private let httpMethods = ["GET", "POST", "PUT", "PATCH", "DELETE"]
    private let domains = ["external", "network", "process", "data", "filesystem", "system"]

    var body: some View {
        NavigationStack {
            Form {
                Section(iosToolsText("tools.section.general", "General")) {
                    TextField(iosToolsText("tools.field.identifier", "Identifier (e.g. fetch_weather)"), text: $name)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                    TextField(iosToolsText("tools.field.display_name", "Display Name"), text: $displayName)
                    TextField(iosToolsText("tools.field.description", "Description"), text: $description)
                    Picker(iosToolsText("tools.field.domain", "Domain"), selection: $domain) {
                        ForEach(domains, id: \.self) { item in Text(item).tag(item) }
                    }
                    Toggle(iosToolsText("tools.badge.read_only", "Read-Only"), isOn: $readOnly)
                }

                Section(iosToolsText("tools.section.driver", "Execution Driver")) {
                    Picker(iosToolsText("tools.field.driver", "Driver"), selection: $driverKind) {
                        ForEach(AppleCustomToolDriverKind.allCases) { kind in
                            Text(kind.badgeLabel).tag(kind)
                        }
                    }
                    .pickerStyle(.segmented)

                    switch driverKind {
                    case .http:
                        Picker(iosToolsText("tools.field.http_method", "HTTP Method"), selection: $httpMethod) {
                            ForEach(httpMethods, id: \.self) { m in Text(m).tag(m) }
                        }
                        TextField(iosToolsText("tools.field.url_template", "URL Template"), text: $httpURLTemplate)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField(iosToolsText("tools.field.body_template", "Body Template (optional)"), text: $httpBodyTemplate)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField(iosToolsText("tools.field.auth_header", "Auth Header (optional)"), text: $httpAuthHeader)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField(iosToolsText("tools.field.auth_prefix", "Auth Prefix"), text: $httpAuthPrefix)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        SecureField(iosToolsText("tools.field.vault_secret", "Vault Secret (optional)"), text: $vaultSecret)
                        Stepper(value: $timeoutSecs, in: 1...300) {
                            Text(String(format: iosToolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs))
                        }
                    case .shell:
                        TextField(iosToolsText("tools.field.command_template", "Command Template"), text: $shellCommandTemplate)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        Stepper(value: $timeoutSecs, in: 1...300) {
                            Text(String(format: iosToolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs))
                        }
                    case .quickJs:
                        TextEditor(text: $quickJsScript)
                            .font(.caption.monospaced())
                            .frame(minHeight: 100)
                        Stepper(value: $timeoutSecs, in: 1...120) {
                            Text(String(format: iosToolsText("tools.field.timeout_secs", "Timeout: %d s"), timeoutSecs))
                        }
                    case .sqlite:
                        TextField(iosToolsText("tools.field.db_path", "SQLite Database Path"), text: $sqliteDbPath)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField(iosToolsText("tools.field.query_template", "Read-Only SQL Query"), text: $sqliteQueryTemplate)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        TextField(iosToolsText("tools.field.param_order", "Parameter Order (comma-separated)"), text: $sqliteParamOrderCSV)
                            .autocorrectionDisabled()
                            .textInputAutocapitalization(.never)
                        Stepper(value: $sqliteMaxRows, in: 1...1000, step: 10) {
                            Text(String(format: iosToolsText("tools.field.max_rows", "Max Rows: %d"), sqliteMaxRows))
                        }
                    }
                }

                Section(iosToolsText("tools.field.parameters_schema", "Parameters JSON Schema")) {
                    TextEditor(text: $parametersSchemaJSON)
                        .font(.caption.monospaced())
                        .frame(minHeight: 90)
                }

                if let validationError {
                    Section {
                        Text(validationError)
                            .font(.caption)
                            .foregroundStyle(.red)
                    }
                }
            }
            .navigationTitle(iosToolsText("tools.sheet.new_tool.title", "New Custom Tool"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(iosToolsText("tools.action.cancel", "Cancel")) { dismiss() }
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(iosToolsText("tools.action.create", "Create")) {
                        submit()
                    }
                    .disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
        }
    }

    private func submit() {
        let trimmedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedName.isEmpty else { return }
        let schema: AppleCustomToolJSONValue
        do {
            schema = try AppleCustomToolJSONValue.parse(parametersSchemaJSON)
        } catch {
            validationError = iosToolsText("tools.error.invalid_json", "Invalid JSON input.")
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
        onCreate(tool, secret.isEmpty ? nil : secret)
        dismiss()
    }
}

// MARK: - Dry-Run Test Sheet

private struct IOSTestCustomToolSheet: View {
    let tool: AppleCustomToolDef

    @Environment(\.dismiss) private var dismiss
    @State private var argumentsJSON = "{}"
    @State private var isRunning = false
    @State private var result: AppleCustomToolTestResponse?
    @State private var errorMessage: String?

    var body: some View {
        NavigationStack {
            Form {
                Section(iosToolsText("tools.field.test_arguments", "Arguments (JSON Object)")) {
                    TextEditor(text: $argumentsJSON)
                        .font(.caption.monospaced())
                        .frame(minHeight: 110)
                }

                Section {
                    Button {
                        Task { await runTest() }
                    } label: {
                        if isRunning {
                            ProgressView()
                        } else {
                            Label(iosToolsText("tools.action.run_test", "Run Test"), systemImage: "play.fill")
                        }
                    }
                    .disabled(isRunning)
                }

                if let errorMessage {
                    Section {
                        Text(errorMessage)
                            .font(.footnote)
                            .foregroundStyle(.red)
                    }
                }

                if let result {
                    Section(result.ok
                            ? iosToolsText("tools.test.passed", "Succeeded")
                            : iosToolsText("tools.test.failed", "Failed")) {
                        if !result.display.isEmpty {
                            Text(result.display)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                        }
                        Text(result.formattedOutput)
                            .font(.caption.monospaced())
                            .textSelection(.enabled)
                    }
                }
            }
            .navigationTitle(tool.displayName.isEmpty ? tool.name : tool.displayName)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(iosToolsText("tools.action.close", "Close")) { dismiss() }
                }
            }
        }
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
            errorMessage = iosToolsText("tools.error.invalid_json", "Invalid JSON input.")
            return
        }
        let toolID = tool.id
        do {
            result = try await Task.detached(priority: .userInitiated) {
                let runtime = try IOSApplicationRuntime.requireShared()
                return try runtime.testCustomTool(id: toolID, arguments: parsed)
            }.value
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

// SPDX-License-Identifier: Apache-2.0
import SwiftUI
#if os(macOS)
import AppKit
#else
import UIKit
#endif

func toolsText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if keyed != key { return keyed }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

@MainActor
private enum AppleCustomToolsCache {
    static var directory: AppleToolsetsListResponse?
    static var customTools: [AppleCustomToolDef] = []
    static var hasLoadedOnce = false
}

struct AppleCustomToolsAndToolsetsView: View {
    enum Section: String, CaseIterable, Identifiable {
        case toolsets
        case customTools

        var id: String { rawValue }
    }

    enum ActiveSheet: Identifiable {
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

    @Environment(\.colorScheme) var colorScheme
    @State var selectedSection: Section = .toolsets
    @State var directory: AppleToolsetsListResponse?
    var toolsets: [AppleToolsetDef] { directory?.toolsets ?? [] }
    @State var customTools: [AppleCustomToolDef]
    @State var hasLoadedOnce: Bool
    @State var isLoading = false
    @State var isMutating = false
    @State var errorMessage: String?
    @State var noticeMessage: String?
    @State var activeSheet: ActiveSheet?
    @State var pendingDeleteToolset: AppleToolsetDef?
    @State var pendingDeleteTool: AppleCustomToolDef?

    init() {
        _directory = State(initialValue: AppleCustomToolsCache.directory)
        _customTools = State(initialValue: AppleCustomToolsCache.customTools)
        _hasLoadedOnce = State(initialValue: AppleCustomToolsCache.hasLoadedOnce)
    }

    var body: some View {
        platformContent
            .disabled(isMutating)
            .task { await reloadAll() }
            .sheet(item: $activeSheet) { sheet in
                switch sheet {
                case .createToolset(let original):
                    AppleCreateToolsetSheet(original: original, directory: directory, customTools: customTools) {
                        try await createToolset($0)
                    }
                case .importToolset:
                    AppleImportToolsetSheet { try await importToolset($0) }
                case .createCustomTool:
                    AppleCreateCustomToolSheet { try await createCustomTool($0, secret: $1) }
                case .testCustomTool(let tool):
                    AppleTestCustomToolSheet(tool: tool)
                }
            }
            .confirmationDialog(
                toolsText("tools.delete_toolset.confirm_title", "Delete toolset?"),
                isPresented: Binding(get: { pendingDeleteToolset != nil }, set: { if !$0 { pendingDeleteToolset = nil } }),
                titleVisibility: .visible
            ) {
                if let ts = pendingDeleteToolset {
                    Button(toolsText("tools.action.delete", "Delete"), role: .destructive) {
                        pendingDeleteToolset = nil
                        Task { await deleteToolset(ts) }
                    }
                }
                Button(toolsText("tools.action.cancel", "Cancel"), role: .cancel) { pendingDeleteToolset = nil }
            } message: {
                if let ts = pendingDeleteToolset { Text(ts.name) }
            }
            .confirmationDialog(
                toolsText("tools.delete_tool.confirm_title", "Delete custom tool?"),
                isPresented: Binding(get: { pendingDeleteTool != nil }, set: { if !$0 { pendingDeleteTool = nil } }),
                titleVisibility: .visible
            ) {
                if let tool = pendingDeleteTool {
                    Button(toolsText("tools.action.delete", "Delete"), role: .destructive) {
                        pendingDeleteTool = nil
                        Task { await deleteCustomTool(tool) }
                    }
                }
                Button(toolsText("tools.action.cancel", "Cancel"), role: .cancel) { pendingDeleteTool = nil }
            } message: {
                if let tool = pendingDeleteTool { Text(tool.displayName.isEmpty ? tool.name : tool.displayName) }
            }
    }

    func reloadAll() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let result = try await Task.detached(priority: .userInitiated) {
                let runtime = try AppleToolRuntime.toolRuntime()
                return try (runtime.toolsetDirectory(), runtime.listCustomTools())
            }.value
            directory = result.0
            customTools = result.1
            hasLoadedOnce = true
            AppleCustomToolsCache.directory = result.0
            AppleCustomToolsCache.customTools = result.1
            AppleCustomToolsCache.hasLoadedOnce = true
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func save(_ notice: String?, operation: @escaping @Sendable (AppleToolRuntime) throws -> Void) async throws {
        try await Task.detached(priority: .userInitiated) {
            try operation(AppleToolRuntime.toolRuntime())
        }.value
        noticeMessage = notice
        await reloadAll()
    }

    private func createToolset(_ toolset: AppleToolsetDef) async throws {
        try await save(toolset.id.isEmpty ? toolsText("tools.notice.toolset_created", "Toolset created.") : nil) { runtime in
            if toolset.id.isEmpty { _ = try runtime.createToolset(toolset) }
            else { _ = try runtime.updateToolset(id: toolset.id, toolset: toolset) }
        }
    }

    private func importToolset(_ bundle: AppleToolsetExportBundle) async throws {
        try await save(toolsText("tools.notice.toolset_imported", "Toolset imported.")) { _ = try $0.importToolset(bundle: bundle) }
    }

    private func createCustomTool(_ tool: AppleCustomToolDef, secret: String?) async throws {
        try await save(toolsText("tools.notice.tool_created", "Custom tool created.")) { _ = try $0.createCustomTool(tool, secret: secret) }
    }

    private func change(_ notice: String?, operation: @escaping @Sendable (AppleToolRuntime) throws -> Void) async {
        isMutating = true
        defer { isMutating = false }
        do { try await save(notice, operation: operation) }
        catch { noticeMessage = nil; errorMessage = error.localizedDescription }
    }

    private func deleteToolset(_ toolset: AppleToolsetDef) async {
        await change(toolsText("tools.notice.toolset_deleted", "Toolset deleted.")) { try $0.deleteToolset(id: toolset.id) }
    }

    private func deleteCustomTool(_ tool: AppleCustomToolDef) async {
        await change(toolsText("tools.notice.tool_deleted", "Custom tool deleted.")) { try $0.deleteCustomTool(id: tool.id) }
    }

    func setToolEnabled(_ tool: AppleCustomToolDef, enabled: Bool) async {
        await change(nil) { runtime in
            var updated = tool
            updated.enabled = enabled
            _ = try runtime.updateCustomTool(id: tool.id, tool: updated)
        }
    }

    func exportToolsetToClipboard(_ toolset: AppleToolsetDef) async {
        do {
            let text = try await Task.detached(priority: .userInitiated) {
                try AppleToolRuntime.toolRuntime().exportToolset(id: toolset.id).prettyPrintedJSON()
            }.value
            #if os(macOS)
            NSPasteboard.general.clearContents()
            guard NSPasteboard.general.setString(text, forType: .string) else {
                errorMessage = toolsText("tools.error.clipboard_failed", "Could not copy JSON to clipboard.")
                return
            }
            #else
            UIPasteboard.general.string = text
            #endif
            noticeMessage = toolsText("tools.notice.exported_clipboard", "Toolset JSON copied to clipboard.")
            errorMessage = nil
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

// MARK: - Unified Cross-Platform Layout & Components

extension AppleCustomToolsAndToolsetsView {
    #if os(macOS)
    private static let platformIDPrefix = "mac"
    private var platformSecondaryColor: Color { .secondary }
    private var platformContentColor: Color { .primary }
    private var platformBrandColor: Color { MacDesignColor.brand }
    private var platformIconFill: Color { MacDesignColor.subtleFill }
    private var cardTitleFont: Font { .system(size: 14, weight: .semibold) }
    private var cardBodyFont: Font { .system(size: 12.5) }
    private var cardMonoFont: Font { .system(size: 11.5, design: .monospaced) }
    #else
    private static let platformIDPrefix = "ios"
    private var platformSecondaryColor: Color { DesignTokens.secondaryContentColor }
    private var platformContentColor: Color { DesignTokens.contentColor }
    private var platformBrandColor: Color { DesignTokens.actionColor }
    private var platformIconFill: Color { DesignTokens.rowFillColor }
    private var cardTitleFont: Font { .body.weight(.semibold) }
    private var cardBodyFont: Font { .footnote }
    private var cardMonoFont: Font { .caption.monospaced() }
    #endif

    @ViewBuilder
    var platformContent: some View {
        #if os(macOS)
        VStack(spacing: 0) {
            topActionBar
            Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 1)
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 14) { bannersAndMainContent }
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                    .padding(.vertical, MacDesignTokens.Spacing.xl)
                    .frame(maxWidth: MacDesignTokens.Layout.contentWidth)
                    .frame(maxWidth: .infinity)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MacPageBackground())
        #else
        VStack(alignment: .leading, spacing: 14) {
            topActionBar
            bannersAndMainContent
        }
        #endif
    }

    @ViewBuilder
    private var bannersAndMainContent: some View {
        if let errorMessage { statusBanner(message: errorMessage, isError: true) { self.errorMessage = nil } }
        if let noticeMessage { statusBanner(message: noticeMessage, isError: false) { self.noticeMessage = nil } }
        if !hasLoadedOnce && directory == nil && customTools.isEmpty {
            HStack(spacing: 10) {
                ProgressView()
                    #if os(macOS)
                    .controlSize(.small)
                    #endif
                Text(toolsText("tools.loading", "Loading tools and toolsets…"))
                    .font(cardBodyFont)
                    .foregroundStyle(platformSecondaryColor)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.vertical, 20)
        } else {
            switch selectedSection {
            case .toolsets: toolsetsContent
            case .customTools: customToolsContent
            }
        }
    }

    private var sectionPills: some View {
        HStack(spacing: 6) {
            sectionPill(
                title: "\(toolsText("tools.section.toolsets", "Toolsets")) (\(toolsets.count))",
                symbol: "square.stack.3d.up",
                isSelected: selectedSection == .toolsets,
                accessibilityID: "\(Self.platformIDPrefix).tools.section.toolsets"
            ) { selectedSection = .toolsets }
            sectionPill(
                title: "\(toolsText("tools.section.custom_tools", "Custom Tools")) (\(customTools.count))",
                symbol: "wrench.and.screwdriver",
                isSelected: selectedSection == .customTools,
                accessibilityID: "\(Self.platformIDPrefix).tools.section.custom_tools"
            ) { selectedSection = .customTools }
        }
    }

    private var refreshButton: some View {
        Button { Task { await reloadAll() } } label: {
            Image(systemName: "arrow.clockwise")
                #if os(iOS)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.82) : DesignTokens.primaryColor)
                .frame(width: 34, height: 34)
                .background(DesignTokens.rowFillColor, in: Circle())
                #endif
        }
        #if os(macOS)
        .macToolbarIcon()
        .help(toolsText("tools.action.refresh", "Refresh"))
        #else
        .buttonStyle(.plain)
        #endif
        .accessibilityLabel(toolsText("tools.action.refresh", "Refresh"))
    }

    private func primaryActionButton(title: String, accessibilityID: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Label(title, systemImage: "plus")
                #if os(iOS)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(colorScheme == .dark ? Color.black : Color.white)
                .frame(maxWidth: .infinity, minHeight: 36)
                .background(colorScheme == .dark ? Color.white : Color.black, in: Capsule())
                #endif
        }
        #if os(macOS)
        .buttonStyle(.nolaProminent)
        #else
        .buttonStyle(.plain)
        #endif
        .accessibilityIdentifier(accessibilityID)
    }

    private var importToolsetButton: some View {
        Button { activeSheet = .importToolset } label: {
            Label(toolsText("tools.action.import_json", "Import JSON"), systemImage: "square.and.arrow.down")
                #if os(iOS)
                .font(.subheadline.weight(.medium))
                #endif
        }
        #if os(macOS)
        .buttonStyle(MacActionButtonStyle())
        #else
        .buttonStyle(.bordered)
        #endif
        .accessibilityIdentifier("\(Self.platformIDPrefix).tools.import_toolset")
    }

    @ViewBuilder
    private var topActionBar: some View {
        #if os(macOS)
        HStack(spacing: 10) {
            sectionPills
            Spacer(minLength: 8)
            if selectedSection == .toolsets {
                importToolsetButton
                primaryActionButton(title: toolsText("tools.action.new_toolset", "New Toolset"), accessibilityID: "mac.tools.new_toolset") {
                    activeSheet = .createToolset(nil)
                }
            } else {
                primaryActionButton(title: toolsText("tools.action.new_tool", "New Custom Tool"), accessibilityID: "mac.tools.new_custom_tool") {
                    activeSheet = .createCustomTool
                }
            }
            refreshButton
        }
        .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
        .padding(.vertical, 10)
        .background(MacDesignColor.canvas)
        #else
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                sectionPills
                Spacer(minLength: 0)
                refreshButton
            }
            HStack(spacing: 10) {
                if selectedSection == .toolsets {
                    primaryActionButton(title: toolsText("tools.action.new_toolset", "New Toolset"), accessibilityID: "ios.tools.new_toolset") {
                        activeSheet = .createToolset(nil)
                    }
                    importToolsetButton
                } else {
                    primaryActionButton(title: toolsText("tools.action.new_tool", "New Custom Tool"), accessibilityID: "ios.tools.new_custom_tool") {
                        activeSheet = .createCustomTool
                    }
                }
            }
        }
        #endif
    }

    private func sectionPill(
        title: String,
        symbol: String,
        isSelected: Bool,
        accessibilityID: String,
        action: @escaping () -> Void
    ) -> some View {
        #if os(macOS)
        let fg: Color = isSelected ? (colorScheme == .dark ? .white : .primary) : (colorScheme == .dark ? .white.opacity(0.62) : .secondary)
        let bg: Color = isSelected ? (colorScheme == .dark ? .white.opacity(0.14) : .black.opacity(0.08)) : .clear
        let font: Font = .system(size: 12.5, weight: isSelected ? .semibold : .medium)
        let (hPad, vPad): (CGFloat, CGFloat) = (11, 6)
        #else
        let fg: Color = isSelected ? .white : (colorScheme == .dark ? .white.opacity(0.68) : DesignTokens.secondaryContentColor)
        let bg: Color = isSelected ? (colorScheme == .dark ? .white.opacity(0.20) : DesignTokens.primaryColor) : DesignTokens.rowFillColor
        let font: Font = .caption.weight(isSelected ? .semibold : .medium)
        let (hPad, vPad): (CGFloat, CGFloat) = (12, 8)
        #endif
        return Button(action: action) {
            Label(title, systemImage: symbol)
                .font(font)
                .foregroundStyle(fg)
                .padding(.horizontal, hPad)
                .padding(.vertical, vPad)
                .background(bg, in: Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier(accessibilityID)
    }

    private func cardIcon(_ symbol: String) -> some View {
        Image(systemName: symbol)
            #if os(macOS)
            .font(.system(size: 15, weight: .semibold))
            .frame(width: 28, height: 28)
            #else
            .font(.subheadline.weight(.semibold))
            .frame(width: 30, height: 30)
            #endif
            .foregroundStyle(platformBrandColor)
            .background(platformIconFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
    }

    @ViewBuilder
    private var toolsetsContent: some View {
        if toolsets.isEmpty {
            emptyStateCard(
                symbol: "square.stack.3d.up",
                title: toolsText("tools.empty.toolsets.title", "No Toolsets Yet"),
                subtitle: toolsText("tools.empty.toolsets.subtitle", "Bundle built-in tools, MCP servers, and custom tools into reusable toolsets.")
            )
        } else {
            ForEach(toolsets) { toolsetCard($0) }
        }
    }

    private func duplicateToolset(_ toolset: AppleToolsetDef) {
        var copy = toolset
        copy.name = toolset.localizedName + " · " + String(localized: "tools.ui.duplicate")
        copy.description = toolset.localizedDescription
        copy.id = ""
        copy.builtinPreset = false
        copy.createdAtMs = 0
        activeSheet = .createToolset(copy)
    }

    @ViewBuilder
    private func toolsetBadges(_ toolset: AppleToolsetDef) -> some View {
        if toolset.builtinPreset { badgePill(toolsText("tools.badge.preset", "Built-in Preset"), tint: .blue) }
        badgePill(
            toolset.activationMode == .alwaysActive
                ? toolsText("tools.activation.always_active", "Always Active")
                : toolsText("tools.activation.on_demand", "On Demand"),
            tint: toolset.activationMode == .alwaysActive ? .purple : .teal
        )
        if toolset.readOnlyOnly { badgePill(toolsText("tools.badge.read_only", "Read-Only"), tint: .orange) }
    }

    private func toolsetCountsRow(_ toolset: AppleToolsetDef) -> some View {
        HStack(spacing: 12) {
            Label(String(format: toolsText("tools.count.builtin", "%d built-in"), toolset.builtinTools.count), systemImage: "hammer")
            Label(String(format: toolsText("tools.count.custom", "%d custom"), toolset.customToolIds.count), systemImage: "wrench")
            Label(String(format: toolsText("tools.count.mcp", "%d MCP"), toolset.mcpServers.count), systemImage: "puzzlepiece.extension")
        }
        .font(cardMonoFont)
        .foregroundStyle(platformSecondaryColor)
    }

    private func toolsetCard(_ toolset: AppleToolsetDef) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                cardIcon(toolset.builtinPreset ? "sparkles" : "square.stack.3d.up")

                VStack(alignment: .leading, spacing: 4) {
                    #if os(macOS)
                    HStack(spacing: 6) {
                        Text(toolset.localizedName).font(cardTitleFont).foregroundStyle(platformContentColor)
                        toolsetBadges(toolset)
                    }
                    #else
                    Text(toolset.localizedName).font(cardTitleFont).foregroundStyle(platformContentColor)
                    IOSBadgeFlowLayout { toolsetBadges(toolset) }
                    #endif
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                toolsetActions(toolset)
            }

            if !toolset.localizedDescription.isEmpty {
                Text(toolset.localizedDescription)
                    .font(cardBodyFont)
                    .foregroundStyle(platformSecondaryColor)
                    .fixedSize(horizontal: false, vertical: true)
            }
            toolsetCountsRow(toolset)
        }
        .padding(14)
        .modifier(AppleToolsCardSurfaceModifier(colorScheme: colorScheme))
    }

    @ViewBuilder
    private func toolsetActions(_ toolset: AppleToolsetDef) -> some View {
        #if os(macOS)
        HStack(spacing: 6) {
            Menu {
                if !toolset.builtinPreset { Button("tools.ui.edit") { activeSheet = .createToolset(toolset) } }
                Button("tools.ui.duplicate") { duplicateToolset(toolset) }
            } label: {
                Image(systemName: "ellipsis.circle").frame(minWidth: 28, minHeight: 28)
            }
            .accessibilityLabel(String(localized: "tools.ui.sets"))

            Button { Task { await exportToolsetToClipboard(toolset) } } label: {
                Label(toolsText("tools.action.export_json", "Export JSON"), systemImage: "doc.on.doc")
                    .font(.system(size: 12, weight: .medium))
            }
            .buttonStyle(MacActionButtonStyle()).controlSize(.small)

            if !toolset.builtinPreset {
                Button(role: .destructive) { pendingDeleteToolset = toolset } label: { Image(systemName: "trash") }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                    .help(toolsText("tools.action.delete", "Delete"))
                    .accessibilityLabel(toolsText("tools.action.delete", "Delete"))
            }
        }
        #else
        Menu {
            if !toolset.builtinPreset { Button("tools.ui.edit") { activeSheet = .createToolset(toolset) } }
            Button("tools.ui.duplicate") { duplicateToolset(toolset) }
            Button { Task { await exportToolsetToClipboard(toolset) } } label: {
                Label(toolsText("tools.action.export_json", "Export JSON"), systemImage: "doc.on.doc")
            }
            if !toolset.builtinPreset {
                Divider()
                Button(role: .destructive) { pendingDeleteToolset = toolset } label: {
                    Label(toolsText("tools.action.delete", "Delete"), systemImage: "trash")
                }
            }
        } label: {
            Image(systemName: "ellipsis")
                .foregroundStyle(platformSecondaryColor)
                .frame(width: 44, height: 44)
                .contentShape(Rectangle())
        }
        .accessibilityLabel(toolset.localizedName + " · " + String(localized: "tools.ui.sets"))
        #endif
    }

    @ViewBuilder
    private var customToolsContent: some View {
        if customTools.isEmpty {
            emptyStateCard(
                symbol: "wrench.and.screwdriver",
                title: toolsText("tools.empty.custom_tools.title", "No Custom Tools Yet"),
                subtitle: toolsText("tools.empty.custom_tools.subtitle", "Create HTTP, Shell, QuickJS, or SQLite tools backed by Nola's sandbox and Vault.")
            )
        } else {
            ForEach(customTools) { customToolCard($0) }
        }
    }

    @ViewBuilder
    private func customToolBadges(_ tool: AppleCustomToolDef) -> some View {
        badgePill(tool.driver.kind.badgeLabel, tint: driverTint(tool.driver.kind))
        if tool.readOnly { badgePill(toolsText("tools.badge.read_only", "Read-Only"), tint: .orange) }
        if tool.hasSecret { badgePill(toolsText("tools.badge.vault_secret", "Vault Secret"), tint: .green) }
    }

    private func customToolCard(_ tool: AppleCustomToolDef) -> some View {
        let enabledBinding = Binding(
            get: { tool.enabled },
            set: { newValue in Task { await setToolEnabled(tool, enabled: newValue) } }
        )
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 10) {
                cardIcon(tool.driver.kind.systemImage)

                VStack(alignment: .leading, spacing: 3) {
                    #if os(macOS)
                    HStack(spacing: 6) {
                        Text(tool.displayName.isEmpty ? tool.name : tool.displayName).font(cardTitleFont)
                        Text(tool.name).font(cardMonoFont).foregroundStyle(platformSecondaryColor)
                        customToolBadges(tool)
                    }
                    #else
                    Text(tool.displayName.isEmpty ? tool.name : tool.displayName)
                        .font(cardTitleFont).foregroundStyle(platformContentColor)
                    Text(tool.name).font(cardMonoFont).foregroundStyle(platformSecondaryColor)
                    #endif
                }
                .frame(maxWidth: .infinity, alignment: .leading)

                HStack(spacing: 8) {
                    Toggle("", isOn: enabledBinding)
                        .labelsHidden()
                        #if os(macOS)
                        .toggleStyle(.macSwitchControl)
                        .controlSize(.small)
                        #endif
                    #if os(macOS)
                    customToolActionButtons(tool)
                    #endif
                }
            }

            #if os(iOS)
            IOSBadgeFlowLayout { customToolBadges(tool) }
            #endif

            if !tool.description.isEmpty {
                Text(tool.description)
                    .font(cardBodyFont)
                    .foregroundStyle(platformSecondaryColor)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !tool.driver.summaryLine.isEmpty {
                Text(tool.driver.summaryLine)
                    .font(cardMonoFont)
                    .foregroundStyle(platformSecondaryColor)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }

            #if os(iOS)
            HStack(spacing: 10) {
                customToolActionButtons(tool)
                Spacer(minLength: 0)
            }
            #endif
        }
        .padding(14)
        .modifier(AppleToolsCardSurfaceModifier(colorScheme: colorScheme))
    }

    @ViewBuilder
    private func customToolActionButtons(_ tool: AppleCustomToolDef) -> some View {
        Button { activeSheet = .testCustomTool(tool) } label: {
            Label(toolsText("tools.action.test", "Test"), systemImage: "play.fill")
                .font(.caption.weight(.medium))
        }
        #if os(macOS)
        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
        #else
        .buttonStyle(.bordered).controlSize(.small)
        #endif

        Button(role: .destructive) { pendingDeleteTool = tool } label: {
            #if os(macOS)
            Image(systemName: "trash")
            #else
            Label(toolsText("tools.action.delete", "Delete"), systemImage: "trash")
                .font(.caption.weight(.medium))
            #endif
        }
        #if os(macOS)
        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
        #else
        .buttonStyle(.bordered).controlSize(.small)
        #endif
        #if os(macOS)
        .help(toolsText("tools.action.delete", "Delete"))
        .accessibilityLabel(toolsText("tools.action.delete", "Delete"))
        #endif
    }

    private func badgePill(_ text: String, tint: Color) -> some View {
        Text(text)
            .font(.caption2.weight(.medium))
            .padding(.horizontal, 8)
            .padding(.vertical, 2.5)
            .foregroundStyle(colorScheme == .dark ? tint.opacity(0.95) : tint)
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
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: symbol)
                .font(cardTitleFont)
                .foregroundStyle(platformContentColor)
            Text(subtitle)
                .font(cardBodyFont)
                .foregroundStyle(platformSecondaryColor)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(16)
        .modifier(AppleToolsCardSurfaceModifier(colorScheme: colorScheme))
    }

    private func statusBanner(message: String, isError: Bool, dismiss: @escaping () -> Void) -> some View {
        let tint: Color = isError ? .red : .green
        return HStack(spacing: 10) {
            Image(systemName: isError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                .foregroundStyle(tint)
            Text(message)
                .font(cardBodyFont)
                .foregroundStyle(platformContentColor)
                #if os(macOS)
                .textSelection(.enabled)
                #endif
            Spacer(minLength: 0)
            Button(action: dismiss) {
                Image(systemName: "xmark")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.7) : platformSecondaryColor)
            }
            .buttonStyle(.plain)
        }
        .padding(12)
        .background(
            RoundedRectangle(cornerRadius: 10, style: .continuous)
                .fill(tint.opacity(colorScheme == .dark ? 0.19 : 0.10))
                .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(tint.opacity(0.32), lineWidth: 1))
        )
    }
}

private struct AppleToolsCardSurfaceModifier: ViewModifier {
    let colorScheme: ColorScheme

    func body(content: Content) -> some View {
        #if os(macOS)
        content
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(NolaSurfaceBackground(fill: MacDesignColor.subtleFill, border: MacDesignColor.borderSubtle, cornerRadius: 12))
        #else
        content
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(DesignTokens.cardBackgroundColor, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75))
        #endif
    }
}

// SPDX-License-Identifier: Apache-2.0
import SwiftUI

extension AppleCustomToolsAndToolsetsView {
    var platformContent: some View {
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
                            Text(toolsText("tools.loading", "Loading tools and toolsets…"))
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
    }

    private var topActionBar: some View {
        HStack(spacing: 10) {
            HStack(spacing: 6) {
                sectionPill(
                    title: "\(toolsText("tools.section.toolsets", "Toolsets")) (\(toolsets.count))",
                    symbol: "square.stack.3d.up",
                    isSelected: selectedSection == .toolsets,
                    accessibilityID: "mac.tools.section.toolsets"
                ) {
                    selectedSection = .toolsets
                }
                sectionPill(
                    title: "\(toolsText("tools.section.custom_tools", "Custom Tools")) (\(customTools.count))",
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
                    Label(toolsText("tools.action.import_json", "Import JSON"), systemImage: "square.and.arrow.down")
                }
                .accessibilityIdentifier("mac.tools.import_toolset")

                Button {
                    activeSheet = .createToolset(nil)
                } label: {
                    Label(toolsText("tools.action.new_toolset", "New Toolset"), systemImage: "plus")
                }
                .buttonStyle(.nolaProminent)
                .accessibilityIdentifier("mac.tools.new_toolset")
            } else {
                Button {
                    activeSheet = .createCustomTool
                } label: {
                    Label(toolsText("tools.action.new_tool", "New Custom Tool"), systemImage: "plus")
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
            .help(toolsText("tools.action.refresh", "Refresh"))
            .accessibilityLabel(toolsText("tools.action.refresh", "Refresh"))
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
                title: toolsText("tools.empty.toolsets.title", "No Toolsets Yet"),
                subtitle: toolsText("tools.empty.toolsets.subtitle", "Bundle built-in tools, MCP servers, and custom tools into reusable toolsets.")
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
                                toolsText("tools.badge.preset", "Built-in Preset"),
                                tint: .blue
                            )
                        }
                        badgePill(
                            toolset.activationMode == .alwaysActive
                                ? toolsText("tools.activation.always_active", "Always Active")
                                : toolsText("tools.activation.on_demand", "On Demand"),
                            tint: toolset.activationMode == .alwaysActive ? .purple : .teal
                        )
                        if toolset.readOnlyOnly {
                            badgePill(
                                toolsText("tools.badge.read_only", "Read-Only"),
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
                            String(format: toolsText("tools.count.builtin", "%d built-in"), toolset.builtinTools.count),
                            systemImage: "hammer"
                        )
                        Label(
                            String(format: toolsText("tools.count.custom", "%d custom"), toolset.customToolIds.count),
                            systemImage: "wrench"
                        )
                        Label(
                            String(format: toolsText("tools.count.mcp", "%d MCP"), toolset.mcpServers.count),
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
                        Label(toolsText("tools.action.export_json", "Export JSON"), systemImage: "doc.on.doc")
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
                        .help(toolsText("tools.action.delete", "Delete"))
                        .accessibilityLabel(toolsText("tools.action.delete", "Delete"))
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
                title: toolsText("tools.empty.custom_tools.title", "No Custom Tools Yet"),
                subtitle: toolsText("tools.empty.custom_tools.subtitle", "Create HTTP, Shell, QuickJS, or SQLite tools backed by Nola's sandbox and Vault.")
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
                            badgePill(toolsText("tools.badge.read_only", "Read-Only"), tint: .orange)
                        }
                        if tool.hasSecret {
                            badgePill(toolsText("tools.badge.vault_secret", "Vault Secret"), tint: .green)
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
                        Label(toolsText("tools.action.test", "Test"), systemImage: "play.fill")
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
                    .help(toolsText("tools.action.delete", "Delete"))
                    .accessibilityLabel(toolsText("tools.action.delete", "Delete"))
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
}

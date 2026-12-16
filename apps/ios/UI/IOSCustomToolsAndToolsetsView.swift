// SPDX-License-Identifier: Apache-2.0
import SwiftUI

extension AppleCustomToolsAndToolsetsView {
    var platformContent: some View {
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
                    Text(toolsText("tools.loading", "Loading tools and toolsets…"))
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
    }

    private var sectionHeaderBar: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                sectionPill(
                    title: "\(toolsText("tools.section.toolsets", "Toolsets")) (\(toolsets.count))",
                    symbol: "square.stack.3d.up",
                    isSelected: selectedSection == .toolsets,
                    id: "ios.tools.section.toolsets"
                ) {
                    selectedSection = .toolsets
                }

                sectionPill(
                    title: "\(toolsText("tools.section.custom_tools", "Custom Tools")) (\(customTools.count))",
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
                .accessibilityLabel(toolsText("tools.action.refresh", "Refresh"))
            }

            HStack(spacing: 10) {
                if selectedSection == .toolsets {
                    Button {
                        activeSheet = .createToolset(nil)
                    } label: {
                        Label(toolsText("tools.action.new_toolset", "New Toolset"), systemImage: "plus")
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
                        Label(toolsText("tools.action.import_json", "Import JSON"), systemImage: "square.and.arrow.down")
                            .font(.subheadline.weight(.medium))
                    }
                    .buttonStyle(.bordered)
                    .accessibilityIdentifier("ios.tools.import_toolset")
                } else {
                    Button {
                        activeSheet = .createCustomTool
                    } label: {
                        Label(toolsText("tools.action.new_tool", "New Custom Tool"), systemImage: "plus")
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
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.actionColor)
                    .frame(width: 30, height: 30)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))

                VStack(alignment: .leading, spacing: 4) {
                    Text(toolset.localizedName)
                        .font(.body.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)

                    IOSBadgeFlowLayout {
                        if toolset.builtinPreset {
                            badgePill(toolsText("tools.badge.preset", "Built-in Preset"), tint: .blue)
                        }
                        badgePill(
                            toolset.activationMode == .alwaysActive
                                ? toolsText("tools.activation.always_active", "Always Active")
                                : toolsText("tools.activation.on_demand", "On Demand"),
                            tint: toolset.activationMode == .alwaysActive ? .purple : .teal
                        )
                        if toolset.readOnlyOnly {
                            badgePill(toolsText("tools.badge.read_only", "Read-Only"), tint: .orange)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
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
                        Label(toolsText("tools.action.export_json", "Export JSON"), systemImage: "doc.on.doc")
                    }
                    if !toolset.builtinPreset {
                        Divider()
                        Button(role: .destructive) {
                            pendingDeleteToolset = toolset
                        } label: {
                            Label(toolsText("tools.action.delete", "Delete"), systemImage: "trash")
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

            IOSBadgeFlowLayout {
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
                    Label(toolsText("tools.action.test", "Test"), systemImage: "play.fill")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)

                Button(role: .destructive) {
                    pendingDeleteTool = tool
                } label: {
                    Label(toolsText("tools.action.delete", "Delete"), systemImage: "trash")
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
}

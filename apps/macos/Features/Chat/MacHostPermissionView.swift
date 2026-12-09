// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents and resolves one explicit macOS host-tool permission request.

import SwiftUI

struct MacHostPermissionCard: View {
    let request: MacRemotePermissionRequest
    let allowOnce: () -> Void
    let allowConversation: () -> Void
    var allowAlways: (() -> Void)? = nil
    let deny: () -> Void
    let isResolving: Bool
    let provideInstruction: @MainActor (String) async throws -> Void
    var availableHeight: CGFloat? = nil
    var queueCount: Int = 1
    @State private var actionHeight: CGFloat = 48
    @State private var showsDetails = false
    @State private var showsInstruction = false
    @State private var copiedTarget = false
    @State private var instructionComposer = MacPermissionInstructionComposer()
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var requestedFolder: URL? {
        MacWorkspacePermissionPromptPolicy.requestedFolderURL(
            toolName: request.toolName,
            arguments: request.arguments,
            isAuthorized: { url in
                MacSecurityScopedBookmarkStore.shared.isAuthorizedWorkspace(url, conversationID: request.sessionID)
            }
        )
    }


    private var isHighRisk: Bool {
        let tool = request.toolName.lowercased()
        let reason = request.reason.lowercased()
        return tool == "delete_file"
            || tool == "messaging_manage"
            || reason.contains("sensitive")
            || reason.contains("credential")
            || reason.contains("secret")
            || reason.contains(".env")
            || reason.contains("outbound")
    }

    private var primaryTargetPreview: (prefix: String, value: String)? {
        guard let data = request.arguments.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        if let cmd = obj["command"] as? String, !cmd.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return ("$", cmd.trimmingCharacters(in: .whitespacesAndNewlines))
        }
        for key in ["path", "file_path", "target_path", "destination", "source", "url", "endpoint"] {
            if let v = obj[key] as? String, !v.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                return (isHighRisk ? "!" : "→", v.trimmingCharacters(in: .whitespacesAndNewlines))
            }
        }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let availableHeight {
                ScrollView {
                    requestContent
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxHeight: max(32, availableHeight - actionHeight - 44))
                .scrollBounceBehavior(.basedOnSize)
                .accessibilityIdentifier("chat.permission.details-scroll")
            } else {
                requestContent
            }
            if !request.canApprove {
                Text(String(localized: "host.permission.review_missing", table: "Chat")).foregroundStyle(.secondary)
            }
            VStack(spacing: 8) {
                permissionActions
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self) { $0.size.height } action: { actionHeight = $0 }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.permission.actions")
            .disabled(isResolving || instructionComposer.isSending)
        }
        .padding(MacDesignTokens.Spacing.lg)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(
                    isHighRisk
                        ? MacDesignColor.danger.opacity(0.36)
                        : MacDesignColor.glassRim,
                    lineWidth: 1
                )
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(
            String(
                format: String(localized: "Permission required for %@"),
                displayName
            )
        )
    }

    private var displayName: String {
        MacToolPresentationPolicy.displayTitle(for: request.toolName, arguments: request.arguments,
            mcpDescriptorData: request.mcpDescriptorData)
    }

    private var attributionLabel: String? {
        if let subagent = request.subagentName?.trimmingCharacters(in: .whitespacesAndNewlines), !subagent.isEmpty {
            return subagent
        }
        if let taskID = request.taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty {
            return String(format: String(localized: "Task %@", table: "Chat"), String(taskID.prefix(12)))
        }
        return nil
    }

    private var requestContent: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: isHighRisk ? "exclamationmark.triangle.fill" : "checkmark.shield.fill")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(isHighRisk ? MacDesignColor.danger : MacDesignColor.warning)
                    .frame(width: 28, height: 28)
                    .background(
                        (isHighRisk ? MacDesignColor.danger : MacDesignColor.warning).opacity(0.12),
                        in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                    )
                    .accessibilityHidden(true)
                HStack(spacing: 8) {
                    Text(displayName)
                    .font(.system(size: 14, weight: .semibold))
                    .lineLimit(2)

                    if isHighRisk {
                        Text(String(localized: "High Risk", table: "Permissions"))
                            .font(.system(size: 10.5, weight: .semibold))
                            .foregroundStyle(MacDesignColor.danger)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.danger.opacity(0.12), in: Capsule())
                    }

                    Text(request.hostID == "local"
                         ? String(localized: "This Mac") : String(localized: "Nola Server"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(.secondary)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(MacDesignColor.subtleFill, in: Capsule())

                    if queueCount > 1 {
                        Text("1 / \(queueCount)")
                            .font(.system(size: 11, weight: .medium).monospacedDigit())
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.subtleFill, in: Capsule())
                    }

                    if let attributionLabel {
                        Label(attributionLabel, systemImage: "arrow.triangle.branch")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.subtleFill, in: Capsule())
                            .accessibilityIdentifier("chat.permission.attribution")
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 8)
                if request.safeReviewText == nil, !request.arguments.isEmpty {
                    Button {
                        withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.disclosureAnimation) {
                            showsDetails.toggle()
                        }
                    } label: {
                        Label(
                            String(localized: "Details"),
                            systemImage: showsDetails ? "chevron.up" : "chevron.down"
                        )
                        .font(.system(size: 12, weight: .medium))
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
            }

            if let review = request.safeReviewText {
                if !review.isEmpty {
                    Text(review).font(.callout).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                }
            } else if let folder = requestedFolder {
                Label(folder.path, systemImage: "folder")
                    .font(.system(size: 12, design: .monospaced))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.permission.folder.path")
                Text(String(localized: "Authorize this exact folder. This does not approve file modifications."))
                    .font(.caption).foregroundStyle(.secondary)
            } else if let preview = primaryTargetPreview {
                ZStack(alignment: .topTrailing) {
                    ScrollView {
                        HStack(alignment: .top, spacing: 8) {
                            Text(preview.prefix)
                                .font(.system(size: 12, weight: .medium, design: .monospaced))
                                .foregroundStyle(isHighRisk ? MacDesignColor.danger : .secondary)
                            Text(preview.value)
                                .font(.system(size: 12.5, design: .monospaced))
                                .foregroundStyle(.primary)
                                .textSelection(.enabled)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                        }
                        .padding(.trailing, 28)
                    }
                    .frame(maxHeight: 132)
                    .scrollBounceBehavior(.basedOnSize)

                    Button {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(preview.value, forType: .string)
                        copiedTarget = true
                        Task { @MainActor in
                            try? await Task.sleep(for: .seconds(1.5))
                            copiedTarget = false
                        }
                    } label: {
                        Image(systemName: copiedTarget ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(copiedTarget ? MacDesignColor.success : .secondary)
                            .frame(width: 22, height: 22)
                            .background(MacDesignColor.panel.opacity(0.85), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .help(String(localized: "Copy"))
                }
                .padding(.horizontal, 11)
                .padding(.vertical, 8)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .strokeBorder(
                            isHighRisk ? MacDesignColor.danger.opacity(0.24) : MacDesignColor.borderSubtle,
                            lineWidth: 0.75
                        )
                }
            }
            if !request.reason.isEmpty {
                Text(MacPermissionReasonLocalizer.localized(request.reason, fallbackTool: displayName))
                    .font(.system(size: 13)).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !request.permissionInstructions.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(String(localized: "Guidance recorded. Explicit approval is still required.", table: "Chat"))
                        .font(.caption).foregroundStyle(.secondary)
                    ForEach(Array(request.permissionInstructions.enumerated()), id: \.offset) { _, record in
                        Text(record.instruction).font(.caption).textSelection(.enabled)
                    }
                }
            }
            if showsDetails, request.safeReviewText == nil, !request.arguments.isEmpty {
                Text(MacPermissionArgumentPresentation.readable(request.arguments))
                    .font(.system(size: 12, design: .monospaced))
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .padding(10)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(MacDesignColor.borderSubtle, lineWidth: 0.75)
                    }
                    .macDisclosureTransition(reduceMotion: reduceMotion)
            }

            if request.allowsIntervention {
                DisclosureGroup(isExpanded: $showsInstruction) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(String(localized: "Guidance does not approve this operation or change its arguments.", table: "Chat"))
                            .font(.caption).foregroundStyle(.secondary)
                        TextField(String(localized: "Add guidance", table: "Chat"), text: $instructionComposer.text, axis: .vertical)
                            .lineLimit(2...5)
                            .textFieldStyle(.roundedBorder)
                            .accessibilityIdentifier("chat.permission.guidance.input")
                            .disabled(instructionComposer.isSending || isResolving)
                        if let error = instructionComposer.error ?? instructionComposer.validationError(request: request) {
                            Text(error).font(.caption).foregroundStyle(.red)
                        }
                        Button(String(localized: "Send guidance", table: "Chat")) {
                            Task { await instructionComposer.submit(request: request, send: provideInstruction) }
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .accessibilityIdentifier("chat.permission.guidance.send")
                        .disabled(isResolving || !instructionComposer.canSubmit(request: request))
                    }
                    .padding(.top, 6)
                } label: {
                    Label(String(localized: "Add guidance", table: "Chat"), systemImage: "text.bubble")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(.secondary)
                }
                .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "chat.permission.guidance.open", isPlain: true))
            }
        }
    }

    private var alwaysAllowTitle: String {
        if let prefix = request.suggestedPrefix?.trimmingCharacters(in: .whitespacesAndNewlines),
           !prefix.isEmpty {
            return String(format: String(localized: "Always Allow \"%@\"", table: "Permissions"), prefix)
        }
        return String(localized: "Always Allow", table: "Permissions")
    }

    @ViewBuilder
    private var permissionActions: some View {
        if isResolving {
            HStack(spacing: 8) {
                ProgressView()
                    .controlSize(.small)
                    .accessibilityIdentifier("chat.permission.resolving")
                Spacer(minLength: 0)
            }
        }
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 8) {
                denyButton
                Spacer(minLength: 8)
                approvalButtons
            }
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    denyButton
                    Spacer(minLength: 8)
                    primaryApproveButton
                }
                if requestedFolder == nil, request.allowConversation {
                    HStack(spacing: 8) {
                        if let allowAlways {
                            permissionActionPill(
                                title: alwaysAllowTitle,
                                symbol: "checkmark.seal",
                                isPrimary: false,
                                isDestructive: false,
                                action: allowAlways
                            )
                            .accessibilityIdentifier("chat.permission.allow-always")
                        }
                        permissionActionPill(
                            title: String(localized: "Allow in Conversation"),
                            symbol: "checkmark.shield",
                            isPrimary: false,
                            isDestructive: false,
                            action: allowConversation
                        )
                        .help(String(localized: "Remembering this approval applies only to the requested operation and resource in this conversation.", table: "Chat"))
                    }
                }
            }
        }
    }

    private var denyButton: some View {
        permissionActionPill(
            title: String(localized: "Deny"),
            symbol: "xmark",
            isPrimary: false,
            isDestructive: true,
            action: deny
        )
        .accessibilityIdentifier("chat.permission.deny")
    }

    @ViewBuilder
    private var primaryApproveButton: some View {
        if requestedFolder != nil, request.allowConversation {
            permissionActionPill(
                title: String(localized: "Allow in Conversation"),
                symbol: "checkmark.shield.fill",
                isPrimary: true,
                isDestructive: false,
                action: allowConversation
            )
        } else {
            permissionActionPill(
                title: String(localized: "Allow Once"),
                symbol: "checkmark",
                isPrimary: true,
                isDestructive: false,
                action: allowOnce
            )
            .accessibilityIdentifier("chat.permission.allow-once")
        }
    }

    @ViewBuilder
    private var approvalButtons: some View {
        if requestedFolder == nil, request.allowConversation {
            if let allowAlways {
                permissionActionPill(
                    title: alwaysAllowTitle,
                    symbol: "checkmark.seal",
                    isPrimary: false,
                    isDestructive: false,
                    action: allowAlways
                )
                .accessibilityIdentifier("chat.permission.allow-always")
            }
            permissionActionPill(
                title: String(localized: "Allow in Conversation"),
                symbol: "checkmark.shield",
                isPrimary: false,
                isDestructive: false,
                action: allowConversation
            )
            .help(String(localized: "Remembering this approval applies only to the requested operation and resource in this conversation.", table: "Chat"))
        }
        primaryApproveButton
    }

    private func permissionActionPill(
        title: String,
        symbol: String,
        isPrimary: Bool,
        isDestructive: Bool,
        action: @escaping () -> Void
    ) -> some View {
        MacPermissionActionPill(
            title: title,
            symbol: symbol,
            isPrimary: isPrimary,
            isDestructive: isDestructive,
            action: action
        ).disabled(!isDestructive && !request.canApprove)
    }
}

private struct MacPermissionActionPill: View {
    let title: String
    let symbol: String
    let isPrimary: Bool
    let isDestructive: Bool
    let action: () -> Void
    @State private var isHovered = false
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private var fillColor: Color {
        if isDestructive {
            return MacDesignColor.danger.opacity(
                colorScheme == .dark ? (isHovered ? 0.18 : 0.10) : (isHovered ? 0.12 : 0.06)
            )
        }
        if isPrimary {
            return isHovered
                ? MacDesignColor.primaryAction.opacity(0.88)
                : MacDesignColor.primaryAction
        }
        if colorScheme == .dark {
            return isHovered ? Color.white.opacity(0.11) : Color.white.opacity(0.06)
        }
        return isHovered ? MacDesignColor.hover : MacDesignColor.subtleFill
    }

    private var borderColor: Color {
        if isDestructive {
            return MacDesignColor.danger.opacity(isHovered ? 0.45 : 0.28)
        }
        if isPrimary {
            return Color.clear
        }
        return isHovered
            ? (colorScheme == .dark ? Color.white.opacity(0.18) : MacDesignColor.controlOutline)
            : MacDesignColor.hairline
    }

    private var labelColor: Color {
        if isDestructive { return MacDesignColor.danger }
        if isPrimary { return MacDesignColor.onPrimaryAction }
        return Color("NolaTextPrimary")
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 9, style: .continuous)
        Button(role: isDestructive ? .destructive : nil, action: action) {
            HStack(spacing: 6) {
                Image(systemName: symbol)
                    .font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(labelColor.opacity(isPrimary || isDestructive ? 1.0 : 0.78))
                    .accessibilityHidden(true)
                Text(title)
                    .font(.system(size: 12.5, weight: isPrimary ? .semibold : .medium))
                    .foregroundStyle(labelColor)
                    .lineLimit(1)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background {
                shape
                    .fill(fillColor)
                    .overlay {
                        shape.strokeBorder(borderColor, lineWidth: 1)
                    }
            }
            .contentShape(shape)
        }
        .buttonStyle(.plain)
        .onHover { isHovered = isEnabled && $0 }
        .animation(reduceMotion ? nil : .easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
    }
}

nonisolated enum MacPermissionArgumentPresentation {
    /// Display the actual invocation, never an inferred authorization target.
    /// Unknown tool schemas remain fully inspectable without keyword routing.
    static func readable(_ arguments: String) -> String {
        guard let data = arguments.data(using: .utf8),
              let object = try? JSONSerialization.jsonObject(with: data),
              let formatted = try? JSONSerialization.data(withJSONObject: object,
                  options: [.prettyPrinted, .sortedKeys, .withoutEscapingSlashes]),
              let text = String(data: formatted, encoding: .utf8) else { return arguments }
        return text
    }
}

nonisolated enum MacPermissionReasonLocalizer {
    private static func localizedTool(_ rawTool: String, fallback: String) -> String {
        let trimmed = rawTool.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return fallback }
        return MacToolPresentationPolicy.displayTitle(for: trimmed)
    }

    private static func format(_ key: String.LocalizationValue, _ arg: String) -> String {
        String(format: String(localized: key, table: "Permissions"), arg)
    }

    static func localized(_ rawReason: String, fallbackTool: String) -> String {
        let raw = rawReason.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return "" }
        let lower = raw.lowercased()

        if lower == "computer control requires approval"
            || lower == "workspace_auto profile requires approval for desktop control via computer" {
            return String(localized: "policy.reason.computer_control", table: "Permissions")
        }
        if lower == "workspace_auto profile requires approval for delete_file" {
            return String(localized: "policy.reason.delete_file", table: "Permissions")
        }
        if lower.hasPrefix("cautious profile requires approval to overwrite existing file via ") {
            let tool = String(raw.dropFirst("cautious profile requires approval to overwrite existing file via ".count))
            return format("policy.reason.cautious_overwrite", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("cautious profile requires approval for ") {
            let tool = String(raw.dropFirst("cautious profile requires approval for ".count))
            return format("policy.reason.cautious_tool", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("approval required for ") {
            let tool = String(raw.dropFirst("approval required for ".count))
            return format("policy.reason.cautious_tool", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("workspace_auto profile requires approval for ") && lower.hasSuffix(" outside workspace") {
            let inner = String(raw.dropFirst("workspace_auto profile requires approval for ".count).dropLast(" outside workspace".count))
            return format("policy.reason.outside_workspace", localizedTool(inner, fallback: fallbackTool))
        }
        if lower.hasPrefix("workspace_auto profile requires approval for mutating mcp tool ") {
            let tool = String(raw.dropFirst("workspace_auto profile requires approval for mutating mcp tool ".count))
            return format("policy.reason.mutating_mcp", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("workspace_auto profile requires approval for network tool ") {
            let tool = String(raw.dropFirst("workspace_auto profile requires approval for network tool ".count))
            return format("policy.reason.network_tool", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("workspace_auto profile requires approval for destructive git action '") && raw.hasSuffix("'") {
            let action = String(raw.dropFirst("workspace_auto profile requires approval for destructive git action '".count).dropLast())
            return format("policy.reason.destructive_git", action)
        }
        if lower.hasPrefix("workspace_auto profile requires approval for ") {
            let tool = String(raw.dropFirst("workspace_auto profile requires approval for ".count))
            return format("policy.reason.cautious_tool", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("dangerous shell command (") && lower.hasSuffix(") requires approval") {
            let detail = String(raw.dropFirst("dangerous shell command (".count).dropLast(") requires approval".count))
            return format("policy.reason.dangerous_shell", detail)
        }
        if lower.hasPrefix("modifying protected workspace metadata '") && lower.hasSuffix("' requires approval") {
            let detail = String(raw.dropFirst("modifying protected workspace metadata '".count).dropLast("' requires approval".count))
            return format("policy.reason.protected_metadata", detail)
        }
        if lower.hasPrefix("command failed inside workspace sandbox (") && lower.hasSuffix("). run outside sandbox?") {
            let detail = String(raw.dropFirst("command failed inside workspace sandbox (".count).dropLast("). run outside sandbox?".count))
            return format("policy.reason.sandbox_escalation", detail)
        }
        if lower == "command requested execution outside workspace sandbox" {
            return String(localized: "policy.reason.require_escalated", table: "Permissions")
        }
        if lower.hasPrefix("sensitive file read requires confirmation: ") {
            let detail = String(raw.dropFirst("sensitive file read requires confirmation: ".count))
            return format("policy.reason.sensitive_file", detail)
        }
        if lower.hasPrefix("sensitive file access requires confirmation: ") {
            let detail = String(raw.dropFirst("sensitive file access requires confirmation: ".count))
            return format("policy.reason.sensitive_file", detail)
        }
        if lower.hasPrefix("outbound external send via '") && lower.hasSuffix("' requires confirmation") {
            let tool = String(raw.dropFirst("outbound external send via '".count).dropLast("' requires confirmation".count))
            return format("policy.reason.outbound_send", localizedTool(tool, fallback: fallbackTool))
        }
        if lower.hasPrefix("switch active workspace to '"),
           let endQuote = raw.range(of: "'", range: raw.index(raw.startIndex, offsetBy: "switch active workspace to '".count)..<raw.endIndex) {
            let path = String(raw[raw.index(raw.startIndex, offsetBy: "switch active workspace to '".count)..<endQuote.lowerBound])
            return format("policy.reason.switch_workspace", path)
        }
        return raw
    }
}

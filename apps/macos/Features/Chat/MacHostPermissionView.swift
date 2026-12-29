// SPDX-License-Identifier: AGPL-3.0-only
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
        ApplePermissionRisk.isHighRisk(toolName: request.toolName, reason: request.reason)
    }

    private var primaryTargetPreview: (prefix: String, value: String)? {
        guard let data = request.arguments.data(using: .utf8),
              let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            return nil
        }
        if AppleToolDisplayName.isCommand(request.toolName), obj["command"] != nil || obj["cmd"] != nil {
            return (isHighRisk ? "!" : "→", request.arguments)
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
                Text(String(localized: "host.permission.review_missing", table: "Chat")).foregroundStyle(.primary)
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

    private var reasonLabel: some View {
        Text(verbatim: MacPermissionReasonLocalizer.localized(request.reason, fallbackTool: displayName))
            .font(.body).foregroundStyle(.primary).textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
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
            }

            let command = AppleToolDisplayName.reviewedCommand(request.safeReviewText ?? request.arguments, tool: request.toolName)
            let repeatsTitle = command != nil && !isHighRisk &&
                MacPermissionReasonLocalizer.repeatsToolTitle(request.reason, toolName: request.toolName)
            let hasArguments = (request.safeReviewText == nil || request.summary != nil) && !request.arguments.isEmpty
            if let command {
                ApplePermissionCommandReview(command: command, isHighRisk: isHighRisk, copied: $copiedTarget)
            } else if let summary = request.summary {
                Text(verbatim: summary).font(.body).foregroundStyle(.primary).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.permission.summary")
            } else if let review = request.safeReviewText {
                Text(verbatim: review).font(.body.monospaced()).foregroundStyle(.primary).textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            } else if let folder = requestedFolder {
                Label(folder.path, systemImage: "folder")
                    .font(.system(size: 12, design: .monospaced))
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.permission.folder.path")
                Text(String(localized: "Authorize this exact folder. This does not approve file modifications."))
                    .font(.subheadline).foregroundStyle(.primary)
            } else if let preview = primaryTargetPreview {
                ApplePermissionTargetPreviewBox(
                    prefix: preview.prefix,
                    value: preview.value,
                    isHighRisk: isHighRisk,
                    copied: $copiedTarget
                )
            }
            if !request.reason.isEmpty && !repeatsTitle {
                reasonLabel
            }
            if !request.permissionInstructions.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text(String(localized: "Guidance recorded. Explicit approval is still required.", table: "Chat"))
                        .font(.body).foregroundStyle(.primary)
                    ForEach(Array(request.permissionInstructions.enumerated()), id: \.offset) { _, record in
                        Text(record.instruction).font(.body).textSelection(.enabled)
                    }
                }
            }
            if repeatsTitle || hasArguments {
                DisclosureGroup(isExpanded: $showsDetails) {
                    if repeatsTitle { reasonLabel }
                    if hasArguments {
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
                            .macDisclosureTransition()
                    }
                } label: {
                    Text(String(localized: "Details")).font(.body).foregroundStyle(.primary)
                }
                .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "chat.permission.details", isPlain: true))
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
                            Text(error).font(.caption).foregroundStyle(MacDesignColor.danger)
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

    private var hasSuggestedPrefix: Bool {
        guard let prefix = request.suggestedPrefix?.trimmingCharacters(in: .whitespacesAndNewlines) else {
            return false
        }
        return !prefix.isEmpty
    }

    private var alwaysAllowTitle: String {
        if let prefix = request.suggestedPrefix?.trimmingCharacters(in: .whitespacesAndNewlines),
           !prefix.isEmpty {
            return String(format: String(localized: "Always Allow \"%@\"", table: "Permissions"), prefix)
        }
        return String(localized: "Always Allow", table: "Permissions")
    }

    @ViewBuilder
    private var unifiedSessionAllowButton: some View {
        if hasSuggestedPrefix, let allowAlways {
            permissionActionPill(
                title: alwaysAllowTitle,
                symbol: "checkmark.seal",
                isPrimary: false,
                isDestructive: false,
                action: allowAlways
            )
            .accessibilityIdentifier("chat.permission.allow-always")
        } else {
            permissionActionPill(
                title: String(localized: "Allow in Conversation"),
                symbol: "checkmark.shield",
                isPrimary: false,
                isDestructive: false,
                action: allowConversation
            )
            .accessibilityIdentifier("chat.permission.allow-conversation")
            .help(String(localized: "Remembering this approval applies only to the requested operation and resource in this conversation.", table: "Chat"))
        }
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
                        unifiedSessionAllowButton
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
            unifiedSessionAllowButton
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
        .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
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

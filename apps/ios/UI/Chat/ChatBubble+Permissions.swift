// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Host permission decision card and submission environment key for ChatBubble.
//
import SwiftUI
import UIKit

private struct SubmittingHostPermissionRequestKey: EnvironmentKey {
    static let defaultValue: String? = nil
}
extension EnvironmentValues {
    var submittingHostPermissionRequestID: String? {
        get { self[SubmittingHostPermissionRequestKey.self] }
        set { self[SubmittingHostPermissionRequestKey.self] = newValue }
    }
}

extension IOSAgentPermissionRequest {
    var permissionCard: HostAgentPermissionRequest {
        HostAgentPermissionRequest(
            id: presentationID,
            allowConversation: allowConversation,
            toolName: toolName,
            argsPreview: scope ?? "",
            match: targetPreview ?? scope ?? "*",
            reason: presentationRationale,
            message: presentationRationale,
            originKind: originKind,
            permissionInstructions: permissionInstructions
        )
    }
}

struct HostPermissionDecisionCard: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.submittingHostPermissionRequestID) private var submittingRequestID
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    let request: HostAgentPermissionRequest
    let onPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    @State private var permissionInstruction = ""
    @State private var showDetails = false
    @State private var showGuidance = false
    @State private var copiedTarget = false

    var body: some View {
        permissionDecisionCard(request)
            .disabled(submittingRequestID == request.id)
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("chat.permission.tool.\(request.toolName)")
            .onChange(of: request) { _, _ in
                permissionInstruction = ""
                showDetails = false
                showGuidance = false
                copiedTarget = false
            }
    }

    private func permissionDecisionCard(_ request: HostAgentPermissionRequest) -> some View {
        let isMcp = request.originKind == "mcp"
        let isHost = request.hostId?.isEmpty == false || request.nonce?.isEmpty == false
        let toolLower = request.toolName.lowercased()
        let rawReasonLower = (request.message.isEmpty ? request.reason : request.message).lowercased()
        let isHighRisk = toolLower == "delete_file"
            || toolLower == "messaging_manage"
            || rawReasonLower.contains("sensitive")
            || rawReasonLower.contains("credential")
            || rawReasonLower.contains("secret")
            || rawReasonLower.contains(".env")
            || rawReasonLower.contains("outbound")
            || rawReasonLower.contains("dangerous shell")
            || rawReasonLower.contains("destructive git")
            || rawReasonLower.contains("protected workspace metadata")
        let tint = isHighRisk ? DesignTokens.dangerColor : DesignTokens.warningColor
        let locationLabel: String = isMcp
            ? String(localized: "mcp.permission.http_server")
            : request.deviceBridge == true
                ? NSLocalizedString("chat.permission.this_device", value: "This device", comment: "This device permission value")
                : (isHost
                    ? NSLocalizedString("chat.permission.connected_host", value: "Nola Server", comment: "Connected host permission value")
                    : NSLocalizedString("chat.permission.this_device", value: "This device", comment: "This device permission value"))
        let targetPreview: String? = {
            let raw = !request.match.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                ? request.match
                : request.argsPreview
            let cleaned = HostAgentToolEvent.redactSensitiveContent(raw).trimmingCharacters(in: .whitespacesAndNewlines)
            return cleaned.isEmpty ? nil : cleaned
        }()

        return VStack(alignment: .leading, spacing: 11) {
            HStack(spacing: 8) {
                Image(systemName: isHighRisk ? "exclamationmark.triangle.fill" : "checkmark.shield.fill")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(tint)
                    .frame(width: 28, height: 28)
                    .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .accessibilityHidden(true)

                Text(localizedHostToolDisplayName(request.toolName))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .lineLimit(1)

                if isHighRisk {
                    Text(NSLocalizedString("chat.permission.high_risk", value: "High Risk", comment: "High risk permission badge"))
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(DesignTokens.dangerColor)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2.5)
                        .background(DesignTokens.dangerColor.opacity(0.14), in: Capsule())
                        .accessibilityIdentifier("chat.permission.high_risk_badge")
                }

                Spacer(minLength: 4)

                Text(locationLabel)
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(DesignTokens.rowFillColor, in: Capsule())
            }

            if !request.canApprove {
                Text(String(localized: "host.permission.review_missing")).foregroundStyle(.secondary)
            }
            if let targetPreview {
                ZStack(alignment: .topTrailing) {
                    let preview = HStack(alignment: .top, spacing: 6) {
                        Text(toolLower == "bash" || toolLower == "pty_exec" ? "$" : (isHighRisk ? "!" : "→"))
                            .font(.caption.monospaced().weight(.medium))
                            .foregroundStyle(isHighRisk ? DesignTokens.dangerColor : DesignTokens.secondaryContentColor)
                        Text(targetPreview)
                            .font(.caption.monospaced())
                            .foregroundStyle(DesignTokens.contentColor)
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .padding(.trailing, 30)
                    ViewThatFits(in: .vertical) {
                        preview
                        ScrollView { preview }
                    }
                    .frame(maxHeight: 112)

                    Button {
                        UIPasteboard.general.string = targetPreview
                        NolaHaptics.selection()
                        copiedTarget = true
                        Task { @MainActor in
                            try? await Task.sleep(for: .seconds(1.5))
                            copiedTarget = false
                        }
                    } label: {
                        Image(systemName: copiedTarget ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(copiedTarget ? DesignTokens.successColor : DesignTokens.secondaryContentColor)
                            .frame(width: 24, height: 24)
                            .background(DesignTokens.surfaceColor.opacity(0.9), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(
                        copiedTarget
                            ? NSLocalizedString("chat.permission.copied", value: "Copied", comment: "Copied target preview")
                            : NSLocalizedString("chat.permission.copy", value: "Copy", comment: "Copy target preview")
                    )
                    .accessibilityIdentifier("chat.permission.copy_target")
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 8)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 9, style: .continuous)
                        .stroke(isHighRisk ? DesignTokens.dangerColor.opacity(0.26) : DesignTokens.borderColor, lineWidth: 0.75)
                )
            }

            if let taskID = request.taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty {
                Label(
                    String(
                        format: NSLocalizedString(
                            "chat.permission.subagent_task_format",
                            value: "Subagent task · %@",
                            comment: "Delegated subagent task attribution on permission card"
                        ),
                        taskID
                    ),
                    systemImage: "person.crop.circle.badge.clock"
                )
                .font(.caption.weight(.medium))
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .lineLimit(1)
                .accessibilityIdentifier("chat.permission.task_attribution")
            }

            let summary = permissionMessage(for: request)
            if !summary.isEmpty {
                Text(summary)
                    .font(.footnote)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: 8) {
                Button {
                    NolaHaptics.primaryAction()
                    onPermissionDecision(request.id, .allowOnce)
                } label: {
                    HStack(spacing: 10) {
                        if submittingRequestID == request.id {
                            ProgressView().tint(Color(red: 245 / 255, green: 245 / 255, blue: 247 / 255))
                        } else {
                            Image(systemName: isHighRisk ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(isHighRisk ? DesignTokens.dangerColor : Color(red: 245 / 255, green: 245 / 255, blue: 247 / 255))
                        }
                        Text(permissionAllowTitle(for: request))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(Color(red: 245 / 255, green: 245 / 255, blue: 247 / 255))
                        Spacer(minLength: 6)
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(Color.white.opacity(0.45))
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .fill(colorScheme == .dark
                                ? Color(red: 44 / 255, green: 44 / 255, blue: 46 / 255)
                                : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(colorScheme == .dark ? Color.white.opacity(0.18) : Color.clear, lineWidth: 1)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .frame(maxWidth: .infinity)
                .disabled(!request.canApprove)
                .accessibilityIdentifier("chat.permission.allow_once")

                let showAllowConv = request.deviceBridge != true && request.allowConversation
                if showAllowConv {
                    Button {
                        NolaHaptics.success()
                        onPermissionDecision(request.id, .allowConversation)
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "checkmark.shield")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                            Text(NSLocalizedString("chat.host_tool.permission.allow_conversation", value: "Allow in this conversation", comment: "Allow matching operations in this conversation"))
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.contentColor)
                            Spacer(minLength: 6)
                            Image(systemName: "chevron.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.6))
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 11)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .fill(DesignTokens.choiceFillColor)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(DesignTokens.borderColor, lineWidth: 1)
                        )
                        .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.nolaTactileControl)
                    .disabled(!request.canApprove)
                    .accessibilityIdentifier("chat.permission.allow_conversation")
                }
                if showAllowConv && request.originKind != "core_approval" {
                    Button {
                        NolaHaptics.success()
                        onPermissionDecision(request.id, .allowAlways)
                    } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "checkmark.seal")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                            Text(permissionAllowAlwaysTitle(for: request))
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.contentColor)
                                .lineLimit(1)
                                .truncationMode(.tail)
                            Spacer(minLength: 6)
                            Image(systemName: "chevron.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor.opacity(0.6))
                        }
                        .padding(.horizontal, 14)
                        .padding(.vertical, 11)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .background(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .fill(DesignTokens.choiceFillColor)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .strokeBorder(DesignTokens.borderColor, lineWidth: 1)
                        )
                        .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    }
                    .buttonStyle(.nolaTactileControl)
                    .disabled(!request.canApprove)
                    .accessibilityIdentifier("chat.permission.allow_always")
                }

                Button(role: .cancel) {
                    NolaHaptics.warning()
                    onPermissionDecision(request.id, .deny)
                } label: {
                    HStack(spacing: 10) {
                        Image(systemName: "xmark.circle")
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(DesignTokens.dangerColor)
                        Text(NSLocalizedString("chat.host_tool.permission.reject", value: "Deny", comment: "Reject host tool permission"))
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(DesignTokens.dangerColor)
                        Spacer(minLength: 6)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 12)
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .fill(DesignTokens.dangerColor.opacity(colorScheme == .dark ? 0.12 : 0.08))
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 14, style: .continuous)
                            .strokeBorder(DesignTokens.dangerColor.opacity(0.28), lineWidth: 1)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .frame(maxWidth: .infinity)
                .accessibilityIdentifier("chat.permission.deny")
            }

            if isHost && request.allowsIntervention {
                Button {
                    NolaHaptics.warning()
                    onPermissionDecision(request.id, .returnToComposer)
                } label: {
                    HStack {
                        Label(
                            NSLocalizedString("chat.permission.return_to_composer", value: "Return to composer", comment: "Pause permission prompt and return to composer"),
                            systemImage: "arrow.uturn.backward"
                        )
                        .font(.footnote.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        Spacer(minLength: 6)
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)
                    .frame(maxWidth: .infinity, minHeight: 42, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .fill(DesignTokens.rowFillColor)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 12, style: .continuous)
                            .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 1)
                    )
                    .contentShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .buttonStyle(.nolaTactileControl)
                .accessibilityIdentifier("chat.permission.return_to_composer")
            }

            DisclosureGroup(isExpanded: $showDetails) {
                VStack(alignment: .leading, spacing: 8) {
                    if let taskID = request.taskID?.trimmingCharacters(in: .whitespacesAndNewlines), !taskID.isEmpty {
                        permissionDetail(
                            icon: "person.crop.circle.badge.clock",
                            title: NSLocalizedString("chat.permission.subagent", value: "Subagent", comment: "Delegated subagent label"),
                            value: taskID
                        )
                    }
                    permissionDetail(
                        icon: "location",
                        title: NSLocalizedString("chat.permission.location", value: "Location", comment: "Permission execution location"),
                        value: locationLabel
                    )
                    permissionDetail(
                        icon: "arrow.left.arrow.right",
                        title: NSLocalizedString("chat.permission.data_boundary", value: "Data boundary", comment: "Permission data boundary"),
                        value: isMcp ? String(localized: "mcp.permission.server_and_model") : request.deviceBridge == true
                            ? NSLocalizedString("chat.permission.hybrid_session", value: "This host session only", comment: "Hybrid session boundary")
                            : isHost
                            ? NSLocalizedString("chat.permission.current_session", value: "This conversation only", comment: "Current session permission boundary")
                            : NSLocalizedString("chat.permission.device_only", value: "This device only", comment: "Device only permission boundary")
                    )
                    permissionDetail(
                        icon: "1.circle",
                        title: NSLocalizedString("chat.permission.validity", value: "Validity", comment: "Permission validity"),
                        value: request.deviceBridge == true
                            ? NSLocalizedString("chat.permission.once", value: "This action only", comment: "Allow once permission validity")
                            : NSLocalizedString("chat.permission.validity.choice", value: "Once or this conversation", comment: "Permission validity choice")
                    )
                    if !request.match.isEmpty {
                        Text(HostAgentToolEvent.redactSensitiveContent(request.match))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                    if !request.argsPreview.isEmpty {
                        Text(HostAgentToolEvent.redactSensitiveContent(request.argsPreview))
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                    }
                }
                .padding(.top, 6)
            } label: {
                Text(NSLocalizedString("chat.permission.details", value: "Details", comment: "Permission details disclosure"))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .frame(minHeight: 36)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
            .id("details-\(request.id)")

            if request.allowsIntervention {
                DisclosureGroup(isExpanded: $showGuidance) {
                    permissionGuidanceEditor(request)
                        .padding(.top, 6)
                } label: {
                    Text(NSLocalizedString("chat.permission.add_guidance", value: "Add guidance", comment: "Permission add guidance disclosure"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(minHeight: 36)
                }
                .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                .id("guidance-\(request.id)")
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                .fill(DesignTokens.surfaceColor)
        )
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_message, style: .continuous)
                .strokeBorder(tint.opacity(0.28), lineWidth: 1)
        )
    }

    private func permissionDetail(icon: String, title: String, value: String) -> some View {
        Group {
            if dynamicTypeSize.isAccessibilitySize {
                VStack(alignment: .leading, spacing: 3) {
                    Label(title, systemImage: icon)
                        .foregroundColor(.secondary)
                    Text(value)
                        .fontWeight(.medium)
                }
            } else {
                HStack(spacing: 8) {
                    Image(systemName: icon)
                        .frame(width: 14)
                        .foregroundColor(.secondary)
                    Text(title)
                        .foregroundColor(.secondary)
                    Spacer(minLength: 8)
                    Text(value)
                        .fontWeight(.medium)
                        .multilineTextAlignment(.trailing)
                }
            }
        }
        .font(.caption2)
    }

    @ViewBuilder
    private func permissionGuidanceEditor(_ request: HostAgentPermissionRequest) -> some View {
        if request.allowsIntervention {
            VStack(alignment: .leading, spacing: 6) {
                TextField(NSLocalizedString("chat.permission.instruction.placeholder", value: "Additional guidance", comment: "Permission guidance input"), text: $permissionInstruction, axis: .vertical)
                    .nolaInputFieldSurface()
                    .accessibilityIdentifier("chat.permission.instruction.input")
                Text(NSLocalizedString("chat.permission.instruction.notice", value: "Guidance does not authorize or change tool arguments; the original call still needs explicit approval. Limit: 4 KiB per note, 16 notes and 16 KiB total. You can still approve or deny after reaching the limit.", comment: "Instruction does not authorize"))
                    .font(.caption2).foregroundColor(.secondary)
                Button {
                    guard let response = HostAgentPermissionDecision.validatedInstruction(permissionInstruction, requestID: request.id, existing: request.permissionInstructions ?? []) else { return }
                    onPermissionDecision(request.id, response)
                } label: {
                    Text(NSLocalizedString("chat.permission.instruction.submit", value: "Submit guidance and keep waiting", comment: "Submit permission guidance"))
                        .font(.footnote.weight(.medium))
                        .padding(.horizontal, 14)
                }
                .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 10))
                .disabled(HostAgentPermissionDecision.validatedInstruction(permissionInstruction, requestID: request.id, existing: request.permissionInstructions ?? []) == nil)
                .accessibilityIdentifier("chat.permission.instruction.submit")
            }

        }
    }

    private func permissionAllowAlwaysTitle(for request: HostAgentPermissionRequest) -> String {
        if let prefix = request.suggestedPrefix?.trimmingCharacters(in: .whitespacesAndNewlines),
           !prefix.isEmpty {
            let format = NSLocalizedString(
                "chat.host_tool.permission.allow_always_prefix",
                value: "Always Allow \"%@\"",
                comment: "Always allow matching command prefix"
            )
            return String(format: format, prefix)
        }
        return NSLocalizedString(
            "chat.host_tool.permission.allow_always",
            value: "Always Allow",
            comment: "Always allow matching permission rule"
        )
    }

    private func permissionAllowTitle(for request: HostAgentPermissionRequest) -> String {
        switch request.toolName {
        case "device_github_skill_install", "github_skill_install":
            return String(localized: "chat.host_tool.name.install_skill")
        case "device_read_file":
            return NSLocalizedString("chat.permission.action.read_file", value: "选择并读取文件", comment: "Read selected file permission action")
        case "device_write_file":
            return NSLocalizedString("chat.permission.action.write_file", value: "选择并写入文件", comment: "Write selected file permission action")
        case "device_clipboard_read":
            return NSLocalizedString("chat.permission.action.read_clipboard", value: "读取剪贴板", comment: "Read clipboard permission action")
        case "device_clipboard_write":
            return NSLocalizedString("chat.permission.action.write_clipboard", value: "更新剪贴板", comment: "Write clipboard permission action")
        case "device_get_location":
            return NSLocalizedString("chat.permission.action.location", value: "共享位置", comment: "Share location permission action")
        case "device_search_calendar_events":
            return NSLocalizedString("chat.permission.action.read_calendar", value: "共享日历事件", comment: "Read calendar permission action")
        case "device_create_calendar_event":
            return NSLocalizedString("chat.permission.action.create_calendar", value: "创建日程", comment: "Create calendar event permission action")
        default:
            return NSLocalizedString("chat.host_tool.permission.allow_once", value: "仅允许本次", comment: "Allow host tool permission once")
        }
    }

    private func permissionMessage(for request: HostAgentPermissionRequest) -> String {
        let rawReason = HostAgentToolEvent.redactSensitiveContent(request.message.isEmpty ? request.reason : request.message)
        let localizedReason = IOSPermissionReasonLocalizer.localized(
            rawReason,
            fallbackTool: localizedHostToolDisplayName(request.toolName)
        )
        return [
            localizedReason,
            (request.permissionInstructions ?? []).isEmpty ? nil :
                NSLocalizedString("chat.permission.guidance", value: "Guidance recorded. Tool arguments are unchanged; explicit approval is still required.", comment: "Permission guidance is not authorization") + "\n" + (request.permissionInstructions ?? []).map(\.instruction).joined(separator: "\n"),
        ]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: "\n\n")
    }

}

nonisolated enum IOSPermissionReasonLocalizer {
    private static func localizedString(_ key: String, fallback: String, bundle: Bundle) -> String {
        let value = bundle.localizedString(forKey: key, value: fallback, table: nil)
        return value == key ? fallback : value
    }

    private static func format(_ key: String, fallback: String, _ arg: String, bundle: Bundle) -> String {
        let template = localizedString(key, fallback: fallback, bundle: bundle)
        return String(format: template, arg)
    }

    private static func localizedTool(_ rawTool: String, fallback: String, bundle: Bundle) -> String {
        let trimmed = rawTool.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return fallback }
        if bundle == .main {
            return localizedHostToolDisplayName(trimmed)
        }
        return trimmed
    }

    static func localized(_ rawReason: String, fallbackTool: String, bundle: Bundle = .main) -> String {
        let raw = rawReason.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return "" }
        let lower = raw.lowercased()

        if lower == "computer control requires approval"
            || lower == "workspace_auto profile requires approval for desktop control via computer" {
            return localizedString(
                "policy.reason.computer_control",
                fallback: "Desktop control requires your explicit approval.",
                bundle: bundle
            )
        }
        if lower == "workspace_auto profile requires approval for delete_file" {
            return localizedString(
                "policy.reason.delete_file",
                fallback: "Deleting files requires your explicit approval.",
                bundle: bundle
            )
        }
        if lower.hasPrefix("cautious profile requires approval to overwrite existing file via ") {
            let tool = String(raw.dropFirst("cautious profile requires approval to overwrite existing file via ".count))
            return format(
                "policy.reason.cautious_overwrite",
                fallback: "Cautious mode requires your approval to overwrite an existing file via %@.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("cautious profile requires approval for ") {
            let tool = String(raw.dropFirst("cautious profile requires approval for ".count))
            return format(
                "policy.reason.cautious_tool",
                fallback: "Cautious mode requires your approval before running %@.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("approval required for ") {
            let tool = String(raw.dropFirst("approval required for ".count))
            return format(
                "policy.reason.cautious_tool",
                fallback: "Cautious mode requires your approval before running %@.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("workspace_auto profile requires approval for ") && lower.hasSuffix(" outside workspace") {
            let inner = String(raw.dropFirst("workspace_auto profile requires approval for ".count).dropLast(" outside workspace".count))
            return format(
                "policy.reason.outside_workspace",
                fallback: "Running %@ outside the current workspace requires your approval.",
                localizedTool(inner, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("workspace_auto profile requires approval for mutating mcp tool ") {
            let tool = String(raw.dropFirst("workspace_auto profile requires approval for mutating mcp tool ".count))
            return format(
                "policy.reason.mutating_mcp",
                fallback: "Running the external MCP tool %@ requires your approval.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("workspace_auto profile requires approval for network tool ") {
            let tool = String(raw.dropFirst("workspace_auto profile requires approval for network tool ".count))
            return format(
                "policy.reason.network_tool",
                fallback: "Network access via %@ requires your approval.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("workspace_auto profile requires approval for destructive git action '") && raw.hasSuffix("'") {
            let action = String(raw.dropFirst("workspace_auto profile requires approval for destructive git action '".count).dropLast())
            return format(
                "policy.reason.destructive_git",
                fallback: "Destructive Git action (%@) requires your approval.",
                action,
                bundle: bundle
            )
        }
        if lower.hasPrefix("workspace_auto profile requires approval for ") {
            let tool = String(raw.dropFirst("workspace_auto profile requires approval for ".count))
            return format(
                "policy.reason.cautious_tool",
                fallback: "Cautious mode requires your approval before running %@.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("dangerous shell command (") && lower.hasSuffix(") requires approval") {
            let detail = String(raw.dropFirst("dangerous shell command (".count).dropLast(") requires approval".count))
            return format(
                "policy.reason.dangerous_shell",
                fallback: "Potentially dangerous shell command (%@) requires your approval.",
                detail,
                bundle: bundle
            )
        }
        if lower.hasPrefix("modifying protected workspace metadata '") && lower.hasSuffix("' requires approval") {
            let detail = String(raw.dropFirst("modifying protected workspace metadata '".count).dropLast("' requires approval".count))
            return format(
                "policy.reason.protected_metadata",
                fallback: "Modifying protected workspace metadata (%@) requires your approval.",
                detail,
                bundle: bundle
            )
        }
        if lower.hasPrefix("command failed inside workspace sandbox (") && lower.hasSuffix("). run outside sandbox?") {
            let detail = String(raw.dropFirst("command failed inside workspace sandbox (".count).dropLast("). run outside sandbox?".count))
            return format(
                "policy.reason.sandbox_escalation",
                fallback: "Command failed inside workspace sandbox (%@). Run outside sandbox?",
                detail,
                bundle: bundle
            )
        }
        if lower == "command requested execution outside workspace sandbox" {
            return bundle.localizedString(
                forKey: "policy.reason.require_escalated",
                value: "This command requested execution outside the workspace sandbox.",
                table: nil
            )
        }
        if lower.hasPrefix("sensitive file read requires confirmation: ") {
            let detail = String(raw.dropFirst("sensitive file read requires confirmation: ".count))
            return format(
                "policy.reason.sensitive_file",
                fallback: "Accessing sensitive file or secret (%@) requires your confirmation.",
                detail,
                bundle: bundle
            )
        }
        if lower.hasPrefix("sensitive file access requires confirmation: ") {
            let detail = String(raw.dropFirst("sensitive file access requires confirmation: ".count))
            return format(
                "policy.reason.sensitive_file",
                fallback: "Accessing sensitive file or secret (%@) requires your confirmation.",
                detail,
                bundle: bundle
            )
        }
        if lower.hasPrefix("outbound external send via '") && lower.hasSuffix("' requires confirmation") {
            let tool = String(raw.dropFirst("outbound external send via '".count).dropLast("' requires confirmation".count))
            return format(
                "policy.reason.outbound_send",
                fallback: "Sending data externally via %@ requires your confirmation.",
                localizedTool(tool, fallback: fallbackTool, bundle: bundle),
                bundle: bundle
            )
        }
        if lower.hasPrefix("switch active workspace to '"),
           let endQuote = raw.range(of: "'", range: raw.index(raw.startIndex, offsetBy: "switch active workspace to '".count)..<raw.endIndex) {
            let path = String(raw[raw.index(raw.startIndex, offsetBy: "switch active workspace to '".count)..<endQuote.lowerBound])
            return format(
                "policy.reason.switch_workspace",
                fallback: "Switch active workspace to %@ (grants read/write access inside this directory).",
                path,
                bundle: bundle
            )
        }
        return raw
    }
}


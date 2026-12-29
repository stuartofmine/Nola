// SPDX-License-Identifier: AGPL-3.0-only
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
            permissionInstructions: permissionInstructions,
            suggestedPrefix: suggestedPrefix
        )
    }
}

struct VisiblePermissionActions: PreferenceKey {
    static let defaultValue: String? = nil
    static func reduce(value: inout String?, nextValue: () -> String?) {
        value = nextValue() ?? value
    }
}

struct HostPermissionDecisionCard: View {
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
        let isHighRisk = ApplePermissionRisk.isHighRisk(
            toolName: request.toolName,
            reason: request.message.isEmpty ? request.reason : request.message
        )
        let tint = isHighRisk ? DesignTokens.dangerColor : DesignTokens.warningColor
        let locationLabel: String = isMcp
            ? String(localized: "mcp.permission.http_server")
            : request.deviceBridge == true
                ? NSLocalizedString("chat.permission.this_device", value: "This device", comment: "This device permission value")
                : (isHost
                    ? NSLocalizedString("chat.permission.connected_host", value: "Nola Server", comment: "Connected host permission value")
                    : NSLocalizedString("chat.permission.this_device", value: "This device", comment: "This device permission value"))
        let review = request.argsPreview.trimmingCharacters(in: .whitespacesAndNewlines)
        let command = review.isEmpty ? nil : AppleToolDisplayName.reviewedCommand(review, tool: request.toolName)
        let targetPreview: String? = {
            // The host's review text describes this exact action. A wildcard
            // or reusable permission scope is not a command preview.
            let scope = request.match.trimmingCharacters(in: .whitespacesAndNewlines)
            let raw = review.isEmpty && scope != "*" ? scope : review
            let cleaned = HostAgentToolEvent.redactSensitiveContent(raw)
            return cleaned.isEmpty ? nil : cleaned
        }()

        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Image(systemName: isHighRisk ? "exclamationmark.triangle.fill" : "checkmark.shield.fill")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(tint)
                    .frame(width: 28, height: 28)
                    .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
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
                Text(String(localized: "host.permission.review_missing")).font(.subheadline).foregroundStyle(.primary)
            }
            if let command {
                ApplePermissionCommandReview(
                    command: command, isHighRisk: isHighRisk, copied: $copiedTarget,
                    display: HostAgentToolEvent.redactSensitiveContent
                )
                .accessibilityIdentifier("chat.permission.review")
            } else if let summary = ApplePermissionSummary.lines(targetPreview, tool: request.toolName) {
                ScrollView {
                    Text(verbatim: summary).font(.subheadline).foregroundStyle(DesignTokens.contentColor)
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                }
                .frame(maxHeight: 220).fixedSize(horizontal: false, vertical: true)
                .scrollBounceBehavior(.basedOnSize)
                .accessibilityIdentifier("chat.permission.review")
            } else if let targetPreview {
                ApplePermissionTargetPreviewBox(
                    prefix: isHighRisk ? "!" : "→",
                    value: targetPreview,
                    isHighRisk: isHighRisk,
                    copied: $copiedTarget
                )
                .accessibilityIdentifier("chat.permission.review")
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

            let rawReason = HostAgentToolEvent.redactSensitiveContent(request.message.isEmpty ? request.reason : request.message)
            let reason = IOSPermissionReasonLocalizer.localized(rawReason, fallbackTool: localizedHostToolDisplayName(request.toolName))
            let repeatsTitle = command != nil && !isHighRisk &&
                IOSPermissionReasonLocalizer.repeatsToolTitle(rawReason, toolName: request.toolName)
            let summary = permissionMessage(for: request, reason: repeatsTitle ? nil : reason)
            if !summary.isEmpty {
                Text(verbatim: summary)
                    .font(.subheadline)
                    .foregroundStyle(DesignTokens.contentColor)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }

            VStack(spacing: 8) {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        denyButton.fixedSize(horizontal: true, vertical: false)
                        allowOnceButton
                    }
                    VStack(spacing: 8) {
                        allowOnceButton
                        denyButton
                    }
                }
                .background {
                    GeometryReader { geometry in
                        let visible = geometry.bounds(of: .scrollView)
                        let center = geometry.size.height / 2
                        Color.clear.preference(key: VisiblePermissionActions.self, value:
                            visible.map { $0.minY <= center && center <= $0.maxY } == true ? request.id : nil)
                    }
                }
                if request.deviceBridge != true && request.allowConversation {
                    permissionScopeButton(
                        title: NSLocalizedString("chat.host_tool.permission.allow_conversation", value: "Allow in this conversation", comment: "Allow matching operations in this conversation"),
                        icon: "checkmark.shield", decision: .allowConversation
                    )
                    .accessibilityIdentifier("chat.permission.allow_conversation")
                    if !(request.suggestedPrefix?.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ?? true) {
                        permissionScopeButton(title: permissionAllowAlwaysTitle(for: request), icon: "checkmark.seal", decision: .allowAlways)
                            .accessibilityIdentifier("chat.permission.allow_always")
                    }
                }
                if isHost && request.allowsIntervention {
                    Button {
                        NolaHaptics.warning()
                        onPermissionDecision(request.id, .returnToComposer)
                    } label: {
                        Label(NSLocalizedString("chat.permission.return_to_composer", value: "Return to composer", comment: "Pause permission prompt and return to composer"),
                              systemImage: "arrow.uturn.backward")
                            .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                            .frame(maxWidth: .infinity, minHeight: 44).contentShape(Rectangle())
                    }
                    .buttonStyle(.nolaTactileControl)
                    .accessibilityIdentifier("chat.permission.return_to_composer")
                }
            }

            DisclosureGroup(isExpanded: $showDetails) {
                VStack(alignment: .leading, spacing: 8) {
                    if repeatsTitle {
                        Text(verbatim: reason).font(.subheadline).foregroundStyle(.primary).textSelection(.enabled)
                    }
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
                            .font(.subheadline.monospaced())
                            .foregroundStyle(.primary)
                            .textSelection(.enabled)
                    }
                    if !request.argsPreview.isEmpty {
                        Text(HostAgentToolEvent.redactSensitiveContent(request.argsPreview))
                            .font(.subheadline.monospaced())
                            .foregroundStyle(.primary)
                            .textSelection(.enabled)
                    }
                }
                .padding(.top, 6)
            } label: {
                Text(NSLocalizedString("chat.permission.details", value: "Details", comment: "Permission details disclosure"))
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(DesignTokens.contentColor)
                    .frame(minHeight: 44)
            }
            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
            .id("details-\(request.id)")

            if request.allowsIntervention {
                DisclosureGroup(isExpanded: $showGuidance) {
                    permissionGuidanceEditor(request)
                        .padding(.top, 6)
                } label: {
                    Text(NSLocalizedString("chat.permission.add_guidance", value: "Add guidance", comment: "Permission add guidance disclosure"))
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(minHeight: 44)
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

    private var allowOnceButton: some View {
        Button {
            NolaHaptics.primaryAction()
            onPermissionDecision(request.id, .allowOnce)
        } label: {
            HStack(spacing: 8) {
                if submittingRequestID == request.id {
                    ProgressView().tint(.primary)
                }
                Text(permissionAllowTitle(for: request)).font(.subheadline.weight(.semibold))
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.vertical, 8).frame(maxWidth: .infinity)
        }
        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
        .disabled(!request.canApprove)
        .accessibilityIdentifier("chat.permission.allow_once")
    }

    private var denyButton: some View {
        Button(role: .cancel) {
            NolaHaptics.warning()
            onPermissionDecision(request.id, .deny)
        } label: {
            Text(NSLocalizedString("chat.host_tool.permission.reject", value: "Deny", comment: "Reject host tool permission"))
                .font(.subheadline.weight(.semibold))
                .padding(.horizontal, 8).padding(.vertical, 8).frame(maxWidth: .infinity)
        }
        .buttonStyle(NolaSecondaryButtonStyle())
        .accessibilityIdentifier("chat.permission.deny")
    }

    private func permissionScopeButton(title: String, icon: String, decision: HostAgentPermissionDecision) -> some View {
        Button {
            NolaHaptics.success()
            onPermissionDecision(request.id, decision)
        } label: {
            Label {
                Text(verbatim: title).fixedSize(horizontal: false, vertical: true)
            } icon: {
                Image(systemName: icon).accessibilityHidden(true)
            }
            .font(.subheadline.weight(.medium))
            .padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading)
        }
        .buttonStyle(NolaSecondaryButtonStyle())
        .disabled(!request.canApprove)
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

    private func permissionMessage(for request: HostAgentPermissionRequest, reason: String?) -> String {
        return [
            reason,
            (request.permissionInstructions ?? []).isEmpty ? nil :
                NSLocalizedString("chat.permission.guidance", value: "Guidance recorded. Tool arguments are unchanged; explicit approval is still required.", comment: "Permission guidance is not authorization") + "\n" + (request.permissionInstructions ?? []).map(\.instruction).joined(separator: "\n"),
        ]
            .compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: "\n\n")
    }

}


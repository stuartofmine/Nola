// SPDX-License-Identifier: AGPL-3.0-only
// Shared permission risk classification, reason localization, and target preview UI.

import SwiftUI
#if os(macOS)
import AppKit
typealias MacPermissionReasonLocalizer = ApplePermissionReasonLocalizer
#elseif os(iOS)
import UIKit
typealias IOSPermissionReasonLocalizer = ApplePermissionReasonLocalizer
#endif

nonisolated enum ApplePermissionRisk {
    static func isHighRisk(toolName: String, reason: String) -> Bool {
        let tool = toolName.lowercased()
        let lower = reason.lowercased()
        return tool == "delete_file"
            || tool == "messaging_manage"
            || lower.contains("sensitive")
            || lower.contains("credential")
            || lower.contains("secret")
            || lower.contains(".env")
            || lower.contains("outbound")
            || lower.contains("dangerous shell")
            || lower.contains("destructive git")
            || lower.contains("protected workspace metadata")
    }
}

nonisolated enum ApplePermissionReasonLocalizer {
    private static func localizedString(_ key: String, fallback: String, bundle: Bundle) -> String {
        #if os(macOS)
        let table: String? = "Permissions"
        #else
        let table: String? = nil
        #endif
        let value = bundle.localizedString(forKey: key, value: fallback, table: table)
        return value == key ? fallback : value
    }

    private static func format(_ key: String, fallback: String, _ arg: String, bundle: Bundle) -> String {
        String(format: localizedString(key, fallback: fallback, bundle: bundle), arg)
    }

    private static func localizedTool(_ rawTool: String, fallback: String, bundle: Bundle) -> String {
        let trimmed = rawTool.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return fallback }
        #if os(macOS)
        return MacToolPresentationPolicy.displayTitle(for: trimmed)
        #else
        return bundle == .main ? localizedHostToolDisplayName(trimmed) : trimmed
        #endif
    }

    // Presentation only. A detailed or unfamiliar policy reason always stays visible.
    static func repeatsToolTitle(_ rawReason: String, toolName: String) -> Bool {
        let tool = toolName.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !tool.isEmpty else { return false }
        let text = rawReason.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        return text == "cautious profile requires approval for " + tool ||
            text == "workspace_auto profile requires approval for " + tool ||
            text == "approval required for " + tool
    }

    static func localized(_ rawReason: String, fallbackTool: String, bundle: Bundle = .main) -> String {
        let raw = rawReason.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !raw.isEmpty else { return "" }
        let lower = raw.lowercased()

        let exactRules: [(Set<String>, String, String)] = [
            (["computer control requires approval", "workspace_auto profile requires approval for desktop control via computer"],
             "policy.reason.computer_control", "Desktop control requires your explicit approval."),
            (["workspace_auto profile requires approval for delete_file"],
             "policy.reason.delete_file", "Deleting files requires your explicit approval."),
            (["command requested execution outside workspace sandbox"],
             "policy.reason.require_escalated", "This command requested execution outside the workspace sandbox."),
        ]
        for (matches, key, fallback) in exactRules where matches.contains(lower) {
            return localizedString(key, fallback: fallback, bundle: bundle)
        }

        let affixRules: [(prefix: String, suffix: String, key: String, fallback: String, localizeTool: Bool)] = [
            ("cautious profile requires approval to overwrite existing file via ", "", "policy.reason.cautious_overwrite", "Cautious mode requires your approval to overwrite an existing file via %@.", true),
            ("cautious profile requires approval for ", "", "policy.reason.cautious_tool", "Allow “%@”?", true),
            ("approval required for ", "", "policy.reason.cautious_tool", "Allow “%@”?", true),
            ("workspace_auto profile requires approval for ", " outside workspace", "policy.reason.outside_workspace", "Running %@ outside the current workspace requires your approval.", true),
            ("workspace_auto profile requires approval for mutating mcp tool ", "", "policy.reason.mutating_mcp", "Running the external MCP tool %@ requires your approval.", true),
            ("workspace_auto profile requires approval for network tool ", "", "policy.reason.network_tool", "Network access via %@ requires your approval.", true),
            ("workspace_auto profile requires approval for destructive git action '", "'", "policy.reason.destructive_git", "Destructive Git action (%@) requires your approval.", false),
            ("workspace_auto profile requires approval for ", "", "policy.reason.cautious_tool", "Allow “%@”?", true),
            ("dangerous shell command (", ") requires approval", "policy.reason.dangerous_shell", "Potentially dangerous shell command (%@) requires your approval.", false),
            ("modifying protected workspace metadata '", "' requires approval", "policy.reason.protected_metadata", "Modifying protected workspace metadata (%@) requires your approval.", false),
            ("command failed inside workspace sandbox (", "). run outside sandbox?", "policy.reason.sandbox_escalation", "Command failed inside workspace sandbox (%@). Run outside sandbox?", false),
            ("sensitive file read requires confirmation: ", "", "policy.reason.sensitive_file", "Accessing sensitive file or secret (%@) requires your confirmation.", false),
            ("sensitive file access requires confirmation: ", "", "policy.reason.sensitive_file", "Accessing sensitive file or secret (%@) requires your confirmation.", false),
            ("outbound external send via '", "' requires confirmation", "policy.reason.outbound_send", "Sending data externally via %@ requires your confirmation.", true),
        ]
        for rule in affixRules {
            if lower.hasPrefix(rule.prefix) && (rule.suffix.isEmpty || lower.hasSuffix(rule.suffix)) {
                let inner = String(raw.dropFirst(rule.prefix.count).dropLast(rule.suffix.count))
                let arg = rule.localizeTool ? localizedTool(inner, fallback: fallbackTool, bundle: bundle) : inner
                return format(rule.key, fallback: rule.fallback, arg, bundle: bundle)
            }
        }
        if lower.hasPrefix("switch active workspace to '") {
            let start = raw.index(raw.startIndex, offsetBy: "switch active workspace to '".count)
            if let endQuote = raw.range(of: "'", range: start..<raw.endIndex) {
                return format(
                    "policy.reason.switch_workspace",
                    fallback: "Switch active workspace to %@ (grants read/write access inside this directory).",
                    String(raw[start..<endQuote.lowerBound]),
                    bundle: bundle
                )
            }
        }
        return raw
    }
}

/// Copying an approved command must not pick up explanatory prose or
/// additional execution settings. Both stay visible before a decision.
struct ApplePermissionCommandReview: View {
    let command: AppleToolDisplayName.CommandDetails
    let isHighRisk: Bool
    @Binding var copied: Bool
    var display: (String) -> String = { $0 }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ApplePermissionTargetPreviewBox(prefix: "$", value: display(command.text), isHighRisk: isHighRisk, copied: $copied)
            if let options = command.options {
                Text(verbatim: display(options))
                    .font(.subheadline.monospaced())
                    .foregroundStyle(.primary)
                    .textSelection(.enabled)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let note = command.note, !note.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Image(systemName: "text.quote").foregroundStyle(.secondary).accessibilityHidden(true)
                    Text(verbatim: display(note)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }
                .font(.subheadline)
                .foregroundStyle(.primary)
            }
        }
    }
}

enum ApplePermissionSummary {
    /// A preview of several lines is written for people. One line is only a path or an address,
    /// a command has its own view, and the rest is the tool and its arguments.
    nonisolated static func lines(_ preview: String?, tool: String) -> String? {
        guard let preview, preview.contains("\n"), !AppleToolDisplayName.isCommand(tool), !preview.hasPrefix(tool + " ") else { return nil }
        return preview
    }
}

struct ApplePermissionTargetPreviewBox: View {
    let prefix: String
    let value: String
    let isHighRisk: Bool
    @Binding var copied: Bool

    var body: some View {
        #if os(macOS)
        let danger = MacDesignColor.danger
        let success = MacDesignColor.success
        let secondary: Color = .secondary
        let fill = MacDesignColor.subtleFill
        let border = isHighRisk ? danger.opacity(0.24) : MacDesignColor.borderSubtle
        let copyBg = MacDesignColor.panel.opacity(0.85)
        let maxHeight: CGFloat = 132
        let copySize: CGFloat = 28
        #else
        let danger = DesignTokens.dangerColor
        let success = DesignTokens.successColor
        let secondary = DesignTokens.secondaryContentColor
        let fill = DesignTokens.rowFillColor
        let border = isHighRisk ? danger.opacity(0.26) : DesignTokens.borderColor
        let copyBg = DesignTokens.surfaceColor.opacity(0.9)
        let maxHeight: CGFloat = 128
        let copySize: CGFloat = 44
        #endif

        let previewRow = HStack(alignment: .top, spacing: 6) {
            Text(prefix)
                .font(.caption.monospaced().weight(.medium))
                .foregroundStyle(isHighRisk ? danger : secondary)
            Text(verbatim: value)
                .font(.subheadline.monospaced())
                .foregroundStyle(.primary)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.trailing, copySize + 4)

        return ZStack(alignment: .topTrailing) {
            ViewThatFits(in: .vertical) {
                previewRow
                ScrollView { previewRow }
            }
            .frame(maxHeight: maxHeight)

            Button {
                #if os(macOS)
                NSPasteboard.general.clearContents()
                NSPasteboard.general.setString(value, forType: .string)
                #else
                UIPasteboard.general.string = value
                NolaHaptics.selection()
                #endif
                copied = true
                Task { @MainActor in
                    try? await Task.sleep(for: .seconds(1.5))
                    copied = false
                }
            } label: {
                Image(systemName: copied ? "checkmark" : "doc.on.doc")
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(copied ? success : secondary)
                    .frame(width: 26, height: 26)
                    .background(copyBg, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .frame(width: copySize, height: copySize)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            #if os(macOS)
            .help(String(localized: "Copy"))
            #else
            .accessibilityLabel(copied
                ? NSLocalizedString("chat.permission.copied", value: "Copied", comment: "Copied target preview")
                : NSLocalizedString("chat.permission.copy", value: "Copy", comment: "Copy target preview"))
            .accessibilityIdentifier("chat.permission.copy_target")
            #endif
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 8)
        .background(fill, in: RoundedRectangle(cornerRadius: 9, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(border, lineWidth: 0.75)
        }
    }
}

/// Both handoff clients review the same redacted pending interaction. Keep the
/// controls outside the scrollable content so they do not disappear on resize.
struct AppleHandoffApproval: View {
    let pending: AppleRuntimePendingInteraction
    let onDecision: (Bool) -> Void
    @State private var copied = false

    var body: some View {
        let tool = pending.toolName ?? ""
        let title = AppleToolDisplayName.localized(tool) ?? tool
        let reason = pending.reason ?? ""
        let risk = pending.riskLevel == "high" || ApplePermissionRisk.isHighRisk(toolName: tool, reason: reason)
        let arguments = pending.approvalArgumentsText
        let canReview = !AppleToolDisplayName.isCommand(tool) || arguments?.isEmpty == false
        VStack(alignment: .leading, spacing: 8) {
            AppleInteractionScroll {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: risk ? "exclamationmark.triangle.fill" : "checkmark.shield")
                            .foregroundStyle(risk ? Color("NolaDanger") : Color.primary)
                        #if os(iOS)
                        Text("chat.host_tool.permission.title").font(.headline)
                        #else
                        Text("Allow this operation?").font(.headline)
                        #endif
                        if !title.isEmpty { Text(verbatim: title).font(.subheadline.weight(.medium)) }
                    }
                    if let command = AppleToolDisplayName.reviewedCommand(arguments ?? "", tool: tool) {
                        ApplePermissionCommandReview(command: command, isHighRisk: risk, copied: $copied)
                    } else if let summary = ApplePermissionSummary.lines(pending.targetPreview, tool: tool) {
                        Text(verbatim: summary).font(.subheadline).textSelection(.enabled)
                        if let arguments, !arguments.isEmpty {
                            #if os(iOS)
                            DisclosureGroup(String(localized: "history.detail.diagnostics", defaultValue: "Technical details")) {
                                Text(verbatim: arguments).font(.caption.monospaced()).textSelection(.enabled)
                            }
                            #else
                            DisclosureGroup(String(localized: "Technical details", table: "Chat")) {
                                Text(verbatim: arguments).font(.caption.monospaced()).textSelection(.enabled)
                            }
                            #endif
                        }
                    } else if let review = arguments ?? pending.targetPreview, !review.isEmpty {
                        Text(verbatim: review).font(.subheadline.monospaced()).textSelection(.enabled)
                    }
                    if !reason.isEmpty {
                        Text(verbatim: ApplePermissionReasonLocalizer.localized(reason, fallbackTool: title))
                            .font(.subheadline).textSelection(.enabled)
                    }
                    if !canReview {
                        #if os(iOS)
                        Text("host.permission.review_missing")
                        #else
                        Text(String(localized: "host.permission.review_missing", table: "Chat"))
                        #endif
                    }
                }
            }
            HStack(spacing: 8) {
                #if os(iOS)
                Button { onDecision(false) } label: {
                    Text("chat.host_tool.permission.reject").font(.subheadline.weight(.medium))
                }
                .buttonStyle(NolaSecondaryButtonStyle())
                Button { onDecision(true) } label: {
                    Text("chat.host_tool.permission.allow_once")
                        .font(.subheadline.weight(.semibold)).frame(maxWidth: .infinity)
                }
                .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 12))
                .accessibilityIdentifier("chat.handoff.approve")
                .disabled(!canReview)
                #else
                Button("Deny", role: .destructive) { onDecision(false) }
                Spacer()
                Button("Allow Once") { onDecision(true) }.disabled(!canReview)
                #endif
            }
        }
    }
}

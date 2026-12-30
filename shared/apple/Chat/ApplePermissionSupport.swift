// SPDX-License-Identifier: AGPL-3.0-only
// Shared words, target preview and handoff card of a permission request.

import SwiftUI
#if os(macOS)
import AppKit
#elseif os(iOS)
import UIKit
#endif

/// What a person reads before they allow a tool. Core writes it, so every client asks the same question.
nonisolated struct AppleApprovalWords {
    let title: String
    /// What the reason adds to the question, if anything.
    let explanation: String?
    let isHighRisk: Bool

    /// `label` is the name of the tool when the app knows a better one, such as the title a MCP server gave.
    init(tool: String, label: String? = nil, reason: String, arguments: String = "") {
        var request: [String: Any] = ["tool": tool, "reason": reason, "arguments": arguments, "locale": ComposerCommand.locale]
        if let label, !label.isEmpty { request["label"] = label }
        let words = appleCoreApprovalWords(request)
        title = words?["title"] as? String ?? label ?? tool
        explanation = words == nil ? (reason.isEmpty ? nil : reason) : words?["explanation"] as? String
        isHighRisk = words?["risk_level"] as? String == "high"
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
        let arguments = pending.approvalArgumentsText
        let words = AppleApprovalWords(tool: tool, reason: pending.reason ?? "", arguments: arguments ?? "")
        let risk = pending.riskLevel == "high" || words.isHighRisk
        let canReview = !AppleToolDisplayName.isCommand(tool) || arguments?.isEmpty == false
        VStack(alignment: .leading, spacing: 8) {
            AppleInteractionScroll {
                VStack(alignment: .leading, spacing: 8) {
                    HStack(spacing: 6) {
                        Image(systemName: risk ? "exclamationmark.triangle.fill" : "checkmark.shield")
                            .foregroundStyle(risk ? Color("NolaDanger") : Color.primary)
                        Text(verbatim: words.title).font(.headline)
                    }
                    if let command = AppleToolDisplayName.reviewedCommand(arguments ?? "", tool: tool) {
                        ApplePermissionCommandReview(command: command, isHighRisk: risk, copied: $copied)
                    } else if let summary = ApplePermissionSummary.lines(pending.targetPreview, tool: tool) {
                        Text(verbatim: summary).font(.subheadline).textSelection(.enabled)
                        if let arguments, !arguments.isEmpty {
                            #if os(iOS)
                            let detailsLabel = String(localized: "history.detail.diagnostics", defaultValue: "Technical details")
                            #else
                            let detailsLabel = String(localized: "Technical details", table: "Chat")
                            #endif
                            DisclosureGroup(detailsLabel) {
                                Text(verbatim: arguments).font(.caption.monospaced()).textSelection(.enabled)
                            }
                            .disclosureGroupStyle(AppleFullRowDisclosureStyle())
                        }
                    } else if let review = arguments ?? pending.targetPreview, !review.isEmpty {
                        Text(verbatim: review).font(.subheadline.monospaced()).textSelection(.enabled)
                    }
                    if let explanation = words.explanation {
                        Text(verbatim: explanation).font(.subheadline).textSelection(.enabled)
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

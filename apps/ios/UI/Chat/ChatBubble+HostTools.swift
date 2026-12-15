// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Host tool event cards, screenshots, text reader, detail projection, stall presentation, and artifact image preview for ChatBubble.
//
import SwiftUI
import UIKit

struct HostToolEventsView: View {
    let events: [HostAgentToolEvent]
    let activities: [AgentTraceActivity]
    let canonicalTools: [IOSConversationProjectionV1.ToolPart]
    let pendingPermissionRequest: HostAgentPermissionRequest?
    let onPermissionDecision: (String, HostAgentPermissionDecision) -> Void
    @State private var expanded: Bool

    init(
        events: [HostAgentToolEvent],
        activities: [AgentTraceActivity],
        canonicalTools: [IOSConversationProjectionV1.ToolPart] = [],
        pendingPermissionRequest: HostAgentPermissionRequest?,
        onPermissionDecision: @escaping (String, HostAgentPermissionDecision) -> Void,
        expandedByDefault: Bool
    ) {
        self.events = events
        self.activities = activities
        self.canonicalTools = canonicalTools
        self.pendingPermissionRequest = pendingPermissionRequest
        self.onPermissionDecision = onPermissionDecision
        _expanded = State(initialValue: expandedByDefault)
    }

    private var visibleCanonicalTools: [IOSConversationProjectionV1.ToolPart] {
        canonicalTools.filter { tool in events.contains { $0.id == tool.toolCallID } }
    }

    private var activityStatus: String {
        let permissionRequired = events.filter { $0.status == .permissionRequired }.count
        let running = events.filter { event in
            event.status == .running && canonicalTools.first(where: { $0.toolCallID == event.id }).map { $0.state == .running } != false
        }.count
        let failed = events.filter { $0.status == .failed }.count
        let cancelled = events.filter { $0.status == .cancelled }.count
        if permissionRequired > 0 {
            return NSLocalizedString(
                "chat.host_tool.status.permission_required",
                value: "Confirmation required",
                comment: "Tool permission confirmation status"
            )
        }
        if visibleCanonicalTools.contains(where: { $0.state == .waitingForInput }) {
            return NSLocalizedString("chat.host_tool.status.waiting_input", value: "Input required", comment: "Tool waits for user input")
        }
        if running > 0 {
            return String(format: NSLocalizedString("chat.tool_activity.running_format", value: "%d running", comment: "Running tool count"), running)
        }
        if visibleCanonicalTools.contains(where: { $0.state == .pending }) {
            return NSLocalizedString("chat.host_tool.status.pending", value: "Pending", comment: "Tool is queued")
        }
        if failed > 0 {
            return String(format: NSLocalizedString("chat.tool_activity.failed_format", value: "%d failed", comment: "Failed tool count"), failed)
        }
        if cancelled > 0 {
            return String(format: NSLocalizedString("chat.tool_activity.cancelled_format", value: "%d cancelled", comment: "Cancelled tool count"), cancelled)
        }
        let sealed = visibleCanonicalTools.filter { $0.state == .sealed }.count
        if sealed == events.count && sealed > 0 {
            return NSLocalizedString("chat.host_tool.status.sealed", value: "Sealed", comment: "Activity is sealed, not necessarily successful")
        }
        return String(format: NSLocalizedString("chat.tool_activity.completed_format", value: "%d completed", comment: "Completed tool count"), events.count - sealed)
    }

    private var activityTint: Color {
        if events.contains(where: { $0.status == .permissionRequired }) { return .orange }
        if events.contains(where: { $0.status == .running }) { return DesignTokens.primaryColor }
        if events.contains(where: { $0.status == .failed }) { return DesignTokens.dangerColor }
        if events.contains(where: { $0.status == .cancelled }) { return .secondary }
        return DesignTokens.successColor
    }

    var body: some View {
        DisclosureGroup(isExpanded: $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(events) { event in
                    HostToolEventCard(
                        event: event,
                        activity: activities.first(where: { $0.spanId == event.id }),
                        canonicalTool: canonicalTools.first { $0.toolCallID == event.id }
                    )
                    .nolaDisclosureTransition()
                }
            }
        } label: {
            HStack(spacing: 8) {
                    Image(systemName: "wrench.and.screwdriver")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(DesignTokens.primaryColor)
                    Text(NSLocalizedString("chat.tool_activity", value: "Tool activity", comment: "Tool activity group title"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.primary)
                    Spacer(minLength: 0)
                    Text(activityStatus)
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(activityTint)
            }
            .padding(.horizontal, 4)
            .padding(.vertical, 6)
            .accessibilityValue(activityStatus)
            .accessibilityIdentifier("chat.assistant.tools.toggle")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle())
        .animation(DesignTokens.disclosureAnimation, value: expanded)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.assistant.tools")

        // A current challenge stays actionable even when the tool group is
        // collapsed. Historical tool metadata is never approval authority.
        if let pendingPermissionRequest {
            HostPermissionDecisionCard(request: pendingPermissionRequest, onPermissionDecision: onPermissionDecision)
        }
    }
}

private struct HostToolScreenshotView: View {
    @Environment(\.iosHostScreenshotPinnedSHA256) private var boundPinnedSHA256
    let screenshotURL: URL
    @State private var imageData: Data?
    @State private var loadFailed = false

    var body: some View {
        Link(destination: screenshotURL) {
            content
                .frame(maxHeight: 220)
                .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
        }
        .task(id: screenshotURL) {
            await loadImageIfNeeded()
        }
    }

    @ViewBuilder
    private var content: some View {
        if let imageData, let image = UIImage(data: imageData) {
            Image(uiImage: image)
                .resizable()
                .scaledToFit()
        } else if loadFailed {
            Label(NSLocalizedString("chat.host_tool.open_screenshot", value: "打开截图", comment: "Open screenshot label"), systemImage: "photo")
                .font(.caption)
        } else {
            HStack(spacing: 8) {
                ProgressView().scaleEffect(0.65)
                Text(NSLocalizedString("chat.host_tool.loading_screenshot", value: "加载截图…", comment: "Loading screenshot text"))
            }
            .font(.caption)
        }
    }

    @MainActor
    private func loadImageIfNeeded() async {
        guard imageData == nil else { return }
        let url = screenshotURL
        let boundPin = boundPinnedSHA256
        do {
            let resolved: (pin: String?, token: String?) = await Task.detached(priority: .userInitiated) {
                guard let scheme = url.scheme?.lowercased(),
                      let host = url.host?.lowercased() else {
                    return (boundPin, nil)
                }
                let matched = ModelSelectionManager.getAvailableModels().first(where: { model in
                    guard model.isWebBackend,
                          let base = model.baseURL.flatMap(URL.init(string:)) else { return false }
                    return base.scheme?.lowercased() == scheme
                        && base.host?.lowercased() == host
                        && base.port == url.port
                })
                let pin = boundPin ?? matched?.tlsCertificateSHA256
                var token = matched?.resolvedAPIKey?.trimmingCharacters(in: .whitespacesAndNewlines)
                if token?.isEmpty != false {
                    var originComponents = URLComponents()
                    originComponents.scheme = scheme
                    originComponents.host = host
                    originComponents.port = url.port
                    if let originURL = originComponents.url,
                       ModelSelectionManager.pairedWebHostIdentity(for: originURL) != nil {
                        token = ModelSelectionManager.webHostToken(for: originURL.absoluteString)?
                            .trimmingCharacters(in: .whitespacesAndNewlines)
                    }
                }
                return (pin, token?.isEmpty == false ? token : nil)
            }.value
            imageData = try await WebAgentProvider.fetchHostResource(
                from: url,
                token: resolved.token,
                pinnedCertificateSHA256: resolved.pin
            )
            loadFailed = false
        } catch {
            loadFailed = true
        }
    }
}

struct HostToolEventCard: View {
    let event: HostAgentToolEvent
    let activity: AgentTraceActivity?
    var canonicalTool: IOSConversationProjectionV1.ToolPart? = nil
    var readingExpansion: Binding<Bool>? = nil
    var technicalReadingExpansion: Binding<Bool>? = nil
    var readingSelection: Binding<HostToolTextSnapshot?>? = nil
    // Keep the action and summary readable without opening raw diagnostics.
    @State private var expanded: Bool = false
    @State private var technicalExpanded: Bool = false
    @State private var readerSelection: HostToolTextSnapshot?

    private var displayName: String {
        if let tool = canonicalTool {
            if event.containsSensitiveData && tool.capabilityID == "tool_search" {
                return localizedHostToolDisplayName(tool.capabilityID)
            }
            if let title = tool.localizedActionTitle {
                return HostAgentToolEvent.redactSensitiveContent(title)
            }
            if let title = AppleToolDisplayName.localized(tool.capabilityID, title: tool.title) { return title }
            if !tool.title.isEmpty { return tool.title }
        }
        return localizedHostToolDisplayName(event.name)
    }

    private var details: ChatToolDetailProjection {
        ChatToolDetailProjection(event: event, activity: activity, canonicalTool: canonicalTool)
    }

    private var iconName: String {
        let normalized = event.name
            .trimmingCharacters(in: .whitespacesAndNewlines)
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
        if normalized == "pty_screenshot" { return "camera.viewfinder" }
        if normalized == "pty_exec" || normalized == "pty_write" || normalized == "pty_close" { return "terminal" }
        if event.isBrowserTool { return "globe.badge.chevron.backward" }
        if event.isComputerTool { return "display.and.arrow.down" }
        return "wrench.and.screwdriver"
    }

    private var semanticStatusIconName: String {
        if canonicalTool?.state == .waitingForInput || event.status == .permissionRequired {
            return "hand.raised.fill"
        }
        switch event.status {
        case .succeeded: return "checkmark.circle.fill"
        case .failed: return "xmark.circle.fill"
        case .cancelled: return "minus.circle.fill"
        case .running: return iconName
        case .permissionRequired: return "hand.raised.fill"
        }
    }

    private var shortStatusBadgeText: String {
        if event.status == .failed {
            return NSLocalizedString("chat.step.failed", value: "Failed", comment: "Failed tool badge")
        }
        return statusText
    }

    private var tint: Color {
        if canonicalTool?.state == .sealed || canonicalTool?.state == .pending { return .secondary }
        if canonicalTool?.state == .waitingForInput { return DesignTokens.warningColor }
        switch event.status {
        case .running: return DesignTokens.infoColor
        case .succeeded: return DesignTokens.successColor
        case .failed: return DesignTokens.dangerColor
        case .cancelled: return .secondary
        case .permissionRequired: return DesignTokens.warningColor
        }
    }

    private var statusText: String {
        switch canonicalTool?.state {
        case .pending:
            return NSLocalizedString("chat.host_tool.status.pending", value: "Pending", comment: "Tool is queued")
        case .waitingForInput:
            return NSLocalizedString("chat.host_tool.status.waiting_input", value: "Input required", comment: "Tool waits for user input")
        case .sealed:
            return NSLocalizedString("chat.host_tool.status.sealed", value: "Sealed", comment: "Activity is sealed, not necessarily successful")
        default: break
        }
        switch event.status {
        case .running: return NSLocalizedString("chat.host_tool.status.running", value: "Running", comment: "Host tool running status")
        case .succeeded: return NSLocalizedString("chat.host_tool.status.succeeded", value: "Completed", comment: "Host tool succeeded status")
        case .failed:
            let reason = failureReason
            let prefix = NSLocalizedString("chat.host_tool.status.failed_prefix", value: "Failed:", comment: "Host tool failed prefix")
            return reason.isEmpty
                ? NSLocalizedString("chat.host_tool.status.failed_no_reason", value: "Failed: no reason returned", comment: "Host tool failed without reason")
                : "\(prefix)\(reason)"
        case .cancelled:
            return NSLocalizedString("chat.host_tool.status.cancelled", value: "Cancelled", comment: "Host tool cancelled status")
        case .permissionRequired: return NSLocalizedString("chat.host_tool.status.permission_required", value: "Confirmation required", comment: "Host tool permission required status")
        }
    }

    private var failureReason: String {
        guard event.status == .failed else { return "" }
        let candidates = [event.redactedDisplay, event.redactedText]
        for candidate in candidates {
            let normalized = candidate
                .replacingOccurrences(of: "\\s+", with: " ", options: .regularExpression)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            guard !normalized.isEmpty else { continue }
            let withoutPrefix = normalized
                .replacingOccurrences(of: "^(\\u5931\\u8d25|Failed)[：:]", with: "", options: .regularExpression)
                .trimmingCharacters(in: .whitespacesAndNewlines)
            return String(withoutPrefix.prefix(90))
        }
        return ""
    }

    private var summary: String {
        if let summary = canonicalTool?.localizedResultSummary ?? canonicalTool?.summary { return HostAgentToolEvent.redactSensitiveContent(summary) }
        if isFilePayloadEvent {
            return resourceSummary.isEmpty ? displayName : resourceSummary
        }
        if !event.redactedDisplay.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return preview(event.redactedDisplay, limit: 180)
        }
        if let title = event.pageTitle, !title.isEmpty {
            return title
        }
        if let filename = event.downloadFilename, !filename.isEmpty {
            return filename
        }
        if !event.redactedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return String(event.redactedText.trimmingCharacters(in: .whitespacesAndNewlines).prefix(180))
        }
        if !event.redactedArgsPreview.isEmpty {
            return event.redactedArgsPreview
        }
        return displayName
    }

    private var isFilePayloadEvent: Bool {
        if !details.resources.isEmpty || !fileOperationSummary.isEmpty {
            return true
        }
        let normalized = event.name
            .lowercased()
            .replacingOccurrences(of: "-", with: "_")
        return [
            "read_file", "write_file", "edit_file", "apply_patch",
            "create_file", "delete_file", "move_file", "copy_file",
            "notebook", "document", "spreadsheet", "presentation",
        ].contains { normalized.contains($0) }
    }

    private var resourceSummary: String {
        let projected = details.resources
            .prefix(6)
            .map { "\($0.operationLabel) · \($0.displayName)" }
            .joined(separator: "\n")
        return projected.isEmpty ? fileOperationSummary : projected
    }

    private static let fileOperationPathRegex = try? NSRegularExpression(
        pattern: #"(?i)(?:\"|\b)path(?:\"|\b)\s*[:=]\s*[\"']?([^,}\n\"']+)"#
    )

    private var fileOperationSummary: String {
        let source = event.redactedArgsPreview
        guard !source.isEmpty, let regex = Self.fileOperationPathRegex else { return "" }
        let range = NSRange(source.startIndex..<source.endIndex, in: source)
        let paths = regex.matches(in: source, range: range).compactMap { match -> String? in
            guard match.numberOfRanges > 1,
                  let pathRange = Range(match.range(at: 1), in: source) else { return nil }
            return String(source[pathRange]).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        let uniquePaths = Array(NSOrderedSet(array: paths).compactMap { $0 as? String }).prefix(6)
        guard !uniquePaths.isEmpty else { return "" }
        return uniquePaths.joined(separator: "\n")
    }

    private var downloadLabel: String {
        if let filename = event.downloadFilename?.trimmingCharacters(in: .whitespacesAndNewlines),
           !filename.isEmpty {
            return filename
        }
        return NSLocalizedString("chat.host_tool.open_download", value: "打开下载文件", comment: "Open download label")
    }

    @ViewBuilder private var canonicalDetails: some View {
        if let tool = canonicalTool, !event.containsSensitiveData {
            let origin = tool.origin
            Text([origin.kind, origin.providerTitle, origin.providerId, origin.namespace].compactMap { $0 }.joined(separator: " · "))
                .font(.caption2).foregroundStyle(.secondary)
            if let summary = tool.localizedResultSummary ?? tool.summary, !details.result.isEmpty, summary != details.result, tool.summary != tool.outputPreview {
                toolTextBlock(title: String(localized: "chat.host_tool.summary"),
                              text: HostAgentToolEvent.redactSensitiveContent(summary),
                              identifier: "chat.assistant.tool.summary.\(event.id)")
            }
            if let preview = tool.localizedResultSummary ?? tool.outputPreview, tool.output != nil, preview != details.result {
                toolTextBlock(title: NSLocalizedString("chat.host_tool.preview", value: "Preview", comment: "Independent tool preview"),
                              text: preview, identifier: "chat.assistant.tool.preview.\(event.id)")
            }
            if let permission = tool.permission {
                Text([permission.permissionDomain, permission.decision, permission.rationale].compactMap { $0 }.joined(separator: " · "))
                    .font(.caption2).foregroundStyle(.secondary)
            }
            if let started = tool.startedAtMs {
                Text(ChatToolTimestampFormatter.format(startedAtMs: started, finishedAtMs: tool.finishedAtMs))
                    .font(.caption2).foregroundStyle(.secondary).monospacedDigit()
            }
            // fullOutput is an owner descriptor only. No path, read or permission action.
        }
    }

    var body: some View {
        DisclosureGroup(isExpanded: readingExpansion ?? $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                if !event.containsSensitiveData {
                    let resultTitle = String(localized: "chat.host_tool.result")
                    let inputTitle = String(localized: "chat.host_tool.args")
                    let fallback = (canonicalTool?.localizedResultSummary ?? canonicalTool?.summary).map { HostAgentToolEvent.redactSensitiveContent($0) } ?? event.redactedDisplay
                    let output = details.result.isEmpty ? fallback : details.result
                    AppleToolPayload(outputTitle: resultTitle, inputTitle: inputTitle,
                                     hasOutput: !output.isEmpty, hasInput: !details.arguments.isEmpty) {
                        toolTextBlock(title: resultTitle, text: output,
                                      identifier: "chat.assistant.tool.result.\(event.id)", embedded: true, failed: event.status == .failed)
                    } input: {
                        toolTextBlock(title: inputTitle, text: details.arguments,
                                      identifier: "chat.assistant.tool.arguments.\(event.id)", embedded: true)
                    }
                }
                if let tool = canonicalTool, !event.containsSensitiveData {
                    ForEach(Array(tool.artifacts.enumerated()), id: \.offset) { _, artifact in
                        VStack(alignment: .leading, spacing: 4) {
                            ChatArtifactImagePreview(uri: artifact.uri, mimeType: artifact.mimeType)
                            Text(artifact.name).font(.caption2.weight(.semibold))
                            Text([artifact.operation, artifact.mimeType].compactMap { $0 }.joined(separator: " · "))
                                .font(.caption2).foregroundStyle(.secondary)
                            // Descriptors are not authority to open a host path.
                            Text(artifact.uri).font(.caption2.monospaced()).textSelection(.enabled)
                        }
                    }
                }
                if event.containsSensitiveData {
                    Label(NSLocalizedString("chat.host_tool.sensitive_result_hidden", value: "结果可能包含账号、OAuth、Token 或 Secret，敏感内容和截图已在 iOS 端隐藏。", comment: "Sensitive result hidden warning"), systemImage: "lock.shield")
                        .font(.caption2)
                        .foregroundColor(DesignTokens.warningColor)
                } else if let screenshotURL = AppleInlineReferenceStyle.safeWebURL(event.screenshotURL) {
                    if event.isComputerTool {
                        Label(NSLocalizedString("chat.host_tool.computer_screenshot_hint", value: "这是宿主机桌面的截图，不是当前 iPhone 屏幕。", comment: "Computer-use screenshot hint"), systemImage: "display")
                            .font(.caption2)
                            .foregroundColor(.secondary)
                    }
                    HostToolScreenshotView(screenshotURL: screenshotURL)
                }

                let screenshotWarning = event.redactedScreenshotWarning.trimmingCharacters(in: .whitespacesAndNewlines)
                if !screenshotWarning.isEmpty {
                    Label(
                        String(format: NSLocalizedString("chat.host_tool.screenshot_warning", value: "截图保存提示：%@", comment: "Screenshot warning"), screenshotWarning),
                        systemImage: "exclamationmark.triangle"
                    )
                    .font(.caption2)
                    .foregroundColor(DesignTokens.warningColor)
                }

                if !event.containsSensitiveData, let finalURL = AppleInlineReferenceStyle.safeWebURL(event.finalURL) {
                    Link(destination: finalURL) {
                        Label(finalURL.absoluteString, systemImage: "link")
                            .font(.caption)
                            .lineLimit(2)
                    }
                }

                if !event.containsSensitiveData, let downloadURL = AppleInlineReferenceStyle.safeWebURL(event.downloadURL) {
                    Link(destination: downloadURL) {
                        Label(downloadLabel, systemImage: "arrow.down.circle")
                            .font(.caption)
                            .lineLimit(2)
                    }
                }

                if !event.containsSensitiveData, !details.resources.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(NSLocalizedString("chat.host_tool.files", value: "Files", comment: "Files affected by a tool call"))
                            .font(.caption2.weight(.semibold))
                            .foregroundColor(.secondary)
                        ForEach(details.resources) { resource in
                            HStack(alignment: .top, spacing: 7) {
                                Image(systemName: resource.iconName)
                                    .font(.caption2)
                                    .foregroundStyle(tint)
                                    .frame(width: 14)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(resource.displayName)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    Text(resource.operationLabel)
                                        .font(.caption2)
                                        .foregroundStyle(.secondary)
                                    Text(resource.uri)
                                        .font(.caption2.monospaced())
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                }
                            }
                        }
                    }
                    .padding(8)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
                            .fill(DesignTokens.rowFillColor)
                    )
                    .accessibilityIdentifier("chat.assistant.tool.resources.\(event.id)")
                } else if !event.containsSensitiveData, !fileOperationSummary.isEmpty,
                          fileOperationSummary != summary || event.status == .failed || fileOperationSummary.count > 40 || fileOperationSummary.contains("\n") {
                    toolTextBlock(
                        title: NSLocalizedString("chat.host_tool.files", value: "Files", comment: "Files affected by a tool call"),
                        text: fileOperationSummary,
                        identifier: "chat.assistant.tool.resources.\(event.id)"
                    )
                }

                if canonicalTool != nil && !event.containsSensitiveData {
                    DisclosureGroup(isExpanded: technicalReadingExpansion ?? $technicalExpanded) {
                        canonicalDetails
                    } label: {
                        Text(NSLocalizedString("scheduled.run_detail.technical.title", value: "Technical details", comment: "Technical details"))
                            .font(.caption).foregroundStyle(.secondary)
                            .accessibilityIdentifier("chat.assistant.tool.technical.\(event.id)")
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true, isPlain: true))
                }
            }
            .padding(.horizontal, DesignTokens.spacing_sm)
            .padding(.leading, 18 + 9)
        } label: {
            HStack(alignment: .top, spacing: 9) {
                if event.status == .running && (canonicalTool == nil || canonicalTool?.state == .running) {
                    ProgressView()
                        .scaleEffect(0.62)
                        .tint(DesignTokens.infoColor)
                        .frame(width: 18, height: 18)
                } else {
                    Image(systemName: semanticStatusIconName)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundColor(tint)
                        .frame(width: 18, height: 18)
                }
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(displayName)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                        Spacer(minLength: 6)
                        Text(shortStatusBadgeText)
                            .font(.caption2.weight(.semibold))
                            .foregroundColor(tint)
                            .fixedSize(horizontal: true, vertical: false)
                    }
                    if !event.containsSensitiveData && event.status == .failed && !failureReason.isEmpty {
                        Text(failureReason)
                            .font(.caption)
                            .foregroundColor(DesignTokens.dangerColor)
                            .lineLimit(2)
                    } else if !event.containsSensitiveData && !summary.isEmpty && summary != displayName {
                        Text(summary)
                            .font(.caption)
                            .foregroundColor(.secondary)
                            .lineLimit(2)
                    }
                }
            }
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("chat.assistant.tool.\(event.id)")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true, isPlain: true))
        .onChange(of: event.id) { _, _ in readerSelection = nil }
        .fullScreenCover(item: readingSelection == nil ? $readerSelection : .constant(nil)) { selection in
            HostToolTextReader(snapshot: selection, onClose: { readerSelection = nil })
        }
    }

    private func toolTextBlock(
        title: String,
        text: String,
        identifier: String,
        embedded: Bool = false,
        failed: Bool = false
    ) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if !embedded {
                Text(title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
            }
            if ChatToolTextPresentation.needsReader(text) {
                Button(NSLocalizedString("chat.tool_reader.open", comment: "Open text reader")) {
                    if let readingSelection { readingSelection.wrappedValue = HostToolTextSnapshot(title: title, text: text) }
                    else { readerSelection = HostToolTextSnapshot(title: title, text: text) }
                }
                .font(.caption)
                .frame(minHeight: 44)
                .accessibilityIdentifier(identifier + ".reader")
            }
            let content = Text(verbatim: preview(text))
                .font(.caption.monospaced())
                .foregroundStyle(failed ? DesignTokens.dangerColor : DesignTokens.contentColor)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            ViewThatFits(in: .vertical) {
                content
                ScrollView { content }
            }
            .frame(maxHeight: 180, alignment: .topLeading)
        }
        .padding(embedded ? 0 : 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(
            RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
                .fill(embedded ? Color.clear : DesignTokens.rowFillColor)
        )
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }

    private func preview(_ text: String) -> String {
        preview(text, limit: ChatToolTextPresentation.previewLimit)
    }

    private func preview(_ text: String, limit: Int) -> String {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard trimmed.count > limit else { return trimmed }
        return String(trimmed.prefix(limit)) + "\n…"
    }
}

struct IOSMessageToolReaderSelection: Identifiable {
    let key: IOSMessagePartReadingKey
    let snapshot: HostToolTextSnapshot
    var id: UUID { snapshot.id }
}

struct HostToolTextSnapshot: Identifiable {
    let id = UUID()
    let title: String
    let text: String
}

struct HostToolTextReader: View {
    let snapshot: HostToolTextSnapshot
    let onClose: () -> Void

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(NSLocalizedString("chat.tool_reader.snapshot", comment: "Text reader snapshot notice"))
                        .font(.caption).foregroundStyle(.secondary)
                    Text(verbatim: snapshot.text)
                        .font(.system(.body, design: .monospaced))
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                }
                .padding()
            }
            .navigationTitle(snapshot.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(NSLocalizedString("common.close", comment: "Close"), action: onClose)
                }
                ToolbarItem(placement: .primaryAction) {
                    Button(NSLocalizedString("common.copy", comment: "Copy")) { UIPasteboard.general.string = snapshot.text }
                }
            }
        }
        .accessibilityIdentifier("chat.assistant.tool.reader")
    }
}

enum ChatToolTextPresentation {
    static let previewLimit = 1200
    static func needsReader(_ text: String) -> Bool { text.count > previewLimit }
}


func localizedHostToolDisplayName(_ rawName: String) -> String {
    if rawName == "tool_search" { return NSLocalizedString("chat.execution.stage.toolLookup.group", comment: "Find tools") }
    if let label = AppleToolDisplayName.localized(rawName) { return label }
    let normalized = rawName
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
        .replacingOccurrences(of: "-", with: "_")
    let key: String
    let fallback: String
    switch normalized {
    case "pty_exec":
        (key, fallback) = ("chat.host_tool.name.pty_exec", "Run terminal command")
    case "pty_write":
        (key, fallback) = ("chat.host_tool.name.pty_write", "Write to terminal")
    case "pty_screenshot":
        (key, fallback) = ("chat.host_tool.name.pty_screenshot", "Capture terminal")
    case "pty_close":
        (key, fallback) = ("chat.host_tool.name.pty_close", "Close terminal")
    case "bash", "shell", "run_command", "execute_command", "bash_command_review",
         "bash_background_status", "bash_background_wait", "bash_background_stop", "terminal_input":
        (key, fallback) = ("chat.host_tool.name.command", "Run command")
    case "read_file", "read_text_file", "read_many_files", "notebook_read", "file_outline", "read_symbol", "device_read_file":
        (key, fallback) = ("chat.host_tool.name.read_file", "Read file")
    case "write_file", "create_file", "device_write_file":
        (key, fallback) = ("chat.host_tool.name.write_file", "Write file")
    case "edit_file", "edit_file_lines", "multi_edit_file", "notebook_edit", "apply_patch", "replace_text",
         "replace_symbol_body", "replace_in_files", "rename_symbol", "format_files", "move_file":
        (key, fallback) = ("chat.host_tool.name.edit_file", "Edit file")
    case "delete_file", "remove_file":
        (key, fallback) = ("chat.host_tool.name.delete_file", "Delete file")
    case "list_dir", "list_directory", "file_tree", "find_files", "find_up":
        (key, fallback) = ("chat.host_tool.name.list_folder", "List folder")
    case "project_overview", "repo_map":
        (key, fallback) = ("chat.host_tool.name.project_overview", "Inspect project overview")
    case "codebase_search", "codebase_text_search", "codebase_trace", "codebase_read_symbol":
        (key, fallback) = ("chat.host_tool.name.search_files", "Search files")
    case "codebase_index", "codebase_index_status", "codebase_projects", "codebase_architecture",
         "codebase_query", "codebase_schema", "codebase_check_coverage", "codebase_changed_impact",
         "codebase_delete_index", "codebase_adr", "codebase_ingest_traces":
        (key, fallback) = ("chat.host_tool.name.workspace", "Inspect workspace")
    case "grep", "glob", "search_files", "ripgrep", "code_search", "workspace_symbols", "symbol_search",
         "implementation_search", "code_navigation", "language_service_query", "language_service_list", "call_graph", "failure_context", "failure_triage",
         "file_dependencies", "related_files", "document_search":
        (key, fallback) = ("chat.host_tool.name.search_files", "Search files")
    case "workspace_status", "code_diagnostics", "coding_conventions", "instruction_context",
         "agent_context", "command_context", "agent_config_context", "ci_context", "context_pack", "focused_context",
         "impact_analysis", "validation_plan", "test_context", "format_plan",
         "verification_review", "handoff_context", "workspace_checkpoint":
        (key, fallback) = ("chat.host_tool.name.workspace", "Inspect workspace")
    case "github_skill_find", "device_github_skill_find":
        (key, fallback) = ("chat.host_tool.name.find_skill", "Find a GitHub skill")
    case "github_skill_install", "device_github_skill_install":
        (key, fallback) = ("chat.host_tool.name.install_skill", "Install and enable skill")
    case "device_skill_read_resource":
        (key, fallback) = ("chat.host_tool.name.read_skill_resource", "Read skill resource")
    case "skill", "skill_context":
        (key, fallback) = ("chat.host_tool.name.skill", "Use skill")
    case "git_diff", "change_review", "diff_review", "changed_symbols", "git_history", "git_blame", "git_show":
        (key, fallback) = ("chat.host_tool.name.changes", "Inspect changes")
    case "web_search":
        (key, fallback) = ("chat.host_tool.name.web_search", "Search web")
    case "web_fetch", "fetch_url":
        (key, fallback) = ("chat.host_tool.name.web_read", "Read webpage")
    case "tool_search":
        (key, fallback) = ("chat.host_tool.name.search_tools", "Search tools")
    case "tool_output", "tool_output_list", "tool_output_read", "tool_output_search", "tool_output_find":
        (key, fallback) = ("chat.host_tool.name.read_output", "Read tool output")
    case _ where coreToolPresentationMeta(rawName)?.displayCategory == "read_output":
        (key, fallback) = ("chat.host_tool.name.read_output", "Read tool output")
    case _ where coreToolPresentationMeta(rawName)?.displayCategory == "search_tools":
        (key, fallback) = ("chat.host_tool.name.search_tools", "Search tools")
    case "memory_save", "memory_search":
        (key, fallback) = ("chat.host_tool.name.memory", "Manage memory")
    case "spawn_agent", "nola_orchestrate", "task_create", "task_update", "task_list", "task_get", "task_watch":
        (key, fallback) = ("chat.host_tool.name.subtask", "Run subtask")
    case "goal_complete":
        (key, fallback) = ("chat.host_tool.name.goal_complete", "Complete goal")
    case "ask_user_question":
        (key, fallback) = ("chat.host_tool.name.ask_user", "Request user input")
    case "list_mcp_resources":
        (key, fallback) = ("chat.host_tool.name.mcp_list", "List MCP resources")
    case "read_mcp_resource":
        (key, fallback) = ("chat.host_tool.name.mcp_read", "Read MCP resource")
    case "list_tasks", "read_task", "wait_task", "stop_task":
        (key, fallback) = ("chat.host_tool.name.background", "Background task")
    case "propose_agent_plan", "update_agent_todos", "agent_plan_file":
        (key, fallback) = ("chat.host_tool.name.plan", "Update plan")
    case "system_time":
        (key, fallback) = ("chat.host_tool.name.time", "Read system time")
    case "device_clipboard_read", "device_clipboard_write":
        (key, fallback) = ("chat.host_tool.name.clipboard", "Use clipboard")
    case "device_search_calendar_events", "search_calendar_events":
        (key, fallback) = ("chat.host_tool.name.search_calendar", "Search calendar")
    case "device_create_calendar_event", "create_calendar_event":
        (key, fallback) = ("chat.host_tool.name.create_calendar_event", "Create calendar event")
    case "search_reminders":
        (key, fallback) = ("chat.host_tool.name.search_reminders", "Search reminders")
    case "create_reminder":
        (key, fallback) = ("chat.host_tool.name.create_reminder", "Create reminder")
    case "update_reminder":
        (key, fallback) = ("chat.host_tool.name.update_reminder", "Update reminder")
    case "device_get_location":
        (key, fallback) = ("chat.host_tool.name.location", "Read location")
    default:
        if normalized.hasPrefix("chrome_") || normalized.hasPrefix("browser_") {
            (key, fallback) = ("chat.host_tool.name.browser", "Control browser")
        } else if normalized.hasPrefix("computer_") {
            (key, fallback) = ("chat.host_tool.name.computer", "Control computer")
        } else if normalized.hasPrefix("skill_") {
            (key, fallback) = ("chat.host_tool.name.skill", "Use skill")
        } else if normalized.hasPrefix("mcp_") {
            (key, fallback) = ("chat.host_tool.name.mcp", "Call MCP")
        } else if normalized.hasPrefix("background_") {
            (key, fallback) = ("chat.host_tool.name.background", "Background task")
        } else if normalized.isEmpty {
            return NSLocalizedString("chat.host_tool.name.generic", value: "Tool", comment: "Generic tool display name")
        } else {
            return String(
                format: NSLocalizedString("chat.host_tool.name.unknown_format", value: "Tool · %@", comment: "Unknown tool display name"),
                rawName.trimmingCharacters(in: .whitespacesAndNewlines)
            )
        }
    }
    return NSLocalizedString(key, value: fallback, comment: "Localized tool display name")
}


struct ChatToolDetailProjection: Equatable {
    struct Resource: Identifiable, Equatable {
        let uri: String
        let operation: AgentTraceResourceOperation
        let displayName: String

        var id: String { "\(operation.rawValue):\(uri)" }

        var iconName: String {
            switch operation {
            case .unknown: return "questionmark.circle"
            case .read: return "doc.text.magnifyingglass"
            case .create: return "doc.badge.plus"
            case .update: return "pencil"
            case .delete: return "trash"
            case .execute: return "terminal"
            case .open: return "arrow.up.right.square"
            case .search: return "magnifyingglass"
            }
        }

        var operationLabel: String {
            let key = "chat.host_tool.resource.operation.\(operation.rawValue)"
            return NSLocalizedString(
                key,
                value: operation.rawValue.capitalized,
                comment: "Operation performed on a tool resource"
            )
        }
    }

    let arguments: String
    let resources: [Resource]
    let result: String

    init(event: HostAgentToolEvent, activity: AgentTraceActivity?,
         canonicalTool: IOSConversationProjectionV1.ToolPart? = nil) {
        if let canonicalTool {
            arguments = HostAgentToolEvent.redactSensitiveContent(canonicalTool.input.displayText)
            result = HostAgentToolEvent.redactSensitiveContent(
                canonicalTool.output?.displayText ?? canonicalTool.localizedResultSummary ?? canonicalTool.outputPreview ?? ""
            )
            resources = canonicalTool.affectedResources.map { resource in
                Resource(uri: resource.uri,
                    operation: AgentTraceResourceOperation(rawValue: resource.operation) ?? .unknown,
                    displayName: URL(string: resource.uri)?.lastPathComponent.nonEmpty ?? resource.uri)
            }
            return
        }
        arguments = Self.displayText(activity?.arguments)
            .nonEmpty ?? event.redactedArgsPreview
        resources = (activity?.resources ?? []).map { resource in
            Resource(
                uri: resource.uri,
                operation: resource.operation,
                displayName: resource.displayName?.nonEmpty
                    ?? URL(string: resource.uri)?.lastPathComponent.nonEmpty
                    ?? resource.uri
            )
        }
        result = Self.displayText(activity?.result)
            .nonEmpty ?? event.redactedText
    }

    private static func displayText(_ value: AgentCoreJSONValue?) -> String {
        guard let value else { return "" }
        switch value {
        case .string(let text):
            return text
        case .number(let number):
            return String(number)
        case .signedInteger(let number):
            return String(number)
        case .unsignedInteger(let number):
            return String(number)
        case .bool(let bool):
            return bool ? "true" : "false"
        case .array(let values):
            return values.map { displayText($0) }.joined(separator: "\n")
        case .object(let values):
            if case .string(let preview)? = values["args_preview"] {
                return preview
            }
            if case .string(let text)? = values["text"] {
                return text
            }
            return values.keys.sorted().map { key in
                "\(key): \(displayText(values[key]))"
            }.joined(separator: "\n")
        case .null:
            return ""
        }
    }
}

private extension String {
    var nonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

enum ChatTaskStallPresentation {
    enum Kind: Equatable {
        case warning
        case timeout

        var iconName: String {
            switch self {
            case .warning: "exclamationmark.triangle.fill"
            case .timeout: "clock.badge.exclamationmark"
            }
        }

        var tint: Color {
            switch self {
            case .warning: DesignTokens.warningColor
            case .timeout: DesignTokens.dangerColor
            }
        }

        func displayMessage(statusMessage: String?) -> String {
            if let message = statusMessage?.trimmingCharacters(in: .whitespacesAndNewlines), !message.isEmpty {
                return message
            }
            switch self {
            case .warning:
                return NSLocalizedString(
                    "chat.task.stall_warning",
                    value: "Subagent appears stalled — no recent progress.",
                    comment: "Fallback subagent stall warning"
                )
            case .timeout:
                return NSLocalizedString(
                    "chat.task.stall_timeout",
                    value: "Subagent timed out due to inactivity.",
                    comment: "Fallback subagent stall timeout"
                )
            }
        }
    }

    static func kind(for task: AgentCoreTaskHandle) -> Kind? {
        if task.isStallTimeout { return .timeout }
        if task.isStallWarning { return .warning }
        return nil
    }

    static func kind(forStep step: String?) -> Kind? {
        guard let normalized = step?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() else { return nil }
        switch normalized {
        case "stall_warning": return .warning
        case "stall_timeout": return .timeout
        default: return nil
        }
    }
}

enum ChatToolTimestampFormatter {
    private static let clockFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "HH:mm:ss"
        return formatter
    }()

    static func format(startedAtMs: UInt64, finishedAtMs: UInt64?, timeZone: TimeZone = .current) -> String {
        let formatter = clockFormatter.copy() as? DateFormatter ?? clockFormatter
        formatter.timeZone = timeZone
        let startDate = Date(timeIntervalSince1970: TimeInterval(startedAtMs) / 1_000.0)
        let startText = formatter.string(from: startDate)
        guard let finishedAtMs else { return startText }
        let endDate = Date(timeIntervalSince1970: TimeInterval(finishedAtMs) / 1_000.0)
        let endText = formatter.string(from: endDate)
        let elapsedMs = finishedAtMs >= startedAtMs ? (finishedAtMs - startedAtMs) : 0
        let durationText: String
        if elapsedMs < 1_000 {
            durationText = "\(elapsedMs) ms"
        } else if elapsedMs < 60_000 {
            durationText = String(format: "%.1fs", Double(elapsedMs) / 1_000.0)
        } else {
            durationText = Duration.seconds(Double(elapsedMs) / 1_000.0)
                .formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated))
        }
        return "\(startText) → \(endText) (\(durationText))"
    }
}

struct ChatArtifactImagePreview: View {
    @Environment(\.colorScheme) private var colorScheme
    let uri: String
    let mimeType: String?

    private var isImageMime: Bool {
        mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("image/") == true
    }

    private var localFilePath: String? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }
        if let url = URL(string: trimmed), url.isFileURL {
            return FileManager.default.fileExists(atPath: url.path) ? url.path : nil
        }
        if trimmed.hasPrefix("/") {
            return FileManager.default.fileExists(atPath: trimmed) ? trimmed : nil
        }
        return nil
    }

    private var remoteImageURL: URL? {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        return AppleInlineReferenceStyle.safeWebURL(trimmed)
    }

    var body: some View {
        if isImageMime {
            if let localPath = localFilePath, let uiImage = UIImage(contentsOfFile: localPath) {
                Image(uiImage: uiImage)
                    .resizable()
                    .scaledToFit()
                    .frame(maxWidth: 280, maxHeight: 190)
                    .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                            .strokeBorder(
                                Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10),
                                lineWidth: 0.75
                            )
                    }
            } else if let remoteURL = remoteImageURL {
                AsyncImage(url: remoteURL) { phase in
                    if case .success(let image) = phase {
                        image
                            .resizable()
                            .scaledToFit()
                            .frame(maxWidth: 280, maxHeight: 190)
                            .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                            .overlay {
                                RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                                    .strokeBorder(
                                        Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10),
                                        lineWidth: 0.75
                                    )
                            }
                    }
                }
            }
        }
    }
}


private extension IOSConversationProjectionV1.ToolPart {
    var isAutomationList: Bool {
        capabilityID == "automation_manage"
            && ["list", "ls", "get"].contains(input.jsonObject?["action"]?.jsonString?.lowercased() ?? "")
    }

    var localizedActionTitle: String? {
        if isAutomationList { return NSLocalizedString("chat.action.listAutomations", comment: "List automations") }
        guard capabilityID == "tool_search" else { return nil }
        let label = NSLocalizedString("chat.execution.stage.toolLookup.group", comment: "Find tools")
        guard let query = input.jsonObject?["query"]?.jsonString, !query.isEmpty else { return label }
        return label + " · " + query
    }

    var localizedResultSummary: String? {
        guard state == .completed || state == .sealed, capabilityID == "tool_search" || isAutomationList else { return nil }
        let result = output?.jsonObject
        var count = result?["count"]?.jsonNumber.flatMap { Int(exactly: $0) }
        var activated = result?["activate_names"]?.jsonArray?.count
        // Persisted v2 tool parts can carry only the Core-generated preview.
        if let preview = summary ?? outputPreview {
            let words = preview.split(separator: " ", maxSplits: 2)
            if words.count == 3, let number = Int(words[1]), number >= 0 {
                if isAutomationList, words[0] == "Listed", words[2] == "automation(s)" {
                    count = count ?? number
                } else if capabilityID == "tool_search", words[0] == "Found",
                          words[2].hasPrefix("tools matching '"), words[2].hasSuffix(")"),
                          let suffix = words[2].range(of: "' (activated ", options: .backwards),
                          let n = Int(words[2][suffix.upperBound...].dropLast()), n >= 0 {
                    count = count ?? number
                    activated = activated ?? n
                }
            }
        }
        guard let count, count >= 0 else { return nil }
        let key = isAutomationList ? "chat.action.automationCount" : "chat.action.toolCount"
        let label = String(format: NSLocalizedString(key, comment: "Result count"), count)
        guard !isAutomationList, let activated else { return label }
        return label + " · " + String(format: NSLocalizedString("chat.action.activatedCount", comment: "Activated tools"), activated)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Host tool event cards, screenshots, text reader, detail projection, stall presentation, and artifact image preview for ChatBubble.
//
import SwiftUI
import UIKit
import AVKit
import ImageIO
import CryptoKit
import Combine

private extension HostAgentToolEvent {
    func isWaitingForAnswer(_ hasPendingUserQuestion: Bool) -> Bool {
        hasPendingUserQuestion && name == "request_user_input" && status == .running
    }

    func commandPreview(_ tool: IOSConversationProjectionV1.ToolPart?) -> String? {
        guard AppleToolDisplayName.isCommand(name, executionStage: tool?.executionStage), !containsSensitiveData else { return nil }
        if let tool {
            return AppleToolDisplayName.commandPreview(capabilityID: name, input: tool.input, executionStage: tool.executionStage)
        }
        return AppleToolDisplayName.commandPreview(capabilityID: name, arguments: argsPreview)
    }

    func activityName(_ tool: IOSConversationProjectionV1.ToolPart?, command: String? = nil) -> String {
        let stage = IOSExecutionStage.classify(toolName: name, executionStage: tool?.executionStage)
        switch stage {
        case .building, .testing, .inspectingDevice:
            return stage.groupHeader() + (command.map { " · " + $0 } ?? "")
        case .git: return stage.groupHeader()
        default: return command ?? localizedHostToolDisplayName(name)
        }
    }

    func localizedSummary(locale: Locale) -> String? {
        guard textIsCoreSummary, !text.isEmpty else { return nil }
        return Self.redactSensitiveContent(AppleToolSummary.localized(text, capabilityID: name, locale: locale))
    }
}

extension ChatMessage {
    var toolsByCallID: [String: IOSConversationProjectionV1.ToolPart] {
        Dictionary(canonicalTools.map { ($0.toolCallID, $0) }, uniquingKeysWith: { _, latest in latest })
    }

    // A tool-only turn can still be shared, quoted, or copied. Match its
    // visible labels. Copying a payload belongs to the expanded detail view.
    var toolActivityText: String {
        let tools = toolsByCallID
        return hostToolEvents.map { event in
            let tool = tools[event.id]
            return event.activityName(tool, command: event.commandPreview(tool))
        }.joined(separator: "\n")
    }
}

/// Render the overlaid call records. The only delayed value is the title of a
/// short-lived running call. Counts and pending decisions update immediately.
struct HostToolActivityHeader: View {
    private typealias Tool = IOSConversationProjectionV1.ToolPart
    private typealias ActivityState = IOSConversationProjectionV1.ActivityState
    private let event: HostAgentToolEvent?
    private let tool: Tool?
    private let waiting: ActivityState?
    private let running: Int
    private let queued: Bool
    private let hasFailedStep: Bool
    private let stepCount: Int
    private let standalone: Bool
    private let cancelled: Int
    private let completed: Int
    private let incomplete: Bool
    private let activity: CorePresentationPolicy.ReplyActivity
    private let activityTitle: String?
    @State private var visibleCaptionID: String?
    @State private var fromStep = false

    init(events: [HostAgentToolEvent], parts: [IOSConversationProjectionV1.Part], currentToolCallID: String?,
         hasPendingUserQuestion: Bool, hasPendingPermission: Bool, isLive: Bool, standalone: Bool = false,
         activity: CorePresentationPolicy.ReplyActivity? = nil, activityTitle: String? = nil) {
        var tools = [String: Tool]()
        for case .tool(let part) in parts { tools[part.toolCallID] = part }
        var firstWaiting: HostAgentToolEvent?
        var latestRunning: HostAgentToolEvent?
        var firstQueued: HostAgentToolEvent?
        var running = 0, hasFailedStep = false, cancelled = 0, completed = 0
        for event in events {
            switch event.status {
            case .permissionRequired:
                if firstWaiting == nil || event.id == currentToolCallID { firstWaiting = event }
            case .running:
                if event.isWaitingForAnswer(hasPendingUserQuestion) {
                    if firstWaiting == nil || event.id == currentToolCallID { firstWaiting = event }
                    continue
                }
                switch tools[event.id]?.state {
                case .waitingForInput:
                    if firstWaiting == nil || event.id == currentToolCallID { firstWaiting = event }
                case .pending:
                    if firstQueued == nil || event.id == currentToolCallID { firstQueued = event }
                default:
                    running += 1
                    if latestRunning == nil || latestRunning?.id != currentToolCallID { latestRunning = event }
                }
            case .failed: hasFailedStep = true
            case .cancelled: cancelled += 1
            case .succeeded: if tools[event.id]?.state != .sealed { completed += 1 }
            }
        }
        event = firstWaiting ?? latestRunning ?? firstQueued ?? (events.count == 1 ? events.first : nil)
        tool = event.flatMap { tools[$0.id] }
        if hasPendingPermission {
            waiting = .waitingForPermission
        } else if let firstWaiting {
            waiting = firstWaiting.status == .permissionRequired ? .waitingForPermission : .waitingForInput
        } else {
            waiting = hasPendingUserQuestion ? .waitingForInput : nil
        }
        incomplete = !isLive && (running > 0 || firstQueued != nil)
        queued = isLive && firstQueued != nil
        self.running = isLive ? running : 0
        self.hasFailedStep = hasFailedStep
        stepCount = events.count
        self.standalone = standalone
        self.cancelled = cancelled
        self.completed = completed
        self.activityTitle = activityTitle
        self.activity = activity ?? CorePresentationPolicy.replyActivity(
            live: isLive, input: firstWaiting != nil || hasPendingPermission || hasPendingUserQuestion,
            executing: running > 0 || firstQueued != nil, answer: false, thinking: false, history: !events.isEmpty
        )
    }

    private var liveCaptionID: String? { activity == .executing || waiting != nil ? event?.id : nil }

    private var status: String? {
        if let waiting { return ChatExecutionProcessPolicy.activityTitle(waiting) }
        guard stepCount > 0 else { return nil }
        if running > 0 {
            return stepCount == 1 ? String(localized: "chat.host_tool.status.running")
                : String(format: String(localized: "chat.tool_activity.running_format"), running)
        }
        if queued { return String(localized: "chat.host_tool.status.pending") }
        if cancelled > 0 {
            return stepCount == 1 ? String(localized: "chat.host_tool.status.cancelled")
                : String(format: String(localized: "chat.tool_activity.cancelled_format"), cancelled)
        }
        if incomplete { return String(localized: "activity.status.incomplete") }
        if hasFailedStep {
            if standalone { return String(localized: "chat.step.failed") }
            return String(format: String(localized: "chat.execution.steps_count"), stepCount)
        }
        if completed == 0 { return String(localized: "chat.host_tool.status.sealed") }
        if stepCount == 1 { return String(localized: "chat.task.state.completed") }
        return String(format: String(localized: "chat.tool_activity.completed_format"), completed)
    }

    private var statusColor: Color {
        if waiting != nil { return DesignTokens.warningColor }
        if standalone && hasFailedStep { return DesignTokens.dangerColor }
        return DesignTokens.secondaryContentColor
    }

    private var decisionIcon: String? {
        if waiting == .waitingForPermission { return "hand.raised" }
        if waiting == .waitingForInput { return "questionmark.bubble" }
        if running > 0 || queued { return nil }
        if cancelled > 0 { return "minus.circle" }
        if standalone && hasFailedStep { return "exclamationmark.circle" }
        return nil
    }

    var body: some View {
        let delayNewCaption = activity == .executing && running > 0 && waiting == nil
        // A brief call does not replace the title, as on every other client.
        // Neither do words that lead straight to the next one.
        let brief = delayNewCaption && visibleCaptionID != liveCaptionID || activity == .answer && fromStep
        let visible = brief ? nil : event
        let question = waiting == .waitingForInput && (event == nil || event?.name == "request_user_input")
        let command = activityTitle == nil ? visible?.commandPreview(tool) : nil
        let title: String = if let activityTitle { activityTitle }
            else if brief { L10n.chatThinkingActive }
            else if stepCount == 0 { L10n.chatThinkingProcess }
            else { visible?.activityName(tool, command: command) ?? String(localized: "chat.tool_activity") }
        let active = brief || activity == .thinking || activity == .executing
        let caption = brief ? nil : status
        HStack(spacing: 7) {
            if !question {
                AppleReplyActivityTitle(title, active: active,
                    color: active || waiting != nil ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                    .font(command == nil ? .subheadline.weight(.medium) : .subheadline.monospaced())
            }
            if waiting != nil && running > 1 {
                marker("ellipsis.circle", running, "chat.tool_activity.running_format", DesignTokens.secondaryContentColor)
            }
            if (active || waiting != nil) && cancelled > 0 {
                marker("minus.circle", cancelled, "chat.tool_activity.cancelled_format", DesignTokens.secondaryContentColor)
            }
            if let caption {
                HStack(spacing: 4) {
                    if let decisionIcon {
                        Image(systemName: decisionIcon).accessibilityHidden(true)
                    }
                    AppleReplyActivityTitle(caption, active: false, color: question ? DesignTokens.contentColor : statusColor)
                }
                .font(question ? .subheadline.weight(.medium) : .footnote.monospacedDigit())
                .foregroundStyle(statusColor)
                .layoutPriority(waiting != nil ? 1 : 0)
                .transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: activity) {
            guard activity == .answer else { fromStep = activity == .thinking || activity == .executing; return }
            do { try await Task.sleep(for: .seconds(NolaReplyMotion.delay)) }
            catch { return }
            fromStep = false
        }
        .task(id: liveCaptionID) {
            // Keep the name the user just approved. Only a new call needs
            // a delay to avoid flashing a succession of short-lived previews.
            if delayNewCaption {
                do { try await Task.sleep(for: .seconds(NolaReplyMotion.delay)) }
                catch { return }
            }
            if !Task.isCancelled, visibleCaptionID != liveCaptionID {
                visibleCaptionID = liveCaptionID
            }
        }
    }

    private func marker(_ icon: String, _ count: Int, _ key: String, _ color: Color) -> some View {
        HStack(spacing: 3) {
            Image(systemName: icon)
            Text(count, format: .number)
        }
        .font(.footnote.monospacedDigit()).foregroundStyle(color)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(String(format: NSLocalizedString(key, comment: "Tool activity count"), count))
    }
}

private struct HostToolScreenshotView: View {
    let screenshotURL: URL
    var body: some View {
        ChatResolvedImageView(uri: screenshotURL.absoluteString, altText: NSLocalizedString("chat.host_tool.screenshot", value: "Screenshot", comment: ""), maxHeight: 220)
    }
}

struct HostToolEventCard: View {
    @Environment(\.locale) private var locale
    let event: HostAgentToolEvent
    let activity: AgentTraceActivity?
    var canonicalTool: IOSConversationProjectionV1.ToolPart? = nil
    var hasPendingUserQuestion = false
    var isLive = true
    var showsOwnHeader = true
    var readingExpansion: Binding<Bool>? = nil
    var technicalReadingExpansion: Binding<Bool>? = nil
    var readingSelection: Binding<HostToolTextSnapshot?>? = nil
    // Keep the action and summary readable without opening raw diagnostics.
    @State private var expanded: Bool = false
    @State private var technicalExpanded: Bool = false
    @State private var readerSelection: HostToolTextSnapshot?

    private var commandTool: Bool {
        AppleToolDisplayName.isCommand(event.name, executionStage: canonicalTool?.executionStage)
    }

    private var displayName: String {
        if commandTool || event.containsSensitiveData {
            return event.activityName(canonicalTool)
        }
        if let tool = canonicalTool {
            if let title = tool.localizedActionTitle {
                return HostAgentToolEvent.redactSensitiveContent(title)
            }
            if !tool.title.isEmpty {
                return AppleToolDisplayName.localizedActionTitle(tool.title, capabilityID: tool.capabilityID)
            }
        }
        return localizedHostToolDisplayName(event.name)
    }

    private var details: ChatToolDetailProjection {
        ChatToolDetailProjection(event: event, activity: activity, canonicalTool: canonicalTool, locale: locale)
    }

    private var localizedSummary: String? {
        if let canonicalTool {
            return canonicalTool.localizedResultSummary(locale: locale).map(HostAgentToolEvent.redactSensitiveContent)
        }
        return event.localizedSummary(locale: locale)
    }

    private var iconName: String {
        if commandTool { return "terminal" }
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

    private var waitingForInput: Bool {
        canonicalTool?.state == .waitingForInput || event.isWaitingForAnswer(hasPendingUserQuestion)
    }

    private var missingResult: Bool { !isLive && event.status == .running && !waitingForInput }

    private var semanticStatusIconName: String {
        if missingResult { return "questionmark.circle" }
        if waitingForInput { return "questionmark.bubble" }
        if canonicalTool?.state == .sealed { return "doc.text" }
        if canonicalTool?.state == .pending { return "clock" }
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
        if missingResult || canonicalTool?.state == .sealed || canonicalTool?.state == .pending { return .secondary }
        if waitingForInput { return DesignTokens.warningColor }
        switch event.status {
        case .running: return DesignTokens.infoColor
        case .succeeded: return DesignTokens.successColor
        case .failed: return DesignTokens.dangerColor
        case .cancelled: return .secondary
        case .permissionRequired: return DesignTokens.warningColor
        }
    }

    private var statusText: String {
        if missingResult { return String(localized: "activity.status.incomplete") }
        if waitingForInput { return String(localized: "activity.status.waiting_input") }
        switch canonicalTool?.state {
        case .pending:
            return NSLocalizedString("chat.host_tool.status.pending", value: "Pending", comment: "Tool is queued")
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
        guard event.status == .failed, !commandTool else { return "" }
        let candidates = [localizedSummary, event.redactedDisplay, event.redactedText].compactMap { $0 }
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
        if let localizedSummary { return localizedSummary }
        if isFilePayloadEvent {
            return resourceSummary.isEmpty ? displayName : resourceSummary
        }
        if event.display != event.name, let display = event.redactedDisplay.nonEmpty {
            return preview(display, limit: 180)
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
            if let summary = details.additionalSummary {
                toolTextBlock(title: String(localized: "chat.host_tool.summary"),
                              text: summary,
                              identifier: "chat.assistant.tool.summary.\(event.id)")
            }
            if let preview = details.additionalPreview {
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
        let sensitive = event.containsSensitiveData
        let name = displayName
        DisclosureGroup(isExpanded: readingExpansion ?? $expanded) {
            VStack(alignment: .leading, spacing: 8) {
                if !sensitive {
                    let details = self.details
                    let resultTitle = details.outputTitle, inputTitle = String(localized: "chat.host_tool.args")
                    let output = details.result
                    AppleToolPayload(
                        outputTitle: resultTitle,
                        inputTitle: inputTitle,
                        hasOutput: !output.isEmpty,
                        hasInput: !details.arguments.isEmpty,
                        outputCopyText: output.isEmpty ? nil : output,
                        inputCopyText: details.arguments.isEmpty ? nil : details.arguments,
                        onExpandOutput: ChatToolTextPresentation.needsReader(output) ? {
                            let snap = HostToolTextSnapshot(title: resultTitle, text: output)
                            if let readingSelection { readingSelection.wrappedValue = snap } else { readerSelection = snap }
                        } : nil,
                        onExpandInput: ChatToolTextPresentation.needsReader(details.arguments) ? {
                            let snap = HostToolTextSnapshot(title: inputTitle, text: details.arguments)
                            if let readingSelection { readingSelection.wrappedValue = snap } else { readerSelection = snap }
                        } : nil,
                        outputExpandIdentifier: "chat.assistant.tool.result.\(event.id).reader",
                        inputExpandIdentifier: "chat.assistant.tool.arguments.\(event.id).reader"
                    ) {
                        toolTextBlock(title: resultTitle, text: output, identifier: "chat.assistant.tool.result.\(event.id)", embedded: true, failed: event.status == .failed)
                    } input: {
                        toolTextBlock(title: inputTitle, text: details.arguments, identifier: "chat.assistant.tool.arguments.\(event.id)", embedded: true)
                        if let note = details.commandNote {
                            Text(verbatim: note).font(.subheadline).foregroundStyle(.secondary).textSelection(.enabled)
                        }
                        if let options = details.commandOptions {
                            toolTextBlock(title: inputTitle, text: options, identifier: "chat.assistant.tool.options.\(event.id)")
                        }
                    }
                }
                if let tool = canonicalTool, !sensitive {
                    ForEach(Array(tool.artifacts.enumerated()), id: \.offset) { _, artifact in
                        VStack(alignment: .leading, spacing: 4) {
                            ChatArtifactImagePreview(uri: artifact.uri, mimeType: artifact.mimeType, artifactID: artifact.name, altText: artifact.name)
                            Text(artifact.name).font(.caption2.weight(.semibold))
                            Text([artifact.operation, artifact.mimeType].compactMap { $0 }.joined(separator: " · ")).font(.caption2).foregroundStyle(.secondary)
                            Text(artifact.uri).font(.caption2.monospaced()).textSelection(.enabled)
                        }
                    }
                }
                if sensitive {
                    Label(NSLocalizedString("chat.host_tool.sensitive_result_hidden", value: "结果可能包含账号、OAuth、Token 或 Secret，敏感内容和截图已在 iOS 端隐藏。", comment: ""), systemImage: "lock.shield")
                        .font(.caption2).foregroundColor(DesignTokens.warningColor)
                } else if let screenshotURL = AppleInlineReferenceStyle.safeWebURL(event.screenshotURL) {
                    if event.isComputerTool {
                        Label(NSLocalizedString("chat.host_tool.computer_screenshot_hint", value: "这是宿主机桌面的截图，不是当前 iPhone 屏幕。", comment: ""), systemImage: "display")
                            .font(.caption2).foregroundColor(.secondary)
                    }
                    HostToolScreenshotView(screenshotURL: screenshotURL)
                }
                let screenshotWarning = event.redactedScreenshotWarning.trimmingCharacters(in: .whitespacesAndNewlines)
                if !screenshotWarning.isEmpty {
                    Label(String(format: NSLocalizedString("chat.host_tool.screenshot_warning", value: "截图保存提示：%@", comment: ""), screenshotWarning), systemImage: "exclamationmark.triangle")
                        .font(.caption2).foregroundColor(DesignTokens.warningColor)
                }
                if !sensitive, let finalURL = AppleInlineReferenceStyle.safeWebURL(event.finalURL) {
                    Link(destination: finalURL) { Label(finalURL.absoluteString, systemImage: "link").font(.caption).lineLimit(2) }
                }
                if !sensitive, let downloadURL = AppleInlineReferenceStyle.safeWebURL(event.downloadURL) {
                    Link(destination: downloadURL) { Label(downloadLabel, systemImage: "arrow.down.circle").font(.caption).lineLimit(2) }
                }
                if !sensitive, !details.resources.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(NSLocalizedString("chat.host_tool.files", value: "Files", comment: "")).font(.caption2.weight(.semibold)).foregroundColor(.secondary)
                        ForEach(details.resources) { resource in
                            HStack(alignment: .top, spacing: 7) {
                                Image(systemName: resource.iconName).font(.caption2).foregroundStyle(tint)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(resource.displayName).font(.caption2.weight(.semibold)).foregroundStyle(.primary)
                                    Text(resource.operationLabel).font(.caption2).foregroundStyle(.secondary)
                                    Text(resource.uri).font(.caption2.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                                }
                            }
                        }
                    }
                    .padding(8).frame(maxWidth: .infinity, alignment: .leading)
                    .background(RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous).fill(DesignTokens.rowFillColor))
                    .accessibilityIdentifier("chat.assistant.tool.resources.\(event.id)")
                } else if !sensitive, !fileOperationSummary.isEmpty,
                          fileOperationSummary != summary || event.status == .failed || fileOperationSummary.count > 40 || fileOperationSummary.contains("\n") {
                    toolTextBlock(title: NSLocalizedString("chat.host_tool.files", value: "Files", comment: ""), text: fileOperationSummary, identifier: "chat.assistant.tool.resources.\(event.id)")
                }
                if canonicalTool != nil && !sensitive {
                    DisclosureGroup(isExpanded: technicalReadingExpansion ?? $technicalExpanded) { canonicalDetails } label: {
                        Text(NSLocalizedString("scheduled.run_detail.technical.title", value: "Technical details", comment: ""))
                            .font(.caption).foregroundStyle(.secondary).accessibilityIdentifier("chat.assistant.tool.technical.\(event.id)")
                    }.disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true, isPlain: true))
                }
            }
            .padding(.horizontal, DesignTokens.spacing_sm).padding(.leading, 18 + 9)
        } label: {
            HStack(alignment: .top, spacing: 9) {
                Image(systemName: semanticStatusIconName).font(.system(size: 14, weight: .medium))
                    .foregroundStyle(tint).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(name).font(.subheadline.weight(.medium)).foregroundStyle(.primary).lineLimit(2)
                        Spacer(minLength: 6)
                        // The check already says that it worked, as on the Mac.
                        if semanticStatusIconName != "checkmark.circle.fill" {
                            Text(shortStatusBadgeText).font(.footnote.weight(.medium)).foregroundColor(tint)
                                .lineLimit(2).multilineTextAlignment(.trailing).layoutPriority(1)
                        }
                    }
                    if let command = event.commandPreview(canonicalTool) {
                        Text(verbatim: command).font(.subheadline.monospaced()).foregroundStyle(.primary)
                            .lineLimit(2).truncationMode(.middle)
                    }
                    if !sensitive && !commandTool {
                        let detail = event.status == .failed ? failureReason : summary
                        if !detail.isEmpty && detail != name {
                            Text(detail).font(.footnote)
                                .foregroundStyle(event.status == .failed ? DesignTokens.dangerColor : DesignTokens.secondaryContentColor)
                                .lineLimit(2)
                        }
                    }
                }
            }
            .accessibilityElement(children: .combine).accessibilityValue(shortStatusBadgeText)
            .accessibilityIdentifier("chat.assistant.tool.\(event.id)")
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isReasoning: true, isPlain: true,
            toggleIdentifier: "chat.assistant.tool.toggle.\(event.id)", showsToggle: showsOwnHeader))
        .onChange(of: event.id) { _, _ in readerSelection = nil }
        .fullScreenCover(item: readingSelection == nil ? $readerSelection : .constant(nil)) { selection in
            HostToolTextReader(snapshot: selection, onClose: { readerSelection = nil })
        }
    }

    private func toolTextBlock(title: String, text: String, identifier: String, embedded: Bool = false, failed: Bool = false) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            if !embedded {
                HStack(spacing: 8) {
                    Text(title).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    Spacer(minLength: 4)
                    if ChatToolTextPresentation.needsReader(text) {
                        Button {
                            if let readingSelection { readingSelection.wrappedValue = HostToolTextSnapshot(title: title, text: text) }
                            else { readerSelection = HostToolTextSnapshot(title: title, text: text) }
                        } label: {
                            Image(systemName: "arrow.up.left.and.arrow.down.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.secondary)
                                .nolaTouchTarget()
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(NSLocalizedString("chat.tool_reader.open", comment: "Open text reader"))
                        .accessibilityIdentifier(identifier + ".reader")
                    }
                }
            }
            IOSActivityDetail {
                Text(verbatim: preview(text)).font(.subheadline.monospaced())
                    .foregroundStyle(failed ? DesignTokens.dangerColor : DesignTokens.contentColor)
                    .textSelection(.enabled)
            }
        }
        .padding(embedded ? 0 : 8).frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous).fill(embedded ? Color.clear : DesignTokens.rowFillColor))
        .accessibilityElement(children: .contain).accessibilityIdentifier(identifier)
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
    var showsSnapshotNotice = true

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if showsSnapshotNotice {
                        Text(NSLocalizedString("chat.tool_reader.snapshot", comment: "Text reader snapshot notice"))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Text(verbatim: snapshot.text)
                        .font(.system(.body, design: .monospaced))
                        .lineSpacing(DesignTokens.spacing_xs)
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
                    ChatTextCopyButton(text: snapshot.text)
                }
            }
        }
        .accessibilityIdentifier(showsSnapshotNotice ? "chat.assistant.tool.reader" : "chat.command.reader")
    }
}

struct ChatTextCopyButton: View {
    let text: String
    @State private var receipt: UUID?

    var body: some View {
        Button {
            UIPasteboard.general.string = text
            receipt = UUID()
        } label: {
            Image(systemName: receipt == nil ? "doc.on.doc" : "checkmark")
                .foregroundStyle(receipt == nil ? DesignTokens.contentColor : DesignTokens.successColor)
                .contentTransition(.symbolEffect(.replace))
        }
        .accessibilityLabel(receipt == nil ? Text("common.copy") : Text("common.copied"))
        .task(id: receipt) {
            guard receipt != nil else { return }
            do { try await Task.sleep(for: .seconds(1.5)) } catch { return }
            receipt = nil
        }
    }
}

/// An empty chat has room for the full command output. In a transcript keep
/// the composer compact and make the entire preview open the selectable text.
struct ChatCommandResult: View {
    let snapshot: HostToolTextSnapshot
    let compact: Bool
    let close: () -> Void
    @State private var reading = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                Text(verbatim: snapshot.title)
                    .font(.callout.monospaced().weight(.semibold))
                    .lineLimit(1).truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.leading, DesignTokens.spacing_lg)
                    .accessibilityAddTraits(.isHeader)
                ChatTextCopyButton(text: snapshot.text)
                    .accessibilityIdentifier("chat.command.copy")
                Button { reading = true } label: {
                    Image(systemName: "arrow.up.left.and.arrow.down.right")
                }
                .accessibilityLabel(Text("chat.markdown.expand"))
                .accessibilityIdentifier("chat.command.expand")
                Button(action: close) { Image(systemName: "xmark") }
                    .accessibilityLabel(Text("common.close"))
                    .accessibilityIdentifier("chat.command.close")
            }
            .foregroundStyle(DesignTokens.contentColor)
            .font(.subheadline.weight(.medium))
            .buttonStyle(NolaPressableButtonStyle())
            .padding(.trailing, DesignTokens.spacing_xs)
            Divider().padding(.horizontal, DesignTokens.spacing_lg)
            if compact {
                Button { reading = true } label: {
                    output.lineLimit(2).multilineTextAlignment(.leading).contentShape(Rectangle())
                }
                .buttonStyle(.nolaTactileCard)
                .accessibilityHint(Text("chat.markdown.expand"))
            } else if ChatToolTextPresentation.needsReader(snapshot.text) {
                scrollableOutput
            } else {
                ViewThatFits(in: .vertical) {
                    output.textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                    scrollableOutput
                }
            }
        }
        .frame(maxWidth: DesignTokens.pageMaxWidth)
        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card))
        .padding(.horizontal, DesignTokens.spacing_lg)
        .padding(.vertical, DesignTokens.spacing_sm)
        .sheet(isPresented: $reading) {
            HostToolTextReader(snapshot: snapshot, onClose: { reading = false }, showsSnapshotNotice: false)
        }
    }

    private var scrollableOutput: some View {
        ScrollView {
            output.textSelection(.enabled)
        }
        .scrollBounceBehavior(.basedOnSize)
        .scrollDismissesKeyboard(.interactively)
    }

    private var output: some View {
        Text(verbatim: snapshot.text)
            .font(.callout.monospacedDigit())
            .foregroundStyle(DesignTokens.contentColor)
            .lineSpacing(DesignTokens.spacing_xs)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(DesignTokens.spacing_lg)
    }
}

enum ChatToolTextPresentation {
    static let previewLimit = 1200
    static func needsReader(_ text: String) -> Bool { text.count > previewLimit }
}


nonisolated func localizedHostToolDisplayName(_ rawName: String) -> String {
    if rawName == "tool_search" { return NSLocalizedString("chat.execution.stage.toolLookup.group", comment: "Find tools") }
    if let label = AppleToolDisplayName.localized(rawName) { return label }
    let normalized = rawName
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
        .replacingOccurrences(of: "-", with: "_")
    let key: String
    let fallback: String
    switch coreToolPresentationMeta(rawName)?.displayCategory {
    case "read_output":
        (key, fallback) = ("chat.host_tool.name.read_output", "Read tool output")
    case "search_tools":
        (key, fallback) = ("chat.host_tool.name.search_tools", "Search tools")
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
            case .unknown: "questionmark.circle"; case .read: "doc.text.magnifyingglass"
            case .create: "doc.badge.plus"; case .update: "pencil"; case .delete: "trash"
            case .execute: "terminal"; case .open: "arrow.up.right.square"; case .search: "magnifyingglass"
            }
        }
        var operationLabel: String {
            NSLocalizedString("chat.host_tool.resource.operation.\(operation.rawValue)", value: operation.rawValue.capitalized, comment: "Operation performed on a tool resource")
        }
    }

    let arguments: String
    let resources: [Resource]
    let result: String
    let outputTitle: String
    private(set) var commandNote: String?
    private(set) var commandOptions: String?
    private(set) var additionalSummary: String?
    private(set) var additionalPreview: String?

    init(event: HostAgentToolEvent, activity: AgentTraceActivity?, canonicalTool: IOSConversationProjectionV1.ToolPart? = nil,
         locale: Locale = .current) {
        if let canonicalTool {
            let command = AppleToolDisplayName.isCommand(canonicalTool.capabilityID, executionStage: canonicalTool.executionStage)
                ? AppleToolDisplayName.commandDetails(canonicalTool.input) : nil
            commandNote = command?.note?.nonEmpty.map(HostAgentToolEvent.redactSensitiveContent)
            commandOptions = command?.options.map(HostAgentToolEvent.redactSensitiveContent)
            arguments = HostAgentToolEvent.redactSensitiveContent(command?.text ?? canonicalTool.input.displayText)
            let wrapped = canonicalTool.wrappedSummary
            let rawSummary = canonicalTool.summary ?? wrapped
            let terminal = ChatExecutionProcessPolicy.isTerminal(canonicalTool.state)
            let visibleOutput = wrapped == nil ? canonicalTool.output.flatMap { $0.journalIsNull ? nil : $0.displayText.nonEmpty } : nil
            let preview = terminal && canonicalTool.outputPreview != rawSummary ? canonicalTool.outputPreview?.nonEmpty : nil
            let summary = terminal ? canonicalTool.localizedResultSummary(locale: locale) : nil
            if visibleOutput != nil { outputTitle = String(localized: "chat.host_tool.result") }
            else if preview != nil { outputTitle = String(localized: "chat.host_tool.preview") }
            else { outputTitle = String(localized: "chat.host_tool.summary") }
            result = HostAgentToolEvent.redactSensitiveContent(visibleOutput ?? preview ?? summary ?? "")
            if let preview, visibleOutput != nil, preview != visibleOutput {
                additionalPreview = HostAgentToolEvent.redactSensitiveContent(preview)
            }
            if let summary, let main = visibleOutput ?? preview, main != rawSummary, main != summary, preview != summary {
                additionalSummary = HostAgentToolEvent.redactSensitiveContent(summary)
            }
            resources = canonicalTool.affectedResources.map {
                Resource(uri: $0.uri, operation: AgentTraceResourceOperation(rawValue: $0.operation) ?? .unknown, displayName: URL(string: $0.uri)?.lastPathComponent.nonEmpty ?? $0.uri)
            }
            return
        }
        let raw = Self.displayText(activity?.arguments).nonEmpty ?? event.argsPreview
        let command = AppleToolDisplayName.isCommand(event.name)
            ? activity?.arguments.flatMap(AppleToolDisplayName.commandDetails) : nil
        commandNote = command?.note?.nonEmpty.map(HostAgentToolEvent.redactSensitiveContent)
        commandOptions = command?.options.map(HostAgentToolEvent.redactSensitiveContent)
        arguments = HostAgentToolEvent.redactSensitiveContent(command?.text ?? AppleToolDisplayName.commandText(raw, tool: event.name) ?? raw)
        resources = (activity?.resources ?? []).map {
            Resource(uri: $0.uri, operation: $0.operation, displayName: $0.displayName?.nonEmpty ?? URL(string: $0.uri)?.lastPathComponent.nonEmpty ?? $0.uri)
        }
        let output = Self.displayText(activity?.result).nonEmpty.map(HostAgentToolEvent.redactSensitiveContent)
            ?? event.localizedSummary(locale: locale) ?? event.redactedText.nonEmpty
        outputTitle = activity?.result == nil ? String(localized: "chat.host_tool.summary") : String(localized: "chat.host_tool.result")
        let fallback = event.status == .running || event.status == .permissionRequired || event.display == event.name
            ? "" : event.redactedDisplay
        result = output ?? fallback
    }

    private static func displayText(_ value: AgentCoreJSONValue?) -> String {
        guard let value else { return "" }
        switch value {
        case .string(let text): return text
        case .number(let n): return String(n)
        case .signedInteger(let n): return String(n)
        case .unsignedInteger(let n): return String(n)
        case .bool(let b): return b ? "true" : "false"
        case .array(let values): return values.map { displayText($0) }.joined(separator: "\n")
        case .object(let values):
            if case .string(let preview)? = values["args_preview"] { return preview }
            if case .string(let text)? = values["text"] { return text }
            return values.keys.sorted().map { "\($0): \(displayText(values[$0]))" }.joined(separator: "\n")
        case .null: return ""
        }
    }
}

private extension String {
    nonisolated var nonEmpty: String? {
        let trimmed = trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }
}

enum ChatTaskStallPresentation {
    enum Kind: Equatable {
        case warning, timeout
        var iconName: String { self == .warning ? "exclamationmark.triangle.fill" : "clock.badge.exclamationmark" }
        var tint: Color { self == .warning ? DesignTokens.warningColor : DesignTokens.dangerColor }
        func displayMessage(statusMessage: String?) -> String {
            if let message = statusMessage?.trimmingCharacters(in: .whitespacesAndNewlines), !message.isEmpty { return message }
            return self == .warning
                ? NSLocalizedString("chat.task.stall_warning", value: "Subagent appears stalled — no recent progress.", comment: "Fallback subagent stall warning")
                : NSLocalizedString("chat.task.stall_timeout", value: "Subagent timed out due to inactivity.", comment: "Fallback subagent stall timeout")
        }
    }
    static func kind(for task: AgentCoreTaskHandle) -> Kind? { task.isStallTimeout ? .timeout : (task.isStallWarning ? .warning : nil) }
    static func kind(forStep step: String?) -> Kind? {
        switch step?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() {
        case "stall_warning": .warning; case "stall_timeout": .timeout; default: nil
        }
    }
}

enum ChatToolTimestampFormatter {
    private static let clockFormatter: DateFormatter = {
        let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX"); f.dateFormat = "HH:mm:ss"; return f
    }()
    static func format(startedAtMs: UInt64, finishedAtMs: UInt64?, timeZone: TimeZone = .current) -> String {
        let f = clockFormatter.copy() as? DateFormatter ?? clockFormatter
        f.timeZone = timeZone
        let startText = f.string(from: Date(timeIntervalSince1970: TimeInterval(startedAtMs) / 1_000.0))
        guard let finishedAtMs else { return startText }
        let endText = f.string(from: Date(timeIntervalSince1970: TimeInterval(finishedAtMs) / 1_000.0))
        let elapsedMs = finishedAtMs >= startedAtMs ? (finishedAtMs - startedAtMs) : 0
        let durationText: String
        if elapsedMs < 1_000 { durationText = "\(elapsedMs) ms" }
        else if elapsedMs < 60_000 { durationText = String(format: "%.1fs", Double(elapsedMs) / 1_000.0) }
        else { durationText = Duration.seconds(Double(elapsedMs) / 1_000.0).formatted(.units(allowed: [.hours, .minutes, .seconds], width: .abbreviated)) }
        return "\(startText) → \(endText) (\(durationText))"
    }
}

struct ChatRemoteHostImageContext: Equatable, Sendable {
    let baseURL: URL?
    let token: String?
    let pinnedCertificateSHA256: String?
    let conversationID: String?
}

@MainActor
final class ChatResolvedImageCache {
    static let shared = ChatResolvedImageCache()

    private let cache: NSCache<NSString, UIImage> = {
        let storage = NSCache<NSString, UIImage>()
        storage.countLimit = 96
        storage.totalCostLimit = 64 * 1024 * 1024
        return storage
    }()

    func image(forKey key: String) -> UIImage? {
        cache.object(forKey: key as NSString)
    }

    func store(_ image: UIImage, forKey key: String) {
        let pixelCost: Int
        if let cgImage = image.cgImage {
            pixelCost = max(1, cgImage.bytesPerRow * cgImage.height)
        } else {
            let scale = max(1, image.scale)
            pixelCost = max(1, Int(image.size.width * scale * image.size.height * scale * 4))
        }
        cache.setObject(image, forKey: key as NSString, cost: pixelCost)
    }
}

/// Resolve credentials only for the host that owns this bubble. An absolute
/// public URL, a local file and a Host artifact use distinct loading paths.
nonisolated struct ChatImageResource: Sendable, Hashable {
    let uri: String
    let conversationID: String?
    let artifactID: String?
    let baseURL: URL?
    let pin: String?
    let explicitToken: String?

    private static func digest(_ fields: [String?]) -> String {
        let joined = fields.map { value in value.map { "\($0.utf8.count)#\($0)" } ?? "-" }.joined()
        return Data(SHA256.hash(data: Data(joined.utf8))).base64EncodedString()
    }

    // Never put bearer tokens or signed URLs in cache keys or view identifiers.
    var viewID: String { Self.digest([uri, conversationID, artifactID, baseURL?.absoluteString, pin, explicitToken]) }

    private static func sameOrigin(_ lhs: URL, _ rhs: URL) -> Bool {
        func port(_ url: URL) -> Int { url.port ?? (url.scheme?.lowercased() == "https" ? 443 : 80) }
        return lhs.scheme?.lowercased() == rhs.scheme?.lowercased()
            && lhs.host?.lowercased() == rhs.host?.lowercased()
            && port(lhs) == port(rhs)
    }

    private static func pathComponent(_ value: String) -> Bool {
        !value.isEmpty && value != "." && value != ".." && !value.contains("/") && !value.contains("\\")
    }

    private func hostURLs(for base: URL) throws -> [URL] {
        let root = AppleRemoteHostURL.apiURL(baseURL: base, path: "")
        if uri.hasPrefix("/api/") {
            guard let path = URLComponents(string: uri), var url = URLComponents(url: root, resolvingAgainstBaseURL: false)
            else { throw URLError(.badURL) }
            url.percentEncodedPath += "/" + String(path.percentEncodedPath.dropFirst("/api/".count))
            url.percentEncodedQuery = path.percentEncodedQuery
            guard let resource = url.url else { throw URLError(.badURL) }
            return [resource]
        }
        if uri.hasPrefix("/") || URL(string: uri)?.isFileURL == true {
            guard let conversationID, Self.pathComponent(conversationID) else { throw URLError(.badURL) }
            let path = uri.hasPrefix("/") ? URL(filePath: uri) : URL(string: uri)
            var candidates = [String]()
            for name in [artifactID, path?.lastPathComponent].compactMap({ $0 })
                where Self.pathComponent(name) && !candidates.contains(name) {
                candidates.append(name)
            }
            let artifacts = root.appendingPathComponent("chat/conversations")
                .appendingPathComponent(conversationID).appendingPathComponent("artifacts")
            return candidates.map { artifacts.appendingPathComponent($0) }
        }
        guard let url = URL(string: uri), Self.sameOrigin(base, url) else { throw URLError(.badURL) }
        return [url]
    }

    func load() async throws -> UIImage {
        try Task.checkCancellation()
        guard !uri.isEmpty else { throw URLError(.badURL) }
        if let url = URL(string: uri), url.scheme?.lowercased() == "https",
           baseURL.map({ !Self.sameOrigin($0, url) }) ?? true {
            // No implicit host lookup. A link to another server stays public.
            return try await remote(urls: [url], token: nil, certificate: nil)
        }
        if let baseURL {
            let urls = try hostURLs(for: baseURL)
            let prefix = AppleRemoteHostURL.apiURL(baseURL: baseURL, path: "").path + "/"
            guard !urls.isEmpty, urls.allSatisfy({ url in
                Self.sameOrigin(url, baseURL) && url.user == nil && url.password == nil
                    && url.path.hasPrefix(prefix)
                    && url.path.split(separator: "/").allSatisfy { Self.pathComponent(String($0)) }
            }) else { throw URLError(.badURL) }
            for url in urls {
                let relative = url.path.dropFirst(prefix.count)
                let parts = relative.split(separator: "/")
                if parts.starts(with: ["chat", "conversations"]) {
                    guard parts.count >= 4, let conversationID else { throw URLError(.badURL) }
                    let owner = String(parts[2]).removingPercentEncoding ?? String(parts[2])
                    guard conversationID == owner || (UUID(uuidString: owner) != nil && UUID(uuidString: owner) == UUID(uuidString: conversationID)) else {
                        throw URLError(.noPermissionsToReadFile)
                    }
                }
            }
            let token: String
            if let explicitToken, !explicitToken.isEmpty {
                token = explicitToken
            } else {
                guard ModelSelectionManager.pairedWebHostIdentity(for: baseURL) != nil,
                      let saved = ModelSelectionManager.webHostToken(for: baseURL.absoluteString), !saved.isEmpty
                else { throw URLError(.userAuthenticationRequired) }
                token = saved
            }
            try Task.checkCancellation()
            _ = try await WebAgentProvider.makeEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pin)
            return try await remote(urls: urls, token: token, certificate: pin)
        }
        guard !uri.hasPrefix("/api/"), !uri.hasPrefix("//"),
              let file = uri.hasPrefix("/") ? URL(filePath: uri) : URL(string: uri),
              file.isFileURL, (file.host ?? "").isEmpty || file.host == "localhost"
        else { throw URLError(.badURL) }
        return try await local(file)
    }

    private func remote(urls: [URL], token: String?, certificate: String?) async throws -> UIImage {
        let key = Self.digest([viewID, token])
        if let cached = await ChatResolvedImageCache.shared.image(forKey: key) { return cached }
        for (i, url) in urls.enumerated() {
            try Task.checkCancellation()
            do {
                let data = try await WebAgentProvider.fetchHostResource(from: url, token: token, pinnedCertificateSHA256: certificate)
                return try await decode(data, key: key)
            } catch {
                try Task.checkCancellation()
                if i == urls.count - 1 { throw error }
            }
        }
        throw URLError(.fileDoesNotExist)
    }

    private func local(_ url: URL) async throws -> UIImage {
        let attrs = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard attrs.isRegularFile == true, attrs.isSymbolicLink != true else { throw URLError(.fileIsDirectory) }
        let fd = open(url.path, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
        guard fd >= 0 else { throw URLError(.cannotOpenFile) }
        let input = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
        defer { try? input.close() }
        var info = stat()
        let limit = WebAgentProvider.maxPreviewBytes
        guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
              info.st_size > 0, info.st_size <= limit else { throw URLError(.cannotOpenFile) }
        let key = Self.digest([viewID, String(info.st_ino), String(info.st_size),
                               String(info.st_mtimespec.tv_sec), String(info.st_mtimespec.tv_nsec)])
        if let cached = await ChatResolvedImageCache.shared.image(forKey: key) { return cached }
        try Task.checkCancellation()
        guard let data = try input.read(upToCount: limit + 1), data.count <= limit else {
            throw URLError(.dataLengthExceedsMaximum)
        }
        return try await decode(data, key: key)
    }

    private func decode(_ data: Data, key: String) async throws -> UIImage {
        try Task.checkCancellation()
        // Downsample large screenshots/photos via ImageIO so a 48MP/6K image never allocates
        // 100-256 MB of RGBA pixel backing store and triggers Jetsam OOM in inline chat cards.
        let maxPixelSize = 1600
        let decoded: UIImage? = {
            guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceShouldCacheImmediately: true,
                kCGImageSourceThumbnailMaxPixelSize: maxPixelSize,
            ]
            if let cg = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary),
               cg.width > 0, cg.height > 0 {
                return UIImage(cgImage: cg)
            }
            return nil
        }()
        guard let image = decoded ?? UIImage(data: data), let cg = image.cgImage,
              cg.width > 0, cg.height > 0, cg.width <= (64 * 1024 * 1024) / cg.height
        else { throw URLError(.cannotDecodeContentData) }
        let ready = cg.width * cg.height <= 4_194_304 ? (image.preparingForDisplay() ?? image) : image
        try Task.checkCancellation()
        await ChatResolvedImageCache.shared.store(ready, forKey: key)
        return ready
    }
}

struct ChatResolvedImageView: View {
    @Environment(\.iosChatImageRemoteHostContext) private var hostContext
    @Environment(\.iosHostScreenshotPinnedSHA256) private var boundPinnedSHA256

    let uri: String
    var altText: String? = nil
    var conversationID: String? = nil
    var artifactID: String? = nil
    var remoteHostBaseURL: URL? = nil
    var remoteHostToken: String? = nil
    var remoteHostPinnedCert: String? = nil
    var maxWidth: CGFloat? = nil
    var maxHeight: CGFloat = 260
    var cornerRadius: CGFloat = DesignTokens.radius_md

    @State private var credentialsChanged = 0

    var body: some View {
        let base = remoteHostBaseURL ?? hostContext?.baseURL
        let inherited = remoteHostBaseURL == nil || remoteHostBaseURL == hostContext?.baseURL
        let request = ChatImageResource(
            uri: uri.trimmingCharacters(in: .whitespacesAndNewlines),
            conversationID: conversationID?.nonEmpty ?? hostContext?.conversationID?.nonEmpty,
            artifactID: artifactID?.nonEmpty, baseURL: base,
            pin: remoteHostPinnedCert?.nonEmpty ?? (inherited ? hostContext?.pinnedCertificateSHA256?.nonEmpty ?? boundPinnedSHA256?.nonEmpty : nil),
            explicitToken: remoteHostToken?.nonEmpty ?? (inherited ? hostContext?.token?.nonEmpty : nil)
        )
        ChatImagePreview(request: request, altText: altText, maxWidth: maxWidth, maxHeight: maxHeight, cornerRadius: cornerRadius)
            .id("\(request.viewID):\(credentialsChanged)")
            .onReceive(NotificationCenter.default.publisher(for: ModelSelectionManager.webHostCredentialsChanged).receive(on: RunLoop.main)) { change in
                guard let base else { return }
                if let account = change.object as? String,
                   ModelSelectionManager.normalizedWebHostURL(base.absoluteString) != account { return }
                credentialsChanged &+= 1
            }
    }
}

private struct ChatImagePreview: View {
    @Environment(\.colorScheme) private var colorScheme
    let request: ChatImageResource
    let altText: String?
    let maxWidth: CGFloat?
    let maxHeight: CGFloat
    let cornerRadius: CGFloat

    @State private var loadedImage: UIImage?
    @State private var loadFailed = false
    @State private var reloadToken = 0
    @State private var showLightbox = false

    var body: some View {
        Group {
            if let image = loadedImage {
                Button { showLightbox = true } label: {
                    Image(uiImage: image).resizable().scaledToFit().frame(maxWidth: maxWidth, maxHeight: maxHeight)
                        .clipShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
                        .overlay { RoundedRectangle(cornerRadius: cornerRadius, style: .continuous).strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10), lineWidth: 0.75) }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(altText?.nonEmpty ?? NSLocalizedString("chat.image.preview", value: "Image", comment: ""))
                .accessibilityHint(NSLocalizedString("chat.image.tap_to_zoom", value: "Opens the image in full screen", comment: ""))
                .accessibilityIdentifier("chat.image.preview")
                .fullScreenCover(isPresented: $showLightbox) { ChatImageLightboxSheet(image: image, title: altText?.nonEmpty) }
            } else if loadFailed {
                HStack(spacing: 8) {
                    Image(systemName: "photo").font(.caption).foregroundStyle(.secondary)
                    Text(NSLocalizedString("chat.image.load_failed", value: "Couldn’t load the image", comment: "")).font(.caption).foregroundStyle(.secondary)
                    Button { loadFailed = false; reloadToken &+= 1 } label: { Image(systemName: "arrow.clockwise").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor) }
                        .buttonStyle(.plain).accessibilityLabel(NSLocalizedString("common.retry", value: "Retry", comment: ""))
                        .accessibilityIdentifier("chat.image.retry")
                }
                .padding(.horizontal, 10).padding(.vertical, 8)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
                .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous).strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75) }
            } else {
                HStack(spacing: 8) {
                    ProgressView().scaleEffect(0.75)
                    Text(NSLocalizedString("chat.image.loading", value: "Loading image…", comment: "")).font(.caption).foregroundStyle(.secondary)
                }
                .padding(.horizontal, 12).padding(.vertical, 10)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
            }
        }
        .task(id: reloadToken) {
            guard loadedImage == nil else { return }
            do {
                let image = try await request.load()
                try Task.checkCancellation()
                loadedImage = image
            } catch {
                if !Task.isCancelled { loadFailed = true }
            }
        }
    }
}

struct ChatImageLightboxSheet: View {
    @Environment(\.dismiss) private var dismiss
    let image: UIImage
    var title: String? = nil

    @State private var scale: CGFloat = 1.0
    @State private var lastScale: CGFloat = 1.0
    @State private var offset: CGSize = .zero
    @State private var lastOffset: CGSize = .zero
    @State private var showShareSheet = false
    @State private var saveToastMessage: String?
    @State private var saveToastIsError = false
    @State private var toastTask: Task<Void, Never>?
    @State private var activePhotoSaver: ChatPhotoAlbumSaver?

    private func resetZoom(to target: CGFloat = 1.0) {
        scale = target; lastScale = target; offset = .zero; lastOffset = .zero
    }

    private func circleButton(icon: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon).font(.body.weight(.semibold)).foregroundStyle(.white)
                .frame(width: 40, height: 40).background(.ultraThinMaterial, in: Circle())
        }.accessibilityLabel(label)
    }

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            GeometryReader { geometry in
                Image(uiImage: image).resizable().scaledToFit()
                    .frame(width: geometry.size.width, height: geometry.size.height)
                    .scaleEffect(scale).offset(offset)
                    .gesture(magnificationGesture)
                    .simultaneousGesture(panGesture, including: scale > 1.01 ? .all : .none)
                    .onTapGesture(count: 2) {
                        withAnimation(.spring(response: 0.28, dampingFraction: 0.85)) { resetZoom(to: scale > 1.05 ? 1.0 : 2.5) }
                    }
            }
            VStack {
                HStack(spacing: 12) {
                    circleButton(icon: "xmark", label: L10n.close) { dismiss() }
                    if let title = title?.nonEmpty {
                        Text(title).font(.subheadline.weight(.medium)).foregroundStyle(.white.opacity(0.92)).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 8)
                    circleButton(icon: "square.and.arrow.down", label: NSLocalizedString("chat.image.save_to_photos", value: "Save to Photos", comment: "Save image to Photos")) { saveToPhotos() }
                    circleButton(icon: "square.and.arrow.up", label: NSLocalizedString("chat.image.share", value: "Share", comment: "Share image")) { showShareSheet = true }
                }.padding(.horizontal, 16).padding(.top, 12)
                Spacer()
                if let toast = saveToastMessage {
                    Label(toast, systemImage: saveToastIsError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                        .font(.footnote.weight(.semibold)).foregroundStyle(.white)
                        .padding(.horizontal, 14).padding(.vertical, 10)
                        .background(saveToastIsError ? DesignTokens.dangerColor.opacity(0.85) : Color.black.opacity(0.75), in: Capsule())
                        .overlay(Capsule().strokeBorder(Color.white.opacity(0.18), lineWidth: 0.75))
                        .padding(.bottom, 28).transition(.opacity.combined(with: .move(edge: .bottom)))
                }
            }
        }
        .statusBarHidden(true)
        .sheet(isPresented: $showShareSheet) { ChatImageShareSheet(image: image) }
        .onDisappear { toastTask?.cancel() }
    }

    private var magnificationGesture: some Gesture {
        MagnificationGesture()
            .onChanged { value in
                let next = min(max(lastScale * value, 1.0), 5.0)
                scale = next
                if next <= 1.01 { offset = .zero; lastOffset = .zero }
            }
            .onEnded { _ in
                if scale < 1.05 { withAnimation(.spring(response: 0.25, dampingFraction: 0.85)) { resetZoom() } }
                else { lastScale = scale }
            }
    }

    private var panGesture: some Gesture {
        DragGesture()
            .onChanged { offset = CGSize(width: lastOffset.width + $0.translation.width, height: lastOffset.height + $0.translation.height) }
            .onEnded { _ in lastOffset = offset }
    }

    private func saveToPhotos() {
        let saver = ChatPhotoAlbumSaver { error in
            activePhotoSaver = nil
            if let error {
                NolaHaptics.warning()
                presentToast(String(format: NSLocalizedString("chat.image.save_failed_format", value: "Failed to save photo: %@", comment: "Failed to save image to Photos"), error.localizedDescription), isError: true)
            } else {
                NolaHaptics.success()
                presentToast(NSLocalizedString("chat.image.saved_to_photos", value: "Saved to Photos", comment: "Image saved to Photos toast"), isError: false)
            }
        }
        activePhotoSaver = saver; saver.save(image)
    }

    private func presentToast(_ message: String, isError: Bool) {
        toastTask?.cancel()
        withAnimation(.easeOut(duration: 0.18)) { saveToastIsError = isError; saveToastMessage = message }
        toastTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(2.2)) } catch { return }
            withAnimation(.easeIn(duration: 0.2)) { saveToastMessage = nil }
        }
    }
}

private final class ChatPhotoAlbumSaver: NSObject {
    private let onComplete: @MainActor (Error?) -> Void
    init(onComplete: @escaping @MainActor (Error?) -> Void) { self.onComplete = onComplete }
    func save(_ image: UIImage) { UIImageWriteToSavedPhotosAlbum(image, self, #selector(handleSaveCompletion(_:didFinishSavingWithError:contextInfo:)), nil) }
    @objc private func handleSaveCompletion(_ image: UIImage, didFinishSavingWithError error: Error?, contextInfo: UnsafeMutableRawPointer?) {
        Task { @MainActor in onComplete(error) }
    }
}

private struct ChatImageShareSheet: UIViewControllerRepresentable {
    let image: UIImage
    func makeUIViewController(context: Context) -> UIActivityViewController { UIActivityViewController(activityItems: [image], applicationActivities: nil) }
    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
}

struct ChatArtifactImagePreview: View {
    let uri: String
    let mimeType: String?
    var conversationID: String? = nil
    var artifactID: String? = nil
    var altText: String? = nil

    private var isImageMime: Bool {
        if let mime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !mime.isEmpty { return mime.hasPrefix("image/") }
        let pathExt = (uri.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).pathExtension.lowercased().split(separator: "?").first.map(String.init) ?? ""
        return ["png", "jpg", "jpeg", "gif", "webp", "heic", "heif", "bmp", "tiff"].contains(pathExt)
    }

    private var isVideoMime: Bool {
        Self.matchesVideo(uri: uri, mimeType: mimeType)
    }

    static func matchesVideo(uri: String, mimeType: String?) -> Bool {
        if let mime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased(), !mime.isEmpty { return mime.hasPrefix("video/") }
        let pathExt = (uri.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).pathExtension.lowercased().split(separator: "?").first.map(String.init) ?? ""
        return ["mp4", "m4v", "mov", "webm"].contains(pathExt)
    }

    var body: some View {
        if isImageMime {
            ChatResolvedImageView(uri: uri, altText: altText, conversationID: conversationID, artifactID: artifactID, maxWidth: 280, maxHeight: 190)
        } else if isVideoMime {
            ChatArtifactVideoPreview(uri: uri, mimeType: mimeType, conversationID: conversationID, artifactID: artifactID, title: altText)
        }
    }
}

private struct ChatArtifactVideoPreview: View {
    @Environment(\.iosChatImageRemoteHostContext) private var hostContext
    @Environment(\.iosHostScreenshotPinnedSHA256) private var boundPinnedSHA256
    @Environment(\.colorScheme) private var colorScheme

    let uri: String
    let mimeType: String?
    var conversationID: String? = nil
    var artifactID: String? = nil
    var title: String? = nil

    @State private var playableURL: URL?
    @State private var player: AVPlayer?
    @State private var loadFailed = false
    @State private var reloadToken = 0
    @State private var showFullscreen = false

    private var resolvedExtension: String {
        let lowerMime = mimeType?.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() ?? ""
        if lowerMime.contains("quicktime") { return "mov" }
        if lowerMime.contains("webm") { return "webm" }
        let ext = (uri.trimmingCharacters(in: .whitespacesAndNewlines) as NSString).pathExtension.lowercased().split(separator: "?").first.map(String.init) ?? ""
        return ["mp4", "m4v", "mov", "webm"].contains(ext) ? ext : "mp4"
    }

    var body: some View {
        Group {
            if let player, let playableURL {
                VStack(alignment: .leading, spacing: 6) {
                    VideoPlayer(player: player)
                        .frame(maxWidth: 320, minHeight: 180, maxHeight: 220)
                        .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous)
                                .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.10), lineWidth: 0.75)
                        }
                    HStack(spacing: 12) {
                        Button {
                            player.pause()
                            showFullscreen = true
                        } label: {
                            Label(NSLocalizedString("chat.video.fullscreen", value: "Full screen", comment: "Open video full screen"), systemImage: "arrow.up.left.and.arrow.down.right")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(DesignTokens.primaryColor)
                        }
                        .buttonStyle(.plain)
                        Spacer()
                    }
                }
                .fullScreenCover(isPresented: $showFullscreen) {
                    ChatVideoPlayerSheet(videoURL: playableURL, title: title?.nonEmpty)
                }
            } else if loadFailed {
                HStack(spacing: 8) {
                    Image(systemName: "film").font(.caption).foregroundStyle(.secondary)
                    Text(NSLocalizedString("chat.video.load_failed", value: "Couldn’t load the video", comment: "")).font(.caption).foregroundStyle(.secondary)
                    Button { loadFailed = false; reloadToken &+= 1 } label: {
                        Image(systemName: "arrow.clockwise").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel(NSLocalizedString("common.retry", value: "Retry", comment: ""))
                }
                .padding(.horizontal, 10).padding(.vertical, 8)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
                .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous).strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75) }
            } else {
                HStack(spacing: 8) {
                    ProgressView().scaleEffect(0.75)
                    Text(NSLocalizedString("chat.video.loading", value: "Loading video…", comment: "")).font(.caption).foregroundStyle(.secondary)
                }
                .padding(.horizontal, 12).padding(.vertical, 10)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
            }
        }
        .task(id: "\(uri)|\(conversationID ?? "")|\(artifactID ?? "")|\(reloadToken)") {
            guard playableURL == nil else { return }
            do {
                let resolved = try await resolveVideoURL()
                try Task.checkCancellation()
                playableURL = resolved
                player = AVPlayer(url: resolved)
            } catch {
                if !Task.isCancelled { loadFailed = true }
            }
        }
        .onDisappear { player?.pause() }
    }

    private func resolveVideoURL() async throws -> URL {
        let trimmed = uri.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { throw URLError(.badURL) }
        if !trimmed.hasPrefix("/api/"), !trimmed.hasPrefix("//"),
           let fileURL = trimmed.hasPrefix("/") ? URL(filePath: trimmed) : URL(string: trimmed),
           fileURL.isFileURL, FileManager.default.fileExists(atPath: fileURL.path) {
            return fileURL
        }
        let baseURL = hostContext?.baseURL
        let pin = hostContext?.pinnedCertificateSHA256?.nonEmpty ?? boundPinnedSHA256?.nonEmpty
        let convID = conversationID?.nonEmpty ?? hostContext?.conversationID?.nonEmpty
        let cacheDir = FileManager.default.temporaryDirectory.appendingPathComponent("nola-video-cache", isDirectory: true)
        let key = Data(SHA256.hash(data: Data("\(trimmed)|\(convID ?? "")|\(artifactID ?? "")|\(baseURL?.absoluteString ?? "")".utf8)))
            .map { String(format: "%02x", $0) }.joined()
        let cached = cacheDir.appendingPathComponent("\(key).\(resolvedExtension)")
        if FileManager.default.fileExists(atPath: cached.path) { return cached }

        if let url = URL(string: trimmed), url.scheme?.lowercased() == "https",
           baseURL.map({ $0.host?.lowercased() != url.host?.lowercased() }) ?? true {
            return try await WebAgentProvider.downloadHostResourceToFile(from: url, destination: cached)
        }
        guard let baseURL else { throw URLError(.badURL) }
        let root = AppleRemoteHostURL.apiURL(baseURL: baseURL, path: "")
        let targetURLs: [URL]
        if trimmed.hasPrefix("/api/"), let path = URLComponents(string: trimmed),
           var components = URLComponents(url: root, resolvingAgainstBaseURL: false) {
            components.percentEncodedPath += "/" + String(path.percentEncodedPath.dropFirst("/api/".count))
            components.percentEncodedQuery = path.percentEncodedQuery
            targetURLs = components.url.map { [$0] } ?? []
        } else if let convID, !convID.contains("/"), !convID.contains("..") {
            let pathName = (trimmed.hasPrefix("/") ? URL(filePath: trimmed) : URL(string: trimmed))?.lastPathComponent
            let candidates = [artifactID, pathName].compactMap { $0?.trimmingCharacters(in: .whitespacesAndNewlines) }
                .filter { !$0.isEmpty && !$0.contains("/") && !$0.contains("..") }
            let artifacts = root.appendingPathComponent("chat/conversations").appendingPathComponent(convID).appendingPathComponent("artifacts")
            targetURLs = candidates.map { artifacts.appendingPathComponent($0) }
        } else if let direct = URL(string: trimmed) {
            targetURLs = [direct]
        } else {
            targetURLs = []
        }
        guard !targetURLs.isEmpty else { throw URLError(.badURL) }
        let token: String
        if let explicit = hostContext?.token?.nonEmpty {
            token = explicit
        } else if ModelSelectionManager.pairedWebHostIdentity(for: baseURL) != nil,
                  let saved = ModelSelectionManager.webHostToken(for: baseURL.absoluteString), !saved.isEmpty {
            token = saved
        } else {
            throw URLError(.userAuthenticationRequired)
        }
        _ = try await WebAgentProvider.makeEndpoint(baseURL: baseURL, token: token, pinnedCertificateSHA256: pin)
        for (idx, url) in targetURLs.enumerated() {
            do {
                return try await WebAgentProvider.downloadHostResourceToFile(from: url, destination: cached, token: token, pinnedCertificateSHA256: pin)
            } catch {
                if idx == targetURLs.count - 1 { throw error }
            }
        }
        throw URLError(.fileDoesNotExist)
    }
}

private struct ChatVideoPlayerSheet: View {
    @Environment(\.dismiss) private var dismiss
    let videoURL: URL
    var title: String? = nil

    @State private var player: AVPlayer?
    @State private var showShareSheet = false
    @State private var saveToastMessage: String?
    @State private var saveToastIsError = false
    @State private var toastTask: Task<Void, Never>?
    @State private var activeVideoSaver: ChatVideoAlbumSaver?

    private func circleButton(icon: String, label: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon).font(.body.weight(.semibold)).foregroundStyle(.white)
                .frame(width: 40, height: 40).background(.ultraThinMaterial, in: Circle())
        }.accessibilityLabel(label)
    }

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            if let player {
                VideoPlayer(player: player).ignoresSafeArea()
            }
            VStack {
                HStack(spacing: 12) {
                    circleButton(icon: "xmark", label: L10n.close) { dismiss() }
                    if let title = title?.nonEmpty {
                        Text(title).font(.subheadline.weight(.medium)).foregroundStyle(.white.opacity(0.92)).lineLimit(1).truncationMode(.middle)
                    }
                    Spacer(minLength: 8)
                    circleButton(icon: "square.and.arrow.down", label: NSLocalizedString("chat.image.save_to_photos", value: "Save to Photos", comment: "Save video to Photos")) { saveToPhotos() }
                    circleButton(icon: "square.and.arrow.up", label: NSLocalizedString("chat.image.share", value: "Share", comment: "Share video")) { showShareSheet = true }
                }.padding(.horizontal, 16).padding(.top, 12)
                Spacer()
                if let toast = saveToastMessage {
                    Label(toast, systemImage: saveToastIsError ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                        .font(.footnote.weight(.semibold)).foregroundStyle(.white)
                        .padding(.horizontal, 14).padding(.vertical, 10)
                        .background(saveToastIsError ? DesignTokens.dangerColor.opacity(0.85) : Color.black.opacity(0.75), in: Capsule())
                        .overlay(Capsule().strokeBorder(Color.white.opacity(0.18), lineWidth: 0.75))
                        .padding(.bottom, 28)
                }
            }
        }
        .statusBarHidden(true)
        .onAppear {
            let av = AVPlayer(url: videoURL)
            player = av
            av.play()
        }
        .onDisappear {
            player?.pause()
            toastTask?.cancel()
        }
        .sheet(isPresented: $showShareSheet) { ChatFileShareSheet(url: videoURL) }
    }

    private func saveToPhotos() {
        guard UIVideoAtPathIsCompatibleWithSavedPhotosAlbum(videoURL.path) else {
            NolaHaptics.warning()
            presentToast(NSLocalizedString("chat.video.save_unsupported", value: "This video format cannot be saved to Photos", comment: ""), isError: true)
            return
        }
        let saver = ChatVideoAlbumSaver { error in
            activeVideoSaver = nil
            if let error {
                NolaHaptics.warning()
                presentToast(String(format: NSLocalizedString("chat.image.save_failed_format", value: "Failed to save photo: %@", comment: ""), error.localizedDescription), isError: true)
            } else {
                NolaHaptics.success()
                presentToast(NSLocalizedString("chat.image.saved_to_photos", value: "Saved to Photos", comment: ""), isError: false)
            }
        }
        activeVideoSaver = saver
        saver.save(path: videoURL.path)
    }

    private func presentToast(_ message: String, isError: Bool) {
        toastTask?.cancel()
        withAnimation(.easeOut(duration: 0.18)) { saveToastIsError = isError; saveToastMessage = message }
        toastTask = Task { @MainActor in
            do { try await Task.sleep(for: .seconds(2.2)) } catch { return }
            withAnimation(.easeIn(duration: 0.2)) { saveToastMessage = nil }
        }
    }
}

private final class ChatVideoAlbumSaver: NSObject {
    private let onComplete: @MainActor (Error?) -> Void
    init(onComplete: @escaping @MainActor (Error?) -> Void) { self.onComplete = onComplete }
    func save(path: String) {
        UISaveVideoAtPathToSavedPhotosAlbum(path, self, #selector(handleSaveCompletion(_:didFinishSavingWithError:contextInfo:)), nil)
    }
    @objc private func handleSaveCompletion(_ videoPath: String, didFinishSavingWithError error: Error?, contextInfo: UnsafeMutableRawPointer?) {
        Task { @MainActor in onComplete(error) }
    }
}

private struct ChatFileShareSheet: UIViewControllerRepresentable {
    let url: URL
    func makeUIViewController(context: Context) -> UIActivityViewController { UIActivityViewController(activityItems: [url], applicationActivities: nil) }
    func updateUIViewController(_ uiViewController: UIActivityViewController, context: Context) {}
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

    private var coreOrigin: Bool { origin.kind == "builtin" || origin.kind == "core" }

    // The live journal can repeat a generated summary in three fields. Do
    // not translate raw tool output, including strings that look like one.
    var wrappedSummary: String? {
        guard coreOrigin, let fields = output?.journalObject, fields.count == 2,
              fields["is_error"]?.journalBool != nil, let text = fields["summary"]?.journalString,
              summary == nil || text == summary else { return nil }
        return text
    }

    func localizedResultSummary(locale: Locale) -> String? {
        guard coreOrigin else { return summary }
        if let count = localizedCountSummary { return count }
        guard let raw = summary ?? wrappedSummary else { return nil }
        return AppleToolSummary.localized(raw, capabilityID: capabilityID, locale: locale)
    }

    private var localizedCountSummary: String? {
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

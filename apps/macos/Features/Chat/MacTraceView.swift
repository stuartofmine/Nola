// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Presents one macOS agent trace, including file references and expandable tool details.

import Foundation
import SwiftUI

struct MacTraceRow: View {
    let trace: MacAssistantTrace
    let allowsCollapse: Bool
    @Environment(\.macOpenFileReference) private var openFileReference
    @Environment(\.journalSingleTool) private var singleTool
    @Environment(\.journalPresentationOwner) private var owner
    @Environment(\.journalProcessPartIDs) private var processPartIDs
    @Environment(\.locale) private var locale
    @State private var localExpanded: Bool
    @State private var showsFullResult = false

    init(
        trace: MacAssistantTrace,
        initiallyExpanded: Bool? = nil,
        allowsCollapse: Bool = true
    ) {
        self.trace = trace
        self.allowsCollapse = allowsCollapse
        _localExpanded = State(
            initialValue: allowsCollapse
                ? initiallyExpanded
                ?? MacAssistantTraceTimelinePolicy.initiallyExpandsDetails(for: trace.state)
                : true
        )
    }

    private var isCommand: Bool { AppleToolDisplayName.isCommand(trace.capabilityID) }

    private func localizedSummary(_ text: String) -> String {
        AppleToolSummary.localized(text, capabilityID: trace.capabilityID, locale: locale)
    }

    /// Some v2 projections expose the same status as summary, preview and a
    /// structured result. Preserve additional fields and independent output.
    private var summaryOnly: Bool {
        guard let tool = trace.tool, let summary = tool.summary, !summary.isEmpty else { return false }
        guard let result = tool.output else { return tool.outputPreview == nil || tool.outputPreview == summary }
        guard let fields = result.journalObject else { return false }
        return fields.count == 2 && fields["summary"]?.journalString == summary && fields["is_error"]?.journalBool != nil
    }

    private var inlineDetails: Bool {
        // Keep a standalone file link accessible even without a payload.
        singleTool && trace.kind == .tool && (trace.tool != nil || fileReadOperation == nil)
    }
    private var isExpanded: Bool {
        get {
            if inlineDetails || !allowsCollapse { return true }
            return trace.externalID.flatMap { owner?.expansions[$0]?.userChoice } ?? localExpanded
        }
        nonmutating set {
            if let id = trace.externalID, let owner {
                if newValue { owner.retainProcessExpansion(partIDs: [id], in: processPartIDs) }
                var choice = owner.expansions[id] ?? MacJournalActivityExpansion()
                choice.setExpanded(newValue)
                owner.expansions[id] = choice
            } else { localExpanded = newValue }
        }
    }

    private var headerIsButton: Bool {
        allowsCollapse && !(trace.tool == nil && fileReadOperation != nil)
    }

    private var headerInsets: EdgeInsets {
        headerIsButton ? MacDesignTokens.Control.textInsets : EdgeInsets()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if !inlineDetails { traceHeader }

            ReasoningReveal(expanded: isExpanded) {
                VStack(alignment: .leading, spacing: 8) {
                    payload
                    if let tool = trace.tool {
                        if let summary = tool.summary, !summaryOnly {
                            traceDetailBlock(title: String(localized: "Summary"), text: localizedSummary(summary))
                        }
                        if let preview = tool.outputPreview, tool.output != nil, preview != tool.summary {
                            // A structured result, including null, does not
                            // erase the independently supplied preview.
                            traceDetailBlock(title: String(localized: "Preview"), text: preview)
                        }
                        traceDetailBlock(title: String(localized: "Source"), text: [tool.sourceLabel, tool.origin.namespace]
                            .compactMap { $0 }.joined(separator: " · "))
                        if let permission = tool.permission {
                            // Disclosure only; executable approval continues to
                            // use the independently owned pending challenge.
                            traceDetailBlock(title: String(localized: "Permission"), text: [permission.permissionDomain,
                                permission.rationale, permission.decision].compactMap { $0 }.joined(separator: " · "))
                        }
                        ForEach(Array(tool.artifacts.enumerated()), id: \.offset) { _, artifact in
                            VStack(alignment: .leading, spacing: 2) {
                                Text([artifact.name, artifact.operation, artifact.mimeType].compactMap { $0 }.joined(separator: " · "))
                                Text(artifact.uri).font(.system(size: 10, design: .monospaced))
                            }
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                        }
                    }
                    if !secondaryFileLinks.isEmpty {
                        fileLinks(secondaryFileLinks)
                    }
                }
                .padding(.leading, inlineDetails ? 0 : headerInsets.leading + 24)
                .padding(.trailing, inlineDetails ? 0 : headerInsets.trailing)
                .padding(.top, inlineDetails ? 0 : 6)
                .onAppear { if inlineDetails { isExpanded = true } }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var payload: some View {
        let arguments = trace.tool != nil || fileReadOperation == nil
            ? MacToolTraceDisplayPolicy.parameters(for: trace) : nil
        let output: String
        if summaryOnly, let summary = trace.tool?.summary {
            output = localizedSummary(summary)
        } else if trace.tool == nil {
            output = localizedSummary(displayedResult ?? (trace.state == .failed ? trace.detail : ""))
        } else {
            output = displayedResult ?? (trace.state == .failed ? trace.detail : "")
        }
        return AppleToolPayload(
            outputTitle: String(localized: "Result"),
            inputTitle: isCommand ? String(localized: "Command") : String(localized: "Parameters"),
            hasOutput: !output.isEmpty,
            hasInput: arguments?.isEmpty == false,
            outputCopyText: output.isEmpty ? nil : output,
            inputCopyText: arguments
        ) {
            payloadText(output, failed: trace.state == .failed)
            if !summaryOnly && resultIsTruncated {
                Button(showsFullResult ? String(localized: "Show Less") : String(localized: "Show All")) {
                    showsFullResult.toggle()
                }
                .buttonStyle(.plain)
                .foregroundStyle(Color.accentColor)
            }
        } input: {
            payloadText(arguments ?? "", failed: false)
        }
    }

    private func payloadText(_ text: String, failed: Bool) -> some View {
        let body = Text(verbatim: text)
            .font(.system(size: 12, design: .monospaced))
            .foregroundStyle(failed ? MacDesignColor.danger : Color.primary)
            .lineSpacing(2).textSelection(.enabled)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
        return ViewThatFits(in: .vertical) {
            body
            ScrollView { body }
        }.frame(maxHeight: 190, alignment: .topLeading)
    }

    @ViewBuilder
    private var traceHeader: some View {
        if headerIsButton {
            Button(action: toggleDetails) { traceHeaderContent }
                .buttonStyle(MacActionButtonStyle(contentInsets: headerInsets))
                .help(isExpanded ? String(localized: "Collapse Details") : String(localized: "Expand Details"))
                .accessibilityValue(isExpanded ? String(localized: "Expanded") : String(localized: "Collapsed"))
        } else {
            traceHeaderContent
        }
    }

    private func toggleDetails() {
        withAnimation(ReasoningMotion.reveal) {
            isExpanded.toggle()
        }
    }

    private var traceHeaderContent: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Group {
                if trace.state == .running {
                    MacBreathingStatusLight(diameter: 16)
                } else {
                    Image(systemName: trace.kind == .plan ? "list.bullet.clipboard" : trace.toolSymbol)
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(statusColor)
                }
            }
            .frame(width: 16, height: 16)

            if trace.tool == nil, let fileReadOperation {
                HStack(spacing: 4) {
                    Text(String(localized: "Read", table: "Chat"))
                    if let reference = fileOperationReference(fileReadOperation) {
                        Button {
                            openFileReference(reference)
                        } label: {
                            Text(reference.url.lastPathComponent)
                                .foregroundStyle(Color.accentColor)
                                .lineLimit(1)
                        }
                        .buttonStyle(.plain)
                        .help(reference.url.path)
                    } else {
                        Text(URL(fileURLWithPath: fileReadOperation.path).lastPathComponent)
                            .lineLimit(1)
                    }
                    if let lineDescription = fileLineDescription(fileReadOperation) {
                        Text(lineDescription)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                .font(.system(size: 11.5, weight: .semibold))
                .layoutPriority(1)
            } else {
                Text(isCommand ? MacToolPresentationPolicy.displayTitle(for: trace.capabilityID)
                    : MacToolPresentationPolicy.displayTitle(for: trace))
                .font(.system(size: 11.5, weight: .semibold))
                .lineLimit(1)
                .truncationMode(.middle)
                .layoutPriority(1)
            }

            if isCommand, let program = AppleToolDisplayName.commandPreview(capabilityID: trace.capabilityID, arguments: trace.arguments) {
                Text(verbatim: program).font(.system(.callout, design: .monospaced)).foregroundStyle(.secondary)
            } else if !isCommand, let detail = MacToolTraceDisplayPolicy.headerDetail(for: trace) {
                Text("· \(localizedSummary(detail))")
                    .font(.system(size: 10.5))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .layoutPriority(0)
            }

            if !(trace.tool == nil && fileReadOperation != nil) { Spacer(minLength: 8) }
            if trace.state == .failed {
                Text(String(localized: "Failed"))
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(MacDesignColor.danger)
            } else if trace.state == .waiting {
                Text(String(localized: "Waiting"))
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(MacDesignColor.warning)
            }
            if allowsCollapse {
                if trace.tool == nil && fileReadOperation != nil {
                    // File links retain their own action; the remaining trailing
                    // space belongs to the disclosure, not the link.
                    Button(action: toggleDetails) {
                        disclosureChevron.frame(maxWidth: .infinity, alignment: .trailing)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(MacActionButtonStyle(contentInsets: .init()))
                    .help(isExpanded ? String(localized: "Collapse Details") : String(localized: "Expand Details"))
                    .accessibilityLabel(isExpanded ? String(localized: "Collapse Details") : String(localized: "Expand Details"))
                } else {
                    disclosureChevron.accessibilityHidden(true)
                }
            }
        }
        .padding(.vertical, 1)
        .contentShape(Rectangle())
        .accessibilityElement(children: .contain)
    }

    private var disclosureChevron: some View {
        Image(systemName: "chevron.down")
            .font(.system(size: 11, weight: .semibold))
            .foregroundStyle(.secondary)
            .rotationEffect(.degrees(isExpanded ? 180 : 0))
            .frame(width: 32, height: 32)
    }

    private func traceDetailBlock(title: String, text: String) -> some View {
        HStack(alignment: .top, spacing: 10) {
            Text(title)
                .font(.system(size: 10.5, weight: .semibold))
                .foregroundStyle(.secondary)
                .frame(minWidth: 68, alignment: .leading)
                .fixedSize()
            Text(text)
                .font(.system(size: 11, design: .monospaced))
                .foregroundStyle(.secondary)
                .lineSpacing(1)
                .textSelection(.enabled)
        }
        .padding(.vertical, 0)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var fullResult: String? {
        MacToolTraceDisplayPolicy.fullResult(for: trace)
    }

    private var resultIsTruncated: Bool {
        guard let fullResult,
              let preview = MacToolTraceDisplayPolicy.result(for: trace) else {
            return false
        }
        return fullResult != preview
    }

    private var displayedResult: String? {
        guard let fullResult else { return nil }
        guard !showsFullResult else { return fullResult }
        return MacToolTraceDisplayPolicy.result(for: trace)
    }

    private var fileReadOperation: MacToolFileOperation? {
        MacToolTraceDisplayPolicy.fileReadOperation(for: trace)
    }

    private var secondaryFileLinks: [String] {
        guard let files = trace.affectedFiles else { return [] }
        guard let primaryPath = fileReadOperation?.path else { return files }
        let primaryURL = URL(fileURLWithPath: primaryPath).standardizedFileURL
        return files.filter {
            URL(fileURLWithPath: $0).standardizedFileURL != primaryURL
        }
    }

    private func fileOperationReference(_ operation: MacToolFileOperation) -> MacCodeReference? {
        let target = operation.startLine.map { "\(operation.path):\($0)" } ?? operation.path
        return fileReference(for: target)
    }

    private func fileLineDescription(_ operation: MacToolFileOperation) -> String? {
        if let start = operation.startLine, let end = operation.endLine {
            return String(
                format: String(localized: "Lines %lld–%lld", table: "Chat"),
                Int64(start),
                Int64(end)
            )
        }
        if let start = operation.startLine {
            return String(
                format: String(localized: "Line %lld", table: "Chat"),
                Int64(start)
            )
        }
        return nil
    }

    @ViewBuilder
    private func fileLinks(_ paths: [String]) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(paths, id: \.self) { path in
                    if let reference = fileReference(for: path) {
                        Button {
                            openFileReference(reference)
                        } label: {
                            Label(fileLabel(for: reference), systemImage: "doc.text")
                                .font(.system(size: 10.5, weight: .medium))
                                .padding(.horizontal, 8)
                                .padding(.vertical, 5)
                                .background(
                                    Color.accentColor.opacity(0.08),
                                    in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                                )
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(Color.accentColor)
                        .help(reference.url.path)
                    }
                }
            }
        }
    }

    private func fileReference(for path: String) -> MacCodeReference? {
        let expanded = NSString(
            string: path.trimmingCharacters(in: .whitespacesAndNewlines)
        ).expandingTildeInPath
        let url = expanded.hasPrefix("file:")
            ? URL(string: expanded)
            : URL(fileURLWithPath: expanded)
        return url.flatMap(MacCodeReferenceParser.parse)
    }

    private func fileLabel(for reference: MacCodeReference) -> String {
        guard let target = reference.targetDescription else {
            return reference.url.lastPathComponent
        }
        return "\(reference.url.lastPathComponent):\(target.dropFirst())"
    }

    private var statusColor: Color {
        switch trace.state {
        case .running: return .accentColor
        case .waiting: return .orange
        case .completed: return .green
        case .failed: return .red
        case .cancelled: return .secondary
        case .incomplete: return .secondary
        }
    }
}

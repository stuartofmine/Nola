// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Provides bounded loading, readiness, search, empty-state, and user-input views.

import Combine
import Observation
import SwiftUI

struct MacUserInputCard: View {
    let request: MacRemoteUserInputRequest
    let submit: ([MacUserInputAnswer]) -> Void
    let cancel: () -> Void
    let later: () -> Void
    var errorMessage: String? = nil
    @State private var selectedOptions: [String: String] = [:]
    @State private var writtenAnswers: [String: String] = [:]
    @Environment(\.colorScheme) private var colorScheme

    private var answers: [MacUserInputAnswer] {
        request.questions.compactMap { question in
            if let optionID = selectedOptions[question.id], question.options.contains(where: { $0.id == optionID }) {
                return MacUserInputAnswer(questionID: question.id, optionID: optionID, text: nil)
            }
            let text = normalizedText(for: question)
            guard question.allowsFreeform, !text.isEmpty else { return nil }
            return MacUserInputAnswer(questionID: question.id, optionID: nil, text: text)
        }
    }

    private var canSubmit: Bool {
        request.isOpen && !request.questions.isEmpty && request.questions.allSatisfy { question in
            if selectedOptions[question.id].map({ selected in question.options.contains { $0.id == selected } }) == true {
                return true
            }
            let text = normalizedText(for: question)
            if text.isEmpty { return !question.required }
            return question.allowsFreeform && text.unicodeScalars.count <= question.maxTextCharacters
        }
    }

    private func normalizedText(for question: MacRemoteUserInputQuestion) -> String {
        (writtenAnswers[question.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "questionmark.bubble.fill")
                    .font(.system(size: 13.5, weight: .semibold))
                    .foregroundStyle(.primary)
                    .frame(width: 28, height: 28)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(MacDesignColor.hairline, lineWidth: 0.75)
                    }
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 3) {
                    Text(request.header)
                        .font(.system(size: 14.5, weight: .semibold))
                        .accessibilityAddTraits(.isHeader)
                    Text(String(localized: "Your answers help Nola continue. You can answer later."))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
            }

            ForEach(request.questions) { question in
                questionForm(question)
            }

            if let errorMessage, !errorMessage.isEmpty {
                MacInlineNotice(message: errorMessage, kind: .failure)
                    .accessibilityIdentifier("user-input-error-\(request.id)")
            }

            Divider()
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    laterButton
                    Spacer(minLength: 12)
                    declineButton
                    submitButton
                }
                VStack(alignment: .trailing, spacing: 12) {
                    submitButton
                    HStack(spacing: 12) { laterButton; declineButton }
                }
            }
        }
        .font(.body)
        .controlSize(.large)
        .padding(18)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
        .accessibilityIdentifier("user-input-card-\(request.id)")
        .onChange(of: request) { oldRequest, newRequest in
            guard oldRequest.id != newRequest.id || oldRequest.revision != newRequest.revision
                || oldRequest.schemaDigest != newRequest.schemaDigest else { return }
            selectedOptions = [:]
            writtenAnswers = [:]
        }
    }

    @ViewBuilder
    private func questionForm(_ question: MacRemoteUserInputQuestion) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(question.prompt)
                    .font(.system(size: 13.5, weight: .semibold))
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
                Spacer(minLength: 8)
                Text(question.required ? String(localized: "Required") : String(localized: "Optional"))
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 2.5)
                    .background(
                        colorScheme == .dark ? Color.white.opacity(0.06) : Color.black.opacity(0.045),
                        in: Capsule()
                    )
            }

            VStack(spacing: 8) {
                ForEach(question.options, id: \.id) { option in
                    MacUserInputOptionRow(
                        label: option.label,
                        detail: option.detail,
                        isSelected: selectedOptions[question.id] == option.id,
                        isEnabled: request.isOpen,
                        action: { selectedOptions[question.id] = option.id }
                    )
                    .accessibilityAddTraits(selectedOptions[question.id] == option.id ? .isSelected : [])
                    .accessibilityIdentifier("user-input-option-\(question.id)-\(option.id)")
                }
            }

            if question.allowsFreeform {
                TextField(String(localized: "Write an answer"), text: Binding(
                    get: { writtenAnswers[question.id] ?? "" },
                    set: { value in
                        writtenAnswers[question.id] = value
                        selectedOptions[question.id] = nil
                    }
                ), axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(2...6)
                .disabled(!request.isOpen)
                .accessibilityLabel(question.prompt)
                .accessibilityIdentifier("user-input-text-\(question.id)")

                if selectedOptions[question.id] == nil && normalizedText(for: question).unicodeScalars.count > question.maxTextCharacters {
                    Label(String(localized: "Answer is too long. Limit: \(question.maxTextCharacters) characters."), systemImage: "exclamationmark.circle")
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if !question.required && (selectedOptions[question.id] != nil || !normalizedText(for: question).isEmpty) {
                Button(String(localized: "Clear answer")) {
                    selectedOptions[question.id] = nil
                    writtenAnswers[question.id] = nil
                }
                .buttonStyle(MacActionButtonStyle())
                .controlSize(.small)
                .disabled(!request.isOpen)
            }
        }
        .padding(14)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 12, style: .continuous)
                .strokeBorder(MacDesignColor.hairline, lineWidth: 0.75)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("user-input-question-\(question.id)")
    }

    private var laterButton: some View {
        Button(String(localized: "Answer later"), action: later)
            .buttonStyle(MacActionButtonStyle())
            .help(String(localized: "Hide these questions without sending an answer."))
            .accessibilityIdentifier("user-input-later")
    }

    private var declineButton: some View {
        Button(String(localized: "Decline to answer"), action: cancel)
            .buttonStyle(MacActionButtonStyle())
            .disabled(!request.isOpen)
            .help(String(localized: "Tell Nola you do not want to answer these questions."))
            .accessibilityIdentifier("user-input-decline")
    }

    private var submitButton: some View {
        Button(String(localized: "Send answers")) {
            guard canSubmit else { return }
            submit(answers)
        }
        .buttonStyle(.nolaProminent)
        .disabled(!canSubmit)
        .accessibilityIdentifier("user-input-submit")
    }
}

private struct MacUserInputOptionRow: View {
    let label: String
    let detail: String
    let isSelected: Bool
    let isEnabled: Bool
    let action: () -> Void
    @State private var isHovered = false
    @Environment(\.colorScheme) private var colorScheme

    private var fillColor: Color {
        if colorScheme == .dark {
            if isSelected { return Color(red: 44 / 255, green: 44 / 255, blue: 46 / 255) }
            if isHovered && isEnabled { return Color.white.opacity(0.085) }
            return Color.white.opacity(0.045)
        }
        if isSelected { return Color(red: 242 / 255, green: 242 / 255, blue: 247 / 255) }
        if isHovered && isEnabled { return MacDesignColor.hover }
        return MacDesignColor.panel
    }

    private var borderColor: Color {
        if isSelected {
            return colorScheme == .dark ? Color.white.opacity(0.24) : MacDesignColor.controlOutline
        }
        return isHovered && isEnabled
            ? (colorScheme == .dark ? Color.white.opacity(0.14) : MacDesignColor.controlOutline)
            : MacDesignColor.hairline
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 13, style: .continuous)
        Button(action: action) {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(isSelected ? Color.primary : Color.secondary)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(label)
                        .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                        .foregroundStyle(.primary)
                    if !detail.isEmpty {
                        Text(detail)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(nil)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 11)
            .frame(minHeight: 40)
            .background(fillColor, in: shape)
            .overlay {
                shape.strokeBorder(borderColor, lineWidth: 1)
            }
            .contentShape(shape)
        }
        // Native bordered buttons constrain their title to a single
        // line even when AX reports the full multiline description.
        .buttonStyle(.plain)
        .disabled(!isEnabled)
        .onHover { isHovered = isEnabled && $0 }
        .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
        .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isSelected)
    }
}

struct MacConversationLoadingView: View {
    @State private var isVisible = false

    var body: some View {
        VStack(spacing: 12) {
            MacBreathingStatusLight(diameter: 22)
                .frame(width: 24, height: 24)
            Text(String(localized: "Loading"))
                .font(.system(size: 11.5, weight: .medium))
                .foregroundStyle(.secondary)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 16)
        .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .stroke(Color.primary.opacity(0.06), lineWidth: 0.5)
        }
        .opacity(isVisible ? 1 : 0)
        .offset(y: isVisible ? 0 : 4)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            guard !isVisible else { return }
            withAnimation(.timingCurve(0.18, 0.78, 0.24, 1, duration: 0.28)) {
                isVisible = true
            }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel(String(localized: "Loading"))
    }
}

/// Pending decisions share a bounded, scrollable region; the editor remains
/// outside it and cannot be pushed out of the window by model-provided text.
struct MacConversationInterruptionSurface<Content: View>: View {
    let maxHeight: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        ViewThatFits(in: .vertical) {
            VStack(alignment: .leading, spacing: 10, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
            ScrollView(.vertical) {
                VStack(alignment: .leading, spacing: 10, content: content)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(height: max(1, maxHeight))
        }
        .frame(maxHeight: max(1, maxHeight))
        .accessibilityIdentifier("chat.pending-decisions")
    }
}

struct MacExecutionReadinessBanner: View {
    let location: MacExecutionLocation
    @State private var refreshTick: UInt64 = 0
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        let _ = refreshTick
        let issue = MacReadinessService.blockingIssue(for: location)
        Group {
            if let issue {
                HStack(spacing: 11) {
                    Image(systemName: issue.symbol)
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(.orange)
                        .frame(width: 28, height: 28)
                        .background(MacDesignColor.warning.opacity(0.10), in: Circle())
                    VStack(alignment: .leading, spacing: 2) {
                        Text(issue.title)
                            .font(.system(size: 11.5, weight: .semibold))
                        Text(issue.detail)
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    Spacer(minLength: 12)
                    Button(issue.actionTitle) {
                        switch issue.action {
                        case .diagnostics: openWindow(id: "diagnostics-center")
                        case .models: openWindow(id: "model-center")
                        case .settings: openSettings()
                        }
                    }
                    .controlSize(.small)
                }
                .padding(.horizontal, 16)
                .frame(minHeight: 46)
                .background(MacDesignColor.warning.opacity(0.045))
                .overlay(alignment: .bottom) { Divider().opacity(0.45) }
                .transition(.move(edge: .top).combined(with: .opacity))
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            refreshTick &+= 1
        }
        .animation(.snappy(duration: 0.2), value: issue?.title)
    }
}

struct MacConversationSearchBar: View {
    @Bindable var model: MacWorkspaceModel
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(.secondary)
            TextField("Find in conversation", text: $model.transcriptSearchText)
                .textFieldStyle(.plain)
                .focused($focused)
                .onSubmit {
                    model.stepTranscriptSearchMatch(by: 1)
                }
            if !model.transcriptSearchText.isEmpty {
                Button {
                    model.transcriptSearchText = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 24))
                .help(String(localized: "Clear Search"))
                .accessibilityLabel(String(localized: "Clear Search"))
                .accessibilityIdentifier("workspace.clearTranscriptSearch")

                Text("\(model.transcriptMatchCount) found")
                    .font(.system(size: 10.5, weight: .medium))
                    .foregroundStyle(.secondary)
                    .monospacedDigit()

                HStack(spacing: 2) {
                    Button {
                        model.stepTranscriptSearchMatch(by: -1)
                    } label: {
                        Image(systemName: "chevron.up")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .buttonStyle(MacInlineIconButtonStyle(size: 24))
                    .disabled(model.transcriptMatchCount == 0)
                    .help(String(localized: "Previous Match"))
                    .accessibilityLabel(String(localized: "Previous Match"))
                    .accessibilityIdentifier("workspace.previousTranscriptMatch")

                    Button {
                        model.stepTranscriptSearchMatch(by: 1)
                    } label: {
                        Image(systemName: "chevron.down")
                            .font(.system(size: 11, weight: .semibold))
                    }
                    .buttonStyle(MacInlineIconButtonStyle(size: 24))
                    .disabled(model.transcriptMatchCount == 0)
                    .help(String(localized: "Next Match"))
                    .accessibilityLabel(String(localized: "Next Match"))
                    .accessibilityIdentifier("workspace.nextTranscriptMatch")
                }
            }
            Button {
                model.isTranscriptSearchVisible = false
            } label: {
                Image(systemName: "xmark")
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 28))
            .help(String(localized: "Close Search"))
            .accessibilityLabel(String(localized: "Close Search"))
            .accessibilityIdentifier("workspace.closeTranscriptSearch")
        }
        .padding(.horizontal, 14)
        .frame(height: 36)
        .background(MacDesignColor.chrome)
        .overlay(alignment: .bottom) { Divider() }
        .task {
            await Task.yield()
            guard !Task.isCancelled else { return }
            focused = true
        }
        .onExitCommand { model.isTranscriptSearchVisible = false }
    }
}

struct MacEmptyConversationView: View {
    let onSuggestion: (String) -> Void
    @Environment(\.colorScheme) private var colorScheme

    private struct Suggestion {
        let title: String
        let prompt: String
        let symbol: String
    }

    private var suggestions: [Suggestion] {
        [
            Suggestion(
                title: String(localized: "Review a project", table: "Chat"),
                prompt: String(localized: "Inspect this workspace and propose the next concrete changes.", table: "Chat"),
                symbol: "hammer"
            ),
            Suggestion(
                title: String(localized: "Work with a document", table: "Chat"),
                prompt: String(localized: "Help me understand and work with the document I attach.", table: "Chat"),
                symbol: "doc.text"
            ),
            Suggestion(
                title: String(localized: "Plan and execute", table: "Chat"),
                prompt: String(localized: "Break this objective into a clear plan, then execute it step by step.", table: "Chat"),
                symbol: "point.3.connected.trianglepath.dotted"
            ),
        ]
    }

    var body: some View {
        GeometryReader { viewport in
            let compact = viewport.size.height < 300
            ScrollView {
                VStack(alignment: .leading, spacing: 0) {
                    Spacer(minLength: compact ? 16 : 56)

                    VStack(alignment: .leading, spacing: compact ? 16 : 24) {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("What should we work on?")
                                .accessibilityIdentifier("chat.empty-state.title")
                                .accessibilityAddTraits(.isHeader)
                                .font(.system(size: compact ? 24 : 30, weight: .bold))
                                .tracking(-0.6)
                                .foregroundStyle(Color("NolaTextPrimary"))
                                .multilineTextAlignment(.leading)

                            Text("Ask a question, drop files, or mention @experts to collaborate.")
                                .font(.system(size: compact ? 13.5 : 14.5))
                                .foregroundStyle(Color("NolaTextSecondary"))
                                .lineSpacing(3)
                                .fixedSize(horizontal: false, vertical: true)
                                .multilineTextAlignment(.leading)
                        }

                        ViewThatFits(in: .horizontal) {
                            HStack(alignment: .top, spacing: 12) {
                                ForEach(suggestions, id: \.title) { suggestion in
                                    MacEmptySuggestionCard(
                                        title: suggestion.title,
                                        prompt: suggestion.prompt,
                                        symbol: suggestion.symbol,
                                        minWidth: 180,
                                        fillsHeight: true,
                                        action: { onSuggestion(suggestion.prompt) }
                                    )
                                }
                            }
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)

                            VStack(alignment: .leading, spacing: 10) {
                                ForEach(suggestions, id: \.title) { suggestion in
                                    MacEmptySuggestionCard(
                                        title: suggestion.title,
                                        prompt: suggestion.prompt,
                                        symbol: suggestion.symbol,
                                        action: { onSuggestion(suggestion.prompt) }
                                    )
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    .frame(maxWidth: MacDesignTokens.Layout.chatTranscriptMaxWidth, alignment: .leading)
                    .frame(maxWidth: .infinity, alignment: .center)

                    Spacer(minLength: compact ? 20 : 88)
                }
                .frame(maxWidth: .infinity, minHeight: viewport.size.height)
                .padding(.horizontal, MacDesignTokens.Layout.chatTranscriptHorizontalPadding)
            }
        }
    }
}

private struct MacEmptySuggestionCard: View {
    let title: String
    let prompt: String
    let symbol: String
    var minWidth: CGFloat? = nil
    var fillsHeight: Bool = false
    let action: () -> Void
    @State private var isHovering = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let cardShape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        Button(action: action) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .center, spacing: 8) {
                    Image(systemName: symbol)
                        .font(.system(size: 13.5, weight: .semibold))
                        .foregroundStyle(.primary)
                        .frame(width: 28, height: 28)
                        .background(
                            MacDesignColor.subtleFill,
                            in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                        )
                        .overlay {
                            RoundedRectangle(cornerRadius: 8, style: .continuous)
                                .strokeBorder(MacDesignColor.hairline, lineWidth: 0.75)
                        }
                        .accessibilityHidden(true)

                    Spacer(minLength: 4)

                    Image(systemName: "arrow.up.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(isHovering ? Color.primary : Color.secondary.opacity(0.65))
                        .accessibilityHidden(true)
                }

                VStack(alignment: .leading, spacing: 4) {
                    Text(title)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(Color("NolaTextPrimary"))
                        .lineLimit(1)
                    Text(prompt)
                        .font(.system(size: 12))
                        .foregroundStyle(Color("NolaTextSecondary"))
                        .lineLimit(2)
                        .lineSpacing(2)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 14)
            .frame(
                minWidth: minWidth,
                maxWidth: .infinity,
                minHeight: 104,
                maxHeight: fillsHeight ? .infinity : nil,
                alignment: .topLeading
            )
            .background(
                isHovering
                    ? (colorScheme == .dark ? MacDesignColor.surfaceRaised : MacDesignColor.panel)
                    : MacDesignColor.panel,
                in: cardShape
            )
            .overlay {
                cardShape
                    .strokeBorder(
                        isHovering
                            ? (colorScheme == .dark ? Color.white.opacity(0.20) : Color.black.opacity(0.14))
                            : MacDesignColor.glassRim,
                        lineWidth: 1
                    )
            }
            .contentShape(cardShape)
        }
        .buttonStyle(.plain)
        .onHover { isHovering = $0 }
        .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovering)
        .accessibilityIdentifier("chat.suggestion." + symbol)
        .help(prompt)
    }
}

/// Phase 1: Live External CLI Terminal & Interactive PTY Takeover panel.
/// Lets users inspect raw stdout/stderr of external CLI turns (`codex`, `claude_code`,
/// `antigravity`, `opencode`) or attach an interactive VT100 PTY (`--resume`) on demand.
struct MacExternalTerminalPanel: View {
    let conversationID: String
    let backendID: String
    let workspacePath: String?
    let onClose: () -> Void
    var port: MacApplicationPort = .shared
    @State private var actionRevision = 0

    @State private var snapshot: MacExternalTerminalSnapshot?
    @State private var commandInput = ""
    @State private var errorMessage: String?
    @State private var isBusy = false
    @State private var copiedFeedback = false
    @FocusState private var isInputFocused: Bool

    @State private var followsOutput = true
    @State private var connectionLost = false
    @State private var grid = Grid(cols: 120, rows: 32)
    @Environment(\.scenePhase) private var scenePhase

    private struct Grid: Equatable, Sendable {
        let cols: Int
        let rows: Int
    }

    private static let cellSize: CGSize = {
        let font = NSFont.monospacedSystemFont(ofSize: 12, weight: .regular)
        return CGSize(width: max(1, ("M" as NSString).size(withAttributes: [.font: font]).width),
                      height: ceil(font.ascender - font.descender + font.leading))
    }()

    private var hasOutput: Bool { !renderedOutput.isEmpty }

    private var renderedOutput: String {
        if let screen = snapshot?.screen, !screen.isEmpty { return screen }
        return isInteractivePTY ? "" : snapshot?.rawOutput ?? ""
    }

    private func applyTerminalSnapshot(_ next: MacExternalTerminalSnapshot) {
        guard next.conversationID.caseInsensitiveCompare(conversationID) == .orderedSame else { return }
        connectionLost = false
        if let backend = next.backend, !backend.isEmpty, backend != backendID {
            snapshot = nil
            return
        }
        guard snapshot?.seq != next.seq || snapshot?.mode != next.mode ||
              snapshot?.ptySessionID != next.ptySessionID else { return }
        snapshot = next
    }

    private var isInteractivePTY: Bool {
        snapshot?.mode == "pty" && snapshot?.running == true
    }

    private var statusColor: Color {
        if isInteractivePTY { return .green }
        if snapshot?.running == true { return MacDesignColor.brand }
        if let code = snapshot?.exitCode, code != 0 { return MacDesignColor.danger }
        return .secondary
    }

    private var statusLabel: String {
        if isInteractivePTY { return String(localized: "terminal.live") }
        if snapshot?.running == true { return String(localized: "terminal.stream") }
        if let code = snapshot?.exitCode { return String(localized: "terminal.exit") + " " + String(code) }
        return String(localized: "terminal.idle")
    }

    private var workspaceLabel: String? {
        guard let raw = snapshot?.workspace ?? workspacePath, !raw.isEmpty else { return nil }
        return URL(fileURLWithPath: raw).lastPathComponent
    }

    var body: some View {
        VStack(spacing: 0) {
            // Top Terminal Chrome Bar
            HStack(spacing: 10) {
                HStack(spacing: 7) {
                    Circle()
                        .fill(statusColor)
                        .frame(width: 8, height: 8)
                    Text(verbatim: backendID)
                        .font(.system(size: 12.5, weight: .semibold, design: .monospaced))
                    Text(verbatim: statusLabel)
                        .font(.system(size: 10.5, weight: .medium, design: .monospaced))
                        .foregroundStyle(statusColor)
                        .padding(.horizontal, 7)
                        .padding(.vertical, 2)
                        .background(statusColor.opacity(0.12), in: Capsule())
                }

                if let workspaceLabel {
                    Label(workspaceLabel, systemImage: "folder")
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }

                if let sid = snapshot?.externalSessionID, !sid.isEmpty {
                    Text(verbatim: String(sid.prefix(10)))
                        .font(.system(size: 10.5, design: .monospaced))
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(MacDesignColor.subtleFill, in: Capsule())
                }

                Spacer(minLength: 8)

                if hasOutput {
                    Button {
                        NSPasteboard.general.clearContents()
                        guard NSPasteboard.general.setString(renderedOutput, forType: .string) else {
                            errorMessage = String(localized: "terminal.copyFailed")
                            return
                        }
                        copiedFeedback = true
                        Task { @MainActor in
                            try? await Task.sleep(for: .seconds(1.4))
                            copiedFeedback = false
                        }
                    } label: {
                        Image(systemName: copiedFeedback ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11.5, weight: .medium))
                            .foregroundStyle(copiedFeedback ? Color.green : Color.secondary)
                            .frame(width: 26, height: 26)
                    }
                    .buttonStyle(MacInlineIconButtonStyle(size: 26))
                    .help(String(localized: "Copy terminal output"))
                }

                if isInteractivePTY {
                    Button {
                        performAction { try port.externalTerminalStop(conversationID: conversationID) }
                    } label: {
                        Label(String(localized: "Stop PTY"), systemImage: "stop.circle.fill")
                            .font(.system(size: 11.5, weight: .medium))
                            .foregroundStyle(MacDesignColor.danger)
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
                    .disabled(isBusy)
                } else if hasOutput {
                    Button {
                        startTakeover()
                    } label: {
                        Label(String(localized: "Takeover PTY"), systemImage: "terminal.fill")
                            .font(.system(size: 11.5, weight: .medium))
                    }
                    .buttonStyle(.nolaProminent)
                    .controlSize(.small)
                    .disabled(isBusy)
                }

                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 11.5, weight: .semibold))
                        .frame(width: 26, height: 26)
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 26))
                .help(String(localized: "Return to structured view"))
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .background(MacDesignColor.surfaceRaised)
            .overlay(alignment: .bottom) { Divider().opacity(0.5) }

            if let errorMessage = errorMessage ?? (connectionLost ? String(localized: "terminal.error") : nil) {
                HStack(spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.orange)
                    Text(errorMessage).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    Spacer()
                    Button {
                        self.errorMessage = nil
                        connectionLost = false
                    } label: {
                        Image(systemName: "xmark").font(.caption2).foregroundStyle(.secondary)
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 7)
                .background(MacDesignColor.warning.opacity(0.08))
                .overlay(alignment: .bottom) { Divider().opacity(0.35) }
            }

            // Terminal Viewport
            ZStack {
                Color(red: 0.055, green: 0.067, blue: 0.090)

                if (isBusy && !isInteractivePTY && !hasOutput) || (isInteractivePTY && renderedOutput.isEmpty) {
                    ProgressView().controlSize(.small).colorScheme(.dark)
                } else if hasOutput || isInteractivePTY {
                    ScrollViewReader { proxy in
                        ScrollView([.horizontal, .vertical]) {
                            Text(verbatim: renderedOutput)
                                .font(.system(size: 12, design: .monospaced))
                                .fixedSize(horizontal: true, vertical: true)
                                .foregroundStyle(Color(red: 0.90, green: 0.93, blue: 0.96))
                                .textSelection(.enabled)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(14)
                            Color.clear.frame(height: 1).id("terminal-bottom")
                        }
                        .onScrollGeometryChange(for: Bool.self) { geometry in
                            geometry.visibleRect.maxY >= geometry.contentSize.height - 36
                        } action: { _, following in followsOutput = following }
                        .onChange(of: snapshot?.seq, initial: true) { _, _ in
                            if followsOutput && !isInteractivePTY { proxy.scrollTo("terminal-bottom", anchor: .bottom) }
                        }
                    }
                } else {
                    VStack(spacing: 12) {
                        Image(systemName: "terminal")
                            .font(.system(size: 28, weight: .light))
                            .foregroundStyle(Color.white.opacity(0.42))
                        Text(String(localized: "External CLI Terminal"))
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(Color.white.opacity(0.88))
                        Text(String(localized: "Raw stdout/stderr streams here in real time. Take over with an interactive PTY anytime to answer prompts, log in, or debug stalls."))
                            .font(.system(size: 12))
                            .foregroundStyle(Color.white.opacity(0.55))
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: 360)
                        Button {
                            startTakeover()
                        } label: {
                            Label(String(localized: "Takeover PTY"), systemImage: "terminal.fill")
                                .font(.body.weight(.semibold))
                                .foregroundStyle(Color.black)
                                .padding(.horizontal, 16).padding(.vertical, 8)
                                .background(Color.white, in: Capsule())
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("terminal.start")
                        .disabled(isBusy)
                        .padding(.top, 4)
                    }
                    .padding(24)
                }
            }

            .onGeometryChange(for: CGSize.self) { $0.size } action: { size in
                let cell = Self.cellSize
                grid = Grid(cols: min(300, max(40, Int((size.width - 28) / cell.width))),
                            rows: min(120, max(12, Int((size.height - 28) / cell.height))))
            }
            .task(id: isInteractivePTY ? grid : nil) {
                guard isInteractivePTY else { return }
                try? await Task.sleep(for: .milliseconds(150))
                guard !Task.isCancelled, grid.cols != snapshot?.cols || grid.rows != snapshot?.rows else { return }
                let target = grid, client = port, id = conversationID, revision = actionRevision
                do {
                    let resized = try await Task.detached(priority: .utility) {
                        try client.externalTerminalResize(conversationID: id, cols: target.cols, rows: target.rows)
                    }.value
                    if !Task.isCancelled && revision == actionRevision && resized.seq >= (snapshot?.seq ?? 0) {
                        applyTerminalSnapshot(resized)
                    }
                } catch {
                    if !Task.isCancelled { errorMessage = String(localized: "terminal.error") + " · " + error.localizedDescription }
                }
            }

            // Interactive PTY Keycap & Input Bar
            if isInteractivePTY {
                HStack(spacing: 6) {
                    ForEach([("↵", "\r", String(localized: "terminal.enter")), ("↑", "\u{1B}[A", "↑"),
                             ("↓", "\u{1B}[B", "↓"), ("Esc", "\u{1B}", "Esc"),
                             ("⇥", "\t", "Tab"), ("⌃C", "\u{03}", String(localized: "terminal.interrupt"))], id: \.0) { label, seq, tip in
                        Button {
                            performAction { try port.externalTerminalInput(conversationID: conversationID, input: seq) }
                        } label: {
                            Text(verbatim: label)
                                .font(.system(size: 11, weight: .semibold, design: .monospaced))
                                .foregroundStyle(.primary)
                                .padding(.horizontal, 8)
                                .padding(.vertical, 4)
                                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                .overlay {
                                    RoundedRectangle(cornerRadius: 6, style: .continuous)
                                        .strokeBorder(MacDesignColor.borderSubtle, lineWidth: 0.75)
                                }
                        }
                        .buttonStyle(.plain)
                        .help(tip)
                        .accessibilityLabel(tip)
                        .disabled(isBusy)
                    }

                    TextField(String(localized: "Type command or response and press Return…"), text: $commandInput)
                        .textFieldStyle(.plain)
                        .font(.system(size: 12, design: .monospaced))
                        .focused($isInputFocused)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: 7, style: .continuous)
                                .strokeBorder(isInputFocused ? MacDesignColor.brand.opacity(0.6) : MacDesignColor.borderSubtle, lineWidth: 1)
                        }
                        .onSubmit { sendCommandLine() }

                    Button(String(localized: "terminal.send")) { sendCommandLine() }
                        .buttonStyle(.nolaProminent)
                        .controlSize(.small)
                        .disabled(isBusy)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 9)
                .background(MacDesignColor.surfaceRaised)
                .overlay(alignment: .top) { Divider().opacity(0.5) }
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .onChange(of: isInteractivePTY, initial: true) { _, active in isInputFocused = active }
        .task(id: conversationID) {
            snapshot = nil
            commandInput = ""
            errorMessage = nil
            while !Task.isCancelled {
                let cid = conversationID
                let revision = actionRevision
                let client = port
                if !isBusy && (scenePhase != .background || snapshot == nil) {
                    do {
                        let snap = try await Task.detached(priority: .utility) {
                            try client.externalTerminalSnapshot(conversationID: cid)
                        }.value
                        if !Task.isCancelled && revision == actionRevision {
                            applyTerminalSnapshot(snap)
                        }
                    } catch {
                        if !Task.isCancelled && revision == actionRevision { connectionLost = true }
                    }
                }
                let interval = connectionLost ? 5_000 : isInteractivePTY ? 450 : snapshot?.running == true ? 1_000 : 2_500
                try? await Task.sleep(for: .milliseconds(interval))
            }
        }
    }

    private func startTakeover() {
        let size = grid
        performAction {
            try port.externalTerminalTakeover(
                conversationID: conversationID,
                backend: backendID,
                workspace: workspacePath, cols: size.cols, rows: size.rows
            )
        }
    }

    private func sendCommandLine() {
        let line = commandInput
        performAction(sent: line) {
            try port.externalTerminalInput(conversationID: conversationID, input: line + "\r")
        }
    }

    private func performAction(sent: String? = nil, _ work: @escaping @Sendable () throws -> MacExternalTerminalSnapshot) {
        guard !isBusy else { return }
        actionRevision += 1
        isBusy = true
        errorMessage = nil
        Task {
            do {
                let next = try await Task.detached(priority: .userInitiated, operation: work).value
                await MainActor.run {
                    if let sent, commandInput == sent { commandInput = "" }
                    applyTerminalSnapshot(next)
                    isBusy = false
                }
            } catch {
                await MainActor.run {
                    errorMessage = String(localized: "terminal.error") + " · " + error.localizedDescription
                    isBusy = false
                }
            }
        }
    }
}

/// Phase 2: One-Task-Per-Worktree Fanout creation & side-by-side branch comparison sheet.
struct MacWorktreeFanoutSheet: View {
    let parentConversationID: String?
    let repoRoot: String
    let onOpenConversation: (String) -> Void
    let onClose: () -> Void

    var port: MacApplicationPort = .shared
    @State private var prompt = ""
    @State private var selectedBackends: Set<String> = ["nola", "codex"]
    @State private var fanouts: [MacWorktreeFanoutGroup] = []
    @State private var isWorking = false
    @State private var isRefreshing = false
    @State private var errorMessage: String?
    @State private var pendingCleanup: (fanoutID: String, keepID: String?, label: String)?

    private let availableTargets: [(id: String, title: String, symbol: String)] = [
        ("nola", "Nola", "sparkles"),
        ("codex", "Codex", "terminal"),
        ("claude_code", "Claude Code", "chevron.left.forwardslash.chevron.right"),
        ("antigravity", "Antigravity", "wand.and.stars"),
        ("opencode", "OpenCode", "curlybraces"),
    ]

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            // Sheet Header
            HStack(spacing: 12) {
                MacIconTile(symbol: "arrow.triangle.branch", tint: MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 2) {
                    Text(String(localized: "Worktree Fanout"))
                        .font(.system(size: 16, weight: .semibold))
                    Text(verbatim: (repoRoot as NSString).abbreviatingWithTildeInPath)
                        .font(.system(size: 11, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                }
                Spacer()
                Button {
                    Task { await reloadFanouts() }
                } label: {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 12, weight: .medium))
                        .rotationEffect(.degrees(isRefreshing ? 360 : 0))
                        .animation(isRefreshing ? .linear(duration: 0.7).repeatForever(autoreverses: false) : .default, value: isRefreshing)
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 28))
                .help(String(localized: "Refresh diff stats"))

                Button(action: onClose) {
                    Image(systemName: "xmark")
                        .font(.system(size: 12, weight: .semibold))
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 28))
                .help(String(localized: "Close"))
            }

            // Target Picker & Task Prompt Card
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(String(localized: "Select isolated worktree targets"))
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Text(String(localized: "\(selectedBackends.count) selected"))
                        .font(.system(size: 11, weight: .medium))
                        .foregroundStyle(MacDesignColor.brand)
                }

                HStack(spacing: 8) {
                    ForEach(availableTargets, id: \.id) { item in
                        let active = selectedBackends.contains(item.id)
                        Button {
                            withAnimation(.easeOut(duration: 0.14)) {
                                if active { selectedBackends.remove(item.id) } else { selectedBackends.insert(item.id) }
                            }
                        } label: {
                            HStack(spacing: 5) {
                                Image(systemName: active ? "checkmark.circle.fill" : item.symbol)
                                    .font(.system(size: 11.5, weight: .semibold))
                                Text(item.title)
                                    .font(.system(size: 12, weight: active ? .semibold : .medium))
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(
                                active ? MacDesignColor.brand.opacity(0.14) : MacDesignColor.subtleFill,
                                in: Capsule()
                            )
                            .overlay {
                                Capsule()
                                    .strokeBorder(active ? MacDesignColor.brand.opacity(0.5) : MacDesignColor.glassRim, lineWidth: 1)
                            }
                            .foregroundStyle(active ? MacDesignColor.brand : Color.primary)
                        }
                        .buttonStyle(.plain)
                    }
                }

                MacInspectorDocumentEditor(
                    text: $prompt,
                    placeholder: String(localized: "Describe the task or goal to fan out across isolated worktrees…"),
                    minHeight: 68,
                    fontSize: 12.5
                )

                HStack {
                    Text(String(localized: "Each target gets its own Git branch and sibling worktree under .nola/worktrees/"))
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button {
                        createFanout()
                    } label: {
                        if isWorking {
                            ProgressView().controlSize(.small)
                        } else {
                            Label(String(localized: "Create Isolated Worktrees"), systemImage: "arrow.triangle.branch")
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .disabled(isWorking || selectedBackends.isEmpty)
                }
            }
            .padding(14)
            .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
            }

            if let errorMessage {
                MacInlineNotice(message: errorMessage, kind: .failure, dismiss: { self.errorMessage = nil })
            }

            // Active & Historical Fanout Groups
            ScrollView {
                if fanouts.isEmpty {
                    VStack(spacing: 8) {
                        Image(systemName: "arrow.triangle.branch")
                            .font(.system(size: 24, weight: .light))
                            .foregroundStyle(.tertiary)
                        Text(String(localized: "No active worktree fanouts yet"))
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(.secondary)
                        Text(String(localized: "Pick 2 or more engines above to compare implementations side by side in isolated branches."))
                            .font(.system(size: 11.5))
                            .foregroundStyle(.tertiary)
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: 360)
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 36)
                } else {
                    VStack(alignment: .leading, spacing: 12) {
                        ForEach(fanouts) { group in
                            VStack(alignment: .leading, spacing: 8) {
                                HStack(spacing: 8) {
                                    Text(group.prompt.isEmpty ? group.fanoutID : group.prompt)
                                        .font(.system(size: 13, weight: .semibold))
                                        .lineLimit(1)
                                    Text(verbatim: String(group.baseOID.prefix(7)))
                                        .font(.system(size: 10.5, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 6)
                                        .padding(.vertical, 2)
                                        .background(MacDesignColor.subtleFill, in: Capsule())
                                    Spacer()
                                    if group.members.contains(where: { !$0.cleanedUp }) {
                                        Button(String(localized: "Clean All")) {
                                            pendingCleanup = (group.fanoutID, nil, String(localized: "all worktrees in this group"))
                                        }
                                        .buttonStyle(MacActionButtonStyle())
                                        .controlSize(.mini)
                                    }
                                }

                                ForEach(group.members) { member in
                                    HStack(alignment: .center, spacing: 10) {
                                        if member.running {
                                            ProgressView().controlSize(.mini).frame(width: 12, height: 12)
                                        } else {
                                            Circle()
                                                .fill(member.cleanedUp ? Color.secondary.opacity(0.35) : MacDesignColor.brand)
                                                .frame(width: 8, height: 8)
                                        }

                                        VStack(alignment: .leading, spacing: 3) {
                                            HStack(spacing: 6) {
                                                Text(verbatim: member.label)
                                                    .font(.system(size: 12, weight: .semibold))
                                                Text(verbatim: member.branch)
                                                    .font(.system(size: 10.5, design: .monospaced))
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                                    .truncationMode(.middle)
                                            }
                                            HStack(spacing: 8) {
                                                Text(String(localized: "\(member.filesChanged) files"))
                                                    .foregroundStyle(.secondary)
                                                Text(verbatim: "+\(member.insertions)")
                                                    .foregroundStyle(member.insertions > 0 ? Color.green : Color.secondary)
                                                Text(verbatim: "-\(member.deletions)")
                                                    .foregroundStyle(member.deletions > 0 ? MacDesignColor.danger : Color.secondary)
                                                if member.cleanedUp {
                                                    Text(String(localized: "Cleaned"))
                                                        .foregroundStyle(.tertiary)
                                                }
                                            }
                                            .font(.system(size: 10.5, weight: .medium, design: .monospaced))

                                            if !member.latestReplyPreview.isEmpty {
                                                Text(member.latestReplyPreview)
                                                    .font(.system(size: 11))
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                                    .truncationMode(.tail)
                                            }
                                        }

                                        Spacer(minLength: 8)

                                        if !member.cleanedUp {
                                            Button(String(localized: "Open")) {
                                                onOpenConversation(member.conversationID)
                                                onClose()
                                            }
                                            .buttonStyle(.nolaProminent)
                                            .controlSize(.mini)

                                            Button(String(localized: "Keep Winner")) {
                                                pendingCleanup = (group.fanoutID, member.conversationID, member.label)
                                            }
                                            .buttonStyle(MacActionButtonStyle())
                                            .controlSize(.mini)
                                        }
                                    }
                                    .padding(10)
                                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                    .opacity(member.cleanedUp ? 0.6 : 1)
                                }
                            }
                            .padding(12)
                            .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            .overlay {
                                RoundedRectangle(cornerRadius: 12, style: .continuous)
                                    .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                            }
                        }
                    }
                }
            }
        }
        .padding(18)
        .frame(width: 620, height: 540)
        .background(MacDesignColor.canvas)
        .task { await reloadFanouts() }
        .confirmationDialog(
            String(localized: "Remove unchosen worktrees?"),
            isPresented: Binding(get: { pendingCleanup != nil }, set: { if !$0 { pendingCleanup = nil } }),
            titleVisibility: .visible
        ) {
            if let pending = pendingCleanup {
                Button(String(localized: "Remove Worktrees"), role: .destructive) {
                    cleanupFanout(pending.fanoutID, keep: pending.keepID)
                    pendingCleanup = nil
                }
            }
            Button(String(localized: "Cancel"), role: .cancel) { pendingCleanup = nil }
        } message: {
            if let pending = pendingCleanup {
                Text(pending.keepID == nil
                    ? String(localized: "This deletes all sibling worktrees and temporary fanout branches in this group.")
                    : String(localized: "Keep “\(pending.label)” and remove all other sibling worktrees and branches in this group?"))
            }
        }
    }

    private func reloadFanouts() async {
        isRefreshing = true
        defer { isRefreshing = false }
        let pid = parentConversationID
        do {
            let client = port
            let list = try await Task.detached(priority: .utility) {
                try client.worktreeFanoutList(parentConversationID: pid)
            }.value
            if !Task.isCancelled { fanouts = list }
        } catch {
            if !Task.isCancelled { errorMessage = error.localizedDescription }
        }
    }

    private func createFanout() {
        let targets = availableTargets
            .filter { selectedBackends.contains($0.id) }
            .map { MacWorktreeFanoutTargetSpec(label: $0.title, execution_backend: $0.id, model_id: nil, expert_id: nil) }
        guard !targets.isEmpty else { return }
        isWorking = true
        errorMessage = nil
        let pid = parentConversationID
        let root = repoRoot
        let text = prompt
        Task {
            do {
                _ = try await Task.detached(priority: .userInitiated) {
                    try port.worktreeFanoutCreate(
                        parentConversationID: pid,
                        repoRoot: root,
                        prompt: text,
                        targets: targets
                    )
                }.value
                await reloadFanouts()
                await MainActor.run {
                    prompt = ""
                    isWorking = false
                }
            } catch {
                await MainActor.run {
                    errorMessage = error.localizedDescription
                    isWorking = false
                }
            }
        }
    }

    private func cleanupFanout(_ fanoutID: String, keep: String?) {
        isWorking = true
        Task {
            do {
                _ = try await Task.detached(priority: .userInitiated) {
                    try port.worktreeFanoutCleanup(fanoutID: fanoutID, keepConversationID: keep)
                }.value
                await reloadFanouts()
                await MainActor.run { isWorking = false }
            } catch {
                await MainActor.run {
                    errorMessage = error.localizedDescription
                    isWorking = false
                }
            }
        }
    }
}

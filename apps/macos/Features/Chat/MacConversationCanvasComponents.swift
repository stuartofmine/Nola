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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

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
        .animation(reduceMotion ? nil : .easeOut(duration: MacDesignTokens.Motion.hover), value: isHovered)
        .animation(reduceMotion ? nil : .easeOut(duration: MacDesignTokens.Motion.hover), value: isSelected)
    }
}

struct MacConversationLoadingView: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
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
        .offset(y: reduceMotion || isVisible ? 0 : 4)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .task {
            guard !isVisible else { return }
            if reduceMotion {
                isVisible = true
            } else {
                withAnimation(.timingCurve(0.18, 0.78, 0.24, 1, duration: 0.28)) {
                    isVisible = true
                }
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
    @State private var contentHeight: CGFloat?

    var body: some View {
        ScrollView(.vertical) {
            VStack(alignment: .leading, spacing: 10, content: content)
                .frame(maxWidth: .infinity, alignment: .leading)
                .fixedSize(horizontal: false, vertical: true)
                .onGeometryChange(for: CGFloat.self) { geometry in
                    geometry.size.height
                } action: { height in
                    contentHeight = height
                }
        }
        // Start with a usable viewport. A one-point bootstrap clips the
        // controls before AppKit lays out the scroll document, so its geometry
        // callback may never provide the measurement needed to expand it.
        .frame(height: max(1, min(maxHeight, contentHeight ?? maxHeight)))
        .accessibilityIdentifier("chat.pending-decisions")
    }
}

struct MacExecutionReadinessBanner: View {
    let location: MacExecutionLocation
    @State private var refreshID = UUID()
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Group {
            if let issue = MacReadinessService.blockingIssue(for: location) {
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
                .transition(reduceMotion ? .opacity : .move(edge: .top).combined(with: .opacity))
            }
        }
        .id(refreshID)
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            refreshID = UUID()
        }
        .animation(reduceMotion ? nil : .snappy(duration: 0.2), value: refreshID)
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
            .help("Close Search")
            .accessibilityLabel("Close Search")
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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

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
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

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
        .animation(reduceMotion ? nil : .easeOut(duration: MacDesignTokens.Motion.hover), value: isHovering)
        .accessibilityIdentifier("chat.suggestion." + symbol)
        .help(prompt)
    }
}

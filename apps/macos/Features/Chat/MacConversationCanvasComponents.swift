// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides bounded loading, readiness, search, empty-state, and user-input views.

import Combine
import Observation
import SwiftUI

// ViewThatFits may rebuild the question form during resizing. A transient
// draft follows its exact Core request, independently of the visible window.
@Observable final class MacUserInputDraft {
    var selectedOptions: [String: String] = [:]
    var writtenAnswers: [String: String] = [:]
}

struct MacUserInputCard: View {
    let request: MacRemoteUserInputRequest
    let submit: ([MacUserInputAnswer]) -> Void
    let cancel: () -> Void
    let later: () -> Void
    var errorMessage: String? = nil
    let draft: MacUserInputDraft
    @Environment(\.colorScheme) private var colorScheme

    private var answers: [MacUserInputAnswer] {
        request.questions.compactMap { question in
            if let optionID = draft.selectedOptions[question.id], question.options.contains(where: { $0.id == optionID }) {
                return MacUserInputAnswer(questionID: question.id, optionID: optionID, text: nil)
            }
            let text = normalizedText(for: question)
            guard question.allowsFreeform, !text.isEmpty else { return nil }
            return MacUserInputAnswer(questionID: question.id, optionID: nil, text: text)
        }
    }

    private var canSubmit: Bool {
        request.isOpen && !request.questions.isEmpty && request.questions.allSatisfy { question in
            if draft.selectedOptions[question.id].map({ selected in question.options.contains { $0.id == selected } }) == true {
                return true
            }
            let text = normalizedText(for: question)
            if text.isEmpty { return !question.required }
            return question.allowsFreeform && text.unicodeScalars.count <= question.maxTextCharacters
        }
    }

    private func normalizedText(for question: MacRemoteUserInputQuestion) -> String {
        (draft.writtenAnswers[question.id] ?? "").trimmingCharacters(in: .whitespacesAndNewlines)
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
                        .foregroundStyle(.primary)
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
    }

    @ViewBuilder
    private func questionForm(_ question: MacRemoteUserInputQuestion) -> some View {
        // Core puts what the options mean below the question.
        let parts = question.prompt.components(separatedBy: "\n\n")
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Text(parts[0])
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
            if parts.count > 1 {
                Text(verbatim: parts.dropFirst().joined(separator: "\n\n"))
                    .font(.system(size: 12.5))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .textSelection(.enabled)
            }

            VStack(spacing: 8) {
                ForEach(question.options, id: \.id) { option in
                    MacUserInputOptionRow(
                        label: option.label,
                        detail: option.detail,
                        isSelected: draft.selectedOptions[question.id] == option.id,
                        isEnabled: request.isOpen,
                        action: {
                            let selected = draft.selectedOptions[question.id] == option.id
                            draft.selectedOptions[question.id] = (selected && question.allowsFreeform) ? nil : option.id
                        }
                    )
                    .accessibilityAddTraits(draft.selectedOptions[question.id] == option.id ? .isSelected : [])
                    .accessibilityIdentifier("user-input-option-\(question.id)-\(option.id)")
                }
            }

            if question.allowsFreeform {
                TextField(String(localized: "Write an answer"), text: Binding(
                    // Only the answer that will be submitted should be visible.
                    // Deselecting an option restores the previous free-form draft.
                    get: { draft.selectedOptions[question.id] == nil ? draft.writtenAnswers[question.id] ?? "" : "" },
                    set: { value in
                        draft.writtenAnswers[question.id] = value
                        draft.selectedOptions[question.id] = nil
                    }
                ), axis: .vertical)
                .textFieldStyle(.roundedBorder)
                .lineLimit(2...6)
                .disabled(!request.isOpen)
                .accessibilityLabel(question.prompt)
                .accessibilityIdentifier("user-input-text-\(question.id)")

                if draft.selectedOptions[question.id] == nil && normalizedText(for: question).unicodeScalars.count > question.maxTextCharacters {
                    Label(String(localized: "Answer is too long. Limit: \(question.maxTextCharacters) characters."), systemImage: "exclamationmark.circle")
                        .foregroundStyle(MacDesignColor.danger)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            if !question.required && (draft.selectedOptions[question.id] != nil || !normalizedText(for: question).isEmpty) {
                Button(String(localized: "Clear answer")) {
                    draft.selectedOptions[question.id] = nil
                    draft.writtenAnswers[question.id] = nil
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
                        .foregroundStyle(MacDesignColor.warning)
                        .frame(width: 28, height: 28)
                        .background(MacDesignColor.warning.opacity(0.10), in: Circle())
                    VStack(alignment: .leading, spacing: 2) {
                        Text(issue.title)
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(.primary)
                        Text(issue.detail)
                            .font(.system(size: 12))
                            .foregroundStyle(.primary.opacity(0.84))
                            .lineLimit(2)
                    }
                    Spacer(minLength: 12)
                    Button(issue.actionTitle) {
                        switch issue.action {
                        case .diagnostics: openWindow(id: "diagnostics-center")
                        case .models: MacMainChatNavigationHandoff.openSectionInMainWorkspace("models", openWindow: openWindow)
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

struct MacCommandOutputPanel: View {
    let title: String
    let output: String
    let viewport: CGSize
    let close: () -> Void
    @State private var reading = false
    @State private var copied = false
    @State private var copyFailed = false

    var body: some View {
        let availableHeight = viewport.height * 0.25
        VStack(alignment: .leading, spacing: 8) {
            actions(expanded: false)
            if copyFailed { copyError }
            Rectangle().fill(MacDesignColor.hairline).frame(height: 1)
            ViewThatFits(in: .vertical) {
                preview.fixedSize(horizontal: false, vertical: true)
                ScrollView { preview }.frame(height: availableHeight)
                    .id(output)
            }
            .frame(maxHeight: availableHeight, alignment: .top)
            .accessibilityIdentifier("chat.command.output")
        }
        .padding(.horizontal, 14).padding(.vertical, 11)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .stroke(MacDesignColor.hairline, lineWidth: 1)
        )
        .shadow(color: Color.black.opacity(0.06), radius: 8, y: 2)
        .onChange(of: output) { copied = false; copyFailed = false }
        .task(id: copied) {
            guard copied else { return }
            do { try await Task.sleep(for: .seconds(1.5)) } catch { return }
            copied = false
        }
        .sheet(isPresented: $reading) {
            VStack(spacing: 0) {
                actions(expanded: true).padding(14)
                if copyFailed { copyError.padding(.bottom, 8) }
                Divider()
                MacSelectableResponseText(text: output)
                    .accessibilityIdentifier("chat.command.reader")
            }
            .frame(minWidth: viewport.width * 0.6, idealWidth: viewport.width * 0.88,
                   minHeight: viewport.height * 0.5, idealHeight: viewport.height * 0.8)
            .background(MacDesignColor.canvas)
            .onExitCommand { reading = false }
        }
    }

    private var preview: some View {
        Text(verbatim: output)
            .font(.body).lineSpacing(3).foregroundStyle(.primary)
            .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
    }

    private var copyError: some View {
        Text("terminal.copyFailed").font(.body).foregroundStyle(MacDesignColor.danger)
    }

    private func actions(expanded: Bool) -> some View {
        HStack(spacing: 6) {
            Text(verbatim: title).font(.body.monospaced().weight(.semibold))
                .lineLimit(1).truncationMode(.middle).foregroundStyle(.primary)
            Spacer()
            Button {
                NSPasteboard.general.clearContents()
                copied = NSPasteboard.general.setString(output, forType: .string)
                copyFailed = !copied
            } label: {
                Image(systemName: copied ? "checkmark" : "doc.on.doc")
                    .contentTransition(.symbolEffect(.replace))
            }
            .help(copied ? String(localized: "Copied") : String(localized: "Copy All"))
            .accessibilityLabel(copied ? String(localized: "Copied") : String(localized: "Copy All"))
            if !expanded {
                Button { reading = true } label: { Image(systemName: "arrow.up.left.and.arrow.down.right") }
                    .help(String(localized: "Expand")).accessibilityLabel(Text("Expand"))
                    .accessibilityIdentifier("chat.command.expand")
            }
            Button {
                if expanded { reading = false } else { close() }
            } label: { Image(systemName: "xmark") }
            .accessibilityLabel(Text("Close")).help(String(localized: "Close"))
            .accessibilityIdentifier(expanded ? "chat.command.closeReader" : "chat.command.close")
        }
        .buttonStyle(MacInlineIconButtonStyle())
    }
}

struct MacFirstConversationSetup: View {
    let model: MacWorkspaceModel
    let addModel: () -> Void
    let connectComputer: () -> Void

    var body: some View {
        let hasDraft = !model.draft.isEmpty || !model.attachments.isEmpty
        VStack(alignment: .leading, spacing: 16) {
            Text("chat.setup.title", tableName: "Chat")
                .font(.title.weight(.semibold))
                .accessibilityAddTraits(.isHeader)
                .fixedSize(horizontal: false, vertical: true)
            VStack(spacing: 8) {
                choice("chat.setup.add", detail: "chat.setup.addBody", symbol: "plus", action: addModel)
                    .accessibilityIdentifier("chat.configureModel")
                choice("chat.setup.host", detail: "chat.setup.hostBody", symbol: "desktopcomputer", action: connectComputer)
                    .accessibilityIdentifier("chat.connectHost")
            }
            Text("chat.setup.draft", tableName: "Chat")
                .foregroundStyle(.secondary).font(.callout)
                .opacity(hasDraft ? 1 : 0)
                .accessibilityHidden(!hasDraft)
                .animation(.easeOut(duration: NolaReplyMotion.handoff), value: hasDraft)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.modelSetupPrompt")
    }

    private func choice(_ title: LocalizedStringKey, detail: LocalizedStringKey,
                        symbol: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Image(systemName: symbol)
                    .font(.title3.weight(.medium)).frame(minWidth: 24)
                    .accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 4) {
                    Text(title, tableName: "Chat").font(.headline)
                    Text(detail, tableName: "Chat").font(.body).lineSpacing(2)
                }
                .multilineTextAlignment(.leading).fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                Image(systemName: "chevron.forward")
                    .font(.callout.weight(.medium)).foregroundStyle(.secondary)
                    .accessibilityHidden(true)
            }
            .padding(.horizontal, 4).padding(.vertical, 8)
            .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
        }
        .buttonStyle(MacHorizontalBarButtonStyle(isSubtle: false))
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
                                .foregroundStyle(Color("NolaTextPrimary"))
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
                        .offset(x: isHovering ? 2 : 0, y: isHovering ? -2 : 0)
                        .animation(.spring(response: 0.22, dampingFraction: 0.8), value: isHovering)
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

    private struct Monitor: Equatable {
        let conversationID: String
        let revision: Int
        let busy: Bool
        let foreground: Bool
    }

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
        if let snapshot, let session = next.ptySessionID, session == snapshot.ptySessionID, next.seq < snapshot.seq { return }
        guard snapshot?.seq != next.seq || snapshot?.mode != next.mode ||
              snapshot?.ptySessionID != next.ptySessionID else { return }
        snapshot = next
    }

    private var isInteractivePTY: Bool {
        snapshot?.mode == "pty" && snapshot?.running == true
    }

    private var statusColor: Color {
        if isInteractivePTY { return MacDesignColor.success }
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
                            .foregroundStyle(copiedFeedback ? MacDesignColor.success : Color.secondary)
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
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MacDesignColor.warning)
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
                            .font(.body)
                            .foregroundStyle(Color.white.opacity(0.85))
                            .multilineTextAlignment(.center)
                            .frame(maxWidth: 420)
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
        .task(id: Monitor(conversationID: conversationID, revision: actionRevision,
                          busy: isBusy, foreground: scenePhase != .background)) {
            guard !isBusy else { return }
            // Any user action replaces the idle timer. Read the first CLI frame promptly,
            // then resume the normal cadence once there is something to display.
            let revision = actionRevision, client = port, cid = conversationID
            let startup = ContinuousClock.now + .seconds(5)
            while !Task.isCancelled {
                let waiting = isInteractivePTY && !hasOutput && ContinuousClock.now < startup
                if scenePhase == .background && snapshot != nil && !waiting { return }
                do {
                    let snap = try await Task.detached(priority: .utility) {
                        try client.externalTerminalSnapshot(conversationID: cid)
                    }.value
                    guard !Task.isCancelled, revision == actionRevision else { return }
                    applyTerminalSnapshot(snap)
                } catch {
                    guard !Task.isCancelled, revision == actionRevision else { return }
                    connectionLost = true
                }
                let interval = connectionLost ? 5_000 : waiting ? 120 : isInteractivePTY ? 450 : snapshot?.running == true ? 1_000 : 2_500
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

/// Create isolated local branches and open their conversations from the review inspector.
struct MacWorktreeFanoutSheet: View {
    let parentConversationID: String?
    let repoRoot: String
    let onOpenConversation: (String) -> Void
    let onClose: () -> Void

    var port: MacApplicationPort = .shared
    var onCreated: () -> Void = {}

    private enum Page { case new, comparisons }
    private static let targetLimit = 6
    @State private var catalog = MacExecutionBackendCatalogStore.shared
    @State private var page: Page = .new
    @State private var name = ""
    @State private var selectedBackends: Set<String> = ["nola"]
    @State private var fanouts: [MacWorktreeFanoutGroup] = []
    @State private var isWorking = false
    @State private var isRefreshing = false
    @State private var errorMessage: String?
    @State private var pendingCleanup: (fanoutID: String, keepID: String?, label: String)?

    private var availableTargets: [MacRemoteExecutionBackend] {
        catalog.backends.filter(\.isAvailable)
    }

    private var selectedTargets: [MacRemoteExecutionBackend] {
        availableTargets.filter { selectedBackends.contains($0.id) }
    }

    private var isBusy: Bool { isWorking || isRefreshing }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            header
            MacSegmentedTabBar(options: [.new, .comparisons], selection: $page) {
                $0 == .new ? String(localized: "worktree.new") : String(localized: "worktree.history")
            }
            .disabled(isWorking)
            if let errorMessage {
                MacInlineNotice(message: errorMessage, kind: .failure, dismiss: { self.errorMessage = nil })
            }
            switch page {
            case .new:
                ScrollView { composer }
                creationFooter
            case .comparisons:
                comparisons
            }
        }
        .padding(18)
        .frame(width: 620, height: 490)
        .background(MacDesignColor.canvas)
        .interactiveDismissDisabled(isWorking)
        .task { await catalog.refresh() }
        .task(id: page) {
            if page == .comparisons { await reloadFanouts() }
        }
        .onChange(of: availableTargets.map(\.id)) { _, ids in
            selectedBackends.formIntersection(ids)
        }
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
                let details = pending.keepID == nil
                    ? String(localized: "This deletes all sibling worktrees and temporary fanout branches in this group.")
                    : String(localized: "Keep “\(pending.label)” and remove all other sibling worktrees and branches in this group?")
                Text(verbatim: details + "\n\n" + String(localized: "worktree.loss"))
            }
        }
    }

    private var header: some View {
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
                    .help(repoRoot)
            }
            Spacer()
            Button {
                if page == .new {
                    Task { await catalog.refresh(forceRefresh: true) }
                } else {
                    Task { await reloadFanouts() }
                }
            } label: {
                if page == .new ? catalog.isLoading : isRefreshing {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "arrow.clockwise")
                }
            }
            .buttonStyle(MacInlineIconButtonStyle(size: 28))
            .disabled(isBusy || (page == .new && catalog.isLoading))
            .help(String(localized: "Refresh"))
            .accessibilityLabel(String(localized: "Refresh"))

            Button(action: onClose) { Image(systemName: "xmark") }
                .buttonStyle(MacInlineIconButtonStyle(size: 28))
                .disabled(isWorking)
                .help(String(localized: "Close"))
                .accessibilityLabel(String(localized: "Close"))
        }
    }

    private var composer: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(String(localized: "worktree.guide"))
                .font(.body)
                .fixedSize(horizontal: false, vertical: true)
            HStack {
                Text(String(localized: "Select isolated worktree targets"))
                    .font(.headline)
                Spacer()
                Text(String(localized: "\(selectedTargets.count) selected") + " · " +
                     String.localizedStringWithFormat(String(localized: "worktree.maximum"), Int64(Self.targetLimit)))
                    .monospacedDigit()
                    .foregroundStyle(MacDesignColor.brand)
            }
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 170), spacing: 8)], spacing: 8) {
                ForEach(availableTargets) { item in
                    targetButton(item)
                }
            }
            if let failure = catalog.lastError {
                MacInlineNotice(message: failure, kind: .failure, actionTitle: String(localized: "Refresh"), action: {
                    Task { await catalog.refresh(forceRefresh: true) }
                })
            } else if availableTargets.count == 1 {
                Text(catalog.isLoading ? String(localized: "worktree.checking") : String(localized: "worktree.more"))
                    .font(.body)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                Text(String(localized: "worktree.name")).font(.subheadline.weight(.medium))
                TextField(String(), text: $name)
                    .textFieldStyle(.roundedBorder)
                    .controlSize(.large)
                    .accessibilityLabel(String(localized: "worktree.name"))
            }
        }
        .disabled(isWorking)
        .padding(16)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(MacDesignColor.glassRim) }
    }

    private func targetButton(_ item: MacRemoteExecutionBackend) -> some View {
        let active = selectedBackends.contains(item.id)
        let atLimit = !active && selectedTargets.count >= Self.targetLimit
        return Button {
            withAnimation(.easeOut(duration: 0.14)) {
                if active {
                    selectedBackends.remove(item.id)
                } else if selectedTargets.count < Self.targetLimit {
                    selectedBackends.insert(item.id)
                }
            }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: active ? "checkmark.square.fill" : "square")
                    .foregroundStyle(active ? MacDesignColor.brand : Color.secondary)
                Text(verbatim: item.displayName)
                    .font(.body.weight(active ? .semibold : .regular))
                    .fixedSize(horizontal: false, vertical: true)
                    .foregroundStyle(Color.primary)
            }
            .padding(.horizontal, 10)
            .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
            .background(active ? MacDesignColor.brand.opacity(0.10) : MacDesignColor.subtleFill,
                        in: RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .strokeBorder(active ? MacDesignColor.brand.opacity(0.50) : MacDesignColor.glassRim)
            }
            .contentShape(Rectangle())
            .opacity(atLimit ? 0.5 : 1)
        }
        .buttonStyle(.plain)
        .accessibilityIdentifier("worktree.engine." + item.id)
        .accessibilityAddTraits(active ? .isSelected : [])
        .disabled(atLimit)
    }

    private var creationFooter: some View {
        HStack(spacing: 14) {
            Text(String(localized: "worktree.start"))
                .font(.body)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            if isWorking { ProgressView().controlSize(.small) }
            Button(action: createFanout) {
                Label(String(localized: "worktree.create"), systemImage: "arrow.triangle.branch")
            }
            .fixedSize()
            .buttonStyle(.nolaProminent)
            .disabled(isBusy || selectedTargets.isEmpty)
            .accessibilityIdentifier("worktree.create")
        }
    }

    @ViewBuilder
    private var comparisons: some View {
        if fanouts.isEmpty {
            VStack(spacing: 14) {
                if isRefreshing {
                    ProgressView().controlSize(.small)
                } else if errorMessage == nil {
                    Text(String(localized: "No active worktree fanouts yet")).font(.headline)
                    Button(String(localized: "worktree.new")) { page = .new }
                        .buttonStyle(.nolaProminent)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 12) {
                    if fanouts.contains(where: { group in group.members.contains { !$0.cleanedUp } }) {
                        Text(String(localized: "worktree.open")).font(.body)
                    }
                    ForEach(fanouts) { group in
                        comparisonCard(group)
                    }
                }
                .padding(.bottom, 4)
            }
        }
    }

    private func comparisonCard(_ group: MacWorktreeFanoutGroup) -> some View {
        let active = group.members.filter { !$0.cleanedUp }
        let title = group.prompt.isEmpty ? group.members.map(\.label).joined(separator: " · ") : group.prompt
        return VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(verbatim: title)
                    .font(.headline)
                    .lineLimit(2)
                    .help(title)
                Text(verbatim: String(group.baseOID.prefix(7)))
                    .font(.system(.caption, design: .monospaced))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 6)
                    .padding(.vertical, 2)
                    .background(MacDesignColor.subtleFill, in: Capsule())
                Spacer()
                if !active.isEmpty {
                    Menu {
                        if active.count > 1 {
                            ForEach(active) { member in
                                Button(role: .destructive) {
                                    pendingCleanup = (group.id, member.conversationID, member.label)
                                } label: {
                                    Text(verbatim: String(localized: "Keep Winner") + " · " + member.label)
                                }
                            }
                            Divider()
                        }
                        Button(String(localized: "Clean All"), role: .destructive) {
                            pendingCleanup = (group.id, nil, title)
                        }
                    } label: {
                        Label(String(localized: "More"), systemImage: "ellipsis.circle")
                            .labelStyle(.iconOnly)
                    }
                    .menuStyle(.borderlessButton)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .disabled(isBusy || active.contains(where: \.running))
                }
            }
            ForEach(group.members) { member in
                memberRow(member)
            }
        }
        .padding(14)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 12))
        .overlay { RoundedRectangle(cornerRadius: 12).strokeBorder(MacDesignColor.glassRim) }
    }

    private func memberRow(_ member: MacWorktreeFanoutMember) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 5) {
                HStack(spacing: 8) {
                    if member.running { ProgressView().controlSize(.mini) }
                    Text(verbatim: member.label).font(.body.weight(.semibold))
                    Text(verbatim: member.branch)
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .help(member.worktreePath)
                }
                if !member.cleanedUp {
                    HStack(spacing: 8) {
                        Text(String(localized: "\(member.filesChanged) files"))
                        Text(verbatim: "+\(member.insertions)")
                            .foregroundStyle(member.insertions > 0 ? MacDesignColor.success : Color.secondary)
                        Text(verbatim: "−\(member.deletions)")
                            .foregroundStyle(member.deletions > 0 ? MacDesignColor.danger : Color.secondary)
                        if member.dirtyFiles > 0 {
                            Label(String(localized: "worktree.dirty"), systemImage: "exclamationmark.triangle")
                                .foregroundStyle(.primary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .font(.subheadline)
                    .monospacedDigit()
                }
                if !member.latestReplyPreview.isEmpty {
                    Text(verbatim: member.latestReplyPreview)
                        .font(.subheadline)
                        .lineLimit(2)
                }
            }
            Spacer(minLength: 0)
            if member.cleanedUp {
                Text(String(localized: "Cleaned")).foregroundStyle(.secondary)
            } else {
                Button(String(localized: "Open Conversation")) {
                    onOpenConversation(member.conversationID)
                    onClose()
                }
                .buttonStyle(.nolaProminent)
                .fixedSize()
                .disabled(isWorking)
                .accessibilityIdentifier("worktree.open." + member.executionBackend)
            }
        }
        .padding(12)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8))
    }

    private func reloadFanouts() async {
        guard !isBusy else { return }
        isRefreshing = true
        errorMessage = nil
        defer { isRefreshing = false }
        let pid = parentConversationID
        let client = port
        do {
            let list = try await Task.detached(priority: .utility) {
                try client.worktreeFanoutList(parentConversationID: pid)
            }.value
            if !Task.isCancelled { fanouts = list }
        } catch {
            if !Task.isCancelled { errorMessage = error.localizedDescription }
        }
    }

    private func createFanout() {
        let targets = selectedTargets.map {
            MacWorktreeFanoutTargetSpec(label: $0.displayName, execution_backend: $0.id, model_id: nil, expert_id: nil)
        }
        guard !isBusy, (1...Self.targetLimit).contains(targets.count) else { return }
        let client = port
        let pid = parentConversationID
        let root = repoRoot
        let text = name.trimmingCharacters(in: .whitespacesAndNewlines)
        isWorking = true
        errorMessage = nil
        Task {
            defer { isWorking = false }
            do {
                let group = try await Task.detached(priority: .userInitiated) {
                    try client.worktreeFanoutCreate(parentConversationID: pid, repoRoot: root, prompt: text, targets: targets)
                }.value
                fanouts.insert(group, at: 0)
                name = ""
                page = .comparisons
                onCreated()
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func cleanupFanout(_ fanoutID: String, keep: String?) {
        guard !isBusy else { return }
        let client = port
        isWorking = true
        errorMessage = nil
        Task {
            defer { isWorking = false }
            do {
                let updated = try await Task.detached(priority: .userInitiated) {
                    try client.worktreeFanoutCleanup(fanoutID: fanoutID, keepConversationID: keep)
                }.value
                if let index = fanouts.firstIndex(where: { $0.id == updated.id }) {
                    fanouts[index] = updated
                }
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

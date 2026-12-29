// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UniformTypeIdentifiers

@MainActor @Observable final class IOSConversationActions {
    struct Side: Identifiable {
        let id = UUID()
        let source: IOSConversationSource
        let initial: String
        let onPromote: ((String) -> Void)?
        let answered: (() -> Void)?
    }
    private(set) var source: IOSConversationSource?
    private(set) var locked = false
    private var identity = UUID()
    var side: Side?
    var file: IOSConversationFile?
    var showingFile = false
    var feedback: String?
    private(set) var exporting = false
    private var task: Task<Void, Never>?

    func bind(_ newValue: IOSConversationSource?) {
        identity = UUID()
        task?.cancel()
        task = nil
        locked = false
        source = newValue
        side = nil
        file = nil
        showingFile = false
        exporting = false
        feedback = nil
    }

    /// Ordinary chats never acquire a lease. A failed read cannot unlock
    /// an already obscured conversation. Older hosts have no handoff route.
    func observe(_ target: IOSConversationSource?) async {
        bind(target)
        guard let target else { return }
        let generation = identity
        while !Task.isCancelled && generation == identity {
            do {
                let state = try await target.status()
                guard generation == identity, !Task.isCancelled else { return }
                locked = state.active && !state.owned
                if locked {
                    task?.cancel()
                    side = nil
                    showingFile = false
                    file = nil
                    feedback = nil
                }
            } catch let error as URLError where error.code == .resourceUnavailable && !locked {
                return
            } catch {
                if Task.isCancelled { return }
            }
            do { try await Task.sleep(for: .seconds(locked ? 2 : 5)) } catch { return }
        }
    }

    func ask(_ text: String = "", answered: (() -> Void)? = nil) {
        ask(text, onPromote: nil, answered: answered)
    }

    func ask(_ text: String = "", onPromote: ((String) -> Void)?, answered: (() -> Void)? = nil) {
        guard let source, !locked, side == nil else { return }
        side = .init(source: source, initial: text, onPromote: onPromote, answered: answered)
    }

    func copyID() {
        guard let source, !locked else { return }
        UIPasteboard.general.string = source.id
        feedback = "copiedID"
    }

    func export(locale: Locale) {
        guard let source, !locked, !exporting else { return }
        let generation = identity
        exporting = true
        task = Task {
            defer { if identity == generation { exporting = false } }
            do {
                let data = try await source.transcript(locale: locale.identifier)
                guard !Task.isCancelled, identity == generation, !locked else { return }
                file = IOSConversationFile(bytes: data)
                showingFile = true
            } catch {
                guard !Task.isCancelled, identity == generation else { return }
                feedback = Self.failure(error, fallback: "exportFailed")
            }
        }
    }

    static func failure(_ error: Error, fallback: String = "failed") -> String {
        AppleContinuityError.failure(error, fallback: fallback)
    }
}

struct IOSConversationActionButtons: View {
    @Environment(\.locale) private var locale
    let actions: IOSConversationActions
    var allowsSideQuestion = true
    var body: some View {
        let copy = AppleContinuityText(locale)
        if actions.source != nil, !actions.locked {
            Section {
                if allowsSideQuestion {
                    Button(copy("sideTitle"), systemImage: "bubble.left.and.text.bubble.right") { actions.ask() }
                        .accessibilityIdentifier("chat.side.open")
                }
                Button(copy("copyID"), systemImage: "number") { actions.copyID() }
                    .accessibilityIdentifier("chat.id.copy")
                Button(copy("export"), systemImage: "square.and.arrow.up") { actions.export(locale: locale) }
                    .disabled(actions.exporting)
                    .accessibilityIdentifier("chat.transcript.export")
            }
        }
    }
}

nonisolated struct IOSConversationFile: FileDocument {
    static let readableContentTypes: [UTType] = [.plainText]
    let bytes: Data
    init(bytes: Data) { self.bytes = bytes }
    init(configuration: ReadConfiguration) throws {
        guard let data = configuration.file.regularFileContents else { throw CocoaError(.fileReadCorruptFile) }
        bytes = data
    }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper {
        FileWrapper(regularFileWithContents: bytes)
    }
}

struct IOSConversationActionPresentation: ViewModifier {
    @Environment(\.locale) private var locale
    @Bindable var actions: IOSConversationActions
    func body(content: Content) -> some View {
        let copy = AppleContinuityText(locale)
        content
            .sheet(item: $actions.side) { side in
                IOSSideQuestion(side: side)
                    .nolaGroupedSurface()
                    .presentationDetents([.medium, .large])
                    .presentationDragIndicator(.visible)
            }
            .fileExporter(isPresented: $actions.showingFile, document: actions.file, contentType: .plainText,
                          defaultFilename: "Nola-" + String((actions.source?.id ?? "").prefix(36))) { result in
                actions.file = nil
                if case .failure(let error) = result, (error as? CocoaError)?.code != .userCancelled {
                    actions.feedback = "exportFailed"
                }
            }
            .overlay(alignment: .top) {
                if let key = actions.feedback {
                    Button { actions.feedback = nil } label: {
                        Text(verbatim: copy(key)).font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                            .padding(12).background(.regularMaterial, in: RoundedRectangle(cornerRadius: DesignTokens.radius_lg))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("chat.continuity.feedback")
                    .padding()
                    .task(id: key) {
                        try? await Task.sleep(for: .seconds(key == "copiedID" ? 2 : 5))
                        if !Task.isCancelled && actions.feedback == key { actions.feedback = nil }
                    }
                } else if actions.exporting {
                    ProgressView(copy("export")).padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: DesignTokens.radius_lg))
                }
            }
    }
}

private struct IOSSideQuestion: View {
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focused: Bool
    let side: IOSConversationActions.Side
    @State private var question = ""
    @State private var answer = ""
    @State private var failure: String?
    @State private var task: Task<Void, Never>?
    @State private var promoting = false
    @State private var started = false
    @State private var copied = false

    private func submit() {
        let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard task == nil, !promoting, !text.isEmpty else { return }
        focused = false
        answer = ""
        copied = false
        failure = nil
        task = Task {
            defer { task = nil }
            do {
                let result = try await side.source.ask(text, locale: locale.identifier)
                guard !Task.isCancelled else { return }
                answer = result
                side.answered?()
            } catch {
                if !Task.isCancelled {
                    failure = IOSConversationActions.failure(error, fallback: "answerFailed")
                }
            }
        }
    }

    private func promote() {
        let q = question.trimmingCharacters(in: .whitespacesAndNewlines)
        let a = answer.trimmingCharacters(in: .whitespacesAndNewlines)
        guard task == nil, !promoting, !q.isEmpty, !a.isEmpty else { return }
        promoting = true
        failure = nil
        task = Task {
            defer {
                task = nil
                promoting = false
            }
            do {
                let promoted = try await side.source.promote(question: q, answer: a, locale: locale.identifier)
                guard !Task.isCancelled else { return }
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                dismiss()
                side.onPromote?(promoted.conversation_id)
            } catch {
                if !Task.isCancelled {
                    failure = IOSConversationActions.failure(error, fallback: "promoteFailed")
                }
            }
        }
    }

    var body: some View {
        let copy = AppleContinuityText(locale)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Text(verbatim: copy("sideHint")).font(.subheadline)
                    TextField(copy("sidePrompt"), text: $question, axis: .vertical)
                        .focused($focused).lineLimit(2...6)
                        .padding(.vertical, DesignTokens.spacing_sm)
                        .nolaInputFieldSurface()
                        .disabled(task != nil || promoting)
                        .accessibilityIdentifier("chat.side.question")
                    HStack {
                        if answer.isEmpty && task == nil {
                            Label(copy("sidePromoteHint"), systemImage: "arrow.up.right.square")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        Spacer(minLength: 8)
                        if task != nil && !promoting {
                            ProgressView(copy("asking")).frame(minHeight: 44)
                        } else {
                            Button(action: submit) {
                                Label(copy("ask"), systemImage: "arrow.up").font(.headline)
                            }
                            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill, horizontalPadding: 18))
                            .disabled(promoting || question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                            .accessibilityIdentifier("chat.side.submit")
                        }
                    }
                    if let failure {
                        Label(copy(failure), systemImage: "exclamationmark.circle").foregroundStyle(DesignTokens.dangerColor)
                            .accessibilityIdentifier("chat.side.error")
                    }
                    if !answer.isEmpty {
                        Divider()
                        ChatMarkdownView(content: answer)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityIdentifier("chat.side.answer")
                        HStack(spacing: 12) {
                            Button {
                                UIPasteboard.general.string = answer
                                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                                copied = true
                            } label: {
                                Label(copied ? copy("copied") : copy("copyAnswer"), systemImage: copied ? "checkmark" : "doc.on.doc")
                                    .frame(minHeight: 44)
                            }
                            .buttonStyle(NolaSecondaryButtonStyle())
                            .task(id: copied) {
                                guard copied else { return }
                                try? await Task.sleep(for: .seconds(1.8))
                                copied = false
                            }

                            if side.onPromote != nil {
                                Button(action: promote) {
                                    HStack(spacing: 6) {
                                        if promoting {
                                            ProgressView().controlSize(.small)
                                        } else {
                                            Image(systemName: "arrow.up.right.square")
                                        }
                                        Text(verbatim: promoting ? copy("sidePromoting") : copy("sidePromote"))
                                    }
                                    .frame(minHeight: 44)
                                }
                                .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: DesignTokens.radius_pill, horizontalPadding: 16))
                                .disabled(promoting || task != nil)
                                .accessibilityIdentifier("chat.side.promote")
                            }
                        }
                    }
                }
                .padding(20)
                .animation(.easeOut(duration: 0.2), value: answer.isEmpty)
                .animation(.easeOut(duration: 0.18), value: failure)
            }
            .scrollDismissesKeyboard(.interactively)
            .navigationTitle(copy("sideTitle"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(copy("close")) { dismiss() }.accessibilityIdentifier("chat.side.close")
                }
            }
        }
        .onAppear {
            guard !started else { return }
            started = true
            question = side.initial
            if question.isEmpty { focused = true } else { submit() }
        }
        .onDisappear { task?.cancel() }
    }
}

struct IOSLockedConversation: View {
    @Environment(\.locale) private var locale
    let leave: () -> Void
    var body: some View {
        let copy = AppleContinuityText(locale)
        VStack(spacing: 12) {
            Image(systemName: "lock.fill").font(.largeTitle)
            Text(verbatim: copy("locked")).font(.headline)
            Text(verbatim: copy("lockedHint")).font(.subheadline)
            Button(action: leave) { Label("common.back", systemImage: "chevron.backward").frame(minHeight: 32) }
                .buttonStyle(.bordered)
        }
        .multilineTextAlignment(.center)
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(.regularMaterial)
        .accessibilityIdentifier("chat.continuity.locked")
    }
}

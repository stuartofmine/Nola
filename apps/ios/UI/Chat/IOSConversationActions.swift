// SPDX-License-Identifier: Apache-2.0
import SwiftUI
import UniformTypeIdentifiers

@MainActor @Observable final class IOSConversationActions {
    struct Side: Identifiable {
        let id = UUID()
        let source: IOSConversationSource
        let initial: String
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
        guard let source, !locked, side == nil else { return }
        side = .init(source: source, initial: text, answered: answered)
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
        if (error as? URLError)?.code == .resourceUnavailable { return "upgradeHost" }
        switch error as? AppleContinuityError {
        case .locked: return "locked"
        case .busy: return "busy"
        case .expired: return "expired"
        case .unpaired: return "connectHost"
        case .uncertain: return "uncertain"
        default: return fallback
        }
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
                            .padding(12).background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
                    }
                    .buttonStyle(.plain)
                    .accessibilityIdentifier("chat.continuity.feedback")
                    .padding()
                    .task(id: key) {
                        try? await Task.sleep(for: .seconds(key == "copiedID" ? 2 : 5))
                        if !Task.isCancelled && actions.feedback == key { actions.feedback = nil }
                    }
                } else if actions.exporting {
                    ProgressView(copy("export")).padding().background(.regularMaterial, in: RoundedRectangle(cornerRadius: 16))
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
    @State private var started = false
    @State private var copied = false

    private func submit() {
        let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
        guard task == nil, !text.isEmpty else { return }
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

    var body: some View {
        let copy = AppleContinuityText(locale)
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    Text(verbatim: copy("sideHint")).font(.subheadline)
                    TextField(copy("sidePrompt"), text: $question, axis: .vertical)
                        .focused($focused).lineLimit(2...6)
                        .padding(12).background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 12))
                        .disabled(task != nil)
                        .accessibilityIdentifier("chat.side.question")
                    HStack {
                        if task != nil {
                            ProgressView(copy("asking"))
                        } else {
                            Spacer()
                            Button(action: submit) {
                                Label(copy("ask"), systemImage: "arrow.up").frame(minHeight: 32)
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                            .accessibilityIdentifier("chat.side.submit")
                        }
                    }
                    if let failure {
                        Label(copy(failure), systemImage: "exclamationmark.circle").foregroundStyle(.primary)
                            .accessibilityIdentifier("chat.side.error")
                    }
                    if !answer.isEmpty {
                        Divider()
                        Text(verbatim: answer).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                            .accessibilityIdentifier("chat.side.answer")
                        Button {
                            UIPasteboard.general.string = answer
                            copied = true
                        } label: {
                            Label(copy("copyAnswer"), systemImage: copied ? "checkmark" : "doc.on.doc")
                                .frame(minHeight: 44)
                        }
                    }
                }
                .padding(20)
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

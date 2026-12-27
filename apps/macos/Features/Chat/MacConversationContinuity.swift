// SPDX-License-Identifier: AGPL-3.0-only
import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// Resolve the source once, before presenting a save dialog or starting a question.
/// An in-flight operation never follows a changed selection or a reconfigured host.
nonisolated enum MacConversationSource: Sendable {
    case local(MacApplicationPort)
    case remote(AppleRemoteHostEndpoint, String)
    case handoff(AppleHostConversationClient)
    case unavailable

    struct Directory: Decodable, Sendable {
        let active_conversations: [AppleConversationHandoff]
    }

    private func local<T: Decodable & Sendable>(_ request: AppleContinuityCommand) async throws -> T {
        guard case .local(let port) = self else { throw MacApplicationPortError.serviceUnavailable }
        let result = try await Task.detached(priority: .utility) { () throws -> T in
            try port.executeCommand(request)
        }.value
        try Task.checkCancellation()
        return result
    }

    private func client(_ owner: String) throws -> AppleHostConversationClient? {
        switch self {
        case .unavailable: throw MacApplicationPortError.serviceUnavailable
        case .local: return nil
        case .handoff(let client):
            guard AppleRemoteHostAPI.sameOwner(client.owner, owner) else { throw AppleContinuityError.invalid }
            return client
        case .remote(let endpoint, let host):
            return try AppleHostConversationClient(host: AppleContinuityHost(
                endpoint: endpoint, hostID: host, displayName: ""), owner: owner)
        }
    }

    func activeConversations() async throws -> [AppleConversationHandoff] {
        let result: Directory = try await local(.init(type: "conversation_handoff_status", directory: true))
        return result.active_conversations
    }

    func status(_ owner: String) async throws -> AppleConversationHandoff {
        if let client = try client(owner) { return try await client.status() }
        let value: AppleConversationHandoff = try await local(.init(type: "conversation_handoff_status", conversation_id: owner))
        guard AppleRemoteHostAPI.sameOwner(value.conversation_id, owner) else { throw AppleContinuityError.invalid }
        return value
    }

    func ask(_ question: String, owner: String, locale: String) async throws -> String {
        let value: AppleSideAnswer
        if let client = try client(owner) { value = try await client.question(question, locale: locale) }
        else {
            value = try await local(.init(type: "conversation_side_question", conversation_id: owner,
                                          locale: locale, question: question))
        }
        guard AppleRemoteHostAPI.sameOwner(value.conversation_id, owner), !value.answer.isEmpty
        else { throw AppleContinuityError.invalid }
        return value.answer
    }

    func export(_ owner: String, locale: String, to target: URL) async throws {
        let manager = FileManager.default
        let folder = try manager.url(for: .itemReplacementDirectory, in: .userDomainMask, appropriateFor: target, create: true)
        defer { try? manager.removeItem(at: folder) }
        let temporary = folder.appendingPathComponent("conversation.txt")
        guard manager.createFile(atPath: temporary.path, contents: nil, attributes: [.posixPermissions: 0o600]) else {
            throw MacApplicationPortError.invalidResponse
        }
        let file = try FileHandle(forWritingTo: temporary)
        var offset: Int64 = 0, revision: UInt64?
        do {
            let remote = try client(owner)
            repeat {
                try Task.checkCancellation()
                let page: AppleTranscriptPage
                if let remote { page = try await remote.transcript(offset: offset, revision: revision, locale: locale) }
                else {
                    page = try await local(.init(type: "conversation_transcript", conversation_id: owner, locale: locale,
                                                 offset: offset, limit: 65_536, revision: revision))
                }
                try page.validate(owner: owner, offset: offset, expectedRevision: revision)
                try file.write(contentsOf: Data(page.text.utf8))
                revision = page.revision
                offset = page.next_offset
                if !page.has_more { break }
            } while true
            try file.close()
        } catch {
            try? file.close()
            throw error
        }
        try Task.checkCancellation()
        if manager.fileExists(atPath: target.path) {
            guard try target.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey]).isRegularFile == true,
                  !(try target.resourceValues(forKeys: [.isSymbolicLinkKey]).isSymbolicLink ?? true) else {
                throw MacApplicationPortError.invalidResponse
            }
            _ = try manager.replaceItemAt(target, withItemAt: temporary)
        } else {
            try manager.moveItem(at: temporary, to: target)
        }
    }
}

@MainActor @Observable
final class MacConversationContinuity {
    struct Question: Identifiable {
        let id = UUID()
        let owner: String
        let source: MacConversationSource
        let prompt: String
        var answered: (() -> Void)? = nil
    }

    private(set) var localHolds: Set<String> = []
    private var remoteHolds: Set<String> = []
    // A phone can return a chat while a different row is selected. Retain only
    // the IDs whose cached viewport needs a fresh read on the next selection.
    private var needsReload: Set<String> = []
    private var restoring: Set<String> = []
    private(set) var showingExport = false
    var question: Question?
    var copiedOwner: String?

    private func canonical(_ id: String) -> String {
        UUID(uuidString: id)?.uuidString ?? id
    }

    func locked(_ id: String) -> Bool {
        let key = canonical(id)
        return localHolds.contains(key) || remoteHolds.contains(key) || restoring.contains(key)
    }

    func needsRefresh(_ id: String) -> Bool { needsReload.contains(canonical(id)) }

    /// One inexpensive directory query per visible workspace. No transcript
    /// downloads for background rows, no per-row timers or state machines.
    func refresh(_ model: MacWorkspaceModel) async {
        let selected = model.selectedConversationID
        let local = MacConversationSource.local(model.modelApplication)
        if let rows = try? await local.activeConversations() {
            let next = Set(rows.filter { $0.active && !$0.owned }.map { canonical($0.conversation_id) })
            guard !Task.isCancelled, model.selectedConversationID == selected else { return }
            if localHolds != next {
                needsReload.formUnion(next)
                localHolds = next
            }
            if let question, next.contains(canonical(question.owner)) { self.question = nil }
        }
        guard let owner = selected else { return }
        if model.composerQueueIsRemote, let state = try? await model.continuitySource(for: owner).status(owner) {
            guard !Task.isCancelled, model.selectedConversationID == owner, model.composerQueueIsRemote else { return }
            update(state, remote: true)
        } else if !model.composerQueueIsRemote {
            remoteHolds.remove(canonical(owner))
        }
        guard !Task.isCancelled, model.selectedConversationID == owner else { return }
        let key = canonical(owner)
        guard needsReload.contains(key), !locked(owner) else { return }
        restoring.insert(key)
        defer { restoring.remove(key) }
        await model.resumeAfterHandoff(owner)
        guard !Task.isCancelled, model.selectedConversationID == owner,
              !localHolds.contains(key), !remoteHolds.contains(key) else { return }
        needsReload.remove(key)
    }

    func update(_ value: AppleConversationHandoff, remote: Bool) {
        let id = canonical(value.conversation_id)
        let held = value.active && !value.owned
        if remote {
            if held != remoteHolds.contains(id) {
                if held { remoteHolds.insert(id) } else { remoteHolds.remove(id) }
            }
        } else if held != localHolds.contains(id) {
            if held { localHolds.insert(id) } else { localHolds.remove(id) }
        }
        if held {
            needsReload.insert(id)
            if let question, canonical(question.owner) == id { self.question = nil }
        }
    }

    func present(_ model: MacWorkspaceModel, owner: String, prompt: String = "") {
        guard owner == model.selectedConversationID, !locked(owner) else { return }
        question = .init(owner: owner, source: model.continuitySource(for: owner), prompt: prompt)
    }

    func copy(_ owner: String) {
        NSPasteboard.general.clearContents()
        if NSPasteboard.general.setString(owner, forType: .string) {
            copiedOwner = owner
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(2))
                if self?.copiedOwner == owner { self?.copiedOwner = nil }
            }
        }
    }

    func export(_ conversation: MacConversation, model: MacWorkspaceModel, locale: Locale) {
        let owner = conversation.id
        guard conversation.isPersisted, !locked(owner), !showingExport else { return }
        export(owner: owner, title: conversation.title, source: model.continuitySource(for: owner), locale: locale) {
            [weak model] error in model?.conversationOperationError = error
        }
    }

    func export(owner: String, title name: String, source: MacConversationSource, locale: Locale,
                onFailure: @escaping (String) -> Void) {
        guard !showingExport, !locked(owner) else { return }
        let panel = NSSavePanel()
        let text = AppleContinuityText(locale)
        panel.title = text("export")
        panel.allowedContentTypes = [.plainText]
        let title = name.components(separatedBy: CharacterSet(charactersIn: "/:\\").union(.controlCharacters))
            .joined(separator: " ").trimmingCharacters(in: .whitespacesAndNewlines)
        panel.nameFieldStringValue = String((title.isEmpty ? "Nola" : title).prefix(60)) + ".txt"
        showingExport = true
        panel.begin { [weak self] response in
            guard let self else { return }
            guard response == .OK, let url = panel.url, !self.locked(owner) else { self.showingExport = false; return }
            Task { @MainActor in
                defer { self.showingExport = false }
                do {
                    try await source.export(owner, locale: locale.identifier, to: url)
                } catch {
                    onFailure(text("exportFailed"))
                }
            }
        }
    }
}

struct MacConversationActions: View {
    let model: MacWorkspaceModel
    let conversation: MacConversation
    @Environment(\.locale) private var locale

    var body: some View {
        let text = AppleContinuityText(locale)
        let state = model.continuity
        if conversation.id == model.selectedConversationID && !state.locked(conversation.id) {
            Button { state.present(model, owner: conversation.id) } label: {
                Label(text("sideTitle") + "  /btw", systemImage: "bubble.left.and.text.bubble.right")
            }
            .accessibilityIdentifier("chat.sideQuestion.open")
        }
        Button { state.copy(conversation.id) } label: {
            Label(text("copyID"), systemImage: "number")
        }
        .accessibilityIdentifier("chat.copyID")
        Button { state.export(conversation, model: model, locale: locale) } label: {
            Label(text("export"), systemImage: "square.and.arrow.up")
        }
        .disabled(state.showingExport || state.locked(conversation.id))
        .accessibilityIdentifier("chat.exportText")
    }
}

struct MacHandoffCover: View {
    let recentUserRows: [Bool]
    @Environment(\.locale) private var locale

    // AppKit's text and terminal layers can bypass a SwiftUI blur in a snapshot.
    // Only pass row alignment to the blurred silhouette, never text or images.
    private var protectedTranscript: some View {
        Canvas { context, size in
            let inset: CGFloat = max(24, (size.width - 660) / 2)
            let width = max(20, size.width - inset * 2)
            context.addFilter(.blur(radius: 9))
            func fill(_ frame: CGRect, _ opacity: Double, radius: CGFloat = 5) {
                context.fill(Path(roundedRect: frame, cornerRadius: radius),
                             with: .color(.primary.opacity(opacity)))
            }
            fill(CGRect(x: inset, y: size.height - 118, width: width, height: 90), 0.075, radius: 18)
            fill(CGRect(x: inset + 18, y: size.height - 96, width: width * 0.38, height: 12), 0.18)
            var bottom = size.height - 158
            for user in recentUserRows.reversed() where bottom > 0 {
                if user {
                    fill(CGRect(x: inset + width * 0.50, y: bottom - 44, width: width * 0.50, height: 44), 0.11, radius: 15)
                    bottom -= 84
                } else {
                    for factor in [0.56, 0.91, 0.85, 0.18] {
                        fill(CGRect(x: inset, y: bottom - 10, width: width * factor, height: 10), 0.13)
                        bottom -= 22
                    }
                    bottom -= 32
                }
            }
        }
        .accessibilityHidden(true)
    }

    var body: some View {
        let text = AppleContinuityText(locale)
        VStack(spacing: 12) {
            Image(systemName: "lock.fill").font(.system(size: 26, weight: .medium))
                .foregroundStyle(MacDesignColor.brand).accessibilityHidden(true)
            Text(text("locked")).font(.title3.weight(.semibold))
            Text(text("lockedHint")).font(.body)
                .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(.primary)
        .padding(24)
        .frame(maxWidth: 390)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(MacDesignColor.hairline) }
        .padding(24)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(protectedTranscript)
        .background(MacDesignColor.canvas)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("chat.handoff.locked")
    }
}


struct MacSideQuestionSheet: View {
    let item: MacConversationContinuity.Question
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @State private var prompt = ""
    @State private var answer = ""
    @State private var problem: String?
    @State private var asking = false
    @State private var started = false
    @State private var request: Task<Void, Never>?
    @FocusState private var focused: Bool

    var body: some View {
        let text = AppleContinuityText(locale)
        VStack(alignment: .leading, spacing: 16) {
            HStack {
                Image(systemName: "bubble.left.and.text.bubble.right").foregroundStyle(MacDesignColor.brand)
                Text(text("sideTitle")).font(.title3.weight(.semibold))
                Text(verbatim: "/btw").font(.body.monospaced()).foregroundStyle(.secondary)
                Spacer()
                Button { dismiss() } label: {
                    Image(systemName: "xmark").frame(width: 22, height: 22)
                }
                .accessibilityLabel(text("close"))
                .keyboardShortcut(.cancelAction)
                .buttonStyle(MacActionButtonStyle())
            }
            Text(text("sideHint")).font(.body).fixedSize(horizontal: false, vertical: true)
            TextField(text("sidePrompt"), text: $prompt, axis: .vertical)
                .font(.body).lineLimit(2...5).textFieldStyle(.roundedBorder).controlSize(.large)
                .focused($focused).disabled(asking)
                .accessibilityIdentifier("chat.sideQuestion.input")
            if let problem {
                Label(problem, systemImage: "exclamationmark.circle")
                    .font(.body).foregroundStyle(MacDesignColor.warning)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("chat.sideQuestion.error")
            }
            if !answer.isEmpty {
                Divider()
                ScrollView {
                    Text(verbatim: answer).font(.body).lineSpacing(4).textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityIdentifier("chat.sideQuestion.answer")
                }
                .frame(minHeight: 95, maxHeight: 255)
            }
            HStack {
                if asking {
                    ProgressView().controlSize(.small)
                    Text(text("asking"))
                } else if !answer.isEmpty {
                    Button {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(answer, forType: .string)
                    } label: { Label(text("copyAnswer"), systemImage: "doc.on.doc") }
                    .buttonStyle(MacActionButtonStyle())
                }
                Spacer()
                let submitTitle = problem == nil ? text("ask") : text("retry")
                Button(submitTitle) { submit() }
                .buttonStyle(.nolaProminent)
                .keyboardShortcut(.return, modifiers: .command)
                .disabled(asking || prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityIdentifier("chat.sideQuestion.submit")
            }
        }
        .padding(24).frame(width: 498)
        .foregroundStyle(.primary)
        .background(MacDesignColor.canvas)
        .onAppear {
            guard !started else { return }
            started = true
            prompt = item.prompt
            if item.prompt.isEmpty { focused = true } else { submit() }
        }
        .onDisappear { request?.cancel() }
    }

    private func submit() {
        let value = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !value.isEmpty, !asking else { return }
        focused = false
        asking = true
        problem = nil
        answer = ""
        request = Task {
            defer { asking = false }
            do {
                let result = try await item.source.ask(value, owner: item.owner, locale: locale.identifier)
                try Task.checkCancellation()
                answer = result
                item.answered?()
            } catch {
                if !Task.isCancelled { problem = AppleContinuityText(locale)("answerFailed") }
            }
        }
    }
}

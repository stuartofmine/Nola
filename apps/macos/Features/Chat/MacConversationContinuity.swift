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

    func status(_ owner: String, retry: Bool = false) async throws -> AppleConversationHandoff {
        if let client = try client(owner) {
            return try await AppleHostReadGate.read(from: client.host.endpoint.baseURL, retry: retry) {
                try await client.status()
            }
        }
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

    func promote(question: String, answer: String, owner: String, locale: String) async throws -> ApplePromotedSideConversation {
        let value: ApplePromotedSideConversation
        if let client = try client(owner) {
            value = try await client.promoteSideQuestion(question: question, answer: answer, locale: locale)
        } else {
            value = try await local(.init(type: "conversation_side_question_promote", conversation_id: owner,
                                          locale: locale, question: question, answer: answer))
        }
        guard !value.conversation_id.isEmpty else { throw AppleContinuityError.invalid }
        return value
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
    struct PromotedHostChat {
        let hostID: String
        let endpoint: AppleRemoteHostEndpoint
        let conversationID: String
    }

    struct Question: Identifiable {
        let id = UUID()
        let owner: String
        let source: MacConversationSource
        let prompt: String
        var answered: (() -> Void)? = nil
        var onPromoted: (@MainActor (String) -> Void)? = nil
    }

    private(set) var localHolds: Set<String> = []
    private var remoteHolds: Set<String> = []
    // A phone can return a chat while a different row is selected. Retain only
    // the IDs whose cached viewport needs a fresh read on the next selection.
    private var needsReload: Set<String> = []
    private var restoring: Set<String> = []
    // A tool offer made before a transfer cannot become current again just
    // because the other device has already returned the conversation.
    private var transfers: [String: UInt64] = [:]
    func transferRevision(_ owner: String) -> UInt64 { transfers[canonical(owner)] ?? 0 }
    private(set) var showingExport = false
    var question: Question?
    var promotedHostChat: PromotedHostChat?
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
                for key in next.subtracting(localHolds) { transfers[key, default: 0] &+= 1 }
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
            let ownerKey = canonical(owner)
            if remoteHolds.contains(ownerKey) {
                remoteHolds.remove(ownerKey)
            }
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
        if held && !(remote ? remoteHolds : localHolds).contains(id) { transfers[id, default: 0] &+= 1 }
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

    func present(_ model: MacWorkspaceModel, owner: String, prompt: String = "",
                 onPromoted: (@MainActor (String) -> Void)? = nil) {
        guard owner == model.selectedConversationID, !locked(owner) else { return }
        let source = model.continuitySource(for: owner)
        question = .init(owner: owner, source: source, prompt: prompt, onPromoted: { [weak self, weak model] id in
            guard model?.selectedConversationID == owner else { return }
            switch source {
            case .local:
                onPromoted?(id)
            case .remote(let endpoint, let hostID):
                // A remote promotion has no local projection. Keep the original
                // conversation and draft underneath a fresh takeover confirmation.
                self?.promotedHostChat = .init(hostID: hostID, endpoint: endpoint, conversationID: id)
            case .handoff, .unavailable:
                break
            }
        })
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
        export(owner: owner, title: conversation.displayTitle, source: model.continuitySource(for: owner), locale: locale) {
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
    @Environment(\.colorScheme) private var colorScheme
    @State private var controller = AppleSideQuestionController()
    @State private var createdOnHost: String?
    @FocusState private var focused: Bool

    var body: some View {
        if let createdOnHost {
            // Keep the current lease and any unsent text. A second lease must
            // never be acquired as a side effect of promoting a question.
            let text = AppleContinuityText(locale)
            VStack(alignment: .leading, spacing: 16) {
                Label(text("hostTitle"), systemImage: "checkmark.circle.fill").font(.title2.bold())
                Text(verbatim: createdOnHost).font(.headline).textSelection(.enabled)
                Button(text("close")) { dismiss() }.keyboardShortcut(.defaultAction)
            }.padding(24).frame(minWidth: 420, maxWidth: 560, alignment: .leading)
        } else {
            editor
        }
    }

    @ViewBuilder private var editor: some View {
        let text = AppleContinuityText(locale)
        let problemText = controller.failureKey.map { text($0) }
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "bubble.left.and.text.bubble.right")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .frame(width: 36, height: 36)
                    .background(
                        MacDesignColor.brand.opacity(colorScheme == .dark ? 0.18 : 0.11),
                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                    )
                    .accessibilityHidden(true)

                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Text(text("sideTitle"))
                            .font(.system(size: 16, weight: .semibold))
                            .foregroundStyle(.primary)
                        Text(verbatim: "/btw")
                            .font(.system(size: 11.5, weight: .medium, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(MacDesignColor.subtleFill, in: Capsule())
                            .overlay(Capsule().stroke(MacDesignColor.hairline, lineWidth: 1))
                    }
                    Text(text("sideHint"))
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                Spacer(minLength: 8)

                Button { dismiss() } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 12, weight: .semibold))
                        .frame(width: 28, height: 28)
                }
                .accessibilityLabel(text("close"))
                .keyboardShortcut(.cancelAction)
                .buttonStyle(MacActionButtonStyle())
            }

            // Composer-style input card with always-available inline send/re-ask button
            VStack(alignment: .leading, spacing: 8) {
                TextField(text("sidePrompt"), text: $controller.prompt, axis: .vertical)
                    .font(.system(size: 14))
                    .lineLimit(2...5)
                    .textFieldStyle(.plain)
                    .focusEffectDisabled()
                    .focused($focused)
                    .disabled(controller.asking || controller.promoting)
                    .onSubmit { submit() }
                    .accessibilityIdentifier("chat.sideQuestion.input")

                HStack(spacing: 8) {
                    Text(verbatim: "⌘↵")
                        .font(.system(size: 11, weight: .medium, design: .monospaced))
                        .foregroundStyle(.tertiary)
                    Spacer()
                    let submitTitle = problemText == nil ? text("ask") : text("retry")
                    Button {
                        submit()
                    } label: {
                        if controller.asking {
                            ProgressView().controlSize(.small)
                                .frame(width: 16, height: 16)
                        } else {
                            HStack(spacing: 5) {
                                Text(submitTitle)
                                    .font(.system(size: 12.5, weight: .semibold))
                                Image(systemName: "arrow.up")
                                    .font(.system(size: 11.5, weight: .bold))
                            }
                            .padding(.horizontal, 4)
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .controlSize(.small)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!controller.canSubmit)
                    .accessibilityLabel(submitTitle)
                    .accessibilityIdentifier("chat.sideQuestion.submit")
                }
            }
            .padding(14)
            .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(
                        focused
                            ? MacDesignColor.brand.opacity(colorScheme == .dark ? 0.55 : 0.45)
                            : MacDesignColor.hairline,
                        lineWidth: focused ? 1.25 : 1
                    )
            )
            .animation(.easeOut(duration: 0.14), value: focused)

            if let problemText {
                HStack(alignment: .top, spacing: 8) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .font(.system(size: 13))
                        .foregroundStyle(MacDesignColor.warning)
                        .padding(.top, 1)
                    Text(problemText)
                        .font(.system(size: 13))
                        .foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(
                    MacDesignColor.warning.opacity(colorScheme == .dark ? 0.14 : 0.10),
                    in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .stroke(MacDesignColor.warning.opacity(0.32), lineWidth: 1)
                )
                .accessibilityIdentifier("chat.sideQuestion.error")
                .transition(.opacity.combined(with: .move(edge: .top)))
            }

            if controller.asking || !controller.answer.isEmpty {
                VStack(alignment: .leading, spacing: 0) {
                    HStack(spacing: 8) {
                        Text(verbatim: "n")
                            .font(.system(size: 11, weight: .bold, design: .rounded))
                            .foregroundStyle(colorScheme == .dark ? Color.black : Color.white)
                            .frame(width: 20, height: 20)
                            .background(colorScheme == .dark ? Color.white : Color.black, in: Circle())
                        Text(verbatim: "Nola")
                            .font(.system(size: 12.5, weight: .semibold))
                            .foregroundStyle(.primary)
                        Spacer()
                        if !controller.answer.isEmpty && !controller.asking {
                            Button {
                                NSPasteboard.general.clearContents()
                                controller.copied = NSPasteboard.general.setString(controller.answer, forType: .string)
                            } label: {
                                Label(
                                    controller.copied ? text("copiedAnswer") : text("copyAnswer"),
                                    systemImage: controller.copied ? "checkmark" : "doc.on.doc"
                                )
                                .font(.system(size: 11.5, weight: .medium))
                                .contentTransition(.symbolEffect(.replace))
                            }
                            .buttonStyle(MacActionButtonStyle())
                            .controlSize(.small)
                            .accessibilityIdentifier("chat.sideQuestion.copy")
                            .transition(.opacity.combined(with: .scale(scale: 0.92)))
                        }
                    }
                    .padding(.horizontal, 14)
                    .padding(.vertical, 10)

                    Rectangle().fill(MacDesignColor.hairline).frame(height: 1)

                    if controller.asking {
                        MacSideQuestionThinkingSkeleton(label: text("asking"))
                            .transition(.opacity)
                    } else {
                        ScrollView {
                            MacMarkdownView(markdown: controller.answer, isStreaming: false, animatesAppends: false)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(14)
                                .accessibilityIdentifier("chat.sideQuestion.answer")
                        }
                        .frame(minHeight: 110, maxHeight: 320)
                        .transition(.opacity.combined(with: .move(edge: .bottom)))
                    }
                }
                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .stroke(MacDesignColor.hairline, lineWidth: 1)
                )
                .transition(.opacity.combined(with: .move(edge: .bottom)).combined(with: .scale(scale: 0.985, anchor: .top)))
            }

            HStack(spacing: 10) {
                if controller.promoting {
                    ProgressView().controlSize(.small)
                    Text(text("promoting"))
                        .font(.system(size: 12.5))
                        .foregroundStyle(.secondary)
                        .transition(.opacity)
                } else {
                    Label(
                        controller.answer.isEmpty ? text("sidePromoteHint") : text("sideNotSaved"),
                        systemImage: controller.answer.isEmpty ? "sparkles" : "eye.slash"
                    )
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .fixedSize(horizontal: false, vertical: true)
                    .contentTransition(.opacity)
                }
                Spacer(minLength: 8)
                if !controller.answer.isEmpty && !controller.asking {
                    Button {
                        promoteToConversation()
                    } label: {
                        Label(text("promoteToConversation"), systemImage: "arrow.up.right.square")
                            .font(.system(size: 13, weight: .semibold))
                    }
                    .buttonStyle(.nolaProminent)
                    .disabled(!controller.canPromote)
                    .accessibilityIdentifier("chat.sideQuestion.promote")
                    .transition(.scale(scale: 0.92).combined(with: .opacity))
                }
            }
        }
        .padding(22)
        .frame(minWidth: 500, idealWidth: 540, maxWidth: 560)
        .foregroundStyle(.primary)
        .background(MacDesignColor.canvas)
        .animation(.spring(response: 0.28, dampingFraction: 0.86), value: controller.asking)
        .animation(.spring(response: 0.30, dampingFraction: 0.86), value: controller.answer.isEmpty)
        .animation(.easeOut(duration: 0.20), value: controller.failureKey)
        .animation(.easeOut(duration: 0.18), value: controller.promoting)
        .animation(.easeOut(duration: 0.16), value: controller.copied)
        .task(id: controller.copied) {
            guard controller.copied else { return }
            try? await Task.sleep(for: .seconds(1.6))
            controller.copied = false
        }
        .onAppear {
            controller.start(
                initial: item.prompt,
                onNeedsFocus: { focused = true },
                ask: { try await item.source.ask($0, owner: item.owner, locale: locale.identifier) },
                mapError: { _, fallback in fallback },
                onAnswered: item.answered
            )
        }
        .onDisappear { controller.cancel() }
    }

    private func submit() {
        controller.submit(
            ask: { try await item.source.ask($0, owner: item.owner, locale: locale.identifier) },
            mapError: { _, fallback in fallback },
            onAnswered: item.answered,
            onBeforeSubmit: { focused = false }
        )
    }

    private func promoteToConversation() {
        controller.promote(
            run: {
                let result = try await item.source.promote(question: $0, answer: $1, owner: item.owner, locale: locale.identifier)
                try Task.checkCancellation()
                if case .handoff = item.source {
                    createdOnHost = result.title?.isEmpty == false ? result.title : $0
                }
                return result.conversation_id
            },
            mapError: { _, fallback in fallback },
            onSuccess: { conversationID in
                if case .handoff = item.source { return }
                item.onPromoted?(conversationID)
                dismiss()
            }
        )
    }
}

private struct MacSideQuestionThinkingSkeleton: View {
    let label: String
    @State private var pulse = false
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                ProgressView().controlSize(.small)
                Text(label)
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }
            VStack(alignment: .leading, spacing: 8) {
                bar(widthFraction: 0.92)
                bar(widthFraction: 0.76)
                bar(widthFraction: 0.52)
            }
            .accessibilityHidden(true)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .onAppear {
            withAnimation(.easeInOut(duration: 1.05).repeatForever(autoreverses: true)) {
                pulse = true
            }
        }
    }

    private func bar(widthFraction: CGFloat) -> some View {
        GeometryReader { geo in
            RoundedRectangle(cornerRadius: 5, style: .continuous)
                .fill(
                    (colorScheme == .dark ? Color.white : Color.black)
                        .opacity(pulse ? 0.12 : 0.05)
                )
                .frame(width: geo.size.width * widthFraction, height: 10)
        }
        .frame(height: 10)
    }
}

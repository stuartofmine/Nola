// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

extension AppleMessageEditDraft {
    var hasSubmittableText: Bool {
        hasSourceWitness && !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }
}

// MARK: - macOS Message Edit Sheet & Actions

#if os(macOS)
struct MacMessageEditSession: Identifiable {
    let draft: AppleMessageEditDraft
    var id: UUID { draft.operationID }
}

struct MacMessageEditAction: Equatable {
    var sourceAllowsEditing = true
    let enabled: Bool
    let open: (String, MacChatMessage) -> Void

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.sourceAllowsEditing == rhs.sourceAllowsEditing && lhs.enabled == rhs.enabled
    }
}
private struct MacMessageEditActionKey: EnvironmentKey {
    static let defaultValue = MacMessageEditAction(enabled: false, open: { _, _ in })
}

struct MacMessageRegenerateAction: Equatable {
    var sourceAllowsRegenerating = true
    let latestAssistantMessageID: UUID?
    let enabled: Bool
    let regenerate: (String, MacChatMessage) -> Void

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.sourceAllowsRegenerating == rhs.sourceAllowsRegenerating
            && lhs.latestAssistantMessageID == rhs.latestAssistantMessageID
            && lhs.enabled == rhs.enabled
    }
}
private struct MacMessageRegenerateActionKey: EnvironmentKey {
    static let defaultValue = MacMessageRegenerateAction(latestAssistantMessageID: nil, enabled: false, regenerate: { _, _ in })
}

struct MacMessageQuoteAction: Equatable {
    let enabled: Bool
    let quote: (String, MacChatMessage) -> Void

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.enabled == rhs.enabled
    }
}
private struct MacMessageQuoteActionKey: EnvironmentKey {
    static let defaultValue = MacMessageQuoteAction(enabled: false, quote: { _, _ in })
}

extension EnvironmentValues {
    var macMessageEditAction: MacMessageEditAction {
        get { self[MacMessageEditActionKey.self] }
        set { self[MacMessageEditActionKey.self] = newValue }
    }
    var macMessageRegenerateAction: MacMessageRegenerateAction {
        get { self[MacMessageRegenerateActionKey.self] }
        set { self[MacMessageRegenerateActionKey.self] = newValue }
    }
    var macMessageQuoteAction: MacMessageQuoteAction {
        get { self[MacMessageQuoteActionKey.self] }
        set { self[MacMessageQuoteActionKey.self] = newValue }
    }
}

struct MacMessageEditSheet: View {
    @State var draft: AppleMessageEditDraft
    var candidates: [AppleExpertEditCandidate] = []
    let submit: (AppleMessageEditDraft) async throws -> Void
    let cancel: () -> Void
    @State private var submitting = false
    @State private var error: String?

    private var canSubmit: Bool {
        !submitting && draft.hasSubmittableText
    }

    private func performSubmit() {
        guard canSubmit else { return }
        submitting = true
        error = nil
        Task { @MainActor in
            do { try await submit(draft) }
            catch { self.error = error.localizedDescription; submitting = false }
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Edit and resend").font(.headline)
            Text("This message and everything after it will be replaced. Resend continues in this conversation.")
                .font(.callout).foregroundStyle(.secondary)
            AppleExpertResendEditor(draft: $draft, candidates: candidates, onSubmit: performSubmit)
                .environment(\.macComposerEditorPlaceholder, String(localized: "Edit message"))
                .environment(\.macComposerEditorMaxHeight, .infinity)
                .font(.system(size: MacMarkdownTypography.bodySize))
                .lineSpacing(MacMarkdownTypography.lineSpacing)
                .scrollContentBackground(.hidden)
                .padding(10)
                .frame(minHeight: 220, maxHeight: .infinity, alignment: .topLeading)
                .background(MacDesignColor.canvas, in: RoundedRectangle(cornerRadius: 10))
                .overlay { RoundedRectangle(cornerRadius: 10).strokeBorder(MacDesignColor.controlOutline, lineWidth: 1) }
                .disabled(submitting)
            if let error {
                Text(error).font(.callout).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
                    .accessibilityIdentifier("mac-message-edit-error")
            }
            HStack {
                Button("Cancel", action: cancel)
                    .buttonStyle(MacActionButtonStyle())
                    .keyboardShortcut(.cancelAction)
                    .disabled(submitting)
                    .accessibilityIdentifier("mac-message-edit-cancel")
                Spacer()
                if submitting { ProgressView().controlSize(.small) }
                Button("Save and resend", action: performSubmit)
                    .buttonStyle(.nolaProminent)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!canSubmit)
                    .accessibilityIdentifier("mac-message-edit-submit")
            }
        }
        .padding(24)
        .frame(minWidth: 620, idealWidth: 640, minHeight: 460, idealHeight: 520)
        .background(MacDesignColor.canvas)
        .interactiveDismissDisabled(submitting)
    }
}
#endif

// MARK: - iOS Message Edit Sheet & Pending Edit Recovery

#if os(iOS)
struct IOSMessageEditSheet: View {
    let ownerIsRunning: Bool
    let submit: ((AppleMessageEditSubmission) async throws -> Void)?
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @State private var draft: AppleMessageEditDraft
    @State private var pending: AppleMessageEditSubmission?
    @State private var retryAvailable = false
    @State private var submitting = false
    @State private var error: String?
    @State private var candidates: [AppleExpertEditCandidate] = []

    init(conversationID: UUID?, message: ChatMessage, sourceRevision: Int64? = nil, ownerIsRunning: Bool,
         submit: ((AppleMessageEditSubmission) async throws -> Void)?) {
        self.ownerIsRunning = ownerIsRunning
        self.submit = submit
        _draft = State(initialValue: AppleMessageEditDraft(
            sourceConversationID: conversationID?.uuidString,
            sourceMessageID: message.metadata["nola.canonicalMessageID"] ?? message.id.uuidString,
            expectedSourceRevision: sourceRevision,
            expectedMessageRevision: message.canonicalMessageRevision,
            text: message.content,
            mentions: message.expertMentions?.runs(in: message.content) ?? []
        ))
    }

    init(pending: AppleMessageEditSubmission, ownerIsRunning: Bool, submit: @escaping (AppleMessageEditSubmission) async throws -> Void) {
        self.ownerIsRunning = ownerIsRunning
        self.submit = submit
        _pending = State(initialValue: pending)
        _draft = State(initialValue: AppleMessageEditDraft(
            sourceConversationID: pending.sourceConversationID,
            sourceMessageID: pending.sourceMessageID,
            expectedSourceRevision: pending.expectedSourceRevision,
            expectedMessageRevision: pending.expectedMessageRevision,
            text: pending.text,
            mentions: pending.mentions ?? []
        ))
    }

    private var available: Bool { submit != nil && draft.hasSourceWitness }
    private var canCheck: Bool { pending != nil && !retryAvailable }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    Section {
                        AppleExpertResendEditor(draft: $draft, candidates: candidates)
                            .frame(minHeight: 180)
                            .disabled(submitting || pending != nil)
                            .scrollContentBackground(.hidden)
                            .padding(12)
                            .background(DesignTokens.backgroundColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                            .overlay {
                                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                                    .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                                    .allowsHitTesting(false)
                            }
                            .accessibilityLabel(String(localized: "chat.message.edit"))
                            .accessibilityIdentifier("chat.message.editor")
                    } footer: {
                        if pending == nil {
                            Text("chat.message.editPreservesOriginal")
                        } else {
                            Text("chat.message.editSavedForReview")
                        }
                    }
                    if ownerIsRunning && !canCheck { Section { Text("chat.message.editWait").foregroundStyle(.secondary) } }
                    if !available { Section { Text("chat.message.resendUnavailable").foregroundStyle(.secondary) } }
                    if let error { Section { Text(error).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled) } }
                }
                .listRowBackground(DesignTokens.surfaceColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface()
            .task(id: draft.sourceConversationID) {
                guard let owner = draft.sourceConversationID, let id = UUID(uuidString: owner),
                      (try? container.applicationRuntime.conversationSourceOwner(conversationID: id.uuidString)) == .local else { return }
                let service = IOSAgentRoomService(runtime: container.applicationRuntime)
                do {
                    let (directory, room) = try await Task.detached { (try service.directory(), try service.forConversation(owner)) }.value
                    guard !Task.isCancelled else { return }
                    candidates = directory.agents.filter { $0.availability == "active" }.compactMap { agent in
                        let member = room?.room.room.participants.first { $0.active && $0.agentID == agent.id }
                        if let member, member.agentRevision == nil { return nil }
                        return .init(
                            expert: .init(
                                agentID: agent.id,
                                agentRevision: member?.agentRevision ?? agent.revision,
                                participantID: member?.id,
                                contextConversationID: member?.contextConversationID
                            ),
                            name: member?.displayName ?? agent.name,
                            detail: agent.description
                        )
                    }
                } catch { self.error = error.localizedDescription }
            }
            .navigationTitle(L10n.edit)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(pending == nil ? L10n.cancel : L10n.close) { dismiss() }
                        .frame(minHeight: 44)
                        .accessibilityIdentifier("chat.message.editor.cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(canCheck ? String(localized: "chat.message.checkOriginalRequest") : String(localized: "chat.message.saveResend")) {
                        performAction()
                    }
                    .frame(minHeight: 44)
                    .disabled(submitting || (!canCheck && ownerIsRunning) || !available || !draft.hasSubmittableText)
                    .accessibilityIdentifier("chat.message.editor.save")
                }
            }
        }
    }

    private func performAction() {
        guard !submitting, let submit, let source = draft.sourceConversationID, let owner = UUID(uuidString: source),
              let revision = draft.expectedSourceRevision, let messageRevision = draft.expectedMessageRevision else { return }
        let store = IOSPendingMessageEdit(runtime: container.applicationRuntime, conversationID: owner)
        let input = pending ?? AppleMessageEditSubmission(
            operationID: draft.operationID,
            targetConversationID: draft.targetConversationID,
            createdAtMs: draft.createdAtMs,
            sourceConversationID: source,
            sourceMessageID: draft.sourceMessageID,
            expectedSourceRevision: revision,
            expectedMessageRevision: messageRevision,
            text: draft.text,
            mentions: draft.mentions
        )
        if canCheck {
            do {
                if try store.runtime.editReceipt(input) == .admitted {
                    try store.clear(input)
                    dismiss()
                } else {
                    retryAvailable = true
                    error = nil
                }
            } catch { self.error = error.localizedDescription }
            return
        }
        guard !ownerIsRunning else { return }
        do { try store.retain(input) }
        catch { self.error = error.localizedDescription; return }
        pending = input
        retryAvailable = false
        submitting = true
        error = nil
        Task { @MainActor in
            defer { submitting = false }
            do {
                try await submit(input)
                try store.clear(input)
                dismiss()
            } catch {
                self.error = error.localizedDescription
                if case IOSApplicationRuntimeError.outcomePending = error { return }
                do {
                    if try store.runtime.editReceipt(input) == .absent {
                        try store.clear(input)
                        pending = nil
                    }
                } catch { self.error = error.localizedDescription }
            }
        }
    }
}

/// Rewinding can remove the originating bubble before admission. Recovery belongs to its conversation.
struct IOSPendingEditAction: View {
    @EnvironmentObject private var container: ServiceContainer
    let owner: UUID?
    let ownerIsRunning: Bool
    @State private var pending: AppleMessageEditSubmission?
    @State private var error: String?
    @State private var showing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let pending, UUID(uuidString: pending.sourceConversationID) == owner {
                Button("chat.message.pendingEdit") { showing = true }
                    .frame(minHeight: 44)
                    .accessibilityIdentifier("chat.message.pendingEdit")
                    .sheet(isPresented: $showing) {
                        IOSMessageEditSheet(pending: pending, ownerIsRunning: ownerIsRunning) { input in
                            _ = try await container.chatManager.sendEditedMessage(input)
                        }
                    }
            }
            if let error { Text(error).font(.footnote).foregroundStyle(.secondary) }
        }
        .onChange(of: owner, initial: true) { _, _ in showing = false; reload() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaPendingMessageEditChanged)) { event in
            if let changed = event.object as? UUID, changed == owner { reload() }
        }
    }

    private func reload() {
        pending = nil
        error = nil
        guard let owner else { return }
        do { pending = try IOSPendingMessageEdit(runtime: container.applicationRuntime, conversationID: owner).load() }
        catch { self.error = error.localizedDescription }
    }
}
#endif

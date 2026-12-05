// SPDX-License-Identifier: Apache-2.0
import SwiftUI

struct MacMessageEditSession: Identifiable {
    let draft: AppleMessageEditDraft
    var id: UUID { draft.operationID }
}

struct MacMessageEditAction {
    var sourceAllowsEditing = true
    let enabled: Bool
    let open: (String, MacChatMessage) -> Void
}
private struct MacMessageEditActionKey: EnvironmentKey {
    static let defaultValue = MacMessageEditAction(enabled: false, open: { _, _ in })
}

struct MacMessageRegenerateAction {
    var sourceAllowsRegenerating = true
    let latestAssistantMessageID: UUID?
    let enabled: Bool
    let regenerate: (String, MacChatMessage) -> Void
}
private struct MacMessageRegenerateActionKey: EnvironmentKey {
    static let defaultValue = MacMessageRegenerateAction(latestAssistantMessageID: nil, enabled: false, regenerate: { _, _ in })
}

struct MacMessageQuoteAction {
    let enabled: Bool
    let quote: (String, MacChatMessage) -> Void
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
        !submitting && draft.hasSourceWitness && !draft.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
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
            if let error { Text(error).font(.callout).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
                .accessibilityIdentifier("mac-message-edit-error") }
            HStack {
                Button("Cancel", action: cancel).buttonStyle(MacActionButtonStyle()).keyboardShortcut(.cancelAction).disabled(submitting)
                    .accessibilityIdentifier("mac-message-edit-cancel")
                Spacer()
                if submitting { ProgressView().controlSize(.small) }
                Button("Save and resend", action: performSubmit)
                    .buttonStyle(.nolaProminent)
                    .keyboardShortcut(.return, modifiers: .command)
                    .disabled(!canSubmit)
                    .accessibilityIdentifier("mac-message-edit-submit")
            }
        }.padding(24).frame(minWidth: 620, idealWidth: 640, minHeight: 460, idealHeight: 520)
            .background(MacDesignColor.canvas)
            .interactiveDismissDisabled(submitting)
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// How Nola answers in every chat.
struct IOSAnsweringSection: View {
    @StateObject private var model: AppleAnsweringPresentation
    @Environment(\.locale) private var locale

    init(core: IOSApplicationRuntime) { _model = StateObject(wrappedValue: AppleAnsweringPresentation(core)) }

    var body: some View {
        let words = AppleAnsweringText(locale)
        IOSHubSectionHeader(title: words("title")).padding(.bottom, -10)
        NolaSettingsCard {
            VStack(alignment: .leading, spacing: 6) {
                Text(words("style")).font(.body.weight(.medium))
                NolaMenuField(
                    title: words("style"),
                    selection: Binding(get: { model.answering?.style ?? "" }, set: { model.choose($0) }),
                    choices: (model.answering?.styles ?? []).map { .init(id: $0.id, title: $0.name) }
                )
                .accessibilityIdentifier("settings.replyStyle")
            }
            .padding(.horizontal, 14).padding(.vertical, 12)
            NolaDivider(leading: 14)
            NavigationLink { IOSInstructionsEditor(model: model) } label: {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: DesignTokens.spacing_xs) {
                        Text(words("instructions")).font(.body.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                        Text(verbatim: written ?? words("none")).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(2).multilineTextAlignment(.leading)
                    }
                    Spacer(minLength: 8)
                    Image("nola-chevron").renderingMode(.template).resizable().scaledToFit().frame(width: 13, height: 13)
                        .foregroundStyle(.secondary).accessibilityHidden(true)
                }
                .padding(.horizontal, 14).padding(.vertical, 10).frame(maxWidth: .infinity, minHeight: 58).contentShape(Rectangle())
            }
            .buttonStyle(NolaPressableButtonStyle())
            .accessibilityIdentifier("settings.instructions")
        }
        .disabled(model.answering == nil)
        .task { model.load() }
        .onCoreChange([.settings]) { model.load() }
        if model.failed {
            HStack(spacing: 12) {
                (model.answering == nil ? Text("settings.preference.read_failed") : Text("settings.preference.save_failed")).font(.footnote).foregroundStyle(.secondary)
                Button("common.retry") { model.load() }.font(.footnote.weight(.medium))
            }
            .padding(.horizontal, 4)
        }
    }

    private var written: String? { (model.answering?.instructions).flatMap { $0.isEmpty ? nil : $0 } }
}

private struct IOSInstructionsEditor: View {
    @ObservedObject var model: AppleAnsweringPresentation
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale
    @State private var text: String
    @State private var saving = false
    @State private var failed = false
    @State private var asksToDiscard = false
    @FocusState private var writing: Bool

    init(model: AppleAnsweringPresentation) {
        self.model = model
        _text = State(initialValue: model.answering?.instructions ?? "")
    }

    private var edited: Bool { text.trimmingCharacters(in: .whitespacesAndNewlines) != model.answering?.instructions ?? "" }

    var body: some View {
        let words = AppleAnsweringText(locale)
        Form {
            Section {
                TextEditor(text: $text).font(.body).frame(minHeight: 200).focused($writing)
                    .accessibilityLabel(words("instructions")).accessibilityIdentifier("settings.instructions.text")
            } footer: {
                VStack(alignment: .leading, spacing: 8) {
                    Text(words("instructionsHint"))
                    if failed { Text("settings.preference.save_failed").foregroundStyle(DesignTokens.dangerColor) }
                }
            }
            .listRowBackground(DesignTokens.surfaceColor)
        }
        .nolaGroupedSurface()
        .disabled(saving)
        .navigationTitle(words("instructions")).navigationBarTitleDisplayMode(.inline)
        .navigationBarBackButtonHidden(edited || saving)
        .toolbar {
            if edited || saving {
                ToolbarItem(placement: .cancellationAction) {
                    Button { asksToDiscard = true } label: { Image(systemName: "chevron.backward").accessibilityLabel(L10n.back) }.disabled(saving)
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.commonSave) {
                    saving = true; failed = false
                    Task {
                        if await model.write(text) { dismiss() } else { failed = true }
                        saving = false
                    }
                }
                .disabled(!edited || saving).accessibilityIdentifier("settings.instructions.save")
            }
        }
        .alert("common.discard_changes", isPresented: $asksToDiscard) {
            Button("common.discard", role: .destructive) { dismiss() }
            Button("model.setup.keep_editing", role: .cancel) {}
        }
        .task { if text.isEmpty { writing = true } }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// How Nola answers in every chat.
struct MacAnsweringSection: View {
    @StateObject private var model = AppleAnsweringPresentation(MacApplicationPort.shared)
    @Environment(\.locale) private var locale
    @State private var text = ""
    @State private var saving: Task<Void, Never>?
    /// Typed here and not yet in Core.
    @State private var edited = false

    var body: some View {
        let words = AppleAnsweringText(locale)
        Section(words("title")) {
            Picker(words("style"), selection: Binding(get: { model.answering?.style ?? "" }, set: { model.choose($0) })) {
                ForEach(model.answering?.styles ?? []) { Text(verbatim: $0.name).tag($0.id) }
            }
            .accessibilityIdentifier("settings.replyStyle")
            VStack(alignment: .leading, spacing: 7) {
                Text(words("instructions")).font(.callout.weight(.medium))
                MacInspectorDocumentEditor(
                    text: Binding(get: { text }, set: { value in
                        guard value != text else { return }
                        text = value; edited = true
                        save(after: .seconds(1))
                    }),
                    placeholder: words("none"), minHeight: 120, fontSize: 13,
                    onFocusChange: { focused in if !focused { save() } }
                )
                .accessibilityLabel(words("instructions"))
                .accessibilityIdentifier("settings.instructions.text")
                Text(words("instructionsHint")).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if model.failed {
                HStack(spacing: 10) {
                    (model.answering == nil ? Text(String(localized: "settings.preference.read_failed")) : Text(String(localized: "settings.preference.save_failed")))
                        .font(.caption).foregroundStyle(.secondary)
                    Button(String(localized: "common.retry")) { if edited { save() } else { model.load() } }.controlSize(.small)
                }
            }
        }
        .disabled(model.answering == nil)
        .task { model.load() }
        .onCoreChange([.settings]) { model.load() }
        .onChange(of: model.answering?.instructions) { _, saved in if !edited, let saved { text = saved } }
        .onDisappear { save() }
    }

    private func save(after pause: Duration = .zero) {
        saving?.cancel()
        guard edited else { return }
        saving = Task {
            if pause > .zero { try? await Task.sleep(for: pause) }
            guard !Task.isCancelled else { return }
            let written = text
            if await model.write(written), text == written { edited = false }
        }
    }
}

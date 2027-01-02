// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

/// Finds a message of this chat, also one that is not loaded here.
struct ChatSearchSheet: View {
    let search: @Sendable (String) async throws -> [AppleChatSearchHit]
    let open: (AppleChatSearchHit) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var query = ""
    /// The results stay until the next ones are there, so that the list does not blink while typing.
    @State private var found: Result<[AppleChatSearchHit], Error>?

    private var words: String { query.trimmingCharacters(in: .whitespacesAndNewlines) }

    var body: some View {
        NavigationStack {
            List {
                if case .success(let hits) = found {
                    ForEach(hits) { hit in
                        Button { open(hit) } label: {
                            VStack(alignment: .leading, spacing: 3) {
                                Text(verbatim: hit.name).font(.caption.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
                                Text(marked(hit.snippet)).font(.subheadline).foregroundStyle(DesignTokens.contentColor).lineLimit(3)
                            }
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .listRowBackground(DesignTokens.surfaceColor).listRowSeparatorTint(DesignTokens.borderColor)
                    }
                }
            }
            .accessibilityIdentifier("chat.search.results")
            .nolaGroupedSurface()
            .overlay { nothing }
            .searchable(text: $query, placement: .navigationBarDrawer(displayMode: .always), prompt: Text("chat.search.title"))
            .navigationTitle(Text("chat.search.title")).navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { dismiss() } } }
            .task(id: words) {
                guard !words.isEmpty else { found = nil; return }
                try? await Task.sleep(for: .milliseconds(150))
                guard !Task.isCancelled else { return }
                let answer: Result<[AppleChatSearchHit], Error>
                do { answer = .success(try await search(words)) } catch { answer = .failure(error) }
                if !Task.isCancelled { found = answer }
            }
        }
    }

    @ViewBuilder private var nothing: some View {
        switch found {
        case .success(let hits) where hits.isEmpty: ContentUnavailableView.search(text: words)
        case .failure(let error): ContentUnavailableView(error.localizedDescription, systemImage: "exclamationmark.triangle")
        default: EmptyView()
        }
    }

    private func marked(_ snippet: String) -> AttributedString {
        var text = AttributedString(snippet)
        for word in words.split(whereSeparator: \.isWhitespace) {
            var from = text.startIndex
            while let range = text[from...].range(of: word, options: [.caseInsensitive, .diacriticInsensitive]) {
                text[range].inlinePresentationIntent = .stronglyEmphasized
                from = range.upperBound
            }
        }
        return text
    }
}

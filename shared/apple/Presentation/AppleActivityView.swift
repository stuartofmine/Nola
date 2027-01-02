// SPDX-License-Identifier: AGPL-3.0-only
// Platform adapters supply only Core reads and the existing conversation route.
import SwiftUI
import Observation

/// Read ownership is independent of the title/status fields that may change while a detail page stays open.
nonisolated struct AppleActivityReadOwner: Equatable, Sendable {
    let conversation: String; let run: String; let assistant: String
    init(_ entry: AppleActivityEntry) {
        conversation = entry.conversation_id; run = entry.run_id; assistant = entry.assistant_message_id
    }
}

@MainActor @Observable
final class AppleActivityDetailReader {
    private var owner: AppleActivityReadOwner?
    private var generation: UInt64 = 0
    private var result: AppleActivityDetail?
    private var failure: String?
    private var pending = false
    func value(for entry: AppleActivityEntry) -> AppleActivityDetail? { owner == AppleActivityReadOwner(entry) ? result : nil }
    func error(for entry: AppleActivityEntry) -> String? { owner == AppleActivityReadOwner(entry) ? failure : nil }
    func isLoading(_ entry: AppleActivityEntry) -> Bool { owner != AppleActivityReadOwner(entry) || pending }
    func load(_ entry: AppleActivityEntry, using fetch: @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?) async {
        let target = AppleActivityReadOwner(entry)
        generation &+= 1
        let ticket = generation
        if owner != target { result = nil }
        owner = target; pending = true; failure = nil
        defer { if generation == ticket { pending = false } }
        do {
            let value = try await fetch(entry)
            try Task.checkCancellation()
            guard generation == ticket else { return }
            guard value.map({ AppleActivityReadOwner($0.entry) == target }) ?? true else { failure = String(localized: "activity.unavailable"); return }
            result = value
        } catch is CancellationError {}
        catch { if generation == ticket { failure = error.localizedDescription } }
    }
}

/// The rows of one list of activity and how reading them goes, the same on Mac and iPhone.
@MainActor @Observable
final class AppleActivityFeed {
    typealias Fetch = @Sendable (AppleActivityQuery) throws -> AppleActivityPage
    private(set) var query: AppleActivityQuery?
    /// Nothing until Core has answered.
    private(set) var page: AppleActivityPage?
    private(set) var reading = false
    private(set) var readingMore = false
    private(set) var failure: String?
    @ObservationIgnored private var seen: [AppleActivityQuery: AppleActivityPage] = [:]
    @ObservationIgnored private var ticket = 0

    var entries: [AppleActivityEntry] { page?.entries ?? [] }
    var hasMore: Bool { page?.next_cursor != nil }
    func section(_ name: String) -> [AppleActivityEntry] { entries.filter { $0.section == name } }

    /// Shows the last answer at once and asks Core again.
    func open(_ query: AppleActivityQuery, using fetch: @escaping Fetch) async {
        if query != self.query { self.query = query; page = seen[query]; failure = nil }
        await read(query, using: fetch) { $0 }
    }

    /// Something changed in Core. A reader who paged further keeps their list.
    func refresh(force: Bool = false, using fetch: @escaping Fetch) async {
        guard let query, force || entries.count <= query.limit else { return }
        await read(query, using: fetch) { $0 }
    }

    func more(using fetch: @escaping Fetch) async {
        guard !reading, var next = query, let shown = page, let cursor = shown.next_cursor else { return }
        next.cursor = cursor
        let known = Set(shown.entries.map(\.id))
        readingMore = true
        defer { readingMore = false }
        await read(next, using: fetch) { answer in
            AppleActivityPage(entries: shown.entries + answer.entries.filter { !known.contains($0.id) }, next_cursor: answer.next_cursor)
        }
    }

    private func read(_ request: AppleActivityQuery, using fetch: @escaping Fetch, join: (AppleActivityPage) -> AppleActivityPage) async {
        ticket &+= 1
        let mine = ticket
        reading = true
        defer { if mine == ticket { reading = false } }
        do {
            let answer = try await Task.detached { try fetch(request) }.value
            guard mine == ticket, !Task.isCancelled else { return }
            let joined = join(answer)
            page = joined
            failure = nil
            if seen.count > 8 { seen = [:] }
            if let query { seen[query] = joined }
        } catch is CancellationError {}
        catch { if mine == ticket { failure = error.localizedDescription } }
    }
}

private extension View {
    func activityCardSurface(colorScheme: ColorScheme) -> some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        return self
            .background {
                #if os(macOS)
                shape.fill(MacDesignColor.panel)
                #else
                shape.fill(DesignTokens.surfaceColor)
                #endif
            }
            #if os(macOS)
            .overlay {
                shape.strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.12 : 0.08), lineWidth: 1).allowsHitTesting(false)
            }
            #endif
    }
}

/// What an empty list says.
enum AppleActivityEmpty {
    case all, attention, background, search

    var title: LocalizedStringKey {
        switch self {
        case .all: "information.activity.empty"
        case .attention: "activity.emptyResponse"
        case .background: "activity.guide.background"
        case .search: "activity.guide.noMatches"
        }
    }

    var symbol: String {
        switch self {
        case .all: "clock.arrow.circlepath"
        case .attention: "checkmark.circle"
        case .background: "calendar"
        case .search: "magnifyingglass"
        }
    }
    var offersTasks: Bool { self == .all || self == .background }
}

/// The rows of one activity section, the same on Mac and iPhone.
struct AppleActivityRows: View {
    let entries: [AppleActivityEntry]
    let canOpenSource: (String) -> Bool
    let openSource: (String) -> Void
    let openDetail: (AppleActivityEntry) -> Void
    /// Does what Core offers. Without it only the conversation can be opened.
    let perform: ((AppleCoreAction) -> Void)?

    var body: some View {
        VStack(spacing: 0) {
            ForEach(entries) { entry in
                if entry.id != entries.first?.id { Divider().padding(.leading, AppleActivityRow.textInset) }
                AppleActivityRow(entry: entry, canOpenSource: canOpenSource(entry.conversation_id),
                    openSource: { openSource(entry.conversation_id) }, openDetail: { openDetail(entry) }, perform: perform)
            }
        }
    }
}

/// What it is, what it says, where and when it ran, and what Core offers to do.
private struct AppleActivityRow: View {
    static let textInset: CGFloat = 32
    let entry: AppleActivityEntry
    let canOpenSource: Bool
    let openSource: () -> Void
    let openDetail: () -> Void
    let perform: ((AppleCoreAction) -> Void)?
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    private var running: Bool { entry.section == "running" }
    private var opensConversation: Bool { canOpenSource && !entry.conversation_id.isEmpty }
    private var actions: [AppleCoreAction] {
        (entry.actions ?? []).filter { $0.id == "open_conversation" ? opensConversation : perform != nil }
    }
    private var dotColor: Color {
        if entry.wentWrong { return Color("NolaDanger") }
        if running { return Color("NolaSuccess") }
        return entry.section == "attention" ? Color("NolaWarning") : Color.primary.opacity(0.18)
    }
    private var origin: String {
        var facts = [entry.routingPillText, entry.branch].compactMap { $0 }.filter { !$0.isEmpty }
        if let count = entry.count, count > 1 { facts.append("×\(count)") }
        if !running { facts.append(appleRelativeTime(entry.date, locale: locale)) }
        return facts.joined(separator: " · ")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Button { if running && opensConversation { openSource() } else { openDetail() } } label: {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                            .font(.body.weight(.medium)).foregroundStyle(.primary).lineLimit(2)
                        if !entry.displaySummary.isEmpty {
                            Text(entry.displaySummary).font(.subheadline).foregroundStyle(.secondary).lineLimit(2)
                        }
                        HStack(spacing: 6) {
                            // "Now" moves on while the page stays open.
                            if !origin.isEmpty { TimelineView(.everyMinute) { _ in Text(origin).lineLimit(1) } }
                            if running { Text(entry.date, style: .timer).monospacedDigit() }
                        }
                        .font(.caption).foregroundStyle(.secondary)
                    }
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .overlay(alignment: .topLeading) {
                        Circle().fill(dotColor).frame(width: 7, height: 7).offset(x: -17, y: 7).accessibilityHidden(true)
                    }
                    Image(systemName: "chevron.forward").font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.tertiary).accessibilityHidden(true)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if running {
                ProgressView().progressViewStyle(.linear).tint(Color("AccentColor")).accessibilityHidden(true)
            } else if !actions.isEmpty {
                HStack(spacing: 8) { ForEach(actions) { actionButton($0) } }
            }
        }
        .padding(.leading, Self.textInset).padding(.trailing, 16).padding(.vertical, 13)
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("activity.run.\(entry.run_id)")
    }

    private func actionButton(_ action: AppleCoreAction) -> some View {
        #if os(macOS)
        let font = Font.caption, height: CGFloat = 26, inset: CGFloat = 12
        #else
        let font = Font.subheadline, height: CGFloat = 36, inset: CGFloat = 15
        #endif
        // One offer alone needs no emphasis: a list of filled buttons has none.
        let primary = action.style == "primary" && actions.count > 1
        let label = primary ? Color("NolaOnAccent") : action.style == "destructive" ? Color("NolaDanger") : Color.primary
        return Button { if action.id == "open_conversation" { openSource() } else { perform?(action) } } label: {
            Text(action.label).font(font.weight(primary ? .semibold : .medium)).foregroundStyle(label).lineLimit(1)
                .padding(.horizontal, inset).frame(minHeight: height)
                .background(primary ? Color("AccentColor") : Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.06), in: Capsule())
                .contentShape(Capsule())
        }
        .buttonStyle(.plain)
    }
}

struct AppleActivityDetailView: View {
    let entry: AppleActivityEntry
    let load: @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?
    let openSource: (String) -> Void
    var canOpenSource: (String) -> Bool = { _ in true }
    var embedded = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @State private var reader = AppleActivityDetailReader()
    @State private var showsTechnicalDetails = false
    var body: some View {
        if embedded { content } else { content.navigationTitle(Text("information.activity")) }
    }
    private func openSourceButton(id: String, titleKey: LocalizedStringKey) -> some View {
        Button { if !embedded { dismiss() }; openSource(id) } label: {
            Text(titleKey).font(.subheadline.weight(.semibold))
        }
        #if os(macOS)
        .buttonStyle(.nolaProminent)
        #else
        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
        #endif
    }
    private var content: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title).font(.title3.weight(.semibold))
                    HStack(spacing: 8) {
                        if let status = entry.status_text {
                            Text(status).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            Text("·").foregroundStyle(.secondary)
                        }
                        Text(entry.date, format: .dateTime.year().month().day().hour().minute()).font(.caption).foregroundStyle(.secondary).monospacedDigit()
                    }
                    if !entry.displaySummary.isEmpty {
                        Text(entry.displaySummary).font(.subheadline).foregroundStyle(.secondary).padding(.top, 2)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(16)
                .activityCardSurface(colorScheme: colorScheme)
                if reader.isLoading(entry) && reader.value(for: entry) == nil { ProgressView() }
                if let error = reader.error(for: entry) {
                    Text(error).foregroundStyle(.secondary)
                    Button("common.retry") { Task { await reader.load(entry, using: load) } }
                        #if os(macOS)
                        .buttonStyle(MacActionButtonStyle())
                        #endif
                        .disabled(reader.isLoading(entry))
                }
                if let value = reader.value(for: entry) {
                    if let result = value.result_text, !result.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("activity.result").font(.headline)
                            #if os(macOS)
                            MacMarkdownView(markdown: result, isStreaming: false, animatesAppends: false)
                            #else
                            ChatSmoothStreamingMarkdownView(content: result, isStreaming: false)
                            #endif
                        }
                        .textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading).padding(16)
                        .activityCardSurface(colorScheme: colorScheme)
                    }
                    if value.result_has_more { Text("activity.fullResultInSource").font(.caption).foregroundStyle(.secondary) }
                    if let explanation = value.explanation, !explanation.isEmpty { Text(explanation).foregroundStyle(.secondary).textSelection(.enabled) }
                    if let source = value.source_conversation_id, canOpenSource(source) {
                        openSourceButton(id: source, titleKey: LocalizedStringKey(value.review_in_source ? "activity.reviewSource" : "activity.openSource"))
                    } else if !entry.conversation_id.isEmpty && canOpenSource(entry.conversation_id) {
                        openSourceButton(id: entry.conversation_id, titleKey: "activity.openSource")
                    }
                    DisclosureGroup("activity.technicalDetails", isExpanded: $showsTechnicalDetails) {
                        VStack(alignment: .leading, spacing: 10) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text("activity.execution").font(.caption).foregroundStyle(.secondary)
                                Text(value.entry.status_text ?? value.entry.status).font(.subheadline)
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                Text("activity.executionHost").font(.caption).foregroundStyle(.secondary)
                                if let host = value.execution_host_id { Text(verbatim: host).font(.subheadline).textSelection(.enabled) }
                                else { Text("activity.hostUnknown").font(.subheadline).foregroundStyle(.secondary) }
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                Text("activity.contextScope").font(.caption).foregroundStyle(.secondary)
                                Text(LocalizedStringKey("activity.context." + value.context_scope)).font(.subheadline).foregroundStyle(.secondary)
                            }
                        }.padding(.top, 8)
                    }
                    .font(.subheadline.weight(.medium)).foregroundStyle(.secondary).padding(14)
                    .disclosureGroupStyle(AppleFullRowDisclosureStyle())
                    .activityCardSurface(colorScheme: colorScheme)
                } else if !reader.isLoading(entry) && reader.error(for: entry) == nil, !entry.conversation_id.isEmpty && canOpenSource(entry.conversation_id) {
                    openSourceButton(id: entry.conversation_id, titleKey: "activity.openSource")
                }
            }
            .frame(maxWidth: 760, alignment: .leading).padding(20).frame(maxWidth: .infinity, alignment: .leading)
        }
        #if os(macOS)
        .background(MacDesignColor.canvas)
        #else
        .background(DesignTokens.backgroundColor).navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            if !embedded {
                Button("common.close") { dismiss() }
                    #if os(macOS)
                    .buttonStyle(MacActionButtonStyle())
                    #endif
                    .keyboardShortcut(.cancelAction)
            }
        }
        .task(id: entry) { await reader.load(entry, using: load) }
    }
}

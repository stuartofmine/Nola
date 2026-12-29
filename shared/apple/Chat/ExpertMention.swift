// SPDX-License-Identifier: AGPL-3.0-only
// Shared Apple composer presentation. Selection carries IDs, never name-based routing.
import Foundation
import SwiftUI

nonisolated struct ExpertMentionQuery: Equatable, Sendable {
    let range: NSRange
    let query: String

    private static let tokenExpression = try! NSRegularExpression(pattern: "(?<![A-Za-z0-9._%+@-])@([^\\s@，。！？、；：]*)$")

    static func atEnd(of text: String) -> Self? {
        atCaret(in: text, selection: NSRange(location: text.utf16.count, length: 0))
    }

    static func atCaret(in text: String, selection: NSRange, mentions: [AppleDraftMention] = []) -> Self? {
        let value = text as NSString
        guard selection.length == 0, selection.location >= 0, selection.location <= value.length else { return nil }
        let prefix = value.substring(to: selection.location) as NSString
        // ASCII word characters immediately before @ belong to addresses or identifiers.
        guard let match = tokenExpression.firstMatch(
            in: prefix as String, range: NSRange(location: 0, length: prefix.length)),
              !mentions.contains(where: { NSIntersectionRange($0.range, match.range).length > 0 }) else { return nil }
        return Self(range: match.range, query: prefix.substring(with: match.range(at: 1)))
    }
    func removing(from text: String) -> String { (text as NSString).replacingCharacters(in: range, with: "") }
}

struct ExpertMentionCandidate: Identifiable {
    let id: String
    let name: String
    let detail: String

    static func ordered(_ candidates: [Self], members: Set<String>) -> [Self] {
        let repeated = Dictionary(grouping: candidates, by: { $0.name + "\n" + $0.detail })
        return candidates.sorted {
            if members.contains($0.id) != members.contains($1.id) { return members.contains($0.id) }
            let order = $0.name.localizedStandardCompare($1.name)
            return order == .orderedSame ? $0.id < $1.id : order == .orderedAscending
        }.map { candidate in
            guard let matches = repeated[candidate.name + "\n" + candidate.detail], matches.count > 1 else { return candidate }
            let distinguish = matches.map(\.id)
            var count = 4
            while count < candidate.id.count, distinguish.filter({ $0.suffix(count) == candidate.id.suffix(count) }).count > 1 { count += 1 }
            let detail = [candidate.detail, "#" + String(candidate.id.suffix(count))].filter { !$0.isEmpty }.joined(separator: " · ")
            return .init(id: candidate.id, name: candidate.name, detail: detail)
        }
    }
}

struct ExpertMentionPanel: View {
    let candidates: [ExpertMentionCandidate]
    let highlightedID: String?
    let error: String?
    let select: (String) -> Void
    var accessibilityTitle: LocalizedStringKey = "chat.mention.experts"
    var identifierPrefix = "chat.mention."
    var showsAvatar = true
    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.colorScheme) private var colorScheme
    @ScaledMetric(relativeTo: .body) private var rowHeight: CGFloat = 52
    @State private var hoveredID: String?

    private var surfaceFill: Color {
        #if os(iOS)
        DesignTokens.surfaceColor
        #else
        Color("NolaSurface")
        #endif
    }

    private var surfaceBorder: Color {
        #if os(iOS)
        DesignTokens.borderColor
        #else
        Color("NolaDivider")
        #endif
    }

    private var primaryInk: Color {
        colorScheme == .dark ? Color.white.opacity(0.92) : Color.black.opacity(0.88)
    }

    private var secondaryInk: Color {
        colorScheme == .dark ? Color.white.opacity(0.62) : Color.black.opacity(0.56)
    }

    private var maxPanelHeight: CGFloat {
        let cap: CGFloat = dynamicTypeSize.isAccessibilitySize ? 196 : 260
        return min(cap, CGFloat(max(1, candidates.count)) * rowHeight + 12)
    }

    var body: some View {
        ScrollViewReader { proxy in
            ScrollView {
                LazyVStack(spacing: 2) {
                    if let error { Text(error).font(.callout).foregroundStyle(Color("NolaDanger")).padding() }
                    else if candidates.isEmpty { Text("chat.mention.no_matches").font(.callout).foregroundStyle(secondaryInk).padding() }
                    ForEach(candidates) { candidate in
                        let isSelected = highlightedID == candidate.id
                        let isHovered = hoveredID == candidate.id
                        Button { select(candidate.id) } label: {
                            HStack(spacing: 12) {
                                if showsAvatar {
                                    Text(String(candidate.name.prefix(1)).uppercased())
                                        .font(.callout.weight(.semibold))
                                        .foregroundStyle(isSelected ? Color.accentColor : primaryInk)
                                        .frame(width: 30, height: 30)
                                        .background(
                                            isSelected
                                                ? Color.accentColor.opacity(colorScheme == .dark ? 0.24 : 0.14)
                                                : primaryInk.opacity(0.07),
                                            in: Circle()
                                        )
                                }
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(candidate.name).font(.body.weight(isSelected ? .medium : .regular)).foregroundStyle(primaryInk).lineLimit(1)
                                    if !candidate.detail.isEmpty {
                                        Text(candidate.detail).font(.caption).foregroundStyle(secondaryInk).lineLimit(1)
                                    }
                                }
                                Spacer(minLength: 8)
                            }
                            .padding(.horizontal, 12).frame(minHeight: 48)
                            .contentShape(Rectangle())
                            .background(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .fill(
                                        isSelected
                                            ? Color.accentColor.opacity(colorScheme == .dark ? 0.20 : 0.10)
                                            : (isHovered ? primaryInk.opacity(colorScheme == .dark ? 0.07 : 0.045) : .clear)
                                    )
                            )
                            .overlay(
                                RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    .stroke(isSelected ? Color.accentColor.opacity(colorScheme == .dark ? 0.42 : 0.28) : .clear, lineWidth: 1)
                            )
                        }
                        .buttonStyle(.plain)
                        .onHover { hovering in hoveredID = hovering ? candidate.id : (hoveredID == candidate.id ? nil : hoveredID) }
                        .accessibilityIdentifier(identifierPrefix + candidate.id)
                        .id(candidate.id)
                    }
                }.padding(6)
            }
            .frame(maxHeight: maxPanelHeight)
            .onChange(of: highlightedID) { _, id in if let id { proxy.scrollTo(id) } }
        }
        .background(surfaceFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(surfaceBorder, lineWidth: 1))
        .accessibilityLabel(Text(accessibilityTitle))
    }
}

struct AppleSlashCommandPanel: View {
    let commands: [ComposerCommand]
    let highlightedID: String?
    let select: (String) -> Void
    var accessibilityTitle: LocalizedStringKey = "composer.command.help"
    var identifierPrefix = "chat.command."

    @Environment(\.dynamicTypeSize) private var dynamicTypeSize
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @ScaledMetric(relativeTo: .body) private var rowHeight: CGFloat = 42
    @State private var hoveredID: String?

    private var surfaceFill: Color {
        #if os(iOS)
        DesignTokens.surfaceColor
        #else
        Color("NolaSurface")
        #endif
    }

    private var surfaceBorder: Color {
        #if os(iOS)
        DesignTokens.borderColor
        #else
        Color("NolaDivider")
        #endif
    }

    private var primaryInk: Color {
        colorScheme == .dark ? Color.white.opacity(0.93) : Color.black.opacity(0.90)
    }

    private var secondaryInk: Color {
        colorScheme == .dark ? Color.white.opacity(0.64) : Color.black.opacity(0.58)
    }

    private var subtleFill: Color {
        colorScheme == .dark ? Color.white.opacity(0.07) : Color.black.opacity(0.045)
    }

    private var maxListHeight: CGFloat {
        #if os(macOS)
        let cap: CGFloat = dynamicTypeSize.isAccessibilitySize ? 240 : 308
        #else
        let cap: CGFloat = dynamicTypeSize.isAccessibilitySize ? 200 : 244
        #endif
        return min(cap, CGFloat(max(1, commands.count)) * rowHeight + 12)
    }

    private static func symbol(for command: ComposerCommand) -> String {
        switch command {
        case .btw: return "bubble.left.and.text.bubble.right"
        case .help, .command: return "questionmark.circle"
        case .status: return "gauge.with.dots.needle.33percent"
        case .new, .clear: return "plus.bubble"
        case .compact: return "arrow.down.right.and.arrow.up.left"
        case .continue: return "arrow.forward.circle"
        case .history: return "clock.arrow.circlepath"
        case .config: return "slider.horizontal.3"
        case .search: return "magnifyingglass"
        case .model: return "cpu"
        case .thinking: return "brain.head.profile"
        case .allow, .permissions: return "shield.lefthalf.filled"
        case .plan: return "list.bullet.clipboard"
        case .stop: return "stop.circle"
        case .now: return "bolt.fill"
        case .guide: return "signpost.right"
        case .tasks, .jobs: return "checklist"
        case .experts, .agent: return "person.crop.circle"
        case .rooms: return "person.2"
        case .goal, .goals: return "target"
        case .resources: return "folder"
        case .sources: return "tray.full"
        case .mcp: return "point.3.connected.trianglepath.dotted"
        case .memory: return "brain"
        case .skills: return "puzzlepiece.extension"
        case .tools: return "wrench.and.screwdriver"
        case .diff: return "doc.text.magnifyingglass"
        case .checkpoints: return "flag.checkered"
        }
    }

    private static func argumentHint(for command: ComposerCommand, locale: Locale) -> String? {
        let copy = AppleContinuityText(locale)
        switch command {
        case .btw: return copy("slashArg.btw")
        case .search: return copy("slashArg.search")
        case .model: return copy("slashArg.model")
        case .allow: return copy("slashArg.allow")
        case .history: return "[1-50]"
        case .continue: return copy("slashArg.continue")
        case .thinking: return copy("slashArg.thinking")
        case .plan: return copy("slashArg.plan")
        case .now: return copy("slashArg.now")
        case .guide: return copy("slashArg.guide")
        case .agent: return copy("slashArg.agent")
        case .goal: return copy("slashArg.goal")
        case .memory: return copy("slashArg.memory")
        case .tools: return copy("slashArg.tools")
        case .diff: return copy("slashArg.diff")
        default: return nil
        }
    }

    var body: some View {
        let copy = AppleContinuityText(locale)
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Text(verbatim: "/")
                    .font(.system(size: 11, weight: .bold, design: .monospaced))
                    .foregroundStyle(Color.accentColor)
                    .frame(width: 20, height: 20)
                    .background(Color.accentColor.opacity(colorScheme == .dark ? 0.22 : 0.12), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                Text(copy("slashCommands"))
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(primaryInk)
                Spacer(minLength: 8)
                Text("\(commands.count)")
                    .font(.system(size: 11, weight: .medium).monospacedDigit())
                    .contentTransition(.numericText())
                    .foregroundStyle(secondaryInk)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 2)
                    .background(subtleFill, in: Capsule())
                    .animation(.easeOut(duration: 0.16), value: commands.count)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)

            Rectangle().fill(surfaceBorder).frame(height: 1)

            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(spacing: 2) {
                        ForEach(commands) { cmd in
                            let isSelected = highlightedID == cmd.rawValue
                            let isHovered = hoveredID == cmd.rawValue
                            let argHint = Self.argumentHint(for: cmd, locale: locale)
                            let actionText = cmd == .btw
                                ? copy("slashActionOpen")
                                : (cmd.acceptsArgument ? copy("slashActionTab") : copy("slashActionRun"))
                            Button { select(cmd.rawValue) } label: {
                                HStack(spacing: 9) {
                                    Image(systemName: Self.symbol(for: cmd))
                                        .font(.system(size: 12.5, weight: .medium))
                                        .foregroundStyle(isSelected ? Color.accentColor : secondaryInk)
                                        .frame(width: 26, height: 26)
                                        .background(
                                            isSelected
                                                ? Color.accentColor.opacity(colorScheme == .dark ? 0.24 : 0.14)
                                                : subtleFill,
                                            in: RoundedRectangle(cornerRadius: 7, style: .continuous)
                                        )
                                    Text(verbatim: "/" + cmd.rawValue)
                                        .font(.system(size: 13, weight: .semibold, design: .monospaced))
                                        .foregroundStyle(primaryInk)
                                        .lineLimit(1)
                                        .fixedSize(horizontal: true, vertical: false)
                                    if let argHint {
                                        Text(verbatim: argHint)
                                            .font(.system(size: 11, weight: .medium, design: .monospaced))
                                            .foregroundStyle(isSelected ? Color.accentColor : secondaryInk)
                                            .padding(.horizontal, 5)
                                            .padding(.vertical, 1.5)
                                            .background(
                                                isSelected
                                                    ? Color.accentColor.opacity(colorScheme == .dark ? 0.18 : 0.10)
                                                    : subtleFill,
                                                in: RoundedRectangle(cornerRadius: 5, style: .continuous)
                                            )
                                            .fixedSize(horizontal: true, vertical: false)
                                    }
                                    Text(cmd.title)
                                        .font(.system(size: 12.5))
                                        .foregroundStyle(isSelected ? primaryInk.opacity(0.86) : secondaryInk)
                                        .lineLimit(1)
                                        .truncationMode(.tail)
                                    Spacer(minLength: 8)
                                    if isSelected {
                                        Text(actionText)
                                            .font(.system(size: 10.5, weight: .medium))
                                            .foregroundStyle(Color.accentColor)
                                            .padding(.horizontal, 7)
                                            .padding(.vertical, 2.5)
                                            .background(
                                                Color.accentColor.opacity(colorScheme == .dark ? 0.20 : 0.11),
                                                in: RoundedRectangle(cornerRadius: 6, style: .continuous)
                                            )
                                            .fixedSize(horizontal: true, vertical: false)
                                            .transition(.opacity.combined(with: .scale(scale: 0.92)))
                                    }
                                }
                                .padding(.horizontal, 10)
                                .frame(minHeight: 38)
                                .contentShape(Rectangle())
                                .background(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .fill(
                                            isSelected
                                                ? Color.accentColor.opacity(colorScheme == .dark ? 0.19 : 0.10)
                                                : (isHovered ? subtleFill : .clear)
                                        )
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .stroke(isSelected ? Color.accentColor.opacity(colorScheme == .dark ? 0.36 : 0.24) : .clear, lineWidth: 1)
                                )
                            }
                            .buttonStyle(.plain)
                            .onHover { hovering in
                                withAnimation(.easeOut(duration: 0.12)) {
                                    hoveredID = hovering ? cmd.rawValue : (hoveredID == cmd.rawValue ? nil : hoveredID)
                                }
                            }
                            .accessibilityIdentifier(identifierPrefix + cmd.rawValue)
                            .id(cmd.rawValue)
                        }
                    }
                    .padding(6)
                    .animation(.easeOut(duration: 0.14), value: highlightedID)
                }
                .frame(maxHeight: maxListHeight)
                .onChange(of: highlightedID) { _, id in
                    if let id { withAnimation(.easeOut(duration: 0.12)) { proxy.scrollTo(id) } }
                }
            }

            #if os(macOS)
            Rectangle().fill(surfaceBorder).frame(height: 1)
            HStack(spacing: 6) {
                Text(copy("slashHint"))
                    .font(.system(size: 11))
                    .foregroundStyle(secondaryInk)
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 7)
            .background(subtleFill.opacity(0.6))
            #endif
        }
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .background(surfaceFill, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(surfaceBorder, lineWidth: 1))
        .accessibilityLabel(Text(accessibilityTitle))
    }
}

/// Native controls own IME and undo. These hooks publish completed editing operations with their original range.
struct AppleMentionEditor {
    var mentions: [AppleDraftMention] = []
    var caretRequest: Caret?
    var selectionChanged: (NSRange, Bool) -> Void = { _, _ in }
    var applyEdit: (String, NSRange, String) -> Bool = { _, _, _ in false }
    var restore: (String, [AppleDraftMention]) -> Void = { _, _ in }
    var pasted: (String) -> Void = { _ in }

    struct Caret: Equatable {
        let revision = UUID()
        let location: Int
        var before: Snapshot?
    }
    struct Snapshot: Equatable {
        let text: String
        let mentions: [AppleDraftMention]
        let caret: Int
    }

    func caretRange(_ range: NSRange, previous: NSRange?) -> NSRange {
        guard range.length == 0,
              let token = mentions.first(where: { $0.location < range.location && range.location < NSMaxRange($0.range) }) else { return range }
        let movingBack = previous.map { $0.location > range.location } ?? false
        return NSRange(location: movingBack ? token.location : NSMaxRange(token.range), length: 0)
    }
    func deletionRange(_ requested: NSRange, replacement: String) -> NSRange {
        guard replacement.isEmpty else { return requested }
        return mentions.reduce(requested) { range, mention in
            NSIntersectionRange(mention.range, range).length > 0 ? NSUnionRange(range, mention.range) : range
        }
    }
}

/// The platform undo manager replays text. Only a native undo/redo event may restore
/// its previous structured identities; identical text typed or pasted later stays plain.
@MainActor
final class AppleMentionUndoHistory {
    private struct Change {
        let before: String
        let after: String
        let removed: [AppleDraftMention]
        let inserted: [AppleDraftMention]
    }
    private var changes: [Change] = []

    func record(before: String, after: String, original: [AppleDraftMention], current: [AppleDraftMention]) {
        guard original != current else { return }
        changes.append(.init(before: before, after: after, removed: original, inserted: current))
        if changes.count > 24 { changes.removeFirst() }
    }

    func registerCompletion(_ manager: UndoManager?, before: AppleMentionEditor.Snapshot, after: AppleMentionEditor.Snapshot,
                            apply: @escaping (AppleMentionEditor.Snapshot, AppleMentionEditor.Snapshot) -> Bool) {
        manager?.registerUndo(withTarget: self) { [weak manager] history in
            guard apply(after, before) else { return }
            history.registerCompletion(manager, before: after, after: before, apply: apply)
        }
    }

    func restore(before: String, after: String, undo: UndoManager?, editor: AppleMentionEditor) -> Bool {
        if undo?.isUndoing == true, let change = changes.last(where: { $0.before == after && $0.after == before }) {
            editor.restore(after, change.removed)
            return true
        }
        if undo?.isRedoing == true, let change = changes.last(where: { $0.before == before && $0.after == after }) {
            editor.restore(after, change.inserted)
            return true
        }
        return false
    }
}

struct AppleMentionProfileActions {
    var description: (AppleMainExpertSelectionEntry) -> String? = { _ in nil }
    var history: ((AppleMainExpertSelectionEntry) -> Void)?
}
private struct AppleMentionProfileKey: EnvironmentKey {
    static let defaultValue = AppleMentionProfileActions()
}
extension EnvironmentValues {
    var expertMentionProfile: AppleMentionProfileActions {
        get { self[AppleMentionProfileKey.self] }
        set { self[AppleMentionProfileKey.self] = newValue }
    }
}

/// Links are generated exclusively from committed occurrence indexes and are resolved inside this view.
struct ExpertMentionText: View {
    let text: String
    let mentions: AppleExpertMentions?
    var mentionTint: Color = .accentColor
    var renderText: ((AttributedString) -> AnyView)? = nil
    @Environment(\.expertMentionProfile) private var profile
    @State private var detail: Int?
    var body: some View {
        if let mentions, mentions.runs(in: text) != nil {
            rendered(attributed(mentions)).tint(mentionTint)
                .environment(\.openURL, OpenURLAction { url in
                    guard url.scheme == "nola-mention", let key = url.host, let index = Int(key),
                          mentions.segments.indices.contains(index),
                          let id = mentions.segments[index].agentID,
                          mentions.selectedExperts?.contains(where: { $0.agentID == id }) == true else { return .discarded }
                    detail = index
                    return .handled
                })
                .popover(isPresented: Binding(get: { detail != nil }, set: { if !$0 { detail = nil } })) {
                    if let detail, mentions.segments.indices.contains(detail), let id = mentions.segments[detail].agentID,
                       let expert = mentions.selectedExperts?.first(where: { $0.agentID == id }) {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(verbatim: mentions.segments[detail].text).font(.headline)
                            if let description = profile.description(expert), !description.isEmpty {
                                Text(verbatim: description)
                                    .font(.callout)
                                    .foregroundStyle(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            if let open = profile.history, expert.contextConversationID != nil {
                                Button(String(localized: "View expert history")) { self.detail = nil; open(expert) }
                            }
                        }
                        .padding()
                        .frame(maxWidth: 320, alignment: .leading)
                        .presentationCompactAdaptation(.popover)
                    }
                }
        } else { rendered(AttributedString(text)) }
    }

    @ViewBuilder
    private func rendered(_ value: AttributedString) -> some View {
        if let renderText { renderText(value) } else { Text(value) }
    }

    private func attributed(_ mentions: AppleExpertMentions) -> AttributedString {
        var result = AttributedString()
        for (index, segment) in mentions.segments.enumerated() {
            var value = AttributedString(segment.text)
            if segment.agentID != nil {
                value.inlinePresentationIntent = .stronglyEmphasized
                value.link = URL(string: "nola-mention://"+String(index))
            }
            result.append(value)
        }
        return result
    }
}

struct AppleExpertEditCandidate: Identifiable {
    let expert: AppleMainExpertSelectionEntry
    let name: String
    let detail: String
    var id: String { expert.agentID }
}

/// Uses the same native editor, cursor events and completion semantics in the resend sheet.
struct AppleExpertResendEditor: View {
    @Binding var draft: AppleMessageEditDraft
    let candidates: [AppleExpertEditCandidate]
    var onSubmit: () -> Void = {}
    #if os(iOS)
    @State private var focus = false
    #else
    @FocusState private var focus: Bool
    #endif
    @State private var selection: NSRange?
    @State private var composing = false
    @State private var caret: AppleMentionEditor.Caret?
    @State private var dismissed: String?
    @State private var highlight: String?

    private var query: ExpertMentionQuery? {
        guard focus, !composing, dismissed != draft.text else { return nil }
        return .atCaret(in: draft.text, selection: selection ?? NSRange(location: draft.text.utf16.count, length: 0), mentions: draft.mentions)
    }
    private var visible: [AppleExpertEditCandidate] {
        guard let query else { return [] }
        return candidates.filter { query.query.isEmpty || $0.name.localizedCaseInsensitiveContains(query.query) || $0.detail.localizedCaseInsensitiveContains(query.query) }
    }

    private var hooks: AppleMentionEditor {
        .init(mentions: draft.mentions, caretRequest: caret, selectionChanged: { range, marked in
            selection = range; composing = marked
        }, applyEdit: { old, range, replacement in
            guard draft.text == old else { return false }
            draft.mentions = AppleDraftMention.replacing(draft.mentions, range: range, with: replacement)
            draft.text = (old as NSString).replacingCharacters(in: range, with: replacement)
            return true
        }, restore: { value, mentions in draft.text = value; draft.mentions = mentions }, pasted: { dismissed = $0 })
    }

    private var textBinding: Binding<String> {
        Binding(get: { draft.text }, set: { text in
            if text != draft.text { draft.text = text; draft.mentions = [] }
        })
    }

    var body: some View {
        VStack(alignment: .leading) {
            if query != nil {
                ExpertMentionPanel(candidates: visible.map { .init(id: $0.id, name: $0.name, detail: $0.detail) },
                    highlightedID: highlight ?? visible.first?.id, error: nil, select: insert)
            }
            #if os(macOS)
            MacComposerTextEditor(text: textBinding, conversationID: draft.sourceMessageID, focused: $focus,
                onPasteAttachments: { false }, onDropAttachments: { _ in false }, onSubmit: onSubmit, submitsReturn: false,
                mentionCommand: handle, mentionEditor: hooks, editorAccessibilityIdentifier: "mac-message-edit-text")
            #elseif os(iOS)
            ChatPasteAwareEditor(text: textBinding, isEditable: true, focus: $focus,
                onPasteFiles: { _ in }, onPasteFailure: { _ in }, minimumHeight: 180, mentionsVisible: query != nil,
                mentionCommand: handle, mentionEditor: hooks)
            #endif
        }
        .onChange(of: draft.text) { _, _ in highlight = nil; dismissed = nil }
    }

    private func insert(_ id: String) {
        guard let query, let candidate = visible.first(where: { $0.id == id }) else { return }
        let inserted = AppleDraftMention.insertion(text: draft.text, range: query.range, name: candidate.name,
            expert: candidate.expert, mentions: draft.mentions, sourceID: nil, epoch: nil)
        let previous = AppleMentionEditor.Snapshot(text: draft.text, mentions: draft.mentions, caret: NSMaxRange(query.range))
        draft.text = inserted.text
        draft.mentions = inserted.mentions
        caret = .init(location: inserted.caret, before: previous); selection = NSRange(location: inserted.caret, length: 0)
        focus = true
    }
    private func handle(_ command: String) -> Bool {
        guard query != nil else { return false }
        if command == "dismiss" { dismissed = draft.text; return true }
        guard !visible.isEmpty else { return command == "accept" }
        let index = visible.firstIndex { $0.id == highlight } ?? 0
        if command == "accept" { insert(visible[index].id) }
        else { highlight = visible[(index + (command == "up" ? -1 : 1) + visible.count) % visible.count].id }
        return true
    }
}

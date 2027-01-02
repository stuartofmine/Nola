// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Provides sidebar interaction styles, status, and conversation-row presentation.

import SwiftUI

struct MacSidebarNavigationButtonStyle: ButtonStyle {
    let isSelected: Bool
    var fillsRow = false

    func makeBody(configuration: Configuration) -> some View {
        MacSidebarNavigationButtonBody(
            label: configuration.label,
            isSelected: isSelected,
            fillsRow: fillsRow,
            isPressed: configuration.isPressed
        )
    }
}

struct MacSidebarNavigationButtonBody<Label: View>: View {
    let label: Label
    let isSelected: Bool
    @Environment(\.colorSchemeContrast) private var contrast
    let fillsRow: Bool
    let isPressed: Bool
    @State private var isHovering = false
    @Environment(\.isEnabled) private var isEnabled

    var body: some View {
        let shape = fillsRow ? AnyShape(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control, style: .continuous)) : AnyShape(Capsule(style: .continuous))
        let interaction = isPressed ? MacDesignColor.pressed : isHovering ? MacDesignColor.hover : Color.clear
        label
            .frame(minWidth: MacDesignTokens.Control.iconButton, minHeight: MacDesignTokens.Control.iconButton)
            .background(isEnabled && !isSelected ? interaction : .clear, in: shape)
            .background {
                if fillsRow {
                    Color.clear.macSelectionHighlight(isSelected: isSelected, useCapsule: false)
                } else {
                    Color.clear.macSelectionHighlight(isSelected: isSelected, useCapsule: true)
                }
            }
            .opacity(isEnabled ? 1 : 0.45)
            .contentShape(shape)
            .macButtonPointer()
            .onHover { isHovering = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovering = false } }
            .animation(MacDesignTokens.Motion.responsive, value: isSelected)
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: isHovering)
            .animation(.easeOut(duration: 0.10), value: isPressed)
    }
}

/// A place at the foot of the sidebar.
struct MacSidebarUtilityRow: View {
    let title: String
    let concept: NolaConcept
    var count = 0
    var isSelected = false
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 10) {
                Image(concept.asset).renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 15, height: 15).frame(width: 18)
                Text(verbatim: title).font(.system(size: 13.5, weight: isSelected ? .semibold : .medium)).lineLimit(1)
                Spacer(minLength: 4)
                MacSidebarCount(count, isSelected: isSelected)
            }
            .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
            .padding(.horizontal, 13)
            .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
            .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isSelected))
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// How many things behind a row are new.
struct MacSidebarCount: View {
    let count: Int
    let isSelected: Bool
    @Environment(\.colorScheme) private var colorScheme

    init(_ count: Int, isSelected: Bool) {
        self.count = count
        self.isSelected = isSelected
    }

    var body: some View {
        if count > 0 {
            Text(verbatim: count > 99 ? "99+" : "\(count)")
                .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                .foregroundStyle(isSelected ? MacDesignColor.brand : (colorScheme == .dark ? Color.white.opacity(0.85) : Color("NolaTextSecondary")))
                .padding(.horizontal, 6)
                .padding(.vertical, 1.5)
                .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
        }
    }
}

struct MacConversationRow: View {
    let conversation: MacConversation
    var isSelected: Bool = false
    let loadParticipantNames: (String) async throws -> [String]
    @Environment(\.colorScheme) private var colorScheme
    @State private var participantNames: [String] = []

    var body: some View {
        let displayTitle = conversation.displayTitle
        let botIdentity = conversation.botReplyIdentity
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .center, spacing: 6) {
                if conversation.isPinned {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 9.5, weight: .semibold))
                        .foregroundStyle(isSelected ? MacDesignColor.brand : .secondary)
                        .accessibilityHidden(true)
                }
                if let bot = botIdentity {
                    AppleBotAvatarBadge(bot: bot, size: 18)
                    if displayTitle != bot.name {
                        Text(verbatim: bot.name)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(isSelected ? MacDesignColor.brand : bot.color.accent(colorScheme))
                            .lineLimit(1)
                            .layoutPriority(1)
                        Text(verbatim: "·")
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.tertiary)
                    }
                }
                Text(displayTitle)
                    .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                    .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .help(displayTitle)
                Spacer(minLength: 6)
                Text(conversation.updatedAt, format: Calendar.current.isDateInToday(conversation.updatedAt)
                     ? .dateTime.hour().minute() : .dateTime.month().day())
                    .font(.system(size: 11).monospacedDigit())
                    .foregroundStyle(Color("NolaTextSecondary"))
                    .fixedSize()
                    .layoutPriority(1)
            }
            if let live = AppleLiveChats.shared[conversation.id] {
                AppleLiveLine(chat: live).font(.system(size: 12))
            } else if !conversation.preview.isEmpty && conversation.preview != displayTitle {
                Text(conversation.preview)
                    .font(.system(size: 12))
                    .foregroundStyle(Color("NolaTextSecondary"))
                    .lineLimit(1)
                    .truncationMode(.tail)
            }
            if !participantNames.isEmpty {
                Label(participantNames.joined(separator: " · "), systemImage: "person.2")
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .help(participantNames.joined(separator: " · "))
            }
        }
        .padding(.horizontal, 13)
        .padding(.vertical, 8)
        .frame(minHeight: 44)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
        .accessibilityLabel(displayTitle)
        .accessibilityValue([AppleLiveChats.shared[conversation.id]?.text ?? conversation.preview, participantNames.joined(separator: ", "),
                             conversation.updatedAt.formatted(date: .abbreviated, time: .shortened)]
            .filter { !$0.isEmpty }.joined(separator: ", "))
        .task(id: conversation.id) {
            // Lazy rows read canonical membership only; this never creates a room or starts a run.
            if let cached = MacSidebarParticipantCache.shared.cachedNames(for: conversation.id) {
                participantNames = cached
                return
            }
            do {
                let names = try await MacSidebarParticipantCache.shared.load(
                    conversationID: conversation.id,
                    fetcher: loadParticipantNames
                )
                guard !Task.isCancelled else { return }
                participantNames = names
            } catch {
                guard !Task.isCancelled else { return }
                participantNames = []
            }
        }
    }
}

@MainActor
private final class MacSidebarParticipantCache {
    static let shared = MacSidebarParticipantCache()

    private struct Entry {
        let names: [String]
        let expiresAt: Date
    }

    private var entries: [String: Entry] = [:]
    private var inFlight: [String: Task<[String], Error>] = [:]
    private let ttl: TimeInterval = 60

    func cachedNames(for conversationID: String, now: Date = Date()) -> [String]? {
        guard let entry = entries[conversationID], entry.expiresAt > now else {
            return nil
        }
        return entry.names
    }

    func load(
        conversationID: String,
        fetcher: @escaping (String) async throws -> [String]
    ) async throws -> [String] {
        if let cached = cachedNames(for: conversationID) {
            return cached
        }
        if let existing = inFlight[conversationID] {
            return try await existing.value
        }
        let task = Task<[String], Error> {
            try await fetcher(conversationID)
        }
        inFlight[conversationID] = task
        defer { inFlight.removeValue(forKey: conversationID) }
        let names = try await task.value
        if entries.count > 256 {
            let now = Date()
            entries = entries.filter { $0.value.expiresAt > now }
        }
        entries[conversationID] = Entry(names: names, expiresAt: Date().addingTimeInterval(ttl))
        return names
    }
}

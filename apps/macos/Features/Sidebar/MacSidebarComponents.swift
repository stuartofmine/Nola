// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Provides sidebar interaction styles, status, and conversation-row presentation.

import SwiftUI

struct MacSidebarNavigationButtonStyle: ButtonStyle {
    let isSelected: Bool

    func makeBody(configuration: Configuration) -> some View {
        MacSidebarNavigationButtonBody(
            label: configuration.label,
            isSelected: isSelected,
            isPressed: configuration.isPressed
        )
    }
}

struct MacSidebarNavigationButtonBody<Label: View>: View {
    let label: Label
    let isSelected: Bool
    let isPressed: Bool
    @State private var isHovering = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        label
            .frame(minWidth: MacDesignTokens.Control.iconButton, minHeight: MacDesignTokens.Control.iconButton)
            .background(
                isEnabled && !isSelected ? (isPressed ? MacDesignColor.pressed : isHovering ? MacDesignColor.hover : .clear) : .clear,
                in: Capsule(style: .continuous)
            )
            .macSelectionHighlight(isSelected: isSelected, useCapsule: true)
            .opacity(isEnabled ? 1 : 0.45)
            .contentShape(Capsule(style: .continuous))
            .onHover { isHovering = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovering = false } }
            .animation(reduceMotion ? nil : MacDesignTokens.Motion.responsive, value: isSelected)
            .animation(reduceMotion ? nil : .easeOut(duration: MacDesignTokens.Motion.hover), value: isHovering)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.10), value: isPressed)
    }
}

struct MacSidebarIconButtonStyle: ButtonStyle {
    var cornerRadius: CGFloat = 8

    func makeBody(configuration: Configuration) -> some View {
        MacSidebarIconButtonBody(
            label: configuration.label,
            isPressed: configuration.isPressed,
            cornerRadius: cornerRadius
        )
    }
}

struct MacSidebarIconButtonBody<Label: View>: View {
    let label: Label
    let isPressed: Bool
    let cornerRadius: CGFloat
    @State private var isHovering = false
    @Environment(\.isEnabled) private var isEnabled
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        label
            .frame(minWidth: MacDesignTokens.Control.iconButton, minHeight: MacDesignTokens.Control.iconButton)
            .foregroundStyle(isHovering ? Color.primary : Color.secondary)
            .background(
                isEnabled && isPressed ? MacDesignColor.pressed : isEnabled && isHovering ? MacDesignColor.hover : Color.clear,
                in: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
            )
            .overlay {
                RoundedRectangle(cornerRadius: cornerRadius, style: .continuous)
                    .stroke(Color.primary.opacity(isHovering ? 0.085 : 0), lineWidth: 0.5)
            }
            .contentShape(RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
            .onHover { isHovering = isEnabled && $0 }
            .onChange(of: isEnabled) { _, enabled in if !enabled { isHovering = false } }
            .opacity(isEnabled ? 1 : 0.45)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.16), value: isHovering)
            .animation(reduceMotion ? nil : .easeOut(duration: 0.09), value: isPressed)
    }
}

struct MacWorkspaceSettingsRow: View {
    let isSelected: Bool
    let action: () -> Void
    var body: some View {
        Button(action: action) {
            Label(String(localized: "Settings"), systemImage: "gearshape")
                .font(.system(size: 13.5, weight: isSelected ? .semibold : .medium))
                .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                .padding(.horizontal, 13)
                .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
                .contentShape(Capsule(style: .continuous))
        }
        .buttonStyle(MacSidebarNavigationButtonStyle(isSelected: isSelected))
        .accessibilityIdentifier("workspace.settings")
    }
}

struct MacConversationRow: View {
    let conversation: MacConversation
    var isSelected: Bool = false
    let loadParticipantNames: (String) async throws -> [String]
    @State private var participantNames: [String] = []

    var body: some View {
        let displayTitle = MacConversationTitlePolicy.displayTitle(conversation.title, conversationID: conversation.id)
        VStack(alignment: .leading, spacing: 4) {
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                if conversation.isPinned {
                    Image(systemName: "pin.fill")
                        .font(.system(size: 9.5, weight: .semibold))
                        .foregroundStyle(isSelected ? MacDesignColor.brand : .secondary)
                        .accessibilityHidden(true)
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
            if !conversation.preview.isEmpty && conversation.preview != conversation.title {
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
        .contentShape(Capsule(style: .continuous))
        .accessibilityElement(children: .combine)
        .accessibilityLabel(MacConversationTitlePolicy.displayTitle(
            conversation.title,
            conversationID: conversation.id
        ))
        .accessibilityValue([conversation.preview, participantNames.joined(separator: ", "),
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

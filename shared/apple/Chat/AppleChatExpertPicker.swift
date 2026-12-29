// SPDX-License-Identifier: AGPL-3.0-only
// Unified ordinary-chat Expert picker for macOS and iOS.

import SwiftUI

#if os(macOS)
typealias MacChatExpertPicker = AppleChatExpertPicker
#elseif os(iOS)
typealias IOSChatExpertPicker = AppleChatExpertPicker
#endif

struct AppleChatExpertPicker: View {
    let agents: [AppleAgentRoomService.Agent]
    #if os(iOS)
    var allowsManagement = true
    var remoteSource: ChatManager.ExpertRoomSource?
    var onManagementClosed: () -> Void = {}
    #endif
    @Binding var selection: Set<String>
    #if os(macOS)
    var manage: (() -> Void)? = nil
    var selected: ((MacPersistentAgent) -> Void)? = nil
    #elseif os(iOS)
    var onMention: ((IOSPersistentAgent) -> Void)? = nil
    var embeddedInNavigationStack: Bool = false
    @State private var showingManagement = false
    #endif
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage(AppleExpertAppearance.storageKey) private var appearanceData = Data()
    @State private var query = ""

    private var visibleAgents: [AppleAgentRoomService.Agent] {
        let needle = query.trimmingCharacters(in: .whitespacesAndNewlines)
        return agents.filter {
            $0.availability == "active"
                && (needle.isEmpty
                    || $0.name.localizedCaseInsensitiveContains(needle)
                    || $0.description.localizedCaseInsensitiveContains(needle))
        }
    }

    var body: some View {
        let content = VStack(alignment: .leading, spacing: 12) {
            header
            Text("chat.experts.description").font(.callout).foregroundStyle(.secondary)
            searchField
            agentList
            #if os(iOS)
            if allowsManagement { iosManageButton }
            #endif
        }
        .padding(16)

        #if os(macOS)
        content.background(MacDesignColor.canvas)
        #else
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            .presentationBackground(DesignTokens.backgroundColor)
            .navigationTitle("chat.experts.title")
            .navigationBarTitleDisplayMode(.inline)
            .sheet(isPresented: $showingManagement, onDismiss: onManagementClosed) {
                if let remoteSource { IOSHostExpertEditor(source: remoteSource) }
                else { IOSAgentRoomsView() }
            }
        #endif
    }

    @ViewBuilder
    private var header: some View {
        #if os(macOS)
        HStack {
            Text("chat.experts.title").font(.headline)
            Spacer()
            if let manage {
                Button(String(localized: "Expert Library", table: "ExpertLibrary"), action: manage)
                    .buttonStyle(MacActionButtonStyle())
                    .accessibilityIdentifier("mac-experts-manage")
            }
            Button("Done") { dismiss() }
                .buttonStyle(MacActionButtonStyle())
                .keyboardShortcut(.cancelAction)
        }
        #else
        if !embeddedInNavigationStack {
            HStack {
                Text("chat.experts.title").font(.headline)
                Spacer()
                Button(L10n.done) { dismiss() }.frame(minHeight: 44)
            }
        }
        #endif
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            #if os(macOS)
            Image(systemName: "magnifyingglass").font(.system(size: 12)).foregroundStyle(.secondary)
            #endif
            TextField("chat.experts.search", text: $query)
                .textFieldStyle(.plain)
                #if os(macOS)
                .font(.system(size: 13))
                #endif
            #if os(macOS)
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                        .frame(width: 28, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(String(localized: "Clear search"))
                .help(String(localized: "Clear search"))
            }
            #endif
        }
        .padding(.horizontal, 14)
        #if os(macOS)
        .frame(height: 36)
        .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
        .overlay(Capsule(style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
        #else
        .padding(.vertical, 10)
        .background(DesignTokens.surfaceColor, in: Capsule())
        .overlay { Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
        #endif
    }

    @ViewBuilder
    private var agentList: some View {
        if visibleAgents.isEmpty {
            #if os(macOS)
            Text(query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                 ? String(localized: "chat.experts.empty")
                 : String(localized: "No matching experts", table: "ExpertLibrary"))
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .center)
            #else
            Text("chat.experts.empty")
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                .padding(.top, 8)
            #endif
        } else {
            #if os(macOS)
            ScrollView {
                LazyVStack(spacing: 4) {
                    ForEach(visibleAgents, id: \.id) { agentRow($0) }
                }
                .padding(.vertical, 6)
            }
            #else
            List(visibleAgents, id: \.id) { agent in
                agentRow(agent).listRowBackground(DesignTokens.surfaceColor)
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            #endif
        }
    }

    private func agentRow(_ agent: AppleAgentRoomService.Agent) -> some View {
        let isSelected = selection.contains(agent.id)
        let tint = AppleExpertAppearance.selected(appearanceData, agentID: agent.id)
        return Button {
            #if os(macOS)
            if let selected { selected(agent); return }
            #else
            if let onMention { onMention(agent); return }
            #endif
            if selection.contains(agent.id) { selection.remove(agent.id) }
            else { selection.insert(agent.id) }
        } label: {
            HStack(spacing: 10) {
                #if os(macOS)
                AppleExpertAvatar(name: agent.displayName, size: 32, tint: tint)
                #else
                AppleExpertAvatar(name: agent.displayName, size: 32, tint: tint)
                #endif
                VStack(alignment: .leading, spacing: 3) {
                    Text(agent.displayName)
                        .font(.body.weight(.medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if !agent.description.isEmpty {
                        Text(agent.displayDescription)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                }
                Spacer(minLength: 6)
                Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 16))
                    .foregroundStyle(isSelected ? Color.accentColor : Color.secondary.opacity(0.45))
            }
            #if os(macOS)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .frame(minHeight: 50)
            .macSelectionHighlight(isSelected: isSelected)
            #else
            .frame(minHeight: 48)
            #endif
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        #if os(macOS)
        .accessibilityIdentifier("mac-expert-picker-" + agent.id)
        #else
        .accessibilityIdentifier("experts.select." + agent.id)
        #endif
        .accessibilityLabel(agent.displayName)
        .accessibilityValue(isSelected ? String(localized: "chat.experts.selected") : String(localized: "chat.experts.not_selected"))
    }

    #if os(iOS)
    @ViewBuilder
    private var iosManageButton: some View {
        let fg = colorScheme == .dark ? Color.white : Color(red: 17 / 255, green: 17 / 255, blue: 19 / 255)
        let label = Label("experts.manage", systemImage: "person.crop.circle.badge.gearshape")
            .font(.callout).foregroundStyle(fg)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
        if embeddedInNavigationStack && remoteSource == nil {
            NavigationLink {
                IOSAgentRoomsView(embeddedInNavigationStack: true).onDisappear { onManagementClosed() }
            } label: { label }
                .buttonStyle(.plain)
                .foregroundStyle(fg)
                .accessibilityIdentifier("experts.manage")
        } else {
            Button { showingManagement = true } label: { label }
                .buttonStyle(.plain)
                .foregroundStyle(fg)
                .accessibilityIdentifier("experts.manage")
        }
    }
    #endif
}

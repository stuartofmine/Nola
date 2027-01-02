// SPDX-License-Identifier: AGPL-3.0-only
import AppKit
import SwiftUI

extension Notification.Name {
    nonisolated static let nolaMacOpenWorkspacePeerTab = Notification.Name("nola.mac.openWorkspacePeerTab")
}

/// Both collaboration roles share a tab, but each is a complete navigation destination.
enum MacConnectionsSection: String, Identifiable, Sendable {
    case sharing
    case remoteHost
    case dispatchTasks = "workerPairing"
    case receiveTasks

    static let primarySections: [Self] = [.sharing, .remoteHost, .dispatchTasks]

    var id: String { rawValue }
    var primarySection: Self { self == .receiveTasks ? .dispatchTasks : self }

    var symbol: String {
        switch self {
        case .sharing: return "iphone.and.arrow.forward"
        case .remoteHost: return "laptopcomputer"
        case .dispatchTasks, .receiveTasks: return "point.3.connected.trianglepath.dotted"
        }
    }

    func title(locale: Locale) -> String {
        let relay = AppleRelayText(locale)
        switch self {
        case .sharing: return relay("connections.nav.sharing")
        case .remoteHost: return relay("connections.nav.remoteHost")
        case .dispatchTasks, .receiveTasks: return relay("connections.nav.workerPairing")
        }
    }

    func guide(locale: Locale) -> String {
        let relay = AppleRelayText(locale)
        switch self {
        case .sharing: return relay("connections.guide.sharing")
        case .remoteHost: return relay("connections.guide.remoteHost")
        case .dispatchTasks: return relay("connections.guide.sendWorker")
        case .receiveTasks: return relay("connections.remote.asWorkerGuide")
        }
    }
}

/// Keep the selection alive when the connections view leaves the workspace hierarchy.
@MainActor @Observable
final class MacConnectionsNavigation {
    var section: MacConnectionsSection

    init(_ section: MacConnectionsSection = .sharing) {
        self.section = section
    }
}

enum MacWorkspacePeerRequest: Sendable {
    case activity
    case connections(MacConnectionsSection)
    case deviceTasks
    case automationConversation(id: String, title: String)
    case task(MacTaskConversation)
}

/// Browser-style peer tabs that open at the main conversation level inside the existing main window.
/// Neither Activity, Connections, Cross-Device Tasks, nor Automation execution sessions spawn extra OS windows or pollute the sidebar.
enum MacWorkspacePeerTab: Identifiable, Hashable, Sendable {
    case activity
    case connections
    case deviceTasks
    case automationConversation(id: String, title: String)
    case task(MacTaskConversation)

    var id: String {
        switch self {
        case .activity: return "activity"
        case .connections: return "connections"
        case .deviceTasks: return "device-tasks"
        case .automationConversation(let cid, _): return "automation:\(cid)"
        case .task(let task): return "task:\(task.conversationID)"
        }
    }

    var testIdentifier: String {
        switch self {
        case .activity: return "activity"
        case .connections: return "connections"
        case .deviceTasks: return "device-tasks"
        case .automationConversation(let cid, _): return "automation.\(cid)"
        case .task(let task): return "task.\(task.conversationID)"
        }
    }

    var symbol: String {
        switch self {
        case .activity: return "waveform.path.ecg"
        case .connections: return "network"
        case .deviceTasks: return "point.3.connected.trianglepath.dotted"
        case .automationConversation: return "clock.arrow.circlepath"
        case .task: return "arrow.triangle.branch"
        }
    }

    func localizedTitle(locale: Locale) -> String {
        switch self {
        case .activity:
            return String(localized: "Activity")
        case .connections:
            return AppleRelayText(locale)("connections.tabTitle")
        case .deviceTasks:
            return AppleRelayText(locale)("connections.deviceTasksTabTitle")
        case .automationConversation(_, let title):
            let trimmed = title.trimmingCharacters(in: .whitespacesAndNewlines)
            return trimmed.isEmpty ? AppleRelayText(locale)("connections.automationTabFallback") : trimmed
        case .task(let task):
            return task.title.isEmpty ? String(localized: "Task") : task.title
        }
    }
}

/// Browser-style horizontal tab strip rendered in the main conversation top bar
/// whenever one or more peer tabs are open alongside the active conversation.
struct MacWorkspacePeerTabStrip<ConversationTitle: View>: View {
    let conversationTitle: String
    let botIdentity: AppleBotReplyIdentity?
    let openTabs: [MacWorkspacePeerTab]
    let activeTab: MacWorkspacePeerTab?
    let onSelectConversation: () -> Void
    let onSelectTab: (MacWorkspacePeerTab) -> Void
    let onCloseTab: (MacWorkspacePeerTab) -> Void
    @ViewBuilder let activeConversationControl: () -> ConversationTitle

    @Environment(\.locale) private var locale
    @Environment(\.colorScheme) private var colorScheme
    @State private var hoveredTabID: String?
    @State private var isConversationTabHovered = false
    @Namespace private var peerTabNamespace

    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }

    var body: some View {
        HStack(spacing: 6) {
            if activeTab != nil {
                Button(action: onSelectConversation) {
                    HStack(spacing: 4) {
                        Image(systemName: "chevron.backward")
                            .font(.system(size: 11, weight: .semibold))
                        Text(workerLabel("backToConversation"))
                            .font(.system(size: 13.5, weight: .medium))
                            .lineLimit(1)
                    }
                    .foregroundStyle(.primary)
                    .padding(.horizontal, 11)
                    .padding(.vertical, 6)
                    .macGlassSurface(in: Capsule(style: .continuous), strong: false, showShadow: false, interactive: true)
                    .contentShape(Capsule(style: .continuous))
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("workspace.tab.backToChat")
                .help(workerLabel("backToConversation"))
            }

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 5) {
                    if activeTab == nil {
                        activeConversationControl()
                            .accessibilityIdentifier("workspace.tab.conversation")
                    } else {
                        Button(action: onSelectConversation) {
                            HStack(spacing: 6) {
                                if let botIdentity {
                                    AppleBotAvatarBadge(bot: botIdentity, size: 16)
                                }
                                Text(conversationTitle)
                                    .font(.system(size: 13.5, weight: .medium))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                            .frame(maxWidth: 200, alignment: .leading)
                            .padding(.horizontal, 12)
                            .padding(.vertical, 6)
                            .background(
                                Capsule(style: .continuous)
                                    .fill(isConversationTabHovered ? Color.primary.opacity(0.08) : Color.primary.opacity(0.04))
                            )
                            .contentShape(Capsule(style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .onHover { isConversationTabHovered = $0 }
                        .accessibilityIdentifier("workspace.tab.conversation")
                        .help(conversationTitle)
                    }

                    ForEach(openTabs) { tab in
                        peerTabPill(tab)
                    }
                }
                .padding(.vertical, 2)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .animation(.spring(response: 0.28, dampingFraction: 0.84), value: activeTab?.id)
        .animation(.spring(response: 0.26, dampingFraction: 0.86), value: openTabs.map(\.id))
    }

    private func peerTabPill(_ tab: MacWorkspacePeerTab) -> some View {
        let isActive = activeTab?.id == tab.id
        let isHovered = hoveredTabID == tab.id
        let title = tab.localizedTitle(locale: locale)

        return HStack(spacing: 4) {
            Button {
                onSelectTab(tab)
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: tab.symbol)
                        .font(.system(size: 12.5, weight: isActive ? .semibold : .medium))
                        .foregroundStyle(isActive ? MacDesignColor.brand : Color.secondary)
                    Text(title)
                        .font(.system(size: 13.5, weight: isActive ? .semibold : .medium))
                        .foregroundStyle(isActive ? Color.primary : Color.secondary)
                        .lineLimit(1)
                        .truncationMode(.tail)
                }
                .frame(maxWidth: 220, alignment: .leading)
                .padding(.leading, 11)
                .padding(.trailing, 4)
                .padding(.vertical, 6)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("workspace.tab.\(tab.testIdentifier)")
            .help(title)

            Button {
                onCloseTab(tab)
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 9.5, weight: .bold))
                    .foregroundStyle(isActive || isHovered ? Color.secondary : Color.secondary.opacity(0.65))
                    .frame(width: 20, height: 20)
                    .background(
                        Circle()
                            .fill(isHovered ? Color.primary.opacity(0.09) : Color.clear)
                    )
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .padding(.trailing, 5)
            .accessibilityLabel("\(workerLabel("closeTab")): \(title)")
            .accessibilityIdentifier("workspace.tab.close.\(tab.testIdentifier)")
            .help(workerLabel("closeTab"))
        }
        .background {
            if isActive {
                Capsule(style: .continuous)
                    .fill(colorScheme == .dark ? Color.white.opacity(0.14) : Color.white)
                    .overlay(
                        Capsule(style: .continuous)
                            .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.18 : 0.12), lineWidth: 0.75)
                    )
                    .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.28 : 0.06), radius: 3, y: 1)
                    .matchedGeometryEffect(id: "active-peer-tab-pill", in: peerTabNamespace)
            } else {
                Capsule(style: .continuous)
                    .fill(isHovered ? Color.primary.opacity(0.08) : Color.primary.opacity(0.04))
            }
        }
        .onHover { hoveredTabID = $0 ? tab.id : (hoveredTabID == tab.id ? nil : hoveredTabID) }
    }
}

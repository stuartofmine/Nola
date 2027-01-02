// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Shows what runs, what waits for the person, and what came of the rest.

import AppKit
import SwiftUI

struct MacActivityCenterView: View {
    private enum Tab: String, CaseIterable {
        case all, attention, background

        var title: String {
            switch self {
            case .all: String(localized: "activity.all")
            case .attention: String(localized: "activity.tab.attention")
            case .background: String(localized: "activity.tab.background")
            }
        }
        var empty: AppleActivityEmpty {
            switch self {
            case .all: .all
            case .attention: .attention
            case .background: .background
            }
        }
    }

    let navigationAction: (() -> Void)?
    /// Opened from the page of the tasks.
    let automationOnly: Bool
    /// Only the runs of this task.
    let task: MacAutomation?
    @Environment(\.openWindow) private var openWindow
    @Environment(\.locale) private var locale
    @Environment(\.macActivityApplicationClient) private var activityClient
    @State private var feed = AppleActivityFeed()
    @State private var tab: Tab
    @State private var search = ""
    @State private var selected: AppleActivityEntry?
    @State private var confirming: AppleCoreAction?
    @State private var actionErrorMessage: String?

    init(navigationAction: (() -> Void)? = nil, automationOnly: Bool = false, task: MacAutomation? = nil) {
        self.navigationAction = navigationAction
        self.automationOnly = automationOnly
        self.task = task
        _tab = State(initialValue: automationOnly && task == nil ? .background : .all)
    }

    private var title: LocalizedStringKey {
        guard let task else { return "Activity" }
        return "\(task.name)"
    }
    private var query: AppleActivityQuery {
        AppleActivityQuery(source: tab == .background ? "background" : nil, needs_response: tab == .attention,
            query: search.trimmingCharacters(in: .whitespacesAndNewlines), cursor: nil, limit: 40,
            automation_id: task?.id.uuidString.lowercased())
    }
    private var fetch: AppleActivityFeed.Fetch {
        let client = activityClient
        return { try client.listActivity($0) }
    }

    var body: some View {
        VStack(spacing: 0) {
            MacPageHeader(title, symbol: "waveform.path.ecg", navigationAction: navigationAction, navigationKind: .back,
                navigationLabel: automationOnly ? "Automations" : "Back") {
                if task != nil { Text("Run History", tableName: "AutomationCenter") }
            } actions: {
                if task == nil, AppleNotices.shared.unread > 0 {
                    Button(AppleNoticeText(locale)("readAll")) { Task { await AppleNotices.shared.readAll() } }
                        .buttonStyle(MacActionButtonStyle())
                        .accessibilityIdentifier("activity.readAll")
                }
            }
            if let actionErrorMessage {
                MacInlineNotice(title: String(localized: "Activity Could Not Be Updated"), message: actionErrorMessage, kind: .failure,
                    dismiss: { self.actionErrorMessage = nil })
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.vertical, MacDesignTokens.Spacing.sm)
                    .transition(.opacity.combined(with: .move(edge: .top)))
            }
            if let failure = feed.failure {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MacDesignColor.danger)
                    Text(failure).foregroundStyle(.secondary).lineLimit(2)
                    Spacer()
                    Button("common.retry") { Task { await feed.refresh(force: true, using: fetch) } }
                        .buttonStyle(MacActionButtonStyle()).disabled(feed.reading).accessibilityIdentifier("activity.retry")
                }
                .font(.callout).padding(12).macPanel()
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.bottom, MacDesignTokens.Spacing.sm)
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 20) {
                    if task == nil { controls }
                    section("activity.section.attention", feed.section("attention"))
                    section("activity.section.running", feed.section("running"))
                    section("activity.section.outcomes", feed.section("outcome"))
                    if feed.page != nil, feed.entries.isEmpty, feed.failure == nil { empty }
                    if feed.hasMore {
                        Button { Task { await feed.more(using: fetch) } } label: { Text("activity.loadMore").frame(maxWidth: .infinity) }
                            .buttonStyle(MacActionButtonStyle()).disabled(feed.reading).accessibilityIdentifier("activity.loadMore")
                    }
                }
                .padding(.horizontal, MacDesignTokens.Spacing.xxl).padding(.vertical, MacDesignTokens.Spacing.xl)
                .frame(maxWidth: MacDesignTokens.Layout.contentWidth).frame(maxWidth: .infinity)
            }
            .overlay {
                if feed.page == nil, feed.reading { ProgressView().controlSize(.small).accessibilityIdentifier("activity.loading") }
            }
        }
        .background(MacPageBackground())
        .onCoreChange([.activity, .automations, .goals, .notifications]) { Task { await feed.refresh(using: fetch) } }
        .task(id: query) {
            if !search.isEmpty, feed.query != nil { do { try await Task.sleep(for: .milliseconds(200)) } catch { return } }
            await feed.open(query, using: fetch)
        }
        .confirmsCoreAction($confirming, perform: perform)
        .sheet(item: $selected) { entry in
            NavigationStack {
                AppleActivityDetailView(entry: entry, load: { target in
                    let client = activityClient
                    return try await Task.detached { try client.activityDetail(target) }.value
                }, openSource: openConversation)
            }
            .frame(minWidth: 540, idealWidth: 640, minHeight: 420, idealHeight: 560)
        }
    }

    private var controls: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { searchField.frame(maxWidth: 360); tabs; Spacer(minLength: 0) }
            VStack(alignment: .leading, spacing: 10) { searchField; tabs }
        }
    }

    private var tabs: some View {
        MacSegmentedTabBar(options: Tab.allCases, selection: $tab) { option in
            let waiting = option == .attention ? feed.section("attention").count : 0
            return waiting > 0 ? "\(option.title) \(waiting.formatted())" : option.title
        }
        .accessibilityLabel(Text("activity.source"))
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.tertiary).accessibilityHidden(true)
            TextField("activity.search", text: $search).textFieldStyle(.plain).accessibilityIdentifier("activity.search")
            if !search.isEmpty {
                Button { search = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary) }
                    .buttonStyle(MacInlineIconButtonStyle(size: 22)).accessibilityLabel(Text("common.clear"))
            }
        }
        .padding(.horizontal, 14).frame(height: 36)
        .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
        .overlay { Capsule(style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1) }
    }

    @ViewBuilder
    private func section(_ title: LocalizedStringKey, _ entries: [AppleActivityEntry]) -> some View {
        if !entries.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(title).font(.system(size: 12, weight: .semibold)).foregroundStyle(.secondary)
                    .padding(.horizontal, 4).accessibilityAddTraits(.isHeader)
                AppleActivityRows(entries: entries, canOpenSource: { _ in true }, openSource: openConversation,
                    openDetail: { selected = $0 }, perform: { action in
                        if action.confirm != nil { confirming = action } else { perform(action) }
                    })
                    .macPanel()
            }
        }
    }

    private var empty: some View {
        let searching = !query.query.isEmpty
        let kind = searching ? AppleActivityEmpty.search : tab.empty
        return MacEmptyState(kind.title, description: kind == .all && task == nil ? "activity.guide.detail" : "", symbol: kind.symbol) {
            if task == nil, kind.offersTasks {
                Button("activity.guide.automations", action: openTasks).accessibilityIdentifier("activity.empty.automations")
            }
            if searching || tab != .all, task == nil {
                Button("activity.resetFilters") { tab = .all; search = "" }.accessibilityIdentifier("activity.resetFilters")
            }
        }
    }

    private func openTasks() {
        if automationOnly, let navigationAction { navigationAction() }
        else { MacMainChatNavigationHandoff.openSectionInMainWorkspace("automations", openWindow: openWindow) }
    }

    private func openConversation(_ id: String) {
        MacMainChatNavigationHandoff.openConversationInMainWorkspace(conversationID: id, openWindow: openWindow)
    }

    private func perform(_ action: AppleCoreAction) {
        guard let command = action.command else { return }
        let client = activityClient
        Task {
            do {
                let data = try JSONEncoder().encode(command)
                _ = try await Task.detached { try client.executeRawCommand(data) }.value
                actionErrorMessage = nil
                await feed.refresh(force: true, using: fetch)
            } catch { actionErrorMessage = error.localizedDescription }
        }
    }
}

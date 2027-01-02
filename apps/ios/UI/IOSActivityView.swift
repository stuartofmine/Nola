// SPDX-License-Identifier: AGPL-3.0-only
// What runs, what waits for the person, and what came of the rest.
import SwiftUI

private enum IOSActivityTab: String, CaseIterable {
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

/// Don't flash a glass badge over a fast Core read. The task belongs to
/// the badge, so removing it cancels the delay without delaying results.
private struct IOSActivityProgress: View {
    @State private var visible = false

    var body: some View {
        Color.clear
            .overlay {
                if visible {
                    ProgressView()
                        .padding(DesignTokens.spacing_sm)
                        .hubGlass(in: Capsule(), showShadow: true)
                        .accessibilityIdentifier("activity.loading")
                        .transition(.opacity)
                        .frame(maxHeight: .infinity, alignment: .bottom)
                        .padding(DesignTokens.spacing_md)
                }
            }
            .allowsHitTesting(false)
            .task {
                do { try await Task.sleep(for: .seconds(DesignTokens.motionBase)) } catch { return }
                withAnimation(DesignTokens.responsiveAnimation) { visible = true }
            }
    }
}

struct IOSActivityView: View {
    var isRootTab = false
    var workspacePage: Binding<IOSWorkspacePage>? = nil
    /// Only the runs of this task.
    var task: IOSScheduledTask? = nil
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.locale) private var locale
    @EnvironmentObject private var container: ServiceContainer
    @State private var feed = AppleActivityFeed()
    @State private var tab = IOSActivityTab.all
    @State private var selected: AppleActivityEntry?
    @State private var confirming: AppleCoreAction?
    @State private var actionError: String?
    @State private var sourceAfterDismiss: String?
    @State private var showsTasks = false

    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    private var title: String { task?.name ?? String(localized: "information.activity") }
    /// Nothing is read while the other page of this tab is in front.
    private var query: AppleActivityQuery? {
        guard workspacePage?.wrappedValue != .information else { return nil }
        return AppleActivityQuery(source: tab == .background ? "background" : nil, needs_response: tab == .attention, query: "",
            cursor: nil, limit: 40, automation_id: task?.id)
    }
    private var fetch: AppleActivityFeed.Fetch {
        let runtime = container.applicationRuntime
        return { try IOSWorkspaceReadFacts.activity(runtime: runtime, query: $0) }
    }

    var body: some View {
        let canvas = DesignTokens.backgroundColor
        VStack(spacing: 0) {
            if isRootTab && horizontalSizeClass != .compact {
                HStack(alignment: .center) {
                    if let workspacePage {
                        IOSWorkspacePageSwitcher(page: workspacePage)
                    } else {
                        IOSWorkspacePageHeading(title: title, titleRowHeight: 56).accessibilityIdentifier("activity.heading")
                    }
                    Spacer(minLength: 12)
                    pageActions
                }
                .padding(.horizontal, pageInset).padding(.vertical, 4)
            }
            if task == nil { tabs.padding(.horizontal, pageInset).padding(.top, 8).padding(.bottom, 10) }
            if let failure = feed.failure {
                notice(failure) {
                    Button("common.retry") { Task { await feed.refresh(force: true, using: fetch) } }
                        .font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                        .disabled(feed.reading).accessibilityIdentifier("activity.retry")
                }
            }
            if let actionError {
                notice(actionError) {
                    Button { self.actionError = nil } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(DesignTokens.secondaryContentColor)
                    }
                    .buttonStyle(.plain).accessibilityLabel(Text("common.close"))
                }
            }
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 18) {
                    section("activity.section.attention", feed.section("attention"))
                    section("activity.section.running", feed.section("running"))
                    section("activity.section.outcomes", feed.section("outcome"))
                    if feed.page != nil, feed.entries.isEmpty, feed.failure == nil { empty }
                    if feed.hasMore {
                        Button { Task { await feed.more(using: fetch) } } label: {
                            Text("activity.loadMore").font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                                .frame(maxWidth: .infinity, minHeight: 44)
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        .hubGlass(in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous), showShadow: false)
                        .disabled(feed.reading)
                        .accessibilityIdentifier("activity.loadMore")
                    }
                }
                .padding(.horizontal, pageInset)
                .padding(.top, task == nil ? 4 : 16)
                .padding(.bottom, DesignTokens.pageBottomInset)
                .frame(maxWidth: DesignTokens.pageMaxWidth)
                .frame(maxWidth: .infinity)
            }
            .modifier(IOSWorkspaceTopEdge())
            .refreshable { await feed.refresh(force: true, using: fetch) }
            .overlay(alignment: .bottom) {
                if (feed.reading && feed.page == nil) || feed.readingMore { IOSActivityProgress() }
            }
        }
        .background(canvas.ignoresSafeArea())
        .navigationTitle(isRootTab ? "" : title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(canvas, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            if isRootTab && horizontalSizeClass == .compact {
                IOSWorkspaceToolbarHeading(title: title, identifier: "activity.heading", workspacePage: workspacePage)
                if #available(iOS 26.0, *) {
                    ToolbarItem(placement: .topBarTrailing) { pageActions }.sharedBackgroundVisibility(.hidden)
                } else {
                    ToolbarItem(placement: .topBarTrailing) { pageActions }
                }
            }
        }
        .navigationDestination(isPresented: $showsTasks) {
            ScheduledActionsView()
        }
        .confirmsCoreAction($confirming, perform: perform)
        .sheet(item: $selected, onDismiss: {
            guard let id = sourceAfterDismiss else { return }
            sourceAfterDismiss = nil
            openConversation(id)
        }) { entry in
            let runtime = container.applicationRuntime
            NavigationStack {
                AppleActivityDetailView(
                    entry: entry,
                    load: { target in try await Task.detached { try IOSWorkspaceReadFacts.activityDetail(runtime: runtime, entry: target) }.value },
                    openSource: { sourceAfterDismiss = $0 },
                    canOpenSource: canOpenConversation
                )
            }
        }
        .task(id: query) { if let query { await feed.open(query, using: fetch) } }
        .onCoreChange([.activity, .automations, .goals, .notifications]) { Task { await feed.refresh(using: fetch) } }
    }

    private var tabs: some View {
        NolaSlidingTabs(
            items: IOSActivityTab.allCases, selected: tab, labelFont: .footnote,
            title: { option in
                let waiting = option == .attention ? feed.section("attention").count : 0
                return waiting > 0 ? "\(option.title) \(waiting.formatted())" : option.title
            },
            identifier: { "activity.source.\($0.rawValue)" },
            select: { tab = $0; NolaHaptics.selection() }
        )
    }

    private var pageActions: some View {
        HStack(spacing: 2) {
            if AppleNotices.shared.unread > 0 {
                pageAction("checkmark.circle", label: AppleNoticeText(locale)("readAll"), id: "activity.readAll") {
                    Task { await AppleNotices.shared.readAll() }
                }
            }
            pageAction("calendar", label: IOSWorkspaceDestination.plans.informationTitle, id: "activity.plans") { showsTasks = true }
        }
    }

    private func pageAction(_ symbol: String, label: String, id: String, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .medium))
                .foregroundStyle(DesignTokens.contentColor)
                .frame(width: 34, height: 34)
                .hubGlass(in: Circle(), showShadow: false)
                .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(Text(verbatim: label))
        .accessibilityIdentifier(id)
    }

    private func notice(_ text: String, @ViewBuilder action: () -> some View) -> some View {
        NolaProblemNotice(text: text, action: action).padding(.horizontal, pageInset).padding(.vertical, 4)
    }

    @ViewBuilder
    private func section(_ title: LocalizedStringKey, _ entries: [AppleActivityEntry]) -> some View {
        if !entries.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                Text(title).font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.secondaryContentColor)
                    .padding(.horizontal, 4).accessibilityAddTraits(.isHeader)
                AppleActivityRows(entries: entries, canOpenSource: canOpenConversation, openSource: openConversation,
                    openDetail: { selected = $0 }, perform: { action in
                        if action.confirm != nil { confirming = action } else { perform(action) }
                    })
                    .hubGlass(in: RoundedRectangle(cornerRadius: DesignTokens.radius_xl, style: .continuous))
            }
        }
    }

    private var empty: some View {
        let kind = tab.empty
        return NolaEmptyPage(icon: kind.symbol, title: kind.title, message: kind == .all && task == nil ? "activity.guide.detail" : "") {
            if task == nil, kind.offersTasks {
                Button("activity.guide.automations") { showsTasks = true }
                    .buttonStyle(NolaPrimaryButtonStyle()).accessibilityIdentifier("activity.empty.automations")
            }
            if tab != .all {
                Button("activity.resetFilters") { tab = .all }
                    .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                    .frame(minHeight: 44).accessibilityIdentifier("activity.resetFilters")
            }
        }
    }

    private func canOpenConversation(_ id: String) -> Bool {
        AppleActivityConversation.isAutomation(id) || UUID(uuidString: id) != nil
    }

    private func openConversation(_ id: String) {
        guard canOpenConversation(id) else { return }
        NotificationCenter.default.post(name: .nolaOpenChatTab, object: id)
    }

    private func perform(_ action: AppleCoreAction) {
        guard let command = action.command else { return }
        let runtime = container.applicationRuntime
        actionError = nil
        Task {
            do {
                _ = try await Task.detached { try runtime.executeAgentCommand(.object(command.mapValues { .string($0) })) }.value
                await feed.refresh(force: true, using: fetch)
            } catch is CancellationError {}
            catch { actionError = error.localizedDescription }
        }
    }
}

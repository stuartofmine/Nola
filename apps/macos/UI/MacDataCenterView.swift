// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Presents source health, policies, validation contracts, and provenance for macOS.

import AppKit
import Combine
import SwiftUI

private func macDataCenterText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    if keyed != key {
        return keyed
    }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

final class MacDataCenterNavigationState: ObservableObject {
    enum Route: Equatable {
        case overview
        case webSources
        case health
    }

    @Published var route: Route = .overview
    @Published var section: MacDataCenterSection = .sources

    func showOverview() { route = .overview }
    func showWebSources() { route = .webSources }
    func showHealth() { route = .health }
}

enum MacDataCenterSection: String, CaseIterable, Identifiable {
    case memory
    case sources
    case overview
    case usage

    var id: String { rawValue }
    var title: String {
        switch self {
        case .overview: return macDataCenterText("mac.data_center.section.overview", "Overview")
        case .sources: return macDataCenterText("mac.data_center.section.sources", "Sources")
        case .memory: return macDataCenterText("mac.data_center.section.memory", "Memory")
        case .usage: return macDataCenterText("mac.data_center.section.usage", "Usage")
        }
    }
}

struct MacDataCenterView: View {
    @State private var service: MacPlatformDataService
    @State private var registry: MacDataSourceRegistry
    @State private var webSources: MacWebSourceStore
    @State private var editingWebSource: MacWebSource?
    @State private var editingCanonicalSource: MacCanonicalDataSource?
    @State private var presentsCanonicalEditor = false
    private var section: MacDataCenterSection {
        get { navigation.section }
        nonmutating set { navigation.section = newValue }
    }
    @StateObject private var navigation: MacDataCenterNavigationState
    let navigationAction: (() -> Void)?
    let automationNavigation: MacAutomationCenterNavigationState

    init(
        navigationAction: (() -> Void)? = nil,
        navigation: MacDataCenterNavigationState = MacDataCenterNavigationState(),
        service: MacPlatformDataService? = nil,
        registry: MacDataSourceRegistry? = nil,
        webSources: MacWebSourceStore? = nil,
        initialSection: String? = nil,
        automationNavigation: MacAutomationCenterNavigationState = MacAutomationCenterNavigationState()
    ) {
        _service = State(initialValue: service ?? .shared)
        _registry = State(initialValue: registry ?? .shared)
        _webSources = State(initialValue: webSources ?? .shared)
        if let initialSection, let section = MacDataCenterSection(rawValue: initialSection) {
            navigation.section = section == .overview ? .sources : section
        }
        self.automationNavigation = automationNavigation
        self.navigationAction = navigationAction
        _navigation = StateObject(wrappedValue: navigation)
    }

    var body: some View {
        VStack(spacing: 0) {
            switch navigation.route {
            case .overview: center
            case .webSources: MacWebSourcesView(store: webSources, navigationAction: navigation.showOverview)
            case .health: MacHealthSummaryView(navigationAction: navigation.showOverview)
            }
        }
        .sheet(item: $editingWebSource) { source in
            MacWebSourceEditor(source: source) { updated in
                try await webSources.validateAndUpsert(updated)
                editingWebSource = nil
            } cancel: { editingWebSource = nil }
        }
        .sheet(isPresented: $presentsCanonicalEditor) {
            MacCanonicalDataSourceEditor(existing: editingCanonicalSource) { name, kind, location, policy, maximumAgeMinutes, imapUsername, imapMailbox, imapPassword in
                _ = registry.upsertCanonicalSource(
                    id: editingCanonicalSource?.id,
                    name: name,
                    kind: kind,
                    location: location,
                    policy: policy,
                    maximumAgeMinutes: maximumAgeMinutes,
                    imapUsername: imapUsername,
                    imapMailbox: imapMailbox,
                    imapPassword: imapPassword
                )
                editingCanonicalSource = nil
                presentsCanonicalEditor = false
            } cancel: {
                editingCanonicalSource = nil
                presentsCanonicalEditor = false
            }
        }
        .task {
            async let platformRefresh: Void = service.refresh()
            async let scheduledReads: Void = webSources.refreshDueSources()
            _ = await (platformRefresh, scheduledReads)
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            Task { await service.refresh(synchronizeAutomations: false) }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSUbiquitousKeyValueStore.didChangeExternallyNotification)) { _ in
            Task { await service.refresh() }
        }
    }

    private var center: some View {
        VStack(spacing: 0) {
            MacPageHeader(LocalizedStringKey("Data Center"), symbol: "square.stack.3d.up", navigationAction: navigationAction) {
                Text(macDataCenterText("mac.data_center.subtitle", "Control what Nola can perceive and how conversations may use it."))
            } actions: {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 8) {
                        addDataSourceButton(compact: false)
                        manageSourcesButton(compact: false)
                        refreshButton(compact: false)
                    }
                    HStack(spacing: 6) {
                        addDataSourceButton(compact: true)
                        manageSourcesButton(compact: true)
                        refreshButton(compact: true)
                    }
                }
            }

            HStack(spacing: 12) {
                MacSegmentedTabBar(
                    options: MacDataCenterSection.allCases.filter { $0 != .overview },
                    selection: $navigation.section,
                    title: { $0.title }
                )
                .accessibilityLabel(macDataCenterText("mac.data_center.title", "Data Center"))
                Spacer(minLength: 0)
            }
            .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
            .padding(.vertical, 10)

            Rectangle()
                .fill(MacDesignColor.borderSubtle)
                .frame(height: 1)

            ScrollView {
                Group {
                    switch section {
                    case .overview: overview
                    case .sources: sources
                    case .memory: MacMemoryCenterView()
                    case .usage: usage
                    }
                }
                .padding(.horizontal, MacDesignTokens.Spacing.xxl)
                .padding(.vertical, MacDesignTokens.Spacing.xl)
                .frame(maxWidth: MacDesignTokens.Layout.contentWidth)
                .frame(maxWidth: .infinity)
            }
        }
        .background(MacPageBackground())
    }

    private var overview: some View {
        LazyVStack(alignment: .leading, spacing: 13) {
            MacDataCenterHealthCard(
                ready: readyCount,
                total: totalSourceCount,
                attention: attentionCount,
                defaultCount: defaultEnabledCount,
                isRefreshing: isRefreshing
            )

            if totalSourceCount == 0 {
                MacEmptyState(
                    LocalizedStringKey(macDataCenterText("mac.data_center.no_sources", "No data sources configured")),
                    description: LocalizedStringKey(macDataCenterText("mac.data_center.no_sources_detail", "Connect a source, then run a real read test before using it in a conversation.")),
                    symbol: "square.stack.3d.up.slash"
                ) {}
                .frame(minHeight: 220)
            } else {
                HStack(alignment: .firstTextBaseline) {
                    MacSectionLabel(LocalizedStringKey(macDataCenterText("mac.data_center.needs_attention", "Needs Attention")))
                    Spacer()
                    Button {
                        section = .sources
                    } label: {
                        HStack(spacing: 5) {
                            Text(macDataCenterText("mac.data_center.view_all_sources", "View All Sources"))
                        }
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
                    .foregroundStyle(.secondary)
                }
                .padding(.top, 5)

                if attentionSnapshots.isEmpty && attentionWebSources.isEmpty {
                    HStack(spacing: 10) {
                        Image(systemName: "checkmark.circle.fill")
                            .foregroundStyle(.green)
                        Text(macDataCenterText("mac.data_center.health.ready", "All connected sources passed a real read test."))
                            .font(.system(size: 12, weight: .medium))
                        Spacer()
                    }
                    .padding(.vertical, 9)
                }

                ForEach(attentionSnapshots) { snapshot in
                    sourceCard(snapshot)
                }
                ForEach(attentionWebSources) { source in
                    webSourceCard(source)
                }
            }

            HStack(alignment: .firstTextBaseline) {
                MacSectionLabel(LocalizedStringKey(macDataCenterText("mac.data_center.recent_usage", "Recent Usage")))
                Spacer()
                if registry.usageRecords.count > 4 {
                    Button {
                        section = .usage
                    } label: {
                        HStack(spacing: 5) {
                            Text(macDataCenterText("mac.data_center.view_all_usage", "View All Usage"))
                        }
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
                    .foregroundStyle(.secondary)
                }
            }
            .padding(.top, 5)
            usagePreview
        }
    }

    private var sources: some View {
        LazyVStack(alignment: .leading, spacing: 12) {
            MacDataCenterHealthCard(
                ready: readyCount,
                total: totalSourceCount,
                attention: attentionCount,
                defaultCount: defaultEnabledCount,
                isRefreshing: isRefreshing
            )
            MacSectionLabel(LocalizedStringKey(macDataCenterText("mac.data_center.section.sources", "Sources")))
            if sourceSnapshots.isEmpty && webSources.sources.isEmpty && customCanonicalSources.isEmpty {
                MacEmptyState(
                    LocalizedStringKey(macDataCenterText("mac.data_center.no_sources", "No data sources configured")),
                    description: LocalizedStringKey(macDataCenterText("mac.data_center.no_sources_detail", "Connect a source, then run a real read test before using it in a conversation.")),
                    symbol: "square.stack.3d.up.slash"
                ) {}
                .frame(minHeight: 280)
            } else {
                ForEach(MacDataSourceAccessPolicy.allCases) { policy in
                    let platformSources = sourceSnapshots.filter { sourcePolicy(for: $0) == policy }
                    let matchingWebSources = webSources.sources.filter { webSourcePolicy(for: $0) == policy }
                    let matchingCanonicalSources = customCanonicalSources.filter { canonicalSourcePolicy(for: $0) == policy }
                    if !platformSources.isEmpty || !matchingWebSources.isEmpty || !matchingCanonicalSources.isEmpty {
                        HStack(spacing: 8) {
                            Text(policy.title)
                                .font(.system(size: 11.5, weight: .semibold))
                            Text("\(platformSources.count + matchingWebSources.count + matchingCanonicalSources.count)")
                                .font(.system(size: 9.5, weight: .semibold, design: .rounded))
                                .foregroundStyle(.secondary)
                                .padding(.horizontal, 7)
                                .frame(height: 20)
                                .background(Color.primary.opacity(0.045), in: Capsule())
                            Spacer()
                        }
                        .padding(.top, policy == .defaultEnabled ? 0 : 6)

                        ForEach(platformSources) { snapshot in
                            sourceCard(snapshot)
                        }
                        ForEach(matchingWebSources) { source in
                            webSourceCard(source)
                        }
                        ForEach(matchingCanonicalSources, id: \.id) { source in
                            canonicalSourceCard(source)
                        }
                    }
                }
            }
        }
    }

    private var usage: some View {
        LazyVStack(alignment: .leading, spacing: 10) {
            MacSectionLabel(LocalizedStringKey(macDataCenterText("mac.data_center.recent_usage", "Recent Usage")))
            if registry.usageRecords.isEmpty {
                MacEmptyState(
                    LocalizedStringKey(macDataCenterText("mac.data_center.no_usage", "No source usage yet")),
                    description: LocalizedStringKey(macDataCenterText("mac.data_center.no_usage_detail", "Usage appears after a conversation or automation reads a source.")),
                    symbol: "clock.arrow.circlepath"
                ) {}
                .frame(minHeight: 280)
            } else {
                ForEach(registry.usageRecords.prefix(100)) { record in
                    MacDataSourceUsageRow(record: record)
                }
            }
        }
    }

    private var usagePreview: some View {
        Group {
            if registry.usageRecords.isEmpty {
                Text(macDataCenterText("mac.data_center.no_usage", "No source usage yet"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, minHeight: 64, alignment: .center)
                    .macPanel()
            } else {
                VStack(spacing: 0) {
                    ForEach(registry.usageRecords.prefix(4)) { record in
                        MacDataSourceUsageRow(record: record)
                        if record.id != registry.usageRecords.prefix(4).last?.id { Divider() }
                    }
                }
                .macPanel()
            }
        }
    }

    private func sourceCard(_ snapshot: MacDataSourceSnapshot) -> some View {
        let contract = registry.contract(for: snapshot.sourceID)
        let policy = sourcePolicy(for: snapshot)
        let healthAction: (() -> Void)? = snapshot.kind == .health
            ? { navigation.showHealth() }
            : nil
        return MacDataSourceCard(
            snapshot: snapshot,
            contract: contract,
            policy: policy,
            isTesting: service.isRefreshing || service.validatingKinds.contains(snapshot.kind),
            isRequestingPermission: service.requestingAccess.contains(snapshot.kind),
            permissionError: service.permissionRequestErrors[snapshot.kind],
            requestAccess: { Task { await service.requestAccess(for: snapshot.kind) } },
            testConnection: { Task { await service.validate(snapshot.kind) } },
            setPolicy: { service.setAccessPolicy($0, for: snapshot.kind) },
            openHealth: healthAction
        )
    }

    private func webSourceCard(_ source: MacWebSource) -> some View {
        let contract = registry.contract(for: source.dataSourceID)
        return MacWebDataSourceCard(
            source: source,
            contract: contract,
            policy: webSourcePolicy(for: source),
            isTesting: webSources.refreshingIDs.contains(source.id),
            testConnection: { Task { await webSources.refresh(source) } },
            setPolicy: { registry.setPolicy($0, for: source.dataSourceID) },
            openEditor: { editingWebSource = source }
        )
    }

    private func canonicalSourceCard(_ source: MacCanonicalDataSource) -> some View {
        MacCanonicalDataSourceCard(
            source: source,
            contract: registry.contract(for: source.id) ?? source.validation.contract,
            policy: canonicalSourcePolicy(for: source),
            setPolicy: { registry.setPolicy($0, for: source.id) },
            openEditor: {
                editingCanonicalSource = source
                presentsCanonicalEditor = true
            },
            deleteSource: { _ = registry.removeSource(source.id) }
        )
    }

    private var customCanonicalSources: [MacCanonicalDataSource] {
        registry.customCanonicalSources
    }

    private func canonicalSourcePolicy(for source: MacCanonicalDataSource) -> MacDataSourceAccessPolicy {
        registry.policy(
            for: source.id,
            fallback: MacDataSourceAccessPolicy(rawValue: source.accessPolicy) ?? .conversationOptIn
        )
    }

    private func sourcePolicy(for snapshot: MacDataSourceSnapshot) -> MacDataSourceAccessPolicy {
        let fallback: MacDataSourceAccessPolicy = snapshot.kind.supportsChatContext
            ? .conversationOptIn
            : .blocked
        return registry.policy(for: snapshot.sourceID, fallback: fallback)
    }

    private func webSourcePolicy(for source: MacWebSource) -> MacDataSourceAccessPolicy {
        registry.policy(
            for: source.dataSourceID,
            fallback: source.isEnabled ? .defaultEnabled : .conversationOptIn
        )
    }

    private var sourceSnapshots: [MacDataSourceSnapshot] {
        service.snapshots.filter { $0.kind != .notifications }
    }

    private var readyCount: Int {
        let platformReady = sourceSnapshots.filter {
            registry.contract(for: $0.sourceID)?.isUsable == true
                && $0.authorization == .available
        }.count
        let webReady = webSources.sources.filter {
            registry.contract(for: $0.dataSourceID)?.isUsable == true && $0.isEnabled
        }.count
        let canonicalReady = customCanonicalSources.filter {
            $0.lifecycle == .ready || (registry.contract(for: $0.id) ?? $0.validation.contract)?.isUsable == true
        }.count
        return platformReady + webReady + canonicalReady
    }

    private var attentionCount: Int {
        attentionSnapshots.count + attentionWebSources.count
    }

    private var attentionSnapshots: [MacDataSourceSnapshot] {
        sourceSnapshots.filter {
            $0.authorization != .available
                || registry.contract(for: $0.sourceID)?.isUsable != true
        }
    }

    private var attentionWebSources: [MacWebSource] {
        webSources.sources.filter {
            $0.isEnabled && registry.contract(for: $0.dataSourceID)?.isUsable != true
        }
    }

    private var totalSourceCount: Int {
        sourceSnapshots.count + webSources.sources.count + customCanonicalSources.count
    }

    private var defaultEnabledCount: Int {
        let platformDefaults = sourceSnapshots.filter {
            registry.policy(for: $0.sourceID) == .defaultEnabled
        }.count
        let webDefaults = webSources.sources.filter {
            registry.policy(
                for: $0.dataSourceID,
                fallback: $0.isEnabled ? .defaultEnabled : .conversationOptIn
            ) == .defaultEnabled
        }.count
        let canonicalDefaults = customCanonicalSources.filter {
            canonicalSourcePolicy(for: $0) == .defaultEnabled
        }.count
        return platformDefaults + webDefaults + canonicalDefaults
    }

    private var isRefreshing: Bool {
        service.isRefreshing || !webSources.refreshingIDs.isEmpty
    }

    private func refreshAll() async {
        async let platformRefresh: Void = service.refresh()
        async let webRefresh: Void = webSources.refreshAll()
        _ = await (platformRefresh, webRefresh)
    }

    @ViewBuilder
    private func addDataSourceButton(compact: Bool) -> some View {
        Button {
            editingCanonicalSource = nil
            presentsCanonicalEditor = true
        } label: {
            if compact {
                Image(systemName: "externaldrive.badge.plus")
                    .frame(width: 18, height: 18)
            } else {
                Label(
                    macDataCenterText("mac.data_sources.add", "Add Data Source"),
                    systemImage: "externaldrive.badge.plus"
                )
            }
        }
        .accessibilityLabel(macDataCenterText("mac.data_sources.add", "Add Data Source"))
        .help(macDataCenterText("mac.data_sources.add", "Add Data Source"))
        .accessibilityIdentifier("data.sources.add")
    }

    @ViewBuilder
    private func manageSourcesButton(compact: Bool) -> some View {
        Button(action: navigation.showWebSources) {
            if compact {
                Image(systemName: "plus")
                    .frame(width: 18, height: 18)
            } else {
                Label(macDataCenterText("mac.data_center.manage_sources", "Manage Web Sources"), systemImage: "plus")
            }
        }
        .accessibilityLabel(macDataCenterText("mac.data_center.manage_sources", "Manage Web Sources"))
        .help(macDataCenterText("mac.data_center.manage_sources", "Manage Web Sources"))
        .accessibilityIdentifier("data.sources.manage")
    }

    @ViewBuilder
    private func refreshButton(compact: Bool) -> some View {
        Button {
            Task { await refreshAll() }
        } label: {
            HStack(spacing: 5) {
                ZStack {
                    Image(systemName: "arrow.clockwise")
                        .opacity(isRefreshing ? 0 : 1)
                    if isRefreshing { ProgressView().controlSize(.small) }
                }
                .frame(width: 18, height: 18)
                if !compact {
                    Text(macDataCenterText("mac.data_center.refresh", "Refresh"))
                }
            }
        }
        .disabled(isRefreshing)
        .accessibilityLabel(
            isRefreshing
                ? macDataCenterText("mac.data_center.refreshing", "Refreshing sources")
                : macDataCenterText("mac.data_center.refresh", "Refresh")
        )
        .help(macDataCenterText("mac.data_center.refresh", "Refresh"))
    }

}

private struct MacDataCenterHealthCard: View {
    let ready: Int
    let total: Int
    let attention: Int
    let defaultCount: Int
    let isRefreshing: Bool

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 15) {
                statusBlock
                    .layoutPriority(1)
                Spacer(minLength: 12)
                countBlock
            }
            VStack(alignment: .leading, spacing: 13) {
                statusBlock
                Divider()
                HStack {
                    Spacer(minLength: 0)
                    countBlock
                }
            }
        }
        .padding(.vertical, 5)
    }

    private var statusBlock: some View {
        HStack(spacing: 15) {
            Group {
                if isRefreshing { ProgressView().controlSize(.small) }
                else { Image(systemName: symbol).font(.system(size: 14, weight: .medium)).foregroundStyle(tint) }
            }
            .frame(width: 20, height: 20)
            VStack(alignment: .leading, spacing: 3) {
                Text(macDataCenterText("mac.data_center.health.title", "Source Health")).font(.system(size: 15, weight: .semibold))
                Text(summary)
                    .font(.system(size: 12))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var countBlock: some View {
        VStack(alignment: .trailing, spacing: 5) {
            Text("\(ready)/\(total)")
                .font(.system(size: 16, weight: .semibold, design: .rounded))
                .contentTransition(.numericText())
            Text(
                String(
                    format: macDataCenterText("mac.data_center.health.default_count", "%d available by default"),
                    defaultCount
                )
            )
            .font(.system(size: 10, weight: .medium))
            .foregroundStyle(.secondary)
        }
    }

    private var tint: Color { attention == 0 ? .green : .orange }
    private var symbol: String { attention == 0 ? "checkmark.shield.fill" : "exclamationmark.shield.fill" }
    private var summary: String {
        if total == 0 {
            return macDataCenterText("mac.data_center.health.empty", "Connect a source to begin building trusted context.")
        }
        return attention == 0
            ? macDataCenterText("mac.data_center.health.ready", "All connected sources passed a real read test.")
            : String(format: macDataCenterText("mac.data_center.health.attention", "%d sources need attention"), attention)
    }
}

private struct MacWebDataSourceCard: View {
    let source: MacWebSource
    let contract: MacDataSourceContract?
    let policy: MacDataSourceAccessPolicy
    let isTesting: Bool
    let testConnection: () -> Void
    let setPolicy: (MacDataSourceAccessPolicy) -> Void
    let openEditor: () -> Void
    @State private var isExpanded = false

    var body: some View {
        VStack(spacing: 0) {
            MacDataSourceCardHeader(
                symbol: "network",
                tint: statusColor,
                title: source.name,
                subtitle: source.url,
                status: statusTitle,
                diagnostic: source.lastError ?? contract?.errorMessage,
                diagnosticTint: .red
            ) {
                HStack(spacing: 6) {
                Menu {
                    ForEach(MacDataSourceAccessPolicy.allCases) { option in
                        Button {
                            setPolicy(option)
                        } label: {
                            if option == policy { Label(option.title, systemImage: "checkmark") }
                            else { Text(option.title) }
                        }
                    }
                } label: {
                    Text(policy.title)
                        .font(.system(size: 12, weight: .medium))
                }
                .menuStyle(MacPillMenuStyle(height: 30))
                .fixedSize()
                .accessibilityLabel(macDataCenterText("mac.data_center.policy.label", "Default access policy"))
                Button(action: openEditor) {
                    Image(systemName: "square.and.pencil")
                        .font(.system(size: 11, weight: .medium))
                }
                .macToolbarIcon()
                .accessibilityIdentifier("data.sources.edit." + source.id.uuidString)
                .help(macDataCenterText("mac.data_center.contract.edit", "Edit Source"))
                .accessibilityLabel(macDataCenterText("mac.data_center.contract.edit", "Edit Source"))
                if hasAdditionalDetails {
                    Button {
                        withAnimation(MacDesignTokens.Motion.disclosureAnimation) { isExpanded.toggle() }
                    } label: {
                        Image(systemName: "chevron.down")
                            .font(.system(size: 10, weight: .semibold))
                            .rotationEffect(.degrees(isExpanded ? 180 : 0))
                    }
                    .macToolbarIcon()
                    .help(macDataCenterText("mac.data_center.contract.details", "Details"))
                    .accessibilityLabel(macDataCenterText("mac.data_center.contract.details", "Details"))
                    .accessibilityValue(
                        Text(
                            isExpanded
                                ? macDataCenterText("mac.data_center.contract.expanded", "Expanded")
                                : macDataCenterText("mac.data_center.contract.collapsed", "Collapsed")
                        )
                    )
                }
            }
            }
        .padding(.vertical, 10)

            MacDataSourceContractSummary(
                contract: contract,
                isTesting: isTesting,
                testConnection: testConnection
            )

            if isExpanded {
                VStack(spacing: 0) {
                    Divider().padding(.horizontal, 14)
                    VStack(alignment: .leading, spacing: 12) {
                        if let contract {
                            if !contract.redactedSample.isEmpty {
                                MacDataContractLine(title: macDataCenterText("mac.data_center.contract.sample", "Redacted Sample"), value: contract.redactedSample)
                            }
                            if let error = contract.errorMessage {
                                Label(error, systemImage: "exclamationmark.triangle.fill")
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(.orange)
                            }
                            if let sourceError = source.lastError,
                               sourceError != contract.errorMessage {
                                Label(sourceError, systemImage: "exclamationmark.triangle.fill")
                                    .font(.system(size: 10.5))
                                    .foregroundStyle(.red)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .textSelection(.enabled)
                            }
                        } else {
                            Text(macDataCenterText("mac.data_center.contract.missing", "No validated contract. Test the connection before using this source."))
                                .font(.system(size: 10.5))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(14)
                }
                .macDisclosureTransition()
            }
        }
        .padding(.vertical, 2)
        .overlay(alignment: .bottom) {
            Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 0.5)
        }
    }

    private var hasAdditionalDetails: Bool {
        guard let contract else { return source.lastError != nil }
        return !contract.redactedSample.isEmpty
            || contract.errorMessage != nil
            || source.lastError != nil
    }

    private var statusTitle: String {
        if source.lastError != nil || contract?.errorMessage != nil {
            return macDataCenterText("mac.data_center.status.failed", "Validation failed")
        }
        if let contract { return contract.validationState.title }
        return macDataCenterText("mac.data_center.status.never_tested", "Never Tested")
    }

    private var statusColor: Color {
        if contract?.validationState == .failed || source.lastError != nil { return .red }
        return contract?.isUsable == true ? .green : .secondary
    }
}

private struct MacDataSourceCard: View {
    let snapshot: MacDataSourceSnapshot
    let contract: MacDataSourceContract?
    let policy: MacDataSourceAccessPolicy
    let isTesting: Bool
    let isRequestingPermission: Bool
    let permissionError: String?
    let requestAccess: () -> Void
    let testConnection: () -> Void
    let setPolicy: (MacDataSourceAccessPolicy) -> Void
    let openHealth: (() -> Void)?
    @State private var isExpanded = false

    var body: some View {
        VStack(spacing: 0) {
            MacDataSourceCardHeader(
                symbol: snapshot.symbol,
                tint: statusColor,
                title: snapshot.title,
                subtitle: snapshot.subtitle,
                status: statusTitle
            ) {
                HStack(spacing: 6) {
                if snapshot.kind.supportsChatContext {
                    Menu {
                        ForEach(MacDataSourceAccessPolicy.allCases) { option in
                            Button {
                                setPolicy(option)
                            } label: {
                                if option == policy { Label(option.title, systemImage: "checkmark") }
                                else { Text(option.title) }
                            }
                        }
                    } label: {
                        Text(policy.title)
                            .font(.system(size: 12, weight: .medium))
                    }
                    .menuStyle(MacPillMenuStyle(height: 30))
                    .fixedSize()
                    .accessibilityLabel(macDataCenterText("mac.data_center.policy.label", "Default access policy"))
                }
                if hasAdditionalDetails {
                    Button {
                        withAnimation(MacDesignTokens.Motion.disclosureAnimation) { isExpanded.toggle() }
                    } label: {
                        Image(systemName: "chevron.down")
                            .font(.system(size: 10, weight: .semibold))
                            .rotationEffect(.degrees(isExpanded ? 180 : 0))
                    }
                    .macToolbarIcon()
                    .help(macDataCenterText("mac.data_center.contract.details", "Details"))
                    .accessibilityLabel(macDataCenterText("mac.data_center.contract.details", "Details"))
                    .accessibilityValue(
                        Text(
                            isExpanded
                                ? macDataCenterText("mac.data_center.contract.expanded", "Expanded")
                                : macDataCenterText("mac.data_center.contract.collapsed", "Collapsed")
                        )
                    )
                }
            }
            }
            .padding(.vertical, 10)

            if snapshot.authorization != .available {
                if snapshot.authorization != .unavailable { authorizationAction }
            } else {
                MacDataSourceContractSummary(
                    contract: contract,
                    isTesting: isTesting,
                    testConnection: testConnection
                )
            }

            if let permissionError {
                VStack(alignment: .leading, spacing: 5) {
                    Label(macDataCenterText("mac.data_center.permission.failed", "Access could not be requested. Try again or review Nola in System Settings."), systemImage: "exclamationmark.triangle")
                    Text(permissionError).textSelection(.enabled)
                }
                .font(.callout)
                .foregroundStyle(.orange)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 16).padding(.bottom, 12)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("data-source-permission-error-\(snapshot.kind.rawValue)")
            }

            if isExpanded {
                VStack(spacing: 0) {
                    Divider().padding(.horizontal, 14)
                    VStack(alignment: .leading, spacing: 12) {
                        if let contract {
                            if !contract.redactedSample.isEmpty {
                                VStack(alignment: .leading, spacing: 5) {
                                    Text(macDataCenterText("mac.data_center.contract.sample", "Redacted Sample")).font(.system(size: 9.5, weight: .semibold)).foregroundStyle(.secondary)
                                    Text(contract.redactedSample)
                                        .font(.system(size: 10, design: .monospaced))
                                        .foregroundStyle(.secondary)
                                        .textSelection(.enabled)
                                        .padding(12)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                                        .overlay {
                                            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                                                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                                        }
                                }
                            }
                            if let error = contract.errorMessage {
                                Label(error, systemImage: "exclamationmark.triangle.fill")
                                    .font(.system(size: 10.5)).foregroundStyle(.orange)
                            }
                        } else {
                            Text(macDataCenterText("mac.data_center.contract.missing", "No validated contract. Test the connection before using this source."))
                                .font(.system(size: 10.5)).foregroundStyle(.secondary)
                        }

                        if let openHealth {
                            Button(macDataCenterText("mac.data_center.health.open", "Open health details"), action: openHealth)
                                .controlSize(.small)
                        }
                    }
                    .padding(14)
                }
                .macDisclosureTransition()
            }
        }
        .padding(.vertical, 2)
        .overlay(alignment: .bottom) {
            Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 0.5)
        }
    }

    private var hasAdditionalDetails: Bool {
        guard let contract else { return openHealth != nil }
        return !contract.redactedSample.isEmpty
            || contract.errorMessage != nil
            || openHealth != nil
    }

    @ViewBuilder
    private var authorizationAction: some View {
        VStack(alignment: .leading, spacing: 8) {
            if snapshot.authorization == .denied || snapshot.authorization == .restricted {
                Text(macDataCenterText("mac.data_center.permission.recovery", "Review Nola’s access in System Settings, then return here to refresh its status. Restrictions may be managed by your organization."))
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 10) {
                Spacer(minLength: 10)
                if snapshot.authorization == .notDetermined {
                    Button(action: requestAccess) {
                        if isRequestingPermission {
                            ProgressView().controlSize(.small)
                                .accessibilityLabel(macDataCenterText("mac.data_center.permission.requesting", "Requesting access…"))
                        } else {
                            Text(macDataCenterText("mac.data_center.permission.request", "Request access"))
                        }
                    }
                        .buttonStyle(.nolaProminent)
                        .controlSize(.small)
                        .disabled(isRequestingPermission)
                } else if snapshot.authorization == .denied || snapshot.authorization == .restricted {
                    Button(macDataCenterText("mac.data_center.permission.settings", "System Settings")) {
                        if let url = URL(string: snapshot.kind.permissionSettingsURL) {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .controlSize(.small)
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 12)
    }

    private var statusTitle: String {
        if let contract, contract.validationState == .failed { return contract.validationState.title }
        if snapshot.authorization != .available { return snapshot.authorization.title }
        return contract?.validationState.title ?? macDataCenterText("mac.data_center.status.never_tested", "Never Tested")
    }

    private var statusColor: Color {
        if contract?.validationState == .failed { return .red }
        switch snapshot.authorization {
        case .available: return contract?.isUsable == true ? MacDesignColor.success : .secondary
        case .notDetermined: return MacDesignColor.warning
        case .denied, .restricted: return MacDesignColor.warning
        case .unavailable: return .secondary
        }
    }
}

extension MacDataSourceSnapshot.Kind {
    var permissionSettingsURL: String {
        switch self {
        case .contacts: return "x-apple.systempreferences:com.apple.preference.security?Privacy_Contacts"
        case .calendar: return "x-apple.systempreferences:com.apple.preference.security?Privacy_Calendars"
        case .reminders: return "x-apple.systempreferences:com.apple.preference.security?Privacy_Reminders"
        case .notifications: return "x-apple.systempreferences:com.apple.Notifications-Settings.extension"
        case .health: return "x-apple.systempreferences:com.apple.preference.security?Privacy"
        }
    }
}

private struct MacDataSourceCardHeader<Trailing: View>: View {
    let symbol: String
    let tint: Color
    let title: String
    let subtitle: String
    let status: String
    let diagnostic: String?
    let diagnosticTint: Color
    let trailing: Trailing

    init(
        symbol: String,
        tint: Color,
        title: String,
        subtitle: String,
        status: String,
        diagnostic: String? = nil,
        diagnosticTint: Color = .orange,
        @ViewBuilder trailing: () -> Trailing
    ) {
        self.symbol = symbol
        self.tint = tint
        self.title = title
        self.subtitle = subtitle
        self.status = status
        self.diagnostic = diagnostic
        self.diagnosticTint = diagnosticTint
        self.trailing = trailing()
    }

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .top, spacing: 12) {
                identity
                Spacer(minLength: 12)
                trailing
            }
            VStack(alignment: .leading, spacing: 12) {
                identity
                trailing
                    .frame(maxWidth: .infinity, alignment: .trailing)
            }
        }
    }

    private var identity: some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 14, weight: .medium))
                .foregroundStyle(tint)
                .frame(width: 20, height: 20, alignment: .center)
            VStack(alignment: .leading, spacing: 4) {
                Text(title)
                    .font(.system(size: 14, weight: .semibold))
                    .lineLimit(2)
                Text(subtitle)
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                HStack(spacing: 5) {
                    Circle()
                        .fill(tint)
                        .frame(width: 5, height: 5)
                        .accessibilityHidden(true)
                    Text(status)
                }
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(tint)
                if let diagnostic, !diagnostic.isEmpty {
                    Text(diagnostic)
                        .font(.system(size: 12))
                        .foregroundStyle(diagnosticTint)
                        .lineLimit(2)
                }
            }
        }
        .accessibilityElement(children: .combine)
    }
}

private struct MacDataSourceContractSummary: View {
    let contract: MacDataSourceContract?
    let isTesting: Bool
    let testConnection: (() -> Void)?

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .center, spacing: 16) {
                contractFact(
                    symbol: "arrow.down.doc",
                    title: macDataCenterText("mac.data_center.contract.reader", "Reader"),
                    value: contract?.readerDescription ?? macDataCenterText("mac.data_center.status.never_tested", "Never Tested")
                )
                contractFact(
                    symbol: "curlybraces.square",
                    title: macDataCenterText("mac.data_center.contract.format", "Data Format"),
                    value: formatSummary
                )
                contractFact(
                    symbol: "clock",
                    title: macDataCenterText("mac.data_center.contract.validated", "Validated"),
                    value: validationSummary
                )
                Spacer(minLength: 4)
                testButton
            }
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .top, spacing: 12) {
                    contractFact(
                        symbol: "arrow.down.doc",
                        title: macDataCenterText("mac.data_center.contract.reader", "Reader"),
                        value: contract?.readerDescription ?? macDataCenterText("mac.data_center.status.never_tested", "Never Tested")
                    )
                    contractFact(
                        symbol: "curlybraces.square",
                        title: macDataCenterText("mac.data_center.contract.format", "Data Format"),
                        value: formatSummary
                    )
                }
                HStack(spacing: 12) {
                    contractFact(
                        symbol: "clock",
                        title: macDataCenterText("mac.data_center.contract.validated", "Validated"),
                        value: validationSummary
                    )
                    Spacer(minLength: 4)
                    testButton
                }
            }
        }
        .padding(.leading, 28)
        .padding(.trailing, 4)
        .padding(.vertical, 8)
    }

    private func contractFact(symbol: String, title: String, value: String) -> some View {
        HStack(alignment: .top, spacing: 7) {
            Image(systemName: symbol)
                .font(.system(size: 10, weight: .medium))
                .foregroundStyle(contract?.isUsable == true ? MacDesignColor.success : Color.secondary)
                .frame(width: 14, height: 14)
            VStack(alignment: .leading, spacing: 2) {
                Text(title.uppercased())
                    .font(.system(size: 10, weight: .semibold))
                    .foregroundStyle(.secondary)
                Text(value)
                    .font(.system(size: 11, weight: .medium))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
        .frame(minWidth: 104, maxWidth: 190, alignment: .leading)
    }

    @ViewBuilder
    private var testButton: some View {
        if let testConnection {
            if contract == nil {
                Button(action: testConnection) {
                    if isTesting {
                        ProgressView()
                            .controlSize(.small)
                            .frame(width: 16, height: 16)
                    } else {
                        Label(
                            macDataCenterText("mac.data_center.contract.test", "Test Connection"),
                            systemImage: "waveform.path.ecg"
                        )
                    }
                }
                .buttonStyle(.nolaProminent)
                .controlSize(.small)
                .disabled(isTesting)
                .help(macDataCenterText("mac.data_center.contract.test", "Test Connection"))
                .accessibilityLabel(macDataCenterText("mac.data_center.contract.test", "Test Connection"))
            } else {
                Button(action: testConnection) {
                    if isTesting {
                        ProgressView()
                            .controlSize(.small)
                            .frame(width: 16, height: 16)
                    } else {
                        Image(systemName: "arrow.clockwise")
                    }
                }
                .macToolbarIcon()
                .disabled(isTesting)
                .help(macDataCenterText("mac.data_center.contract.test", "Test Connection"))
                .accessibilityLabel(macDataCenterText("mac.data_center.contract.test", "Test Connection"))
            }
        }
    }

    private var formatSummary: String {
        guard let contract else {
            return macDataCenterText("mac.data_center.contract.no_fields", "No fields detected")
        }
        return contract.schemaFields.isEmpty
            ? macDataCenterText("mac.data_center.contract.no_fields", "No fields detected")
            : contract.schemaFields.prefix(3).joined(separator: " · ")
    }

    private var validationSummary: String {
        guard let contract else {
            return macDataCenterText("mac.data_center.status.never_tested", "Never Tested")
        }
        return String(
            format: macDataCenterText("mac.data_center.contract.records", "%d records · %@"),
            contract.recordCount,
            contract.validatedAt.formatted(date: .abbreviated, time: .shortened)
        )
    }
}

private struct MacDataContractLine: View {
    let title: String
    let value: String

    var body: some View {
        ViewThatFits(in: .horizontal) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(title)
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                    .frame(width: 96, alignment: .leading)
                Text(value)
                    .font(.system(size: 10.5))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            VStack(alignment: .leading, spacing: 4) {
                Text(title)
                    .font(.system(size: 9.5, weight: .semibold))
                    .foregroundStyle(.secondary)
                Text(value)
                    .font(.system(size: 10.5))
                    .textSelection(.enabled)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

private struct MacDataSourceUsageRow: View {
    let record: MacDataSourceUsageRecord

    private var localizedConsumer: String {
        switch record.consumer.lowercased() {
        case "chat": return macDataCenterText("mac.data_center.consumer.chat", "Chat")
        case "automation": return macDataCenterText("mac.data_center.consumer.automation", "Automation")
        default: return record.consumer
        }
    }

    private var localizedPurpose: String {
        switch record.purpose.lowercased() {
        case "context": return macDataCenterText("mac.data_center.purpose.context", "Conversation context")
        case "scheduled context refresh": return macDataCenterText("mac.data_center.purpose.refresh", "Scheduled context refresh")
        case "answer": return macDataCenterText("mac.data_center.purpose.answer", "Answer")
        case "scheduled summary": return macDataCenterText("mac.data_center.purpose.summary", "Scheduled summary")
        default: return record.purpose
        }
    }

    var body: some View {
        HStack(spacing: 11) {
            Image(systemName: record.disclosedToCloud ? "cloud" : "macbook")
                .font(.system(size: 11, weight: .medium)).foregroundStyle(record.disclosedToCloud ? MacDesignColor.info : MacDesignColor.success)
                .frame(width: 28, height: 28).background(Color.primary.opacity(0.04), in: Circle())
            VStack(alignment: .leading, spacing: 2) {
                Text(record.sourceTitle).font(.system(size: 11.5, weight: .semibold))
                Text("\(localizedConsumer) · \(localizedPurpose)").font(.system(size: 9.5)).foregroundStyle(.secondary)
            }
            Spacer()
            Text(record.usedAt, style: .relative).font(.system(size: 9.5)).foregroundStyle(.tertiary)
        }
        .padding(.horizontal, 12).padding(.vertical, 9)
    }
}

private struct MacCanonicalDataSourceCard: View {
    let source: MacCanonicalDataSource
    let contract: MacDataSourceContract?
    let policy: MacDataSourceAccessPolicy
    let setPolicy: (MacDataSourceAccessPolicy) -> Void
    let openEditor: () -> Void
    let deleteSource: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            MacDataSourceCardHeader(
                symbol: source.kind.symbolName,
                tint: statusColor,
                title: source.name,
                subtitle: cardSubtitle,
                status: statusTitle,
                diagnostic: contract?.errorMessage ?? source.validation.diagnostic,
                diagnosticTint: .red
            ) {
                HStack(spacing: 6) {
                    Menu {
                        ForEach(MacDataSourceAccessPolicy.allCases) { option in
                            Button {
                                setPolicy(option)
                            } label: {
                                if option == policy { Label(option.title, systemImage: "checkmark") }
                                else { Text(option.title) }
                            }
                        }
                    } label: {
                        Text(policy.title)
                            .font(.system(size: 12, weight: .medium))
                    }
                    .menuStyle(MacPillMenuStyle(height: 30))
                    .fixedSize()
                    .accessibilityLabel(macDataCenterText("mac.data_center.policy.label", "Default access policy"))

                    Button(action: openEditor) {
                        Image(systemName: "square.and.pencil")
                            .font(.system(size: 11, weight: .medium))
                    }
                    .macToolbarIcon()
                    .help(macDataCenterText("mac.data_center.contract.edit", "Edit Source"))
                    .accessibilityLabel(macDataCenterText("mac.data_center.contract.edit", "Edit Source"))

                    Button(role: .destructive, action: deleteSource) {
                        Image(systemName: "trash")
                            .font(.system(size: 11, weight: .medium))
                    }
                    .macToolbarIcon()
                    .help(macDataCenterText("Delete", "Delete"))
                    .accessibilityLabel(macDataCenterText("Delete", "Delete"))
                }
            }
            .padding(.vertical, 10)
        }
        .padding(.vertical, 2)
        .overlay(alignment: .bottom) {
            Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 0.5)
        }
    }

    private var cardSubtitle: String {
        if source.kind == .imap,
           case .string(let username)? = source.configuration.parameters["username"] {
            let trimmedUsername = username.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmedUsername.isEmpty {
                return "\(source.kind.displayTitle) · \(trimmedUsername) · \(source.configuration.location)"
            }
        }
        return "\(source.kind.displayTitle) · \(source.configuration.location)"
    }

    private var statusTitle: String {
        if let contract { return contract.validationState.title }
        switch source.lifecycle {
        case .ready: return macDataCenterText("Verified", "Verified")
        case .failed: return macDataCenterText("mac.data_center.status.failed", "Validation failed")
        case .disabled: return macDataCenterText("Disabled", "Disabled")
        case .draft: return macDataCenterText("mac.data_center.status.never_tested", "Never Tested")
        }
    }

    private var statusColor: Color {
        if contract?.validationState == .failed || source.lifecycle == .failed { return .red }
        return (contract?.isUsable == true || source.lifecycle == .ready) ? .green : .secondary
    }
}

private struct MacImapProviderPreset: Identifiable, Hashable {
    let id: String
    let label: String
    let defaultName: String
    let host: String
    let mailbox: String

    static let all: [MacImapProviderPreset] = [
        .init(id: "gmail", label: "Gmail", defaultName: "Gmail", host: "imap.gmail.com:993", mailbox: "INBOX"),
        .init(id: "outlook", label: "Outlook", defaultName: "Outlook", host: "outlook.office365.com:993", mailbox: "INBOX"),
        .init(id: "icloud", label: "iCloud", defaultName: "iCloud Mail", host: "imap.mail.me.com:993", mailbox: "INBOX"),
        .init(id: "qq", label: "QQ", defaultName: "QQ Mail", host: "imap.qq.com:993", mailbox: "INBOX"),
        .init(id: "163", label: "163", defaultName: "163 Mail", host: "imap.163.com:993", mailbox: "INBOX"),
    ]
}

private struct MacCanonicalDataSourceEditor: View {
    let existing: MacCanonicalDataSource?
    let save: (String, MacCanonicalDataSourceKind, String, MacDataSourceAccessPolicy, Int, String?, String?, String?) -> Void
    let cancel: () -> Void

    @Environment(\.colorScheme) private var colorScheme
    @State private var name: String
    @State private var kind: MacCanonicalDataSourceKind
    @State private var location: String
    @State private var policy: MacDataSourceAccessPolicy
    @State private var maximumAgeMinutes: String
    @State private var imapUsername: String
    @State private var imapMailbox: String
    @State private var imapPassword: String = ""

    init(
        existing: MacCanonicalDataSource?,
        save: @escaping (String, MacCanonicalDataSourceKind, String, MacDataSourceAccessPolicy, Int, String?, String?, String?) -> Void,
        cancel: @escaping () -> Void
    ) {
        self.existing = existing
        self.save = save
        self.cancel = cancel
        _name = State(initialValue: existing?.name ?? "")
        let initialKind = existing?.kind ?? .localFile
        _kind = State(initialValue: initialKind == .directory ? .localFolder : initialKind)
        _location = State(initialValue: existing?.configuration.location ?? "")
        _policy = State(
            initialValue: existing.flatMap { MacDataSourceAccessPolicy(rawValue: $0.accessPolicy) }
                ?? .conversationOptIn
        )
        _maximumAgeMinutes = State(
            initialValue: String(existing?.freshnessPolicy.maximumAgeMinutes ?? 60)
        )
        let initialUsername: String = {
            if case .string(let value)? = existing?.configuration.parameters["username"] {
                return value
            }
            return ""
        }()
        let initialMailbox: String = {
            if case .string(let value)? = existing?.configuration.parameters["mailbox"] {
                let trimmed = value.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty { return trimmed }
            }
            return "INBOX"
        }()
        _imapUsername = State(initialValue: initialUsername)
        _imapMailbox = State(initialValue: initialMailbox)
    }

    private var pickerKinds: [MacCanonicalDataSourceKind] {
        var kinds = MacCanonicalDataSourceKind.userConfigurableKinds
        if !kinds.contains(kind) {
            kinds.append(kind)
        }
        return kinds
    }

    private var hasSavedImapSecret: Bool {
        guard let existing else { return false }
        if case .bool(true)? = existing.configuration.parameters["hasSecret"] {
            return true
        }
        return !existing.configuration.secretReferences.isEmpty
    }

    private var canSave: Bool {
        let baseValid = !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && !location.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && (Int(maximumAgeMinutes) ?? 0) >= 1
        guard baseValid else { return false }
        if kind == .imap {
            let hasEmail = !imapUsername.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            let hasPassword = hasSavedImapSecret
                || !imapPassword.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            return hasEmail && hasPassword
        }
        return true
    }

    private func applyImapPreset(_ preset: MacImapProviderPreset) {
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            name = preset.defaultName
        }
        location = preset.host
        imapMailbox = preset.mailbox
    }

    private func presetPill(for preset: MacImapProviderPreset) -> some View {
        let isSelected = location.trimmingCharacters(in: .whitespacesAndNewlines).lowercased() == preset.host
        let foreground: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white : Color.black
            }
            return colorScheme == .dark ? Color.white.opacity(0.70) : Color.black.opacity(0.68)
        }()
        let fill: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white.opacity(0.20) : Color.black.opacity(0.09)
            }
            return colorScheme == .dark ? Color.white.opacity(0.06) : Color.black.opacity(0.03)
        }()
        let border: Color = {
            if isSelected {
                return colorScheme == .dark ? Color.white.opacity(0.45) : Color.black.opacity(0.28)
            }
            return colorScheme == .dark ? Color.white.opacity(0.14) : Color.black.opacity(0.10)
        }()
        let shape = Capsule(style: .continuous)
        return Button {
            withAnimation(.easeOut(duration: MacDesignTokens.Motion.selection)) {
                applyImapPreset(preset)
            }
        } label: {
            Text(preset.label)
                .font(.system(size: 11.5, weight: isSelected ? .semibold : .medium))
                .foregroundStyle(foreground)
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                .background(shape.fill(fill))
                .overlay(shape.strokeBorder(border, lineWidth: 1))
                .contentShape(shape)
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier("data.sources.imap.preset.\(preset.id)")
    }

    private var imapSecurityBanner: some View {
        let bannerFill = MacDesignColor.success.opacity(colorScheme == .dark ? 0.14 : 0.08)
        let bannerBorder = MacDesignColor.success.opacity(colorScheme == .dark ? 0.30 : 0.22)
        let bannerTextColor = colorScheme == .dark ? Color.white.opacity(0.86) : Color.black.opacity(0.78)
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: "checkmark.shield.fill")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(MacDesignColor.success)
                .padding(.top, 1)
            Text(
                macDataCenterText(
                    "mac.data_sources.form.imap_security_banner",
                    "Read-only IMAP connection. Your app password is encrypted in Vault and never shown in plain text. Verification codes (OTP) and password-reset links are automatically redacted before reaching AI."
                )
            )
            .font(.system(size: 11.5))
            .foregroundStyle(bannerTextColor)
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 10)
        .background(
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .fill(bannerFill)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(bannerBorder, lineWidth: 1)
        }
        .accessibilityIdentifier("data.sources.imap.security_banner")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                MacIconTile(symbol: kind.symbolName, tint: MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 3) {
                    Text(
                        existing == nil
                            ? macDataCenterText("mac.data_sources.editor.new", "New Data Source")
                            : macDataCenterText("mac.data_sources.editor.edit", "Edit Data Source")
                    )
                    .font(.system(size: 19, weight: .semibold))
                    if !kind.locationHint.isEmpty {
                        Text(kind.locationHint)
                            .font(.system(size: 11.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }

            Form {
                TextField(
                    macDataCenterText("mac.web_sources.form.name", "Name"),
                    text: $name
                )
                Picker(
                    macDataCenterText("mac.data_sources.form.kind", "Source Type"),
                    selection: $kind
                ) {
                    ForEach(pickerKinds) { option in
                        Text(option.displayTitle).tag(option)
                    }
                }
                if kind == .imap {
                    LabeledContent(macDataCenterText("mac.data_sources.form.imap_presets", "Quick Presets")) {
                        HStack(spacing: 6) {
                            ForEach(MacImapProviderPreset.all) { preset in
                                presetPill(for: preset)
                            }
                        }
                    }
                }
                HStack {
                    TextField(
                        kind == .imap
                            ? macDataCenterText("mac.data_sources.form.imap_server", "IMAP Server")
                            : macDataCenterText("mac.data_sources.form.location", "Location"),
                        text: $location,
                        prompt: Text(kind.locationPlaceholder)
                    )
                    if kind.isLocalPath {
                        Button(macDataCenterText("mac.data_sources.form.browse", "Browse…")) {
                            let panel = NSOpenPanel()
                            let isDirectory = (kind == .localFolder || kind == .directory || kind == .git)
                            panel.canChooseFiles = !isDirectory
                            panel.canChooseDirectories = isDirectory
                            panel.allowsMultipleSelection = false
                            if panel.runModal() == .OK, let url = panel.url {
                                location = url.path
                            }
                        }
                    }
                }
                if kind == .imap {
                    TextField(
                        macDataCenterText("mac.data_sources.form.imap_username", "Email Address"),
                        text: $imapUsername,
                        prompt: Text("you@gmail.com")
                    )
                    .accessibilityIdentifier("data.sources.imap.username")
                    TextField(
                        macDataCenterText("mac.data_sources.form.imap_mailbox", "Mailbox / Label"),
                        text: $imapMailbox,
                        prompt: Text("INBOX")
                    )
                    .accessibilityIdentifier("data.sources.imap.mailbox")
                    SecureField(
                        macDataCenterText("mac.data_sources.form.imap_password", "App Password"),
                        text: $imapPassword,
                        prompt: Text(
                            hasSavedImapSecret
                                ? macDataCenterText("mac.data_sources.form.imap_password_saved", "Saved in encrypted Vault (leave blank to keep)")
                                : "xxxx xxxx xxxx xxxx"
                        )
                    )
                    .accessibilityIdentifier("data.sources.imap.password")
                }
                Picker(
                    macDataCenterText("mac.data_center.policy.label", "Default access policy"),
                    selection: $policy
                ) {
                    ForEach(MacDataSourceAccessPolicy.allCases) { option in
                        Text(option.title).tag(option)
                    }
                }
                LabeledContent(macDataCenterText("mac.data_sources.form.freshness", "Freshness (minutes)")) {
                    TextField("60", text: $maximumAgeMinutes)
                        .textFieldStyle(.roundedBorder)
                        .frame(width: 84)
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)

            if kind == .imap {
                imapSecurityBanner
            }

            HStack {
                Spacer()
                Button(macDataCenterText("Cancel", "Cancel"), action: cancel)
                    .keyboardShortcut(.cancelAction)
                Button(macDataCenterText("Save", "Save")) {
                    let trimmedMailbox = imapMailbox.trimmingCharacters(in: .whitespacesAndNewlines)
                    let trimmedPassword = imapPassword.trimmingCharacters(in: .whitespacesAndNewlines)
                    save(
                        name.trimmingCharacters(in: .whitespacesAndNewlines),
                        kind,
                        location.trimmingCharacters(in: .whitespacesAndNewlines),
                        policy,
                        max(1, Int(maximumAgeMinutes) ?? 60),
                        kind == .imap ? imapUsername.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                        kind == .imap ? (trimmedMailbox.isEmpty ? "INBOX" : trimmedMailbox) : nil,
                        kind == .imap && !trimmedPassword.isEmpty ? trimmedPassword : nil
                    )
                }
                .keyboardShortcut(.return, modifiers: .command)
                .buttonStyle(.nolaProminent)
                .disabled(!canSave)
            }
        }
        .padding(22)
        .frame(minWidth: 500, idealWidth: 560, maxWidth: 640, minHeight: kind == .imap ? 540 : 360)
        .background(MacDesignColor.canvas)
    }
}

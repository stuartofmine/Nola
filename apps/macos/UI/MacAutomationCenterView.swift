// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Creates and manages scheduled local CLI agent runs.

import AppKit
import Combine
import SwiftUI

final class MacAutomationCenterNavigationState: ObservableObject {
    @Published var showsRunHistory = false
    @Published var searchText = ""
    @Published var selectedFilter: MacAutomationFilter = .all

    func showRunHistory() { showsRunHistory = true }
    func showAutomations() { showsRunHistory = false }
}

struct MacAutomationCenterView: View {
    @State private var store: MacAutomationStore
    @State private var activityStore: MacActivityStore
    @State private var editingAutomation: MacAutomation?
    @State private var pendingDeletion: MacAutomation?
    @State private var presentsEditor = false
    @State private var pendingAuthorizationAutomation: MacAutomation?
    @State private var authorizingAutomation: MacAutomation?
    private var searchText: String {
        get { navigation.searchText }
        nonmutating set { navigation.searchText = newValue }
    }
    private var selectedFilter: MacAutomationFilter { navigation.selectedFilter }
    @StateObject private var navigation: MacAutomationCenterNavigationState
    @Environment(\.openWindow) private var openWindow
    let navigationAction: (() -> Void)?

    init(
        navigationAction: (() -> Void)? = nil,
        navigation: MacAutomationCenterNavigationState = MacAutomationCenterNavigationState(),
        store: MacAutomationStore? = nil,
        activityStore: MacActivityStore? = nil
    ) {
        self.navigationAction = navigationAction
        _store = State(initialValue: store ?? .shared)
        _activityStore = State(initialValue: activityStore ?? .shared)
        _navigation = StateObject(wrappedValue: navigation)
    }

    var body: some View {
        VStack(spacing: 0) {
            if navigation.showsRunHistory {
                MacActivityCenterView(
                    navigationAction: navigation.showAutomations,
                    automationOnly: true
                )
            } else {
                VStack(spacing: 0) {
                    MacPageHeader(
                        LocalizedStringKey(String(localized: "Automations", table: "AutomationCenter")),
                        symbol: "clock.arrow.circlepath",
                        navigationAction: navigationAction
                    ) {
                        Text(String(localized: "Recurring work, explicit workspaces, and visible run history", table: "AutomationCenter"))
                    } actions: {
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) {
                                runHistoryButton(compact: false)
                                if !store.automations.isEmpty {
                                    newAutomationButton(compact: false)
                                }
                            }

                            HStack(spacing: 6) {
                                runHistoryButton(compact: true)
                                if !store.automations.isEmpty {
                                    newAutomationButton(compact: true)
                                }
                            }
                        }
                    }

                    if let errorMessage = store.errorMessage {
                        MacInlineNotice(
                            title: String(localized: "Automation Error", table: "AutomationCenter"),
                            message: errorMessage,
                            kind: .failure,
                            dismiss: { store.errorMessage = nil }
                        )
                        .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                        .padding(.vertical, MacDesignTokens.Spacing.sm)
                        .transition(.opacity.combined(with: .move(edge: .top)))
                    }

                    if store.automations.isEmpty {
                        automationEmptyState
                    } else {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 16) {
                                MacAutomationFilterBar(
                                    searchText: $navigation.searchText,
                                    selectedFilter: $navigation.selectedFilter,
                                    totalCount: store.automations.count,
                                    enabledCount: store.automations.filter(\.isEnabled).count,
                                    runningCount: store.runningAutomationIDs.count,
                                    visibleCount: visibleAutomations.count
                                )

                                if visibleAutomations.isEmpty {
                                    MacEmptyState(
                                        LocalizedStringKey(String(localized: "No Matching Automations", table: "AutomationCenter")),
                                        description: LocalizedStringKey(String(localized: "Try another name, prompt, workspace, or status filter.", table: "AutomationCenter")),
                                        symbol: "line.3.horizontal.decrease.circle"
                                    ) {
                                        Button(String(localized: "Reset Filters", table: "AutomationCenter")) {
                                            searchText = ""
                                            navigation.selectedFilter = .all
                                        }
                                        .buttonStyle(MacActionButtonStyle())
                                    }
                                    .frame(maxWidth: .infinity)
                                    .padding(.vertical, 28)
                                } else {
                                    ForEach(visibleAutomations) { automation in
                                        automationRow(automation)
                                    }
                                }
                            }
                            .padding(.horizontal, MacDesignTokens.Spacing.xxl)
                            .padding(.vertical, MacDesignTokens.Spacing.xl)
                            .frame(maxWidth: MacDesignTokens.Layout.contentWidth)
                            .frame(maxWidth: .infinity)
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MacPageBackground())
        .sheet(isPresented: $presentsEditor, onDismiss: {
            if let pending = pendingAuthorizationAutomation {
                pendingAuthorizationAutomation = nil
                authorizingAutomation = pending
            }
        }) {
            MacAutomationEditor(automation: editingAutomation, saveError: store.errorMessage) { automation in
                let saved = await store.upsertAsync(automation)
                if saved {
                    if automation.needsAuthorization {
                        pendingAuthorizationAutomation = store.automations.first(where: { $0.id == automation.id }) ?? automation
                    }
                    presentsEditor = false
                }
                return saved
            } cancel: {
                store.errorMessage = nil
                presentsEditor = false
            }
        }
        .sheet(item: $authorizingAutomation) { automation in
            MacAutomationAuthorizationSheet(
                automation: automation,
                saveError: store.errorMessage
            ) { authorized in
                let saved = await store.upsertAsync(authorized)
                if saved {
                    authorizingAutomation = nil
                }
                return saved
            } cancel: {
                store.errorMessage = nil
                authorizingAutomation = nil
            }
        }
        .confirmationDialog(
            String(localized: "Delete Automation?", table: "AutomationCenter"),
            isPresented: Binding(
                get: { pendingDeletion != nil },
                set: { if !$0 { pendingDeletion = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button(String(localized: "Delete", table: "AutomationCenter"), role: .destructive) {
                if let target = pendingDeletion {
                    Task { await store.deleteAsync(target) }
                }
                pendingDeletion = nil
            }
            Button(String(localized: "Cancel", table: "AutomationCenter"), role: .cancel) { pendingDeletion = nil }
        } message: {
            Text(String(localized: "This removes the schedule and its future runs. Existing run history is kept.", table: "AutomationCenter"))
        }
        .task {
            if store.errorMessage != nil {
                store.reloadFromStore()
            }
            await MacPlatformDataService.shared.refresh()
            await MacWebSourceStore.shared.refreshDueSources()
        }
        .animation(.easeOut(duration: 0.18), value: store.errorMessage)
    }

    private var visibleAutomations: [MacAutomation] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        return store.automations.filter { automation in
            let matchesQuery = query.isEmpty
                || automation.name.localizedCaseInsensitiveContains(query)
                || automation.prompt.localizedCaseInsensitiveContains(query)
                || automation.workspacePath.localizedCaseInsensitiveContains(query)
            let matchesFilter: Bool
            switch selectedFilter {
            case .all:
                matchesFilter = true
            case .enabled:
                matchesFilter = automation.isEnabled
            case .paused:
                matchesFilter = !automation.isEnabled
            case .running:
                matchesFilter = store.runningAutomationIDs.contains(automation.id)
            }
            return matchesQuery && matchesFilter
        }
    }

    private var automationEmptyState: some View {
        MacEmptyState(
            LocalizedStringKey(String(localized: "No Automations", table: "AutomationCenter")),
            description: LocalizedStringKey(String(localized: "Schedule a prompt to run daily or weekly in a selected workspace.", table: "AutomationCenter")),
            symbol: "clock.badge.checkmark"
        ) {
            Button {
                editingAutomation = nil
                store.errorMessage = nil
                presentsEditor = true
            } label: {
                Label(String(localized: "New Automation", table: "AutomationCenter"), systemImage: "plus")
            }
            .buttonStyle(.nolaProminent)
        }
    }

    private func runHistoryButton(compact: Bool) -> some View {
        Button(action: navigation.showRunHistory) {
            if compact {
                Image(systemName: "clock.arrow.circlepath")
                    .accessibilityLabel(String(localized: "Run History", table: "AutomationCenter"))
            } else {
                Label(String(localized: "Run History", table: "AutomationCenter"), systemImage: "clock.arrow.circlepath")
            }
        }
        .help(String(localized: "Run History", table: "AutomationCenter"))
    }

    private func newAutomationButton(compact: Bool) -> some View {
        Button {
            editingAutomation = nil
            store.errorMessage = nil
            presentsEditor = true
        } label: {
            if compact {
                Image(systemName: "plus")
                    .accessibilityLabel(String(localized: "New Automation", table: "AutomationCenter"))
            } else {
                Label(String(localized: "New Automation", table: "AutomationCenter"), systemImage: "plus")
            }
        }
        .buttonStyle(.nolaProminent)
        .help(String(localized: "New Automation", table: "AutomationCenter"))
    }

    private func automationRow(_ automation: MacAutomation) -> some View {
        let latestRun = activityStore.entries.first {
            $0.kind == .automation && $0.automationIdentity?.definitionID == automation.id
        }
        let isRunning = store.runningAutomationIDs.contains(automation.id)
        let runningDetail = store.runningAutomationDetails[automation.id]
        return VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                MacIconTile(
                    symbol: frequencySymbol(for: automation.frequency),
                    tint: automation.isEnabled ? MacDesignColor.brand : Color.secondary
                )

                VStack(alignment: .leading, spacing: 4) {
                    Text(automation.name)
                        .font(.system(size: 14, weight: .semibold))
                        .lineLimit(2)
                    Label(automation.scheduleDescription, systemImage: "calendar.badge.clock")
                        .font(.system(size: 12, weight: .medium))
                        .foregroundStyle(automation.isEnabled ? MacDesignColor.brand : Color.secondary)
                }

                Spacer(minLength: 12)

                HStack(spacing: 8) {
                    if automation.needsAuthorization {
                        Text(String(localized: "Pending approval", table: "AutomationCenter"))
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(MacDesignColor.warning)
                    } else {
                        Text(
                            automation.isEnabled
                                ? String(localized: "Enabled", table: "AutomationCenter")
                                : String(localized: "Paused", table: "AutomationCenter")
                        )
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(automation.isEnabled ? MacDesignColor.success : Color.secondary)
                    }

                    Toggle(
                        String(localized: "Enabled", table: "AutomationCenter"),
                        isOn: Binding(
                            get: { automation.isEnabled && !automation.needsAuthorization },
                            set: { enabled in
                                if enabled && automation.needsAuthorization {
                                    store.errorMessage = nil
                                    authorizingAutomation = automation
                                } else {
                                    Task { await store.setEnabledAsync(enabled, for: automation) }
                                }
                            }
                        )
                    )
                    .toggleStyle(.macSwitchControl)
                    .accessibilityLabel(String(localized: "Enabled", table: "AutomationCenter"))
                }
                .fixedSize()
            }

            Text(automation.prompt)
                .font(.system(size: 14))
                .foregroundStyle(.secondary)
                .lineSpacing(2)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)

            automationMetadata(automation)

            if isRunning {
                MacAutomationLiveRunStatus(detail: runningDetail)
                HStack {
                    Spacer()
                    automationManagementActions(automation, isRunning: true)
                }
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) {
                        automationRunState(
                            automation,
                            latestStatusTitle: latestRun?.status.title,
                            latestRunCompleted: latestRun?.status.isSuccessful == true,
                            latestFinishedAt: latestRun?.finishedAt,
                            isRunning: false,
                            runningDetail: nil
                        )
                        Spacer(minLength: 8)
                        automationManagementActions(automation, isRunning: false)
                        if automation.needsAuthorization {
                            authorizeButton(automation)
                        } else {
                            runNowButton(automation, isRunning: false)
                        }
                    }
                    VStack(alignment: .leading, spacing: 9) {
                        automationRunState(
                            automation,
                            latestStatusTitle: latestRun?.status.title,
                            latestRunCompleted: latestRun?.status.isSuccessful == true,
                            latestFinishedAt: latestRun?.finishedAt,
                            isRunning: false,
                            runningDetail: nil
                        )
                        HStack {
                            Spacer()
                            automationManagementActions(automation, isRunning: false)
                            if automation.needsAuthorization {
                                authorizeButton(automation)
                            } else {
                                runNowButton(automation, isRunning: false)
                            }
                        }
                    }
                }
            }
        }
        .padding(16)
        .macPanel()
        .accessibilityIdentifier("mac.automation.card.\(automation.id.uuidString)")
    }

    private func frequencySymbol(for frequency: MacAutomation.Frequency) -> String {
        switch frequency {
        case .hourly, .every30m, .every15m, .every5m:
            return "clock.arrow.circlepath"
        case .daily, .weekdays:
            return "sun.max"
        case .customCron:
            return "terminal"
        case .manual:
            return "bolt.horizontal.circle"
        case .weekly, .monthly:
            return "calendar.badge.clock"
        }
    }

    private func metadataLabel(_ title: String, symbol: String) -> some View {
        Label(title, systemImage: symbol)
            .lineLimit(1)
            .padding(.horizontal, 8)
            .padding(.vertical, 5)
            .background(Color.primary.opacity(0.035), in: Capsule())
    }

    private func automationMetadata(_ automation: MacAutomation) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) {
                if let format = automation.format, format != .agent {
                    metadataLabel(format.title, symbol: format.symbol)
                }
                if let skillID = automation.skillID {
                    metadataLabel(skillID.localizedTitle, symbol: "sparkles")
                }
                if let dependencies = automation.dataDependencyDescription {
                    metadataLabel(dependencies, symbol: "square.stack.3d.up")
                }
                if automation.effectiveRunWhenDataChanges {
                    metadataLabel(String(localized: "On data change", table: "AutomationCenter"), symbol: "bolt.fill")
                }
                if let channel = automation.notifyChannelId?.trimmingCharacters(in: .whitespacesAndNewlines), !channel.isEmpty {
                    metadataLabel(channel, symbol: "bell.badge")
                }
                ForEach(approvedCapabilityDomains(for: automation)) { capability in
                    metadataLabel(capability.title, symbol: capability.symbol)
                }
                metadataLabel(automation.workspacePath, symbol: "folder")
                    .truncationMode(.middle)
                    .help(automation.workspacePath)
            }

            FlowLayout(spacing: 6) {
                if let format = automation.format, format != .agent {
                    metadataLabel(format.title, symbol: format.symbol)
                }
                if let skillID = automation.skillID {
                    metadataLabel(skillID.localizedTitle, symbol: "sparkles")
                }
                if let dependencies = automation.dataDependencyDescription {
                    metadataLabel(dependencies, symbol: "square.stack.3d.up")
                }
                if automation.effectiveRunWhenDataChanges {
                    metadataLabel(String(localized: "On data change", table: "AutomationCenter"), symbol: "bolt.fill")
                }
                if let channel = automation.notifyChannelId?.trimmingCharacters(in: .whitespacesAndNewlines), !channel.isEmpty {
                    metadataLabel(channel, symbol: "bell.badge")
                }
                ForEach(approvedCapabilityDomains(for: automation)) { capability in
                    metadataLabel(capability.title, symbol: capability.symbol)
                }
                metadataLabel(automation.workspacePath, symbol: "folder")
                    .truncationMode(.middle)
                    .help(automation.workspacePath)
            }
        }
        .font(.system(size: 10.5, weight: .medium))
        .foregroundStyle(.secondary)
    }

    private func approvedCapabilityDomains(for automation: MacAutomation) -> [MacAutomationCapabilityDomain] {
        guard let raw = automation.approvedCapabilities, !raw.isEmpty else { return [] }
        let set = Set(raw)
        return MacAutomationCapabilityDomain.allCases.filter { set.contains($0.rawValue) }
    }

    private func automationManagementActions(_ automation: MacAutomation, isRunning: Bool) -> some View {
        HStack(spacing: 4) {
            Button {
                editingAutomation = automation
                store.errorMessage = nil
                presentsEditor = true
            } label: {
                Image(systemName: "square.and.pencil")
                    .font(.system(size: 12, weight: .medium))
            }
            .macToolbarIcon()
            .disabled(isRunning)
            .help(String(localized: "Edit", table: "AutomationCenter"))
            .accessibilityLabel(String(localized: "Edit", table: "AutomationCenter"))

            Menu {
                Button(String(localized: "View Run History", table: "AutomationCenter"), action: navigation.showRunHistory)
                if let logURL = store.revealLog(automation) {
                    Button(String(localized: "Reveal Log in Finder", table: "AutomationCenter")) {
                        NSWorkspace.shared.activateFileViewerSelecting([logURL])
                    }
                }
                Divider()
                Button(String(localized: "Delete", table: "AutomationCenter"), role: .destructive) {
                    pendingDeletion = automation
                }
                .disabled(isRunning)
            } label: {
                Image(systemName: "ellipsis")
            }
            .menuStyle(MacToolbarMenuStyle())
            .accessibilityLabel(String(localized: "More", table: "AutomationCenter"))
            .help(String(localized: "View Run History", table: "AutomationCenter") + " · " + String(localized: "Delete", table: "AutomationCenter"))
        }
    }

    @ViewBuilder
    private func automationRunState(
        _ automation: MacAutomation,
        latestStatusTitle: String?,
        latestRunCompleted: Bool,
        latestFinishedAt: Date?,
        isRunning: Bool,
        runningDetail: String?
    ) -> some View {
        HStack(spacing: 9) {
            runStatus(
                latestStatusTitle: latestStatusTitle,
                latestRunCompleted: latestRunCompleted,
                latestFinishedAt: latestFinishedAt,
                isRunning: isRunning,
                runningDetail: runningDetail
            )
            nextRun(automation, isRunning: isRunning)
        }
    }

    @ViewBuilder
    private func runStatus(
        latestStatusTitle: String?,
        latestRunCompleted: Bool,
        latestFinishedAt: Date?,
        isRunning: Bool,
        runningDetail: String?
    ) -> some View {
        if isRunning {
            MacAutomationLiveRunStatus(detail: runningDetail)
        } else if let latestStatusTitle {
            Label(
                latestStatusTitle,
                systemImage: latestRunCompleted
                    ? "checkmark.circle.fill"
                    : "exclamationmark.triangle.fill"
            )
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(latestRunCompleted ? MacDesignColor.success : MacDesignColor.warning)
            if let latestFinishedAt {
                Text(latestFinishedAt, style: .relative)
                    .font(.system(size: 13))
                    .foregroundStyle(.secondary)
            }
        }
    }

    @ViewBuilder
    private func nextRun(_ automation: MacAutomation, isRunning: Bool) -> some View {
        if let nextRun = store.nextRun(for: automation), automation.isEnabled, !isRunning {
            Label {
                Text(nextRun, style: .relative)
            } icon: {
                Image(systemName: "clock")
            }
            .font(.system(size: 13, weight: .medium))
            .foregroundStyle(.secondary)
        }
    }

    private func authorizeButton(_ automation: MacAutomation) -> some View {
        Button {
            store.errorMessage = nil
            authorizingAutomation = automation
        } label: {
            Label(String(localized: "Authorize", table: "AutomationCenter"), systemImage: "checkmark.shield")
        }
        .buttonStyle(.nolaProminent)
        .controlSize(.regular)
    }

    private func runNowButton(_ automation: MacAutomation, isRunning: Bool) -> some View {
        Button { Task { await store.runNowAsync(automation) } } label: {
            Label(String(localized: "Run Now", table: "AutomationCenter"), systemImage: "play.fill")
        }
        .buttonStyle(.nolaProminent)
        .controlSize(.regular)
        .disabled(isRunning)
    }
}

struct MacAutomationLiveRunStatus: View {
    let detail: String?
    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            MacBreathingStatusLight(diameter: 22, dotScale: 0.85)

            VStack(alignment: .leading, spacing: 2) {
                Text(String(localized: "Running", table: "AutomationCenter"))
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                if let detail, !detail.isEmpty {
                    Text(detail)
                        .font(.system(size: 13))
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true)
                        .transaction { transaction in
                            transaction.animation = nil
                        }
                }
            }
            Spacer(minLength: 8)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
        .accessibilityElement(children: .combine)
    }
}

private struct FlowLayout: Layout {
    let spacing: CGFloat

    func sizeThatFits(
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) -> CGSize {
        arrange(proposal: proposal, subviews: subviews).size
    }

    func placeSubviews(
        in bounds: CGRect,
        proposal: ProposedViewSize,
        subviews: Subviews,
        cache: inout ()
    ) {
        let result = arrange(proposal: ProposedViewSize(width: bounds.width, height: proposal.height), subviews: subviews)
        let itemProposal = bounds.width.isFinite
            ? ProposedViewSize(width: bounds.width, height: nil)
            : .unspecified
        for (index, point) in result.points.enumerated() {
            subviews[index].place(at: CGPoint(x: bounds.minX + point.x, y: bounds.minY + point.y), proposal: itemProposal)
        }
    }

    private func arrange(proposal: ProposedViewSize, subviews: Subviews) -> (size: CGSize, points: [CGPoint]) {
        let maximumWidth = proposal.width ?? .infinity
        let itemProposal = maximumWidth.isFinite
            ? ProposedViewSize(width: maximumWidth, height: nil)
            : .unspecified
        var points: [CGPoint] = []
        var x: CGFloat = 0
        var y: CGFloat = 0
        var rowHeight: CGFloat = 0
        var contentWidth: CGFloat = 0

        for subview in subviews {
            let size = subview.sizeThatFits(itemProposal)
            if x > 0, x + size.width > maximumWidth {
                contentWidth = max(contentWidth, x - spacing)
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            points.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
        }
        contentWidth = max(contentWidth, max(0, x - spacing))
        return (CGSize(width: min(maximumWidth, contentWidth), height: y + rowHeight), points)
    }
}

private enum MacAutomationCapabilityDomain: String, CaseIterable, Identifiable {
    case files
    case shell
    case network
    case mcp
    case browserDesktop = "browser_desktop"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .files:
            return String(localized: "Files", table: "AutomationCenter")
        case .shell:
            return String(localized: "Shell", table: "AutomationCenter")
        case .network:
            return String(localized: "Network", table: "AutomationCenter")
        case .mcp:
            return String(localized: "MCP", table: "AutomationCenter")
        case .browserDesktop:
            return String(localized: "Browser & Desktop", table: "AutomationCenter")
        }
    }

    var symbol: String {
        switch self {
        case .files: return "doc.text"
        case .shell: return "terminal"
        case .network: return "network"
        case .mcp: return "puzzlepiece.extension"
        case .browserDesktop: return "macwindow"
        }
    }

    static func defaults(for format: MacAutomation.Format) -> Set<Self> {
        switch format {
        case .script:
            return [.shell, .files]
        case .webhook, .html, .search, .rss, .json, .icalendar:
            return [.network]
        case .dataSource:
            return [.files, .network]
        case .agent, .file, .folder, .reminder, .prompt, .conversation, .assistant, .custom:
            return [.files]
        }
    }
}

enum MacAutomationEditorValidation {
    static func message(
        name: String,
        prompt: String,
        workspacePath: String,
        validatesDataAge: Bool,
        maximumDataAge: String,
        timeoutMinutes: String,
        retryCount: String,
        frequency: MacAutomation.Frequency = .daily,
        cron: String = "",
        authorizationApproved: Bool = true
    ) -> String? {
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return String(localized: "Enter an automation name to continue.", table: "AutomationCenter")
        }
        if prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return String(localized: "Enter an agent prompt to continue.", table: "AutomationCenter")
        }
        if frequency == .customCron && !MacAutomation.isValidCronExpression(cron) {
            return String(localized: "Enter a valid 5-field Cron expression.", table: "AutomationCenter")
        }
        if workspacePath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            return String(localized: "Choose a workspace to continue.", table: "AutomationCenter")
        }
        _ = authorizationApproved
        if validatesDataAge {
            guard let maximumAge = Int(maximumDataAge), (5...10_080).contains(maximumAge) else {
                return String(localized: "Maximum data age must be between 5 and 10,080 minutes.", table: "AutomationCenter")
            }
        }
        guard let timeout = Int(timeoutMinutes), (1...720).contains(timeout) else {
            return String(localized: "Timeout must be between 1 and 720 minutes.", table: "AutomationCenter")
        }
        guard let retries = Int(retryCount), (0...3).contains(retries) else {
            return String(localized: "Retries must be between 0 and 3.", table: "AutomationCenter")
        }
        return nil
    }
}

@MainActor
final class MacAutomationSaveSubmissionGate {
    private(set) var isSaving = false

    @discardableResult
    func run(_ action: @escaping () async -> Bool) async -> Bool {
        guard !isSaving else { return false }
        isSaving = true
        defer { isSaving = false }
        return await action()
    }
}

private struct MacAutomationEditor: View {
    let existing: MacAutomation?
    let saveError: String?
    let save: (MacAutomation) async -> Bool
    let cancel: () -> Void

    @State private var name: String
    @State private var draftID: UUID
    @State private var format: MacAutomation.Format
    @State private var prompt: String
    @State private var frequency: MacAutomation.Frequency
    @State private var cron: String
    @State private var notifyChannelId: String
    @State private var weekday: Int
    @State private var time: Date
    @State private var workspacePath: String
    @State private var approvedCapabilities: Set<MacAutomationCapabilityDomain>
    @State private var capabilitiesCustomized: Bool
    @State private var webSourceStore = MacWebSourceStore.shared
    @State private var contextSources: Set<MacAutomation.ContextSource>
    @State private var selectedWebSourceIDs: Set<UUID>
    @State private var maximumDataAge: String
    @State private var timeoutMinutes: String
    @State private var retryCount: String
    @State private var runWhenDataChanges: Bool
    @State private var selectedSkillID: MacBuiltInSkillID?
    @State private var activeSkills: [MacBuiltInSkillDescriptor] = []
    @State private var skillLoadError: String?
    @State private var initialEditorValues: [String]?
    @State private var showsDiscardConfirmation = false
    @State private var isSaving = false
    @State private var saveGate = MacAutomationSaveSubmissionGate()
    @FocusState private var nameFocused: Bool

    init(
        automation: MacAutomation?,
        saveError: String? = nil,
        save: @escaping (MacAutomation) async -> Bool,
        cancel: @escaping () -> Void
    ) {
        existing = automation
        self.saveError = saveError
        self.save = save
        self.cancel = cancel
        _draftID = State(initialValue: automation?.id ?? UUID())
        let calendar = Calendar.current
        let components = DateComponents(hour: automation?.hour ?? 9, minute: automation?.minute ?? 0)
        _name = State(initialValue: automation?.name ?? "")
        _format = State(initialValue: automation?.effectiveFormat ?? .agent)
        _prompt = State(initialValue: automation?.prompt ?? "")
        _frequency = State(initialValue: automation?.frequency ?? .daily)
        _cron = State(initialValue: automation?.cron ?? "")
        _notifyChannelId = State(initialValue: automation?.notifyChannelId ?? "")
        _weekday = State(initialValue: automation?.weekday ?? 1)
        _time = State(initialValue: calendar.date(from: components) ?? Date())
        _workspacePath = State(
            initialValue: automation?.workspacePath
                ?? MacSecurityScopedBookmarkStore.shared.restoreWorkspace()?.path
                ?? MacAppEnvironment.shared.scratchWorkspaceURL.path
        )
        let resolvedFormat = automation?.effectiveFormat ?? .agent
        if let existingCapabilities = automation?.approvedCapabilities, !existingCapabilities.isEmpty {
            _approvedCapabilities = State(initialValue: Set(existingCapabilities.compactMap(MacAutomationCapabilityDomain.init(rawValue:))))
            _capabilitiesCustomized = State(initialValue: true)
        } else {
            _approvedCapabilities = State(initialValue: MacAutomationCapabilityDomain.defaults(for: resolvedFormat))
            _capabilitiesCustomized = State(initialValue: automation != nil)
        }
        _contextSources = State(initialValue: automation?.contextSources ?? [.personalData, .webSources])
        _selectedWebSourceIDs = State(initialValue: automation?.webSourceIDs
            ?? Set(MacWebSourceStore.shared.sources.filter(\.isEnabled).map(\.id)))
        _maximumDataAge = State(initialValue: String(automation?.effectiveMaximumDataAgeMinutes ?? 60))
        _timeoutMinutes = State(initialValue: String(automation?.effectiveTimeoutMinutes ?? 30))
        _retryCount = State(initialValue: String(automation?.effectiveRetryCount ?? 0))
        _runWhenDataChanges = State(initialValue: automation?.effectiveRunWhenDataChanges ?? false)
        _selectedSkillID = State(initialValue: automation?.skillID)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                MacIconTile(symbol: existing == nil ? "clock.badge.plus" : "clock.arrow.circlepath", tint: MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 3) {
                    Text(existing == nil
                        ? String(localized: "New Automation", table: "AutomationCenter")
                        : String(localized: "Edit Automation", table: "AutomationCenter"))
                        .font(.system(size: 19, weight: .semibold))
                    Text(String(localized: "Define what runs, when it runs, and which data it may use.", table: "AutomationCenter"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                }
            }

            Form {
                TextField(String(localized: "Name", table: "AutomationCenter"), text: $name)
                    .focused($nameFocused)
                Picker(String(localized: "Type", table: "AutomationCenter"), selection: $format) {
                    ForEach(formatOptions) { option in
                        Text(option.title).tag(option)
                    }
                }
                TextField(String(localized: "Agent prompt", table: "AutomationCenter"), text: $prompt, axis: .vertical)
                    .lineLimit(4...10)
                Picker(String(localized: "Skill", table: "AutomationCenter"), selection: $selectedSkillID) {
                    Text(String(localized: "Automatic", table: "AutomationCenter")).tag(Optional<MacBuiltInSkillID>.none)
                    ForEach(activeSkills) { descriptor in
                        Text(descriptor.title).tag(Optional(descriptor.id))
                    }
                }
                if let skillLoadError {
                    Label(skillLoadError, systemImage: "exclamationmark.triangle.fill")
                        .font(.caption)
                        .foregroundStyle(.orange)
                }
                Picker(String(localized: "Frequency", table: "AutomationCenter"), selection: $frequency) {
                    ForEach(MacAutomation.Frequency.allCases) { frequency in
                        Text(frequency.title).tag(frequency)
                    }
                }
                if frequency == .weekly {
                    Picker(String(localized: "Weekday", table: "AutomationCenter"), selection: $weekday) {
                        ForEach(Array(MacAutomation.weekdayNames.enumerated()), id: \.offset) { index, title in
                            Text(title).tag(index)
                        }
                    }
                }
                if frequency.needsTime {
                    DatePicker(String(localized: "Time", table: "AutomationCenter"), selection: $time, displayedComponents: .hourAndMinute)
                }
                if frequency == .customCron {
                    TextField(
                        String(localized: "5-field Cron expression", table: "AutomationCenter"),
                        text: $cron,
                        prompt: Text("*/10 * * * *")
                    )
                }
                if frequency == .manual || format == .webhook {
                    Text(String(localized: "External systems can trigger via POST /api/automations/{id}/trigger.", table: "AutomationCenter"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                TextField(
                    String(localized: "Notify channel ID", table: "AutomationCenter"),
                    text: $notifyChannelId
                )
                Toggle(String(localized: "Run when selected data changes", table: "AutomationCenter"), isOn: $runWhenDataChanges)
                    .toggleStyle(.macSwitch)
                HStack {
                    TextField(String(localized: "Workspace", table: "AutomationCenter"), text: $workspacePath)
                    Button {
                        Task {
                            if let url = await MacSecurityScopedBookmarkStore.shared.chooseWorkspace() {
                                workspacePath = url.path
                            }
                        }
                    } label: {
                        Label(String(localized: "Choose…", table: "AutomationCenter"), systemImage: "folder")
                    }
                }

                Section(String(localized: "Execution Authorization", table: "AutomationCenter")) {
                    Text(String(localized: "Select the capabilities this scheduled task is allowed to use when running unattended.", table: "AutomationCenter"))
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    ForEach(MacAutomationCapabilityDomain.allCases) { capability in
                        Toggle(isOn: Binding(
                            get: { approvedCapabilities.contains(capability) },
                            set: { enabled in
                                capabilitiesCustomized = true
                                if enabled {
                                    approvedCapabilities.insert(capability)
                                } else {
                                    approvedCapabilities.remove(capability)
                                }
                            }
                        )) {
                            Label(capability.title, systemImage: capability.symbol)
                        }
                        .toggleStyle(.checkbox)
                    }
                }

                Section(String(localized: "Data", table: "AutomationCenter")) {
                    ForEach(MacAutomation.ContextSource.allCases) { source in
                        Toggle(isOn: Binding(
                            get: { contextSources.contains(source) },
                            set: { enabled in
                                if enabled {
                                    contextSources.insert(source)
                                } else {
                                    contextSources.remove(source)
                                }
                            }
                        )) {
                            Label(source.title, systemImage: source.symbol)
                        }
                        .toggleStyle(.checkbox)
                    }

                    if !contextSources.isEmpty {
                        LabeledContent(String(localized: "Maximum data age", table: "AutomationCenter")) {
                            HStack(spacing: 6) {
                                TextField("60", text: $maximumDataAge)
                                    .textFieldStyle(.roundedBorder)
                                    .frame(width: 72)
                                Text(String(localized: "minutes", table: "AutomationCenter"))
                                    .foregroundStyle(.secondary)
                            }
                        }
                    }

                    if contextSources.contains(.webSources) {
                        if webSourceStore.sources.filter(\.isEnabled).isEmpty {
                            Text(String(localized: "No web sources", table: "AutomationCenter"))
                                .foregroundStyle(.secondary)
                        } else {
                            ForEach(webSourceStore.sources.filter(\.isEnabled)) { source in
                                Toggle(source.name, isOn: Binding(
                                    get: { selectedWebSourceIDs.contains(source.id) },
                                    set: { enabled in
                                        if enabled {
                                            selectedWebSourceIDs.insert(source.id)
                                        } else {
                                            selectedWebSourceIDs.remove(source.id)
                                        }
                                    }
                                ))
                                .toggleStyle(.checkbox)
                            }
                        }
                    }
                }

                Section(String(localized: "Reliability", table: "AutomationCenter")) {
                    LabeledContent(String(localized: "Timeout", table: "AutomationCenter")) {
                        HStack(spacing: 8) {
                            let currentTimeout = Int(timeoutMinutes) ?? 30
                            Text("\(currentTimeout) \(String(localized: "minutes", table: "AutomationCenter"))")
                                .monospacedDigit()
                                .foregroundStyle(.primary)
                            Stepper(
                                String(localized: "Timeout", table: "AutomationCenter"),
                                value: Binding(
                                    get: { min(max(Int(timeoutMinutes) ?? 30, 1), 720) },
                                    set: { timeoutMinutes = String($0) }
                                ),
                                in: 1...720,
                                step: 5
                            )
                            .labelsHidden()
                        }
                    }
                    LabeledContent(String(localized: "Retries after failure", table: "AutomationCenter")) {
                        HStack(spacing: 8) {
                            let currentRetries = Int(retryCount) ?? 0
                            Text("\(currentRetries)")
                                .monospacedDigit()
                                .foregroundStyle(.primary)
                            Stepper(
                                String(localized: "Retries after failure", table: "AutomationCenter"),
                                value: Binding(
                                    get: { min(max(Int(retryCount) ?? 0, 0), 3) },
                                    set: { retryCount = String($0) }
                                ),
                                in: 0...3,
                                step: 1
                            )
                            .labelsHidden()
                        }
                    }
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)
            .onChange(of: format) { _, newFormat in
                if existing == nil && !capabilitiesCustomized {
                    approvedCapabilities = MacAutomationCapabilityDomain.defaults(for: newFormat)
                }
            }

            if let saveError {
                MacInlineNotice(
                    title: String(localized: "Automation Error", table: "AutomationCenter"),
                    message: saveError,
                    kind: .failure
                )
                .accessibilityIdentifier("mac-automation-save-error")
            }
            HStack {
                if let validationMessage {
                    Label(validationMessage, systemImage: "exclamationmark.triangle.fill")
                        .font(.system(size: 10.5))
                        .foregroundStyle(.orange)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: 320, alignment: .leading)
                }
                Spacer()
                if isSaving {
                    ProgressView()
                        .controlSize(.small)
                        .accessibilityIdentifier("mac-automation-saving")
                }
                Button(String(localized: "Cancel", table: "AutomationCenter")) {
                    guard !isSaving else { return }
                    if hasUnsavedChanges { showsDiscardConfirmation = true }
                    else { cancel() }
                }
                    .keyboardShortcut(.cancelAction)
                    .disabled(isSaving)
                Button(String(localized: "Save", table: "AutomationCenter")) {
                    guard canSave, !isSaving else { return }
                    let parts = Calendar.current.dateComponents([.hour, .minute], from: time)
                    let trimmedCron = cron.trimmingCharacters(in: .whitespacesAndNewlines)
                    let trimmedChannel = notifyChannelId.trimmingCharacters(in: .whitespacesAndNewlines)
                    let trimmedPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
                    let orderedCapabilities = MacAutomationCapabilityDomain.allCases
                        .filter { approvedCapabilities.contains($0) }
                        .map(\.rawValue)
                    let newFingerprint = MacAutomation.computeAuthorizationFingerprint(
                        format: format,
                        prompt: trimmedPrompt,
                        workspaceRoot: workspacePath,
                        approvedCapabilities: orderedCapabilities,
                        permissionProfile: existing?.executionSpec?.permissionProfile
                    )
                    let previousFingerprint = existing.map { $0.authorizationFingerprint ?? $0.currentAuthorizationFingerprint }
                    let canPreserveAuthorization = existing != nil
                        && existing?.authorizationApproved == true
                        && (existing?.effectiveFormat != .script || existing?.scriptApproved == true)
                        && previousFingerprint == newFingerprint
                    let payload = MacAutomation(
                        id: draftID,
                        name: name.trimmingCharacters(in: .whitespacesAndNewlines),
                        prompt: trimmedPrompt,
                        frequency: frequency,
                        weekday: weekday,
                        hour: parts.hour ?? 9,
                        minute: parts.minute ?? 0,
                        workspacePath: workspacePath,
                        isEnabled: canPreserveAuthorization ? (existing?.isEnabled ?? true) : false,
                        createdAt: existing?.createdAt ?? .now,
                        contextSources: contextSources,
                        webSourceIDs: selectedWebSourceIDs.intersection(webSourceStore.sources.filter(\.isEnabled).map(\.id)),
                        maximumDataAgeMinutes: Int(maximumDataAge) ?? 60,
                        timeoutMinutes: Int(timeoutMinutes) ?? 30,
                        retryCount: Int(retryCount) ?? 0,
                        runWhenDataChanges: runWhenDataChanges,
                        skillID: selectedSkillID,
                        format: format,
                        cron: frequency == .customCron && !trimmedCron.isEmpty ? trimmedCron : nil,
                        notifyChannelId: trimmedChannel.isEmpty ? nil : trimmedChannel,
                        approvedCapabilities: orderedCapabilities,
                        authorizationApproved: canPreserveAuthorization,
                        scriptApproved: format == .script ? (canPreserveAuthorization ? true : false) : existing?.scriptApproved,
                        authorizationFingerprint: canPreserveAuthorization ? newFingerprint : nil,
                        authorizedAtMs: canPreserveAuthorization ? existing?.authorizedAtMs : nil
                    )
                    isSaving = true
                    Task { @MainActor in
                        _ = await saveGate.run {
                            await save(payload)
                        }
                        isSaving = false
                    }
                }
                .keyboardShortcut(.return, modifiers: .command)
                .buttonStyle(.nolaProminent)
                .disabled(!canSave || isSaving)
            }
        }
        .padding(22)
        .frame(
            minWidth: 520,
            idealWidth: 620,
            maxWidth: 720,
            minHeight: 560,
            idealHeight: 720,
            maxHeight: 820
        )
        .background(MacDesignColor.canvas)
        .task {
            if initialEditorValues == nil { initialEditorValues = editorValues }
            do {
                activeSkills = try await Task.detached(priority: .userInitiated) {
                    try MacBuiltInSkillRegistry.activeDescriptors()
                }.value
                skillLoadError = nil
            } catch {
                skillLoadError = error.localizedDescription
            }
            guard existing == nil else { return }
            await Task.yield()
            nameFocused = true
        }
        .animation(.easeOut(duration: 0.18), value: validationMessage)
        .interactiveDismissDisabled(hasUnsavedChanges || isSaving)
        .confirmationDialog(String(localized: "Discard unsaved changes?"), isPresented: $showsDiscardConfirmation, titleVisibility: .visible) {
            Button(String(localized: "Discard Changes"), role: .destructive, action: cancel)
            Button(String(localized: "Continue Editing"), role: .cancel) {}
        }
    }

    private var formatOptions: [MacAutomation.Format] {
        var options = MacAutomation.Format.editableCases
        if !options.contains(format) {
            options.append(format)
        }
        return options
    }

    private var editorValues: [String] {
        [name, format.rawValue, prompt, String(describing: frequency), cron, notifyChannelId, String(weekday),
         String(Calendar.current.component(.hour, from: time)),
         String(Calendar.current.component(.minute, from: time)), workspacePath,
         approvedCapabilities.map(\.rawValue).sorted().joined(separator: ","),
         contextSources.map { String(describing: $0) }.sorted().joined(separator: ","),
         selectedWebSourceIDs.map(\.uuidString).sorted().joined(separator: ","),
         maximumDataAge, timeoutMinutes, retryCount, String(runWhenDataChanges),
         selectedSkillID.map { String(describing: $0) } ?? ""]
    }

    private var hasUnsavedChanges: Bool {
        initialEditorValues.map { $0 != editorValues } ?? false
    }

    private var canSave: Bool {
        validationMessage == nil
    }

    private var validationMessage: String? {
        MacAutomationEditorValidation.message(
            name: name,
            prompt: prompt,
            workspacePath: workspacePath,
            validatesDataAge: !contextSources.isEmpty,
            maximumDataAge: maximumDataAge,
            timeoutMinutes: timeoutMinutes,
            retryCount: retryCount,
            frequency: frequency,
            cron: cron
        )
    }
}

private struct MacAutomationAuthorizationSheet: View {
    let automation: MacAutomation
    let saveError: String?
    let save: (MacAutomation) async -> Bool
    let cancel: () -> Void

    @State private var approvedCapabilities: Set<MacAutomationCapabilityDomain>
    @State private var isSaving = false
    @State private var saveGate = MacAutomationSaveSubmissionGate()

    init(
        automation: MacAutomation,
        saveError: String? = nil,
        save: @escaping (MacAutomation) async -> Bool,
        cancel: @escaping () -> Void
    ) {
        self.automation = automation
        self.saveError = saveError
        self.save = save
        self.cancel = cancel
        if let existingCapabilities = automation.approvedCapabilities, !existingCapabilities.isEmpty {
            _approvedCapabilities = State(initialValue: Set(existingCapabilities.compactMap(MacAutomationCapabilityDomain.init(rawValue:))))
        } else {
            _approvedCapabilities = State(initialValue: MacAutomationCapabilityDomain.defaults(for: automation.effectiveFormat))
        }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                MacIconTile(symbol: "checkmark.shield.fill", tint: MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 3) {
                    Text(String(localized: "Confirm Execution Authorization", table: "AutomationCenter"))
                        .font(.system(size: 19, weight: .semibold))
                    Text(String(localized: "Review the workspace and capabilities this task may use when running unattended.", table: "AutomationCenter"))
                        .font(.system(size: 11.5))
                        .foregroundStyle(.secondary)
                }
            }

            Form {
                Section(String(localized: "Task", table: "AutomationCenter")) {
                    LabeledContent(String(localized: "Name", table: "AutomationCenter")) {
                        Text(automation.name)
                            .fontWeight(.medium)
                    }
                    LabeledContent(String(localized: "Workspace", table: "AutomationCenter")) {
                        Text(automation.workspacePath)
                            .foregroundStyle(.secondary)
                            .truncationMode(.middle)
                            .lineLimit(1)
                            .help(automation.workspacePath)
                    }
                }

                Section(String(localized: "Execution Authorization", table: "AutomationCenter")) {
                    Text(String(localized: "Select the capabilities this scheduled task is allowed to use when running unattended.", table: "AutomationCenter"))
                        .font(.caption)
                        .foregroundStyle(.secondary)

                    ForEach(MacAutomationCapabilityDomain.allCases) { capability in
                        Toggle(isOn: Binding(
                            get: { approvedCapabilities.contains(capability) },
                            set: { enabled in
                                if enabled {
                                    approvedCapabilities.insert(capability)
                                } else {
                                    approvedCapabilities.remove(capability)
                                }
                            }
                        )) {
                            Label(capability.title, systemImage: capability.symbol)
                        }
                        .toggleStyle(.checkbox)
                    }
                }
            }
            .formStyle(.grouped)
            .scrollContentBackground(.hidden)

            Text(
                String(
                    localized: "Once authorized, future scheduled runs will not require approval again unless task content or permissions change. You can revoke this anytime in Settings › Permissions & Data.",
                    table: "AutomationCenter"
                )
            )
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)

            if let saveError {
                MacInlineNotice(
                    title: String(localized: "Automation Error", table: "AutomationCenter"),
                    message: saveError,
                    kind: .failure
                )
            }

            HStack {
                Spacer()
                if isSaving {
                    ProgressView()
                        .controlSize(.small)
                }
                Button(String(localized: "Later", table: "AutomationCenter")) {
                    guard !isSaving else { return }
                    cancel()
                }
                .keyboardShortcut(.cancelAction)
                .disabled(isSaving)

                Button(String(localized: "Authorize & Enable", table: "AutomationCenter")) {
                    guard !isSaving else { return }
                    let orderedCapabilities = MacAutomationCapabilityDomain.allCases
                        .filter { approvedCapabilities.contains($0) }
                        .map(\.rawValue)
                    var updated = automation
                    updated.approvedCapabilities = orderedCapabilities
                    updated.authorizationApproved = true
                    if updated.effectiveFormat == .script {
                        updated.scriptApproved = true
                    }
                    updated.authorizationFingerprint = updated.currentAuthorizationFingerprint
                    updated.authorizedAtMs = Int64(Date().timeIntervalSince1970 * 1_000)
                    updated.isEnabled = true
                    isSaving = true
                    Task { @MainActor in
                        _ = await saveGate.run {
                            await save(updated)
                        }
                        isSaving = false
                    }
                }
                .keyboardShortcut(.return, modifiers: .command)
                .buttonStyle(.nolaProminent)
                .disabled(isSaving)
            }
        }
        .padding(22)
        .frame(minWidth: 460, idealWidth: 520, maxWidth: 580, minHeight: 420, idealHeight: 480)
        .background(MacDesignColor.canvas)
        .interactiveDismissDisabled(isSaving)
    }
}

enum MacAutomationFilter: String, CaseIterable, Identifiable {
    case all
    case enabled
    case paused
    case running

    var id: String { rawValue }

    var title: String {
        switch self {
        case .all: return String(localized: "All", table: "AutomationCenter")
        case .enabled: return String(localized: "Enabled", table: "AutomationCenter")
        case .paused: return String(localized: "Paused", table: "AutomationCenter")
        case .running: return String(localized: "Running", table: "AutomationCenter")
        }
    }
}

private struct MacAutomationFilterBar: View {
    @Binding var searchText: String
    @Binding var selectedFilter: MacAutomationFilter
    let totalCount: Int
    let enabledCount: Int
    let runningCount: Int
    let visibleCount: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    searchField.frame(maxWidth: 360)
                    filterPicker.frame(maxWidth: 440)
                }
                VStack(alignment: .leading, spacing: 10) {
                    searchField
                    filterPicker
                }
            }
            HStack(spacing: 6) {
                Text(
                    String(
                        format: String(localized: "%d of %d automations", table: "AutomationCenter"),
                        visibleCount,
                        totalCount
                    )
                )
                if runningCount > 0 {
                    Text("·")
                    Label(
                        String(localized: "Running", table: "AutomationCenter"),
                        systemImage: "waveform.path"
                    )
                    .foregroundStyle(.orange)
                }
            }
            .font(.system(size: 9.5, weight: .medium))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 2)
        }
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .foregroundStyle(.tertiary)
            TextField(String(localized: "Search automations", table: "AutomationCenter"), text: $searchText)
                .textFieldStyle(.plain)
            if !searchText.isEmpty {
                Button {
                    searchText = ""
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.tertiary)
                }
                .buttonStyle(MacInlineIconButtonStyle(size: 22))
                .accessibilityLabel(String(localized: "Clear", table: "AutomationCenter"))
            }
        }
        .padding(.horizontal, 14)
        .frame(height: 36)
        .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
        .overlay {
            Capsule(style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    private var filterPicker: some View {
        ViewThatFits(in: .horizontal) {
            MacSegmentedTabBar(
                options: Array(MacAutomationFilter.allCases),
                selection: $selectedFilter
            ) { filter in
                "\(filter.title) \(count(for: filter))"
            }

            Picker(String(localized: "Status", table: "AutomationCenter"), selection: $selectedFilter) {
                ForEach(MacAutomationFilter.allCases) { filter in
                    Text("\(filter.title) · \(count(for: filter))").tag(filter)
                }
            }
            .pickerStyle(.menu)
        }
    }

    private func count(for filter: MacAutomationFilter) -> Int {
        switch filter {
        case .all: return totalCount
        case .enabled: return enabledCount
        case .paused: return totalCount - enabledCount
        case .running: return runningCount
        }
    }
}

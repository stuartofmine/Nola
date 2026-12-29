// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Creates and manages scheduled local CLI agent runs.

import AppKit
import Combine
import SwiftUI

// A LocalizationValue parameter also extracts these keys into the default catalog.
private func autoText(_ key: String) -> String {
    Bundle.main.localizedString(forKey: key, value: nil, table: "AutomationCenter")
}

private func setBinding<T: Hashable>(_ set: Binding<Set<T>>, member: T, onChange: (() -> Void)? = nil) -> Binding<Bool> {
    Binding(
        get: { set.wrappedValue.contains(member) },
        set: { enabled in
            onChange?()
            if enabled { set.wrappedValue.insert(member) } else { set.wrappedValue.remove(member) }
        }
    )
}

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
    @Environment(\.locale) private var locale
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
                MacActivityCenterView(navigationAction: navigation.showAutomations, automationOnly: true)
                    .transition(.opacity)
            } else {
                VStack(spacing: 0) {
                    MacPageHeader(LocalizedStringKey(autoText("Automations")), symbol: "clock.arrow.circlepath", navigationAction: navigationAction) {
                        Text(autoText("Recurring work, explicit workspaces, and visible run history"))
                    } actions: {
                        ViewThatFits(in: .horizontal) {
                            HStack(spacing: 8) { deviceTasksButton(compact: false); runHistoryButton(compact: false); if !store.automations.isEmpty { newAutomationButton(compact: false) } }
                            HStack(spacing: 6) { deviceTasksButton(compact: true); runHistoryButton(compact: true); if !store.automations.isEmpty { newAutomationButton(compact: true) } }
                        }
                    }
                    if let errorMessage = store.errorMessage {
                        MacInlineNotice(title: autoText("Automation Error"), message: errorMessage, kind: .failure, dismiss: { store.errorMessage = nil })
                            .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.vertical, MacDesignTokens.Spacing.sm)
                            .transition(.opacity.combined(with: .move(edge: .top)))
                    }
                    if store.automations.isEmpty {
                        automationEmptyState
                    } else {
                        ScrollView {
                            LazyVStack(alignment: .leading, spacing: 16) {
                                MacAutomationFilterBar(
                                    searchText: $navigation.searchText, selectedFilter: $navigation.selectedFilter,
                                    totalCount: store.automations.count, enabledCount: store.automations.filter(\.isEnabled).count,
                                    runningCount: store.runningAutomationIDs.count, visibleCount: visibleAutomations.count
                                )
                                if visibleAutomations.isEmpty {
                                    MacEmptyState(
                                        LocalizedStringKey(autoText("No Matching Automations")),
                                        description: LocalizedStringKey(autoText("Try another name, prompt, workspace, or status filter.")),
                                        symbol: "line.3.horizontal.decrease.circle"
                                    ) {
                                        Button(autoText("Reset Filters")) { searchText = ""; navigation.selectedFilter = .all }
                                            .buttonStyle(MacActionButtonStyle())
                                    }
                                    .frame(maxWidth: .infinity).padding(.vertical, 28)
                                } else {
                                    ForEach(visibleAutomations) { automationRow($0) }
                                }
                            }
                            .padding(.horizontal, MacDesignTokens.Spacing.xxl).padding(.vertical, MacDesignTokens.Spacing.xl)
                            .frame(maxWidth: MacDesignTokens.Layout.contentWidth).frame(maxWidth: .infinity)
                        }
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
            }
        }
        .animation(.easeOut(duration: 0.18), value: navigation.showsRunHistory)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .background(MacPageBackground())
        .sheet(isPresented: $presentsEditor, onDismiss: {
            if let pending = pendingAuthorizationAutomation { pendingAuthorizationAutomation = nil; authorizingAutomation = pending }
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
            } cancel: { store.errorMessage = nil; presentsEditor = false }
        }
        .sheet(item: $authorizingAutomation) { automation in
            MacAutomationAuthorizationSheet(automation: automation, saveError: store.errorMessage) { authorized in
                let saved = await store.upsertAsync(authorized)
                if saved { authorizingAutomation = nil }
                return saved
            } cancel: { store.errorMessage = nil; authorizingAutomation = nil }
        }
        .confirmationDialog(
            autoText("Delete Automation?"),
            isPresented: Binding(get: { pendingDeletion != nil }, set: { if !$0 { pendingDeletion = nil } }),
            titleVisibility: .visible
        ) {
            Button(autoText("Delete"), role: .destructive) {
                if let target = pendingDeletion { Task { await store.deleteAsync(target) } }
                pendingDeletion = nil
            }
            Button(autoText("Cancel"), role: .cancel) { pendingDeletion = nil }
        } message: {
            Text(autoText("This removes the schedule and its future runs. Existing run history is kept."))
        }
        .task {
            store.reloadFromStore()
            await MacPlatformDataService.shared.refresh()
            await MacWebSourceStore.shared.refreshDueSources()
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacPersistentDataDidChange)) { _ in
            store.reloadFromStore()
        }
        .onCoreChange([.automations]) { store.reloadFromStore() }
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
            case .all: matchesFilter = true
            case .enabled: matchesFilter = automation.isEnabled
            case .paused: matchesFilter = !automation.isEnabled
            case .running: matchesFilter = store.runningAutomationIDs.contains(automation.id)
            }
            return matchesQuery && matchesFilter
        }
    }

    private var automationEmptyState: some View {
        MacEmptyState(
            LocalizedStringKey(autoText("No Automations")),
            description: LocalizedStringKey(autoText("Schedule a prompt to run daily or weekly in a selected workspace.")),
            symbol: "clock.badge.checkmark"
        ) {
            Button { editingAutomation = nil; store.errorMessage = nil; presentsEditor = true } label: {
                Label(autoText("New Automation"), systemImage: "plus")
            }
            .buttonStyle(.nolaProminent)
        }
    }

    private func deviceTasksButton(compact: Bool) -> some View {
        let label = AppleRelayText(locale)("connections.openDeviceTasks")
        return Button {
            MacMainChatNavigationHandoff.openDeviceTasksTabInMainWorkspace(openWindow: openWindow)
        } label: {
            if compact { Image(systemName: "point.3.connected.trianglepath.dotted").accessibilityLabel(label) }
            else { Label(label, systemImage: "point.3.connected.trianglepath.dotted") }
        }
        .help(label)
        .accessibilityIdentifier("mac.automation.openDeviceTasks")
    }

    private func runHistoryButton(compact: Bool) -> some View {
        let label = autoText("Run History")
        return Button(action: navigation.showRunHistory) {
            if compact { Image(systemName: "clock.arrow.circlepath").accessibilityLabel(label) }
            else { Label(label, systemImage: "clock.arrow.circlepath") }
        }.help(label)
    }

    private func newAutomationButton(compact: Bool) -> some View {
        let label = autoText("New Automation")
        return Button { editingAutomation = nil; store.errorMessage = nil; presentsEditor = true } label: {
            if compact { Image(systemName: "plus").accessibilityLabel(label) }
            else { Label(label, systemImage: "plus") }
        }.buttonStyle(.nolaProminent).help(label)
    }

    private func automationRow(_ automation: MacAutomation) -> some View {
        let latestRun = activityStore.entries.first { $0.kind == .automation && $0.automationIdentity?.definitionID == automation.id }
        let isRunning = store.runningAutomationIDs.contains(automation.id)
        let runningDetail = store.runningAutomationDetails[automation.id]
        let idleRunState = automationRunState(
            automation, latestStatusTitle: latestRun?.status.title,
            latestRunCompleted: latestRun?.status.isSuccessful == true, latestFinishedAt: latestRun?.finishedAt,
            isRunning: false, runningDetail: nil
        )
        return VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 12) {
                MacIconTile(symbol: frequencySymbol(for: automation.frequency), tint: automation.isEnabled ? MacDesignColor.brand : .secondary)
                VStack(alignment: .leading, spacing: 4) {
                    Text(automation.name).font(.system(size: 14, weight: .semibold)).lineLimit(2)
                    Label(automation.scheduleDescription, systemImage: "calendar.badge.clock")
                        .font(.system(size: 12, weight: .medium)).foregroundStyle(automation.isEnabled ? MacDesignColor.brand : .secondary)
                }
                Spacer(minLength: 12)
                HStack(spacing: 8) {
                    if automation.needsAuthorization {
                        Text(autoText("Pending approval")).font(.system(size: 11, weight: .semibold)).foregroundStyle(MacDesignColor.warning)
                    } else {
                        Text(automation.isEnabled ? autoText("Enabled") : autoText("Paused"))
                            .font(.system(size: 11, weight: .semibold)).foregroundStyle(automation.isEnabled ? MacDesignColor.success : .secondary)
                    }
                    Toggle(autoText("Enabled"), isOn: Binding(
                        get: { automation.isEnabled && !automation.needsAuthorization },
                        set: { enabled in
                            if enabled && automation.needsAuthorization { store.errorMessage = nil; authorizingAutomation = automation }
                            else { Task { await store.setEnabledAsync(enabled, for: automation) } }
                        }
                    ))
                    .toggleStyle(.macSwitchControl).accessibilityLabel(autoText("Enabled"))
                }
                .fixedSize()
            }
            Text(automation.prompt).font(.system(size: 14)).foregroundStyle(.secondary).lineSpacing(2).lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            automationMetadata(automation)
            if isRunning {
                MacAutomationLiveRunStatus(detail: runningDetail)
                HStack {
                    if let cid = latestRun?.conversationID, !cid.isEmpty {
                        viewSessionButton(conversationID: cid, title: automation.name)
                    }
                    Spacer()
                    automationManagementActions(automation, isRunning: true)
                }
            } else {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 12) { idleRunState; Spacer(minLength: 8); idleActionButtons(automation, latestConversationID: latestRun?.conversationID) }
                    VStack(alignment: .leading, spacing: 9) { idleRunState; HStack { Spacer(); idleActionButtons(automation, latestConversationID: latestRun?.conversationID) } }
                }
            }
        }
        .padding(16).macPanel().accessibilityIdentifier("mac.automation.card.\(automation.id.uuidString)")
    }

    @ViewBuilder
    private func viewSessionButton(conversationID: String, title: String) -> some View {
        Button {
            MacMainChatNavigationHandoff.openAutomationConversationTabInMainWorkspace(
                conversationID: conversationID, title: title, openWindow: openWindow
            )
        } label: {
            Label(AppleRelayText(locale)("connections.openAutomationSession"), systemImage: "bubble.left.and.text.bubble.right")
        }
        .buttonStyle(MacActionButtonStyle())
        .controlSize(.regular)
    }

    @ViewBuilder
    private func idleActionButtons(_ automation: MacAutomation, latestConversationID: String? = nil) -> some View {
        if let cid = latestConversationID, !cid.isEmpty {
            viewSessionButton(conversationID: cid, title: automation.name)
        }
        automationManagementActions(automation, isRunning: false)
        if automation.needsAuthorization { authorizeButton(automation) } else { runNowButton(automation, isRunning: false) }
    }

    private func frequencySymbol(for frequency: MacAutomation.Frequency) -> String {
        switch frequency {
        case .hourly, .every30m, .every15m, .every5m: return "clock.arrow.circlepath"
        case .daily, .weekdays: return "sun.max"
        case .customCron: return "terminal"
        case .manual: return "bolt.horizontal.circle"
        case .weekly, .monthly: return "calendar.badge.clock"
        }
    }

    private func metadataLabel(_ title: String, symbol: String) -> some View {
        Label(title, systemImage: symbol).lineLimit(1).padding(.horizontal, 8).padding(.vertical, 5)
            .background(Color.primary.opacity(0.035), in: Capsule())
    }

    @ViewBuilder
    private func metadataItems(_ automation: MacAutomation) -> some View {
        if automation.oneShot == true { metadataLabel(MacAutomation.localizedOneTimeLabel, symbol: "1.circle") }
        if let format = automation.format, format != .agent { metadataLabel(format.title, symbol: format.symbol) }
        if let skillID = automation.skillID { metadataLabel(skillID.localizedTitle, symbol: "sparkles") }
        if let dependencies = automation.dataDependencyDescription { metadataLabel(dependencies, symbol: "square.stack.3d.up") }
        if automation.effectiveRunWhenDataChanges { metadataLabel(autoText("On data change"), symbol: "bolt.fill") }
        if let channel = automation.notifyChannelId?.trimmingCharacters(in: .whitespacesAndNewlines), !channel.isEmpty {
            metadataLabel(channel, symbol: "bell.badge")
        }
        ForEach(approvedCapabilityDomains(for: automation)) { metadataLabel($0.title, symbol: $0.symbol) }
        metadataLabel(automation.workspacePath, symbol: "folder").truncationMode(.middle).help(automation.workspacePath)
    }

    private func automationMetadata(_ automation: MacAutomation) -> some View {
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 6) { metadataItems(automation) }
            FlowLayout(spacing: 6) { metadataItems(automation) }
        }
        .font(.system(size: 10.5, weight: .medium)).foregroundStyle(.secondary)
    }

    private func approvedCapabilityDomains(for automation: MacAutomation) -> [MacAutomationCapabilityDomain] {
        guard let raw = automation.approvedCapabilities, !raw.isEmpty else { return [] }
        let set = Set(raw)
        return MacAutomationCapabilityDomain.allCases.filter { set.contains($0.rawValue) }
    }

    private func automationManagementActions(_ automation: MacAutomation, isRunning: Bool) -> some View {
        HStack(spacing: 4) {
            Button { editingAutomation = automation; store.errorMessage = nil; presentsEditor = true } label: {
                Image(systemName: "square.and.pencil").font(.system(size: 12, weight: .medium))
            }
            .macToolbarIcon().disabled(isRunning).help(autoText("Edit")).accessibilityLabel(autoText("Edit"))
            Menu {
                Button(autoText("View Run History"), action: navigation.showRunHistory)
                if let logURL = store.revealLog(automation) {
                    Button(autoText("Reveal Log in Finder")) { NSWorkspace.shared.activateFileViewerSelecting([logURL]) }
                }
                Divider()
                Button(autoText("Delete"), role: .destructive) { pendingDeletion = automation }.disabled(isRunning)
            } label: { Image(systemName: "ellipsis") }
            .menuStyle(MacToolbarMenuStyle()).accessibilityLabel(autoText("More"))
            .help(autoText("View Run History") + " · " + autoText("Delete"))
        }
    }

    @ViewBuilder
    private func automationRunState(
        _ automation: MacAutomation, latestStatusTitle: String?, latestRunCompleted: Bool,
        latestFinishedAt: Date?, isRunning: Bool, runningDetail: String?
    ) -> some View {
        HStack(spacing: 9) {
            if isRunning {
                MacAutomationLiveRunStatus(detail: runningDetail)
            } else if let latestStatusTitle {
                Label(latestStatusTitle, systemImage: latestRunCompleted ? "checkmark.circle.fill" : "exclamationmark.triangle.fill")
                    .font(.system(size: 13, weight: .medium))
                    .foregroundStyle(latestRunCompleted ? MacDesignColor.success : MacDesignColor.warning)
                if let latestFinishedAt { Text(latestFinishedAt, style: .relative).font(.system(size: 13)).foregroundStyle(.secondary) }
            }
            if let nextRun = store.nextRun(for: automation), automation.isEnabled, !isRunning {
                Label { Text(nextRun, style: .relative) } icon: { Image(systemName: "clock") }
                    .font(.system(size: 13, weight: .medium)).foregroundStyle(.secondary)
            }
        }
    }

    private func authorizeButton(_ automation: MacAutomation) -> some View {
        Button { store.errorMessage = nil; authorizingAutomation = automation } label: {
            Label(autoText("Authorize"), systemImage: "checkmark.shield")
        }.buttonStyle(.nolaProminent).controlSize(.regular)
    }

    private func runNowButton(_ automation: MacAutomation, isRunning: Bool) -> some View {
        Button { Task { await store.runNowAsync(automation) } } label: {
            Label(autoText("Run Now"), systemImage: "play.fill")
        }.buttonStyle(.nolaProminent).controlSize(.regular).disabled(isRunning)
    }
}

struct MacAutomationLiveRunStatus: View {
    let detail: String?
    var body: some View {
        HStack(alignment: .center, spacing: 10) {
            MacBreathingStatusLight(diameter: 22, dotScale: 0.85)
            VStack(alignment: .leading, spacing: 2) {
                Text(autoText("Running")).font(.system(size: 15, weight: .semibold)).foregroundStyle(MacDesignColor.brand)
                if let detail, !detail.isEmpty {
                    Text(detail).font(.system(size: 13)).foregroundStyle(.secondary).lineLimit(3)
                        .fixedSize(horizontal: false, vertical: true).transaction { $0.animation = nil }
                }
            }
            Spacer(minLength: 8)
        }
        .padding(.horizontal, 16).padding(.vertical, 12).frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1) }
        .accessibilityElement(children: .combine)
    }
}

private struct FlowLayout: Layout {
    let spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(proposal: proposal, subviews: subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let result = arrange(proposal: ProposedViewSize(width: bounds.width, height: proposal.height), subviews: subviews)
        let itemProposal = bounds.width.isFinite ? ProposedViewSize(width: bounds.width, height: nil) : .unspecified
        for (index, point) in result.points.enumerated() {
            subviews[index].place(at: CGPoint(x: bounds.minX + point.x, y: bounds.minY + point.y), proposal: itemProposal)
        }
    }

    private func arrange(proposal: ProposedViewSize, subviews: Subviews) -> (size: CGSize, points: [CGPoint]) {
        let maximumWidth = proposal.width ?? .infinity
        let itemProposal = maximumWidth.isFinite ? ProposedViewSize(width: maximumWidth, height: nil) : .unspecified
        var points: [CGPoint] = []; var x: CGFloat = 0; var y: CGFloat = 0; var rowHeight: CGFloat = 0; var contentWidth: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(itemProposal)
            if x > 0, x + size.width > maximumWidth { contentWidth = max(contentWidth, x - spacing); x = 0; y += rowHeight + spacing; rowHeight = 0 }
            points.append(CGPoint(x: x, y: y)); x += size.width + spacing; rowHeight = max(rowHeight, size.height)
        }
        contentWidth = max(contentWidth, max(0, x - spacing))
        return (CGSize(width: min(maximumWidth, contentWidth), height: y + rowHeight), points)
    }
}

private enum MacAutomationCapabilityDomain: String, CaseIterable, Identifiable {
    case files, shell, network, mcp, browserDesktop = "browser_desktop"
    var id: String { rawValue }
    var title: String {
        switch self {
        case .files: return autoText("automation.access.files")
        case .shell: return autoText("automation.access.shell")
        case .network: return autoText("automation.access.network")
        case .mcp: return autoText("automation.access.mcp")
        case .browserDesktop: return autoText("automation.access.browser")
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
        case .script: return [.shell, .files]
        case .webhook, .html, .search, .rss, .json, .icalendar: return [.network]
        case .dataSource: return [.files, .network]
        case .agent, .file, .folder, .reminder, .prompt, .conversation, .assistant, .custom: return [.files]
        }
    }
    static func orderedRawValues(from set: Set<Self>) -> [String] {
        allCases.filter { set.contains($0) }.map(\.rawValue)
    }
}

enum MacAutomationEditorValidation {
    static func message(
        name: String, prompt: String, workspacePath: String, validatesDataAge: Bool,
        maximumDataAge: String, timeoutMinutes: String, retryCount: String,
        frequency: MacAutomation.Frequency = .daily, cron: String = "", authorizationApproved: Bool = true
    ) -> String? {
        if name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return autoText("Enter an automation name to continue.") }
        if prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return autoText("Enter an agent prompt to continue.") }
        if frequency == .customCron && !MacAutomation.isValidCronExpression(cron) { return autoText("Enter a valid 5-field Cron expression.") }
        if workspacePath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return autoText("Choose a workspace to continue.") }
        _ = authorizationApproved
        if validatesDataAge {
            guard let maximumAge = Int(maximumDataAge), (5...10_080).contains(maximumAge) else {
                return autoText("Maximum data age must be between 5 and 10,080 minutes.")
            }
        }
        guard let timeout = Int(timeoutMinutes), (1...720).contains(timeout) else { return autoText("Timeout must be between 1 and 720 minutes.") }
        guard let retries = Int(retryCount), (0...3).contains(retries) else { return autoText("Retries must be between 0 and 3.") }
        return nil
    }
}

@MainActor
final class MacAutomationSaveSubmissionGate {
    private(set) var isSaving = false
    @discardableResult
    func run(_ action: @escaping () async -> Bool) async -> Bool {
        guard !isSaving else { return false }
        isSaving = true; defer { isSaving = false }
        return await action()
    }
}

private struct MacAutomationCapabilitySection: View {
    @Binding var approvedCapabilities: Set<MacAutomationCapabilityDomain>
    var onToggle: (() -> Void)? = nil
    var body: some View {
        Section(autoText("Execution Authorization")) {
            Text(autoText("Select the capabilities this scheduled task is allowed to use when running unattended."))
                .font(.caption).foregroundStyle(.secondary)
            ForEach(MacAutomationCapabilityDomain.allCases) { capability in
                Toggle(isOn: setBinding($approvedCapabilities, member: capability, onChange: onToggle)) {
                    Label(capability.title, systemImage: capability.symbol)
                }
                .toggleStyle(.checkbox)
            }
        }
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

    init(automation: MacAutomation?, saveError: String? = nil, save: @escaping (MacAutomation) async -> Bool, cancel: @escaping () -> Void) {
        existing = automation; self.saveError = saveError; self.save = save; self.cancel = cancel
        _draftID = State(initialValue: automation?.id ?? UUID())
        let components = DateComponents(hour: automation?.hour ?? 9, minute: automation?.minute ?? 0)
        _name = State(initialValue: automation?.name ?? "")
        let resolvedFormat = automation?.effectiveFormat ?? .agent
        _format = State(initialValue: resolvedFormat)
        _prompt = State(initialValue: automation?.prompt ?? "")
        _frequency = State(initialValue: automation?.frequency ?? .daily)
        _cron = State(initialValue: automation?.cron ?? "")
        _notifyChannelId = State(initialValue: automation?.notifyChannelId ?? "")
        _weekday = State(initialValue: automation?.weekday ?? 1)
        _time = State(initialValue: Calendar.current.date(from: components) ?? Date())
        _workspacePath = State(initialValue: automation?.workspacePath
            ?? MacSecurityScopedBookmarkStore.shared.restoreWorkspace()?.path
            ?? MacAppEnvironment.shared.scratchWorkspaceURL.path)
        if let existingCapabilities = automation?.approvedCapabilities, !existingCapabilities.isEmpty {
            _approvedCapabilities = State(initialValue: Set(existingCapabilities.compactMap(MacAutomationCapabilityDomain.init(rawValue:))))
            _capabilitiesCustomized = State(initialValue: true)
        } else {
            _approvedCapabilities = State(initialValue: MacAutomationCapabilityDomain.defaults(for: resolvedFormat))
            _capabilitiesCustomized = State(initialValue: automation != nil)
        }
        _contextSources = State(initialValue: automation?.contextSources ?? [.personalData, .webSources])
        _selectedWebSourceIDs = State(initialValue: automation?.webSourceIDs ?? Set(MacWebSourceStore.shared.sources.filter(\.isEnabled).map(\.id)))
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
                    Text(existing == nil ? autoText("New Automation") : autoText("Edit Automation")).font(.system(size: 19, weight: .semibold))
                    Text(autoText("Define what runs, when it runs, and which data it may use.")).font(.system(size: 11.5)).foregroundStyle(.secondary)
                }
            }
            Form {
                TextField(autoText("Name"), text: $name).focused($nameFocused)
                Picker(autoText("Type"), selection: $format) { ForEach(formatOptions) { Text($0.title).tag($0) } }
                TextField(autoText("Agent prompt"), text: $prompt, axis: .vertical).lineLimit(4...10)
                Picker(autoText("Skill"), selection: $selectedSkillID) {
                    Text(autoText("Automatic")).tag(Optional<MacBuiltInSkillID>.none)
                    ForEach(activeSkills) { Text($0.title).tag(Optional($0.id)) }
                }
                if let skillLoadError { Label(skillLoadError, systemImage: "exclamationmark.triangle.fill").font(.caption).foregroundStyle(MacDesignColor.warning) }
                Picker(autoText("Frequency"), selection: $frequency) {
                    ForEach(MacAutomation.Frequency.allCases) { Text($0.title).tag($0) }
                }
                if frequency == .weekly {
                    Picker(autoText("Weekday"), selection: $weekday) {
                        ForEach(Array(MacAutomation.weekdayNames.enumerated()), id: \.offset) { Text($1).tag($0) }
                    }
                }
                if frequency.needsTime { DatePicker(autoText("Time"), selection: $time, displayedComponents: .hourAndMinute) }
                if frequency == .customCron { TextField(autoText("5-field Cron expression"), text: $cron, prompt: Text(verbatim: "*/10 * * * *")) }
                if frequency == .manual || format == .webhook {
                    Text(autoText("External systems can trigger via POST /api/automations/{id}/trigger.")).font(.callout).foregroundStyle(.primary).textSelection(.enabled)
                }
                TextField(autoText("Notify channel ID"), text: $notifyChannelId)
                Toggle(autoText("Run when selected data changes"), isOn: $runWhenDataChanges).toggleStyle(.macSwitch)
                HStack {
                    TextField(autoText("Workspace"), text: $workspacePath)
                    Button { Task { if let url = await MacSecurityScopedBookmarkStore.shared.chooseWorkspace() { workspacePath = url.path } } } label: {
                        Label(autoText("Choose…"), systemImage: "folder")
                    }
                }
                MacAutomationCapabilitySection(approvedCapabilities: $approvedCapabilities, onToggle: { capabilitiesCustomized = true })
                Section(autoText("Data")) {
                    ForEach(MacAutomation.ContextSource.allCases) { source in
                        Toggle(isOn: setBinding($contextSources, member: source)) { Label(source.title, systemImage: source.symbol) }.toggleStyle(.checkbox)
                    }
                    if !contextSources.isEmpty {
                        LabeledContent(autoText("Maximum data age")) {
                            HStack(spacing: 6) {
                                TextField("60", text: $maximumDataAge).textFieldStyle(.roundedBorder).frame(width: 72)
                                Text(autoText("minutes")).foregroundStyle(.secondary)
                            }
                        }
                    }
                    if contextSources.contains(.webSources) {
                        let enabledWeb = webSourceStore.sources.filter(\.isEnabled)
                        if enabledWeb.isEmpty {
                            Text(autoText("No web sources")).foregroundStyle(.secondary)
                        } else {
                            ForEach(enabledWeb) { source in
                                Toggle(source.name, isOn: setBinding($selectedWebSourceIDs, member: source.id)).toggleStyle(.checkbox)
                            }
                        }
                    }
                }
                Section(autoText("Reliability")) {
                    LabeledContent(autoText("Timeout")) {
                        HStack(spacing: 8) {
                            Text("\(Int(timeoutMinutes) ?? 30) \(autoText("minutes"))").monospacedDigit().foregroundStyle(.primary)
                            Stepper(autoText("Timeout"), value: Binding(get: { min(max(Int(timeoutMinutes) ?? 30, 1), 720) }, set: { timeoutMinutes = String($0) }), in: 1...720, step: 5).labelsHidden()
                        }
                    }
                    LabeledContent(autoText("Retries after failure")) {
                        HStack(spacing: 8) {
                            Text("\(Int(retryCount) ?? 0)").monospacedDigit().foregroundStyle(.primary)
                            Stepper(autoText("Retries after failure"), value: Binding(get: { min(max(Int(retryCount) ?? 0, 0), 3) }, set: { retryCount = String($0) }), in: 0...3, step: 1).labelsHidden()
                        }
                    }
                }
            }
            .formStyle(.grouped).scrollContentBackground(.hidden)
            .onChange(of: format) { _, newFormat in
                if existing == nil && !capabilitiesCustomized { approvedCapabilities = MacAutomationCapabilityDomain.defaults(for: newFormat) }
            }
            if let saveError {
                MacInlineNotice(title: autoText("Automation Error"), message: saveError, kind: .failure)
                    .accessibilityIdentifier("mac-automation-save-error")
            }
            HStack {
                if let validationMessage {
                    Label(validationMessage, systemImage: "exclamationmark.triangle.fill")
                        .font(.system(size: 10.5)).foregroundStyle(MacDesignColor.warning)
                        .fixedSize(horizontal: false, vertical: true).frame(maxWidth: 320, alignment: .leading)
                }
                Spacer()
                if isSaving { ProgressView().controlSize(.small).accessibilityIdentifier("mac-automation-saving") }
                Button(autoText("Cancel")) {
                    guard !isSaving else { return }
                    if hasUnsavedChanges { showsDiscardConfirmation = true } else { cancel() }
                }
                .keyboardShortcut(.cancelAction).disabled(isSaving)
                Button(autoText("Save"), action: submitSave)
                    .keyboardShortcut(.return, modifiers: .command).buttonStyle(.nolaProminent).disabled(!canSave || isSaving)
            }
        }
        .padding(22).frame(minWidth: 520, idealWidth: 620, maxWidth: 720, minHeight: 560, idealHeight: 720, maxHeight: 820)
        .background(MacDesignColor.canvas)
        .task {
            if initialEditorValues == nil { initialEditorValues = editorValues }
            do {
                activeSkills = try await Task.detached(priority: .userInitiated) { try MacBuiltInSkillRegistry.activeDescriptors() }.value
                skillLoadError = nil
            } catch { skillLoadError = error.localizedDescription }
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

    private func submitSave() {
        guard canSave, !isSaving else { return }
        let parts = Calendar.current.dateComponents([.hour, .minute], from: time)
        let trimmedCron = cron.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedChannel = notifyChannelId.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPrompt = prompt.trimmingCharacters(in: .whitespacesAndNewlines)
        let orderedCapabilities = MacAutomationCapabilityDomain.orderedRawValues(from: approvedCapabilities)
        let newFingerprint = MacAutomation.computeAuthorizationFingerprint(
            format: format, prompt: trimmedPrompt, workspaceRoot: workspacePath,
            approvedCapabilities: orderedCapabilities, permissionProfile: existing?.executionSpec?.permissionProfile
        )
        let previousFingerprint = existing.map { $0.authorizationFingerprint ?? $0.currentAuthorizationFingerprint }
        let canPreserveAuthorization = existing != nil && existing?.authorizationApproved == true
            && (existing?.effectiveFormat != .script || existing?.scriptApproved == true) && previousFingerprint == newFingerprint
        let payload = MacAutomation(
            id: draftID, name: name.trimmingCharacters(in: .whitespacesAndNewlines), prompt: trimmedPrompt,
            frequency: frequency, weekday: weekday, hour: parts.hour ?? 9, minute: parts.minute ?? 0,
            workspacePath: workspacePath, isEnabled: canPreserveAuthorization ? (existing?.isEnabled ?? true) : false,
            createdAt: existing?.createdAt ?? .now, contextSources: contextSources,
            webSourceIDs: selectedWebSourceIDs.intersection(webSourceStore.sources.filter(\.isEnabled).map(\.id)),
            maximumDataAgeMinutes: Int(maximumDataAge) ?? 60, timeoutMinutes: Int(timeoutMinutes) ?? 30,
            retryCount: Int(retryCount) ?? 0, runWhenDataChanges: runWhenDataChanges, skillID: selectedSkillID,
            format: format, cron: frequency == .customCron && !trimmedCron.isEmpty ? trimmedCron : nil,
            notifyChannelId: trimmedChannel.isEmpty ? nil : trimmedChannel, approvedCapabilities: orderedCapabilities,
            authorizationApproved: canPreserveAuthorization,
            scriptApproved: format == .script ? (canPreserveAuthorization ? true : false) : existing?.scriptApproved,
            authorizationFingerprint: canPreserveAuthorization ? newFingerprint : nil,
            authorizedAtMs: canPreserveAuthorization ? existing?.authorizedAtMs : nil,
            isCoreBridged: existing?.isCoreBridged,
            scheduleFormat: existing?.scheduleFormat,
            oneShot: existing?.oneShot,
            runAtMs: existing?.runAtMs,
            timezone: existing?.timezone,
            lastRunMs: existing?.lastRunMs
        )
        isSaving = true
        Task { @MainActor in _ = await saveGate.run { await save(payload) }; isSaving = false }
    }

    private var formatOptions: [MacAutomation.Format] {
        var options = MacAutomation.Format.editableCases
        if !options.contains(format) { options.append(format) }
        return options
    }

    private var editorValues: [String] {
        [name, format.rawValue, prompt, String(describing: frequency), cron, notifyChannelId, String(weekday),
         String(Calendar.current.component(.hour, from: time)), String(Calendar.current.component(.minute, from: time)), workspacePath,
         approvedCapabilities.map(\.rawValue).sorted().joined(separator: ","),
         contextSources.map { String(describing: $0) }.sorted().joined(separator: ","),
         selectedWebSourceIDs.map(\.uuidString).sorted().joined(separator: ","),
         maximumDataAge, timeoutMinutes, retryCount, String(runWhenDataChanges), selectedSkillID.map { String(describing: $0) } ?? ""]
    }

    private var hasUnsavedChanges: Bool { initialEditorValues.map { $0 != editorValues } ?? false }
    private var canSave: Bool { validationMessage == nil }
    private var validationMessage: String? {
        MacAutomationEditorValidation.message(
            name: name, prompt: prompt, workspacePath: workspacePath, validatesDataAge: !contextSources.isEmpty,
            maximumDataAge: maximumDataAge, timeoutMinutes: timeoutMinutes, retryCount: retryCount, frequency: frequency, cron: cron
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

    init(automation: MacAutomation, saveError: String? = nil, save: @escaping (MacAutomation) async -> Bool, cancel: @escaping () -> Void) {
        self.automation = automation; self.saveError = saveError; self.save = save; self.cancel = cancel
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
                    Text(autoText("Confirm Execution Authorization")).font(.system(size: 19, weight: .semibold))
                    Text(autoText("Review the workspace and capabilities this task may use when running unattended."))
                        .font(.system(size: 11.5)).foregroundStyle(.secondary)
                }
            }
            Form {
                Section(autoText("Task")) {
                    LabeledContent(autoText("Name")) { Text(automation.name).fontWeight(.medium) }
                    LabeledContent(autoText("Workspace")) {
                        Text(automation.workspacePath).foregroundStyle(.secondary).truncationMode(.middle).lineLimit(1).help(automation.workspacePath)
                    }
                }
                MacAutomationCapabilitySection(approvedCapabilities: $approvedCapabilities)
            }
            .formStyle(.grouped).scrollContentBackground(.hidden)
            Text(autoText("Once authorized, future scheduled runs will not require approval again unless task content or permissions change. You can revoke this anytime in Settings › Permissions & Data."))
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            if let saveError { MacInlineNotice(title: autoText("Automation Error"), message: saveError, kind: .failure) }
            HStack {
                Spacer()
                if isSaving { ProgressView().controlSize(.small) }
                Button(autoText("Later")) { guard !isSaving else { return }; cancel() }.keyboardShortcut(.cancelAction).disabled(isSaving)
                Button(autoText("Authorize & Enable")) {
                    guard !isSaving else { return }
                    var updated = automation
                    updated.approvedCapabilities = MacAutomationCapabilityDomain.orderedRawValues(from: approvedCapabilities)
                    updated.authorizationApproved = true
                    if updated.effectiveFormat == .script { updated.scriptApproved = true }
                    updated.authorizationFingerprint = updated.currentAuthorizationFingerprint
                    updated.authorizedAtMs = Int64(Date().timeIntervalSince1970 * 1_000)
                    updated.isEnabled = true
                    isSaving = true
                    Task { @MainActor in _ = await saveGate.run { await save(updated) }; isSaving = false }
                }
                .keyboardShortcut(.return, modifiers: .command).buttonStyle(.nolaProminent).disabled(isSaving)
            }
        }
        .padding(22).frame(minWidth: 460, idealWidth: 520, maxWidth: 580, minHeight: 420, idealHeight: 480)
        .background(MacDesignColor.canvas).interactiveDismissDisabled(isSaving)
    }
}

enum MacAutomationFilter: String, CaseIterable, Identifiable {
    case all, enabled, paused, running
    var id: String { rawValue }
    var title: String {
        switch self {
        case .all: return autoText("All")
        case .enabled: return autoText("Enabled")
        case .paused: return autoText("Paused")
        case .running: return autoText("Running")
        }
    }
}

private struct MacAutomationFilterBar: View {
    @Binding var searchText: String
    @Binding var selectedFilter: MacAutomationFilter
    let totalCount: Int; let enabledCount: Int; let runningCount: Int; let visibleCount: Int

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) { searchField.frame(maxWidth: 360); filterPicker.frame(maxWidth: 440) }
                VStack(alignment: .leading, spacing: 10) { searchField; filterPicker }
            }
            HStack(spacing: 6) {
                Text(String(format: autoText("%d of %d automations"), visibleCount, totalCount))
                if runningCount > 0 {
                    Text("·")
                    Label(autoText("Running"), systemImage: "waveform.path").foregroundStyle(MacDesignColor.warning)
                }
            }
            .font(.system(size: 11.5, weight: .medium)).monospacedDigit().foregroundStyle(.secondary).padding(.horizontal, 2)
        }
    }

    private var searchField: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.tertiary)
            TextField(autoText("Search automations"), text: $searchText).textFieldStyle(.plain)
            if !searchText.isEmpty {
                Button { searchText = "" } label: { Image(systemName: "xmark.circle.fill").foregroundStyle(.tertiary) }
                    .buttonStyle(MacInlineIconButtonStyle(size: 22)).accessibilityLabel(autoText("Clear"))
            }
        }
        .padding(.horizontal, 14).frame(height: 36)
        .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
        .overlay { Capsule(style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1) }
    }

    private var filterPicker: some View {
        ViewThatFits(in: .horizontal) {
            MacSegmentedTabBar(options: Array(MacAutomationFilter.allCases), selection: $selectedFilter) { "\($0.title) \(count(for: $0))" }
            Picker(autoText("Status"), selection: $selectedFilter) {
                ForEach(MacAutomationFilter.allCases) { Text("\($0.title) · \(count(for: $0))").tag($0) }
            }.pickerStyle(.menu)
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

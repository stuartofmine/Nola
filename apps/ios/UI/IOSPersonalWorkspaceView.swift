// SPDX-License-Identifier: Apache-2.0
// Today is a read-only arrangement of existing local records and conversation work.
import SwiftUI

struct IOSPersonalWorkspaceView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @State private var conversations: [IOSWorkspaceConversationSummary] = []
    @State private var notifications: [NotificationEntity] = []
    @State private var persistedWaitingIDs: Set<UUID> = []
    @State private var persistedRecentIDs: [UUID] = []
    @State private var persistedRunningIDs: Set<UUID> = []
    @State private var hasMoreFacts = false
    @State private var unrepresentedExpertNames: [String] = []
    @State private var hasLoadedFacts = false
    @State private var queuedPlans: [IOSWorkspaceQueuedPlan] = []
    @State private var refreshTask: Task<Void, Never>?
    @State private var error: String?
    @Binding var destination: IOSWorkspaceDestination?
    @Binding var notificationKey: String?

    private func groupedConversations() -> (
        waiting: [IOSWorkspaceConversationSummary],
        running: [IOSWorkspaceConversationSummary],
        recent: [IOSWorkspaceConversationSummary]
    ) {
        var waitingList: [IOSWorkspaceConversationSummary] = []
        var runningList: [IOSWorkspaceConversationSummary] = []
        var priorityIDs = Set<UUID>()
        var byID: [UUID: IOSWorkspaceConversationSummary] = [:]
        byID.reserveCapacity(conversations.count)

        for conv in conversations {
            byID[conv.id] = conv
            let execution = container.chatManager.executionForConversation(conv.id)
            let isWaiting = persistedWaitingIDs.contains(conv.id) || (execution.map {
                $0.pendingHostPermissionRequest != nil
                    || $0.localAgentPermissionRequest != nil
                    || $0.remoteRunNeedsResume
                    || $0.unknownEffectRecovery != nil
            } ?? false)
            if isWaiting {
                waitingList.append(conv)
                priorityIDs.insert(conv.id)
            } else if persistedRunningIDs.contains(conv.id) || execution?.processingState.blocksInput == true {
                runningList.append(conv)
                priorityIDs.insert(conv.id)
            }
        }

        let recentList = persistedRecentIDs.compactMap { id -> IOSWorkspaceConversationSummary? in
            guard !priorityIDs.contains(id) else { return nil }
            return byID[id]
        }
        return (waitingList, runningList, recentList)
    }
    private var updates: [NotificationEntity] {
        notifications.filter { !$0.isRead && $0.status != .cancelled }.prefix(8).map { $0 }
    }

    var body: some View {
        let grouped = groupedConversations()
        let waiting = grouped.waiting
        let running = grouped.running
        let recent = grouped.recent
        let currentUpdates = updates
        NavigationStack {
            List {
                Group {
                IOSWorkspacePageHeading(title: String(localized: "workspace.today.title"),
                    subtitle: NSLocalizedString("workspace.today.subtitle", value: "Your conversations, updates, and upcoming plans.", comment: "Today page subtitle"))
                    .padding(.bottom, 12)
                if let error {
                    Section { Text(error).foregroundStyle(.secondary); Button("common.retry") { refresh() } }
                }
                if !unrepresentedExpertNames.isEmpty {
                    Section("workspace.today.attention") {
                        Text("workspace.today.expertDestinationUnconfirmed").font(.subheadline).foregroundStyle(.secondary)
                        ForEach(Array(unrepresentedExpertNames.enumerated()), id: \.offset) { _, name in
                            Text(name).font(.body)
                        }
                    }
                }
                if !waiting.isEmpty {
                    Section("workspace.today.waiting") {
                        ForEach(waiting, id: \.id) { conversation in conversationRow(conversation) }
                    }
                }
                if !running.isEmpty {
                    Section("workspace.today.underway") {
                        ForEach(running, id: \.id) { conversation in conversationRow(conversation) }
                    }
                }
                if !currentUpdates.isEmpty {
                    Section("workspace.today.updates") {
                        ForEach(currentUpdates) { item in
                            VStack(alignment: .leading, spacing: 6) {
                                Button {
                                    notificationKey = item.dedupeKey ?? item.id
                                    destination = .records
                                } label: {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(item.title ?? L10n.notificationsTitle).font(.body.weight(.medium)).foregroundStyle(.primary)
                                        if let body = item.body, !body.isEmpty {
                                            Text(body).font(.subheadline).foregroundStyle(.secondary).lineLimit(3)
                                        }
                                        HStack {
                                            if let source = item.source, !source.isEmpty { Text(source) }
                                            Spacer()
                                            Text(item.createdAt, style: .relative)
                                        }.font(.caption).foregroundStyle(.secondary)
                                    }.frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
                                }.buttonStyle(.plain)
                                Button("workspace.today.markRead") { markRead(item) }
                                    .font(.caption).frame(minHeight: 44)
                            }.padding(.vertical, 4)
                        }
                    }
                }
                if !queuedPlans.isEmpty || (!hasLoadedFacts && error == nil) {
                    Section("workspace.today.upNext") {
                        if !hasLoadedFacts {
                            ProgressView().frame(minHeight: 44)
                        } else {
                            ForEach(queuedPlans) { plan in
                                Button { destination = .plans; notificationKey = nil } label: {
                                    VStack(alignment: .leading, spacing: 5) {
                                        Text(plan.title).foregroundStyle(.primary)
                                        Text(plan.date, format: .dateTime.month().day().hour().minute())
                                            .font(.subheadline).foregroundStyle(.secondary)
                                        Text("workspace.today.queuedInstance").font(.caption).foregroundStyle(.secondary)
                                    }.frame(maxWidth: .infinity, minHeight: 52, alignment: .leading).contentShape(Rectangle())
                                }.buttonStyle(.plain)
                            }
                        }
                    }
                }
                if hasLoadedFacts && waiting.isEmpty && running.isEmpty && currentUpdates.isEmpty && queuedPlans.isEmpty && unrepresentedExpertNames.isEmpty && error == nil {
                    Section {
                        VStack(alignment: .leading, spacing: 10) {
                            Text("workspace.today.empty").font(.headline)
                            Text("workspace.today.emptyDetail").font(.subheadline).foregroundStyle(.secondary)
                        }.padding(.vertical, 24)
                    }.listRowSeparator(.hidden)
                }
                if hasMoreFacts {
                    Section {
                        Text("workspace.today.moreFacts").font(.caption).foregroundStyle(.secondary)
                        HStack {
                            Button(L10n.chatTitle) {
                                NotificationCenter.default.post(name: .nolaOpenChatTab, object: nil)
                                NotificationCenter.default.post(name: .nolaSearchConversations, object: "")
                            }.frame(minHeight: 44)
                            Spacer()
                            Button(L10n.scheduledActionsTitle) { notificationKey = nil; destination = .plans }.frame(minHeight: 44)
                        }
                    }
                }
                if !recent.isEmpty {
                    Section("workspace.today.recent") {
                        ForEach(recent, id: \.id) { conversation in conversationRow(conversation) }
                    }
                }
                }
                .listRowInsets(EdgeInsets(top: 12, leading: pageInset, bottom: 12, trailing: pageInset))
                .listRowBackground(DesignTokens.backgroundColor)
                .listRowSeparator(.hidden)
            }
            .listStyle(.plain)
            .modifier(IOSWorkspaceTopEdge())
            .scrollContentBackground(.hidden)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            .navigationTitle("")
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(.hidden, for: .navigationBar)
            .refreshable { refresh(); await refreshTask?.value }
            .task(id: scenePhase) {
                guard scenePhase == .active else { refreshTask?.cancel(); return }
                refresh()
                while !Task.isCancelled {
                    do { try await Task.sleep(for: .seconds(5)) } catch { return }
                    guard !Task.isCancelled else { return }
                    refresh()
                }
            }
            .onDisappear { refreshTask?.cancel() }
            .accessibilityIdentifier("workspace.today")
        }
    }

    @ViewBuilder private func conversationRow(_ conversation: IOSWorkspaceConversationSummary) -> some View {
        Button {
            NotificationCenter.default.post(name: .nolaOpenChatTab, object: conversation.canonicalID)
        } label: {
            VStack(alignment: .leading, spacing: 5) {
                Text(IOSConversationTitlePresentationPolicy.displayTitle(conversation.title,
                    conversationID: conversation.id.uuidString, fallback: L10n.chatConversationDefaultTitle))
                    .font(.body.weight(.medium)).foregroundStyle(.primary)
                    .lineLimit(2)
                if persistedWaitingIDs.contains(conversation.id) {
                    Text("workspace.today.needsResponse").font(.subheadline).foregroundStyle(.secondary)
                } else if let execution = container.chatManager.executionForConversation(conversation.id) {
                    IOSWorkspaceExecutionStatus(execution: execution)
                }
                Text(conversation.lastActiveAt, style: .relative).font(.caption).foregroundStyle(.secondary)
            }.frame(maxWidth: .infinity, minHeight: 52, alignment: .leading).contentShape(Rectangle())
        }.buttonStyle(.plain).accessibilityIdentifier("workspace.conversation.\(conversation.id.uuidString.lowercased())")
    }
    private func refresh() {
        refreshTask?.cancel()
        let runtime = container.applicationRuntime
        let notificationStore = container.notificationStore
        refreshTask = Task { @MainActor in
            let worker = Task.detached(priority: .utility) {
                let facts = try IOSWorkspaceReadFacts.snapshot(runtime: runtime)
                try Task.checkCancellation()
                let notifications = normalizedNotificationOrder(try notificationStore?.fetchAll() ?? [])
                var seen = Set<UUID>()
                let conversations = (facts.conversations + facts.recent_conversations).compactMap { fact -> IOSWorkspaceConversationSummary? in
                    guard let id = UUID(uuidString: fact.conversation_id), seen.insert(id).inserted else { return nil }
                    return IOSWorkspaceConversationSummary(id: id, canonicalID: fact.conversation_id, title: fact.title,
                        lastActiveAt: Date(timeIntervalSince1970: Double(fact.updated_at_ms) / 1000))
                }
                let waiting = Set(facts.conversations.filter(\.needs_response).compactMap { UUID(uuidString: $0.conversation_id) })
                let running = Set(facts.conversations.filter { $0.active_run != nil || $0.expert_contexts.contains { $0.fact.active_run != nil } }.compactMap { UUID(uuidString: $0.conversation_id) })
                let plans = facts.queued_instances.map { run in
                    IOSWorkspaceQueuedPlan(id: run.occurrence_id, title: run.title ?? String(localized: "scheduled_actions.title"),
                        date: Date(timeIntervalSince1970: Double(run.scheduled_for_ms) / 1000))
                }
                let recent = facts.recent_conversations.compactMap { UUID(uuidString: $0.conversation_id) }
                let unrepresented = facts.unrepresented_expert_contexts.map(\.display_name)
                return (waiting, running, plans, facts.has_more_conversations || facts.has_more_queued_instances, recent, unrepresented, conversations, notifications)
            }
            do {
                let facts = try await withTaskCancellationHandler { try await worker.value }
                    onCancel: { worker.cancel() }
                guard !Task.isCancelled else { return }
                if persistedWaitingIDs != facts.0 { persistedWaitingIDs = facts.0 }
                if persistedRunningIDs != facts.1 { persistedRunningIDs = facts.1 }
                if !Self.areQueuedPlansEqual(queuedPlans, facts.2) { queuedPlans = facts.2 }
                if hasMoreFacts != facts.3 { hasMoreFacts = facts.3 }
                if persistedRecentIDs != facts.4 { persistedRecentIDs = facts.4 }
                if unrepresentedExpertNames != facts.5 { unrepresentedExpertNames = facts.5 }
                if conversations != facts.6 { conversations = facts.6 }
                if !Self.areNotificationsEqual(notifications, facts.7) { notifications = facts.7 }
                if !hasLoadedFacts { hasLoadedFacts = true }
                if error != nil { error = nil }
            } catch is CancellationError { }
            catch { if !Task.isCancelled { self.error = error.localizedDescription } }
        }
    }

    private func markRead(_ item: NotificationEntity) {
        do {
            guard let store = container.notificationStore else { return }
            try store.markRead(id: item.id)
            refresh()
        } catch { self.error = error.localizedDescription }
    }
    private static func areQueuedPlansEqual(_ lhs: [IOSWorkspaceQueuedPlan], _ rhs: [IOSWorkspaceQueuedPlan]) -> Bool {
        guard lhs.count == rhs.count else { return false }
        for (a, b) in zip(lhs, rhs) {
            if a.id != b.id || a.title != b.title || a.date != b.date { return false }
        }
        return true
    }

    private static func areNotificationsEqual(_ lhs: [NotificationEntity], _ rhs: [NotificationEntity]) -> Bool {
        guard lhs.count == rhs.count else { return false }
        for (a, b) in zip(lhs, rhs) {
            if a.id != b.id || a.isRead != b.isRead || a.status != b.status
                || a.title != b.title || a.body != b.body || a.createdAt != b.createdAt {
                return false
            }
        }
        return true
    }
}

nonisolated private struct IOSWorkspaceConversationSummary: Identifiable, Sendable, Equatable {
    let id: UUID
    let canonicalID: String
    let title: String
    let lastActiveAt: Date
}

private struct IOSWorkspaceExecutionStatus: View {
    @ObservedObject var execution: ChatManager
    var body: some View {
        Text(execution.getStateDescription()).font(.subheadline).foregroundStyle(.secondary)
    }
}

enum IOSWorkspaceDestination: String, CaseIterable, Identifiable, Hashable {
    case knowledge, sources, memory, plans, records, models, settings
    var id: String { rawValue }
    init?(page: Int) {
        switch page { case 0: self = .sources; case 1: self = .memory; case 2: self = .plans; case 3: self = .records; default: return nil }
    }
    var title: String {
        if self == .knowledge { return NSLocalizedString("information.knowledge", value: "Knowledge points", comment: "Information destination") }
        return NSLocalizedString("workspace.\(rawValue)", comment: "Workspace destination")
    }
    var informationTitle: String {
        switch self {
        case .memory: NSLocalizedString("information.memory", value: "Long-term memory", comment: "Information destination")
        case .records: NSLocalizedString("information.activity", value: "Activity", comment: "Information destination")
        default: title
        }
    }
    var informationDetail: String {
        switch self {
        case .knowledge: NSLocalizedString("information.knowledge.detail", value: "Conversation insights, with their sources preserved", comment: "Information entry detail")
        case .sources: NSLocalizedString("information.sources.detail", value: "Documents, connections, and access policies", comment: "Information entry detail")
        case .memory: NSLocalizedString("information.memory.detail", value: "Categories, evidence, and confidence", comment: "Information entry detail")
        case .plans: NSLocalizedString("information.plans.detail", value: "Schedules, status, and run history", comment: "Information entry detail")
        case .records: NSLocalizedString("information.activity.detail", value: "Items needing a response and execution records", comment: "Information entry detail")
        default: ""
        }
    }
    var iconAsset: String {
        switch self { case .knowledge: "nola-file"; case .sources: "nola-folder"; case .memory: "nola-person"; case .plans: "nola-calendar"; case .records: "nola-clock"; case .models: "nola-models"; case .settings: "nola-settings" }
    }
    var symbol: String {
        switch self { case .knowledge: "lightbulb"; case .sources: "folder"; case .memory: "brain"; case .plans: "calendar"; case .records: "bell"; case .models: "cpu"; case .settings: "gearshape" }
    }
}

/// Navigation content has no stack of its own. Each entry point supplies exactly
/// one container, while editors retain their existing sheets and cancellation guards.
struct IOSWorkspaceManagementContent: View {
    let destination: IOSWorkspaceDestination
    var initialDirectory: [IOSConversationDirectoryEntry]? = nil
    var notificationKey: String? = nil
    var notificationRequestID: UUID? = nil
    var onModelConfigured: ((ModelInfo) -> Void)? = nil
    var body: some View {
        Group {
            switch destination {
            case .knowledge: IOSKnowledgePointsView(initialDirectory: initialDirectory)
            case .sources: DataSourcesView()
            case .memory: PersonalIntelligenceDashboardView(embedded: true)
            case .plans: ScheduledActionsView(embedded: true)
            case .records:
                if notificationKey != nil || notificationRequestID != nil {
                    NotificationCenterView(initialDeepLinkKey: notificationKey,
                        ownsNavigationStack: false, deepLinkRequestID: notificationRequestID)
                } else { IOSConversationActivityView() }
            case .models: ModelsView(ownsNavigationStack: false, onConfigured: onModelConfigured)
            case .settings: SettingsView(ownsNavigationStack: false)
            }
        }
        .navigationTitle(destination.informationTitle)
        .navigationBarTitleDisplayMode(.inline)
    }
}

struct IOSWorkspaceManagementSheet: View {
    let destination: IOSWorkspaceDestination
    let notificationKey: String?
    var onModelConfigured: ((ModelInfo) -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        Group {
            if destination == .models {
                // Model configuration owns its cancellation and completion flow.
                ModelsView(onConfigured: onModelConfigured)
            } else {
                NavigationStack {
                    IOSWorkspaceManagementContent(destination: destination, notificationKey: notificationKey,
                        onModelConfigured: onModelConfigured)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button(L10n.close) { dismiss() }.frame(minHeight: 44)
                                    .accessibilityIdentifier("workspace.management.close")
                            }
                        }
                }
            }
        }
        .presentationDragIndicator(.visible)
    }
}

struct IOSInformationNavigationRequest: Identifiable, Equatable {
    let id = UUID()
    let destination: IOSWorkspaceDestination
    var notificationKey: String? = nil
}


private struct IOSInformationSummary: Sendable {
    var knowledgeCount: Int = 0
    var memoryCount: Int = 0
    var dataSourceCount: Int = 0
    var attentionSourceCount: Int = 0
    var lastUpdatedAt: Date?

    var totalCount: Int { knowledgeCount + memoryCount + dataSourceCount }
}

struct IOSInformationView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var directory: [IOSConversationDirectoryEntry] = []
    @State private var summary = IOSInformationSummary()
    @State private var directoryLoadedAt: Date?
    @State private var directoryError: String?
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @Binding var path: [IOSWorkspaceDestination]
    @Binding var pendingRequests: [IOSInformationNavigationRequest]
    var rootFooter: AnyView? = nil
    @State private var activeRequest: IOSInformationNavigationRequest?
    private let categories: [IOSWorkspaceDestination] = [.knowledge, .memory, .sources]

    var body: some View {
        NavigationStack(path: $path) {
            VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 22) {
                    if horizontalSizeClass != .compact {
                        IOSWorkspacePageHeading(title: String(localized: "navigation.library"), titleRowHeight: 56)
                            .accessibilityIdentifier("information.heading")
                    }

                    // Upper Half: Sculptural Liquid Glass Overview Hero
                    overviewHeroCard

                    if let directoryError {
                        HStack(spacing: 10) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(Color("NolaDanger"))
                            Text(directoryError)
                                .font(.footnote)
                                .foregroundStyle(.secondary)
                                .lineLimit(2)
                            Spacer()
                            Button("common.retry") { Task { await loadSummary(force: true) } }
                                .font(.footnote.weight(.semibold))
                        }
                        .padding(14)
                        .glassSurface(in: RoundedRectangle(cornerRadius: 16, style: .continuous), strong: false, showShadow: false, borderColor: Color("NolaDanger").opacity(0.35), interactive: false)
                    }

                    // Lower Half: Primary Library Entries
                    VStack(alignment: .leading, spacing: 10) {
                        Text("information.section.entries")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .tracking(0.5)
                            .padding(.horizontal, 4)

                        VStack(spacing: 0) {
                            ForEach(categories) { item in
                                Button {
                                    activeRequest = nil
                                    path.append(item)
                                } label: {
                                    HStack(spacing: 13) {
                                        Image(item.iconAsset)
                                            .resizable()
                                            .renderingMode(.template)
                                            .scaledToFit()
                                            .frame(width: 18, height: 18)
                                            .foregroundStyle(entryTint(for: item))
                                            .frame(width: 38, height: 38)
                                            .background(entryTint(for: item).opacity(0.13), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                                            .accessibilityHidden(true)
                                        VStack(alignment: .leading, spacing: 3) {
                                            Text(item.informationTitle)
                                                .font(.body.weight(.semibold))
                                                .foregroundStyle(DesignTokens.contentColor)
                                            Text(item.informationDetail)
                                                .font(.footnote)
                                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                                .lineLimit(1)
                                        }
                                        Spacer(minLength: 8)
                                        Text(entryCount(for: item), format: .number)
                                            .font(.subheadline.weight(.medium))
                                            .monospacedDigit()
                                            .foregroundStyle(DesignTokens.secondaryContentColor)
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 3)
                                            .background(Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: Capsule())
                                        Image(systemName: "chevron.right")
                                            .font(.caption.weight(.semibold))
                                            .foregroundStyle(.tertiary)
                                    }
                                    .frame(maxWidth: .infinity, minHeight: 64, alignment: .leading)
                                    .padding(.horizontal, 16)
                                    .padding(.vertical, 10)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(NolaPressableButtonStyle())
                                .accessibilityIdentifier("information.\(item.rawValue)")

                                if item != categories.last {
                                    Rectangle()
                                        .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                                        .frame(height: 0.5)
                                        .padding(.leading, 67)
                                        .accessibilityHidden(true)
                                }
                            }
                        }
                        .glassSurface(
                            in: RoundedRectangle(cornerRadius: 20, style: .continuous),
                            strong: false,
                            showShadow: true,
                            interactive: false
                        )
                    }
                }
                .padding(.horizontal, pageInset)
                .padding(.top, 10)
                .padding(.bottom, DesignTokens.pageBottomInset)
                .frame(maxWidth: DesignTokens.pageMaxWidth)
                .frame(maxWidth: .infinity)
            }
            .modifier(IOSWorkspaceTopEdge())
            .scrollContentBackground(.hidden)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
            if let rootFooter { rootFooter }
            }
            .navigationTitle("")
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(DesignTokens.backgroundColor, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
            .toolbar {
                if horizontalSizeClass == .compact {
                    IOSWorkspaceToolbarHeading(title: String(localized: "navigation.library"), identifier: "information.heading")
                }
            }
            .navigationDestination(for: IOSWorkspaceDestination.self) { item in
                IOSWorkspaceManagementContent(destination: item,
                    initialDirectory: directoryLoadedAt == nil ? nil : directory,
                    notificationKey: item == .records ? activeRequest?.notificationKey : nil,
                    notificationRequestID: item == .records ? activeRequest?.id : nil)
            }
        }
        .task { await loadSummary(force: false) }
        .refreshable { await loadSummary(force: true) }
        .onAppear { consumePendingRequest() }
        .onChange(of: pendingRequests) { _, _ in consumePendingRequest() }
        .onChange(of: path) { _, next in
            if next.isEmpty { activeRequest = nil; consumePendingRequest() }
        }
    }

    private var overviewHeroCard: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(alignment: .top, spacing: 12) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("information.hero.total")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Text(summary.totalCount, format: .number)
                        .font(.system(size: 38, weight: .semibold, design: .rounded))
                        .monospacedDigit()
                        .foregroundStyle(DesignTokens.contentColor)
                }
                Spacer(minLength: 8)
                HStack(spacing: 5) {
                    Image(systemName: "clock")
                        .font(.caption2.weight(.semibold))
                    if let updated = summary.lastUpdatedAt {
                        Text(updated, format: .dateTime.month().day().hour().minute())
                            .monospacedDigit()
                    } else {
                        Text("information.hero.notSynced")
                    }
                }
                .font(.caption.weight(.medium))
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: Capsule())
            }

            HStack(spacing: 0) {
                heroStatCell(titleKey: "information.stat.knowledge", count: summary.knowledgeCount, tint: Color("AccentColor"), target: .knowledge)
                Rectangle()
                    .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                    .frame(width: 0.75, height: 32)
                heroStatCell(titleKey: "information.stat.memory", count: summary.memoryCount, tint: .purple, target: .memory)
                Rectangle()
                    .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                    .frame(width: 0.75, height: 32)
                heroStatCell(titleKey: "information.stat.sources", count: summary.dataSourceCount, tint: Color("NolaSuccess"), target: .sources)
            }
            .padding(.vertical, 10)
            .background(Color.primary.opacity(colorScheme == .dark ? 0.05 : 0.035), in: RoundedRectangle(cornerRadius: 14, style: .continuous))

            Button {
                activeRequest = nil
                path.append(.sources)
            } label: {
                HStack(spacing: 10) {
                    Image(systemName: attentionSymbol)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(attentionTint)
                    VStack(alignment: .leading, spacing: 2) {
                        Text("information.hero.attention")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(attentionTint)
                        Text(attentionMessage)
                            .font(.footnote.weight(.medium))
                            .foregroundStyle(DesignTokens.contentColor)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                    Spacer(minLength: 4)
                    Image(systemName: "chevron.right")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.tertiary)
                }
                .padding(.horizontal, 12)
                .padding(.vertical, 10)
                .background(attentionTint.opacity(colorScheme == .dark ? 0.14 : 0.09), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("information.hero.attention")
        }
        .padding(18)
        .background {
            RadialGradient(
                colors: [
                    Color("AccentColor").opacity(colorScheme == .dark ? 0.18 : 0.10),
                    Color.clear
                ],
                center: .topTrailing,
                startRadius: 10,
                endRadius: 200
            )
            .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
        }
        .glassSurface(
            in: RoundedRectangle(cornerRadius: 22, style: .continuous),
            strong: false,
            showShadow: true,
            interactive: false
        )
    }

    private func heroStatCell(titleKey: LocalizedStringKey, count: Int, tint: Color, target: IOSWorkspaceDestination) -> some View {
        Button {
            activeRequest = nil
            path.append(target)
        } label: {
            VStack(spacing: 3) {
                Text(count, format: .number)
                    .font(.headline.weight(.semibold))
                    .monospacedDigit()
                    .foregroundStyle(DesignTokens.contentColor)
                HStack(spacing: 4) {
                    Circle().fill(tint).frame(width: 5, height: 5)
                    Text(titleKey)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private var attentionSymbol: String {
        if summary.attentionSourceCount > 0 { return "exclamationmark.circle.fill" }
        if summary.totalCount == 0 { return "sparkles" }
        return "checkmark.seal.fill"
    }

    private var attentionTint: Color {
        if summary.attentionSourceCount > 0 { return Color("NolaWarning") }
        if summary.totalCount == 0 { return Color("AccentColor") }
        return Color("NolaSuccess")
    }

    private var attentionMessage: String {
        if summary.attentionSourceCount > 0 {
            return String(format: String(localized: "information.hero.attentionSources"), summary.attentionSourceCount)
        }
        if summary.totalCount == 0 {
            return String(localized: "information.hero.attentionEmpty")
        }
        return String(localized: "information.hero.attentionHealthy")
    }

    private func entryTint(for item: IOSWorkspaceDestination) -> Color {
        switch item {
        case .knowledge: return Color("AccentColor")
        case .memory: return .purple
        default: return Color("NolaSuccess")
        }
    }

    private func entryCount(for item: IOSWorkspaceDestination) -> Int {
        switch item {
        case .knowledge: return summary.knowledgeCount
        case .memory: return summary.memoryCount
        default: return summary.dataSourceCount
        }
    }

    private func loadSummary(force: Bool) async {
        guard force || directoryLoadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        let runtime = container.applicationRuntime
        do {
            let result: ([IOSConversationDirectoryEntry], IOSInformationSummary) = try await Task.detached {
                let dir = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
                let knowledgeEntries = dir.filter { !$0.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
                let memories = (try? runtime.listMemories(limit: 1_000))?.filter { $0.deletedAtMs == nil } ?? []
                let sources = (try? runtime.listDataSources()) ?? []
                let attentionCount = sources.filter { $0.defaultEnabled && $0.lastSuccessfulReadAtMs == nil }.count

                var latestDate: Date? = knowledgeEntries.map(\.lastActiveAt).max()
                if let maxMemMs = memories.map(\.updatedAtMs).max() {
                    let d = Date(timeIntervalSince1970: Double(maxMemMs) / 1000.0)
                    if latestDate == nil || d > latestDate! { latestDate = d }
                }
                if let maxSrcMs = sources.compactMap(\.lastSuccessfulReadAtMs).max() {
                    let d = Date(timeIntervalSince1970: Double(maxSrcMs) / 1000.0)
                    if latestDate == nil || d > latestDate! { latestDate = d }
                }

                let snap = IOSInformationSummary(
                    knowledgeCount: knowledgeEntries.count,
                    memoryCount: memories.count,
                    dataSourceCount: sources.count,
                    attentionSourceCount: attentionCount,
                    lastUpdatedAt: latestDate
                )
                return (dir, snap)
            }.value
            try Task.checkCancellation()
            directory = result.0
            summary = result.1
            directoryLoadedAt = Date()
            directoryError = nil
        } catch is CancellationError { }
        catch { directoryError = error.localizedDescription }
    }

    private func consumePendingRequest() {
        // Never replace a pushed page: it may own an editor or permission sheet.
        // External requests wait until the user returns to the Information root.
        guard path.isEmpty, let request = pendingRequests.first else { return }
        activeRequest = request
        path.append(request.destination)
        pendingRequests.removeFirst()
    }
}


/// A reading surface over existing conversation knowledge, with the conversation
/// as the editing destination. No synthetic global knowledge store is introduced.
private struct IOSKnowledgePointsView: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @State private var conversations: [IOSConversationDirectoryEntry] = []
    @State private var hasLoaded = false
    @State private var loadError: String?
    @State private var searchText = ""
    @State private var expandedIDs: Set<UUID> = []

    init(initialDirectory: [IOSConversationDirectoryEntry]?) {
        _conversations = State(initialValue: Self.savedKnowledge(in: initialDirectory ?? []))
        _hasLoaded = State(initialValue: initialDirectory != nil)
    }

    private static func savedKnowledge(in directory: [IOSConversationDirectoryEntry]) -> [IOSConversationDirectoryEntry] {
        directory.filter { !$0.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    }

    private var filteredConversations: [IOSConversationDirectoryEntry] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return conversations }
        return conversations.filter { conversation in
            let displayTitle = IOSConversationTitlePresentationPolicy.displayTitle(
                conversation.title,
                conversationID: conversation.id.uuidString,
                fallback: L10n.chatConversationDefaultTitle
            )
            return displayTitle.localizedStandardContains(query)
                || conversation.knowledgePoints.localizedStandardContains(query)
        }
    }

    var body: some View {
        List {
            if let loadError {
                Text(loadError)
                    .foregroundStyle(.secondary)
                    .listRowBackground(DesignTokens.backgroundColor)
                    .listRowSeparatorTint(DesignTokens.borderColor)
                Button(String(localized: "common.retry")) { Task { await reload() } }
                    .frame(minHeight: 44)
                    .listRowBackground(DesignTokens.backgroundColor)
                    .listRowSeparatorTint(DesignTokens.borderColor)
            } else if !hasLoaded {
                ProgressView()
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 24)
                    .listRowSeparator(.hidden)
                    .listRowBackground(DesignTokens.backgroundColor)
            } else if conversations.isEmpty {
                Text(NSLocalizedString("information.knowledge.empty", value: "No conversation knowledge points yet.", comment: "Empty knowledge list"))
                    .foregroundStyle(.secondary).padding(.vertical, 20).listRowSeparator(.hidden)
                    .listRowBackground(DesignTokens.backgroundColor)
            } else if filteredConversations.isEmpty {
                ContentUnavailableView.search(text: searchText)
                    .listRowSeparator(.hidden)
                    .listRowBackground(DesignTokens.backgroundColor)
            }
            ForEach(filteredConversations) { conversation in
                let isExpanded = Binding<Bool>(
                    get: { expandedIDs.contains(conversation.id) },
                    set: { expanded in
                        if expanded { expandedIDs.insert(conversation.id) }
                        else { expandedIDs.remove(conversation.id) }
                    }
                )
                NolaCard {
                    DisclosureGroup(isExpanded: isExpanded) {
                        VStack(alignment: .leading, spacing: 10) {
                            ChatMarkdownView(content: conversation.knowledgePoints)
                                .textSelection(.enabled)
                                .padding(.top, 6)
                            Button {
                                dismiss()
                                NotificationCenter.default.post(name: .nolaOpenChatTab, object: conversation.canonicalID)
                            } label: {
                                Label(
                                    NSLocalizedString("information.knowledge.open_conversation", value: "Open conversation", comment: "Open source conversation from knowledge point"),
                                    systemImage: "bubble.left"
                                )
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.actionColor)
                                .frame(minHeight: 44)
                            }
                            .buttonStyle(.borderless)
                        }
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(IOSConversationTitlePresentationPolicy.displayTitle(conversation.title,
                                conversationID: conversation.id.uuidString, fallback: L10n.chatConversationDefaultTitle))
                                .font(.body.weight(.semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                                .lineLimit(2)
                            if !expandedIDs.contains(conversation.id) {
                                Text(conversation.knowledgePoints)
                                    .font(.caption)
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                    .lineLimit(2)
                            }
                            Text(conversation.lastActiveAt, format: .dateTime.month().day())
                                .font(.caption2)
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                }
                .listRowSeparator(.hidden)
                .listRowBackground(DesignTokens.backgroundColor)
                .listRowInsets(EdgeInsets(top: 6, leading: pageInset, bottom: 6, trailing: pageInset))
            }
        }
        .listStyle(.plain)
        .scrollContentBackground(.hidden)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .searchable(
            text: $searchText,
            prompt: Text(NSLocalizedString("information.knowledge.search", value: "Search knowledge points", comment: "Search knowledge points"))
        )
        .task { await reload() }
        .refreshable { await reload() }
        .accessibilityIdentifier("information.knowledge.list")
    }

    private func reload() async {
        let runtime = container.applicationRuntime
        do {
            let loaded = try await Task.detached { try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime) }.value
            try Task.checkCancellation()
            conversations = Self.savedKnowledge(in: loaded)
            hasLoaded = true
            loadError = nil
        } catch is CancellationError { }
        catch {
            hasLoaded = true
            loadError = error.localizedDescription
        }
    }
}

struct IOSWorkspaceTopEdge: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) {
            content.scrollEdgeEffectHidden(true, for: .top)
        } else {
            content
        }
    }
}

/// A visible root navigation bar keeps UIKit's top inset stable through a push.
struct IOSWorkspaceToolbarHeading: ToolbarContent {
    let title: String
    let identifier: String

    private var heading: some View {
        Text(title)
            .font(.system(size: 24, weight: .semibold))
            .fixedSize(horizontal: true, vertical: false)
            .foregroundStyle(DesignTokens.contentColor)
            .accessibilityAddTraits(.isHeader)
            .accessibilityIdentifier(identifier)
    }

    var body: some ToolbarContent {
        if #available(iOS 26.0, *) {
            ToolbarItem(placement: .topBarLeading) { heading }
                .sharedBackgroundVisibility(.hidden)
        } else {
            ToolbarItem(placement: .topBarLeading) { heading }
        }
    }
}

struct IOSWorkspacePageHeading: View {
    let title: String
    var subtitle: String? = nil
    var titleRowHeight: CGFloat? = nil
    @ScaledMetric(relativeTo: .title) private var titleLineSpacing: CGFloat = 2
    var body: some View {
        VStack(alignment: .leading, spacing: 5) {
            Text(title)
                .font(.system(size: 26, weight: .semibold))
                .lineSpacing(titleLineSpacing)
                .foregroundStyle(DesignTokens.contentColor)
                .frame(minHeight: titleRowHeight, alignment: .leading)
                .accessibilityAddTraits(.isHeader)
            if let subtitle {
                Text(subtitle).font(.subheadline).foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }.frame(maxWidth: .infinity, alignment: .leading)
    }
}


struct IOSConversationActivityView: View {
    var isRootTab = false
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @EnvironmentObject private var container: ServiceContainer
    @State private var nextPlan: AppleTodayQueuedInstance?
    @State private var plansLoadedAt: Date?
    @State private var plansError: String?
    var body: some View {
        let runtime = container.applicationRuntime
        VStack(spacing: 0) {
        if isRootTab && horizontalSizeClass != .compact {
            IOSWorkspacePageHeading(title: String(localized: "information.activity"), titleRowHeight: 56)
                .padding(.horizontal, pageInset)
                .padding(.top, 4)
                .padding(.bottom, 4)
        }
        NavigationLink { ScheduledActionsView(embedded: true) } label: {
            HStack(spacing: 12) {
                Image(systemName: "calendar")
                    .font(.system(size: 16, weight: .medium))
                    .foregroundStyle(DesignTokens.actionColor)
                    .frame(width: 34, height: 34)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                VStack(alignment: .leading, spacing: 3) {
                    Text("workspace.plans").font(.subheadline.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                    if let nextPlan {
                        Text(nextPlan.title ?? String(localized: "workspace.plans")).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1)
                        Text(Date(timeIntervalSince1970: Double(nextPlan.scheduled_for_ms) / 1000),
                            format: .dateTime.month().day().hour().minute()).font(.caption).foregroundStyle(DesignTokens.secondaryContentColor)
                    } else {
                        Text(NSLocalizedString("workspace.plans.empty_subtitle", value: "No upcoming scheduled plans", comment: "Empty subtitle when no scheduled plans are queued"))
                            .font(.caption)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(1)
                    }
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.tertiary)
            }.frame(maxWidth: .infinity, minHeight: 56, alignment: .leading).padding(.horizontal, 14).padding(.vertical, 10)
                .background(
                    NolaSurfaceBackground(
                        fill: DesignTokens.surfaceColor,
                        border: Color.primary.opacity(0.08),
                        cornerRadius: DesignTokens.radius_card
                    )
                )
                .contentShape(Rectangle())
        }.buttonStyle(NolaPressableButtonStyle()).padding(.horizontal, pageInset).padding(.top, 8)
            .accessibilityIdentifier("activity.plans")
        if let plansError {
            HStack(spacing: 10) {
                Text(plansError)
                    .font(.footnote)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(NSLocalizedString("common.retry", value: "Retry", comment: "Retry")) {
                    Task { await loadNextPlan(force: true) }
                }
                .buttonStyle(NolaSecondaryButtonStyle())
                .frame(minHeight: 44)
            }
            .padding(.horizontal, pageInset)
            .padding(.top, 6)
        }
        AppleActivityView(horizontalInset: pageInset, load: { query in
            try await Task.detached { try IOSWorkspaceReadFacts.activity(runtime: runtime, query: query) }.value
        }, detail: { entry in
            try await Task.detached { try IOSWorkspaceReadFacts.activityDetail(runtime: runtime, entry: entry) }.value
        }, openSource: { source in
            if UUID(uuidString: source) != nil {
                NotificationCenter.default.post(name: .nolaOpenChatTab, object: source)
            }
        }, canOpenSource: { UUID(uuidString: $0) != nil }, executeAction: { action, entry in
            let command: AgentCoreJSONValue?
            switch action.id {
            case "merge_branch":
                let wid = action.target_id ?? entry.work_id ?? ""
                command = wid.isEmpty ? nil : .object(["type": .string("orchestration_merge"), "work_id": .string(wid)])
            case "discard_branch":
                let wid = action.target_id ?? entry.work_id ?? ""
                command = wid.isEmpty ? nil : .object(["type": .string("orchestration_discard"), "work_id": .string(wid)])
            case "mark_read":
                let nid = action.target_id ?? entry.notification_id ?? ""
                command = nid.isEmpty ? nil : .object(["type": .string("notifications_mark_read"), "id": .string(nid)])
            default:
                command = nil
            }
            guard let command else { return }
            await Task.detached {
                _ = try? runtime.executeAgentCommand(command)
            }.value
        })
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle(isRootTab ? "" : String(localized: "information.activity"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if isRootTab && horizontalSizeClass == .compact {
                IOSWorkspaceToolbarHeading(title: String(localized: "information.activity"), identifier: "activity.heading")
            }
        }
        .toolbarBackground(.hidden, for: .navigationBar)
        .task {
            await loadNextPlan(force: false)
        }
    }

    private func loadNextPlan(force: Bool) async {
        guard force || plansLoadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        let runtime = container.applicationRuntime
        do {
            let facts = try await Task.detached { try IOSWorkspaceReadFacts.snapshot(runtime: runtime) }.value
            try Task.checkCancellation()
            nextPlan = facts.queued_instances.min { $0.scheduled_for_ms < $1.scheduled_for_ms }
            plansLoadedAt = Date()
            plansError = nil
        } catch is CancellationError { }
        catch { plansError = error.localizedDescription }
    }
}


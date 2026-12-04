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

    private var waiting: [IOSWorkspaceConversationSummary] {
        conversations.filter {
            if persistedWaitingIDs.contains($0.id) { return true }
            guard let execution = container.chatManager.executionForConversation($0.id) else { return false }
            return execution.pendingHostPermissionRequest != nil || execution.localAgentPermissionRequest != nil
                || execution.remoteRunNeedsResume || execution.unknownEffectRecovery != nil
        }
    }
    private var running: [IOSWorkspaceConversationSummary] {
        let waitingIDs = Set(waiting.map(\.id))
        return conversations.filter { !waitingIDs.contains($0.id) &&
            (persistedRunningIDs.contains($0.id) || container.chatManager.executionForConversation($0.id)?.processingState.blocksInput == true) }
    }
    private var recent: [IOSWorkspaceConversationSummary] {
        let priorityIDs = Set((waiting + running).map(\.id))
        return persistedRecentIDs.filter { !priorityIDs.contains($0) }.compactMap { id in conversations.first { $0.id == id } }
    }
    private var updates: [NotificationEntity] {
        notifications.filter { !$0.isRead && $0.status != .cancelled }.prefix(8).map { $0 }
    }

    var body: some View {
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
                if !updates.isEmpty {
                    Section("workspace.today.updates") {
                        ForEach(updates) { item in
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
                if hasLoadedFacts && waiting.isEmpty && running.isEmpty && updates.isEmpty && queuedPlans.isEmpty && unrepresentedExpertNames.isEmpty && error == nil {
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
                persistedWaitingIDs = facts.0
                persistedRunningIDs = facts.1
                queuedPlans = facts.2
                hasMoreFacts = facts.3
                persistedRecentIDs = facts.4
                unrepresentedExpertNames = facts.5
                conversations = facts.6
                notifications = facts.7
                hasLoadedFacts = true
                error = nil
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
}

nonisolated private struct IOSWorkspaceConversationSummary: Identifiable, Sendable {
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


struct IOSInformationView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var directory: [IOSConversationDirectoryEntry] = []
    @State private var directoryLoadedAt: Date?
    @State private var directoryError: String?
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }
    @Binding var path: [IOSWorkspaceDestination]
    @Binding var pendingRequests: [IOSInformationNavigationRequest]
    @State private var activeRequest: IOSInformationNavigationRequest?
    private let categories: [IOSWorkspaceDestination] = [.knowledge, .memory, .sources]

    var body: some View {
        NavigationStack(path: $path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if horizontalSizeClass != .compact {
                        IOSWorkspacePageHeading(title: String(localized: "navigation.library"), titleRowHeight: 56)
                            .accessibilityIdentifier("information.heading")
                    }

                    VStack(spacing: 0) {
                        ForEach(categories) { item in
                            Button {
                                activeRequest = nil
                                path.append(item)
                            } label: {
                                HStack(spacing: 12) {
                                    Image(item.iconAsset)
                                        .resizable()
                                        .renderingMode(.template)
                                        .scaledToFit()
                                        .frame(width: 18, height: 18)
                                        .foregroundStyle(DesignTokens.actionColor)
                                        .frame(width: 34, height: 34)
                                        .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                        .accessibilityHidden(true)
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(item.informationTitle)
                                            .font(.body.weight(.medium))
                                            .foregroundStyle(DesignTokens.contentColor)
                                        Text(item.informationDetail)
                                            .font(.footnote)
                                            .foregroundStyle(DesignTokens.secondaryContentColor)
                                            .fixedSize(horizontal: false, vertical: true)
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: "chevron.right")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.tertiary)
                                }
                                .frame(maxWidth: .infinity, minHeight: 58, alignment: .leading)
                                .padding(.horizontal, 14)
                                .padding(.vertical, 10)
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            .accessibilityIdentifier("information.\(item.rawValue)")

                            if item != categories.last {
                                Rectangle()
                                    .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                                    .frame(height: 0.5)
                                    .padding(.leading, 60)
                                    .accessibilityHidden(true)
                            }
                        }
                    }
                    .background(
                        NolaSurfaceBackground(
                            fill: DesignTokens.surfaceColor,
                            border: Color.primary.opacity(0.08),
                            cornerRadius: DesignTokens.radius_card
                        )
                    )
                    .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))

                    if let directoryError {
                        NolaCard {
                            Text(directoryError).font(.footnote).foregroundStyle(.secondary)
                            Button("common.retry") { Task { await loadDirectory(force: true) } }
                                .buttonStyle(NolaSecondaryButtonStyle())
                                .frame(minHeight: 44)
                        }
                    }

                    if !directory.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text(recentKnowledge.contains(where: { !$0.knowledgePoints.isEmpty })
                                ? String(localized: "information.recentKnowledge") : String(localized: "information.recentConversations"))
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .textCase(.uppercase)
                                .tracking(0.5)
                                .padding(.horizontal, 4)

                            let items = Array(recentKnowledge.prefix(3))
                            VStack(spacing: 0) {
                                ForEach(items) { item in
                                    Button { NotificationCenter.default.post(name: .nolaOpenChatTab, object: item.canonicalID) } label: {
                                        VStack(alignment: .leading, spacing: 5) {
                                            HStack(alignment: .firstTextBaseline, spacing: 8) {
                                                Text(IOSConversationTitlePresentationPolicy.displayTitle(item.title,
                                                    conversationID: item.id.uuidString, fallback: L10n.chatConversationDefaultTitle))
                                                    .font(.body.weight(.medium))
                                                    .foregroundStyle(DesignTokens.contentColor)
                                                    .lineLimit(1)
                                                Spacer(minLength: 6)
                                                Text(item.lastActiveAt, format: .dateTime.month().day())
                                                    .font(.caption)
                                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                                    .monospacedDigit()
                                            }
                                            if !item.knowledgePoints.isEmpty {
                                                Text(item.knowledgePoints)
                                                    .font(.footnote)
                                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                                    .lineLimit(2)
                                            }
                                        }
                                        .frame(maxWidth: .infinity, minHeight: 52, alignment: .leading)
                                        .padding(.horizontal, 14)
                                        .padding(.vertical, 10)
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(NolaPressableButtonStyle())

                                    if item.id != items.last?.id {
                                        Rectangle()
                                            .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                                            .frame(height: 0.5)
                                            .padding(.leading, 14)
                                            .accessibilityHidden(true)
                                    }
                                }
                            }
                            .background(
                                NolaSurfaceBackground(
                                    fill: DesignTokens.surfaceColor,
                                    border: Color.primary.opacity(0.08),
                                    cornerRadius: DesignTokens.radius_card
                                )
                            )
                            .clipShape(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                        }
                    }
                }
                .padding(.horizontal, pageInset)
                .padding(.top, 8)
                .padding(.bottom, DesignTokens.pageBottomInset)
                .frame(maxWidth: DesignTokens.pageMaxWidth)
                .frame(maxWidth: .infinity)
            }
            .modifier(IOSWorkspaceTopEdge())
            .scrollContentBackground(.hidden)
            .background(DesignTokens.backgroundColor.ignoresSafeArea())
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
        .task { await loadDirectory(force: false) }
        .refreshable { await loadDirectory(force: true) }
        .onAppear { consumePendingRequest() }
        .onChange(of: pendingRequests) { _, _ in consumePendingRequest() }
        .onChange(of: path) { _, next in
            if next.isEmpty { activeRequest = nil; consumePendingRequest() }
        }
    }

    private var recentKnowledge: [IOSConversationDirectoryEntry] {
        let saved = directory.filter { !$0.knowledgePoints.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        return saved.isEmpty ? directory : saved
    }

    private func loadDirectory(force: Bool) async {
        guard force || directoryLoadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        let runtime = container.applicationRuntime
        do {
            let loaded = try await Task.detached { try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime) }.value
            try Task.checkCancellation()
            directory = loaded; directoryLoadedAt = Date(); directoryError = nil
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
        IOSActivityFeedView(pageInset: pageInset, load: { query in
            try await Task.detached { try IOSWorkspaceReadFacts.activity(runtime: runtime, query: query) }.value
        }, detail: { entry in
            try await Task.detached { try IOSWorkspaceReadFacts.activityDetail(runtime: runtime, entry: entry) }.value
        }, openSource: { source in
            if UUID(uuidString: source) != nil {
                NotificationCenter.default.post(name: .nolaOpenChatTab, object: source)
            }
        }, canOpenSource: { UUID(uuidString: $0) != nil })
        }
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .navigationTitle(isRootTab ? "" : String(localized: "information.activity"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if isRootTab && horizontalSizeClass == .compact {
                IOSWorkspaceToolbarHeading(title: String(localized: "information.activity"), identifier: "activity.heading")
            }
            ToolbarItem(placement: .topBarTrailing) {
                NavigationLink {
                    NotificationCenterView(ownsNavigationStack: false)
                        .environmentObject(container)
                } label: {
                    Image(systemName: "bell")
                        .font(.system(size: 17, weight: .medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(width: 44, height: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(L10n.notificationsTitle)
                .accessibilityIdentifier("activity.notifications")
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

private struct IOSActivityFeedView: View {
    @Environment(\.colorScheme) private var colorScheme
    let pageInset: CGFloat
    let load: @MainActor (AppleActivityQuery) async throws -> AppleActivityPage
    let detail: @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?
    let openSource: (String) -> Void
    let canOpenSource: (String) -> Bool

    @State private var entries: [AppleActivityEntry] = []
    @State private var cursor: AppleActivityCursor?
    @State private var source = "all"
    @State private var query = ""
    @State private var attention = false
    @State private var busy = false
    @State private var error: String?
    @State private var retryMore = false
    @State private var errorRequestKey: String?
    @State private var selected: AppleActivityEntry?
    @State private var loadedRequestKey: String?
    @State private var loadedAt: Date?
    @State private var loadGeneration: UInt64 = 0
    @State private var activeRequestKey: String?

    private let actionSize: CGFloat = 44
    private var requestKey: String { "\(source)|\(attention)|\(query)" }
    private var errorForCurrentQuery: String? { errorRequestKey == requestKey ? error : nil }
    private var waitingForCurrentQuery: Bool { loadedRequestKey != requestKey }

    private var displayEntries: [AppleActivityEntry] {
        guard !waitingForCurrentQuery else { return [] }
        return entries.filter(\.needs_response) + entries.filter { !$0.needs_response }
    }

    var body: some View {
        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 2) {
                    sourceButton("all", title: Text("activity.all"))
                    sourceButton("conversation", title: Text("activity.conversation"))
                    sourceButton("agent", title: Text("activity.agent"))
                    sourceButton("automation", title: Text("activity.plan"))
                }
                .padding(3)
                .background(
                    Capsule()
                        .fill(Color.primary.opacity(colorScheme == .dark ? 0.06 : 0.045))
                        .overlay {
                            Capsule()
                                .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.08), lineWidth: 0.75)
                        }
                )
                .accessibilityElement(children: .contain)
                .accessibilityLabel(Text("activity.source"))

                HStack(spacing: 10) {
                    Text("workspace.today.needsResponse")
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.contentColor)
                    Spacer(minLength: 8)
                    Toggle("workspace.today.needsResponse", isOn: $attention)
                        .labelsHidden()
                        .toggleStyle(.switch)
                        .tint(DesignTokens.switchTintColor)
                        .controlSize(.small)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .background(
                    NolaSurfaceBackground(
                        fill: DesignTokens.surfaceColor,
                        border: Color.primary.opacity(0.08),
                        cornerRadius: DesignTokens.radius_card
                    )
                )

                HStack(spacing: 8) {
                    Text("activity.localScope")
                        .font(.caption)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Spacer(minLength: 8)
                    if !waitingForCurrentQuery && !entries.isEmpty {
                        HStack(spacing: 4) {
                            Text(entries.count, format: .number).monospacedDigit()
                            Text("activity.recentLoaded")
                        }
                        .font(.caption)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    }
                }
                .padding(.horizontal, 2)
            }
            .padding(.horizontal, pageInset)
            .padding(.top, 12)
            .padding(.bottom, 6)

            if let error = errorForCurrentQuery {
                VStack(alignment: .leading, spacing: 6) {
                    Text(error).foregroundStyle(.secondary)
                    Button("common.retry") { requestReload(more: retryMore) }
                        .disabled(busy)
                        .accessibilityIdentifier("activity.retry")
                }
                .padding(.horizontal, pageInset)
                .padding(.vertical, 8)
            }

            HStack(spacing: 8) {
                HStack(spacing: 8) {
                    Image(systemName: "magnifyingglass")
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                    TextField(text: $query, prompt: Text("activity.search").foregroundStyle(Color.secondary)) {
                        Text("activity.search")
                    }
                    .textFieldStyle(.plain)
                    .accessibilityIdentifier("activity.search")
                    if !query.isEmpty {
                        Button {
                            query = ""
                        } label: {
                            Image(systemName: "xmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel(Text("common.clear"))
                    }
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 42)
                .background(DesignTokens.surfaceColor, in: Capsule())
                .overlay {
                    Capsule()
                        .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                }

                Button { requestReload(more: false) } label: {
                    Label("activity.refresh", systemImage: "arrow.clockwise")
                        .labelStyle(.iconOnly)
                        .frame(minWidth: actionSize, minHeight: actionSize)
                }
                .buttonStyle(.plain)
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .background(DesignTokens.surfaceColor, in: Circle())
                .overlay {
                    Circle()
                        .strokeBorder(DesignTokens.hairlineBorderColor(for: colorScheme), lineWidth: 0.75)
                }
                .disabled(busy)
                .help(Text("activity.refresh"))
                .accessibilityIdentifier("activity.refresh")
            }
            .padding(.horizontal, pageInset)
            .padding(.vertical, 6)

            List {
                if displayEntries.isEmpty && !busy && !waitingForCurrentQuery && errorForCurrentQuery == nil {
                    VStack(spacing: 12) {
                        if !query.isEmpty {
                            ContentUnavailableView.search(text: query)
                        } else {
                            Image(systemName: "clock.arrow.circlepath")
                                .font(.system(size: 20, weight: .semibold))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .frame(width: 48, height: 48)
                                .background(
                                    DesignTokens.rowFillColor,
                                    in: RoundedRectangle(cornerRadius: 14, style: .continuous)
                                )
                                .accessibilityHidden(true)

                            Group {
                                if attention {
                                    Text("activity.emptyResponse")
                                } else if source != "all" {
                                    Text("Adjust the filters or search query.")
                                } else {
                                    Text("information.activity.empty")
                                }
                            }
                            .font(.subheadline)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .multilineTextAlignment(.center)
                        }

                        if source != "all" || attention || !query.isEmpty {
                            Button("Reset Filters") { source = "all"; attention = false; query = "" }
                                .buttonStyle(NolaSecondaryButtonStyle())
                                .frame(minHeight: actionSize)
                                .accessibilityIdentifier("activity.resetFilters")
                        }
                    }
                    .frame(maxWidth: .infinity)
                    .padding(.horizontal, 24)
                    .padding(.vertical, 48)
                    .listRowBackground(Color.clear)
                    .listRowSeparator(.hidden)
                }

                ForEach(displayEntries) { entry in
                    Button { selected = entry } label: {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                                .font(.body.weight(.medium))
                                .foregroundStyle(.primary)
                                .lineLimit(2)
                            HStack(spacing: 6) {
                                Text(LocalizedStringKey("activity.status." + entry.status))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(statusTint(for: entry.status))
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2.5)
                                    .background(statusTint(for: entry.status).opacity(0.12), in: Capsule())
                                Text(LocalizedStringKey(entry.source == "agent" ? "activity.agent" : entry.source == "automation" ? "activity.plan" : "activity.conversation"))
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2.5)
                                    .background(Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: Capsule())
                                Spacer()
                                Text(entry.date, format: .dateTime.month().day().hour().minute())
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .monospacedDigit()
                            }
                            if entry.needs_response {
                                Text("workspace.today.waiting")
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(Color("NolaWarning"))
                            }
                        }
                        .frame(maxWidth: .infinity, minHeight: actionSize, alignment: .leading)
                        .padding(.vertical, 6)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(Color.clear)
                    .accessibilityIdentifier("activity.run.\(entry.run_id)")
                }

                if cursor != nil && !waitingForCurrentQuery && errorForCurrentQuery == nil {
                    Button("activity.loadMore") { requestReload(more: true) }
                        .frame(maxWidth: .infinity, minHeight: actionSize)
                        .disabled(busy)
                        .listRowBackground(Color.clear)
                        .accessibilityIdentifier("activity.loadMore")
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .overlay(alignment: .bottom) {
                if busy || (waitingForCurrentQuery && errorForCurrentQuery == nil) {
                    ProgressView()
                        .padding(10)
                        .background(.regularMaterial, in: Capsule())
                        .padding(8)
                        .accessibilityIdentifier("activity.loading")
                }
            }
        }
        .background(DesignTokens.backgroundColor)
        .task(id: requestKey) {
            guard loadedRequestKey != requestKey || loadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
            guard activeRequestKey != requestKey else { return }
            let scheduledGeneration = loadGeneration
            if loadedRequestKey != nil && loadedRequestKey != requestKey {
                do { try await Task.sleep(nanoseconds: 200_000_000) } catch { return }
            }
            guard scheduledGeneration == loadGeneration, activeRequestKey != requestKey else { return }
            await reload(more: false)
        }
        .sheet(item: $selected) { entry in
            NavigationStack {
                AppleActivityDetailView(entry: entry, load: { target in try await detail(target) }, openSource: openSource, canOpenSource: canOpenSource)
            }
        }
        .onDisappear {
            loadGeneration &+= 1
            activeRequestKey = nil
            busy = false
        }
    }

    private func statusTint(for status: String) -> Color {
        switch status {
        case "completed", "answered", "action_completed": return Color("NolaSuccess")
        case "failed": return Color("NolaDanger")
        case "running", "in_progress": return Color("AccentColor")
        case "waiting", "pending", "waiting_input", "waiting_for_input", "blocked", "incomplete": return Color("NolaWarning")
        default: return .secondary
        }
    }

    private func sourceButton(_ value: String, title: Text) -> some View {
        let isSelected = source == value
        return Button { source = value } label: {
            title
                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                .foregroundStyle(isSelected ? Color.primary : Color.secondary)
                .lineLimit(1)
                .minimumScaleFactor(0.85)
                .frame(maxWidth: .infinity, minHeight: max(36, actionSize - 6))
                .background {
                    if isSelected {
                        Capsule()
                            .fill(colorScheme == .dark ? Color.white.opacity(0.11) : Color("NolaSurface"))
                            .overlay {
                                Capsule()
                                    .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.08), lineWidth: 0.5)
                            }
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier("activity.source." + value)
        .help(title)
    }

    private func reload(more: Bool) async {
        let key = requestKey
        guard activeRequestKey != key else { return }
        guard !more || (!busy && !waitingForCurrentQuery && cursor != nil) else { return }
        loadGeneration &+= 1
        let generation = loadGeneration
        busy = true
        activeRequestKey = key
        error = nil
        errorRequestKey = nil
        defer { if generation == loadGeneration { busy = false; activeRequestKey = nil } }
        do {
            let page = try await load(.init(
                source: source == "all" ? nil : source,
                needs_response: attention,
                query: query,
                cursor: more ? cursor : nil,
                limit: 40
            ))
            try Task.checkCancellation()
            guard key == requestKey, generation == loadGeneration else { return }
            entries = more ? entries + page.entries : page.entries
            cursor = page.next_cursor
            loadedRequestKey = key
            loadedAt = Date()
            error = nil
        } catch is CancellationError { }
        catch {
            if key == requestKey, generation == loadGeneration {
                self.error = error.localizedDescription
                errorRequestKey = key
                retryMore = more
            }
        }
    }

    private func requestReload(more: Bool) {
        let ticket = loadGeneration
        Task {
            guard ticket == loadGeneration else { return }
            await reload(more: more)
        }
    }
}

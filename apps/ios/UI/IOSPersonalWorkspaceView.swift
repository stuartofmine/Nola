// SPDX-License-Identifier: Apache-2.0
import SwiftUI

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
        case .sources: NSLocalizedString("data_sources.title", value: "Data Sources", comment: "Information destination")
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

                    if summary.attentionSourceCount > 0 {
                        Button {
                            activeRequest = nil
                            path.append(.sources)
                        } label: {
                            HStack(spacing: 12) {
                                Image(systemName: "exclamationmark.circle")
                                    .foregroundStyle(DesignTokens.warningColor)
                                Text(String(format: String(localized: "information.hero.attentionSources"),
                                            summary.attentionSourceCount))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(DesignTokens.contentColor)
                                    .multilineTextAlignment(.leading)
                                Spacer()
                                Image(systemName: "chevron.right")
                                    .font(.caption)
                                    .foregroundStyle(.tertiary)
                            }
                            .padding(16)
                            .glassSurface(
                                in: RoundedRectangle(cornerRadius: 18, style: .continuous),
                                strong: false,
                                borderColor: DesignTokens.hairlineBorderColor(for: colorScheme),
                                borderWidth: 0.7,
                                interactive: false
                            )
                        }
                        .buttonStyle(.plain)
                        .accessibilityIdentifier("information.hero.attention")
                    }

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

                    VStack(alignment: .leading, spacing: 10) {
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
                                            .foregroundStyle(DesignTokens.contentColor)
                                            .frame(width: 22, height: 22)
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
                                        Text(entryCount(for: item), format: .number)
                                            .font(.subheadline.weight(.medium))
                                            .monospacedDigit()
                                            .foregroundStyle(DesignTokens.secondaryContentColor)
                                        Image(systemName: "chevron.right")
                                            .font(.caption.weight(.semibold))
                                            .foregroundStyle(.tertiary)
                                    }
                                    .frame(maxWidth: .infinity, minHeight: 54, alignment: .leading)
                                    .padding(.horizontal, 14)
                                    .padding(.vertical, 6)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(NolaPressableButtonStyle())
                                .accessibilityIdentifier("information.\(item.rawValue)")

                                if item != categories.last {
                                    Rectangle()
                                        .fill(DesignTokens.hairlineBorderColor(for: colorScheme))
                                        .frame(height: 0.5)
                                        .padding(.leading, 49)
                                        .accessibilityHidden(true)
                                }
                            }
                        }
                        .glassSurface(
                            in: RoundedRectangle(cornerRadius: 18, style: .continuous),
                            strong: false,
                            borderColor: DesignTokens.hairlineBorderColor(for: colorScheme),
                            borderWidth: 0.7,
                            interactive: false
                        )
                        if let updated = summary.lastUpdatedAt {
                            Text(updated, format: .dateTime.month().day().hour().minute())
                                .font(.footnote)
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .padding(.horizontal, 4)
                        }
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
                let active = runtime.intelligenceSnapshot()?.projectedActiveMemories
                let memories = (try? runtime.listMemories())?.filter { $0.deletedAtMs == nil } ?? []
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
                    memoryCount: active?.count ?? memories.count,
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


@MainActor
private enum IOSKnowledgePointsCache {
    static var directory: [IOSConversationDirectoryEntry]?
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
        let seeded = initialDirectory
            ?? IOSKnowledgePointsCache.directory
            ?? (IOSConversationDirectoryCache.directorySnapshot != nil ? IOSConversationDirectoryCache.conversations : nil)
        _conversations = State(initialValue: Self.savedKnowledge(in: seeded ?? []))
        _hasLoaded = State(initialValue: seeded != nil)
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
            IOSKnowledgePointsCache.directory = loaded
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
                .font(.title2.weight(.semibold))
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
    @State private var actionError: String?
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
                    .frame(width: 22, height: 22)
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
            }.frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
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
        if let actionError {
            HStack(spacing: 10) {
                Image(systemName: "exclamationmark.triangle.fill")
                    .foregroundStyle(.red)
                Text(actionError)
                    .font(.footnote)
                    .foregroundStyle(.red)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button {
                    self.actionError = nil
                } label: {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }
            .padding(10)
            .background(Color.red.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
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
            actionError = nil
            do {
                _ = try await Task.detached {
                    try runtime.executeAgentCommand(command)
                }.value
            } catch is CancellationError {
            } catch {
                actionError = error.localizedDescription
            }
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


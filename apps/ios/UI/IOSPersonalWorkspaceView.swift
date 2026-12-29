// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UIKit

enum IOSWorkspaceDestination: String, CaseIterable, Identifiable, Hashable {
    case knowledge, sources, memory, plans, records, models, settings
    var id: String { rawValue }
    init?(page: Int) {
        switch page { case 0: self = .sources; case 1: self = .memory; case 2: self = .plans; case 3: self = .records; default: return nil }
    }
    var title: String {
        self == .knowledge
            ? NSLocalizedString("information.knowledge", value: "Knowledge points", comment: "Information destination")
            : NSLocalizedString("workspace.\(rawValue)", comment: "Workspace destination")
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
                    NotificationCenterView(initialDeepLinkKey: notificationKey, ownsNavigationStack: false, deepLinkRequestID: notificationRequestID)
                } else {
                    IOSConversationActivityView()
                }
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
    var initialModelSection: IOSModelSetupSection = .service
    let notificationKey: String?
    var onModelConfigured: ((ModelInfo) -> Void)? = nil
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        Group {
            if destination == .models {
                ModelsView(initialSection: initialModelSection, onConfigured: onModelConfigured)
            } else {
                NavigationStack {
                    IOSWorkspaceManagementContent(destination: destination, notificationKey: notificationKey, onModelConfigured: onModelConfigured)
                        .toolbar {
                            ToolbarItem(placement: .cancellationAction) {
                                Button(L10n.close) { dismiss() }.frame(minHeight: 44).accessibilityIdentifier("workspace.management.close")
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

// MARK: - Monochrome Obsidian / Porcelain Hub Design Helpers

enum IOSHubPalette {
    static func hairline(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.09) : Color.black.opacity(0.07)
    }
    static func nestedFill(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.035) : Color.black.opacity(0.025)
    }
    static func nestedBorder(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.06)
    }
    static func tagFill(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color.white.opacity(0.08) : Color.black.opacity(0.06)
    }
    static let greenDot = Color(red: 34 / 255, green: 197 / 255, blue: 94 / 255)
    static let amberDot = Color(red: 245 / 255, green: 158 / 255, blue: 11 / 255)
    static let redDot = Color(red: 239 / 255, green: 68 / 255, blue: 68 / 255)
    static func amberText(_ scheme: ColorScheme) -> Color {
        scheme == .dark ? Color(red: 251 / 255, green: 191 / 255, blue: 36 / 255) : Color(red: 180 / 255, green: 83 / 255, blue: 9 / 255)
    }
    static func amberBorder(_ scheme: ColorScheme) -> Color {
        amberDot.opacity(scheme == .dark ? 0.34 : 0.38)
    }
}

struct IOSHubGlassModifier<S: InsettableShape>: ViewModifier {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    let shape: S
    let accentBorder: Color?
    let showShadow: Bool

    func body(content: Content) -> some View {
        let border = accentBorder ?? (colorScheme == .dark ? Color.white.opacity(0.105) : Color.black.opacity(0.075))
        if reduceTransparency {
            content
                .background {
                    shape.fill(colorScheme == .dark ? Color(red: 22 / 255, green: 22 / 255, blue: 26 / 255) : Color.white)
                }
                .overlay { shape.strokeBorder(border, lineWidth: 0.75).allowsHitTesting(false) }
        } else {
            content
                .background {
                    if colorScheme == .dark {
                        shape.fill(
                            LinearGradient(
                                colors: [Color.white.opacity(0.055), Color.white.opacity(0.022)],
                                startPoint: .top,
                                endPoint: .bottom
                            )
                        )
                    } else {
                        shape.fill(Color.white.opacity(0.88))
                    }
                }
                .overlay {
                    shape.strokeBorder(border, lineWidth: 0.75).allowsHitTesting(false)
                }
                .shadow(
                    color: showShadow ? Color.black.opacity(colorScheme == .dark ? 0.28 : 0.04) : .clear,
                    radius: showShadow ? (colorScheme == .dark ? 12 : 8) : 0,
                    x: 0,
                    y: showShadow ? (colorScheme == .dark ? 5 : 2) : 0
                )
        }
    }
}

extension View {
    func hubGlass<S: InsettableShape>(in shape: S, accentBorder: Color? = nil, showShadow: Bool = true) -> some View {
        modifier(IOSHubGlassModifier(shape: shape, accentBorder: accentBorder, showShadow: showShadow))
    }
}

struct IOSHubSearchField: View {
    @Binding var searchText: String
    let prompt: String
    let identifier: String
    @FocusState private var focused: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 14, weight: .regular))
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .accessibilityHidden(true)
            TextField(
                text: $searchText,
                prompt: Text(verbatim: prompt).foregroundColor(DesignTokens.secondaryContentColor)
            ) {
                Text(verbatim: prompt)
            }
            .textFieldStyle(.plain)
            .focused($focused)
            .frame(minHeight: 44)
            .autocorrectionDisabled()
            .textInputAutocapitalization(.never)
            .submitLabel(.search)
            .onSubmit { focused = false }
            .font(.subheadline)
            .foregroundStyle(DesignTokens.contentColor)
            .accessibilityIdentifier(identifier)
            if !searchText.isEmpty {
                Button { searchText = "" } label: {
                    Image(systemName: "xmark.circle.fill")
                        .font(.system(size: 14))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("common.clear"))
                .accessibilityIdentifier(identifier + ".clear")
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, searchText.isEmpty ? 14 : 2)
        .frame(minHeight: 44)
        .hubGlass(in: Capsule(), showShadow: false)
        .onDisappear { focused = false }
    }
}

struct IOSHubSectionHeader: View {
    let title: String
    var dotColor: Color? = nil

    var body: some View {
        HStack(spacing: 7) {
            Circle()
                .fill(dotColor ?? DesignTokens.secondaryContentColor)
                .frame(width: 6.5, height: 6.5)
                .accessibilityHidden(true)
            Text(title)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(DesignTokens.secondaryContentColor)
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 4)
        .padding(.top, 4)
        .accessibilityAddTraits(.isHeader)
    }
}

private enum IOSHubL10n {
    // Information Hub
    static var searchPlaceholder: String {
        String(localized: "hub.searchPlaceholder")
    }
    static var addDataSource: String {
        String(localized: "hub.addDataSource")
    }
    static var openMemory: String {
        String(localized: "hub.openMemory")
    }
    static var sourcesAndConnections: String {
        String(localized: "hub.sourcesAndConnections")
    }
    static func connectedCount(_ n: Int) -> String {
        String(format: String(localized: "hub.connectedCount"), n)
    }
    static var pairHostTitle: String {
        String(localized: "hub.pairHostTitle")
    }
    static var pairHostSubtitle: String {
        String(localized: "hub.pairHostSubtitle")
    }
    static var statusSynced: String {
        String(localized: "hub.statusSynced")
    }
    static var statusNeedsAuth: String {
        String(localized: "hub.statusNeedsAuth")
    }
    static var statusDisabled: String {
        String(localized: "hub.statusDisabled")
    }
    static var hostPaired: String {
        String(localized: "hub.hostPaired")
    }
    static var recentHighlights: String {
        String(localized: "hub.recentHighlights")
    }
    static var viewAll: String {
        String(localized: "hub.viewAll")
    }
    static var tagMemory: String {
        String(localized: "hub.tagMemory")
    }
    static var tagKnowledge: String {
        String(localized: "hub.tagKnowledge")
    }
    static var tagSource: String {
        String(localized: "hub.tagSource")
    }

    // Activity Hub
    static var segmentAll: String {
        String(localized: "hub.segmentAll")
    }
    static var segmentAttention: String {
        String(localized: "hub.segmentAttention")
    }
    static var segmentRunning: String {
        String(localized: "hub.segmentRunning")
    }
    static var segmentAutomation: String {
        String(localized: "hub.segmentAutomation")
    }
    static var sectionNeedsAttention: String {
        String(localized: "hub.sectionNeedsAttention")
    }
    static var sectionRunning: String {
        String(localized: "hub.sectionRunning")
    }
    static var sectionBriefings: String {
        String(localized: "hub.sectionBriefings")
    }
    static var manageRules: String {
        String(localized: "hub.manageRules")
    }
    static func itemCount(_ n: Int) -> String {
        String(format: String(localized: "hub.itemCount"), n)
    }
    static var tagBriefing: String {
        String(localized: "hub.tagBriefing")
    }
    static var tagDigest: String {
        String(localized: "hub.tagDigest")
    }
    static var tagFocus: String {
        String(localized: "hub.tagFocus")
    }
    static var runningFallbackSubtitle: String {
        String(localized: "hub.runningFallbackSubtitle")
    }
    static var detailsButton: String {
        String(localized: "hub.detailsButton")
    }
    static var reviewButton: String {
        String(localized: "hub.reviewButton")
    }
    static var upcomingPlans: String {
        String(localized: "hub.upcomingPlans")
    }
    static var justNow: String {
        String(localized: "hub.justNow")
    }
    static var yesterday: String {
        String(localized: "hub.yesterday")
    }

    static func inlineActionLabel(_ actionID: String) -> String {
        switch actionID {
        case "merge_branch": return String(localized: "hub.action.merge_branch")
        case "discard_branch": return String(localized: "hub.action.discard_branch")
        case "mark_read": return String(localized: "hub.action.mark_read")
        case "approve": return String(localized: "hub.action.approve")
        case "deny": return String(localized: "hub.action.deny")
        default: return String(localized: "hub.action.open")
        }
    }
}

private enum IOSHubTimeFormat {
    private static let relativeTime: RelativeDateTimeFormatter = {
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .abbreviated
        formatter.dateTimeStyle = .numeric
        return formatter
    }()

    static func compact(from date: Date, now: Date = Date()) -> String {
        if now.timeIntervalSince(date) < 60 { return IOSHubL10n.justNow }
        let calendar = Calendar.current
        if calendar.isDate(date, inSameDayAs: now) {
            return relativeTime.localizedString(for: date, relativeTo: now)
        }
        if let yesterday = calendar.date(byAdding: .day, value: -1, to: now),
           calendar.isDate(date, inSameDayAs: yesterday) { return IOSHubL10n.yesterday }
        return date.formatted(.dateTime.month(.twoDigits).day(.twoDigits))
    }

    static func briefingTime(from date: Date, now: Date = Date()) -> String {
        if Calendar.current.isDate(date, inSameDayAs: now), now.timeIntervalSince(date) >= 3 * 3600 {
            return date.formatted(date: .omitted, time: .shortened)
        }
        return compact(from: date, now: now)
    }

    static func elapsed(since date: Date, now: Date = Date()) -> String {
        let total = max(0, Int(now.timeIntervalSince(date)))
        let h = total / 3600
        let m = (total % 3600) / 60
        let s = total % 60
        return h > 0 ? String(format: "%d:%02d:%02d", h, m, s) : String(format: "%02d:%02d", m, s)
    }
}

private struct IOSInformationSummary: Sendable {
    var knowledgeCount = 0
    var memoryCount = 0
    var dataSourceCount = 0
    var connectedSourceCount = 0
    var attentionSourceCount = 0
    var lastUpdatedAt: Date?
}

private struct IOSHubSourceItem: Identifiable, Sendable {
    let id: String
    let name: String
    let kindRaw: String
    let isEnabled: Bool
    let needsAttention: Bool
    let isSynced: Bool
    let lastReadAt: Date?
}

private struct IOSHubMemoryItem: Identifiable, Sendable {
    let id: String
    let title: String
    let snippet: String
    let tags: [String]
    let updatedAt: Date
}

private enum IOSHubHighlightKind: Sendable {
    case memory, knowledge, source

    var tag: String {
        switch self {
        case .memory: return IOSHubL10n.tagMemory
        case .knowledge: return IOSHubL10n.tagKnowledge
        case .source: return IOSHubL10n.tagSource
        }
    }
    var destination: IOSWorkspaceDestination {
        switch self {
        case .memory: return .memory
        case .knowledge: return .knowledge
        case .source: return .sources
        }
    }
}

private struct IOSHubHighlight: Identifiable, Sendable {
    let id: String
    let kind: IOSHubHighlightKind
    let title: String
    let updatedAt: Date
    let conversationCanonicalID: String?
}

struct IOSInformationView: View {
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @State private var directory: [IOSConversationDirectoryEntry] = []
    @State private var sources: [IOSHubSourceItem] = []
    @State private var memories: [IOSHubMemoryItem] = []
    @State private var pairedHost: IOSPairedHostProfile?
    @State private var latestHighlight: IOSHubHighlight?
    @State private var summary = IOSInformationSummary()
    @State private var directoryLoadedAt: Date?
    @State private var directoryError: String?
    @State private var searchText = ""
    @Binding var path: [IOSWorkspaceDestination]
    @Binding var pendingRequests: [IOSInformationNavigationRequest]
    var workspacePage: Binding<IOSWorkspacePage>? = nil
    @State private var activeRequest: IOSInformationNavigationRequest?
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }

    private var trimmedQuery: String { searchText.trimmingCharacters(in: .whitespacesAndNewlines) }

    private var filteredSources: [IOSHubSourceItem] {
        guard !trimmedQuery.isEmpty else { return [] }
        return sources.filter {
            $0.name.localizedStandardContains(trimmedQuery) || $0.kindRaw.localizedStandardContains(trimmedQuery)
        }
    }

    private var filteredMemories: [IOSHubMemoryItem] {
        guard !trimmedQuery.isEmpty else { return [] }
        return memories.filter {
            $0.title.localizedStandardContains(trimmedQuery)
                || $0.snippet.localizedStandardContains(trimmedQuery)
                || $0.tags.contains { $0.localizedStandardContains(trimmedQuery) }
        }
    }

    private var filteredKnowledge: [IOSConversationDirectoryEntry] {
        guard !trimmedQuery.isEmpty else { return [] }
        return directory.filter { $0.hasSavedKnowledge && $0.matchesKnowledge(trimmedQuery) }
    }

    var body: some View {
        let canvas = DesignTokens.backgroundColor
        NavigationStack(path: $path) {
            ScrollView {
                VStack(alignment: .leading, spacing: 16) {
                    if horizontalSizeClass != .compact {
                        HStack(alignment: .center) {
                            if let workspacePage {
                                IOSWorkspacePageSwitcher(page: workspacePage)
                            } else {
                                IOSWorkspacePageHeading(title: String(localized: "navigation.library"), titleRowHeight: 56)
                                    .accessibilityIdentifier("information.heading")
                            }
                            Spacer(minLength: 12)
                            quickAddMenuButton
                        }
                    }

                    IOSHubSearchField(searchText: $searchText, prompt: IOSHubL10n.searchPlaceholder, identifier: "information.search")

                    if let directoryError {
                        HStack(spacing: 10) {
                            Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(IOSHubPalette.redDot)
                            Text(directoryError).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                            Spacer()
                            Button("common.retry") { Task { await loadSummary(force: true) } }
                                .font(.footnote.weight(.semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                        }
                        .padding(14)
                        .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), accentBorder: IOSHubPalette.redDot.opacity(0.35), showShadow: false)
                    }

                    if !trimmedQuery.isEmpty {
                        unifiedSearchResults
                    } else {
                        if summary.attentionSourceCount > 0 {
                            Button { activeRequest = nil; path.append(.sources) } label: {
                                HStack(spacing: 10) {
                                    Circle().fill(IOSHubPalette.amberDot).frame(width: 7, height: 7)
                                    Text(String(format: String(localized: "information.hero.attentionSources"), summary.attentionSourceCount))
                                        .font(.subheadline.weight(.medium))
                                        .foregroundStyle(DesignTokens.contentColor)
                                        .multilineTextAlignment(.leading)
                                    Spacer()
                                    Image(systemName: "chevron.right").font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.mutedContentColor)
                                }
                                .padding(.horizontal, 14).padding(.vertical, 12)
                                .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), accentBorder: IOSHubPalette.amberBorder(colorScheme), showShadow: false)
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            .accessibilityIdentifier("information.hero.attention")
                        }

                        dataSourcesHeroCard
                        compactStatCardsRow

                        if let highlight = latestHighlight {
                            recentHighlightSection(highlight)
                        }
                    }
                }
                .padding(.horizontal, pageInset).padding(.top, 10).padding(.bottom, DesignTokens.pageBottomInset)
                .frame(maxWidth: DesignTokens.pageMaxWidth).frame(maxWidth: .infinity)
            }
            .modifier(IOSWorkspaceTopEdge())
            .scrollContentBackground(.hidden)
            .background(canvas.ignoresSafeArea())
            .navigationTitle("")
            .navigationBarTitleDisplayMode(.inline)
            .toolbarBackground(canvas, for: .navigationBar)
            .toolbarBackground(.visible, for: .navigationBar)
            .toolbar {
                if horizontalSizeClass == .compact {
                    IOSWorkspaceToolbarHeading(title: String(localized: "navigation.library"), identifier: "information.heading",
                                               workspacePage: workspacePage)
                    if #available(iOS 26.0, *) {
                        ToolbarItem(placement: .topBarTrailing) { quickAddMenuButton }.sharedBackgroundVisibility(.hidden)
                    } else {
                        ToolbarItem(placement: .topBarTrailing) { quickAddMenuButton }
                    }
                }
            }
            .navigationDestination(for: IOSWorkspaceDestination.self) { item in
                IOSWorkspaceManagementContent(
                    destination: item,
                    initialDirectory: directoryLoadedAt == nil ? nil : directory,
                    notificationKey: item == .records ? activeRequest?.notificationKey : nil,
                    notificationRequestID: item == .records ? activeRequest?.id : nil
                )
            }
        }
        .task(id: workspacePage?.wrappedValue) {
            guard workspacePage?.wrappedValue != .activity else { return }
            refreshPairedHost()
            await loadSummary(force: false)
        }
        .onCoreChange([.dataSources, .memory, .conversations, .capabilities]) { Task { await loadSummary(force: true) } }
        .refreshable {
            refreshPairedHost()
            await loadSummary(force: true)
        }
        .onAppear {
            consumePendingRequest()
        }
        .onChange(of: pendingRequests) { _, _ in consumePendingRequest() }
        .onChange(of: path) { _, next in if next.isEmpty { activeRequest = nil; consumePendingRequest() } }
    }

    private var quickAddMenuButton: some View {
        Menu {
            Button {
                activeRequest = nil
                path.append(.sources)
            } label: {
                Label(IOSHubL10n.addDataSource, systemImage: "folder.badge.plus")
            }
            Button {
                activeRequest = nil
                path.append(.memory)
            } label: {
                Label(IOSHubL10n.openMemory, systemImage: "person.text.rectangle")
            }
        } label: {
            Image(systemName: "plus")
                .font(.system(size: 16, weight: .medium))
                .foregroundStyle(DesignTokens.contentColor)
                .frame(width: 34, height: 34)
                .hubGlass(in: Circle(), showShadow: false)
                .frame(width: 44, height: 44)
                .contentShape(Circle())
        }
        .accessibilityLabel(IOSHubL10n.addDataSource)
        .accessibilityIdentifier("information.quickAdd")
    }

    private var dataSourcesHeroCard: some View {
        let totalConnected = summary.connectedSourceCount
        let displayedSources = Array(sources.prefix(4))
        return VStack(alignment: .leading, spacing: 12) {
            Button { activeRequest = nil; path.append(.sources) } label: {
                HStack(spacing: 8) {
                    Image(systemName: "display")
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .accessibilityHidden(true)
                    Text(IOSHubL10n.sourcesAndConnections)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                    Spacer(minLength: 8)
                    if totalConnected > 0 {
                        Text(IOSHubL10n.connectedCount(totalConnected))
                            .font(.footnote.weight(.medium)).monospacedDigit()
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                    }
                    Image(systemName: "chevron.forward")
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(DesignTokens.mutedContentColor)
                        .accessibilityHidden(true)
                }
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("information.sources")

            // Paired Host Row
            Button {
                activeRequest = nil
                NotificationCenter.default.post(name: .nolaOpenModelTab, object: IOSModelSetupSection.host,
                                                userInfo: ["connectionsTab": true])
            } label: {
                HStack(spacing: 12) {
                    Image(systemName: "desktopcomputer")
                        .font(.system(size: 17, weight: .regular))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(width: 24, height: 24)
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(pairedHost?.computerName ?? IOSHubL10n.pairHostTitle)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(DesignTokens.contentColor)
                            .lineLimit(2).truncationMode(.middle)
                        Text(hostSubtitle(for: pairedHost))
                            .font(.subheadline)
                            .foregroundStyle(pairedHost == nil ? DesignTokens.contentColor : DesignTokens.secondaryContentColor)
                            .lineLimit(pairedHost == nil ? nil : 2)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer(minLength: 8)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(DesignTokens.mutedContentColor)
                }
                .padding(.horizontal, 14).padding(.vertical, 12)
                .background(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .fill(IOSHubPalette.nestedFill(colorScheme))
                )
                .overlay(
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(IOSHubPalette.nestedBorder(colorScheme), lineWidth: 0.6)
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(NolaPressableButtonStyle())
            .accessibilityIdentifier("information.host")

            // Compact Single-line Data Source Rows
            VStack(spacing: 0) {
                if displayedSources.isEmpty {
                    Button { activeRequest = nil; path.append(.sources) } label: {
                        HStack(spacing: 10) {
                            Image(systemName: "plus.circle")
                                .accessibilityHidden(true)
                            Text(IOSHubL10n.addDataSource)
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.contentColor)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer(minLength: 8)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 11, weight: .semibold))
                                .foregroundStyle(DesignTokens.mutedContentColor)
                        }
                        .padding(.horizontal, 14)
                        .frame(minHeight: 46)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                } else {
                    ForEach(displayedSources) { source in
                        Button { activeRequest = nil; path.append(.sources) } label: {
                            HStack(spacing: 10) {
                                Circle()
                                    .fill(sourceDotColor(for: source))
                                    .frame(width: 7, height: 7)
                                Text(source.name)
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(DesignTokens.contentColor)
                                    .lineLimit(1)
                                Spacer(minLength: 8)
                                Text(sourceStatusLabel(for: source))
                                    .font(.caption.weight(source.needsAttention ? .medium : .regular))
                                    .foregroundStyle(source.needsAttention ? IOSHubPalette.amberText(colorScheme) : DesignTokens.secondaryContentColor)
                                    .lineLimit(1)
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(DesignTokens.mutedContentColor)
                            }
                            .padding(.horizontal, 14)
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        if source.id != displayedSources.last?.id {
                            Rectangle()
                                .fill(IOSHubPalette.hairline(colorScheme))
                                .frame(height: 0.5)
                                .padding(.leading, 31)
                                .accessibilityHidden(true)
                        }
                    }
                }
            }
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(IOSHubPalette.nestedFill(colorScheme))
            )
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .strokeBorder(IOSHubPalette.nestedBorder(colorScheme), lineWidth: 0.6)
            )
        }
        .padding(16)
        .hubGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
    }

    private var compactStatCardsRow: some View {
        // Use the actual translated labels and Dynamic Type size to choose
        // columns. In rows, the value sits beside its label to save height.
        ViewThatFits(in: .horizontal) {
            HStack(spacing: 12) { statCards(inline: false) }
            VStack(spacing: 12) { statCards(inline: true) }
        }
    }

    @ViewBuilder
    private func statCards(inline: Bool) -> some View {
        statCard(destination: .memory, icon: "person", count: summary.memoryCount,
                 identifier: "information.memory", inline: inline)
        statCard(destination: .knowledge, icon: "doc.text", count: summary.knowledgeCount,
                 identifier: "information.knowledge", inline: inline)
    }

    private func statCard(destination: IOSWorkspaceDestination, icon: String, count: Int, identifier: String, inline: Bool) -> some View {
        let layout = inline ? AnyLayout(HStackLayout(spacing: 8)) : AnyLayout(VStackLayout(alignment: .leading, spacing: 14))
        return Button { activeRequest = nil; path.append(destination) } label: {
            layout {
                HStack(spacing: 7) {
                    Image(systemName: icon)
                        .font(.subheadline)
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .accessibilityHidden(true)
                    Text(verbatim: destination.informationTitle)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .fixedSize(horizontal: !inline, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                HStack(alignment: .firstTextBaseline) {
                    Text(count, format: .number)
                        .font(inline ? .headline : .title.bold())
                        .monospacedDigit()
                        .foregroundStyle(DesignTokens.contentColor)
                        .fixedSize()
                    if !inline { Spacer(minLength: 4) }
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(DesignTokens.mutedContentColor)
                        .accessibilityHidden(true)
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .hubGlass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(NolaPressableButtonStyle())
        .accessibilityIdentifier(identifier)
    }

    private func recentHighlightSection(_ highlight: IOSHubHighlight) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(IOSHubL10n.recentHighlights)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                Spacer()
                Button {
                    activeRequest = nil
                    path.append(highlight.kind.destination)
                } label: {
                    HStack(spacing: 3) {
                        Text(IOSHubL10n.viewAll)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(DesignTokens.mutedContentColor)
                    }
                }
                .buttonStyle(.plain)
            }
            .padding(.horizontal, 2)

            Button {
                if let canonicalID = highlight.conversationCanonicalID {
                    NotificationCenter.default.post(name: .nolaOpenChatTab, object: canonicalID)
                } else {
                    activeRequest = nil
                    path.append(highlight.kind.destination)
                }
            } label: {
                HStack(spacing: 10) {
                    Text(highlight.kind.tag)
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                        .padding(.horizontal, 7).padding(.vertical, 3)
                        .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                    Text(highlight.title)
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(DesignTokens.contentColor)
                        .lineLimit(1)
                    Spacer(minLength: 6)
                    Text(IOSHubTimeFormat.compact(from: highlight.updatedAt))
                        .font(.caption)
                        .monospacedDigit()
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Image(systemName: "chevron.right")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(DesignTokens.mutedContentColor)
                }
                .padding(.horizontal, 14)
                .frame(minHeight: 48)
                .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                .contentShape(Rectangle())
            }
            .buttonStyle(NolaPressableButtonStyle())
            .accessibilityIdentifier("information.recentHighlight")
        }
    }

    @ViewBuilder
    private var unifiedSearchResults: some View {
        let matchedSources = filteredSources
        let matchedMemories = filteredMemories
        let matchedKnowledge = filteredKnowledge
        if matchedSources.isEmpty && matchedMemories.isEmpty && matchedKnowledge.isEmpty {
            ContentUnavailableView.search(text: searchText)
                .padding(.vertical, 32)
        } else {
            VStack(alignment: .leading, spacing: 16) {
                if !matchedSources.isEmpty {
                    searchGroupSection(title: IOSWorkspaceDestination.sources.informationTitle) {
                        ForEach(matchedSources) { source in
                            Button { activeRequest = nil; path.append(.sources) } label: {
                                HStack(spacing: 10) {
                                    Circle().fill(sourceDotColor(for: source)).frame(width: 7, height: 7)
                                    Text(source.name).font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                                    Spacer(minLength: 8)
                                    Text(sourceStatusLabel(for: source)).font(.caption).foregroundStyle(source.needsAttention ? IOSHubPalette.amberText(colorScheme) : DesignTokens.secondaryContentColor)
                                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(DesignTokens.mutedContentColor)
                                }
                                .padding(.horizontal, 14).frame(minHeight: 46).contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            if source.id != matchedSources.last?.id {
                                Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 31)
                            }
                        }
                    }
                }
                if !matchedMemories.isEmpty {
                    searchGroupSection(title: IOSWorkspaceDestination.memory.informationTitle) {
                        ForEach(matchedMemories.prefix(8)) { item in
                            Button { activeRequest = nil; path.append(.memory) } label: {
                                HStack(spacing: 10) {
                                    Text(IOSHubL10n.tagMemory)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                        .padding(.horizontal, 6).padding(.vertical, 2)
                                        .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(item.title).font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                                        if !item.snippet.isEmpty && item.snippet != item.title {
                                            Text(item.snippet).font(.caption).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(1)
                                        }
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(DesignTokens.mutedContentColor)
                                }
                                .padding(.horizontal, 14).padding(.vertical, 10).contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            if item.id != matchedMemories.prefix(8).last?.id {
                                Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 14)
                            }
                        }
                    }
                }
                if !matchedKnowledge.isEmpty {
                    searchGroupSection(title: IOSWorkspaceDestination.knowledge.informationTitle) {
                        ForEach(matchedKnowledge.prefix(8)) { conv in
                            let displayTitle = IOSConversationTitlePresentationPolicy.displayTitle(
                                conv.title, conversationID: conv.id.uuidString, fallback: L10n.chatConversationDefaultTitle
                            )
                            Button {
                                NotificationCenter.default.post(name: .nolaOpenChatTab, object: conv.canonicalID)
                            } label: {
                                HStack(spacing: 10) {
                                    Text(IOSHubL10n.tagKnowledge)
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                        .padding(.horizontal, 6).padding(.vertical, 2)
                                        .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                    VStack(alignment: .leading, spacing: 2) {
                                        Text(displayTitle).font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor).lineLimit(1)
                                        Text(verbatim: conv.knowledgePreview).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                                    }
                                    Spacer(minLength: 8)
                                    Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(DesignTokens.mutedContentColor)
                                }
                                .padding(.horizontal, 14).padding(.vertical, 10).contentShape(Rectangle())
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                            if conv.id != matchedKnowledge.prefix(8).last?.id {
                                Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 14)
                            }
                        }
                    }
                }
            }
        }
    }

    private func searchGroupSection<Content: View>(title: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(title)
                .font(.caption.weight(.semibold))
                .foregroundStyle(DesignTokens.secondaryContentColor)
                .padding(.horizontal, 4)
            VStack(spacing: 0) { content() }
                .hubGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), showShadow: false)
        }
    }

    private func refreshPairedHost() {
        // This page reads the roster only. Live checks belong to Connections.
        pairedHost = IOSPairedHostRoster.activeProfile() ?? IOSPairedHostRoster.loadProfiles().first
    }

    private func hostSubtitle(for host: IOSPairedHostProfile?) -> String {
        guard let host else { return IOSHubL10n.pairHostSubtitle }
        var parts = [IOSHubL10n.hostPaired]
        if let transport = host.lastTransport ?? host.baseURL.map(IOSPairedHostRoster.transportLabel(for:)), !transport.isEmpty {
            parts.append(iosTransportTitle(transport))
        }
        if let ws = host.lastWorkspaceRoot, !ws.isEmpty {
            parts.append(IOSPairedHostRoster.abbreviateWorkspacePath(ws))
        }
        return parts.joined(separator: " · ")
    }

    private func sourceDotColor(for source: IOSHubSourceItem) -> Color {
        if source.needsAttention { return IOSHubPalette.amberDot }
        if source.isEnabled && source.isSynced { return IOSHubPalette.greenDot }
        if source.isEnabled { return IOSHubPalette.greenDot.opacity(0.65) }
        return DesignTokens.mutedContentColor
    }

    private func sourceStatusLabel(for source: IOSHubSourceItem) -> String {
        if source.needsAttention { return IOSHubL10n.statusNeedsAuth }
        if !source.isEnabled { return IOSHubL10n.statusDisabled }
        if let lastRead = source.lastReadAt { return IOSHubTimeFormat.compact(from: lastRead) }
        return IOSHubL10n.statusSynced
    }

    private func loadSummary(force: Bool) async {
        pairedHost = IOSPairedHostRoster.activeProfile() ?? IOSPairedHostRoster.loadProfiles().first
        guard force || directoryLoadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        let runtime = container.applicationRuntime
        do {
            let result: ([IOSConversationDirectoryEntry], [IOSHubSourceItem], [IOSHubMemoryItem], IOSHubHighlight?, IOSInformationSummary) = try await Task.detached {
                let dir = try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime)
                let knowledgeEntries = dir.filter(\.hasSavedKnowledge)
                let active = runtime.intelligenceSnapshot()?.projectedActiveMemories
                let rawMemories = (try? runtime.listMemories())?.filter { $0.deletedAtMs == nil } ?? []
                let rawSources = (try? runtime.listDataSources())?.filter { $0.deletedAtMs == nil } ?? []

                let mappedSources: [IOSHubSourceItem] = rawSources.map { src in
                    let authBad = src.authorization.state == .denied || src.authorization.state == .restricted
                    let valBad = src.validation.status == .failed
                    let readBad = src.readState.status == .denied || src.readState.status == .failed
                    let neverReadAttention = src.defaultEnabled && src.lastSuccessfulReadAtMs == nil && src.lifecycle != .ready
                    let isActiveSource = src.defaultEnabled && src.lifecycle != .disabled
                    let needsAttention = isActiveSource && (authBad || valBad || readBad || neverReadAttention)
                    let isSynced = src.defaultEnabled && !needsAttention && (src.lastSuccessfulReadAtMs != nil || src.lifecycle == .ready)
                    let lastRead = src.lastSuccessfulReadAtMs.map { Date(timeIntervalSince1970: Double($0) / 1000.0) }
                    return IOSHubSourceItem(
                        id: src.id,
                        name: src.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? src.kind.rawValue : src.name,
                        kindRaw: src.kind.rawValue,
                        isEnabled: src.defaultEnabled && src.lifecycle != .disabled,
                        needsAttention: needsAttention,
                        isSynced: isSynced,
                        lastReadAt: lastRead
                    )
                }.sorted { lhs, rhs in
                    if lhs.needsAttention != rhs.needsAttention { return lhs.needsAttention }
                    if lhs.isEnabled != rhs.isEnabled { return lhs.isEnabled }
                    return (lhs.lastReadAt ?? .distantPast) > (rhs.lastReadAt ?? .distantPast)
                }

                let mappedMemories: [IOSHubMemoryItem] = rawMemories.map { mem in
                    let rawSummary = mem.record.summary?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                    let rawContent = mem.record.content.trimmingCharacters(in: .whitespacesAndNewlines)
                    let title = rawSummary.isEmpty ? rawContent : rawSummary
                    return IOSHubMemoryItem(
                        id: mem.id,
                        title: title,
                        snippet: rawContent,
                        tags: mem.record.tags,
                        updatedAt: Date(timeIntervalSince1970: Double(mem.updatedAtMs) / 1000.0)
                    )
                }.sorted { $0.updatedAt > $1.updatedAt }

                var candidates: [IOSHubHighlight] = []
                if let latestMem = mappedMemories.first, !latestMem.title.isEmpty {
                    candidates.append(IOSHubHighlight(id: "mem:\(latestMem.id)", kind: .memory, title: latestMem.title, updatedAt: latestMem.updatedAt, conversationCanonicalID: nil))
                }
                if let latestKnow = knowledgeEntries.max(by: { $0.lastActiveAt < $1.lastActiveAt }) {
                    let title = latestKnow.title.trimmingCharacters(in: .whitespacesAndNewlines)
                    let resolvedTitle = title.isEmpty ? latestKnow.knowledgePreview : title
                    if !resolvedTitle.isEmpty {
                        candidates.append(IOSHubHighlight(id: "know:\(latestKnow.canonicalID)", kind: .knowledge, title: resolvedTitle, updatedAt: latestKnow.lastActiveAt, conversationCanonicalID: latestKnow.canonicalID))
                    }
                }
                if let latestSrc = mappedSources.compactMap({ s in s.lastReadAt.map { (s, $0) } }).max(by: { $0.1 < $1.1 }) {
                    candidates.append(IOSHubHighlight(id: "src:\(latestSrc.0.id)", kind: .source, title: latestSrc.0.name, updatedAt: latestSrc.1, conversationCanonicalID: nil))
                }
                let highlight = candidates.max(by: { $0.updatedAt < $1.updatedAt })

                let latestDates = [
                    knowledgeEntries.map(\.lastActiveAt).max(),
                    mappedMemories.first?.updatedAt,
                    mappedSources.compactMap(\.lastReadAt).max()
                ].compactMap { $0 }

                let summary = IOSInformationSummary(
                    knowledgeCount: knowledgeEntries.count,
                    memoryCount: active?.count ?? mappedMemories.count,
                    dataSourceCount: mappedSources.count,
                    connectedSourceCount: mappedSources.filter { $0.isEnabled && !$0.needsAttention }.count,
                    attentionSourceCount: mappedSources.filter(\.needsAttention).count,
                    lastUpdatedAt: latestDates.max()
                )
                return (dir, mappedSources, mappedMemories, highlight, summary)
            }.value
            try Task.checkCancellation()
            directory = result.0
            sources = result.1
            memories = result.2
            latestHighlight = result.3
            summary = result.4
            directoryLoadedAt = Date()
            directoryError = nil
        } catch is CancellationError { }
        catch { directoryError = error.localizedDescription }
    }

    private func consumePendingRequest() {
        guard path.isEmpty, let request = pendingRequests.first else { return }
        activeRequest = request
        path.append(request.destination)
        pendingRequests.removeFirst()
    }
}

@MainActor
private enum IOSKnowledgePointsCache { static var directory: [IOSConversationDirectoryEntry]? }

private extension IOSConversationDirectoryEntry {
    @MainActor
    func matchesKnowledge(_ query: String) -> Bool {
        let displayTitle = IOSConversationTitlePresentationPolicy.displayTitle(
            title, conversationID: id.uuidString, fallback: L10n.chatConversationDefaultTitle
        )
        return displayTitle.localizedStandardContains(query)
            || knowledgePoints.localizedStandardContains(query) || wiki.localizedStandardContains(query)
    }
}

private struct IOSKnowledgePointsView: View {
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @State private var conversations: [IOSConversationDirectoryEntry]
    @State private var hasLoaded: Bool
    @State private var loadError: String?
    @State private var searchText = ""
    @State private var expandedIDs: Set<UUID> = []
    @State private var reloadID: UUID?
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }

    init(initialDirectory: [IOSConversationDirectoryEntry]?) {
        let seeded = initialDirectory ?? IOSKnowledgePointsCache.directory
            ?? (IOSConversationDirectoryCache.directorySnapshot != nil ? IOSConversationDirectoryCache.conversations : nil)
        _conversations = State(initialValue: Self.savedKnowledge(in: seeded ?? []))
        _hasLoaded = State(initialValue: seeded != nil)
    }

    private static func savedKnowledge(in directory: [IOSConversationDirectoryEntry]) -> [IOSConversationDirectoryEntry] {
        directory.filter(\.hasSavedKnowledge)
    }

    private var filteredConversations: [IOSConversationDirectoryEntry] {
        let query = searchText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty else { return conversations }
        return conversations.filter { $0.matchesKnowledge(query) }
    }

    var body: some View {
        let visible = filteredConversations
        List {
            if let loadError {
                Text(loadError).foregroundStyle(DesignTokens.contentColor).listRowBackground(DesignTokens.backgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
                Button(String(localized: "common.retry")) { Task { await reload() } }
                    .frame(minHeight: 44).listRowBackground(DesignTokens.backgroundColor).listRowSeparatorTint(DesignTokens.borderColor)
            } else if !hasLoaded {
                ProgressView().frame(maxWidth: .infinity).padding(.vertical, 24).listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
            } else if conversations.isEmpty {
                NolaEmptyPage(icon: "book", title: "information.knowledge.empty", message: "information.knowledge.guide") {}
                    .listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
            } else if visible.isEmpty {
                NolaEmptyPage(icon: "magnifyingglass", title: "activity.guide.noMatches") {
                    Button("chat.history.search.clear") { searchText = "" }
                }
                .listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
            }
            ForEach(visible) { conversation in
                let isExpanded = Binding<Bool>(
                    get: { expandedIDs.contains(conversation.id) },
                    set: { if $0 { expandedIDs.insert(conversation.id) } else { expandedIDs.remove(conversation.id) } }
                )
                NolaCard {
                    DisclosureGroup(isExpanded: isExpanded) {
                        VStack(alignment: .leading, spacing: 10) {
                            if conversation.hasKeyPoints {
                                ChatMarkdownView(content: conversation.knowledgePoints).textSelection(.enabled).padding(.top, 6)
                            }
                            if conversation.hasWiki {
                                Text("chat.context.wiki.header").font(.subheadline.weight(.semibold)).accessibilityAddTraits(.isHeader)
                                ChatMarkdownView(content: conversation.wiki).textSelection(.enabled)
                            }
                            Button {
                                dismiss()
                                NotificationCenter.default.post(name: .nolaOpenChatTab, object: conversation.canonicalID)
                            } label: {
                                Label(NSLocalizedString("information.knowledge.open_conversation", value: "Open conversation", comment: "Open source conversation from knowledge point"), systemImage: "bubble.left")
                                    .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.actionColor).frame(minHeight: 44)
                            }
                            .buttonStyle(.borderless)
                            .accessibilityIdentifier("knowledge.open")
                        }
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(IOSConversationTitlePresentationPolicy.displayTitle(conversation.title, conversationID: conversation.id.uuidString, fallback: L10n.chatConversationDefaultTitle))
                                .font(.body.weight(.semibold)).foregroundStyle(DesignTokens.contentColor).lineLimit(2)
                            if !expandedIDs.contains(conversation.id) {
                                Text(verbatim: conversation.knowledgePreview).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                            }
                            Text(conversation.lastActiveAt, format: .dateTime.month().day()).font(.caption2).foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                }
                .listRowSeparator(.hidden).listRowBackground(DesignTokens.backgroundColor)
                .listRowInsets(EdgeInsets(top: 6, leading: pageInset, bottom: 6, trailing: pageInset))
            }
        }
        .listStyle(.plain).scrollContentBackground(.hidden)
        .background(DesignTokens.backgroundColor.ignoresSafeArea())
        .searchable(text: $searchText, prompt: Text(NSLocalizedString("information.knowledge.search", value: "Search knowledge points", comment: "Search knowledge points")))
        .task { await reload() }
        .onCoreChange([.conversations]) { Task { await reload() } }
        .refreshable { await reload() }
        .accessibilityIdentifier("information.knowledge.list")
    }

    private func reload() async {
        let requestID = UUID()
        reloadID = requestID
        let runtime = container.applicationRuntime
        do {
            let loaded = try await Task.detached { try IOSWorkspaceReadFacts.conversationDirectory(runtime: runtime) }.value
            try Task.checkCancellation()
            guard requestID == reloadID else { return }
            IOSKnowledgePointsCache.directory = loaded
            conversations = Self.savedKnowledge(in: loaded); hasLoaded = true; loadError = nil
            expandedIDs.formIntersection(conversations.map(\.id))
        } catch is CancellationError { }
        catch {
            guard requestID == reloadID, !Task.isCancelled else { return }
            hasLoaded = true; loadError = error.localizedDescription
        }
    }
}

struct IOSWorkspaceTopEdge: ViewModifier {
    func body(content: Content) -> some View {
        if #available(iOS 26.0, *) { content.scrollEdgeEffectHidden(true, for: .top) } else { content }
    }
}

private struct IOSWorkspacePageSwitcher: View {
    @Binding var page: IOSWorkspacePage

    var body: some View {
        NolaSlidingTabs(
            items: IOSWorkspacePage.allCases, selected: page, compact: true,
            title: { $0.title }, identifier: { "workspace." + $0.rawValue }
        ) { item in
            UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
            page = item
            NolaHaptics.selection()
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(Text("navigation.workspace"))
    }
}

struct IOSWorkspaceToolbarHeading: ToolbarContent {
    let title: String
    let identifier: String
    var workspacePage: Binding<IOSWorkspacePage>? = nil
    @ViewBuilder private var heading: some View {
        if let workspacePage {
            IOSWorkspacePageSwitcher(page: workspacePage)
        } else {
            Text(title).font(.system(size: 24, weight: .semibold)).fixedSize(horizontal: true, vertical: false)
                .foregroundStyle(DesignTokens.contentColor).accessibilityAddTraits(.isHeader).accessibilityIdentifier(identifier)
        }
    }

    var body: some ToolbarContent {
        if #available(iOS 26.0, *) {
            ToolbarItem(placement: .topBarLeading) { heading }.sharedBackgroundVisibility(.hidden)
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
            Text(title).font(.title2.weight(.semibold)).lineSpacing(titleLineSpacing)
                .foregroundStyle(DesignTokens.contentColor).frame(minHeight: titleRowHeight, alignment: .leading).accessibilityAddTraits(.isHeader)
            if let subtitle {
                Text(subtitle).font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private enum IOSActivityHubSegment: String, CaseIterable, Identifiable {
    case all, attention, running, automation
    var id: String { rawValue }
    var emptyState: AppleActivityEmptyState.Kind {
        switch self {
        case .all: .all
        case .attention: .attention
        case .running: .running
        case .automation: .background
        }
    }
    func query(after cursor: AppleActivityCursor?) -> AppleActivityQuery {
        AppleActivityQuery(source: self == .automation ? "background" : nil,
            needs_response: self == .attention, query: "", cursor: cursor, limit: 40,
            section: self == .running || self == .attention ? rawValue : nil)
    }
    var title: String {
        switch self {
        case .all: return IOSHubL10n.segmentAll
        case .attention: return IOSHubL10n.segmentAttention
        case .running: return IOSHubL10n.segmentRunning
        case .automation: return IOSHubL10n.segmentAutomation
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
                do { try await Task.sleep(for: .seconds(DesignTokens.motionBase)) }
                catch { return }
                withAnimation(DesignTokens.responsiveAnimation) { visible = true }
            }
    }
}

struct IOSConversationActivityView: View {
    var isRootTab = false
    var workspacePage: Binding<IOSWorkspacePage>? = nil
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
    @Environment(\.colorScheme) private var colorScheme
    @EnvironmentObject private var container: ServiceContainer
    @State private var selectedSegment: IOSActivityHubSegment = .all
    private var visibleSegment: IOSActivityHubSegment? {
        workspacePage?.wrappedValue == .information ? nil : selectedSegment
    }
    @State private var entries: [AppleActivityEntry] = []
    @State private var cursor: AppleActivityCursor?
    @State private var queuedPlans: [AppleTodayQueuedInstance] = []
    @State private var loadedAt: Date?
    @State private var loadRevision = 0
    @State private var isLoading = false
    @State private var isLoadingMore = false
    @State private var loadError: String?
    @State private var actionError: String?
    @State private var selectedEntry: AppleActivityEntry?
    @State private var sourceAfterDismiss: String?
    @State private var showScheduledActions = false
    private var pageInset: CGFloat { horizontalSizeClass == .regular ? 24 : 20 }

    private var attentionEntries: [AppleActivityEntry] {
        entries.filter { $0.section == "attention" }
    }

    private var runningEntries: [AppleActivityEntry] {
        entries.filter { $0.section == "running" }
    }

    private var briefingEntries: [AppleActivityEntry] {
        entries.filter { $0.section == "outcome" }
    }

    var body: some View {
        let canvas = DesignTokens.backgroundColor
        VStack(spacing: 0) {
            if isRootTab && horizontalSizeClass != .compact {
                HStack(alignment: .center) {
                    if let workspacePage {
                        IOSWorkspacePageSwitcher(page: workspacePage)
                    } else {
                        IOSWorkspacePageHeading(title: String(localized: "information.activity"), titleRowHeight: 56)
                            .accessibilityIdentifier("activity.heading")
                    }
                    Spacer(minLength: 12)
                    topBarActionButtons
                }
                .padding(.horizontal, pageInset).padding(.vertical, 4)
            }

            segmentPillBar
                .padding(.horizontal, pageInset)
                .padding(.top, 8)
                .padding(.bottom, 10)

            if let loadError {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(IOSHubPalette.redDot)
                    Text(loadError).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                    Spacer()
                    Button(NSLocalizedString("common.retry", value: "Retry", comment: "Retry")) {
                        Task { await reloadAll(force: true) }
                    }
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(DesignTokens.contentColor)
                    .accessibilityIdentifier("activity.retry")
                }
                .padding(12)
                .hubGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), accentBorder: IOSHubPalette.redDot.opacity(0.35), showShadow: false)
                .padding(.horizontal, pageInset).padding(.bottom, 8)
            }

            if let actionError {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(IOSHubPalette.redDot)
                    Text(actionError).font(.footnote).foregroundStyle(IOSHubPalette.redDot).frame(maxWidth: .infinity, alignment: .leading)
                    Button { self.actionError = nil } label: {
                        Image(systemName: "xmark.circle.fill").foregroundStyle(DesignTokens.secondaryContentColor)
                    }
                    .buttonStyle(.plain)
                }
                .padding(12)
                .hubGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), accentBorder: IOSHubPalette.redDot.opacity(0.35), showShadow: false)
                .padding(.horizontal, pageInset).padding(.bottom, 8)
            }

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 18) {
                    if selectedSegment == .automation { upcomingPlans }
                    if !attentionEntries.isEmpty { attentionSection(attentionEntries) }
                    if !runningEntries.isEmpty { runningSection(runningEntries) }
                    if !briefingEntries.isEmpty { briefingsSection(briefingEntries) }
                    if loadedAt != nil, !isLoading, loadError == nil, entries.isEmpty,
                       selectedSegment != .automation || queuedPlans.isEmpty {
                        AppleActivityEmptyState(
                            kind: selectedSegment.emptyState,
                            openAutomations: { showScheduledActions = true },
                            reset: selectedSegment == .all ? nil : { selectSegment(.all) }
                        )
                    }

                    if cursor != nil {
                        Button { Task { await loadMore() } } label: {
                            Text("activity.loadMore")
                                .font(.subheadline.weight(.medium))
                                .foregroundStyle(DesignTokens.contentColor)
                                .frame(maxWidth: .infinity, minHeight: 42)
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        .hubGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), showShadow: false)
                        .disabled(isLoading || isLoadingMore)
                        .accessibilityIdentifier("activity.loadMore")
                    }
                }
                .padding(.horizontal, pageInset)
                .padding(.top, 4)
                .padding(.bottom, DesignTokens.pageBottomInset)
                .frame(maxWidth: DesignTokens.pageMaxWidth)
                .frame(maxWidth: .infinity)
            }
            .modifier(IOSWorkspaceTopEdge())
            .refreshable { await reloadAll(force: true) }
            .overlay(alignment: .bottom) {
                if (isLoading && entries.isEmpty) || isLoadingMore {
                    IOSActivityProgress()
                }
            }
        }
        .background(canvas.ignoresSafeArea())
        .navigationTitle(isRootTab ? "" : String(localized: "information.activity"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(canvas, for: .navigationBar)
        .toolbarBackground(.visible, for: .navigationBar)
        .toolbar {
            if isRootTab && horizontalSizeClass == .compact {
                IOSWorkspaceToolbarHeading(title: String(localized: "information.activity"), identifier: "activity.heading",
                                           workspacePage: workspacePage)
                if #available(iOS 26.0, *) {
                    ToolbarItem(placement: .topBarTrailing) { topBarActionButtons }.sharedBackgroundVisibility(.hidden)
                } else {
                    ToolbarItem(placement: .topBarTrailing) { topBarActionButtons }
                }
            }
        }
        .navigationDestination(isPresented: $showScheduledActions) {
            ScheduledActionsView(embedded: true)
                .navigationTitle(IOSWorkspaceDestination.plans.informationTitle)
                .navigationBarTitleDisplayMode(.inline)
        }
        .sheet(item: $selectedEntry, onDismiss: {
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
        .task(id: visibleSegment) {
            guard visibleSegment != nil else { return }
            await reloadAll(force: false)
        }
        .onDisappear { loadRevision &+= 1; isLoading = false; isLoadingMore = false }
    }

    private var topBarActionButtons: some View {
        HStack(spacing: 2) {
            Button { showScheduledActions = true } label: {
                Image(systemName: "calendar")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(DesignTokens.contentColor)
                    .frame(width: 34, height: 34)
                    .hubGlass(in: Circle(), showShadow: false)
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(Text("workspace.plans"))
            .accessibilityIdentifier("activity.plans")

            Button { Task { await reloadAll(force: true) } } label: {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(DesignTokens.contentColor)
                    .frame(width: 34, height: 34)
                    .hubGlass(in: Circle(), showShadow: false)
                    .frame(minWidth: 44, minHeight: 44).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(isLoading)
            .accessibilityLabel(Text("activity.refresh"))
            .accessibilityIdentifier("activity.refresh")
        }
    }

    private func selectSegment(_ segment: IOSActivityHubSegment) {
        guard selectedSegment != segment else { return }
        loadRevision &+= 1
        entries = []
        queuedPlans = []
        cursor = nil
        loadedAt = nil
        loadError = nil
        isLoadingMore = false
        isLoading = true
        selectedSegment = segment
        NolaHaptics.selection()
    }

    private var segmentPillBar: some View {
        NolaSlidingTabs(
            items: IOSActivityHubSegment.allCases, selected: selectedSegment, labelFont: .footnote,
            title: { segment in
                let count = switch segment {
                case .attention: attentionEntries.count
                case .running: runningEntries.count
                default: 0
                }
                return count > 0 ? "\(segment.title) \(count.formatted())" : segment.title
            },
            identifier: { "activity.source.\($0.rawValue)" },
            select: selectSegment
        )
    }

    // MARK: Priority 1 — Needs Your Attention

    private func attentionSection(_ items: [AppleActivityEntry]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 7) {
                Circle().fill(IOSHubPalette.amberDot).frame(width: 7, height: 7)
                Text(IOSHubL10n.sectionNeedsAttention)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                Spacer()
                Text(IOSHubL10n.itemCount(items.count))
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(DesignTokens.secondaryContentColor)
            }
            .padding(.horizontal, 2)

            ForEach(items) { entry in
                attentionCard(entry)
            }
        }
    }

    private func attentionCard(_ entry: AppleActivityEntry) -> some View {
        let canJump = canOpenConversation(entry.conversation_id)
        let isFailed = entry.status == "failed" || entry.status == "error"
        let borderColor = isFailed ? IOSHubPalette.redDot.opacity(0.40) : IOSHubPalette.amberBorder(colorScheme)
        return VStack(alignment: .leading, spacing: 12) {
            Button { selectedEntry = entry } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(DesignTokens.contentColor)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 8)
                        Text(IOSHubTimeFormat.compact(from: entry.date))
                            .font(.caption)
                            .monospacedDigit()
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                    }
                    let subtitle = attentionSubtitle(for: entry)
                    if !subtitle.isEmpty {
                        Text(subtitle)
                            .font(.footnote)
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            HStack(spacing: 10) {
                if let actions = entry.actions, !actions.isEmpty {
                    ForEach(actions) { action in
                        let isPrimary = action.style == "primary"
                        let isDestructive = action.style == "destructive"
                        if action.id == "open_conversation" ? canJump : true {
                            Button {
                                if action.id == "open_conversation" {
                                    openConversation(entry.conversation_id)
                                } else {
                                    Task { await executeAction(action, for: entry) }
                                }
                            } label: {
                                Text(IOSHubL10n.inlineActionLabel(action.id))
                                    .font(.subheadline.weight(isPrimary ? .semibold : .medium))
                                    .foregroundStyle(
                                        isPrimary
                                            ? (colorScheme == .dark ? Color(red: 9 / 255, green: 9 / 255, blue: 11 / 255) : Color.white)
                                            : (isDestructive ? IOSHubPalette.redDot : DesignTokens.contentColor)
                                    )
                                    .padding(.horizontal, isPrimary ? 18 : 14)
                                    .frame(minHeight: 36)
                                    .background {
                                        if isPrimary {
                                            Capsule().fill(colorScheme == .dark ? Color.white : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255))
                                        } else {
                                            Capsule()
                                                .fill(IOSHubPalette.tagFill(colorScheme))
                                                .overlay { Capsule().strokeBorder(IOSHubPalette.hairline(colorScheme), lineWidth: 0.6) }
                                        }
                                    }
                            }
                            .buttonStyle(NolaPressableButtonStyle())
                        }
                    }
                } else {
                    Button {
                        if canJump { openConversation(entry.conversation_id) }
                        else { selectedEntry = entry }
                    } label: {
                        Text(IOSHubL10n.reviewButton)
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(colorScheme == .dark ? Color(red: 9 / 255, green: 9 / 255, blue: 11 / 255) : Color.white)
                            .padding(.horizontal, 18)
                            .frame(minHeight: 36)
                            .background(Capsule().fill(colorScheme == .dark ? Color.white : Color(red: 24 / 255, green: 24 / 255, blue: 27 / 255)))
                    }
                    .buttonStyle(NolaPressableButtonStyle())

                    Button { selectedEntry = entry } label: {
                        Text(IOSHubL10n.detailsButton)
                            .font(.subheadline.weight(.medium))
                            .foregroundStyle(DesignTokens.contentColor)
                            .padding(.horizontal, 14)
                            .frame(minHeight: 36)
                            .background(
                                Capsule()
                                    .fill(IOSHubPalette.tagFill(colorScheme))
                                    .overlay { Capsule().strokeBorder(IOSHubPalette.hairline(colorScheme), lineWidth: 0.6) }
                            )
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                }
                Spacer(minLength: 0)
            }
        }
        .padding(16)
        .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), accentBorder: borderColor)
        .accessibilityIdentifier("activity.run.\(entry.run_id)")
    }

    private func attentionSubtitle(for entry: AppleActivityEntry) -> String {
        var parts: [String] = []
        if let routing = entry.routingPillText, !routing.isEmpty { parts.append(routing) }
        if let branch = entry.branch, !branch.isEmpty { parts.append(branch) }
        if !entry.displaySummary.isEmpty { parts.append(entry.displaySummary) }
        return parts.joined(separator: " · ")
    }

    // MARK: Priority 2 — Running

    private func runningSection(_ items: [AppleActivityEntry]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 7) {
                Circle().fill(IOSHubPalette.greenDot).frame(width: 7, height: 7)
                Text(IOSHubL10n.sectionRunning)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                Spacer()
                Text(IOSHubL10n.itemCount(items.count))
                    .font(.caption)
                    .monospacedDigit()
                    .foregroundStyle(DesignTokens.secondaryContentColor)
            }
            .padding(.horizontal, 2)

            ForEach(items) { entry in
                let canJump = canOpenConversation(entry.conversation_id)
                Button {
                    if canJump { openConversation(entry.conversation_id) }
                    else { selectedEntry = entry }
                } label: {
                    HStack(spacing: 12) {
                        ZStack {
                            Circle().fill(IOSHubPalette.greenDot.opacity(0.22)).frame(width: 18, height: 18)
                            Circle().fill(IOSHubPalette.greenDot).frame(width: 8, height: 8)
                        }
                        VStack(alignment: .leading, spacing: 3) {
                            Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                                .font(.subheadline.weight(.semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                                .lineLimit(1)
                            Text(entry.displaySummary.isEmpty ? (entry.routingPillText ?? IOSHubL10n.runningFallbackSubtitle) : entry.displaySummary)
                                .font(.caption)
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .lineLimit(1)
                        }
                        Spacer(minLength: 8)
                        TimelineView(.periodic(from: .now, by: 1.0)) { _ in
                            Text(IOSHubTimeFormat.elapsed(since: entry.date))
                                .font(.caption.weight(.medium))
                                .monospacedDigit()
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        Image(systemName: "chevron.right")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(DesignTokens.mutedContentColor)
                    }
                    .padding(.horizontal, 14).padding(.vertical, 14)
                    .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                    .contentShape(Rectangle())
                }
                .buttonStyle(NolaPressableButtonStyle())
                .accessibilityIdentifier("activity.run.\(entry.run_id)")
            }
        }
    }

    // MARK: Priority 3 — Routine Briefings

    private func briefingsSection(_ items: [AppleActivityEntry]) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text(IOSHubL10n.sectionBriefings)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                Spacer()
                Button { showScheduledActions = true } label: {
                    HStack(spacing: 3) {
                        Text(IOSHubL10n.manageRules)
                            .font(.caption.weight(.medium))
                            .foregroundStyle(DesignTokens.secondaryContentColor)
                        Image(systemName: "chevron.right")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(DesignTokens.mutedContentColor)
                    }
                    .padding(.vertical, 4)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("activity.manageRules")
            }
            .padding(.horizontal, 2)

            VStack(spacing: 0) {
                ForEach(items) { entry in
                    Button { selectedEntry = entry } label: {
                        HStack(alignment: .top, spacing: 10) {
                            Text(briefingTag(for: entry))
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                                .padding(.horizontal, 7).padding(.vertical, 3)
                                .background(IOSHubPalette.tagFill(colorScheme), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                .padding(.top, 1)

                            VStack(alignment: .leading, spacing: 4) {
                                HStack(alignment: .firstTextBaseline, spacing: 6) {
                                    Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(DesignTokens.contentColor)
                                        .lineLimit(1)
                                    Spacer(minLength: 4)
                                    Text(IOSHubTimeFormat.briefingTime(from: entry.date))
                                        .font(.caption)
                                        .monospacedDigit()
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                    Image(systemName: "chevron.right")
                                        .font(.system(size: 10, weight: .semibold))
                                        .foregroundStyle(DesignTokens.mutedContentColor)
                                }
                                if !entry.displaySummary.isEmpty {
                                    Text(entry.displaySummary)
                                        .font(.caption)
                                        .foregroundStyle(DesignTokens.secondaryContentColor)
                                        .lineLimit(1)
                                }
                            }
                        }
                        .padding(.horizontal, 14).padding(.vertical, 13)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(NolaPressableButtonStyle())
                    .accessibilityIdentifier("activity.run.\(entry.run_id)")

                    if entry.id != items.last?.id {
                        Rectangle()
                            .fill(IOSHubPalette.hairline(colorScheme))
                            .frame(height: 0.5)
                            .padding(.leading, 14)
                            .accessibilityHidden(true)
                    }
                }
            }
            .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        }
    }

    private func briefingTag(for entry: AppleActivityEntry) -> String {
        let src = entry.source.lowercased()
        let kind = (entry.action_kind ?? "").lowercased()
        if src == "scheduled" || kind.contains("brief") || kind.contains("morning") {
            return IOSHubL10n.tagBriefing
        }
        if src == "background" || src == "automation" {
            return IOSHubL10n.tagDigest
        }
        return IOSHubL10n.tagFocus
    }

    // MARK: Automation Segment

    @ViewBuilder
    private var upcomingPlans: some View {
        if !queuedPlans.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text(IOSHubL10n.upcomingPlans)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.secondaryContentColor)
                    Spacer()
                    Button { showScheduledActions = true } label: {
                        HStack(spacing: 3) {
                            Text(IOSHubL10n.manageRules)
                                .font(.caption.weight(.medium))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                            Image(systemName: "chevron.right")
                                .font(.system(size: 10, weight: .semibold))
                                .foregroundStyle(DesignTokens.mutedContentColor)
                        }
                    }
                    .buttonStyle(.plain)
                }
                .padding(.horizontal, 2)

                VStack(spacing: 0) {
                    ForEach(queuedPlans, id: \.occurrence_id) { plan in
                        Button { showScheduledActions = true } label: {
                            HStack(spacing: 10) {
                                Image(systemName: "calendar")
                                    .font(.system(size: 14, weight: .regular))
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                Text(plan.title ?? String(localized: "workspace.plans"))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(DesignTokens.contentColor)
                                    .lineLimit(1)
                                Spacer(minLength: 8)
                                Text(Date(timeIntervalSince1970: Double(plan.scheduled_for_ms) / 1000), format: .dateTime.month().day().hour().minute())
                                    .font(.caption)
                                    .monospacedDigit()
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(DesignTokens.mutedContentColor)
                            }
                            .padding(.horizontal, 14)
                            .frame(minHeight: 46)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(NolaPressableButtonStyle())
                        if plan.occurrence_id != queuedPlans.last?.occurrence_id {
                            Rectangle().fill(IOSHubPalette.hairline(colorScheme)).frame(height: 0.5).padding(.leading, 38)
                        }
                    }
                }
                .hubGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            }
        }
    }

    // MARK: Actions & Loading

    private func canOpenConversation(_ id: String) -> Bool {
        AppleActivityConversation.isAutomation(id) || UUID(uuidString: id) != nil
    }

    private func openConversation(_ id: String) {
        guard canOpenConversation(id) else { return }
        NotificationCenter.default.post(name: .nolaOpenChatTab, object: id)
    }

    private func executeAction(_ action: AppleActivityAction, for entry: AppleActivityEntry) async {
        let runtime = container.applicationRuntime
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
            _ = try await Task.detached { try runtime.executeAgentCommand(command) }.value
            await reloadAll(force: true)
        } catch is CancellationError { }
        catch { actionError = error.localizedDescription }
    }

    private func reloadAll(force: Bool) async {
        guard force || loadedAt.map({ Date().timeIntervalSince($0) >= 30 }) ?? true else { return }
        guard !Task.isCancelled else { return }
        loadRevision &+= 1
        let revision = loadRevision
        let runtime = container.applicationRuntime
        let query = selectedSegment.query(after: nil)
        let includePlans = selectedSegment == .automation
        isLoading = true
        isLoadingMore = false
        defer { if revision == loadRevision { isLoading = false } }
        do {
            let result: (AppleActivityPage, [AppleTodayQueuedInstance]) = try await Task.detached {
                let page = try IOSWorkspaceReadFacts.activity(
                    runtime: runtime,
                    query: query
                )
                let plans = includePlans ? try IOSWorkspaceReadFacts.snapshot(runtime: runtime).queued_instances : []
                return (page, plans.sorted { $0.scheduled_for_ms < $1.scheduled_for_ms })
            }.value
            try Task.checkCancellation()
            guard revision == loadRevision else { return }
            entries = result.0.entries
            cursor = result.0.next_cursor
            queuedPlans = result.1
            loadedAt = Date()
            loadError = nil
        } catch is CancellationError { }
        catch { if revision == loadRevision && !Task.isCancelled { loadError = error.localizedDescription } }
    }

    private func loadMore() async {
        guard let nextCursor = cursor, !isLoading, !isLoadingMore else { return }
        let query = selectedSegment.query(after: nextCursor)
        let revision = loadRevision
        let runtime = container.applicationRuntime
        isLoadingMore = true
        defer { if revision == loadRevision { isLoadingMore = false } }
        do {
            let page = try await Task.detached {
                try IOSWorkspaceReadFacts.activity(
                    runtime: runtime,
                    query: query
                )
            }.value
            try Task.checkCancellation()
            guard revision == loadRevision else { return }
            var seen = Set(entries.map(\.id))
            entries.append(contentsOf: page.entries.filter { seen.insert($0.id).inserted })
            cursor = page.next_cursor
        } catch is CancellationError { }
        catch { if revision == loadRevision && !Task.isCancelled { loadError = error.localizedDescription } }
    }
}

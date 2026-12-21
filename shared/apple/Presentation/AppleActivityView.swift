// SPDX-License-Identifier: Apache-2.0
// Platform adapters supply only Core reads and the existing conversation route.
import SwiftUI
import Observation

/// Read ownership is independent of the title/status fields that may change
/// while a detail page stays open. A late response must not cross this owner.
nonisolated struct AppleActivityReadOwner: Equatable, Sendable {
    let conversation: String
    let run: String
    let assistant: String
    init(_ entry: AppleActivityEntry) {
        conversation = entry.conversation_id; run = entry.run_id; assistant = entry.assistant_message_id
    }
}

@MainActor @Observable
final class AppleActivityDetailReader {
    private var owner: AppleActivityReadOwner?
    private var generation: UInt64 = 0
    private var result: AppleActivityDetail?
    private var failure: String?
    private var pending = false

    func value(for entry: AppleActivityEntry) -> AppleActivityDetail? {
        owner == AppleActivityReadOwner(entry) ? result : nil
    }
    func error(for entry: AppleActivityEntry) -> String? {
        owner == AppleActivityReadOwner(entry) ? failure : nil
    }
    func isLoading(_ entry: AppleActivityEntry) -> Bool {
        owner != AppleActivityReadOwner(entry) || pending
    }
    func load(_ entry: AppleActivityEntry,
        using fetch: @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?) async {
        let target = AppleActivityReadOwner(entry)
        generation &+= 1
        let ticket = generation
        if owner != target { result = nil }
        owner = target; pending = true; failure = nil
        defer { if generation == ticket { pending = false } }
        do {
            let value = try await fetch(entry)
            try Task.checkCancellation()
            guard generation == ticket else { return }
            guard value.map({ AppleActivityReadOwner($0.entry) == target }) ?? true else {
                failure = String(localized: "activity.unavailable")
                return
            }
            result = value
        } catch is CancellationError { }
        catch { if generation == ticket { failure = error.localizedDescription } }
    }
}

private struct AppleActivityLiquidGlassModifier<S: InsettableShape>: ViewModifier {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    let shape: S
    let accentBorder: Color?
    let showShadow: Bool
    let interactive: Bool

    @ViewBuilder
    func body(content: Content) -> some View {
        if reduceTransparency {
            content
                .background {
                    #if os(macOS)
                    shape.fill(MacDesignColor.panel)
                    #else
                    shape.fill(DesignTokens.surfaceColor)
                    #endif
                }
                .overlay {
                    shape.strokeBorder(
                        accentBorder ?? Color.primary.opacity(0.10),
                        lineWidth: 1
                    )
                    .allowsHitTesting(false)
                }
        } else {
            #if os(macOS)
            content
                .background {
                    shape.fill(colorScheme == .dark ? Color.white.opacity(0.05) : MacDesignColor.panel)
                }
                .overlay {
                    shape.strokeBorder(
                        accentBorder?.opacity(colorScheme == .dark ? 0.44 : 0.36)
                            ?? (colorScheme == .dark ? Color.white.opacity(0.11) : MacDesignColor.borderSubtle),
                        lineWidth: 1
                    )
                    .allowsHitTesting(false)
                }
            #elseif compiler(>=6.2)
            if #available(iOS 26.0, *) {
                content
                    .glassEffect(
                        interactive ? .regular.interactive() : .regular,
                        in: shape
                    )
                    .overlay {
                        if let accentBorder {
                            shape.strokeBorder(
                                accentBorder.opacity(colorScheme == .dark ? 0.42 : 0.34),
                                lineWidth: 1
                            )
                            .allowsHitTesting(false)
                        }
                    }
            } else {
                legacyGlassBody(content)
            }
            #else
            legacyGlassBody(content)
            #endif
        }
    }

    private func legacyGlassBody(_ content: Content) -> some View {
        let rimGradient = LinearGradient(
            colors: colorScheme == .dark
                ? [Color.white.opacity(0.11), Color.white.opacity(0.11)]
                : [Color.white.opacity(0.88), Color.black.opacity(0.07)],
            startPoint: .top,
            endPoint: .bottom
        )
        return content
            .background {
                ZStack {
                    shape.fill(.ultraThinMaterial)
                    shape.fill(
                        colorScheme == .dark
                            ? Color(white: 0.14).opacity(0.38)
                            : Color.white.opacity(0.50)
                    )
                }
            }
            .overlay {
                ZStack {
                    shape.strokeBorder(rimGradient, lineWidth: 1)
                    if let accentBorder {
                        shape.strokeBorder(accentBorder.opacity(colorScheme == .dark ? 0.38 : 0.32), lineWidth: 1)
                    }
                }
                .allowsHitTesting(false)
            }
            .shadow(
                color: showShadow ? Color.black.opacity(colorScheme == .dark ? 0.34 : 0.06) : .clear,
                radius: showShadow ? (colorScheme == .dark ? 16 : 12) : 0,
                x: 0,
                y: showShadow ? (colorScheme == .dark ? 8 : 5) : 0
            )
    }
}

private extension View {
    func activityLiquidGlass<S: InsettableShape>(
        in shape: S,
        accentBorder: Color? = nil,
        showShadow: Bool = true,
        interactive: Bool = false
    ) -> some View {
        modifier(AppleActivityLiquidGlassModifier(shape: shape, accentBorder: accentBorder, showShadow: showShadow, interactive: interactive))
    }

    func activityCardSurface(accentBorder: Color?, colorScheme: ColorScheme) -> some View {
        let shape = RoundedRectangle(cornerRadius: 16, style: .continuous)
        return self
            .background {
                #if os(macOS)
                shape.fill(MacDesignColor.panel)
                #else
                shape.fill(DesignTokens.surfaceColor)
                #endif
            }
            .overlay {
                #if os(macOS)
                shape.strokeBorder(
                    accentBorder?.opacity(colorScheme == .dark ? 0.44 : 0.36)
                        ?? Color.primary.opacity(colorScheme == .dark ? 0.12 : 0.08),
                    lineWidth: 1
                )
                .allowsHitTesting(false)
                #else
                if let accentBorder {
                    shape.strokeBorder(accentBorder.opacity(0.4), lineWidth: 1)
                        .allowsHitTesting(false)
                }
                #endif
            }
    }
}

@MainActor
private enum AppleActivityCache {
    struct Entry {
        let entries: [AppleActivityEntry]
        let cursor: AppleActivityCursor?
        let loadedAt: Date
    }

    static var byKey: [String: Entry] = [:]
}

struct AppleActivityView: View {
    private enum InboxTab: String, CaseIterable {
        case all
        case attention
        case background
    }

    @Environment(\.colorScheme) private var colorScheme
    let load: @MainActor (AppleActivityQuery) async throws -> AppleActivityPage
    let detail: @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?
    let openSource: (String) -> Void
    let openDetail: ((AppleActivityEntry) -> Void)?
    let canOpenSource: (String) -> Bool
    let executeAction: (@MainActor (AppleActivityAction, AppleActivityEntry) async -> Void)?
    let horizontalInset: CGFloat
    @State private var entries: [AppleActivityEntry]
    @State private var cursor: AppleActivityCursor?
    private let initialTab: InboxTab
    @State private var selectedTab: InboxTab
    @State private var query = ""
    @State private var busy = false
    @State private var isLoadingMore = false
    @State private var error: String?
    @State private var retryMore = false
    @State private var errorRequestKey: String?
    @State private var selected: AppleActivityEntry?
    @State private var loadedRequestKey: String?
    @State private var loadedAt: Date?
    @State private var loadGeneration: UInt64 = 0
    @State private var activeRequestKey: String?

    private var actionSize: CGFloat {
        #if os(macOS)
        34
        #else
        42
        #endif
    }

    private var querySource: String? {
        switch selectedTab {
        case .all: return nil
        case .attention: return nil
        case .background: return "background"
        }
    }

    private var queryNeedsResponse: Bool {
        selectedTab == .attention
    }

    private var requestKey: String { "\(selectedTab.rawValue)|\(query)" }
    private var errorForCurrentQuery: String? { errorRequestKey == requestKey ? error : nil }
    private var waitingForCurrentQuery: Bool { loadedRequestKey != requestKey }

    init(
        source: String = "all",
        horizontalInset: CGFloat = 16,
        load: @escaping @MainActor (AppleActivityQuery) async throws -> AppleActivityPage,
        detail: @escaping @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?,
        openSource: @escaping (String) -> Void,
        openDetail: ((AppleActivityEntry) -> Void)? = nil,
        canOpenSource: @escaping (String) -> Bool = { _ in true },
        executeAction: (@MainActor (AppleActivityAction, AppleActivityEntry) async -> Void)? = nil
    ) {
        self.load = load
        self.detail = detail
        self.openSource = openSource
        self.openDetail = openDetail
        self.canOpenSource = canOpenSource
        self.executeAction = executeAction
        self.horizontalInset = horizontalInset
        let mapped: InboxTab = (source == "automation" || source == "agent" || source == "background") ? .background : .all
        self.initialTab = mapped
        self._selectedTab = State(initialValue: mapped)
        let initialKey = "\(mapped.rawValue)|"
        let cached = AppleActivityCache.byKey[initialKey]
        self._entries = State(initialValue: cached?.entries ?? [])
        self._cursor = State(initialValue: cached?.cursor)
        self._loadedRequestKey = State(initialValue: cached != nil ? initialKey : nil)
        self._loadedAt = State(initialValue: cached?.loadedAt)
    }

    private struct PartitionedEntries {
        var attention: [AppleActivityEntry] = []
        var running: [AppleActivityEntry] = []
        var outcomes: [AppleActivityEntry] = []
    }

    private func partitionDisplayEntries(_ source: [AppleActivityEntry]) -> PartitionedEntries {
        var result = PartitionedEntries()
        for entry in source {
            switch entry.section {
            case "attention": result.attention.append(entry)
            case "running": result.running.append(entry)
            case "outcome": result.outcomes.append(entry)
            default: break
            }
        }
        return result
    }

    var body: some View {
        let currentEntries = displayEntries
        let partitioned = partitionDisplayEntries(currentEntries)
        let attentionBadgeCount = partitioned.attention.count

        VStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 4) {
                    tabButton(.all, titleKey: "activity.all", badgeCount: 0)
                    tabButton(.attention, titleKey: "activity.tab.attention", badgeCount: attentionBadgeCount)
                    tabButton(.background, titleKey: "activity.tab.background", badgeCount: 0)
                }
                .padding(3)
                .activityLiquidGlass(in: Capsule(), showShadow: false)
                .accessibilityElement(children: .contain)
                .accessibilityLabel(Text("activity.source"))

                HStack(spacing: 8) {
                    HStack(spacing: 8) {
                        Image(systemName: "magnifyingglass")
                            .font(.system(size: 13))
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(true)
                        TextField(
                            text: $query,
                            prompt: Text("activity.search").foregroundColor(colorScheme == .dark ? Color.white.opacity(0.45) : Color.secondary)
                        ) {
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
                    .padding(.horizontal, 12)
                    .frame(height: actionSize)
                    .activityLiquidGlass(in: Capsule(), showShadow: false)

                    Button { requestReload(more: false) } label: {
                        Label("activity.refresh", systemImage: "arrow.clockwise")
                            .labelStyle(.iconOnly)
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(.secondary)
                            .frame(width: actionSize, height: actionSize)
                    }
                    .buttonStyle(.plain)
                    .activityLiquidGlass(in: Circle(), showShadow: false)
                    .disabled(busy)
                    .help(Text("activity.refresh"))
                    .accessibilityIdentifier("activity.refresh")
                }
            }
            .padding(.horizontal, horizontalInset)
            .padding(.top, 10)
            .padding(.bottom, 8)

            if let error = errorForCurrentQuery {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(Color("NolaDanger"))
                    Text(error)
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                    Spacer()
                    Button("common.retry") { requestReload(more: retryMore) }
                        #if os(macOS)
                        .buttonStyle(MacActionButtonStyle())
                        #endif
                        .disabled(busy)
                        .accessibilityIdentifier("activity.retry")
                }
                .padding(12)
                .activityLiquidGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), accentBorder: Color("NolaDanger"), showShadow: false)
                .padding(.horizontal, horizontalInset)
                .padding(.bottom, 8)
            }

            ScrollView {
                LazyVStack(alignment: .leading, spacing: 10) {
                    if currentEntries.isEmpty && errorForCurrentQuery == nil {
                        emptyStateCard
                    } else {
                        if !partitioned.attention.isEmpty {
                            activitySectionContent(
                                titleKey: "activity.section.attention",
                                dotColor: Color("NolaWarning"),
                                entries: partitioned.attention,
                                topSpacing: 0
                            )
                        }
                        if !partitioned.running.isEmpty {
                            activitySectionContent(
                                titleKey: "activity.section.running",
                                dotColor: Color("AccentColor"),
                                entries: partitioned.running,
                                topSpacing: partitioned.attention.isEmpty ? 0 : 8
                            )
                        }
                        if !partitioned.outcomes.isEmpty {
                            activitySectionContent(
                                titleKey: "activity.section.outcomes",
                                dotColor: Color("NolaSuccess"),
                                entries: partitioned.outcomes,
                                topSpacing: (partitioned.attention.isEmpty && partitioned.running.isEmpty) ? 0 : 8
                            )
                        }
                        if cursor != nil && !waitingForCurrentQuery && errorForCurrentQuery == nil {
                            Button {
                                requestReload(more: true)
                            } label: {
                                Text("activity.loadMore")
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(Color("NolaTextPrimary"))
                                    .frame(maxWidth: .infinity, minHeight: actionSize)
                            }
                            .buttonStyle(.plain)
                            .activityLiquidGlass(in: RoundedRectangle(cornerRadius: 12, style: .continuous), showShadow: false)
                            .disabled(busy)
                            .padding(.top, 8)
                            .accessibilityIdentifier("activity.loadMore")
                        }
                    }
                }
                .padding(.horizontal, horizontalInset)
                .padding(.top, 6)
                .padding(.bottom, 28)
            }
            .overlay(alignment: .bottom) {
                if isLoadingMore || (currentEntries.isEmpty && (busy || (waitingForCurrentQuery && errorForCurrentQuery == nil))) {
                    ProgressView()
                        .padding(10)
                        .activityLiquidGlass(in: Capsule(), showShadow: true)
                        .padding(12)
                        .accessibilityIdentifier("activity.loading")
                }
            }
        }
        #if os(macOS)
        .background(MacDesignColor.canvas)
        #else
        .background(DesignTokens.backgroundColor)
        #endif
        .task(id: requestKey) {
            if loadedRequestKey != requestKey, let cached = AppleActivityCache.byKey[requestKey] {
                entries = cached.entries
                cursor = cached.cursor
                loadedRequestKey = requestKey
                loadedAt = cached.loadedAt
            }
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
                AppleActivityDetailView(
                    entry: entry,
                    load: { target in try await detail(target) },
                    openSource: openSource,
                    canOpenSource: canOpenSource
                )
            }
            #if os(macOS)
            .frame(minWidth: 540, idealWidth: 640, minHeight: 420, idealHeight: 560)
            #endif
        }
        .onDisappear {
            loadGeneration &+= 1
            activeRequestKey = nil
            busy = false
            isLoadingMore = false
        }
    }

    @ViewBuilder
    private func activitySectionContent(
        titleKey: LocalizedStringKey,
        dotColor: Color,
        entries: [AppleActivityEntry],
        topSpacing: CGFloat
    ) -> some View {
        HStack(spacing: 7) {
            Circle()
                .fill(dotColor)
                .frame(width: 8, height: 8)
            Text(titleKey)
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(.secondary)
        }
        .padding(.horizontal, 2)
        .padding(.top, topSpacing)

        ForEach(entries) { entry in
            activityCard(entry)
        }
    }

    private func activityCard(_ entry: AppleActivityEntry) -> some View {
        let sec = entry.section
        let isFailed = entry.status == "failed" || entry.status == "error"
        let dotColor = statusTint(for: entry.status, section: sec)
        let accentBorder: Color? = isFailed ? Color("NolaDanger") : (sec == "attention" ? Color("NolaWarning") : nil)
        let canJump = !entry.conversation_id.isEmpty && canOpenSource(entry.conversation_id)

        return VStack(alignment: .leading, spacing: 10) {
            Button {
                if let openDetail { openDetail(entry) } else { selected = entry }
            } label: {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Circle()
                            .fill(dotColor)
                            .frame(width: 7, height: 7)
                        Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                            .font(.body.weight(.semibold))
                            .foregroundStyle(.primary)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                        Spacer(minLength: 6)
                        Text(entry.date, format: .dateTime.month().day().hour().minute())
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    if !entry.displaySummary.isEmpty {
                        Text(entry.displaySummary)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                            .padding(.leading, 15)
                    }
                    if entry.routingPillText != nil || entry.branch != nil || (entry.count ?? 1) > 1 {
                        HStack(spacing: 6) {
                            if let routing = entry.routingPillText {
                                Text(routing)
                                    .font(.caption2.weight(.medium))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(Color("AccentColor").opacity(0.12), in: Capsule())
                                    .foregroundStyle(Color("AccentColor"))
                            }
                            if let count = entry.count, count > 1 {
                                Text("×\(count)")
                                    .font(.caption2.weight(.semibold))
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 2)
                                    .background(Color.primary.opacity(0.08), in: Capsule())
                                    .foregroundStyle(.secondary)
                            }
                            if let branch = entry.branch, !branch.isEmpty {
                                Text(branch)
                                    .font(.caption2.monospaced())
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                        }
                        .padding(.leading, 15)
                    }
                    if sec == "running" {
                        ProgressView()
                            .progressViewStyle(.linear)
                            .tint(Color("AccentColor"))
                            .padding(.leading, 15)
                            .padding(.top, 2)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            HStack(spacing: 8) {
                Spacer(minLength: 0)
                if let actions = entry.actions, !actions.isEmpty {
                    ForEach(actions) { action in
                        let isPrimary = action.style == "primary"
                        let isDestructive = action.style == "destructive"
                        let canRun = action.id == "open_conversation" ? canJump : (executeAction != nil)
                        if canRun {
                            Button {
                                if action.id == "open_conversation" {
                                    openSource(entry.conversation_id)
                                } else if let executeAction {
                                    Task {
                                        await executeAction(action, entry)
                                        requestReload(more: false)
                                    }
                                }
                            } label: {
                                Text(Self.inlineActionLabel(action.id))
                                    .font(.caption.weight(isPrimary ? .semibold : .medium))
                                    .foregroundStyle(
                                        isPrimary
                                            ? Color("NolaOnAccent")
                                            : (isDestructive
                                                ? Color("NolaDanger")
                                                : (colorScheme == .dark ? Color.white : Color.black.opacity(0.86)))
                                    )
                                    .padding(.horizontal, isPrimary ? 14 : 11)
                                    .padding(.vertical, isPrimary ? 7 : 5.5)
                                    .background(
                                        isPrimary
                                            ? AnyShapeStyle(Color("AccentColor"))
                                            : AnyShapeStyle(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.06)),
                                        in: Capsule()
                                    )
                            }
                            .buttonStyle(.plain)
                        }
                    }
                } else if sec == "attention" {
                    Button {
                        if canJump {
                            openSource(entry.conversation_id)
                        } else if let openDetail {
                            openDetail(entry)
                        } else {
                            selected = entry
                        }
                    } label: {
                        Text(LocalizedStringKey(isFailed ? "common.retry" : "activity.reviewSource"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(isFailed ? Color.white : Color("NolaOnAccent"))
                            .padding(.horizontal, 14)
                            .padding(.vertical, 7)
                            .background(
                                isFailed
                                    ? (colorScheme == .dark ? Color(red: 0.84, green: 0.27, blue: 0.29) : Color("NolaDanger"))
                                    : Color("AccentColor"),
                                in: Capsule()
                            )
                            .contentShape(Capsule())
                    }
                    .buttonStyle(.plain)
                } else if sec == "running" && canJump {
                    Button {
                        openSource(entry.conversation_id)
                    } label: {
                        Text("activity.action.viewProgress")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(colorScheme == .dark ? Color.white : Color.black.opacity(0.86))
                            .padding(.horizontal, 11)
                            .padding(.vertical, 5.5)
                            .background(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.06), in: Capsule())
                    }
                    .buttonStyle(.plain)
                } else if canJump {
                    Button {
                        openSource(entry.conversation_id)
                    } label: {
                        Text("activity.action.open")
                            .font(.caption.weight(.medium))
                            .foregroundStyle(colorScheme == .dark ? Color.white : Color.black.opacity(0.86))
                            .padding(.horizontal, 11)
                            .padding(.vertical, 5.5)
                            .background(Color.primary.opacity(colorScheme == .dark ? 0.10 : 0.06), in: Capsule())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(14)
        .activityCardSurface(
            accentBorder: accentBorder,
            colorScheme: colorScheme
        )
        .accessibilityIdentifier("activity.run.\(entry.run_id)")
    }

    private static func inlineActionLabel(_ actionID: String) -> String {
        let lang = (Locale.preferredLanguages.first ?? "en").lowercased()
        let idx: Int
        if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") || lang.hasPrefix("zh-mo") {
            idx = 1
        } else if lang.hasPrefix("zh") {
            idx = 0
        } else if lang.hasPrefix("ja") {
            idx = 3
        } else if lang.hasPrefix("ko") {
            idx = 4
        } else if lang.hasPrefix("de") {
            idx = 5
        } else if lang.hasPrefix("es") {
            idx = 6
        } else if lang.hasPrefix("fr") {
            idx = 7
        } else if lang.hasPrefix("ru") {
            idx = 8
        } else {
            idx = 2
        }
        let table: [String] = switch actionID {
        case "merge_branch":
            ["合并分支", "合併分支", "Merge", "マージ", "병합", "Zusammenführen", "Fusionar", "Fusionner", "Слить"]
        case "discard_branch":
            ["丢弃", "捨棄", "Discard", "破棄", "삭제", "Verwerfen", "Descartar", "Abandonner", "Удалить"]
        case "mark_read":
            ["标为已读", "標為已讀", "Mark read", "既読", "읽음", "Gelesen", "Leído", "Lu", "Прочитано"]
        case "approve":
            ["批准", "核准", "Approve", "承認", "승인", "Genehmigen", "Aprobar", "Approuver", "Одобрить"]
        case "deny":
            ["拒绝", "拒絕", "Deny", "拒否", "거부", "Ablehnen", "Rechazar", "Refuser", "Отклонить"]
        default:
            ["打开会话", "開啟對話", "Open", "開く", "열기", "Öffnen", "Abrir", "Ouvrir", "Открыть"]
        }
        return table[idx]
    }

    private var emptyStateCard: some View {
        VStack(spacing: 12) {
            if !query.isEmpty {
                ContentUnavailableView.search(text: query)
            } else {
                Image(systemName: "checkmark.circle")
                    .font(.system(size: 26, weight: .medium))
                    .foregroundStyle(.secondary)
                Text(selectedTab == .attention ? "activity.emptyResponse" : (selectedTab != initialTab ? "activity.emptyFiltered" : "information.activity.empty"))
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
            }
            if selectedTab != initialTab || !query.isEmpty {
                Button("activity.resetFilters") {
                    selectedTab = initialTab
                    query = ""
                }
                .buttonStyle(.plain)
                .font(.subheadline.weight(.medium))
                .foregroundStyle(colorScheme == .dark ? Color.white : Color.black.opacity(0.86))
                .padding(.horizontal, 14)
                .padding(.vertical, 8)
                .activityLiquidGlass(in: Capsule(), showShadow: false)
                .accessibilityIdentifier("activity.resetFilters")
            }
        }
        .frame(maxWidth: .infinity)
        .padding(.vertical, 36)
        .padding(.horizontal, 20)
        #if os(macOS)
        .activityLiquidGlass(in: RoundedRectangle(cornerRadius: 18, style: .continuous), showShadow: false)
        #endif
    }

    private func statusTint(for status: String, section: String) -> Color {
        if status == "failed" || status == "error" { return Color("NolaDanger") }
        switch section {
        case "attention": return Color("NolaWarning")
        case "running": return Color("AccentColor")
        default: return Color("NolaSuccess")
        }
    }

    private func tabButton(_ tab: InboxTab, titleKey: LocalizedStringKey, badgeCount: Int) -> some View {
        let isSelected = selectedTab == tab
        return Button { selectedTab = tab } label: {
            HStack(spacing: 5) {
                Text(titleKey)
                    .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                    .lineLimit(1)
                    .minimumScaleFactor(0.85)
                if badgeCount > 0 {
                    Text(badgeCount, format: .number)
                        .font(.caption2.weight(.semibold))
                        .monospacedDigit()
                        .padding(.horizontal, 6)
                        .padding(.vertical, 1.5)
                        .background(
                            Capsule().fill(
                                isSelected
                                    ? Color("NolaWarning").opacity(0.24)
                                    : Color("NolaWarning").opacity(0.18)
                            )
                        )
                        .foregroundStyle(Color("NolaWarning"))
                }
            }
            .foregroundStyle(
                isSelected
                    ? (colorScheme == .dark ? Color.white : Color.primary)
                    : (colorScheme == .dark ? Color.white.opacity(0.62) : Color.secondary)
            )
            #if os(macOS)
            .padding(.horizontal, 14)
            .frame(minHeight: 30)
            .background {
                if isSelected {
                    Capsule()
                        .fill(colorScheme == .dark ? Color.white.opacity(0.14) : Color.white.opacity(0.92))
                        .overlay {
                            Capsule()
                                .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.08), lineWidth: 0.5)
                        }
                        .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.28 : 0.05), radius: 4, y: 1)
                }
            }
            #else
            .frame(maxWidth: .infinity, minHeight: 36)
            .background {
                if isSelected {
                    Capsule()
                        .fill(colorScheme == .dark ? Color.white.opacity(0.14) : Color.white.opacity(0.92))
                        .overlay {
                            Capsule()
                                .strokeBorder(Color.primary.opacity(colorScheme == .dark ? 0.14 : 0.08), lineWidth: 0.5)
                        }
                        .shadow(color: Color.black.opacity(colorScheme == .dark ? 0.24 : 0.05), radius: 4, y: 1)
                }
            }
            #endif
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
        .accessibilityIdentifier("activity.source." + tab.rawValue)
    }

    private var displayEntries: [AppleActivityEntry] {
        guard !waitingForCurrentQuery else { return [] }
        return entries
    }

    private func reload(more: Bool) async {
        let key = requestKey
        guard activeRequestKey != key else { return }
        guard !more || (!busy && !waitingForCurrentQuery && cursor != nil) else { return }
        loadGeneration &+= 1
        let generation = loadGeneration
        busy = true
        if more { isLoadingMore = true }
        activeRequestKey = key
        error = nil
        errorRequestKey = nil
        defer {
            if generation == loadGeneration {
                busy = false
                isLoadingMore = false
                activeRequestKey = nil
            }
        }
        do {
            let page = try await load(.init(
                source: querySource,
                needs_response: queryNeedsResponse,
                query: query,
                cursor: more ? cursor : nil,
                limit: 40
            ))
            try Task.checkCancellation()
            guard key == requestKey, generation == loadGeneration else { return }
            if more {
                var seen = Set(entries.map(\.id))
                entries.append(contentsOf: page.entries.filter { seen.insert($0.id).inserted })
            } else {
                entries = page.entries
            }
            cursor = page.next_cursor
            let now = Date()
            loadedRequestKey = key
            loadedAt = now
            AppleActivityCache.byKey[key] = .init(entries: entries, cursor: page.next_cursor, loadedAt: now)
            error = nil
        } catch is CancellationError {
        } catch {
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

struct AppleActivityDetailView: View {
    let entry: AppleActivityEntry
    let load: @MainActor (AppleActivityEntry) async throws -> AppleActivityDetail?
    let openSource: (String) -> Void
    var canOpenSource: (String) -> Bool = { _ in true }
    var embedded = false
    @Environment(\.dismiss) private var dismiss
    @State private var reader = AppleActivityDetailReader()
    @State private var showsTechnicalDetails = false

    var body: some View {
        if embedded { content }
        else { content.navigationTitle(Text("information.activity")) }
    }

    private var content: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                VStack(alignment: .leading, spacing: 8) {
                    Text(entry.title.isEmpty ? String(localized: "chat.conversation.default_title") : entry.title)
                        .font(.title3.weight(.semibold))
                    HStack(spacing: 8) {
                        Text(LocalizedStringKey("activity.status." + entry.status))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text("·").foregroundStyle(.secondary)
                        Text(entry.date, format: .dateTime.year().month().day().hour().minute())
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .monospacedDigit()
                    }
                    if !entry.displaySummary.isEmpty {
                        Text(entry.displaySummary)
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                            .padding(.top, 2)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
                .activityLiquidGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), showShadow: false)

                if reader.isLoading(entry) && reader.value(for: entry) == nil {
                    ProgressView()
                }
                if let error = reader.error(for: entry) {
                    Text(error).foregroundStyle(.secondary)
                    Button("common.retry") { Task { await reload() } }
                        #if os(macOS)
                        .buttonStyle(MacActionButtonStyle())
                        #endif
                        .disabled(reader.isLoading(entry))
                }
                if let value = reader.value(for: entry) {
                    if let result = value.result_text, !result.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            Text("activity.result").font(.headline)
                            #if os(macOS)
                            MacMarkdownView(markdown: result, isStreaming: false, animatesAppends: false)
                            #else
                            ChatSmoothStreamingMarkdownView(content: result, isStreaming: false)
                            #endif
                        }
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(16)
                        .activityLiquidGlass(in: RoundedRectangle(cornerRadius: 16, style: .continuous), showShadow: false)
                    }
                    if value.result_has_more {
                        Text("activity.fullResultInSource").font(.caption).foregroundStyle(.secondary)
                    }
                    if let explanation = value.explanation, !explanation.isEmpty {
                        Text(explanation).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    if let source = value.source_conversation_id, canOpenSource(source) {
                        Button {
                            if !embedded { dismiss() }
                            openSource(source)
                        } label: {
                            Text(LocalizedStringKey(value.review_in_source ? "activity.reviewSource" : "activity.openSource"))
                                .font(.subheadline.weight(.semibold))
                        }
                        #if os(macOS)
                        .buttonStyle(.nolaProminent)
                        #else
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
                        #endif
                    } else if !entry.conversation_id.isEmpty && canOpenSource(entry.conversation_id) {
                        Button {
                            if !embedded { dismiss() }
                            openSource(entry.conversation_id)
                        } label: {
                            Text("activity.openSource")
                                .font(.subheadline.weight(.semibold))
                        }
                        #if os(macOS)
                        .buttonStyle(.nolaProminent)
                        #else
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
                        #endif
                    }

                    DisclosureGroup("activity.technicalDetails", isExpanded: $showsTechnicalDetails) {
                        VStack(alignment: .leading, spacing: 10) {
                            VStack(alignment: .leading, spacing: 3) {
                                Text("activity.execution").font(.caption).foregroundStyle(.secondary)
                                Text(LocalizedStringKey("activity.status." + value.entry.status)).font(.subheadline)
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                Text("activity.executionHost").font(.caption).foregroundStyle(.secondary)
                                if let host = value.execution_host_id {
                                    Text(verbatim: host).font(.subheadline).textSelection(.enabled)
                                } else {
                                    Text("activity.hostUnknown").font(.subheadline).foregroundStyle(.secondary)
                                }
                            }
                            VStack(alignment: .leading, spacing: 3) {
                                Text("activity.contextScope").font(.caption).foregroundStyle(.secondary)
                                Text(LocalizedStringKey("activity.context." + value.context_scope))
                                    .font(.subheadline)
                                    .foregroundStyle(.secondary)
                            }
                        }
                        .padding(.top, 8)
                    }
                    .font(.subheadline.weight(.medium))
                    .foregroundStyle(.secondary)
                    .padding(14)
                    .activityLiquidGlass(in: RoundedRectangle(cornerRadius: 14, style: .continuous), showShadow: false)
                } else if !reader.isLoading(entry) && reader.error(for: entry) == nil {
                    if !entry.conversation_id.isEmpty && canOpenSource(entry.conversation_id) {
                        Button {
                            if !embedded { dismiss() }
                            openSource(entry.conversation_id)
                        } label: {
                            Text("activity.openSource")
                                .font(.subheadline.weight(.semibold))
                        }
                        #if os(macOS)
                        .buttonStyle(.nolaProminent)
                        #else
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
                        #endif
                    }
                }
            }
            .frame(maxWidth: 760, alignment: .leading)
            .padding(20)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        #if os(macOS)
        .background(MacDesignColor.canvas)
        #else
        .background(DesignTokens.backgroundColor)
        .navigationBarTitleDisplayMode(.inline)
        #endif
        .toolbar {
            if !embedded {
                Button("common.close") { dismiss() }
                    #if os(macOS)
                    .buttonStyle(MacActionButtonStyle())
                    #endif
                    .keyboardShortcut(.cancelAction)
            }
        }
        .task(id: entry) { await reload() }
    }

    private func reload() async {
        await reader.load(entry, using: load)
    }
}

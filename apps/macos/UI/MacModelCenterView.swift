// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Hosts source-scoped model libraries with a consistent list/detail workspace.

import Combine
import SwiftUI

@MainActor
final class MacDefaultChatModelPresentation: ObservableObject {
    @Published private(set) var snapshot: MacDefaultChatModelSnapshot?
    @Published private(set) var catalog = MacChatModelCatalog(entries: [])
    @Published private(set) var resolution: MacChatModelResolution = .noAutomaticCandidate
    @Published private(set) var error: String?
    private var repairRevision: Int64?
    private var canRepair = false
    private var coalescedReloadTask: Task<Void, Never>?
    private var selectTask: Task<Void, Never>?
    private var reloadGeneration: UInt64 = 0
    let store: MacDefaultChatModelStore

    init(store: MacDefaultChatModelStore = .init()) {
        self.store = store
        scheduleReload()
    }

    func scheduleReload() {
        coalescedReloadTask?.cancel()
        reloadGeneration &+= 1
        let generation = reloadGeneration
        let store = self.store
        coalescedReloadTask = Task { @MainActor [weak self] in
            await Task.yield()
            guard let self, !Task.isCancelled, self.reloadGeneration == generation else { return }
            enum FetchedDefaultModel: Sendable {
                case success([MacCanonicalModelProfile], MacDefaultChatModelSnapshot)
                case failure(String, MacDefaultChatModelRawSnapshot?)
            }
            let fetched = await Task.detached(priority: .userInitiated) { () -> FetchedDefaultModel in
                do {
                    let profiles = try MacChatModelCatalog.fetchProfiles(application: store.application)
                    let snapshot = try store.snapshot()
                    return .success(profiles, snapshot)
                } catch {
                    let raw = try? store.rawSnapshot()
                    return .failure(error.localizedDescription, raw)
                }
            }.value
            guard !Task.isCancelled, self.reloadGeneration == generation else { return }
            switch fetched {
            case .failure(let message, let raw):
                self.error = message
                self.snapshot = nil
                self.resolution = .invalidConfiguration
                if let raw {
                    self.repairRevision = raw.revision
                    self.canRepair = true
                } else {
                    self.canRepair = false
                }
            case .success(let profiles, let snapshot):
                let builtCatalog: MacChatModelCatalog
                do {
                    builtCatalog = try MacChatModelCatalog.build(from: profiles, application: store.application)
                } catch {
                    self.error = error.localizedDescription
                    self.snapshot = nil
                    self.resolution = .invalidConfiguration
                    self.repairRevision = snapshot.revision
                    self.canRepair = true
                    return
                }
                let candidates = builtCatalog.candidates
                let valueJSON = snapshot.valueJSON
                let resolved = await Task.detached(priority: .userInitiated) {
                    () -> Result<MacChatModelResolution, Error> in
                    Result {
                        try store.application.resolveChatModel(
                            intent: .inherit,
                            defaultValueJSON: valueJSON,
                            candidates: candidates
                        )
                    }
                }.value
                guard !Task.isCancelled, self.reloadGeneration == generation else { return }
                self.catalog = builtCatalog
                switch resolved {
                case .success(let resolution):
                    self.snapshot = snapshot
                    self.resolution = resolution
                    self.canRepair = true
                    self.repairRevision = snapshot.revision
                    self.error = nil
                case .failure(let err):
                    self.error = err.localizedDescription
                    self.snapshot = nil
                    self.resolution = .invalidConfiguration
                    self.repairRevision = snapshot.revision
                    self.canRepair = true
                }
            }
        }
    }

    func reload() {
        coalescedReloadTask?.cancel()
        coalescedReloadTask = nil
        reloadGeneration &+= 1
        do {
            let catalog = try MacChatModelCatalog.load(application: store.application)
            self.catalog = catalog
            let snapshot = try store.snapshot()
            let resolution = try store.resolve(candidates: catalog.candidates)
            self.snapshot = snapshot
            self.resolution = resolution
            canRepair = true
            repairRevision = snapshot.revision
            error = nil
        } catch {
            self.error = error.localizedDescription
            snapshot = nil
            resolution = .invalidConfiguration
            if let raw = try? store.rawSnapshot() {
                repairRevision = raw.revision
                canRepair = true
            } else { canRepair = false }
        }
    }

    func isDefault(_ profileID: String) -> Bool { snapshot?.selection == .profile(profileID) }

    func canSelect(_ profileID: String) -> Bool {
        canRepair && catalog.candidates.contains {
            $0.profileID == profileID && $0.allowedForChat && $0.availability == .available
        }
    }

    func select(_ selection: MacDefaultChatModelSelection) {
        guard canRepair else { return }
        let store = self.store
        let expectedRevision = snapshot?.revision ?? repairRevision
        selectTask?.cancel()
        selectTask = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let profiles = try await Task.detached(priority: .userInitiated) {
                    try MacChatModelCatalog.fetchProfiles(application: store.application)
                }.value
                guard !Task.isCancelled else { return }
                let currentCatalog = try MacChatModelCatalog.build(from: profiles, application: store.application)
                let candidates = currentCatalog.candidates
                let saved = try await Task.detached(priority: .userInitiated) {
                    try store.set(selection, expectedRevision: expectedRevision, candidates: candidates)
                }.value
                guard !Task.isCancelled else { return }
                self.catalog = currentCatalog
                self.snapshot = saved
                self.scheduleReload()
            } catch {
                guard !Task.isCancelled else { return }
                self.error = error.localizedDescription
            }
        }
    }

    var title: String {
        if error != nil { return String(localized: "Could Not Load Default Model", table: "ModelCenter") }
        switch resolution {
        case .unavailable: return String(localized: "Default model unavailable — choose a model", table: "ModelCenter")
        case .invalidConfiguration: return String(localized: "Could Not Load Default Model", table: "ModelCenter")
        case .noAutomaticCandidate: return String(localized: "Automatic — no available model", table: "ModelCenter")
        case let .resolved(id, origin):
            let name = catalog.entries.first { $0.candidate.profileID == id }?.option.displayName ?? id
            return origin == .automatic ? String(localized: "Automatic", table: "ModelCenter") + " · " + name : name
        }
    }
}

struct MacDefaultChatModelButton: View {
    @ObservedObject var preference: MacDefaultChatModelPresentation
    let profileID: String

    var body: some View {
        Button {
            preference.select(.profile(profileID))
        } label: {
            Label(preference.isDefault(profileID)
                  ? String(localized: "Default for chat", table: "ModelCenter")
                  : String(localized: "Set as default chat model", table: "ModelCenter"),
                  systemImage: preference.isDefault(profileID) ? "checkmark.circle.fill" : "checkmark.circle")
        }
        .disabled(preference.isDefault(profileID) || !preference.canSelect(profileID))
        .accessibilityIdentifier("set-default-chat-model-" + profileID)
    }
}

final class MacModelCenterNavigationState: ObservableObject {
    static let shared = MacModelCenterNavigationState()

    enum Tab: String, CaseIterable, Identifiable {
        case local
        case api
        case externalAgents

        var id: String { rawValue }
    }

    enum RemoteAction: Equatable {
        case api
        case accounts
    }

    @Published var selectedTab: Tab = .local
    @Published private(set) var focusedRemoteProfileID: String?
    @Published private(set) var focusRevision = 0
    @Published private(set) var pendingRemoteAction: RemoteAction?
    @Published private(set) var remoteActionRevision = 0

    init(selectedTab: Tab = .local) { self.selectedTab = selectedTab }

    var showsLocalModels: Bool { selectedTab == .local }
    var showsRemoteModels: Bool { selectedTab == .api }

    func showLocalModels() {
        focusedRemoteProfileID = nil
        pendingRemoteAction = nil
        selectedTab = .local
    }
    func showRemoteModels(action: RemoteAction? = nil) {
        focusedRemoteProfileID = nil
        pendingRemoteAction = action
        if action != nil { remoteActionRevision &+= 1 }
        selectedTab = .api
    }
    func showRemoteModel(profileID: String) {
        focusedRemoteProfileID = profileID
        pendingRemoteAction = nil
        focusRevision &+= 1
        selectedTab = .api
    }
    func showSelectedModel(remoteProfileID: String?) {
        if let remoteProfileID { showRemoteModel(profileID: remoteProfileID) }
        else { showLocalModels() }
    }
    func showModelCenter() { selectedTab = .local }
    func showExternalAgents() {
        focusedRemoteProfileID = nil
        pendingRemoteAction = nil
        selectedTab = .externalAgents
    }

    func shouldRefreshProviderCatalog(baseURL: String, catalogIsEmpty: Bool) -> Bool {
        selectedTab == .api && !baseURL.isEmpty && catalogIsEmpty
    }
}

struct MacModelCenterView: View {
    @State private var visitedSources: Set<MacModelCenterNavigationState.Tab>
    @StateObject private var navigation: MacModelCenterNavigationState
    @StateObject private var localEditing: MacLocalModelEditingState
    @StateObject private var preference: MacDefaultChatModelPresentation
    @StateObject private var downloader = ModelDownloader(logger: Logger.shared)
    @Environment(\.openWindow) private var openWindow
    let navigationAction: (() -> Void)?

    init(
        remoteHost: any MacRemoteHostManaging,
        navigationAction: (() -> Void)? = nil,
        navigation: MacModelCenterNavigationState = MacModelCenterNavigationState(),
        localEditing: MacLocalModelEditingState? = nil,
        preference: MacDefaultChatModelPresentation? = nil
    ) {
        _preference = StateObject(wrappedValue: preference ?? MacDefaultChatModelPresentation())
        _ = remoteHost
        self.navigationAction = navigationAction
        _navigation = StateObject(wrappedValue: navigation)
        _visitedSources = State(initialValue: [navigation.selectedTab])
        _localEditing = StateObject(wrappedValue: localEditing ?? MacLocalModelEditingState())
    }

    var body: some View {
        VStack(spacing: 0) {
            MacPageHeader(
                LocalizedStringKey(String(localized: "Models", table: "ModelCenter")),
                symbol: "cpu",
                navigationAction: navigationAction
            ) {
                Text(String(localized: "Manage local and API models in one place.", table: "ModelCenter"))
            } actions: {
                diagnostics
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    sourceSegmentedControl
                    Spacer(minLength: 12)
                    defaultModelControl
                        .frame(maxWidth: 420, alignment: .trailing)
                }
                VStack(alignment: .leading, spacing: 10) {
                    sourceSegmentedControl
                    defaultModelControl
                }
            }
            .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
            .padding(.top, MacDesignTokens.Spacing.xs)
            .padding(.bottom, MacDesignTokens.Spacing.md)
            if let error = preference.error {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill")
                        .foregroundStyle(MacDesignColor.danger)
                    Text(error).font(.callout).foregroundStyle(.red)
                    Spacer(minLength: 0)
                    Button(String(localized: "Reload")) { preference.scheduleReload() }
                }
                .padding(.horizontal, 16)
                .padding(.vertical, 12)
                .background(MacDesignColor.danger.opacity(0.08), in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                        .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                }
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                .padding(.bottom, MacDesignTokens.Spacing.sm)
            }

            Divider().opacity(0.55)

            // Keep visited sources mounted: switching sources must preserve search,
            // connection drafts and selection, while hidden sources cannot receive input.
            ZStack {
                if visitedSources.contains(.local) {
                    MacLocalModelManagerView(showsHeader: false, downloader: downloader, preference: preference,
                                             editingState: localEditing)
                        .opacity(navigation.selectedTab == .local ? 1 : 0)
                        .allowsHitTesting(navigation.selectedTab == .local)
                        .accessibilityHidden(navigation.selectedTab != .local)
                        .disabled(navigation.selectedTab != .local)
                }
                if visitedSources.contains(.api) {
                    MacModelConnectionsView(
                        service: MacModelConnectionService(application: preference.store.application),
                        focusedRemoteProfileID: navigation.focusedRemoteProfileID,
                        focusRevision: navigation.focusRevision,
                        pendingAction: navigation.pendingRemoteAction,
                        pendingActionRevision: navigation.remoteActionRevision
                    )
                        .opacity(navigation.selectedTab == .api ? 1 : 0)
                        .allowsHitTesting(navigation.selectedTab == .api)
                        .accessibilityHidden(navigation.selectedTab != .api)
                        .disabled(navigation.selectedTab != .api)
                }
                if visitedSources.contains(.externalAgents) {
                    MacExternalAgentsUsageView()
                        .opacity(navigation.selectedTab == .externalAgents ? 1 : 0)
                        .allowsHitTesting(navigation.selectedTab == .externalAgents)
                        .accessibilityHidden(navigation.selectedTab != .externalAgents)
                        .disabled(navigation.selectedTab != .externalAgents)
                }
            }
            .onChange(of: navigation.selectedTab) { _, source in visitedSources.insert(source) }
        }
        .background(MacDesignColor.canvas)
        .tint(MacDesignColor.brand)
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in preference.scheduleReload() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in preference.scheduleReload() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacLocalModelRuntimeDidChange)) { _ in preference.scheduleReload() }
    }

    private var sourceSegmentedControl: some View {
        MacSegmentedTabBar(
            options: [MacModelCenterNavigationState.Tab.local, .api, .externalAgents],
            selection: $navigation.selectedTab
        ) { tab in
            switch tab {
            case .local: String(localized: "Local Models", table: "ModelCenter")
            case .api: String(localized: "API Models", table: "ModelCenter")
            case .externalAgents: String(localized: "External Agents")
            }
        }
        .accessibilityIdentifier("model-center-source")
    }

    private var diagnostics: some View {
        Menu {
            Button(String(localized: "Test Model…", table: "ModelCenter")) { openWindow(id: "model-test") }
        } label: {
            Label(String(localized: "Diagnostics", table: "ModelCenter"), systemImage: "ellipsis")
        }
        .menuStyle(MacToolbarMenuStyle(size: 30))
    }

    private var defaultModelControl: some View {
                Menu {
                    Button(String(localized: "Automatic", table: "ModelCenter")) { preference.select(.automatic) }
                    ForEach([MacChatModelOption.Source.configured, .local], id: \.self) { source in
                        Section(source == .local ? String(localized: "This Mac", table: "ModelCenter") : String(localized: "API Models", table: "ModelCenter")) {
                            ForEach(preference.catalog.entries.filter { $0.option.source == source }, id: \.candidate.profileID) { entry in
                                Button { preference.select(.profile(entry.candidate.profileID)) } label: {
                                    if preference.isDefault(entry.candidate.profileID) {
                                        Label(entry.option.displayName, systemImage: "checkmark")
                                    } else { Text(entry.option.displayName) }
                                }
                                    .disabled(!preference.canSelect(entry.candidate.profileID))
                            }
                        }
                    }
                } label: {
                    Text(String(localized: "Default chat model", table: "ModelCenter") + " · " + preference.title)
                        .font(.callout).lineLimit(1).truncationMode(.middle)
                }
                .menuStyle(MacPillMenuStyle(height: 28))
                .help(String(localized: "Used by conversations that inherit the default. Running requests keep their current model.", table: "ModelCenter"))
                .accessibilityIdentifier("default-chat-model-picker")
                .accessibilityLabel(String(localized: "Default chat model", table: "ModelCenter"))
                .accessibilityValue(preference.title)
    }
}

@MainActor
private enum MacExternalAgentsCache {
    static var backends: [MacRemoteExecutionBackend] = []
    static var hasLoadedOnce = false
}

private struct MacExternalAgentsUsageView: View {
    @State private var backends: [MacRemoteExecutionBackend]
    @State private var isLoading = false
    @State private var errorMessage: String?

    init() {
        _backends = State(initialValue: MacExternalAgentsCache.backends)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text(String(localized: "External Agents"))
                        .font(.title3.weight(.semibold))
                    Spacer()
                    Button {
                        Task { await refresh() }
                    } label: {
                        Label(
                            String(localized: "Refresh External Agents"),
                            systemImage: "arrow.clockwise"
                        )
                    }
                    .disabled(isLoading)
                }

                if let errorMessage {
                    Text(errorMessage)
                        .font(.callout)
                        .foregroundStyle(.red)
                }

                if isLoading && backends.isEmpty && !MacExternalAgentsCache.hasLoadedOnce {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(String(localized: "Discovering Local Execution Units…", table: "Chat"))
                            .foregroundStyle(.secondary)
                    }
                    .padding(.vertical, 12)
                } else {
                    LazyVGrid(
                        columns: [GridItem(.adaptive(minimum: 340), spacing: 14, alignment: .top)],
                        spacing: 14
                    ) {
                        ForEach(backends.filter { $0.id != "nola" }) { backend in
                            MacExternalAgentCardView(backend: backend)
                                .transition(.opacity.combined(with: .offset(y: 6)))
                        }
                    }
                    .animation(.spring(response: 0.38, dampingFraction: 0.84), value: backends.map(\.id))
                }
            }
            .padding(MacDesignTokens.Layout.pageGutter)
        }
        .task { await refresh() }
    }

    private func refresh() async {
        guard !isLoading else { return }
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let fetched = try await MacLocalExecutionBackendCatalog.fetch()
            backends = fetched
            MacExternalAgentsCache.backends = fetched
            MacExternalAgentsCache.hasLoadedOnce = true
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

private struct MacExternalAgentCardView: View {
    let backend: MacRemoteExecutionBackend
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false
    @State private var isModelsExpanded = false

    private var accentColor: Color {
        switch backend.id {
        case "codex":
            return colorScheme == .dark
                ? Color(red: 0.176, green: 0.831, blue: 0.749) // #2DD4BF
                : Color(red: 0.05, green: 0.58, blue: 0.53)
        case "claude_code":
            return colorScheme == .dark
                ? Color(red: 0.910, green: 0.545, blue: 0.408) // #E88B68
                : Color(red: 0.79, green: 0.39, blue: 0.26)
        case "antigravity":
            return colorScheme == .dark
                ? Color(red: 0.506, green: 0.549, blue: 0.973) // #818CF8
                : Color(red: 0.31, green: 0.27, blue: 0.90)
        case "opencode":
            return colorScheme == .dark
                ? Color(red: 0.647, green: 0.706, blue: 0.988) // #A5B4FC
                : Color(red: 0.39, green: 0.40, blue: 0.95)
        case "dsh":
            return colorScheme == .dark
                ? Color(red: 0.376, green: 0.647, blue: 0.980) // #60A5FA
                : Color(red: 0.145, green: 0.388, blue: 0.922) // #2563EB
        default: return .teal
        }
    }

    private var activeModel: MacRemoteExecutionBackend.Model? {
        if let defaultID = backend.defaultModelID,
           let match = backend.models.first(where: { $0.id == defaultID }) {
            return match
        }
        return backend.models.first
    }

    private var efforts: [String] {
        activeModel?.reasoningEfforts ?? []
    }

    private var activeEffort: String? {
        backend.defaultReasoningEffort ?? activeModel?.defaultReasoningEffort
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                Text(String(backend.displayName.prefix(1)).uppercased())
                    .font(.system(size: 15, weight: .bold, design: .rounded))
                    .foregroundStyle(backend.isAvailable ? accentColor : .secondary)
                    .frame(width: 38, height: 38)
                    .background(
                        (backend.isAvailable ? accentColor : Color.secondary).opacity(0.12),
                        in: RoundedRectangle(cornerRadius: 11, style: .continuous)
                    )
                    .overlay(
                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                            .stroke((backend.isAvailable ? accentColor : Color.secondary).opacity(0.22), lineWidth: 1)
                    )
                    .scaleEffect(isHovered ? 1.04 : 1.0)

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(verbatim: backend.displayName)
                            .font(.headline)
                        if let version = backend.version, !version.isEmpty {
                            Text(verbatim: "v\(version)")
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(Color.primary.opacity(0.06), in: Capsule())
                        }
                    }
                    if let summary = backend.usageQuota?.summary, !summary.isEmpty {
                        Text(verbatim: summary)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    } else if let diagnostic = backend.diagnostic, !diagnostic.isEmpty {
                        Text(verbatim: diagnostic)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                }
                Spacer()
                MacStatusBadge(
                    title: backend.isAvailable
                        ? String(localized: "Ready")
                        : String(localized: "Not installed"),
                    tint: backend.isAvailable ? .green : .secondary,
                    symbol: backend.isAvailable ? "checkmark.circle.fill" : "minus.circle"
                )
            }

            if let quota = backend.usageQuota, let remaining = quota.remainingPercent {
                let fraction = max(0, min(1, Double(remaining) / 100.0))
                let barTint: Color = remaining <= 15 ? .red : (remaining <= 35 ? .orange : accentColor)
                VStack(alignment: .leading, spacing: 6) {
                    GeometryReader { proxy in
                        ZStack(alignment: .leading) {
                            Capsule()
                                .fill(Color.primary.opacity(0.08))
                            Capsule()
                                .fill(barTint.gradient)
                                .frame(width: max(6, proxy.size.width * fraction))
                                .animation(.spring(response: 0.55, dampingFraction: 0.86), value: fraction)
                        }
                    }
                    .frame(height: 7)

                    HStack {
                        if let used = quota.usedPercent {
                            Text(verbatim: "\(used)% used · \(remaining)% left")
                                .font(.caption.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        if let bal = quota.creditsBalance, !bal.isEmpty, bal != "0" {
                            Text(verbatim: "Credits: \(bal)")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.secondary)
                        }
                    }
                }
            }

            if backend.isAvailable && (activeModel != nil || !efforts.isEmpty || !backend.models.isEmpty) {
                Divider().opacity(0.75)
                HStack(alignment: .center, spacing: 8) {
                    if let activeModelName = activeModel?.displayName ?? backend.defaultModelID, !activeModelName.isEmpty {
                        Text(verbatim: activeModelName)
                            .font(.callout.weight(.medium))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 4)
                            .background(accentColor.opacity(0.12), in: Capsule())
                            .overlay(Capsule().stroke(accentColor.opacity(0.30), lineWidth: 1))
                            .lineLimit(1)
                    }
                    if !efforts.isEmpty {
                        HStack(spacing: 4) {
                            ForEach(efforts, id: \.self) { level in
                                let isActive = activeEffort?.caseInsensitiveCompare(level) == .orderedSame
                                Text(verbatim: level)
                                    .font(.caption.weight(isActive ? .semibold : .regular))
                                    .foregroundStyle(isActive ? accentColor : .primary.opacity(0.75))
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(
                                        isActive ? MacDesignColor.surfaceRaised : Color.clear,
                                        in: Capsule()
                                    )
                            }
                        }
                        .padding(3)
                        .background(Color.primary.opacity(0.07), in: Capsule())
                    }
                    Spacer(minLength: 4)
                    if !backend.models.isEmpty {
                        Button {
                            withAnimation(.spring(response: 0.34, dampingFraction: 0.84)) {
                                isModelsExpanded.toggle()
                            }
                        } label: {
                            HStack(spacing: 5) {
                                Text(verbatim: "\(backend.models.count)")
                                    .font(.caption.weight(.medium).monospacedDigit())
                                Image(systemName: "chevron.right")
                                    .font(.caption.weight(.semibold))
                                    .rotationEffect(.degrees(isModelsExpanded ? 90 : 0))
                            }
                            .foregroundStyle(.primary.opacity(0.8))
                            .padding(.horizontal, 10)
                            .padding(.vertical, 4)
                            .background(Color.primary.opacity(0.08), in: Capsule())
                        }
                        .buttonStyle(.plain)
                    }
                }

                if isModelsExpanded && !backend.models.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(backend.models.prefix(12)) { item in
                            HStack(spacing: 8) {
                                Text(verbatim: item.displayName)
                                    .font(.callout.weight(item.id == backend.defaultModelID ? .semibold : .regular))
                                    .lineLimit(1)
                                Spacer()
                                if !item.reasoningEfforts.isEmpty {
                                    Text(verbatim: item.reasoningEfforts.joined(separator: " · "))
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(1)
                                }
                            }
                            .padding(.horizontal, 10)
                            .padding(.vertical, 6)
                            .background(
                                item.id == backend.defaultModelID
                                    ? accentColor.opacity(0.08)
                                    : Color.primary.opacity(0.035),
                                in: RoundedRectangle(cornerRadius: 8, style: .continuous)
                            )
                        }
                    }
                    .transition(.opacity.combined(with: .move(edge: .top)))
                }
            }
        }
        .padding(16)
        .background(
            LinearGradient(
                colors: [accentColor.opacity(0.055), Color.clear],
                startPoint: .topLeading,
                endPoint: .bottomTrailing
            ),
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .macGlassSurface(
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous),
            strong: false,
            showShadow: isHovered,
            interactive: false
        )
        .offset(y: isHovered ? -1.5 : 0)
        .animation(.spring(response: 0.28, dampingFraction: 0.82), value: isHovered)
        .onHover { hovering in
            isHovered = hovering
        }
    }
}

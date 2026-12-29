// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Hosts source-scoped model libraries with a consistent list/detail workspace.

import AppKit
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
        let generation = reloadGeneration, store = self.store
        coalescedReloadTask = Task { @MainActor [weak self] in
            await Task.yield()
            guard let self, !Task.isCancelled, self.reloadGeneration == generation else { return }
            enum Fetched: Sendable { case success([MacCanonicalModelProfile], MacDefaultChatModelSnapshot), failure(String, MacDefaultChatModelRawSnapshot?) }
            let fetched = await Task.detached(priority: .userInitiated) { () -> Fetched in
                do { return .success(try MacChatModelCatalog.fetchProfiles(application: store.application), try store.snapshot()) }
                catch { return .failure(error.localizedDescription, try? store.rawSnapshot()) }
            }.value
            guard !Task.isCancelled, self.reloadGeneration == generation else { return }
            switch fetched {
            case .failure(let message, let raw):
                self.applyError(message, repairRevision: raw?.revision, canRepair: raw != nil)
            case .success(let profiles, let snapshot):
                let builtCatalog: MacChatModelCatalog
                do { builtCatalog = try MacChatModelCatalog.build(from: profiles, application: store.application) }
                catch { self.applyError(error.localizedDescription, repairRevision: snapshot.revision, canRepair: true); return }
                let candidates = builtCatalog.candidates, valueJSON = snapshot.valueJSON
                let resolved = await Task.detached(priority: .userInitiated) { () -> Result<MacChatModelResolution, Error> in
                    Result { try store.application.resolveChatModel(intent: .inherit, defaultValueJSON: valueJSON, candidates: candidates) }
                }.value
                guard !Task.isCancelled, self.reloadGeneration == generation else { return }
                self.catalog = builtCatalog
                switch resolved {
                case .success(let res):
                    self.snapshot = snapshot; self.resolution = res; self.canRepair = true; self.repairRevision = snapshot.revision; self.error = nil
                case .failure(let err):
                    self.applyError(err.localizedDescription, repairRevision: snapshot.revision, canRepair: true)
                }
            }
        }
    }

    private func applyError(_ message: String, repairRevision: Int64?, canRepair: Bool) {
        self.error = message; self.snapshot = nil; self.resolution = .invalidConfiguration
        if let repairRevision { self.repairRevision = repairRevision }
        self.canRepair = canRepair
    }

    func reload() {
        coalescedReloadTask?.cancel(); coalescedReloadTask = nil; reloadGeneration &+= 1
        do {
            let catalog = try MacChatModelCatalog.load(application: store.application)
            self.catalog = catalog
            let snapshot = try store.snapshot()
            self.resolution = try store.resolve(candidates: catalog.candidates)
            self.snapshot = snapshot; canRepair = true; repairRevision = snapshot.revision; error = nil
        } catch {
            let raw = try? store.rawSnapshot()
            applyError(error.localizedDescription, repairRevision: raw?.revision, canRepair: raw != nil)
        }
    }

    func isDefault(_ profileID: String) -> Bool { snapshot?.selection == .profile(profileID) }

    func canSelect(_ profileID: String) -> Bool {
        canRepair && catalog.candidates.contains { $0.profileID == profileID && $0.allowedForChat && $0.availability == .available }
    }

    func select(_ selection: MacDefaultChatModelSelection) {
        guard canRepair else { return }
        let store = self.store, expectedRevision = snapshot?.revision ?? repairRevision
        selectTask?.cancel()
        selectTask = Task { @MainActor [weak self] in
            guard let self else { return }
            do {
                let profiles = try await Task.detached(priority: .userInitiated) { try MacChatModelCatalog.fetchProfiles(application: store.application) }.value
                guard !Task.isCancelled else { return }
                let currentCatalog = try MacChatModelCatalog.build(from: profiles, application: store.application)
                let candidates = currentCatalog.candidates
                let saved = try await Task.detached(priority: .userInitiated) { try store.set(selection, expectedRevision: expectedRevision, candidates: candidates) }.value
                guard !Task.isCancelled else { return }
                self.catalog = currentCatalog; self.snapshot = saved; self.scheduleReload()
            } catch {
                guard !Task.isCancelled else { return }
                self.error = error.localizedDescription
            }
        }
    }

    var title: String {
        if error != nil { return String(localized: "Could Not Load Default Model", table: "ModelCenter") }
        return switch resolution {
        case .unavailable: String(localized: "Default model unavailable — choose a model", table: "ModelCenter")
        case .invalidConfiguration: String(localized: "Could Not Load Default Model", table: "ModelCenter")
        case .noAutomaticCandidate: String(localized: "Automatic — no available model", table: "ModelCenter")
        case let .resolved(id, origin):
            (origin == .automatic ? String(localized: "Automatic", table: "ModelCenter") + " · " : "")
                + (catalog.entries.first { $0.candidate.profileID == id }?.option.displayName ?? id)
        }
    }
}

struct MacDefaultChatModelButton: View {
    @ObservedObject var preference: MacDefaultChatModelPresentation
    let profileID: String

    var body: some View {
        Button { preference.select(.profile(profileID)) } label: {
            Label(preference.isDefault(profileID)
                  ? String(localized: "Default for chat", table: "ModelCenter")
                  : String(localized: "Set as default chat model", table: "ModelCenter"),
                  systemImage: preference.isDefault(profileID) ? "checkmark.circle.fill" : "checkmark.circle")
        }
        .buttonStyle(MacActionButtonStyle())
        .disabled(preference.isDefault(profileID) || !preference.canSelect(profileID))
        .accessibilityIdentifier("set-default-chat-model-" + profileID)
    }
}

final class MacModelCenterNavigationState: ObservableObject {
    static let shared = MacModelCenterNavigationState()
    enum Tab: String, CaseIterable, Identifiable { case local, api, externalAgents; var id: String { rawValue } }
    enum RemoteAction: Equatable { case api, accounts }

    @Published var selectedTab: Tab = .local
    @Published private(set) var focusedRemoteProfileID: String?
    @Published private(set) var focusRevision = 0
    @Published private(set) var pendingRemoteAction: RemoteAction?
    @Published private(set) var remoteActionRevision = 0

    init(selectedTab: Tab = .local) { self.selectedTab = selectedTab }
    var showsLocalModels: Bool { selectedTab == .local }
    var showsRemoteModels: Bool { selectedTab == .api }

    func showLocalModels() { focusedRemoteProfileID = nil; pendingRemoteAction = nil; selectedTab = .local }
    func showRemoteModels(action: RemoteAction? = nil) {
        focusedRemoteProfileID = nil; pendingRemoteAction = action
        if action != nil { remoteActionRevision &+= 1 }
        selectedTab = .api
    }
    func showRemoteModel(profileID: String) {
        focusedRemoteProfileID = profileID; pendingRemoteAction = nil; focusRevision &+= 1; selectedTab = .api
    }
    func showSelectedModel(remoteProfileID: String?) {
        if let remoteProfileID { showRemoteModel(profileID: remoteProfileID) } else { showLocalModels() }
    }
    func showModelCenter() { selectedTab = .local }
    func showExternalAgents() { focusedRemoteProfileID = nil; pendingRemoteAction = nil; selectedTab = .externalAgents }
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
        remoteHost: any MacRemoteHostManaging, navigationAction: (() -> Void)? = nil,
        navigation: MacModelCenterNavigationState = MacModelCenterNavigationState(),
        localEditing: MacLocalModelEditingState? = nil, preference: MacDefaultChatModelPresentation? = nil
    ) {
        _ = remoteHost
        self.navigationAction = navigationAction
        _preference = StateObject(wrappedValue: preference ?? MacDefaultChatModelPresentation())
        _navigation = StateObject(wrappedValue: navigation)
        _visitedSources = State(initialValue: [navigation.selectedTab])
        _localEditing = StateObject(wrappedValue: localEditing ?? MacLocalModelEditingState())
    }

    var body: some View {
        VStack(spacing: 0) {
            MacPageHeader(LocalizedStringKey(String(localized: "Models", table: "ModelCenter")), symbol: "cpu", navigationAction: navigationAction) {
                Text(String(localized: "Manage local and API models in one place.", table: "ModelCenter"))
            } actions: { diagnostics }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 12) {
                    sourceSegmentedControl; Spacer(minLength: 12)
                    defaultModelControl.frame(maxWidth: 420, alignment: .trailing)
                }
                VStack(alignment: .leading, spacing: 10) { sourceSegmentedControl; defaultModelControl }
            }
            .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
            .padding(.top, MacDesignTokens.Spacing.xs).padding(.bottom, MacDesignTokens.Spacing.md)
            if let error = preference.error {
                HStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(MacDesignColor.danger)
                    Text(error).font(.callout).foregroundStyle(.red)
                    Spacer(minLength: 0)
                    Button(String(localized: "Reload")) { preference.scheduleReload() }
                }
                .padding(.horizontal, 16).padding(.vertical, 12)
                .background(MacDesignColor.danger.opacity(0.08), in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                .overlay { RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1) }
                .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.bottom, MacDesignTokens.Spacing.sm)
            }
            Divider().opacity(0.55)
            ZStack {
                if visitedSources.contains(.local) {
                    tabLayer(.local) { MacLocalModelManagerView(showsHeader: false, downloader: downloader, preference: preference, editingState: localEditing) }
                }
                if visitedSources.contains(.api) {
                    tabLayer(.api) {
                        MacModelConnectionsView(
                            service: MacModelConnectionService(application: preference.store.application),
                            focusedRemoteProfileID: navigation.focusedRemoteProfileID, focusRevision: navigation.focusRevision,
                            pendingAction: navigation.pendingRemoteAction, pendingActionRevision: navigation.remoteActionRevision
                        )
                    }
                }
                if visitedSources.contains(.externalAgents) {
                    tabLayer(.externalAgents) { MacExternalAgentsUsageView() }
                }
            }
            .onChange(of: navigation.selectedTab) { _, source in visitedSources.insert(source) }
        }
        .background(MacDesignColor.canvas).tint(MacDesignColor.brand)
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in preference.scheduleReload() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in preference.scheduleReload() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacLocalModelRuntimeDidChange)) { _ in preference.scheduleReload() }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacPersistentDataDidChange)) { _ in preference.scheduleReload() }
        .onCoreChange([.models, .settings]) { preference.scheduleReload() }
    }

    private func tabLayer<Content: View>(_ tab: MacModelCenterNavigationState.Tab, @ViewBuilder content: () -> Content) -> some View {
        let active = navigation.selectedTab == tab
        return content().opacity(active ? 1 : 0).allowsHitTesting(active).accessibilityHidden(!active).disabled(!active)
    }

    private var sourceSegmentedControl: some View {
        MacSegmentedTabBar(options: [MacModelCenterNavigationState.Tab.local, .api, .externalAgents], selection: $navigation.selectedTab) { tab in
            switch tab {
            case .local: String(localized: "Local Models", table: "ModelCenter")
            case .api: String(localized: "API Models", table: "ModelCenter")
            case .externalAgents: String(localized: "External Agents")
            }
        }.accessibilityIdentifier("model-center-source")
    }

    private var diagnostics: some View {
        Menu { Button(String(localized: "Test Model…", table: "ModelCenter")) { openWindow(id: "model-test") } } label: {
            Label(String(localized: "Diagnostics", table: "ModelCenter"), systemImage: "ellipsis")
        }.menuStyle(MacToolbarMenuStyle(size: 30))
    }

    private var defaultModelControl: some View {
        Menu {
            Button(String(localized: "Automatic", table: "ModelCenter")) { preference.select(.automatic) }
            ForEach([MacChatModelOption.Source.configured, .local], id: \.self) { source in
                Section(source == .local ? String(localized: "This Mac", table: "ModelCenter") : String(localized: "API Models", table: "ModelCenter")) {
                    ForEach(preference.catalog.entries.filter { $0.option.source == source }, id: \.candidate.profileID) { entry in
                        Button { preference.select(.profile(entry.candidate.profileID)) } label: {
                            if preference.isDefault(entry.candidate.profileID) { Label(entry.option.displayName, systemImage: "checkmark") }
                            else { Text(entry.option.displayName) }
                        }.disabled(!preference.canSelect(entry.candidate.profileID))
                    }
                }
            }
        } label: {
            Text(String(localized: "Default chat model", table: "ModelCenter") + " · " + preference.title).font(.callout).lineLimit(1).truncationMode(.middle)
        }
        .menuStyle(MacPillMenuStyle(height: 28))
        .help(String(localized: "Used by conversations that inherit the default. Running requests keep their current model.", table: "ModelCenter"))
        .accessibilityIdentifier("default-chat-model-picker")
        .accessibilityLabel(String(localized: "Default chat model", table: "ModelCenter"))
        .accessibilityValue(preference.title)
    }
}

private struct MacExternalAgentsUsageView: View {
    @State private var catalogStore = MacExecutionBackendCatalogStore.shared

    var body: some View {
        let externalBackends = catalogStore.backends.filter { $0.id != "nola" }
        ScrollView {
            VStack(alignment: .leading, spacing: 16) {
                HStack {
                    Text(String(localized: "External Agents")).font(.title3.weight(.semibold))
                    Spacer()
                    Button { Task { await catalogStore.refresh(forceRefresh: true, withUsage: true) } } label: {
                        HStack(spacing: 6) {
                            if catalogStore.isLoading {
                                ProgressView().controlSize(.small)
                            } else {
                                Image(systemName: "arrow.clockwise")
                            }
                            Text(String(localized: "Refresh External Agents"))
                        }
                    }.disabled(catalogStore.isLoading)
                }
                if let errorMessage = catalogStore.lastError { Text(errorMessage).font(.callout).foregroundStyle(.red) }
                if catalogStore.isLoading && externalBackends.isEmpty {
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.small)
                        Text(String(localized: "Discovering Local Execution Units…", table: "Chat")).foregroundStyle(.secondary)
                    }.padding(.vertical, 12)
                } else {
                    LazyVGrid(columns: [GridItem(.adaptive(minimum: 340), spacing: 14, alignment: .top)], spacing: 14) {
                        ForEach(externalBackends) { MacExternalAgentCardView(backend: $0).transition(.opacity.combined(with: .offset(y: 6))) }
                    }.animation(.spring(response: 0.38, dampingFraction: 0.84), value: externalBackends.map(\.id))
                }
            }.padding(MacDesignTokens.Layout.pageGutter)
        }.task { await catalogStore.refresh(forceRefresh: false, withUsage: true) }
    }
}

private func macExternalAgentLocalized(
    zhHans: String, zhHant: String, en: String, ja: String, ko: String, de: String, es: String, fr: String, ru: String
) -> String {
    let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
    if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return zhHant }
    if lang.hasPrefix("zh") { return zhHans }
    if lang.hasPrefix("ja") { return ja }
    if lang.hasPrefix("ko") { return ko }
    if lang.hasPrefix("de") { return de }
    if lang.hasPrefix("es") { return es }
    if lang.hasPrefix("fr") { return fr }
    if lang.hasPrefix("ru") { return ru }
    return en
}

private struct MacExternalAgentCardView: View {
    let backend: MacRemoteExecutionBackend
    @Environment(\.colorScheme) private var colorScheme
    @State private var isHovered = false
    @State private var isModelsExpanded = false
    @State private var preferredModelID: String?
    @State private var enabledModelIDs: [String]
    @State private var preferredEffort: String?
    @State private var modelSearchText = ""
    @State private var copiedInstallCommand = false

    init(backend: MacRemoteExecutionBackend) {
        self.backend = backend
        _preferredModelID = State(initialValue: MacAssistantPreferences.preferredExternalModelID(for: backend.id))
        _enabledModelIDs = State(initialValue: MacAssistantPreferences.enabledExternalModelIDs(for: backend.id))
        _preferredEffort = State(initialValue: MacAssistantPreferences.preferredExternalReasoningEffort(for: backend.id))
    }

    private var accentColor: Color {
        let dark = colorScheme == .dark
        return switch backend.id {
        case "codex": dark ? Color(red: 0.176, green: 0.831, blue: 0.749) : Color(red: 0.05, green: 0.58, blue: 0.53)
        case "claude_code": dark ? Color(red: 0.910, green: 0.545, blue: 0.408) : Color(red: 0.79, green: 0.39, blue: 0.26)
        case "antigravity": dark ? Color(red: 0.506, green: 0.549, blue: 0.973) : Color(red: 0.31, green: 0.27, blue: 0.90)
        case "opencode": dark ? Color(red: 0.647, green: 0.706, blue: 0.988) : Color(red: 0.39, green: 0.40, blue: 0.95)
        case "dsh": dark ? Color(red: 0.486, green: 0.580, blue: 1.000) : Color(red: 0.302, green: 0.420, blue: 0.996)
        case "cursor_agent": dark ? Color(red: 0.220, green: 0.741, blue: 0.973) : Color(red: 0.008, green: 0.518, blue: 0.780)
        case "kimi_code": dark ? Color(red: 0.133, green: 0.827, blue: 0.933) : Color(red: 0.031, green: 0.569, blue: 0.698)
        case "qwen_code": dark ? Color(red: 0.753, green: 0.518, blue: 0.988) : Color(red: 0.486, green: 0.227, blue: 0.929)
        case "copilot_cli": dark ? Color(red: 0.376, green: 0.647, blue: 0.980) : Color(red: 0.145, green: 0.388, blue: 0.922)
        case "goose": dark ? Color(red: 0.984, green: 0.749, blue: 0.141) : Color(red: 0.851, green: 0.467, blue: 0.024)
        default: .teal
        }
    }

    private var primaryInk: Color { colorScheme == .dark ? Color.white.opacity(0.92) : Color.black.opacity(0.88) }
    private var secondaryInk: Color { colorScheme == .dark ? Color.white.opacity(0.66) : Color.black.opacity(0.58) }

    private var activeModel: MacRemoteExecutionBackend.Model? {
        preferredModelID.flatMap { id in backend.models.first(where: { $0.id == id }) }
            ?? backend.defaultModelID.flatMap { id in backend.models.first(where: { $0.id == id }) }
            ?? backend.models.first
    }
    private var efforts: [String] { activeModel?.reasoningEfforts ?? [] }
    private var activeEffort: String? {
        if let preferredEffort, efforts.contains(where: { $0.caseInsensitiveCompare(preferredEffort) == .orderedSame }) { return preferredEffort }
        return backend.defaultReasoningEffort ?? activeModel?.defaultReasoningEffort
    }
    private var filteredModels: [MacRemoteExecutionBackend.Model] {
        let q = modelSearchText.trimmingCharacters(in: .whitespacesAndNewlines)
        return q.isEmpty ? backend.models : backend.models.filter { $0.displayName.localizedCaseInsensitiveContains(q) || $0.id.localizedCaseInsensitiveContains(q) }
    }

    private func usageSummaryText(used: Int, remaining: Int) -> String {
        String(format: macExternalAgentLocalized(
            zhHans: "已用 %d%% · 剩余 %d%%", zhHant: "已用 %d%% · 剩餘 %d%%", en: "%d%% used · %d%% left",
            ja: "使用済み %d%% · 残り %d%%", ko: "%d%% 사용 · %d%% 남음", de: "%d%% genutzt · %d%% übrig",
            es: "%d%% usado · %d%% restante", fr: "%d%% utilisé · %d%% restant", ru: "Использовано %d%% · Осталось %d%%"
        ), used, remaining)
    }

    private func creditsSummaryText(_ balance: String) -> String {
        String(format: macExternalAgentLocalized(
            zhHans: "额度：%@", zhHant: "額度：%@", en: "Credits: %@", ja: "クレジット: %@", ko: "크레딧: %@",
            de: "Guthaben: %@", es: "Créditos: %@", fr: "Crédits : %@", ru: "Кредиты: %@"
        ), balance)
    }

    private var modelsPillTitle: String {
        "\(macExternalAgentLocalized(zhHans: "模型", zhHant: "模型", en: "Models", ja: "モデル", ko: "모델", de: "Modelle", es: "Modelos", fr: "Modèles", ru: "Модели")) · \(backend.models.count)"
    }
    private var searchPlaceholder: String {
        macExternalAgentLocalized(zhHans: "搜索模型…", zhHant: "搜尋模型…", en: "Search models…", ja: "モデルを検索…", ko: "모델 검색…", de: "Modelle suchen…", es: "Buscar modelos…", fr: "Rechercher des modèles…", ru: "Поиск моделей…")
    }
    private var noMatchingModelsText: String {
        macExternalAgentLocalized(zhHans: "没有匹配的模型", zhHant: "沒有相符的模型", en: "No matching models", ja: "一致するモデルがありません", ko: "일치하는 모델 없음", de: "Keine passenden Modelle", es: "No hay modelos coincidentes", fr: "Aucun modèle correspondant", ru: "Подходящих моделей нет")
    }
    private var copyLabel: String {
        macExternalAgentLocalized(zhHans: "复制", zhHant: "複製", en: "Copy", ja: "コピー", ko: "복사", de: "Kopieren", es: "Copiar", fr: "Copier", ru: "Копировать")
    }
    private var copiedLabel: String {
        macExternalAgentLocalized(zhHans: "已复制", zhHant: "已複製", en: "Copied", ja: "コピー済み", ko: "복사됨", de: "Kopiert", es: "Copiado", fr: "Copié", ru: "Скопировано")
    }

    private func isModelEnabled(_ item: MacRemoteExecutionBackend.Model) -> Bool {
        if !enabledModelIDs.isEmpty { return enabledModelIDs.contains(item.id) }
        return activeModel?.id == item.id
    }

    private func toggleModel(_ item: MacRemoteExecutionBackend.Model) {
        var next = enabledModelIDs
        if next.isEmpty, let initial = activeModel?.id, initial != item.id {
            next.append(initial)
        }
        if let idx = next.firstIndex(of: item.id) {
            next.remove(at: idx)
            enabledModelIDs = next
            MacAssistantPreferences.setEnabledExternalModelIDs(next, for: backend.id)
            if preferredModelID == item.id {
                let fallback = next.first
                preferredModelID = fallback
                MacAssistantPreferences.setPreferredExternalModelID(fallback, for: backend.id)
            }
        } else {
            next.append(item.id)
            enabledModelIDs = next
            preferredModelID = item.id
            MacAssistantPreferences.setEnabledExternalModelIDs(next, for: backend.id)
            MacAssistantPreferences.setPreferredExternalModelID(item.id, for: backend.id)
            if let currentEffort = preferredEffort, !item.reasoningEfforts.isEmpty,
               !item.reasoningEfforts.contains(where: { $0.caseInsensitiveCompare(currentEffort) == .orderedSame }) {
                preferredEffort = nil; MacAssistantPreferences.setPreferredExternalReasoningEffort(nil, for: backend.id)
            }
        }
    }

    private func selectEffort(_ level: String) {
        preferredEffort = level; MacAssistantPreferences.setPreferredExternalReasoningEffort(level, for: backend.id)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .center, spacing: 12) {
                Text(String(backend.displayName.prefix(1)).uppercased())
                    .font(.system(size: 15, weight: .bold, design: .rounded))
                    .foregroundStyle(backend.isAvailable ? accentColor : .secondary).frame(width: 38, height: 38)
                    .background((backend.isAvailable ? accentColor : Color.secondary).opacity(0.12), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 11, style: .continuous).stroke((backend.isAvailable ? accentColor : Color.secondary).opacity(0.22), lineWidth: 1))
                    .scaleEffect(isHovered ? 1.04 : 1.0)
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(verbatim: backend.displayName).font(.headline).lineLimit(1).truncationMode(.tail)
                        if let version = backend.version, !version.isEmpty {
                            Text(verbatim: "v\(version)").font(.caption2.monospaced()).foregroundStyle(.secondary)
                                .lineLimit(1).fixedSize(horizontal: true, vertical: false)
                                .padding(.horizontal, 6).padding(.vertical, 1).background(Color.primary.opacity(0.06), in: Capsule())
                        }
                    }
                    if let summary = backend.usageQuota?.summary, !summary.isEmpty {
                        Text(verbatim: summary).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                    } else if let diagnostic = backend.diagnostic, !diagnostic.isEmpty {
                        Text(verbatim: diagnostic).font(.callout).foregroundStyle(.secondary).lineLimit(2)
                    }
                }
                Spacer(minLength: 8)
                MacStatusBadge(
                    title: backend.isAvailable ? String(localized: "Ready") : String(localized: "Not installed"),
                    tint: backend.isAvailable ? .green : .secondary,
                    symbol: backend.isAvailable ? "checkmark.circle.fill" : "minus.circle"
                ).fixedSize(horizontal: true, vertical: false)
            }

            if let quota = backend.usageQuota, let remaining = quota.remainingPercent {
                let fraction = max(0, min(1, Double(remaining) / 100.0))
                let barTint: Color = remaining <= 15 ? .red : (remaining <= 35 ? .orange : accentColor)
                VStack(alignment: .leading, spacing: 6) {
                    GeometryReader { proxy in
                        ZStack(alignment: .leading) {
                            Capsule().fill(Color.primary.opacity(0.08))
                            Capsule().fill(barTint.gradient).frame(width: max(6, proxy.size.width * fraction))
                                .animation(.spring(response: 0.55, dampingFraction: 0.86), value: fraction)
                        }
                    }.frame(height: 7)
                    HStack(spacing: 8) {
                        if let used = quota.usedPercent {
                            Text(verbatim: usageSummaryText(used: used, remaining: remaining)).font(.caption.monospacedDigit()).foregroundStyle(.secondary).lineLimit(1)
                        }
                        Spacer(minLength: 4)
                        if let bal = quota.creditsBalance, !bal.isEmpty, bal != "0" {
                            Text(verbatim: creditsSummaryText(bal)).font(.caption.weight(.medium)).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                }
            }

            if backend.isAvailable && (activeModel != nil || !efforts.isEmpty || !backend.models.isEmpty) {
                Divider().opacity(0.75)
                VStack(alignment: .leading, spacing: 8) {
                    HStack(alignment: .center, spacing: 8) {
                        if let activeModelName = activeModel?.displayName ?? preferredModelID ?? backend.defaultModelID, !activeModelName.isEmpty {
                            Text(verbatim: activeModelName).font(.callout.weight(.medium)).foregroundStyle(primaryInk).lineLimit(1).truncationMode(.tail)
                                .padding(.horizontal, 10).padding(.vertical, 4)
                                .background(accentColor.opacity(0.12), in: Capsule()).overlay(Capsule().stroke(accentColor.opacity(0.30), lineWidth: 1))
                        }
                        Spacer(minLength: 8)
                        if !backend.models.isEmpty {
                            Button { withAnimation(.spring(response: 0.34, dampingFraction: 0.84)) { isModelsExpanded.toggle() } } label: {
                                HStack(spacing: 5) {
                                    Text(verbatim: modelsPillTitle).font(.caption.weight(.medium).monospacedDigit())
                                    Image(systemName: "chevron.right").font(.caption2.weight(.semibold)).rotationEffect(.degrees(isModelsExpanded ? 90 : 0))
                                }
                                .foregroundStyle(primaryInk).padding(.horizontal, 10).padding(.vertical, 4)
                                .background(Color.primary.opacity(0.08), in: Capsule()).contentShape(Capsule())
                            }.buttonStyle(.plain).fixedSize(horizontal: true, vertical: false)
                        }
                    }
                    if !efforts.isEmpty {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(efforts, id: \.self) { level in
                                    let isActive = activeEffort?.caseInsensitiveCompare(level) == .orderedSame
                                    Button { withAnimation(.easeOut(duration: 0.16)) { selectEffort(level) } } label: {
                                        Text(verbatim: localizedReasoningEffortLabel(level)).font(.caption.weight(isActive ? .semibold : .regular))
                                            .foregroundStyle(isActive ? accentColor : secondaryInk)
                                            .padding(.horizontal, 9).padding(.vertical, 4)
                                            .background(isActive ? accentColor.opacity(0.14) : Color.primary.opacity(0.06), in: Capsule())
                                            .overlay(Capsule().stroke(isActive ? accentColor.opacity(0.45) : Color.clear, lineWidth: 1))
                                            .contentShape(Capsule())
                                    }.buttonStyle(.plain)
                                }
                            }.padding(.vertical, 1)
                        }
                    }
                    if isModelsExpanded && !backend.models.isEmpty {
                        VStack(alignment: .leading, spacing: 8) {
                            if backend.models.count > 10 {
                                HStack(spacing: 6) {
                                    Image(systemName: "magnifyingglass").font(.caption).foregroundStyle(.secondary)
                                    TextField(searchPlaceholder, text: $modelSearchText).textFieldStyle(.plain).font(.callout)
                                    if !modelSearchText.isEmpty {
                                        Button { modelSearchText = "" } label: {
                                            Image(systemName: "xmark.circle.fill").font(.caption).foregroundStyle(secondaryInk)
                                        }.buttonStyle(.plain)
                                    }
                                }
                                .padding(.horizontal, 10).padding(.vertical, 6)
                                .background(Color.primary.opacity(colorScheme == .dark ? 0.08 : 0.05), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            }
                            if filteredModels.isEmpty {
                                Text(verbatim: noMatchingModelsText).font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .center).padding(.vertical, 12)
                            } else {
                                ScrollView(.vertical, showsIndicators: true) {
                                    LazyVStack(alignment: .leading, spacing: 5) {
                                        ForEach(filteredModels) { item in
                                            let isSelected = isModelEnabled(item)
                                            Button { withAnimation(.easeOut(duration: 0.16)) { toggleModel(item) } } label: {
                                                HStack(spacing: 8) {
                                                    Image(systemName: isSelected ? "checkmark.circle.fill" : "circle").font(.caption)
                                                        .foregroundStyle(isSelected ? accentColor : secondaryInk.opacity(0.6))
                                                    Text(verbatim: item.displayName).font(.callout.weight(isSelected ? .semibold : .regular))
                                                        .foregroundStyle(isSelected ? accentColor : primaryInk).lineLimit(1).truncationMode(.tail)
                                                    Spacer(minLength: 6)
                                                    if !item.reasoningEfforts.isEmpty {
                                                        Text(verbatim: item.reasoningEfforts.map(localizedReasoningEffortLabel).joined(separator: " · ")).font(.caption2).foregroundStyle(secondaryInk).lineLimit(1)
                                                    }
                                                }
                                                .padding(.horizontal, 10).padding(.vertical, 6)
                                                .background(isSelected ? accentColor.opacity(0.11) : Color.primary.opacity(0.035), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                                                .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).stroke(isSelected ? accentColor.opacity(0.36) : Color.clear, lineWidth: 1))
                                                .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                                            }.buttonStyle(.plain)
                                        }
                                    }.padding(.trailing, 2)
                                }.frame(maxHeight: 240)
                            }
                        }.transition(.opacity.combined(with: .move(edge: .top)))
                    }
                }
            }

            if !backend.isAvailable, let installCommand = backend.installCommands.first, !installCommand.isEmpty {
                Divider().opacity(0.75)
                HStack(spacing: 8) {
                    Text(verbatim: installCommand).font(.system(.caption, design: .monospaced)).foregroundStyle(primaryInk)
                        .lineLimit(2).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    let copyInstallLabel = copiedInstallCommand ? copiedLabel : copyLabel
                    Button {
                        NSPasteboard.general.clearContents(); NSPasteboard.general.setString(installCommand, forType: .string); copiedInstallCommand = true
                    } label: {
                        Image(systemName: copiedInstallCommand ? "checkmark" : "doc.on.doc")
                            .font(.system(size: 11.5, weight: .semibold))
                            .foregroundStyle(copiedInstallCommand ? .green : primaryInk)
                            .frame(width: 26, height: 26)
                            .background(Color.primary.opacity(0.08), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                            .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                    }
                    .buttonStyle(.plain)
                    .help(copyInstallLabel)
                    .accessibilityLabel(copyInstallLabel)
                    .task(id: copiedInstallCommand) {
                        guard copiedInstallCommand else { return }
                        try? await Task.sleep(for: .seconds(1.8)); copiedInstallCommand = false
                    }
                }
                .padding(.horizontal, 10).padding(.vertical, 7)
                .background(Color.primary.opacity(colorScheme == .dark ? 0.07 : 0.045), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            }
        }
        .padding(16)
        .background(LinearGradient(colors: [accentColor.opacity(0.055), Color.clear], startPoint: .topLeading, endPoint: .bottomTrailing),
                    in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .macGlassSurface(in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous), strong: false, showShadow: isHovered, interactive: false)
        .offset(y: isHovered ? -1.5 : 0)
        .animation(.spring(response: 0.28, dampingFraction: 0.82), value: isHovered)
        .onHover { isHovered = $0 }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            preferredModelID = MacAssistantPreferences.preferredExternalModelID(for: backend.id)
            enabledModelIDs = MacAssistantPreferences.enabledExternalModelIDs(for: backend.id)
            preferredEffort = MacAssistantPreferences.preferredExternalReasoningEffort(for: backend.id)
        }
    }

    private func localizedReasoningEffortLabel(_ raw: String) -> String {
        let normalized = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let key: String
        switch normalized {
        case "automatic", "auto", "default": key = "reasoning.effort.automatic"
        case "none", "off": key = "reasoning.effort.none"
        case "minimal", "min": key = "reasoning.effort.minimal"
        case "low": key = "reasoning.effort.low"
        case "medium", "med": key = "reasoning.effort.medium"
        case "high": key = "reasoning.effort.high"
        case "xhigh", "extra_high", "extra-high", "ultra": key = "reasoning.effort.xhigh"
        case "max", "maximum": key = "reasoning.effort.max"
        default: return raw
        }
        let localized = Bundle.main.localizedString(forKey: key, value: nil, table: "Reasoning")
        return localized == key ? raw : localized
    }
}

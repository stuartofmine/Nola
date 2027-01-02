// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI
import UniformTypeIdentifiers

@MainActor
private enum IOSPersonalIntelligenceCache {
    static var snapshot: [String: AgentCoreJSONValue] = [:]
    static var canonicalMemories: [IOSCanonicalMemoryRecord] = []
    static var contextProfile: ChatMemoryProfile = .empty
}

struct PersonalIntelligenceDashboardView: View {
    var showsCloseButton = false
    var embedded = false
    @Environment(\.dismiss) private var dismiss
    @EnvironmentObject private var container: ServiceContainer
    @State private var snapshot: [String: AgentCoreJSONValue]
    @State private var canonicalMemories: [IOSCanonicalMemoryRecord]
    @State private var contextProfile: ChatMemoryProfile
    @State private var selectedFilter: MemoryFilter = .all
    @State private var visibleMemoryCount = 24
    @State private var showClearConfirmation = false
    @State private var loadError: String?

    init(showsCloseButton: Bool = false, embedded: Bool = false) {
        self.showsCloseButton = showsCloseButton
        self.embedded = embedded
        _snapshot = State(initialValue: IOSPersonalIntelligenceCache.snapshot)
        _canonicalMemories = State(initialValue: IOSPersonalIntelligenceCache.canonicalMemories)
        _contextProfile = State(initialValue: IOSPersonalIntelligenceCache.contextProfile)
    }

    private let accent = DesignTokens.primaryColor
    private let secondaryAccent = DesignTokens.primaryColor

    private func text(_ key: String, _ fallback: String) -> String { piText(key, fallback) }

    private var eventObjects: [[String: AgentCoreJSONValue]] { (snapshot["events"]?.jsonArray ?? []).compactMap(\.jsonObject) }
    private var memories: [[String: AgentCoreJSONValue]] {
        if let active = snapshot.projectedActiveMemories { return active }
        let canonicalObjects: [[String: AgentCoreJSONValue]] = canonicalMemories.map { item in
            let normalizedKind: String = switch item.record.kind.lowercased() {
            case "preference", "procedural", "style", "rule": "procedural"
            case "episode", "episodic", "event", "conversation": "episodic"
            case "procedure", "decision": item.record.kind.lowercased()
            case "fact", "semantic", "identity": "semantic"
            default: "other"
            }
            return [
                "id": .string(item.id), "kind": .string(normalizedKind), "statement": .string(item.record.content),
                "confidence": .number(item.record.confidence), "status": .string("active"),
                "source_event_ids": .array(item.record.provenance.itemIDs.map(AgentCoreJSONValue.string)),
            ]
        }
        var seenIDs = Set(canonicalObjects.compactMap { $0["id"]?.jsonString })
        var merged = canonicalObjects
        for legacy in (snapshot["memories"]?.jsonArray ?? []).compactMap(\.jsonObject) {
            let legacyID = legacy["id"]?.jsonString ?? ""
            if legacyID.isEmpty || seenIDs.insert(legacyID).inserted { merged.append(legacy) }
        }
        return merged
    }
    private var activeMemories: [[String: AgentCoreJSONValue]] { memories.filter { $0["status"]?.jsonString == "active" } }
    private var filteredMemories: [[String: AgentCoreJSONValue]] {
        guard let kind = selectedFilter.kind else { return activeMemories }
        return activeMemories.filter { normalizedKind($0["kind"]?.jsonString) == kind }
    }
    private var strategies: [[String: AgentCoreJSONValue]] { (snapshot["strategies"]?.jsonArray ?? []).compactMap(\.jsonObject) }
    private var sourceNames: [String] { Array(Set(eventObjects.compactMap { $0["source"]?.jsonString })).sorted() }
    private var averageConfidence: Int {
        guard !activeMemories.isEmpty else { return 0 }
        return Int((activeMemories.reduce(0.0) { $0 + ($1["confidence"]?.jsonNumber ?? 0) } / Double(activeMemories.count)) * 100)
    }

    var body: some View {
        NolaPage {
            if let loadError {
                VStack(alignment: .leading, spacing: 8) {
                    Text(loadError).foregroundStyle(DesignTokens.dangerColor).accessibilityIdentifier("intelligence.loadError")
                    Button("common.retry") { reload() }
                }
            }
            if !embedded { intelligenceHeader; hero; capabilitiesGateway }
            memorySection
            if embedded { capabilitiesGateway }
            if !strategies.isEmpty { executionSection }
            howItWorks
            clearSection
        }
        .accessibilityElement(children: .contain).accessibilityIdentifier("screen.intelligence")
        .refreshable { reload() }
        .navigationTitle(embedded ? text("information.memory", "Long-term memory") : (showsCloseButton ? text("personal.intelligence.title", "Personal intelligence") : ""))
        .navigationBarTitleDisplayMode(.inline).toolbarBackground(.hidden, for: .navigationBar)
        .toolbar { if showsCloseButton { ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { dismiss() } } } }
        .onAppear { reload() }
        // A chat can learn something while this page stands beside it.
        .onCoreChange([.memory, .capabilities]) { reload() }
        .confirmationDialog(text("personal.intelligence.clear.confirm.title", "Clear all learned data?"), isPresented: $showClearConfirmation, titleVisibility: .visible) {
            Button(text("common.clear", "Clear"), role: .destructive) {
                if container.applicationRuntime.clearIntelligence() { reload() }
                else { loadError = text("personal.intelligence.clear.failed", "Could not clear learned data. Retry when local storage is ready.") }
            }
        } message: {
            Text(text("personal.intelligence.clear.confirm.message", "Chats stay intact, but observations, memories, and route learning cannot be restored."))
        }
    }

    private var intelligenceHeader: some View {
        HStack(alignment: .center, spacing: DesignTokens.spacing_sm) {
            NolaPageHeader(icon: "brain.head.profile", title: text("personal.intelligence.title", "Personal intelligence"),
                           subtitle: text("personal.intelligence.page.subtitle", "Long-term memory, reusable capabilities, and learning evidence."), tint: accent)
            Spacer(minLength: 0)
            Button(action: reload) {
                Image(systemName: "arrow.clockwise").font(.system(size: 15, weight: .semibold)).frame(width: 38, height: 38)
                    .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous))
            }
            .buttonStyle(NolaPressableStyle()).accessibilityLabel(text("common.refresh", "Refresh"))
        }
    }

    @ViewBuilder
    private var heroMetricCards: some View {
        metricCard(text("personal.intelligence.metric.observed", "Observed"), value: eventObjects.count, icon: "waveform.path.ecg")
        metricCard(text("personal.intelligence.metric.memories", "Memories"), value: activeMemories.count, icon: "brain")
        metricCard(text("personal.intelligence.metric.confidence", "Confidence"), value: averageConfidence, suffix: "%", icon: "checkmark.seal")
    }

    private var hero: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 5) {
                Text(text("personal.intelligence.hero.title", "Your Nola is forming its own understanding")).font(.title3.weight(.bold)).tracking(-0.35)
                Text(text("personal.intelligence.hero.subtitle", "It turns conversations, files, and changing data into durable memory, then adapts from real outcomes."))
                    .font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 9) { heroMetricCards }
                VStack(spacing: 9) { heroMetricCards }
            }
            if !sourceNames.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(text("personal.intelligence.sources.title", "Learning from these sources")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 7) {
                            ForEach(sourceNames, id: \.self) { source in
                                Label(sourceLabel(source), systemImage: sourceIcon(source))
                                    .font(.caption.weight(.medium)).padding(.horizontal, 10).padding(.vertical, 6)
                                    .background(Color.primary.opacity(0.055), in: Capsule())
                            }
                        }
                    }
                }
            }
        }
        .padding(.vertical, DesignTokens.spacing_sm)
    }

    private var capabilitiesGateway: some View {
        NavigationLink { PersonalCapabilitiesLibraryView() } label: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 14) { capabilityGatewayIcon; capabilityGatewayCopy; Spacer(minLength: 8); capabilityGatewaySummary }
                VStack(alignment: .leading, spacing: 13) {
                    HStack(spacing: 12) { capabilityGatewayIcon; capabilityGatewayCopy; Spacer(minLength: 4) }
                    capabilityGatewaySummary
                }
            }
            .padding(16)
            .hubGlass(in: RoundedRectangle(cornerRadius: DesignTokens.radius_xl, style: .continuous), showShadow: true)
        }
        .buttonStyle(NolaPressableStyle()).accessibilityIdentifier("intelligence.capabilities.open")
    }

    private var capabilityGatewayIcon: some View {
        ZStack {
            Image(systemName: "shippingbox.and.arrow.backward")
                .font(.system(size: 17, weight: .semibold))
                .foregroundStyle(.primary)
        }
        .frame(width: 44, height: 44)
        .hubGlass(in: RoundedRectangle(cornerRadius: DesignTokens.radius_md, style: .continuous), showShadow: false)
    }

    private var capabilityGatewayCopy: some View {
        VStack(alignment: .leading, spacing: 4) { Text(piText("personal.capabilities.title", "Capability library")).font(.headline).foregroundStyle(.primary) }.layoutPriority(1)
    }

    private var capabilityGatewaySummary: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(String(format: piText("personal.capabilities.gateway.summary", "%d Skills · %d MCP"),
                        contextProfile.uploadedSkills.filter(\.enabled).count, contextProfile.mcpServers.filter(\.enabled).count))
                .font(.subheadline.monospacedDigit().weight(.semibold)).foregroundStyle(secondaryAccent)
            Text(piText("personal.capabilities.gateway.count", "enabled")).font(.caption2).foregroundStyle(.secondary)
        }
    }

    private func metricCard(_ title: String, value: Int, suffix: String = "", icon: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Image(systemName: icon).font(.caption.weight(.semibold)).foregroundStyle(accent)
            Text("\(value.formatted())\(suffix)").font(.title3.monospacedDigit().weight(.bold)).contentTransition(.numericText())
            Text(title).font(.footnote).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading).padding(12)
    }

    private var memorySection: some View {
        VStack(alignment: .leading, spacing: 13) {
            sectionHeader(text("personal.intelligence.memories.title", "Managed memories"), subtitle: text("personal.intelligence.memories.subtitle", "Only active understanding backed by evidence"))
            IOSBadgeFlowLayout(spacing: 6) { ForEach(MemoryFilter.allCases) { filterButton($0) } }
            if filteredMemories.isEmpty && loadError == nil { emptyMemoryState }
            else {
                ForEach(visibleMemories, id: \.id) { memoryCard($0.record) }
                if filteredMemories.count > visibleMemoryCount {
                    Button(text("personal.intelligence.memories.load_more", "Load more memories")) {
                        visibleMemoryCount = min(visibleMemoryCount + 24, filteredMemories.count)
                    }.frame(minHeight: 44)
                }
            }
        }
    }

    private var visibleMemories: [(id: String, record: [String: AgentCoreJSONValue])] {
        filteredMemories.prefix(visibleMemoryCount).compactMap { r in r["id"]?.jsonString.map { ($0, r) } }
    }

    private func filterButton(_ filter: MemoryFilter) -> some View {
        let selected = selectedFilter == filter
        return Button { visibleMemoryCount = 24; selectedFilter = filter } label: {
            Text(filterTitle(filter)).font(.subheadline.weight(.medium)).foregroundStyle(Color.primary)
                .padding(.horizontal, 9).padding(.vertical, 8).frame(minWidth: 44, minHeight: 44)
                .background { Capsule().fill(selected ? DesignTokens.accentSubtleColor : Color.clear).animation(DesignTokens.disclosureAnimation, value: selected) }
                .overlay(Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
        }
        .buttonStyle(NolaPressableStyle()).accessibilityAddTraits(selected ? .isSelected : []).accessibilityIdentifier("intelligence.filter.\(filter.rawValue)")
    }

    private var emptyMemoryState: some View {
        VStack(spacing: 12) {
            Image(systemName: selectedFilter == .all ? "sparkles" : "line.3.horizontal.decrease.circle").font(.system(size: 24, weight: .medium)).foregroundStyle(accent)
            Text(selectedFilter == .all ? text("personal.intelligence.memories.empty.all", "No durable memories yet") : text("personal.intelligence.memories.empty.category", "Nothing in this category yet")).font(.headline)
            Text(text("personal.intelligence.memories.empty.hint", "Keep using Nola naturally. It organizes what matters without asking you to maintain another library."))
                .font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity).padding(.horizontal, 24).padding(.vertical, 30)
    }

    private func memoryCard(_ memory: [String: AgentCoreJSONValue]) -> some View {
        let rawKind = normalizedKind(memory["kind"]?.jsonString)
        let confidence = min(max(memory["confidence"]?.jsonNumber ?? 0, 0), 1)
        let evidenceCount = memory["source_event_ids"]?.jsonArray?.count ?? 0
        let color = memoryColor(rawKind)
        return VStack(alignment: .leading, spacing: 13) {
            HStack(spacing: 9) {
                Label(memoryKind(rawKind), systemImage: memoryIcon(rawKind))
                    .font(.caption.weight(.semibold)).foregroundStyle(color)
                    .padding(.horizontal, 9).padding(.vertical, 5).background(color.opacity(0.10), in: Capsule())
                Spacer()
                Label(String(format: text("personal.intelligence.evidence.format", "%d evidence"), evidenceCount), systemImage: "link").font(.caption).foregroundStyle(.secondary)
            }
            Text(memory["statement"]?.jsonString ?? "").font(.body).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true).textSelection(.enabled)
            VStack(spacing: 6) {
                HStack {
                    Text(text("personal.intelligence.confidence", "Confidence"))
                    Spacer()
                    Text("\(Int(confidence * 100))%").monospacedDigit().contentTransition(.numericText())
                }.font(.caption).foregroundStyle(.secondary)
                ProgressView(value: confidence).tint(color).scaleEffect(y: 0.65)
            }
        }
        .padding(16)
        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
    }

    private var executionSection: some View {
        VStack(alignment: .leading, spacing: 13) {
            sectionHeader(text("personal.intelligence.routes.title", "Learning how to work better"), subtitle: text("personal.intelligence.routes.subtitle", "Adapting model and route choices from real outcomes"))
            ForEach(Array(strategies.sorted(by: strategySort).prefix(10).enumerated()), id: \.offset) { strategyCard($0.element) }
        }
    }

    private func strategyCard(_ strategy: [String: AgentCoreJSONValue]) -> some View {
        let score = min(max(strategy["score"]?.jsonNumber ?? 0, 0), 1)
        let model = strategy["model"]?.jsonString, route = strategy["route"]?.jsonString ?? "—"
        return HStack(spacing: 14) {
            ZStack {
                Circle().fill(secondaryAccent.opacity(0.10))
                Image(systemName: "point.3.connected.trianglepath.dotted").font(.system(size: 16, weight: .semibold)).foregroundStyle(secondaryAccent)
            }.frame(width: 40, height: 40)
            VStack(alignment: .leading, spacing: 4) {
                Text(model?.isEmpty == false ? model! : route).font(.subheadline.weight(.semibold)).lineLimit(1)
                Text("\(strategy["task_type"]?.jsonString ?? text("personal.intelligence.source.conversations", "Conversations")) · \(Int(strategy["attempts"]?.jsonNumber ?? 0)) \(text("personal.intelligence.outcomes", "outcomes"))").font(.caption).foregroundStyle(.secondary)
            }
            Spacer(minLength: 8)
            VStack(alignment: .trailing, spacing: 3) {
                Text("\(Int(score * 100))").font(.title3.monospacedDigit().weight(.bold)).foregroundStyle(secondaryAccent)
                Text(text("personal.intelligence.fit", "fit")).font(.caption2).foregroundStyle(.secondary)
            }
        }
        .padding(15)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
    }

    private var howItWorks: some View {
        VStack(alignment: .leading, spacing: 14) {
            sectionHeader(text("personal.intelligence.explanation.title", "How understanding forms"), subtitle: text("personal.intelligence.explanation.subtitle", "Not a bookmark folder, and no manual filing"))
            explanationRow("waveform.path", text("personal.intelligence.explanation.observe.title", "Observe change"), text("personal.intelligence.explanation.observe.detail", "Notice meaningful changes across conversations, files, and data sources."))
            explanationRow("link", text("personal.intelligence.explanation.evidence.title", "Keep evidence"), text("personal.intelligence.explanation.evidence.detail", "Every memory keeps its sources and can evolve or be replaced by newer evidence."))
            explanationRow("arrow.triangle.branch", text("personal.intelligence.explanation.outcomes.title", "Learn from outcomes"), text("personal.intelligence.explanation.outcomes.detail", "Success, failure, and correction shape future model and route choices."))
        }.padding(18)
    }

    private func explanationRow(_ icon: String, _ title: String, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: icon).font(.system(size: 14, weight: .semibold)).foregroundStyle(accent)
                .frame(width: 28, height: 28).background(accent.opacity(0.10), in: Circle())
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.subheadline.weight(.semibold))
                Text(detail).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var clearSection: some View {
        Button(role: .destructive) { showClearConfirmation = true } label: {
            Text(text("personal.intelligence.clear.action", "Clear personal intelligence")).font(.footnote.weight(.medium)).frame(maxWidth: .infinity).padding(.vertical, 10)
        }
        .buttonStyle(NolaActionButtonStyle()).foregroundStyle(DesignTokens.dangerColor).disabled(snapshot.isEmpty).opacity(snapshot.isEmpty ? 0.35 : 0.8)
    }

    private func sectionHeader(_ title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.title3.weight(.bold)).tracking(-0.2)
            Text(subtitle).font(.caption).foregroundStyle(.secondary)
        }
    }

    private func filterTitle(_ filter: MemoryFilter) -> String {
        switch filter {
        case .all: text("personal.intelligence.filter.all", "All")
        case .decisions: text("personal.intelligence.memory.decision", "Decision")
        case .procedures: text("personal.intelligence.memory.procedure", "Procedure")
        case .facts: text("personal.intelligence.filter.facts", "Facts")
        case .preferences: text("personal.intelligence.filter.preferences", "Preferences")
        case .episodes: text("personal.intelligence.filter.episodes", "Episodes")
        }
    }

    private func normalizedKind(_ value: String?) -> String {
        switch value { case "preference": "procedural"; case "episode": "episodic"; case "fact": "semantic"; default: value ?? "other" }
    }

    private func memoryKind(_ raw: String?) -> String {
        switch raw {
        case "decision": text("personal.intelligence.memory.decision", "Decision")
        case "procedure": text("personal.intelligence.memory.procedure", "Procedure")
        case "other": text("personal.intelligence.memory.other", "Other")
        case "procedural": text("personal.intelligence.memory.preference", "Preference")
        case "episodic": text("personal.intelligence.memory.episode", "Episode")
        default: text("personal.intelligence.memory.fact", "Fact")
        }
    }

    private func memoryIcon(_ raw: String?) -> String {
        switch raw {
        case "decision": "checkmark.circle"; case "procedure": "list.number"
        case "procedural": "slider.horizontal.3"; case "episodic": "clock.arrow.circlepath"; default: "checkmark.seal"
        }
    }

    private func memoryColor(_ raw: String?) -> Color {
        switch raw { case "procedural": DesignTokens.warningColor; case "episodic": secondaryAccent; default: accent }
    }

    private func sourceLabel(_ source: String) -> String {
        switch source {
        case "conversation": text("personal.intelligence.source.conversations", "Conversations")
        case "health": text("personal.intelligence.source.health", "Health")
        case "attachment": text("personal.intelligence.source.files", "Files")
        default: source.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    private func sourceIcon(_ source: String) -> String {
        switch source {
        case "conversation": "bubble.left.and.bubble.right"; case "health": "heart.text.square"
        case "attachment": "doc.text"; default: "circle.hexagongrid"
        }
    }

    private func strategySort(_ lhs: [String: AgentCoreJSONValue], _ rhs: [String: AgentCoreJSONValue]) -> Bool {
        (lhs["score"]?.jsonNumber ?? 0) > (rhs["score"]?.jsonNumber ?? 0)
    }

    private func reload() {
        let loadedProfile = container.chatMemoryProfileStore.loadProfile()
        contextProfile = loadedProfile; IOSPersonalIntelligenceCache.contextProfile = loadedProfile
        if let updated = container.applicationRuntime.intelligenceSnapshot(), updated["active_memories"]?.jsonArray != nil {
            snapshot = updated; IOSPersonalIntelligenceCache.snapshot = updated; loadError = nil; return
        }
        var loadedCanonical = false
        if let loadedMemories = try? container.applicationRuntime.listMemories().filter({ $0.deletedAtMs == nil }) {
            canonicalMemories = loadedMemories; IOSPersonalIntelligenceCache.canonicalMemories = loadedMemories; loadedCanonical = true
        }
        if let updated = container.applicationRuntime.intelligenceSnapshot() {
            loadError = nil; snapshot = updated; IOSPersonalIntelligenceCache.snapshot = updated
        } else if loadedCanonical { loadError = nil }
        else { loadError = text("personal.intelligence.load.failed", "Could not load learned data. Previous results are retained. Try refreshing.") }
    }
}

enum PersonalCapabilityKind: String, CaseIterable, Identifiable {
    case skills
    case mcp
    case tools
    case plugins

    var id: String { rawValue }

    var title: String {
        switch self {
        case .skills: piText("personal.capabilities.skills", "Skills")
        case .mcp: "MCP"
        case .tools: piText("personal.capabilities.tools", "Tools")
        case .plugins: piText("harness.plugins", "Plugins")
        }
    }
}

enum PersonalCapabilityEditorItem: Identifiable {
    case skill(AppleCanonicalSkillEditor?, UserUploadedContextItem)
    case mcp(IOSCanonicalMCPServer?, UserMCPServer)

    var id: String {
        switch self {
        case .skill(_, let item): return "skill-\(item.id)"
        case .mcp(_, let item): return "mcp-\(item.id)"
        }
    }
}

enum PersonalCapabilityDeleteTarget: Identifiable {
    case skill(AppleCanonicalSkillEditor)
    case mcp(IOSCanonicalMCPServer)

    var id: String {
        switch self {
        case .skill(let snapshot): return "skill-\(snapshot.record.id)"
        case .mcp(let snapshot): return "mcp-\(snapshot.id)"
        }
    }

    /// A built-in Skill can come back.
    func message(_ locale: Locale) -> String {
        switch self {
        case .skill(let snapshot) where snapshot.record.source == .builtIn: snapshot.record.displayTitle + "\n" + AppleSkillWords(locale)("removeBuiltIn")
        case .skill(let snapshot): snapshot.record.displayTitle
        case .mcp(let snapshot): snapshot.displayName
        }
    }
}

struct PersonalCapabilitiesLibraryView: View {
    private let onLibraryReloaded: ((ChatCapabilityLibrarySnapshot) -> Void)?
    var hostSkills: [UserUploadedContextItem] = []
    @EnvironmentObject private var container: ServiceContainer
    private enum ActiveSheet: Identifiable {
        case pairPluginHost
        case pluginManagement(PluginManagementPage)
        case editor(PersonalCapabilityEditorItem)
        case githubSkillInstall

        var id: String {
            switch self {
            case .pairPluginHost: return "pair-plugin-host"
            case .pluginManagement(let page): return "plugin-management-\(page.id)"
            case .editor(let item): return "editor-\(item.id)"
            case .githubSkillInstall: return "github-skill-install"
            }
        }
    }

    @State private var profile = ChatCapabilityLibrarySnapshot.empty
    @State private var libraryLoaded = false
    @State private var libraryReadFailed = false
    @State private var loadGeneration = 0
    @State private var showLoader = false
    @State private var pendingEdits: Set<String> = []
    @State private var openingEditor = false

    init(
        initialKind: PersonalCapabilityKind = .skills,
        onLibraryReloaded: ((ChatCapabilityLibrarySnapshot) -> Void)? = nil,
        hostSkills: [UserUploadedContextItem] = []
    ) {
        _selectedKind = State(initialValue: initialKind)
        self.onLibraryReloaded = onLibraryReloaded
        self.hostSkills = hostSkills
    }

    @State private var selectedKind: PersonalCapabilityKind
    @State private var activeSheet: ActiveSheet?
    @State private var pluginHosts: [ModelInfo] = []
    @State private var newlyPairedPluginHost: (model: ModelInfo, identity: String)?
    @State private var openingPluginHost = false
    @State private var query = ""
    @State private var showSkillImporter = false
    @State private var skillImportTask: Task<Void, Never>?
    @State private var deleteTarget: PersonalCapabilityDeleteTarget?
    @State private var isSaving = false
    @State private var notice: String?
    @State private var errorMessage: String?

    private var isShowingEditor: Bool {
        if case .editor = activeSheet { return true }
        return false
    }

    @Environment(\.locale) private var locale

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                if selectedKind == .plugins { pluginHostList }
                else if selectedKind == .tools { AppleCustomToolsAndToolsetsView() }
                else { localLibraryControls }
            }
            .frame(maxWidth: DesignTokens.pageMaxWidth, alignment: .leading)
            .frame(maxWidth: .infinity).padding(DesignTokens.spacing_lg)
        }
        .id(selectedKind)
        .scrollDismissesKeyboard(.interactively)
        .safeAreaInset(edge: .top, spacing: 0) {
            NolaSlidingTabs(
                items: PersonalCapabilityKind.allCases, selected: selectedKind, title: \.title,
                identifier: { "intelligence.capabilities.kind." + $0.rawValue },
                select: { selectedKind = $0 }
            )
            .frame(maxWidth: DesignTokens.pageMaxWidth)
            .padding(.horizontal, DesignTokens.spacing_lg)
            .padding(.vertical, DesignTokens.spacing_sm)
            .frame(maxWidth: .infinity)
            .background(DesignTokens.backgroundColor)
            .accessibilityElement(children: .contain)
            .accessibilityLabel(piText("personal.capabilities.type", "Capability type"))
            .accessibilityIdentifier("intelligence.capabilities.kind")
        }
        .background(NolaPageBackground()).accessibilityElement(children: .contain).accessibilityIdentifier("intelligence.capabilities.screen")
        .navigationTitle(piText("personal.capabilities.title", "Capability library")).navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if hasEntries && (selectedKind == .skills || selectedKind == .mcp) {
                ToolbarItem(placement: .topBarTrailing) {
                    addCapabilityAction(compact: true)
                }
            }
        }
        .task { await reloadAsync() }
        .task(id: libraryLoaded || libraryReadFailed) {
            guard !libraryLoaded && !libraryReadFailed else { return }
            do { try await Task.sleep(for: .milliseconds(180)) } catch { return }
            showLoader = true
        }
        .overlay(alignment: .bottom) {
            if let notice, !libraryReadFailed {
                Label(notice, systemImage: "checkmark.circle.fill")
                    .font(.subheadline.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                    .padding(.horizontal, 18).padding(.vertical, 12)
                    .background(.regularMaterial, in: Capsule()).padding()
                    .allowsHitTesting(false)
                    .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
        }
        .animation(.easeOut(duration: NolaReplyMotion.handoff), value: notice)
        .task(id: notice) {
            guard notice != nil else { return }
            do { try await Task.sleep(for: .seconds(2)) } catch { return }
            notice = nil
        }
        .refreshable { if selectedKind == .plugins { refreshPluginHosts() } else { await reloadAsync() } }
        .onCoreChange([.capabilities]) { Task { await reloadAsync() } }
        .onChange(of: selectedKind) { _, kind in
            query = ""
            notice = nil
            if kind == .plugins { refreshPluginHosts() }
        }
        .onDisappear { skillImportTask?.cancel(); skillImportTask = nil }
        .fileImporter(isPresented: $showSkillImporter, allowedContentTypes: [.data]) { result in
            skillImportTask?.cancel()
            skillImportTask = Task { @MainActor in
                do {
                    let url = try result.get()
                    let text = try await Task.detached(priority: .userInitiated) { try IOSContextFileImportPolicy.readText(from: url, maximumCharacters: 48_000) }.value
                    guard !Task.isCancelled else { return }
                    try? await Task.sleep(for: .milliseconds(350))
                    guard !Task.isCancelled, !showSkillImporter else { return }
                    errorMessage = nil
                    activeSheet = .editor(.skill(nil, UserUploadedContextItem(name: url.lastPathComponent, content: text)))
                } catch {
                    guard !Task.isCancelled else { return }
                    if !IOSContextFileImportPolicy.isCancellation(error) {
                        try? await Task.sleep(for: .milliseconds(350))
                        guard !Task.isCancelled else { return }
                        errorMessage = error.localizedDescription
                    }
                }
            }
        }
        .sheet(item: $activeSheet, onDismiss: {
            errorMessage = nil
            if selectedKind == .plugins || newlyPairedPluginHost != nil {
                refreshPluginHosts()
                if let paired = newlyPairedPluginHost {
                    newlyPairedPluginHost = nil
                    Task { await openPluginManager(paired.model, justPairedIdentity: paired.identity) }
                }
            }
        }) { sheet in
            switch sheet {
            case .pairPluginHost:
                NavigationStack { WebHostConfigurationView(existingModel: nil) { model, id in ModelSelectionManager.addModel(model); newlyPairedPluginHost = (model, id) } }
            case .pluginManagement(let page):
                IOSSafariBrowser(url: page.url) { activeSheet = nil }.ignoresSafeArea()
            case .editor(let item):
                PersonalCapabilityEditorView(item: item, errorMessage: errorMessage, isSaving: isSaving, connection: connection(of: item),
                                             onReset: resetSkill, onDelete: delete) { saveEditor(item, name: $0, detail: $1, primary: $2) }
            case .githubSkillInstall:
                GitHubSkillInstallSheet(
                    onInstalled: { installed in
                        let displayName = installed.loadName ?? (installed.name.isEmpty ? installed.repo : installed.name)
                        notice = GitHubSkillInstallSheet.installedNotice(displayName)
                        Task { await reloadAsync() }
                    }
                )
            }
        }
        .confirmationDialog(piText("personal.capabilities.delete.title", "Delete this capability?"),
                            isPresented: Binding(get: { deleteTarget != nil }, set: { if !$0 { deleteTarget = nil } }), titleVisibility: .visible) {
            Button(piText("personal.capabilities.delete", "Delete"), role: .destructive) { if let deleteTarget { delete(deleteTarget) } }
        } message: { Text(deleteTarget?.message(locale) ?? "") }
        .alert(selectedKind == .plugins ? piText("harness.plugins", "Plugins") : piText("personal.capabilities.error", "Could not save changes"),
               isPresented: Binding(get: { errorMessage != nil && !isShowingEditor }, set: { if !$0 { errorMessage = nil } })) {
            Button(piText("personal.capabilities.ok", "OK")) { errorMessage = nil }
        } message: { Text(errorMessage ?? "") }
    }

    @MainActor
    private func openPluginManager(_ model: ModelInfo, justPairedIdentity: String? = nil) async {
        guard !openingPluginHost, let address = model.baseURL, let url = URL(string: address),
              let identity = ModelSelectionManager.pairedWebHostIdentity(for: url),
              let token = model.resolvedAPIKey, !token.isEmpty else {
            errorMessage = piText("harness.host", "Choose a desktop Host")
            return
        }
        openingPluginHost = true
        defer { openingPluginHost = false }
        do {
            // The pairing sheet has already verified this origin, token and
            // permission protocol. Reopening a saved Host verifies its identity afresh.
            if justPairedIdentity != identity {
                let settings = try await WebAgentProvider.fetchHostAgentSettings(baseURL: url, token: token,
                    pinnedCertificateSHA256: model.tlsCertificateSHA256, modelsOnly: true, expectedHostID: identity, retry: true)
                guard settings.host_identity?.id == identity else { throw URLError(.userAuthenticationRequired) }
            }
            let target = try await WebAgentProvider.requestWebManagementURL(baseURL: url, token: token, target: "/capabilities?tab=plugins", pinnedCertificateSHA256: model.tlsCertificateSHA256)
            activeSheet = .pluginManagement(PluginManagementPage(url: target))
        } catch { errorMessage = error.localizedDescription }
    }

    @ViewBuilder
    private var pluginHostList: some View {
        if pluginHosts.isEmpty {
            NolaEmptyPage(icon: "puzzlepiece.extension", title: "personal.capabilities.plugins.computer", message: "harness.device_note") {
                Button { activeSheet = .pairPluginHost } label: {
                    Label("hub.pairHostTitle", systemImage: "desktopcomputer")
                }
                .accessibilityIdentifier("intelligence.harness.plugins")
            }
        } else {
            ForEach(pluginHosts) { model in
                Button { Task { await openPluginManager(model) } } label: {
                    HStack {
                        Label(model.baseURL ?? model.name, systemImage: "desktopcomputer")
                            .foregroundStyle(DesignTokens.contentColor)
                        Spacer()
                        Image(systemName: "arrow.up.right").foregroundStyle(DesignTokens.secondaryContentColor)
                    }.frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
                }.disabled(openingPluginHost).accessibilityIdentifier("intelligence.harness.host." + model.id)
            }
            Button { activeSheet = .pairPluginHost } label: {
                Label("harness.pair", systemImage: "plus")
                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading).contentShape(Rectangle())
            }.disabled(openingPluginHost).accessibilityIdentifier("intelligence.harness.plugins")
        }
        if openingPluginHost { ProgressView().accessibilityLabel(Text("model.web_host.checking")) }
    }

    private func refreshPluginHosts() {
        var identities = Set<String>()
        pluginHosts = ModelSelectionManager.getAvailableModels().filter { model in
            guard model.isWebBackend, let raw = model.baseURL, let url = URL(string: raw),
                  let identity = ModelSelectionManager.pairedWebHostIdentity(for: url) else { return false }
            return identities.insert(identity).inserted
        }
    }

    private var hasEntries: Bool {
        switch selectedKind {
        case .skills: return !profile.skills.skills.isEmpty || !hostSkills.isEmpty || profile.skills.removedBuiltIns > 0
        case .mcp: return !profile.mcpServers.isEmpty
        case .tools, .plugins: return false
        }
    }

    @ViewBuilder
    private var localLibraryControls: some View {
        if hasEntries {
            IOSHubSearchField(searchText: $query,
                              prompt: piText("personal.capabilities.search", "Search capabilities"),
                              identifier: "intelligence.capabilities.search")
            if selectedKind == .mcp {
                Text("mcp.mobile.http_execution").font(.subheadline)
                    .foregroundStyle(DesignTokens.contentColor).lineSpacing(2)
            }
        }
        if libraryReadFailed {
            VStack(alignment: .leading, spacing: 8) {
                Text(piText("personal.capabilities.load_failed", "Could not load capabilities. Previous results are retained; reload before editing.")).foregroundStyle(DesignTokens.dangerColor)
                Button { reload() } label: { Text(piText("personal.capabilities.retry", "Retry")).font(.subheadline.weight(.medium)).frame(minHeight: 44).contentShape(Rectangle()) }
                    .accessibilityIdentifier("intelligence.capabilities.retry")
            }
        }
        if hasEntries {
            capabilityGallery.disabled(libraryReadFailed || openingEditor)
        } else if !libraryReadFailed {
            if libraryLoaded {
                let skills = selectedKind == .skills
                NolaEmptyPage(icon: skills ? "doc.text" : "server.rack",
                              title: skills ? "chat.context.skills.empty_title" : "personal.capabilities.mcp.empty",
                              message: skills ? "chat.context.skills.empty" : "mcp.mobile.http_execution") {
                    addCapabilityAction(compact: false)
                }
            } else if showLoader {
                ProgressView().frame(maxWidth: .infinity).padding()
            }
        }
    }

    @ViewBuilder
    private func addCapabilityAction(compact: Bool) -> some View {
        let skill = selectedKind == .skills
        let title: LocalizedStringKey = skill ? "personal.capabilities.add_skill" : "personal.capabilities.add_mcp"
        Group {
            if skill {
                Menu {
                    Button(action: addCapability) { Label("chat.context.skills.create_template", systemImage: "square.and.pencil") }
                        .accessibilityIdentifier("intelligence.capabilities.createSkill")
                    Button { showSkillImporter = true } label: {
                        Label("chat.context.skills.upload_file", systemImage: "square.and.arrow.down")
                    }.accessibilityIdentifier("intelligence.capabilities.importSkill")
                    Button { notice = nil; errorMessage = nil; activeSheet = .githubSkillInstall } label: {
                        Label("personal.capabilities.github.install_button", systemImage: "arrow.down.circle")
                    }.accessibilityIdentifier("intelligence.capabilities.installGitHubSkill")
                } label: {
                    if compact { Image(systemName: "plus") } else { Label(title, systemImage: "plus") }
                }
            } else {
                Button(action: addCapability) {
                    if compact { Image(systemName: "plus") } else { Label(title, systemImage: "plus") }
                }
            }
        }
        .accessibilityLabel(Text(title))
        .accessibilityIdentifier("intelligence.capabilities.add")
        .disabled(!libraryLoaded || libraryReadFailed || openingEditor)
    }

    @ViewBuilder
    private var capabilityGallery: some View {
        let search = query.trimmingCharacters(in: .whitespacesAndNewlines)
        switch selectedKind {
        case .plugins, .tools: EmptyView()
        case .skills:
            let entries = profile.skills.skills.filter { skill in
                search.isEmpty || [skill.displayName, skill.displayTitle, skill.displaySummary, skill.instructionsText]
                    .contains { $0.localizedCaseInsensitiveContains(search) }
            }
            let remote = hostSkills.filter { item in
                search.isEmpty || item.name.localizedCaseInsensitiveContains(search)
                    || item.description.localizedCaseInsensitiveContains(search)
                    || item.content.localizedCaseInsensitiveContains(search)
            }
            if entries.isEmpty && remote.isEmpty { noMatches }
            ForEach(profile.skills.categories) { kind in
                let members = entries.filter { $0.category == kind.id }
                if !members.isEmpty {
                    IOSHubSectionHeader(title: kind.name)
                    NolaSettingsCard {
                        ForEach(members, id: \.id) { skill in
                            if skill.id != members.first?.id { NolaDivider(leading: 46) }
                            PersonalCapabilityRow(
                                title: skill.displayTitle.isEmpty ? piText("personal.capabilities.untitled_skill", "Untitled Skill") : skill.displayTitle,
                                detail: skill.displaySummary.isEmpty ? skillPreview(skill.instructionsText) : skill.displaySummary,
                                icon: "nola-" + kind.icon, enabled: skill.enabled,
                                onToggle: { toggleSkill(skill, enabled: $0) }, onEdit: { openSkill(skill) },
                                onDelete: { prepareSkillDeletion(skill) }, identifier: "intelligence.capabilities.skill.\(skill.id)"
                            )
                            .disabled(pendingEdits.contains(skill.id))
                        }
                    }
                }
            }
            if profile.skills.removedBuiltIns > 0 && search.isEmpty {
                NolaSettingsCard {
                    Button(action: restoreBuiltInSkills) {
                        HStack {
                            Text(AppleSkillWords(locale)("restoreRemoved")).foregroundStyle(DesignTokens.contentColor)
                            Spacer(minLength: 8)
                            Text(profile.skills.removedBuiltIns.formatted()).foregroundStyle(DesignTokens.secondaryContentColor).monospacedDigit()
                        }
                        .padding(.horizontal, 14).frame(minHeight: 48).contentShape(Rectangle())
                    }
                    .buttonStyle(NolaPressableStyle()).accessibilityIdentifier("intelligence.capabilities.restoreRemoved")
                }
            }
            ForEach(remote) { skill in
                DisclosureGroup(skill.name) {
                    GitHubSkillSourceLink(reference: skill.packageReference)
                    Text(skill.description).foregroundStyle(.secondary)
                    Text(skill.content).textSelection(.enabled)
                    Text("chat.more_settings.skills.host_managed").font(.subheadline).foregroundStyle(DesignTokens.contentColor)
                }.disclosureGroupStyle(NolaRowDisclosureStyle())
            }
        case .mcp:
            let entries = profile.mcpServers.filter { item in
                search.isEmpty || item.name.localizedCaseInsensitiveContains(search)
                    || item.description.localizedCaseInsensitiveContains(search)
                    || item.endpoint.localizedCaseInsensitiveContains(search)
            }
            if entries.isEmpty { noMatches }
            else {
                NolaSettingsCard {
                    ForEach(entries) { item in
                        if item.id != entries.first?.id { NolaDivider(leading: 46) }
                        PersonalCapabilityRow(
                            title: item.name.isEmpty ? "MCP" : item.name, detail: item.description.isEmpty ? item.endpoint : item.description,
                            icon: "nola-link", enabled: item.enabled,
                            onToggle: { toggleMCP(item, enabled: $0) }, onEdit: { openMCP(item) },
                            onDelete: { prepareMCPDeletion(item) }, identifier: "intelligence.capabilities.mcp.\(item.id.uuidString)",
                            mcpState: item.enabled ? .some(profile.mcpStates[item.id]) : nil
                        )
                        .disabled(pendingEdits.contains(item.id.uuidString))
                    }
                }
            }
        }
    }

    private var noMatches: some View {
        NolaEmptyPage(icon: "magnifyingglass", title: "personal.capabilities.no_results", message: "personal.capabilities.no_results.detail") {
            Button("chat.history.search.clear") { query = "" }
                .accessibilityIdentifier("intelligence.capabilities.resetSearch")
        }
    }

    private func skillPreview(_ content: String) -> String {
        content.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty && $0 != "---" && !$0.hasPrefix("#") && !$0.lowercased().hasPrefix("name:") && !$0.lowercased().hasPrefix("description:") }
            .prefix(3).joined(separator: " ")
    }

    private func addCapability() {
        guard libraryLoaded, !libraryReadFailed else { return }
        notice = nil
        errorMessage = nil
        switch selectedKind {
        case .plugins, .tools: return
        case .skills:
            activeSheet = .editor(.skill(nil, UserUploadedContextItem(name: "", content: "", enabled: true)))
        case .mcp:
            activeSheet = .editor(.mcp(nil, UserMCPServer(name: "", endpoint: "", enabled: true)))
        }
    }

    private func runStoreAction<T: Sendable>(
        tracksSaving: Bool = false,
        opensEditor: Bool = false,
        pendingID: String? = nil,
        _ work: @escaping @Sendable () throws -> T,
        onSuccess: @escaping @MainActor (T) async -> Void
    ) {
        if let pendingID, !pendingEdits.insert(pendingID).inserted { return }
        if opensEditor {
            guard !openingEditor, activeSheet == nil else { return }
            openingEditor = true
        }
        if tracksSaving { isSaving = true }
        Task { @MainActor in
            defer {
                if tracksSaving { isSaving = false }
                if opensEditor { openingEditor = false }
                if let pendingID { pendingEdits.remove(pendingID) }
            }
            do {
                let result = try await Task.detached(priority: .userInitiated) { try work() }.value
                await onSuccess(result)
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func saveEditor(_ item: PersonalCapabilityEditorItem, name: String, detail: String, primary: String) {
        guard !isSaving else { return }
        switch item {
        case .skill(let expected, let original):
            do {
                let store = try skillStore()
                let value = UserUploadedContextItem(id: original.id, name: name, content: primary, description: detail, enabled: original.enabled)
                runStoreAction(tracksSaving: true, { _ = try store.saveSkill(value, expected: expected) }) { _ in
                    await finishEditing()
                }
            } catch { errorMessage = error.localizedDescription }
        case .mcp(let expected, let original):
            do {
                let store = try mcpStore()
                let value = UserMCPServer(id: original.id, name: name, endpoint: primary, description: detail, enabled: original.enabled)
                runStoreAction(tracksSaving: true, { _ = try store.saveMCP(value, expected: expected) }) { _ in
                    await finishEditing()
                }
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func finishEditing() async {
        await reloadAsync()
        query = ""
        notice = piText("personal.capabilities.saved", "Changes saved")
        activeSheet = nil
    }

    private func skillStore() throws -> any ChatSkillEditingStore {
        guard libraryLoaded, !libraryReadFailed, let store = container.chatMemoryProfileStore as? any ChatSkillEditingStore else {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        return store
    }

    private func mcpStore() throws -> any ChatMCPEditingStore {
        guard libraryLoaded, !libraryReadFailed, let store = container.chatMemoryProfileStore as? any ChatMCPEditingStore else {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        return store
    }

    private func openSkill(_ skill: AppleCanonicalSkill) {
        do {
            let store = try skillStore(), itemID = try skillID(skill)
            runStoreAction(opensEditor: true, {
                let snapshot = try store.loadSkillEditor(id: itemID)
                guard let current = snapshot.record.uploadedContextItem else { throw IOSApplicationRuntimeError.invalidResponse }
                return (snapshot, current)
            }) { snapshot, current in
                errorMessage = nil; activeSheet = .editor(.skill(snapshot, current))
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func skillID(_ skill: AppleCanonicalSkill) throws -> UUID {
        guard let id = UUID(uuidString: skill.id) else { throw IOSApplicationRuntimeError.invalidResponse }
        return id
    }

    private func prepareSkillDeletion(_ skill: AppleCanonicalSkill) {
        do {
            let store = try skillStore(), itemID = try skillID(skill)
            runStoreAction({ try store.loadSkillEditor(id: itemID) }) { deleteTarget = .skill($0) }
        } catch { errorMessage = error.localizedDescription }
    }

    private func restoreBuiltInSkills() {
        do {
            let store = try skillStore()
            runStoreAction({ try store.restoreBuiltInSkills() }) { _ in await reloadAsync() }
        } catch { errorMessage = error.localizedDescription }
    }

    private func resetSkill(_ snapshot: AppleCanonicalSkillEditor) {
        do {
            let store = try skillStore()
            runStoreAction(tracksSaving: true, { try store.resetSkill(expected: snapshot) }) { _ in await finishEditing() }
        } catch { errorMessage = error.localizedDescription }
    }

    private func toggleSkill(_ skill: AppleCanonicalSkill, enabled: Bool) {
        do {
            let store = try skillStore(), itemID = try skillID(skill)
            runStoreAction(pendingID: skill.id, { _ = try store.setSkillEnabled(enabled, expected: store.loadSkillEditor(id: itemID)) }) { _ in
                await reloadAsync()
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func connection(of item: PersonalCapabilityEditorItem) -> MCPConnectionSection? {
        // The state is about the saved server.
        guard case .mcp(.some(let saved), let server) = item, server.enabled, let core = IOSApplicationRuntime.shared else { return nil }
        return MCPConnectionSection(serverID: saved.id, state: profile.mcpStates[server.id], core: core)
    }

    private func openMCP(_ item: UserMCPServer) {
        do {
            let store = try mcpStore(), itemID = item.id
            runStoreAction(opensEditor: true, {
                let snapshot = try store.loadMCPEditor(id: itemID)
                guard let current = snapshot.userMCPServer else { throw IOSApplicationRuntimeError.invalidResponse }
                return (snapshot, current)
            }) { snapshot, current in
                errorMessage = nil; activeSheet = .editor(.mcp(snapshot, current))
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func prepareMCPDeletion(_ item: UserMCPServer) {
        do {
            let store = try mcpStore(), itemID = item.id
            runStoreAction({ try store.loadMCPEditor(id: itemID) }) { deleteTarget = .mcp($0) }
        } catch { errorMessage = error.localizedDescription }
    }

    private func toggleMCP(_ item: UserMCPServer, enabled: Bool) {
        do {
            let store = try mcpStore(), itemID = item.id
            runStoreAction(pendingID: itemID.uuidString, { _ = try store.setMCPEnabled(enabled, expected: store.loadMCPEditor(id: itemID)) }) { _ in
                await reloadAsync()
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func delete(_ target: PersonalCapabilityDeleteTarget) {
        do {
            let work: @Sendable () throws -> Void
            switch target {
            case .skill(let snapshot):
                let store = try skillStore()
                work = { _ = try store.deleteSkill(expected: snapshot) }
            case .mcp(let snapshot):
                let store = try mcpStore()
                work = { _ = try store.deleteMCP(expected: snapshot) }
            }
            runStoreAction(tracksSaving: true, work) { _ in
                await reloadAsync()
                notice = piText("personal.capabilities.saved", "Changes saved")
                activeSheet = nil
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func reload() {
        Task { await reloadAsync() }
    }

    @MainActor
    private func reloadAsync() async {
        loadGeneration &+= 1
        let request = loadGeneration
        do {
            guard let store = container.chatMemoryProfileStore as? any ChatCapabilityLibraryStore else {
                throw IOSApplicationRuntimeError.applicationUnavailable
            }
            let snapshot = try await Task.detached(priority: .userInitiated) {
                try store.loadCapabilityLibrary()
            }.value
            guard !Task.isCancelled, loadGeneration == request else { return }
            profile = snapshot
            onLibraryReloaded?(snapshot)
            libraryLoaded = true
            libraryReadFailed = false
        } catch {
            guard !Task.isCancelled, loadGeneration == request else { return }
            libraryReadFailed = true
            notice = nil
        }
    }
}

/// One row of a white group: what it is, and the switch.
private struct PersonalCapabilityRow: View {
    let title, detail, icon: String
    let enabled: Bool
    let onToggle: (Bool) -> Void
    let onEdit, onDelete: () -> Void
    let identifier: String
    /// Set for a server that is on. It has no state before the first contact.
    var mcpState: AppleMCPServerState??

    var body: some View {
        HStack(spacing: 10) {
            Button(action: onEdit) {
                HStack(alignment: .top, spacing: 12) {
                    Image(icon).renderingMode(.template).resizable().scaledToFit()
                        .frame(width: 20, height: 20).padding(.top, 1).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(title).font(.body)
                        if !detail.isEmpty {
                            Text(detail.replacingOccurrences(of: "\n", with: " "))
                                .font(.subheadline).lineLimit(2).foregroundStyle(DesignTokens.secondaryContentColor)
                        }
                        if let mcpState { MCPStateLabel(state: mcpState) }
                    }
                }
                .foregroundStyle(DesignTokens.contentColor).multilineTextAlignment(.leading)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity, minHeight: 48, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(NolaPressableStyle())
            .accessibilityLabel(Text(title))
            .accessibilityHint(Text("personal.capabilities.edit"))
            .accessibilityIdentifier("\(identifier).edit")
            Toggle(title, isOn: Binding(get: { enabled }, set: onToggle))
                .labelsHidden().accessibilityIdentifier("\(identifier).enabled")
        }
        .padding(.horizontal, 14)
        .contextMenu {
            Button(action: onEdit) { Label("personal.capabilities.edit", systemImage: "square.and.pencil") }
            Button(role: .destructive, action: onDelete) { Label("personal.capabilities.delete", systemImage: "trash") }
        }
        .accessibilityElement(children: .contain).accessibilityIdentifier(identifier)
    }
}

/// One dot and a few words: what the last contact with a server showed.
struct MCPStateLabel: View {
    let state: AppleMCPServerState?
    var isBusy = false

    private var look: (LocalizedStringKey, Color) {
        if isBusy { return ("mcp.state.checking", DesignTokens.secondaryContentColor) }
        switch state?.condition {
        case .available: return ("mcp.state.available", DesignTokens.successColor)
        case .signInNeeded: return ("mcp.state.sign_in", DesignTokens.warningColor)
        case .unavailable: return ("mcp.state.unavailable", DesignTokens.dangerColor)
        case .unknown, nil: return ("mcp.state.unknown", DesignTokens.secondaryContentColor)
        }
    }

    var body: some View {
        HStack(spacing: 6) {
            Circle().fill(look.1).frame(width: 7, height: 7).accessibilityHidden(true)
            Text(look.0)
            if let state, state.condition == .available, state.offers > 0, !isBusy {
                Text(String(format: String(localized: "chat.context.mcp.host.catalog_count"), state.offers))
            }
        }
        .font(.footnote.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
    }
}

/// The connection of a saved server, at the top of its editor.
struct MCPConnectionSection: View {
    private struct Page: Identifiable { let url: URL; var id: URL { url } }
    let serverID: String
    let state: AppleMCPServerState?
    let core: IOSApplicationRuntime
    @StateObject private var contact = AppleMCPContact()
    @State private var page: Page?

    private var isBusy: Bool { contact.isBusy(state) }

    var body: some View {
        Section {
            MCPStateLabel(state: state, isBusy: isBusy)
                .onChange(of: state) { _, now in
                    contact.met(now)
                    if now?.condition == .available { page = nil }
                }
                // Nola stays on the screen behind this page, so it is there when the browser comes back.
                .sheet(item: $page) { page in IOSSafariBrowser(url: page.url) { self.page = nil }.ignoresSafeArea() }
            if let failure = contact.failure { Text(failure).font(.footnote).foregroundStyle(DesignTokens.dangerColor) }
            else if contact.isInBrowser { Text("mcp.finish_sign_in").font(.footnote).foregroundStyle(.secondary) }
            else if state?.condition == .unavailable, let error = state?.error, !isBusy {
                Text(error).font(.footnote).foregroundStyle(.secondary).lineLimit(8).textSelection(.enabled)
            }
            if state?.condition == .signInNeeded {
                Button("mcp.sign_in") { contact.signIn(serverID, core: core) { page = Page(url: $0); return true } }
                    .disabled(isBusy).accessibilityIdentifier("mcp.sign_in")
            }
            Button("mcp.check_again") { contact.check(serverID, state, core: core) }.disabled(isBusy).accessibilityIdentifier("mcp.check")
            if state?.signedIn == true {
                Button("mcp.sign_out", role: .destructive) { contact.signOut(serverID, core: core) }.disabled(isBusy).accessibilityIdentifier("mcp.sign_out")
            }
        }
    }
}

struct PersonalCapabilityEditorView: View {
    private enum Field { case name, detail, primary }
    @Environment(\.dismiss) private var dismiss
    @FocusState private var focusedField: Field?
    let item: PersonalCapabilityEditorItem
    let errorMessage: String?
    let isSaving: Bool
    private let connection: MCPConnectionSection?
    private let onReset: (AppleCanonicalSkillEditor) -> Void
    private let onDelete: (PersonalCapabilityDeleteTarget) -> Void
    let onSave: (String, String, String) -> Void
    @Environment(\.locale) private var locale
    @State private var name: String
    @State private var detail: String
    @State private var primary: String
    @State private var showDiscardConfirmation = false
    @State private var asksToReset = false
    @State private var asksToDelete = false

    /// A new entry has nothing to delete.
    private var saved: PersonalCapabilityDeleteTarget? {
        switch item {
        case .skill(let snapshot, _): snapshot.map(PersonalCapabilityDeleteTarget.skill)
        case .mcp(let snapshot, _): snapshot.map(PersonalCapabilityDeleteTarget.mcp)
        }
    }
    /// Nola names and describes its own Skills. The person changes what they do.
    private var builtIn: AppleCanonicalSkillEditor? {
        if case .skill(let snapshot?, _) = item, snapshot.record.source == .builtIn { return snapshot }
        return nil
    }

    private var isDirty: Bool {
        switch item {
        case .skill(_, let v): name != v.name || detail != v.description || primary != v.content
        case .mcp(_, let v): name != v.name || detail != v.description || primary != v.endpoint
        }
    }
    private var endpointIsValid: Bool { RemoteModelEndpointURL.isValid(primary) }
    private var isSkill: Bool { if case .skill = item { return true }; return false }
    private var isValid: Bool {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        return isSkill ? !primary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty : endpointIsValid
    }

    init(item: PersonalCapabilityEditorItem, errorMessage: String?, isSaving: Bool = false, connection: MCPConnectionSection? = nil,
         onReset: @escaping (AppleCanonicalSkillEditor) -> Void, onDelete: @escaping (PersonalCapabilityDeleteTarget) -> Void,
         onSave: @escaping (String, String, String) -> Void) {
        self.connection = connection; self.onReset = onReset; self.onDelete = onDelete
        self.item = item; self.errorMessage = errorMessage; self.isSaving = isSaving; self.onSave = onSave
        switch item {
        case .skill(_, let v): _name = State(initialValue: v.name); _detail = State(initialValue: v.description); _primary = State(initialValue: v.content)
        case .mcp(_, let v): _name = State(initialValue: v.name); _detail = State(initialValue: v.description); _primary = State(initialValue: v.endpoint)
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                    if let errorMessage { Section { Text(errorMessage).foregroundStyle(DesignTokens.dangerColor) } }
                    connection
                    if let builtIn {
                        Section { Text(builtIn.record.displaySummary).foregroundStyle(DesignTokens.secondaryContentColor) }
                    } else {
                        Section {
                            if case .skill(_, let skill) = item { GitHubSkillSourceLink(reference: skill.packageReference) }
                            TextField(piText("personal.capabilities.name", "Name"), text: $name)
                                .textInputAutocapitalization(.never).autocorrectionDisabled()
                                .submitLabel(.next).onSubmit { focusedField = .detail }
                                .focused($focusedField, equals: .name).accessibilityIdentifier("intelligence.capabilities.editor.name")
                            TextField(piText("personal.capabilities.description", "Description"), text: $detail, axis: .vertical)
                                .focused($focusedField, equals: .detail).accessibilityIdentifier("intelligence.capabilities.editor.description").lineLimit(2...5)
                        }
                    }
                    Section(isSkill ? piText("personal.capabilities.instructions", "Skill instructions") : piText("personal.capabilities.endpoint", "Endpoint")) {
                        if isSkill {
                            TextEditor(text: $primary).focused($focusedField, equals: .primary).accessibilityIdentifier("intelligence.capabilities.editor.instructions")
                                .font(.body).frame(minHeight: 260).scrollContentBackground(.hidden)
                                .accessibilityLabel(Text("personal.capabilities.instructions"))
                                .overlay(alignment: .topLeading) {
                                    if primary.isEmpty {
                                        Text("chat.context.skills.new_skill_description")
                                            .foregroundStyle(DesignTokens.secondaryContentColor)
                                            .padding(.horizontal, 5).padding(.vertical, 8)
                                            .allowsHitTesting(false).accessibilityHidden(true)
                                    }
                                }
                            Text("\(primary.count.formatted()) \(piText("personal.capabilities.characters", "characters"))")
                                .font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, alignment: .trailing)
                        } else {
                            TextField("https://example.com/mcp", text: $primary).focused($focusedField, equals: .primary)
                                .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL).accessibilityIdentifier("intelligence.capabilities.editor.endpoint")
                            if !primary.isEmpty && !endpointIsValid {
                                Text(piText("personal.capabilities.invalid_endpoint", "Enter a valid HTTP or HTTPS endpoint.")).font(.subheadline).foregroundStyle(DesignTokens.dangerColor)
                                    .accessibilityIdentifier("intelligence.capabilities.editor.invalidEndpoint")
                            }
                        }
                    }
                    if let saved {
                        Section {
                            if let builtIn, builtIn.record.edited?.isEmpty == false {
                                Button(AppleSkillWords(locale)("reset")) { focusedField = nil; asksToReset = true }
                                    .accessibilityIdentifier("intelligence.capabilities.editor.reset")
                                    .confirmationDialog(AppleSkillWords(locale)("resetTitle"), isPresented: $asksToReset, titleVisibility: .visible) {
                                        Button(AppleSkillWords(locale)("reset"), role: .destructive) { onReset(builtIn) }
                                    } message: { Text(AppleSkillWords(locale)("resetBody")) }
                            }
                            Button("personal.capabilities.delete", role: .destructive) { focusedField = nil; asksToDelete = true }
                                .accessibilityIdentifier("intelligence.capabilities.editor.delete")
                                .confirmationDialog("personal.capabilities.delete.title", isPresented: $asksToDelete, titleVisibility: .visible) {
                                    Button("personal.capabilities.delete", role: .destructive) { onDelete(saved) }
                                } message: { Text(saved.message(locale)) }
                        }
                    }
                }
                .listRowBackground(DesignTokens.surfaceColor).listRowSeparatorTint(DesignTokens.borderColor)
                .disabled(isSaving)
            }
            .nolaGroupedSurface()
            .navigationTitle(builtIn?.record.displayTitle ?? (isSkill ? piText("personal.capabilities.skill", "Skill") : "MCP")).navigationBarTitleDisplayMode(.inline)
            .interactiveDismissDisabled(isDirty || isSaving)
            .alert(NSLocalizedString("common.discard_changes", value: "Discard Changes?", comment: "Discard changes confirmation"), isPresented: $showDiscardConfirmation) {
                Button(NSLocalizedString("common.discard", value: "Discard", comment: "Discard changes"), role: .destructive) { dismiss() }
                Button(String(localized: "model.setup.keep_editing"), role: .cancel) {}
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(piText("personal.capabilities.cancel", "Cancel")) { focusedField = nil; if isDirty { showDiscardConfirmation = true } else { dismiss() } }
                        .disabled(isSaving)
                        .accessibilityIdentifier("intelligence.capabilities.editor.cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(piText("personal.capabilities.save", "Save")) {
                        onSave(name.trimmingCharacters(in: .whitespacesAndNewlines), detail.trimmingCharacters(in: .whitespacesAndNewlines),
                               isSkill ? primary : primary.trimmingCharacters(in: .whitespacesAndNewlines))
                    }
                    .disabled(!isValid || isSaving).accessibilityIdentifier("intelligence.capabilities.editor.save")
                }
            }
        }
        .accessibilityIdentifier("intelligence.capabilities.editor")
        .presentationDetents(isSkill ? [.large] : [.medium, .large]).presentationDragIndicator(.visible)
    }
}

private func piText(_ key: String, _ fallback: String) -> String { NSLocalizedString(key, value: fallback, comment: "Personal intelligence") }

private enum MemoryFilter: String, CaseIterable, Identifiable {
    case all, facts, preferences, episodes, decisions, procedures
    var id: String { rawValue }
    var kind: String? {
        switch self {
        case .all: nil; case .facts: "semantic"; case .preferences: "procedural"
        case .episodes: "episodic"; case .decisions: "decision"; case .procedures: "procedure"
        }
    }
}

nonisolated extension Dictionary where Key == String, Value == AgentCoreJSONValue {
    var projectedActiveMemories: [[String: AgentCoreJSONValue]]? {
        self["active_memories"]?.jsonArray?.compactMap(\.jsonObject).filter { $0["status"]?.jsonString == "active" }
    }
}

nonisolated extension AgentCoreJSONValue {
    var jsonString: String? { if case .string(let v) = self { v } else { nil } }
    var jsonNumber: Double? { if case .number(let v) = self { v } else { nil } }
    var jsonObject: [String: AgentCoreJSONValue]? { if case .object(let v) = self { v } else { nil } }
    var jsonArray: [AgentCoreJSONValue]? { if case .array(let v) = self { v } else { nil } }
}

private struct PluginManagementPage: Identifiable { let url: URL; let id = UUID() }

private struct GitHubSkillInstallSheet: View {
    let onInstalled: (GitHubSkillInstallResult) -> Void
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @State private var activeHost: WebAgentProvider.ActivePairedHostCredentials?
    @State private var searchQuery = ""
    @State private var searchResults: [GitHubSkillSearchResult] = []
    @State private var hasSearched = false
    @State private var isSearching = false
    @State private var directSource = ""
    @State private var directSkillPath = ""
    @State private var installingTarget: String?
    @State private var installedRepos: Set<String> = []
    @State private var successMessage: String?
    @State private var errorMessage: String?

    static func installedNotice(_ name: String) -> String {
        WebAgentProvider.activePairedHostCredentials() == nil
            ? piText("personal.capabilities.github.installed_badge", "Installed") + " · " + name
            : String(format: piText("personal.capabilities.github.installed_notice", "Installed %@ on Host"), name)
    }
    private var isInstalling: Bool { installingTarget != nil }

    var body: some View {
        NavigationStack {
            Form {
                if let host = activeHost {
                    Section {
                        Label { Text(String(format: piText("personal.capabilities.github.active_host", "Installing on Host: %@"), host.displayName)).font(.subheadline).foregroundStyle(.secondary) }
                        icon: { Image(systemName: "desktopcomputer").foregroundStyle(.secondary) }
                    }
                }
                if let errorMessage, !errorMessage.isEmpty {
                    Section {
                        Label { Text(errorMessage).font(.footnote).foregroundStyle(DesignTokens.dangerColor).textSelection(.enabled) }
                        icon: { Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(DesignTokens.dangerColor) }
                        .accessibilityIdentifier("intelligence.capabilities.github.error")
                    }
                }
                if let successMessage, !successMessage.isEmpty {
                    Section {
                        Label { Text(successMessage).font(.footnote).foregroundStyle(DesignTokens.successColor) }
                        icon: { Image(systemName: "checkmark.circle.fill").foregroundStyle(DesignTokens.successColor) }
                        .accessibilityIdentifier("intelligence.capabilities.github.success")
                    }
                }
                Section(piText("personal.capabilities.github.search_section", "Search GitHub")) {
                    HStack(spacing: 8) {
                        TextField(piText("personal.capabilities.github.search_placeholder", "Search GitHub skills (e.g. code review)"), text: $searchQuery)
                            .textInputAutocapitalization(.never).autocorrectionDisabled().submitLabel(.search)
                            .disabled(isSearching).onSubmit { Task { await performSearch() } }
                            .accessibilityIdentifier("intelligence.capabilities.github.searchField")
                        Button { Task { await performSearch() } } label: {
                            if isSearching { ProgressView() } else { Text(piText("personal.capabilities.github.search_action", "Search")).font(.subheadline.weight(.semibold)) }
                        }
                        .disabled(isSearching || searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("intelligence.capabilities.github.searchButton")
                    }
                    if hasSearched && !isSearching && searchResults.isEmpty {
                        Text(piText("personal.capabilities.github.no_results", "No matching GitHub repositories found.")).font(.subheadline).foregroundStyle(.secondary)
                    }
                    ForEach(searchResults) { item in
                        HStack(alignment: .top, spacing: 12) {
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(spacing: 6) {
                                    Text(item.repo).font(.subheadline.weight(.semibold)).lineLimit(1)
                                    Spacer(minLength: 4)
                                    Label(item.stars.formatted(), systemImage: "star.fill").font(.caption).foregroundStyle(.secondary)
                                }
                                if !item.description.isEmpty { Text(item.description).font(.caption).foregroundStyle(.secondary).lineLimit(3) }
                            }
                            Button { Task { await performInstall(source: item.repo, skillPath: nil, trackingKey: item.repo) } } label: {
                                Group {
                                    if installingTarget == item.repo { ProgressView().controlSize(.small).tint(DesignTokens.choiceSelectedForegroundColor) }
                                    else if installedRepos.contains(item.repo) { Label(piText("personal.capabilities.github.installed_badge", "Installed"), systemImage: "checkmark").font(.caption.weight(.semibold)) }
                                    else { Text(piText("personal.capabilities.github.install_action", "Install")).font(.caption.weight(.semibold)) }
                                }.padding(.horizontal, 12)
                            }
                            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10)).disabled(isInstalling)
                            .accessibilityIdentifier("intelligence.capabilities.github.install.\(item.repo)")
                        }.padding(.vertical, 2)
                    }
                }
                Section(piText("personal.capabilities.github.direct_section", "Direct Install")) {
                    TextField(piText("personal.capabilities.github.source_placeholder", "owner/repo or https://github.com/owner/repo"), text: $directSource)
                        .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL).disabled(isInstalling)
                        .accessibilityIdentifier("intelligence.capabilities.github.sourceField")
                    TextField(piText("personal.capabilities.github.skill_path_placeholder", "Skill path (optional, e.g. skills/audit)"), text: $directSkillPath)
                        .textInputAutocapitalization(.never).autocorrectionDisabled().disabled(isInstalling)
                        .accessibilityIdentifier("intelligence.capabilities.github.skillPathField")
                    Button { Task { await performInstall(source: directSource, skillPath: directSkillPath, trackingKey: "__direct__") } } label: {
                        HStack {
                            Spacer()
                            if installingTarget == "__direct__" { ProgressView() }
                            else { Text(piText("personal.capabilities.github.install_action", "Install")).font(.subheadline.weight(.semibold)) }
                            Spacer()
                        }.frame(minHeight: 36)
                    }
                    .disabled(isInstalling || directSource.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityIdentifier("intelligence.capabilities.github.directInstallButton")
                }
            }
            .nolaGroupedSurface()
            .navigationTitle(piText("personal.capabilities.github.title", "Install Skill from GitHub")).navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(piText("personal.capabilities.github.close", "Done")) { dismiss() }.accessibilityIdentifier("intelligence.capabilities.github.close")
                }
            }
            .onAppear { activeHost = WebAgentProvider.activePairedHostCredentials() }
        }
        .accessibilityIdentifier("intelligence.capabilities.github.sheet").presentationDetents([.large]).presentationDragIndicator(.visible)
    }

    @MainActor
    private func performSearch() async {
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        isSearching = true; errorMessage = nil; defer { isSearching = false }
        do { searchResults = try await WebAgentProvider.searchGitHubSkills(trimmed, runtime: container.applicationRuntime); hasSearched = true }
        catch { errorMessage = error.localizedDescription }
    }

    @MainActor
    private func performInstall(source: String, skillPath: String?, trackingKey: String) async {
        let trimmedSource = source.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSource.isEmpty else { return }
        let trimmedPath = skillPath?.trimmingCharacters(in: .whitespacesAndNewlines)
        installingTarget = trackingKey; errorMessage = nil; successMessage = nil; defer { installingTarget = nil }
        do {
            let installed = try await WebAgentProvider.installGitHubSkill(trimmedSource, skillPath: (trimmedPath?.isEmpty == false) ? trimmedPath : nil, runtime: container.applicationRuntime)
            if !installed.repo.isEmpty { installedRepos.insert(installed.repo) }
            if trackingKey != "__direct__" { installedRepos.insert(trackingKey) }
            let displayName = installed.loadName ?? (installed.name.isEmpty ? installed.repo : installed.name)
            successMessage = Self.installedNotice(displayName)
            onInstalled(installed)
        } catch { errorMessage = error.localizedDescription }
    }
}

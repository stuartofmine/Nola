// SPDX-License-Identifier: Apache-2.0
import SwiftUI
import UniformTypeIdentifiers
import SafariServices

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

    private func text(_ key: String, _ fallback: String) -> String {
        NSLocalizedString(
            key,
            value: fallback,
            comment: "Personal intelligence dashboard"
        )
    }

    private var eventObjects: [[String: AgentCoreJSONValue]] {
        (snapshot["events"]?.jsonArray ?? []).compactMap(\.jsonObject)
    }
    private var memories: [[String: AgentCoreJSONValue]] {
        if let active = snapshot.projectedActiveMemories { return active }
        let canonicalObjects: [[String: AgentCoreJSONValue]] = canonicalMemories.map { item in
            let normalizedKind: String
            switch item.record.kind.lowercased() {
            case "preference", "procedural", "style", "rule":
                normalizedKind = "procedural"
            case "episode", "episodic", "event", "conversation":
                normalizedKind = "episodic"
            case "procedure", "decision":
                normalizedKind = item.record.kind.lowercased()
            case "fact", "semantic", "identity":
                normalizedKind = "semantic"
            default:
                normalizedKind = "other"
            }
            let evidenceIDs = item.record.provenance.itemIDs.map(AgentCoreJSONValue.string)
            return [
                "id": .string(item.id),
                "kind": .string(normalizedKind),
                "statement": .string(item.record.content),
                "confidence": .number(item.record.confidence),
                "status": .string("active"),
                "source_event_ids": .array(evidenceIDs),
            ]
        }
        let legacyObjects = (snapshot["memories"]?.jsonArray ?? []).compactMap(\.jsonObject)
        var seenIDs = Set(canonicalObjects.compactMap { $0["id"]?.jsonString })
        var merged = canonicalObjects
        for legacy in legacyObjects {
            let legacyID = legacy["id"]?.jsonString ?? ""
            if legacyID.isEmpty || seenIDs.insert(legacyID).inserted {
                merged.append(legacy)
            }
        }
        return merged
    }
    private var activeMemories: [[String: AgentCoreJSONValue]] {
        memories.filter { $0["status"]?.jsonString == "active" }
    }
    private var filteredMemories: [[String: AgentCoreJSONValue]] {
        guard let kind = selectedFilter.kind else { return activeMemories }
        return activeMemories.filter { normalizedKind($0["kind"]?.jsonString) == kind }
    }
    private var strategies: [[String: AgentCoreJSONValue]] {
        (snapshot["strategies"]?.jsonArray ?? []).compactMap(\.jsonObject)
    }
    private var sourceNames: [String] {
        Array(Set(eventObjects.compactMap { $0["source"]?.jsonString })).sorted()
    }
    private var averageConfidence: Int {
        guard !activeMemories.isEmpty else { return 0 }
        let total = activeMemories.reduce(0.0) { $0 + ($1["confidence"]?.jsonNumber ?? 0) }
        return Int((total / Double(activeMemories.count)) * 100)
    }

    var body: some View {
        NolaPage {
            if let loadError {
                VStack(alignment: .leading, spacing: 8) {
                    Text(loadError).foregroundStyle(.red)
                        .accessibilityIdentifier("intelligence.loadError")
                    Button("common.retry") { reload() }
                }
            }
            if !embedded {
                intelligenceHeader

                hero

                capabilitiesGateway
            }

            memorySection

            if embedded {
                capabilitiesGateway
            }

            if !strategies.isEmpty {
                executionSection
            }

            howItWorks

            clearSection
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("screen.intelligence")
        .refreshable { reload() }
        .navigationTitle(embedded ? text("information.memory", "Long-term memory") : (showsCloseButton ? text("personal.intelligence.title", "Personal intelligence") : ""))
        .navigationBarTitleDisplayMode(.inline)
        .toolbarBackground(.hidden, for: .navigationBar)
        .toolbar {
            if showsCloseButton {
                ToolbarItem(placement: .cancellationAction) {
                    Button(L10n.close) { dismiss() }
                }
            }
        }
        .onAppear {
            reload()
        }
        .confirmationDialog(
            text("personal.intelligence.clear.confirm.title", "Clear all learned data?"),
            isPresented: $showClearConfirmation,
            titleVisibility: .visible
        ) {
            Button(text("common.clear", "Clear"), role: .destructive) {
                if container.applicationRuntime.clearIntelligence() {
                    reload()
                } else {
                    loadError = text("personal.intelligence.clear.failed", "Could not clear learned data. Retry when local storage is ready.")
                }
            }
        } message: {
            Text(text("personal.intelligence.clear.confirm.message", "Chats stay intact, but observations, memories, and route learning cannot be restored."))
        }
    }

    private var intelligenceHeader: some View {
        HStack(alignment: .center, spacing: DesignTokens.spacing_sm) {
            NolaPageHeader(
                icon: "brain.head.profile",
                title: text("personal.intelligence.title", "Personal intelligence"),
                subtitle: text(
                    "personal.intelligence.page.subtitle",
                    "Long-term memory, reusable capabilities, and learning evidence."
                ),
                tint: accent
            )
            Spacer(minLength: 0)
            Button(action: reload) {
                Image(systemName: "arrow.clockwise")
                    .font(.system(size: 15, weight: .semibold))
                    .frame(width: 38, height: 38)
                    .background(Color.primary.opacity(0.055), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            }
            .buttonStyle(NolaPressableStyle())
            .accessibilityLabel(text("common.refresh", "Refresh"))
        }
    }

    private var hero: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .top, spacing: 14) {
                VStack(alignment: .leading, spacing: 5) {
                    Text(text("personal.intelligence.hero.title", "Your Nola is forming its own understanding"))
                        .font(.title3.weight(.bold))
                        .tracking(-0.35)
                    Text(text("personal.intelligence.hero.subtitle", "It turns conversations, files, and changing data into durable memory, then adapts from real outcomes."))
                        .font(.subheadline)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }

            ViewThatFits(in: .horizontal) {
                HStack(spacing: 9) {
                    metricCard(text("personal.intelligence.metric.observed", "Observed"), value: eventObjects.count, icon: "waveform.path.ecg")
                    metricCard(text("personal.intelligence.metric.memories", "Memories"), value: activeMemories.count, icon: "brain")
                    metricCard(text("personal.intelligence.metric.confidence", "Confidence"), value: averageConfidence, suffix: "%", icon: "checkmark.seal")
                }
                VStack(spacing: 9) {
                    metricCard(text("personal.intelligence.metric.observed", "Observed"), value: eventObjects.count, icon: "waveform.path.ecg")
                    metricCard(text("personal.intelligence.metric.memories", "Memories"), value: activeMemories.count, icon: "brain")
                    metricCard(text("personal.intelligence.metric.confidence", "Confidence"), value: averageConfidence, suffix: "%", icon: "checkmark.seal")
                }
            }

            if !sourceNames.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(text("personal.intelligence.sources.title", "Learning from these sources"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 7) {
                            ForEach(sourceNames, id: \.self) { source in
                                Label(sourceLabel(source), systemImage: sourceIcon(source))
                                    .font(.caption.weight(.medium))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 6)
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
        NavigationLink {
            PersonalCapabilitiesLibraryView()
        } label: {
            ViewThatFits(in: .horizontal) {
                HStack(spacing: 14) {
                    capabilityGatewayIcon
                    capabilityGatewayCopy
                    Spacer(minLength: 8)
                    capabilityGatewaySummary
                }

                VStack(alignment: .leading, spacing: 13) {
                    HStack(spacing: 12) {
                        capabilityGatewayIcon
                        capabilityGatewayCopy
                        Spacer(minLength: 4)
                    }
                    capabilityGatewaySummary
                }
            }
            .padding(16)
            .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
            }
        }
        .buttonStyle(NolaPressableStyle())
        .accessibilityIdentifier("intelligence.capabilities.open")
    }

    private var capabilityGatewayIcon: some View {
        ZStack {
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(secondaryAccent.opacity(0.11))
            Image(systemName: "shippingbox.and.arrow.backward")
                .font(.system(size: 18, weight: .semibold))
                .foregroundStyle(secondaryAccent)
        }
        .frame(width: 46, height: 46)
    }

    private var capabilityGatewayCopy: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(piText("personal.capabilities.title", "Capability library"))
                .font(.headline)
                .foregroundStyle(.primary)

        }
        .layoutPriority(1)
    }

    private var capabilityGatewaySummary: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(
                String(
                    format: piText("personal.capabilities.gateway.summary", "%d Skills · %d MCP"),
                    contextProfile.uploadedSkills.filter(\.enabled).count,
                    contextProfile.mcpServers.filter(\.enabled).count
                )
            )
            .font(.subheadline.monospacedDigit().weight(.semibold))
            .foregroundStyle(secondaryAccent)
            Text(piText("personal.capabilities.gateway.count", "enabled"))
                .font(.caption2)
                .foregroundStyle(.secondary)
        }
    }



    private func metricCard(_ title: String, value: Int, suffix: String = "", icon: String) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Image(systemName: icon)
                .font(.caption.weight(.semibold))
                .foregroundStyle(accent)
            Text("\(value.formatted())\(suffix)")
                .font(.title3.monospacedDigit().weight(.bold))
                .contentTransition(.numericText())
            Text(title)
                .font(.footnote)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)

    }

    private var memorySection: some View {
        VStack(alignment: .leading, spacing: 13) {
            sectionHeader(
                text("personal.intelligence.memories.title", "Managed memories"),
                subtitle: text("personal.intelligence.memories.subtitle", "Only active understanding backed by evidence")
            )

            IOSBadgeFlowLayout(spacing: 6) {
                ForEach(MemoryFilter.allCases) { filter in
                    filterButton(filter)
                }
            }

            if filteredMemories.isEmpty && loadError == nil {
                emptyMemoryState
            } else {
                ForEach(visibleMemories, id: \.id) { item in
                    memoryCard(item.record)
                }
                if filteredMemories.count > visibleMemoryCount {
                    Button(text("personal.intelligence.memories.load_more", "Load more memories")) {
                        visibleMemoryCount = min(visibleMemoryCount + 24, filteredMemories.count)
                    }.frame(minHeight: 44)
                }
            }
        }
    }

    private var visibleMemories: [(id: String, record: [String: AgentCoreJSONValue])] {
        filteredMemories.prefix(visibleMemoryCount).compactMap { record in
            guard let id = record["id"]?.jsonString else { return nil }
            return (id, record)
        }
    }

    private func filterButton(_ filter: MemoryFilter) -> some View {
        let selected = selectedFilter == filter
        return Button {
            visibleMemoryCount = 24
            selectedFilter = filter
        } label: {
            Text(filterTitle(filter))
                .font(.subheadline.weight(.medium))
                .foregroundStyle(Color.primary)
                .padding(.horizontal, 9)
                .padding(.vertical, 8)
                .frame(minWidth: 44, minHeight: 44)
                .background {
                    Capsule()
                        .fill(selected ? DesignTokens.accentSubtleColor : Color.clear)
                        .animation(DesignTokens.disclosureAnimation, value: selected)
                }
                .overlay(Capsule().strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
        }
        .buttonStyle(NolaPressableStyle())
        .accessibilityAddTraits(selected ? .isSelected : [])
        .accessibilityIdentifier("intelligence.filter.\(filter.rawValue)")
    }

    private var emptyMemoryState: some View {
        VStack(spacing: 12) {
            Image(systemName: selectedFilter == .all ? "sparkles" : "line.3.horizontal.decrease.circle")
                .font(.system(size: 24, weight: .medium))
                .foregroundStyle(accent)
            Text(selectedFilter == .all
                 ? text("personal.intelligence.memories.empty.all", "No durable memories yet")
                 : text("personal.intelligence.memories.empty.category", "Nothing in this category yet"))
                .font(.headline)
            Text(text("personal.intelligence.memories.empty.hint", "Keep using Nola naturally. It organizes what matters without asking you to maintain another library."))
                .font(.subheadline)
                .foregroundStyle(.secondary)
                .multilineTextAlignment(.center)
        }
        .frame(maxWidth: .infinity)
        .padding(.horizontal, 24)
        .padding(.vertical, 30)

    }

    private func memoryCard(_ memory: [String: AgentCoreJSONValue]) -> some View {
        let rawKind = normalizedKind(memory["kind"]?.jsonString)
        let confidence = min(max(memory["confidence"]?.jsonNumber ?? 0, 0), 1)
        let evidenceCount = memory["source_event_ids"]?.jsonArray?.count ?? 0
        let color = memoryColor(rawKind)

        return VStack(alignment: .leading, spacing: 13) {
            HStack(spacing: 9) {
                Label(memoryKind(rawKind), systemImage: memoryIcon(rawKind))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(color)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(color.opacity(0.10), in: Capsule())
                Spacer()
                Label(String(format: text("personal.intelligence.evidence.format", "%d evidence"), evidenceCount), systemImage: "link")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            Text(memory["statement"]?.jsonString ?? "")
                .font(.body)
                .foregroundStyle(.primary)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)

            VStack(spacing: 6) {
                HStack {
                    Text(text("personal.intelligence.confidence", "Confidence"))
                    Spacer()
                    Text("\(Int(confidence * 100))%")
                        .monospacedDigit()
                        .contentTransition(.numericText())
                }
                .font(.caption)
                .foregroundStyle(.secondary)
                ProgressView(value: confidence)
                    .tint(color)
                    .scaleEffect(y: 0.65)
            }
        }
        .padding(16)
        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        }
    }

    private var executionSection: some View {
        VStack(alignment: .leading, spacing: 13) {
            sectionHeader(
                text("personal.intelligence.routes.title", "Learning how to work better"),
                subtitle: text("personal.intelligence.routes.subtitle", "Adapting model and route choices from real outcomes")
            )

            ForEach(Array(strategies.sorted(by: strategySort).prefix(10).enumerated()), id: \.offset) { _, strategy in
                strategyCard(strategy)
            }
        }
    }

    private func strategyCard(_ strategy: [String: AgentCoreJSONValue]) -> some View {
        let score = min(max(strategy["score"]?.jsonNumber ?? 0, 0), 1)
        let model = strategy["model"]?.jsonString
        let route = strategy["route"]?.jsonString ?? "—"

        return HStack(spacing: 14) {
            ZStack {
                Circle().fill(secondaryAccent.opacity(0.10))
                Image(systemName: "point.3.connected.trianglepath.dotted")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(secondaryAccent)
            }
            .frame(width: 40, height: 40)

            VStack(alignment: .leading, spacing: 4) {
                Text(model?.isEmpty == false ? model! : route)
                    .font(.subheadline.weight(.semibold))
                    .lineLimit(1)
                Text("\(strategy["task_type"]?.jsonString ?? text("personal.intelligence.source.conversations", "Conversations")) · \(Int(strategy["attempts"]?.jsonNumber ?? 0)) \(text("personal.intelligence.outcomes", "outcomes"))")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            Spacer(minLength: 8)
            VStack(alignment: .trailing, spacing: 3) {
                Text("\(Int(score * 100))")
                    .font(.title3.monospacedDigit().weight(.bold))
                    .foregroundStyle(secondaryAccent)
                Text(text("personal.intelligence.fit", "fit"))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(15)
        .background(Color.primary.opacity(0.04), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        }
    }

    private var howItWorks: some View {
        VStack(alignment: .leading, spacing: 14) {
            sectionHeader(
                text("personal.intelligence.explanation.title", "How understanding forms"),
                subtitle: text("personal.intelligence.explanation.subtitle", "Not a bookmark folder, and no manual filing")
            )
            explanationRow("waveform.path", text("personal.intelligence.explanation.observe.title", "Observe change"), text("personal.intelligence.explanation.observe.detail", "Notice meaningful changes across conversations, files, and data sources."))
            explanationRow("link", text("personal.intelligence.explanation.evidence.title", "Keep evidence"), text("personal.intelligence.explanation.evidence.detail", "Every memory keeps its sources and can evolve or be replaced by newer evidence."))
            explanationRow("arrow.triangle.branch", text("personal.intelligence.explanation.outcomes.title", "Learn from outcomes"), text("personal.intelligence.explanation.outcomes.detail", "Success, failure, and correction shape future model and route choices."))
        }
        .padding(18)

    }

    private func explanationRow(_ icon: String, _ title: String, _ detail: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(systemName: icon)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(accent)
                .frame(width: 28, height: 28)
                .background(accent.opacity(0.10), in: Circle())
            VStack(alignment: .leading, spacing: 2) {
                Text(title).font(.subheadline.weight(.semibold))
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var clearSection: some View {
        Button(role: .destructive) { showClearConfirmation = true } label: {
            Text(text("personal.intelligence.clear.action", "Clear personal intelligence"))
                .font(.footnote.weight(.medium))
                .frame(maxWidth: .infinity)
                .padding(.vertical, 10)
        }
        .buttonStyle(NolaActionButtonStyle())
        .foregroundStyle(.red)
        .disabled(snapshot.isEmpty)
        .opacity(snapshot.isEmpty ? 0.35 : 0.8)
    }

    private func sectionHeader(_ title: String, subtitle: String) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
                .font(.title3.weight(.bold))
                .tracking(-0.2)
            Text(subtitle)
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func filterTitle(_ filter: MemoryFilter) -> String {
        switch filter {
        case .all: return text("personal.intelligence.filter.all", "All")
        case .decisions: return text("personal.intelligence.memory.decision", "Decision")
        case .procedures: return text("personal.intelligence.memory.procedure", "Procedure")
        case .facts: return text("personal.intelligence.filter.facts", "Facts")
        case .preferences: return text("personal.intelligence.filter.preferences", "Preferences")
        case .episodes: return text("personal.intelligence.filter.episodes", "Episodes")
        }
    }

    private func normalizedKind(_ value: String?) -> String {
        switch value {
        case "preference": return "procedural"
        case "episode": return "episodic"
        case "fact": return "semantic"
        default: return value ?? "other"
        }
    }

    private func memoryKind(_ raw: String?) -> String {
        switch raw {
        case "decision": return text("personal.intelligence.memory.decision", "Decision")
        case "procedure": return text("personal.intelligence.memory.procedure", "Procedure")
        case "other": return text("personal.intelligence.memory.other", "Other")
        case "procedural": return text("personal.intelligence.memory.preference", "Preference")
        case "episodic": return text("personal.intelligence.memory.episode", "Episode")
        default: return text("personal.intelligence.memory.fact", "Fact")
        }
    }

    private func memoryIcon(_ raw: String?) -> String {
        switch raw {
        case "decision": return "checkmark.circle"
        case "procedure": return "list.number"
        case "procedural": return "slider.horizontal.3"
        case "episodic": return "clock.arrow.circlepath"
        default: return "checkmark.seal"
        }
    }

    private func memoryColor(_ raw: String?) -> Color {
        switch raw {
        case "procedural": return DesignTokens.warningColor
        case "episodic": return secondaryAccent
        default: return accent
        }
    }

    private func sourceLabel(_ source: String) -> String {
        switch source {
        case "conversation": return text("personal.intelligence.source.conversations", "Conversations")
        case "health": return text("personal.intelligence.source.health", "Health")
        case "attachment": return text("personal.intelligence.source.files", "Files")
        default: return source.replacingOccurrences(of: "_", with: " ").capitalized
        }
    }

    private func sourceIcon(_ source: String) -> String {
        switch source {
        case "conversation": return "bubble.left.and.bubble.right"
        case "health": return "heart.text.square"
        case "attachment": return "doc.text"
        default: return "circle.hexagongrid"
        }
    }

    private func strategySort(_ lhs: [String: AgentCoreJSONValue], _ rhs: [String: AgentCoreJSONValue]) -> Bool {
        (lhs["score"]?.jsonNumber ?? 0) > (rhs["score"]?.jsonNumber ?? 0)
    }

    private func reload() {
        let loadedProfile = container.chatMemoryProfileStore.loadProfile()
        contextProfile = loadedProfile
        IOSPersonalIntelligenceCache.contextProfile = loadedProfile
        if let updated = container.applicationRuntime.intelligenceSnapshot(),
           updated["active_memories"]?.jsonArray != nil {
            snapshot = updated
            IOSPersonalIntelligenceCache.snapshot = updated
            loadError = nil
            return
        }
        var loadedCanonical = false
        do {
            let loadedMemories = try container.applicationRuntime
                .listMemories()
                .filter { $0.deletedAtMs == nil }
            canonicalMemories = loadedMemories
            IOSPersonalIntelligenceCache.canonicalMemories = loadedMemories
            loadedCanonical = true
        } catch {
            // Fall through to check intelligence snapshot as well before reporting error.
        }
        if let updated = container.applicationRuntime.intelligenceSnapshot() {
            loadError = nil
            // Facts can change wrapping and section heights. Interpolating the
            // entire snapshot makes glyphs travel between unrelated line layouts.
            snapshot = updated
            IOSPersonalIntelligenceCache.snapshot = updated
        } else if loadedCanonical {
            loadError = nil
        } else {
            loadError = text("personal.intelligence.load.failed", "Could not load learned data. Previous results are retained. Try refreshing.")
        }
    }
}

private enum PersonalCapabilityKind: String, CaseIterable, Identifiable {
    case skills
    case mcp
    case tools
    case plugins

    var id: String { rawValue }
}

enum PersonalCapabilityEditorItem: Identifiable {
    case skill(Int?, UserUploadedContextItem)
    case mcp(Int?, UserMCPServer)

    var id: String {
        switch self {
        case .skill(let index, let item): return "skill-\(index.map(String.init) ?? "new")-\(item.id)"
        case .mcp(let index, let item): return "mcp-\(index.map(String.init) ?? "new")-\(item.id)"
        }
    }
}

private enum PersonalCapabilityDeleteTarget: Identifiable {
    case skill(AppleCanonicalSkillEditor, String)
    case mcp(IOSCanonicalMCPServer, String)

    var id: String {
        switch self {
        case .skill(let snapshot, _): return "skill-\(snapshot.record.id)"
        case .mcp(let snapshot, _): return "mcp-\(snapshot.id)"
        }
    }

    var name: String {
        switch self {
        case .skill(_, let name), .mcp(_, let name): return name
        }
    }
}

struct PersonalCapabilitiesLibraryView: View {
    var hostSkills: [UserUploadedContextItem] = []
    var onUseSkill: ((String) -> Void)? = nil
    @Environment(\.horizontalSizeClass) private var horizontalSizeClass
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

    @MainActor
    private static var cachedProfile: ChatCapabilityLibrarySnapshot?

    @State private var profile: ChatCapabilityLibrarySnapshot
    @State private var libraryLoaded: Bool
    @State private var libraryReadFailed = false

    init(
        hostSkills: [UserUploadedContextItem] = [],
        onUseSkill: ((String) -> Void)? = nil
    ) {
        self.hostSkills = hostSkills
        self.onUseSkill = onUseSkill
        let cached = Self.cachedProfile
        _profile = State(initialValue: cached ?? .empty)
        _libraryLoaded = State(initialValue: cached != nil)
    }

    private var hasLoadedCapabilityData: Bool {
        libraryLoaded || !profile.uploadedSkills.isEmpty || !profile.mcpServers.isEmpty
    }
    @State private var selectedKind: PersonalCapabilityKind = .skills
    @State private var activeSheet: ActiveSheet?
    @State private var pluginHosts: [ModelInfo] = []
    @State private var newlyPairedPluginHost: (model: ModelInfo, identity: String)?
    @State private var openingPluginHost = false
    @State private var query = ""
    @State private var skillEditorSnapshot: AppleCanonicalSkillEditor?
    @State private var mcpEditorSnapshot: IOSCanonicalMCPServer?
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

    private let columns = [GridItem(.adaptive(minimum: 250), spacing: 12)]

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: 16) {
                Picker(piText("personal.capabilities.type", "Capability type"), selection: $selectedKind) {
                    Text(piText("personal.capabilities.skills", "Skills"))
                        .tag(PersonalCapabilityKind.skills)
                    Text(verbatim: "MCP")
                        .tag(PersonalCapabilityKind.mcp)
                    Text(piText("personal.capabilities.tools", "Tools"))
                        .tag(PersonalCapabilityKind.tools)
                    Text(piText("harness.plugins", "Plugins")).tag(PersonalCapabilityKind.plugins)
                }
                .pickerStyle(.segmented)
                .accessibilityIdentifier("intelligence.capabilities.kind")

                if selectedKind == .plugins {
                    pluginHostList
                } else if selectedKind == .tools {
                    AppleCustomToolsAndToolsetsView()
                } else {
                    localLibraryControls
                }

                if selectedKind == .skills {
                    Button {
                        showSkillImporter = true
                    } label: {
                        Label(piText("chat.context.skills.upload_file", "Import Skill file"), systemImage: "square.and.arrow.down")
                            .font(.subheadline.weight(.medium))
                            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .accessibilityIdentifier("intelligence.capabilities.importSkill")
                    .disabled(!hasLoadedCapabilityData || libraryReadFailed)

                    Button {
                        notice = nil
                        errorMessage = nil
                        activeSheet = .githubSkillInstall
                    } label: {
                        Label(
                            piText("personal.capabilities.github.install_button", "Install from GitHub"),
                            systemImage: "arrow.down.circle"
                        )
                        .font(.subheadline.weight(.medium))
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .accessibilityIdentifier("intelligence.capabilities.installGitHubSkill")

                    if let onUseSkill {
                        ForEach(profile.uploadedSkills.filter(\.enabled)) { skill in
                            Button { onUseSkill(skill.name) } label: {
                                Text(skill.name)
                                    .font(.subheadline.weight(.medium))
                                    .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                    .contentShape(Rectangle())
                            }
                        }
                    }
                    ForEach(hostSkills) { skill in
                        DisclosureGroup(skill.name) {
                            GitHubSkillSourceLink(reference: skill.packageReference)
                            Text(skill.description)
                                .foregroundStyle(.secondary)
                            Text(skill.content)
                                .textSelection(.enabled)
                            Text(piText("chat.more_settings.skills.host_managed", "Provided by the host; manage it in the Mac skill library."))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                            if let onUseSkill, skill.enabled {
                                Button { onUseSkill(skill.name) } label: {
                                    Text(skill.name)
                                        .font(.subheadline.weight(.medium))
                                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                        .contentShape(Rectangle())
                                }
                            }
                        }
                        .disclosureGroupStyle(NolaRowDisclosureStyle())
                    }
                }
            }
            .frame(maxWidth: 860, alignment: .leading)
            .frame(maxWidth: .infinity)
            .padding(.horizontal, 18)
            .padding(.vertical, 16)
        }
        .background(NolaPageBackground())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("intelligence.capabilities.screen")
        .navigationTitle(piText("personal.capabilities.title", "Capability library"))
        .navigationBarTitleDisplayMode(.inline)
        .task { await reloadAsync() }
        .refreshable { if selectedKind == .plugins { refreshPluginHosts() } else { await reloadAsync() } }
        .onChange(of: selectedKind) { _, kind in
            query = ""
            if kind == .plugins { refreshPluginHosts() }
        }
        .onDisappear {
            skillImportTask?.cancel()
            skillImportTask = nil
        }
        .fileImporter(isPresented: $showSkillImporter, allowedContentTypes: [.data]) { result in
            skillImportTask?.cancel()
            skillImportTask = Task { @MainActor in
                do {
                    let url = try result.get()
                    let text = try await Task.detached(priority: .userInitiated) {
                        try IOSContextFileImportPolicy.readText(from: url, maximumCharacters: 48_000)
                    }.value
                    guard !Task.isCancelled else { return }
                    // Allow UIDocumentPickerViewController dismissal to settle
                    // before presenting the editor sheet.
                    try? await Task.sleep(for: .milliseconds(350))
                    guard !Task.isCancelled, !showSkillImporter else { return }
                    errorMessage = nil
                    skillEditorSnapshot = nil
                    mcpEditorSnapshot = nil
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
            skillEditorSnapshot = nil
            mcpEditorSnapshot = nil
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
                NavigationStack {
                    WebHostConfigurationView(existingModel: nil) { model, verifiedIdentity in
                        ModelSelectionManager.addModel(model)
                        newlyPairedPluginHost = (model, verifiedIdentity)
                    }
                }
            case .pluginManagement(let page):
                PluginManagementBrowser(url: page.url) { activeSheet = nil }
                    .ignoresSafeArea()
            case .editor(let item):
                PersonalCapabilityEditorView(item: item, errorMessage: errorMessage, isSaving: isSaving) { name, detail, primary in
                    saveEditor(item, name: name, detail: detail, primary: primary)
                }
            case .githubSkillInstall:
                GitHubSkillInstallSheet(
                    onInstalled: { installed in
                        let displayName = installed.loadName ?? (installed.name.isEmpty ? installed.repo : installed.name)
                        notice = String(
                            format: piText("personal.capabilities.github.installed_notice", "Installed %@ on Host"),
                            displayName
                        )
                        Task { await reloadAsync() }
                    },
                    onConnectHost: {
                        activeSheet = .pairPluginHost
                    }
                )
            }
        }
        .confirmationDialog(
            piText("personal.capabilities.delete.title", "Delete this capability?"),
            isPresented: Binding(
                get: { deleteTarget != nil },
                set: { if !$0 { deleteTarget = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button(piText("personal.capabilities.delete", "Delete"), role: .destructive) {
                deletePendingCapability()
            }
        } message: {
            Text(deleteTarget?.name ?? "")
        }
        .alert(
            selectedKind == .plugins ? piText("harness.plugins", "Plugins") : piText("personal.capabilities.error", "Could not save changes"),
            isPresented: Binding(
                get: { errorMessage != nil && !isShowingEditor },
                set: { if !$0 { errorMessage = nil } }
            )
        ) {
            Button(piText("personal.capabilities.ok", "OK")) { errorMessage = nil }
        } message: {
            Text(errorMessage ?? "")
        }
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
                    pinnedCertificateSHA256: model.tlsCertificateSHA256, modelsOnly: true)
                guard settings.host_identity?.id == identity else { throw URLError(.userAuthenticationRequired) }
            }
            let target = try await WebAgentProvider.requestWebManagementURL(baseURL: url, token: token, target: "/capabilities?tab=plugins", pinnedCertificateSHA256: model.tlsCertificateSHA256)
            activeSheet = .pluginManagement(PluginManagementPage(url: target))
        } catch { errorMessage = error.localizedDescription }
    }

    @ViewBuilder
    private var pluginHostList: some View {
        if pluginHosts.isEmpty {
            Text(piText("harness.device_note", "Connect the computer that runs your plugins to use them here."))
                .font(.subheadline)
                .foregroundStyle(.secondary)
        } else {
            ForEach(pluginHosts) { model in
                Button {
                    Task { await openPluginManager(model) }
                } label: {
                    Label(model.baseURL ?? model.name, systemImage: "desktopcomputer")
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .disabled(openingPluginHost)
                .accessibilityIdentifier("intelligence.harness.host." + model.id)
            }
        }
        Button {
            activeSheet = .pairPluginHost
        } label: {
            Label(pluginHosts.isEmpty ? piText("harness.connect", "Connect desktop Host") : piText("harness.pair", "Connect desktop Host"), systemImage: "plus")
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
        }
        .disabled(openingPluginHost)
        .accessibilityIdentifier("intelligence.harness.plugins")
        if openingPluginHost {
            ProgressView().accessibilityLabel(Text("model.web_host.checking"))
        }
    }

    private func refreshPluginHosts() {
        var identities = Set<String>()
        pluginHosts = ModelSelectionManager.getAvailableModels().filter { model in
            guard model.isWebBackend, let raw = model.baseURL, let url = URL(string: raw),
                  let identity = ModelSelectionManager.pairedWebHostIdentity(for: url) else { return false }
            return identities.insert(identity).inserted
        }
    }

    @ViewBuilder
    private var localLibraryControls: some View {
        VStack(alignment: .leading, spacing: 5) {
            Group {
                if selectedKind == .mcp { Text("mcp.mobile.http_execution") }
                else { Text(piText("personal.capabilities.subtitle", "Reusable workflows and connected tools available across conversations.")) }
            }
                .font(.subheadline)
                .foregroundStyle(.secondary)
        }
        if horizontalSizeClass == .compact {
            VStack(spacing: 10) {
                capabilitySearchField
                addCapabilityButton
            }
        } else {
            HStack(spacing: 10) {
                capabilitySearchField
                addCapabilityButton
            }
        }

        if let notice {
            Label(notice, systemImage: "checkmark.circle.fill")
                .font(.caption)
                .foregroundStyle(.green)
                .transition(.opacity)
        }

        if libraryReadFailed {
            VStack(alignment: .leading, spacing: 8) {
                Text(piText("personal.capabilities.load_failed", "Could not load capabilities. Previous results are retained; reload before editing."))
                    .foregroundStyle(.red)
                Button { reload() } label: {
                    Text(piText("personal.capabilities.retry", "Retry"))
                        .font(.subheadline.weight(.medium))
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .accessibilityIdentifier("intelligence.capabilities.retry")
            }
        }
        if hasLoadedCapabilityData {
            capabilityGallery
                .disabled(libraryReadFailed)
        } else if !libraryReadFailed {
            ProgressView()
        }
    }

    private var capabilitySearchField: some View {
        TextField(piText("personal.capabilities.search", "Search capabilities"), text: $query)
            .nolaInputFieldSurface()
            .frame(maxWidth: .infinity)
            .accessibilityIdentifier("intelligence.capabilities.search")
    }

    private var addCapabilityButton: some View {
        Button {
            addCapability()
        } label: {
            Label(
                selectedKind == .skills
                    ? piText("personal.capabilities.add_skill", "Add Skill")
                    : piText("personal.capabilities.add_mcp", "Add MCP"),
                systemImage: "plus"
            )
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 16)
            .frame(maxWidth: .infinity, minHeight: 44)
            .contentShape(Rectangle())
        }
        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
        .frame(maxWidth: horizontalSizeClass == .compact ? .infinity : nil)
        .accessibilityLabel(selectedKind == .skills
            ? piText("personal.capabilities.add_skill", "Add Skill")
            : piText("personal.capabilities.add_mcp", "Add MCP"))
        .accessibilityIdentifier("intelligence.capabilities.add")
        .disabled(!hasLoadedCapabilityData || libraryReadFailed)
    }

    @ViewBuilder
    private var capabilityGallery: some View {
        switch selectedKind {
        case .plugins, .tools: EmptyView()
        case .skills:
            let entries = profile.uploadedSkills.enumerated().filter { _, item in
                query.isEmpty || [item.name, profile.skillSummary(item), item.content].contains { $0.localizedCaseInsensitiveContains(query) }
            }
            if entries.isEmpty {
                emptyState(isFiltered: !query.isEmpty, icon: "nola-file")
            } else {
                LazyVGrid(columns: columns, spacing: 12) {
                    ForEach(entries, id: \.offset) { index, item in
                        PersonalCapabilityCard(
                            title: item.name.isEmpty ? piText("personal.capabilities.untitled_skill", "Untitled Skill") : item.name,
                            detail: profile.skillSummary(item).isEmpty ? skillPreview(item.content) : profile.skillSummary(item),
                            icon: "nola-file",
                            enabled: item.enabled,
                            onToggle: { toggleSkill(item, enabled: $0) },
                            onEdit: { openSkill(item, index: index) },
                            onDelete: { prepareSkillDeletion(item) },
                            identifier: "intelligence.capabilities.skill.\(item.id.uuidString)"
                        )
                    }
                }
            }
        case .mcp:
            let entries = profile.mcpServers.enumerated().filter { _, item in
                query.isEmpty || [item.name, item.description, item.endpoint].contains { $0.localizedCaseInsensitiveContains(query) }
            }
            if entries.isEmpty {
                emptyState(isFiltered: !query.isEmpty, icon: "nola-link")
            } else {
                LazyVGrid(columns: columns, spacing: 12) {
                    ForEach(entries, id: \.offset) { index, item in
                        PersonalCapabilityCard(
                            title: item.name.isEmpty ? "MCP" : item.name,
                            detail: item.description.isEmpty ? item.endpoint : item.description,
                            icon: "nola-link",
                            enabled: item.enabled,
                            onToggle: { toggleMCP(item, enabled: $0) },
                            onEdit: { openMCP(item, index: index) },
                            onDelete: { prepareMCPDeletion(item) },
                            identifier: "intelligence.capabilities.mcp.\(item.id.uuidString)"
                        )
                    }
                }
            }
        }
    }

    private func skillPreview(_ content: String) -> String {
        content
            .components(separatedBy: .newlines)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { line in
                !line.isEmpty
                    && line != "---"
                    && !line.hasPrefix("#")
                    && !line.lowercased().hasPrefix("name:")
                    && !line.lowercased().hasPrefix("description:")
            }
            .prefix(3)
            .joined(separator: " ")
    }

    private func emptyState(isFiltered: Bool, icon: String) -> some View {
        HStack(alignment: .top, spacing: 12) {
            Image(icon).renderingMode(.template).resizable().scaledToFit()
                .frame(width: 24, height: 24).foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 5) {
                Text(isFiltered
                    ? piText("personal.capabilities.no_results", "No matching capabilities")
                    : piText("personal.capabilities.empty", "No capabilities yet"))
                    .font(.subheadline.weight(.semibold))
                if isFiltered || selectedKind == .skills {
                    Text(isFiltered
                        ? piText("personal.capabilities.no_results.detail", "Try a different search term.")
                        : piText("personal.capabilities.empty.detail", "Create one to make it available across conversations."))
                        .font(.subheadline).foregroundStyle(.secondary)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.vertical, 16)
    }

    private func addCapability() {
        guard libraryLoaded, !libraryReadFailed else { return }
        notice = nil
        errorMessage = nil
        skillEditorSnapshot = nil
        mcpEditorSnapshot = nil
        switch selectedKind {
        case .plugins, .tools: return
        case .skills:
            activeSheet = .editor(.skill(nil, UserUploadedContextItem(name: "", content: "# Skill\n\n## Workflow\n\n1. ", enabled: true)))
        case .mcp:
            activeSheet = .editor(.mcp(nil, UserMCPServer(name: "", endpoint: "", enabled: true)))
        }
    }

    private func saveEditor(_ item: PersonalCapabilityEditorItem, name: String, detail: String, primary: String) {
        guard !isSaving else { return }
        if case .skill(let index, let original) = item {
            do {
                guard index == nil || skillEditorSnapshot != nil else {
                    throw IOSApplicationRuntimeError.rejected("Reload the Skill before editing")
                }
                let store = try skillStore()
                let expected = skillEditorSnapshot
                let value = UserUploadedContextItem(id: original.id, name: name, content: primary, description: detail, enabled: original.enabled)
                isSaving = true
                Task { @MainActor in
                    defer { isSaving = false }
                    do {
                        _ = try await Task.detached(priority: .userInitiated) {
                            try store.saveSkill(value, expected: expected)
                        }.value
                        await reloadAsync()
                        notice = piText("personal.capabilities.saved", "Changes saved")
                        activeSheet = nil
                    } catch { errorMessage = error.localizedDescription }
                }
            } catch { errorMessage = error.localizedDescription }
            return
        }
        if case .mcp(let index, let original) = item {
            do {
                guard index == nil || mcpEditorSnapshot != nil else {
                    throw IOSApplicationRuntimeError.rejected("Reload the MCP server before editing")
                }
                let store = try mcpStore()
                let expected = mcpEditorSnapshot
                let value = UserMCPServer(id: original.id, name: name, endpoint: primary, description: detail, enabled: original.enabled)
                isSaving = true
                Task { @MainActor in
                    defer { isSaving = false }
                    do {
                        _ = try await Task.detached(priority: .userInitiated) {
                            try store.saveMCP(value, expected: expected)
                        }.value
                        await reloadAsync()
                        notice = piText("personal.capabilities.saved", "Changes saved")
                        activeSheet = nil
                    } catch { errorMessage = error.localizedDescription }
                }
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func skillStore() throws -> any ChatSkillEditingStore {
        guard libraryLoaded, !libraryReadFailed else { throw IOSApplicationRuntimeError.applicationUnavailable }
        guard let store = container.chatMemoryProfileStore as? any ChatSkillEditingStore else {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        return store
    }

    private func openSkill(_ item: UserUploadedContextItem, index: Int) {
        do {
            let store = try skillStore()
            let itemID = item.id
            Task { @MainActor in
                do {
                    let snapshot = try await Task.detached(priority: .userInitiated) {
                        try store.loadSkillEditor(id: itemID)
                    }.value
                    guard let current = snapshot.record.uploadedContextItem else {
                        throw IOSApplicationRuntimeError.invalidResponse
                    }
                    errorMessage = nil
                    skillEditorSnapshot = snapshot
                    activeSheet = .editor(.skill(index, current))
                } catch { errorMessage = error.localizedDescription }
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func prepareSkillDeletion(_ item: UserUploadedContextItem) {
        do {
            let store = try skillStore()
            let itemID = item.id
            Task { @MainActor in
                do {
                    let snapshot = try await Task.detached(priority: .userInitiated) {
                        try store.loadSkillEditor(id: itemID)
                    }.value
                    deleteTarget = .skill(snapshot, snapshot.record.displayName)
                } catch { errorMessage = error.localizedDescription }
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func toggleSkill(_ item: UserUploadedContextItem, enabled: Bool) {
        do {
            let store = try skillStore()
            let itemID = item.id
            Task { @MainActor in
                do {
                    _ = try await Task.detached(priority: .userInitiated) {
                        let snapshot = try store.loadSkillEditor(id: itemID)
                        return try store.setSkillEnabled(enabled, expected: snapshot)
                    }.value
                    await reloadAsync()
                    notice = piText("personal.capabilities.saved", "Changes saved")
                } catch { errorMessage = error.localizedDescription }
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func mcpStore() throws -> any ChatMCPEditingStore {
        guard libraryLoaded, !libraryReadFailed else { throw IOSApplicationRuntimeError.applicationUnavailable }
        guard let store = container.chatMemoryProfileStore as? any ChatMCPEditingStore else {
            throw IOSApplicationRuntimeError.applicationUnavailable
        }
        return store
    }

    private func openMCP(_ item: UserMCPServer, index: Int) {
        do {
            let store = try mcpStore()
            let itemID = item.id
            Task { @MainActor in
                do {
                    let snapshot = try await Task.detached(priority: .userInitiated) {
                        try store.loadMCPEditor(id: itemID)
                    }.value
                    guard let current = snapshot.userMCPServer else { throw IOSApplicationRuntimeError.invalidResponse }
                    errorMessage = nil
                    mcpEditorSnapshot = snapshot
                    activeSheet = .editor(.mcp(index, current))
                } catch { errorMessage = error.localizedDescription }
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func prepareMCPDeletion(_ item: UserMCPServer) {
        do {
            let store = try mcpStore()
            let itemID = item.id
            Task { @MainActor in
                do {
                    let snapshot = try await Task.detached(priority: .userInitiated) {
                        try store.loadMCPEditor(id: itemID)
                    }.value
                    deleteTarget = .mcp(snapshot, snapshot.displayName)
                } catch { errorMessage = error.localizedDescription }
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func toggleMCP(_ item: UserMCPServer, enabled: Bool) {
        do {
            let store = try mcpStore()
            let itemID = item.id
            Task { @MainActor in
                do {
                    _ = try await Task.detached(priority: .userInitiated) {
                        try store.setMCPEnabled(enabled, expected: store.loadMCPEditor(id: itemID))
                    }.value
                    await reloadAsync()
                    notice = piText("personal.capabilities.saved", "Changes saved")
                } catch { errorMessage = error.localizedDescription }
            }
        } catch { errorMessage = error.localizedDescription }
    }

    private func deletePendingCapability() {
        guard let target = deleteTarget else { return }
        if case .skill(let snapshot, _) = target {
            do {
                let store = try skillStore()
                Task { @MainActor in
                    do {
                        _ = try await Task.detached(priority: .userInitiated) {
                            try store.deleteSkill(expected: snapshot)
                        }.value
                        self.deleteTarget = nil
                        await reloadAsync()
                        notice = piText("personal.capabilities.saved", "Changes saved")
                    } catch { errorMessage = error.localizedDescription }
                }
            } catch { errorMessage = error.localizedDescription }
            return
        }
        if case .mcp(let snapshot, _) = target {
            do {
                let store = try mcpStore()
                Task { @MainActor in
                    do {
                        _ = try await Task.detached(priority: .userInitiated) {
                            try store.deleteMCP(expected: snapshot)
                        }.value
                        self.deleteTarget = nil
                        await reloadAsync()
                        notice = piText("personal.capabilities.saved", "Changes saved")
                    } catch { errorMessage = error.localizedDescription }
                }
            } catch { errorMessage = error.localizedDescription }
        }
    }

    private func reload() {
        Task { await reloadAsync() }
    }

    @MainActor
    private func reloadAsync() async {
        do {
            guard let store = container.chatMemoryProfileStore as? any ChatCapabilityLibraryStore else {
                throw IOSApplicationRuntimeError.applicationUnavailable
            }
            let snapshot = try await Task.detached(priority: .userInitiated) {
                try store.loadCapabilityLibrary()
            }.value
            guard !Task.isCancelled else { return }
            profile = snapshot
            Self.cachedProfile = snapshot
            libraryLoaded = true
            libraryReadFailed = false
        } catch {
            guard !Task.isCancelled else { return }
            libraryReadFailed = true
            notice = nil
        }
    }
}

private struct PersonalCapabilityCard: View {
    let title: String
    let detail: String
    let icon: String
    let enabled: Bool
    let onToggle: (Bool) -> Void
    let onEdit: () -> Void
    let onDelete: () -> Void
    let identifier: String

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 10) {
                Image(icon).renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 18, height: 18)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                Button(action: onEdit) {
                    Text(title)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(DesignTokens.contentColor)
                        .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                Toggle("", isOn: Binding(get: { enabled }, set: onToggle))
                    .labelsHidden()
                    .accessibilityLabel(title)
                    .accessibilityIdentifier("\(identifier).enabled")
                    .frame(minWidth: 44, minHeight: 44)
            }

            if !detail.isEmpty {
                Text(detail.replacingOccurrences(of: "\n", with: " "))
                    .font(.footnote)
                    .foregroundStyle(DesignTokens.secondaryContentColor)
                    .lineLimit(3)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }

            HStack {
                Button(action: onEdit) {
                    HStack(spacing: 5) {
                        Text(piText("personal.capabilities.edit", "Edit"))
                        Image("nola-chevron").renderingMode(.template).resizable().scaledToFit()
                            .frame(width: 12, height: 12)
                    }
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(DesignTokens.actionColor)
                    .frame(minHeight: 44)
                    .contentShape(Rectangle())
                }
                .buttonStyle(NolaPressableStyle())
                .accessibilityIdentifier("\(identifier).edit")
                Spacer()
                Menu {
                    Button(role: .destructive, action: onDelete) {
                        Label(piText("personal.capabilities.delete", "Delete"), systemImage: "trash")
                    }
                } label: {
                    Image(systemName: "ellipsis")
                        .font(.caption.weight(.semibold))
                        .frame(width: 44, height: 44)
                }
                .accessibilityIdentifier("\(identifier).menu")
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .overlay(alignment: .bottom) { VStack { Divider() } }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(identifier)
    }
}

struct PersonalCapabilityEditorView: View {
    private enum Field { case name, detail, primary }

    @Environment(\.dismiss) private var dismiss
    @FocusState private var focusedField: Field?
    let item: PersonalCapabilityEditorItem
    let errorMessage: String?
    let isSaving: Bool
    let onSave: (String, String, String) -> Void
    @State private var name: String
    @State private var detail: String
    @State private var primary: String
    @State private var showDiscardConfirmation = false

    private var isDirty: Bool {
        switch item {
        case .skill(_, let value):
            return name != value.name || detail != value.description || primary != value.content
        case .mcp(_, let value):
            return name != value.name || detail != value.description || primary != value.endpoint
        }
    }

    private var endpointIsValid: Bool {
        RemoteModelEndpointURL.isValid(primary)
    }

    init(item: PersonalCapabilityEditorItem, errorMessage: String?, isSaving: Bool = false, onSave: @escaping (String, String, String) -> Void) {
        self.item = item
        self.errorMessage = errorMessage
        self.isSaving = isSaving
        self.onSave = onSave
        switch item {
        case .skill(_, let value):
            _name = State(initialValue: value.name)
            _detail = State(initialValue: value.description)
            _primary = State(initialValue: value.content)
        case .mcp(_, let value):
            _name = State(initialValue: value.name)
            _detail = State(initialValue: value.description)
            _primary = State(initialValue: value.endpoint)
        }
    }

    private var isSkill: Bool {
        if case .skill = item { return true }
        return false
    }

    private var isValid: Bool {
        guard !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return false }
        if isSkill { return !primary.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        return endpointIsValid
    }

    var body: some View {
        NavigationStack {
            Form {
                Group {
                if let errorMessage {
                    Section {
                        Text(errorMessage).foregroundStyle(.red)
                    }
                }
                Section {
                    if case .skill(_, let skill) = item {
                        GitHubSkillSourceLink(reference: skill.packageReference)
                    }
                    TextField(piText("personal.capabilities.name", "Name"), text: $name)
                        .focused($focusedField, equals: .name)
                        .accessibilityIdentifier("intelligence.capabilities.editor.name")
                    TextField(piText("personal.capabilities.description", "Description"), text: $detail, axis: .vertical)
                        .focused($focusedField, equals: .detail)
                        .accessibilityIdentifier("intelligence.capabilities.editor.description")
                        .lineLimit(2...5)
                }
                Section(isSkill
                    ? piText("personal.capabilities.instructions", "Skill instructions")
                    : piText("personal.capabilities.endpoint", "Endpoint")) {
                    if isSkill {
                        TextEditor(text: $primary)
                            .focused($focusedField, equals: .primary)
                            .accessibilityIdentifier("intelligence.capabilities.editor.instructions")
                            .font(.body.monospaced())
                            .frame(minHeight: 260)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.cardBackgroundColor)
                        Text("\(primary.count.formatted()) \(piText("personal.capabilities.characters", "characters"))")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .frame(maxWidth: .infinity, alignment: .trailing)
                    } else {
                        TextField("https://example.com/mcp", text: $primary)
                            .focused($focusedField, equals: .primary)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .keyboardType(.URL)
                            .accessibilityIdentifier("intelligence.capabilities.editor.endpoint")
                        if !primary.isEmpty && !endpointIsValid {
                            Text(piText("personal.capabilities.invalid_endpoint", "Enter a valid HTTP or HTTPS endpoint."))
                                .font(.caption)
                                .foregroundStyle(.red)
                        }
                    }
                }
                }
                .listRowBackground(DesignTokens.surfaceColor)
                .listRowSeparatorTint(DesignTokens.borderColor)
            }
            .nolaGroupedSurface()
            .navigationTitle(isSkill
                ? piText("personal.capabilities.skill", "Skill")
                : "MCP")
            .navigationBarTitleDisplayMode(.inline)
            .interactiveDismissDisabled(isDirty)
            .alert(NSLocalizedString("common.discard_changes", value: "Discard Changes?", comment: "Discard changes confirmation"), isPresented: $showDiscardConfirmation) {
                Button(NSLocalizedString("common.discard", value: "Discard", comment: "Discard changes"), role: .destructive) { dismiss() }
                Button(String(localized: "model.setup.keep_editing"), role: .cancel) { }
            }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(piText("personal.capabilities.cancel", "Cancel")) {
                        focusedField = nil
                        if isDirty { showDiscardConfirmation = true } else { dismiss() }
                    }
                    .accessibilityIdentifier("intelligence.capabilities.editor.cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(piText("personal.capabilities.save", "Save")) {
                        onSave(
                            name.trimmingCharacters(in: .whitespacesAndNewlines),
                            detail.trimmingCharacters(in: .whitespacesAndNewlines),
                            isSkill ? primary : primary.trimmingCharacters(in: .whitespacesAndNewlines)
                        )
                    }
                    .disabled(!isValid || isSaving)
                    .accessibilityIdentifier("intelligence.capabilities.editor.save")
                }
            }
        }
        .accessibilityIdentifier("intelligence.capabilities.editor")
        .presentationDetents(isSkill ? [.large] : [.medium, .large])
        .presentationDragIndicator(.visible)
    }
}

private func piText(_ key: String, _ fallback: String) -> String {
    NSLocalizedString(key, value: fallback, comment: "Personal intelligence")
}

private enum MemoryFilter: String, CaseIterable, Identifiable {
    case all
    case facts
    case preferences
    case episodes
    case decisions
    case procedures

    var id: String { rawValue }

    var kind: String? {
        switch self {
        case .all: return nil
        case .facts: return "semantic"
        case .preferences: return "procedural"
        case .episodes: return "episodic"
        case .decisions: return "decision"
        case .procedures: return "procedure"
        }
    }
}

nonisolated extension Dictionary where Key == String, Value == AgentCoreJSONValue {
    var projectedActiveMemories: [[String: AgentCoreJSONValue]]? {
        self["active_memories"]?.jsonArray?.compactMap(\.jsonObject)
            .filter { $0["status"]?.jsonString == "active" }
    }
}

nonisolated extension AgentCoreJSONValue {
    var jsonString: String? {
        guard case .string(let value) = self else { return nil }
        return value
    }

    var jsonNumber: Double? {
        guard case .number(let value) = self else { return nil }
        return value
    }

    var jsonObject: [String: AgentCoreJSONValue]? {
        guard case .object(let value) = self else { return nil }
        return value
    }

    var jsonArray: [AgentCoreJSONValue]? {
        guard case .array(let value) = self else { return nil }
        return value
    }
}

private struct PluginManagementPage: Identifiable {
    let url: URL
    let id = UUID()
}

private struct PluginManagementBrowser: UIViewControllerRepresentable {
    let url: URL
    let close: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator(close: close) }

    func makeUIViewController(context: Context) -> SFSafariViewController {
        let browser = SFSafariViewController(url: url)
        browser.dismissButtonStyle = .done
        browser.delegate = context.coordinator
        return browser
    }

    func updateUIViewController(_ browser: SFSafariViewController, context: Context) {}

    final class Coordinator: NSObject, SFSafariViewControllerDelegate {
        let close: () -> Void
        init(close: @escaping () -> Void) { self.close = close }
        func safariViewControllerDidFinish(_ controller: SFSafariViewController) { close() }
    }
}

private struct GitHubSkillInstallSheet: View {
    let onInstalled: (IOSHostGitHubSkillInstallResult) -> Void
    let onConnectHost: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var activeHost: WebAgentProvider.ActivePairedHostCredentials?
    @State private var searchQuery = ""
    @State private var searchResults: [IOSHostGitHubSkillSearchResult] = []
    @State private var hasSearched = false
    @State private var isSearching = false
    @State private var directSource = ""
    @State private var directSkillPath = ""
    @State private var installingTarget: String?
    @State private var installedRepos: Set<String> = []
    @State private var successMessage: String?
    @State private var errorMessage: String?

    private var hasPairedHost: Bool { activeHost != nil }
    private var isInstalling: Bool { installingTarget != nil }

    var body: some View {
        NavigationStack {
            Form {
                if let host = activeHost {
                    Section {
                        Label {
                            Text(String(
                                format: piText("personal.capabilities.github.active_host", "Installing on Host: %@"),
                                host.displayName
                            ))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                        } icon: {
                            Image(systemName: "desktopcomputer")
                                .foregroundStyle(.secondary)
                        }
                    }
                } else {
                    Section {
                        VStack(alignment: .leading, spacing: 10) {
                            Label {
                                Text(piText(
                                    "personal.capabilities.github.no_host",
                                    "Connect a desktop Host to search and install skills from GitHub."
                                ))
                                .font(.subheadline)
                                .foregroundStyle(.secondary)
                            } icon: {
                                Image(systemName: "desktopcomputer.trianglebadge.exclamationmark")
                                    .foregroundStyle(.orange)
                            }

                            Button {
                                dismiss()
                                DispatchQueue.main.asyncAfter(deadline: .now() + 0.35) {
                                    onConnectHost()
                                }
                            } label: {
                                Label(
                                    piText("harness.connect", "Connect a desktop Host"),
                                    systemImage: "plus.circle"
                                )
                                .font(.subheadline.weight(.medium))
                                .frame(maxWidth: .infinity, minHeight: 40, alignment: .leading)
                                .contentShape(Rectangle())
                            }
                            .accessibilityIdentifier("intelligence.capabilities.github.connectHost")
                        }
                        .padding(.vertical, 4)
                    }
                }

                if let errorMessage, !errorMessage.isEmpty {
                    Section {
                        Label {
                            Text(errorMessage)
                                .font(.footnote)
                                .foregroundStyle(.red)
                                .textSelection(.enabled)
                        } icon: {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.red)
                        }
                        .accessibilityIdentifier("intelligence.capabilities.github.error")
                    }
                }

                if let successMessage, !successMessage.isEmpty {
                    Section {
                        Label {
                            Text(successMessage)
                                .font(.footnote)
                                .foregroundStyle(.green)
                        } icon: {
                            Image(systemName: "checkmark.circle.fill")
                                .foregroundStyle(.green)
                        }
                        .accessibilityIdentifier("intelligence.capabilities.github.success")
                    }
                }

                Section(piText("personal.capabilities.github.search_section", "Search GitHub")) {
                    HStack(spacing: 8) {
                        TextField(
                            piText("personal.capabilities.github.search_placeholder", "Search GitHub skills (e.g. code review)"),
                            text: $searchQuery
                        )
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .submitLabel(.search)
                        .disabled(!hasPairedHost || isSearching)
                        .onSubmit {
                            Task { await performSearch() }
                        }
                        .accessibilityIdentifier("intelligence.capabilities.github.searchField")

                        Button {
                            Task { await performSearch() }
                        } label: {
                            if isSearching {
                                ProgressView()
                            } else {
                                Text(piText("personal.capabilities.github.search_action", "Search"))
                                    .font(.subheadline.weight(.semibold))
                            }
                        }
                        .disabled(!hasPairedHost || isSearching || searchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        .accessibilityIdentifier("intelligence.capabilities.github.searchButton")
                    }

                    if hasSearched && !isSearching && searchResults.isEmpty {
                        Text(piText("personal.capabilities.github.no_results", "No matching GitHub repositories found."))
                            .font(.subheadline)
                            .foregroundStyle(.secondary)
                    }

                    ForEach(searchResults) { item in
                        HStack(alignment: .top, spacing: 12) {
                            VStack(alignment: .leading, spacing: 4) {
                                HStack(spacing: 6) {
                                    Text(item.repo)
                                        .font(.subheadline.weight(.semibold))
                                        .lineLimit(1)
                                    Spacer(minLength: 4)
                                    Label(item.stars.formatted(), systemImage: "star.fill")
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                if !item.description.isEmpty {
                                    Text(item.description)
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                        .lineLimit(3)
                                }
                            }

                            Button {
                                Task { await performInstall(source: item.repo, skillPath: nil, trackingKey: item.repo) }
                            } label: {
                                Group {
                                    if installingTarget == item.repo {
                                        ProgressView()
                                            .controlSize(.small)
                                            .tint(DesignTokens.choiceSelectedForegroundColor)
                                    } else if installedRepos.contains(item.repo) {
                                        Label(
                                            piText("personal.capabilities.github.installed_badge", "Installed"),
                                            systemImage: "checkmark"
                                        )
                                        .font(.caption.weight(.semibold))
                                    } else {
                                        Text(piText("personal.capabilities.github.install_action", "Install"))
                                            .font(.caption.weight(.semibold))
                                    }
                                }
                                .padding(.horizontal, 12)
                            }
                            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 10))
                            .disabled(!hasPairedHost || isInstalling)
                            .accessibilityIdentifier("intelligence.capabilities.github.install.\(item.repo)")
                        }
                        .padding(.vertical, 2)
                    }
                }

                Section(piText("personal.capabilities.github.direct_section", "Direct Install")) {
                    TextField(
                        piText("personal.capabilities.github.source_placeholder", "owner/repo or https://github.com/owner/repo"),
                        text: $directSource
                    )
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .keyboardType(.URL)
                    .disabled(!hasPairedHost || isInstalling)
                    .accessibilityIdentifier("intelligence.capabilities.github.sourceField")

                    TextField(
                        piText("personal.capabilities.github.skill_path_placeholder", "Skill path (optional, e.g. skills/audit)"),
                        text: $directSkillPath
                    )
                    .textInputAutocapitalization(.never)
                    .autocorrectionDisabled()
                    .disabled(!hasPairedHost || isInstalling)
                    .accessibilityIdentifier("intelligence.capabilities.github.skillPathField")

                    Button {
                        Task {
                            await performInstall(
                                source: directSource,
                                skillPath: directSkillPath,
                                trackingKey: "__direct__"
                            )
                        }
                    } label: {
                        HStack {
                            Spacer()
                            if installingTarget == "__direct__" {
                                ProgressView()
                            } else {
                                Text(piText("personal.capabilities.github.install_action", "Install"))
                                    .font(.subheadline.weight(.semibold))
                            }
                            Spacer()
                        }
                        .frame(minHeight: 36)
                    }
                    .disabled(
                        !hasPairedHost
                            || isInstalling
                            || directSource.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    )
                    .accessibilityIdentifier("intelligence.capabilities.github.directInstallButton")
                }
            }
            .nolaGroupedSurface()
            .navigationTitle(piText("personal.capabilities.github.title", "Install Skill from GitHub"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) {
                    Button(piText("personal.capabilities.github.close", "Done")) {
                        dismiss()
                    }
                    .accessibilityIdentifier("intelligence.capabilities.github.close")
                }
            }
            .onAppear {
                activeHost = WebAgentProvider.activePairedHostCredentials()
            }
        }
        .accessibilityIdentifier("intelligence.capabilities.github.sheet")
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
    }

    @MainActor
    private func performSearch() async {
        let trimmed = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty, hasPairedHost else { return }
        isSearching = true
        errorMessage = nil
        defer { isSearching = false }
        do {
            searchResults = try await WebAgentProvider.searchHostGitHubSkills(query: trimmed, limit: 10)
            hasSearched = true
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    @MainActor
    private func performInstall(source: String, skillPath: String?, trackingKey: String) async {
        let trimmedSource = source.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmedSource.isEmpty, hasPairedHost else { return }
        let trimmedPath = skillPath?.trimmingCharacters(in: .whitespacesAndNewlines)
        installingTarget = trackingKey
        errorMessage = nil
        successMessage = nil
        defer { installingTarget = nil }
        do {
            let installed = try await WebAgentProvider.installHostGitHubSkill(
                source: trimmedSource,
                skillPath: (trimmedPath?.isEmpty == false) ? trimmedPath : nil
            )
            if !installed.repo.isEmpty {
                installedRepos.insert(installed.repo)
            }
            if trackingKey != "__direct__" {
                installedRepos.insert(trackingKey)
            }
            let displayName = installed.loadName ?? (installed.name.isEmpty ? installed.repo : installed.name)
            successMessage = String(
                format: piText("personal.capabilities.github.installed_notice", "Installed %@ on Host"),
                displayName
            )
            onInstalled(installed)
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}

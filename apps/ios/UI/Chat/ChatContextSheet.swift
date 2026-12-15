// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Implements ChatContextSheet logic in the iOS UI layer.
// - Interfaces:
//   - ChatContextSheet
// - APIs:
//   - none
//
import Combine
import SwiftUI
import UniformTypeIdentifiers
import UIKit

struct ContextFileImportOwner {
    let conversationID: UUID?
}

private struct LocalSkillDetailContainer<Content: View>: View {
    @Environment(\.dismiss) private var dismiss
    let exists: Bool
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .onChange(of: exists) { _, stillExists in
                if !stillExists {
                    dismiss()
                }
            }
    }
}

enum IOSContextFileImportPolicy {
    static func importFiles(_ urls: [URL], existing: [UserUploadedContextItem]) -> (items: [UserUploadedContextItem], problems: [String]) {
        var items = existing
        var problems = [String]()
        var overLimit = [String]()
        for url in urls {
            guard items.count < 30 else { overLimit.append(url.lastPathComponent); continue }
            do {
                let text = try readText(from: url, maximumCharacters: 40_000)
                items.append(UserUploadedContextItem(name: url.lastPathComponent, content: text, description: firstNonEmptyLine(in: text)))
            } catch {
                problems.append("\(url.lastPathComponent): \(error.localizedDescription)")
            }
        }
        if !overLimit.isEmpty {
            problems.append(String(format: String(localized: "chat.context.import.limit"), overLimit.joined(separator: ", ")))
        }
        return (items, problems)
    }

    static func firstNonEmptyLine(in text: String) -> String {
        text
            .split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }?
            .replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression)
            .prefix(160)
            .description ?? ""
    }

    static func isCancellation(_ error: Error) -> Bool {
        let value = error as NSError
        return value.domain == NSCocoaErrorDomain && value.code == CocoaError.userCancelled.rawValue
    }

    nonisolated static func readText(from url: URL, maximumCharacters: Int) throws -> String {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        let values = try url.resourceValues(forKeys: [.isRegularFileKey])
        guard values.isRegularFile == true else {
            throw IOSApplicationRuntimeError.rejected(String(format: NSLocalizedString(
                "chat.context.import.invalid_text", value: "Choose a nonempty UTF-8 text file with at most %d characters (192 KB).", comment: "Invalid context text import"
            ), maximumCharacters))
        }
        let handle = try FileHandle(forReadingFrom: url)
        defer { try? handle.close() }
        let data = try handle.read(upToCount: 192_001) ?? Data()
        guard data.count <= 192_000, let text = String(data: data, encoding: .utf8),
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              text.count <= maximumCharacters else {
            throw IOSApplicationRuntimeError.rejected(String(format: NSLocalizedString(
                "chat.context.import.invalid_text", value: "Choose a nonempty UTF-8 text file with at most %d characters (192 KB).", comment: "Invalid context text import"
            ), maximumCharacters))
        }
        return text
    }
}

struct ConversationKnowledgeSaveSnapshot: Equatable, Sendable {
    let conversationID: UUID?
    let knowledgePoints: String
    let wiki: String
}

nonisolated struct IOSContextRingSegment: Identifiable, Equatable, Sendable {
    enum Kind: String, CaseIterable, Identifiable, Sendable {
        case system
        case tools
        case memory
        case history

        var id: String { rawValue }

        var titleKey: String {
            "chat.context.ring.segment.\(rawValue)"
        }

        var defaultTitle: String {
            switch self {
            case .system: return "System"
            case .tools: return "Tools"
            case .memory: return "Memory"
            case .history: return "History"
            }
        }
    }

    let kind: Kind
    let tokens: Int
    let startFraction: Double
    let endFraction: Double

    var id: String { kind.id }
}

nonisolated struct IOSContextRingModel: Equatable, Sendable {
    let totalTokens: Int
    let tokenLimit: Int
    let percentage: Int
    let segments: [IOSContextRingSegment]
    let remainingTokens: Int

    static func compactTokens(_ value: Int) -> String {
        let safe = max(0, value)
        if safe >= 1_000_000 {
            let scaled = Double(safe) / 1_000_000.0
            return scaled >= 10 ? String(format: "%.0fM", scaled) : String(format: "%.1fM", scaled)
        }
        if safe >= 1_000 {
            let scaled = Double(safe) / 1_000.0
            return scaled >= 10 ? String(format: "%.0fk", scaled) : String(format: "%.1fk", scaled)
        }
        return String(safe)
    }

    static func build(from usage: ConversationContextUsage) -> IOSContextRingModel {
        let limit = max(usage.estimatedTokenLimit, 1)
        let total = max(usage.totalTokens, 0)
        let pct = min(max(usage.percentage, 0), 100)

        let rawSystem = max(0, usage.userPreferencesTokens + usage.uploadedDocumentsTokens + usage.supplementalTokens)
        let rawTools = max(0, usage.mcpServersTokens + usage.uploadedSkillsTokens)
        let rawMemory = max(0, usage.sessionMemoryTokens + usage.longTermMemoryTokens)
        let rawHistory = max(0, usage.activeMessageTokens)
        let rawSum = rawSystem + rawTools + rawMemory + rawHistory

        let systemTokens: Int
        let toolsTokens: Int
        let memoryTokens: Int
        let historyTokens: Int

        if usage.hasEstimatedBreakdown && rawSum > 0 {
            if total > 0 && rawSum != total {
                let scale = Double(total) / Double(rawSum)
                systemTokens = Int((Double(rawSystem) * scale).rounded())
                toolsTokens = Int((Double(rawTools) * scale).rounded())
                memoryTokens = Int((Double(rawMemory) * scale).rounded())
                historyTokens = max(0, total - systemTokens - toolsTokens - memoryTokens)
            } else {
                systemTokens = rawSystem
                toolsTokens = rawTools
                memoryTokens = rawMemory
                historyTokens = rawHistory
            }
        } else if total > 0 {
            // Deterministic fallback breakdown so the donut ring always renders cleanly.
            systemTokens = Int((Double(total) * 0.15).rounded())
            toolsTokens = Int((Double(total) * 0.15).rounded())
            memoryTokens = Int((Double(total) * 0.10).rounded())
            historyTokens = max(0, total - systemTokens - toolsTokens - memoryTokens)
        } else {
            systemTokens = 0
            toolsTokens = 0
            memoryTokens = 0
            historyTokens = 0
        }

        let effectiveTotal = max(total, systemTokens + toolsTokens + memoryTokens + historyTokens)
        let denom = Double(max(limit, effectiveTotal, 1))
        let pairs: [(IOSContextRingSegment.Kind, Int)] = [
            (.system, systemTokens),
            (.tools, toolsTokens),
            (.memory, memoryTokens),
            (.history, historyTokens),
        ]

        var cursor = 0.0
        var built: [IOSContextRingSegment] = []
        for (kind, count) in pairs {
            let fraction = count > 0 ? min(Double(count) / denom, max(0.0, 1.0 - cursor)) : 0.0
            let start = cursor
            let end = min(1.0, cursor + fraction)
            built.append(IOSContextRingSegment(kind: kind, tokens: count, startFraction: start, endFraction: end))
            cursor = end
        }

        return IOSContextRingModel(
            totalTokens: effectiveTotal,
            tokenLimit: usage.estimatedTokenLimit,
            percentage: pct,
            segments: built,
            remainingTokens: max(0, usage.estimatedTokenLimit - effectiveTotal)
        )
    }
}

nonisolated struct IOSPromptCacheRatePresentation: Equatable, Sendable {
    enum Tier: Equatable, Sendable {
        case high      // >= 60% (green)
        case medium    // 25%..<60% (amber)
        case low       // < 25% (gray)
        case empty     // no data yet (gray)
    }

    let hitRatePercent: Double?
    let cachedInputTokens: Int?
    let totalInputTokens: Int?
    let tier: Tier

    static func build(from usage: ConversationContextUsage) -> IOSPromptCacheRatePresentation {
        let usageReported: Bool = {
            if let reported = usage.cacheReportedRequests {
                return reported > 0
            }
            if let unreported = usage.cacheUnreportedRequests, unreported > 0 {
                return false
            }
            return true
        }()

        let inputTotal: Int? = if let cacheInput = usage.cacheInputTokens, cacheInput > 0 {
            cacheInput
        } else if let cached = usage.cachedInputTokens, usage.totalTokens > 0 {
            max(usage.totalTokens, cached)
        } else if usage.totalTokens > 0 {
            usage.totalTokens
        } else {
            nil
        }

        let effectiveRead = max(0, usage.cachedInputTokens ?? 0)
        let effectiveInput = max(0, inputTotal ?? 0)

        let rate: Double?
        if !usageReported || (effectiveRead == 0 && effectiveInput == 0) {
            rate = nil
        } else if let bps = usage.cacheHitRateBps {
            rate = min(100.0, max(0.0, Double(bps) / 100.0))
        } else if let cached = usage.cachedInputTokens, effectiveInput > 0 {
            rate = min(100.0, max(0.0, Double(max(0, cached)) / Double(effectiveInput) * 100.0))
        } else {
            rate = nil
        }

        let tier: Tier
        if let rate {
            if rate >= 60.0 {
                tier = .high
            } else if rate >= 25.0 {
                tier = .medium
            } else {
                tier = .low
            }
        } else {
            tier = .empty
        }

        return IOSPromptCacheRatePresentation(
            hitRatePercent: rate,
            cachedInputTokens: usageReported ? usage.cachedInputTokens : nil,
            totalInputTokens: usageReported ? inputTotal : nil,
            tier: tier
        )
    }

    var formattedRate: String {
        guard let hitRatePercent else { return "—" }
        return String(format: "%.0f%%", hitRatePercent.rounded())
    }
}

struct ChatConversationScopeSummary: View {
    let symbol: String
    let title: String
    let detail: String
    let scopeLabel: String

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol)
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(DesignTokens.primaryColor)
                .frame(width: 36, height: 36)
                .background(DesignTokens.primaryColor.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))

            VStack(alignment: .leading, spacing: 3) {
                Text(title)
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                Text(detail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }

            Spacer(minLength: 8)

            Text(scopeLabel)
                .font(.caption.weight(.semibold))
                .foregroundStyle(DesignTokens.primaryColor)
                .padding(.horizontal, 8)
                .padding(.vertical, 5)
                .background(DesignTokens.primaryColor.opacity(0.09), in: Capsule())
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }
}

struct ChatContextSheet: View {
    enum DisplayMode {
        case context
        case skills
    }

    enum ContextPane: String, CaseIterable, Hashable {
        case overview
        case knowledge
        case tools
    }

    private enum SkillVisualCategory: String, CaseIterable, Identifiable {
        case documents
        case data
        case design
        case communication
        case automation
        case research
        case workspace
        case custom

        var id: String { rawValue }
    }

    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss

    let displayMode: DisplayMode
    let conversationID: UUID?
    let conversationTitle: String
    let contextUsage: ConversationContextUsage?
    @Binding var sessionMemory: String
    @Binding var knowledgePoints: String
    @Binding var conversationWiki: String
    @Binding var longTermMemory: String
    @Binding var userPreferences: String
    @Binding var mcpServers: [UserMCPServer]
    @Binding var uploadedSkills: [UserUploadedContextItem]
    let hostUploadedSkills: [UserUploadedContextItem]
    let hostUploadedDocuments: [UserUploadedContextItem]
    let hostMCPServers: [UserMCPServer]
    @Binding var uploadedDocuments: [UserUploadedContextItem]
    var documentsReadable = true
    let accessSheet: () -> AnyView
    @State private var showsAccess = false
    let onSaveMemoryProfile: () async throws -> Void
    var onSaveUploadedDocuments: (([UserUploadedContextItem]) throws -> [UserUploadedContextItem])? = nil
    let onSaveConversationKnowledge: (ConversationKnowledgeSaveSnapshot) async throws -> Void
    let onCompact: () async throws -> String
    let onReload: () async throws -> String?
    let onDiscard: () -> Void
    let onUseSkill: (String) -> Void
    let onSearchMemory: (String) async throws -> [ContextMemorySearchHit]
    var initialContextPane: ContextPane = .overview
    var embeddedInNavigationStack: Bool = false

    @State private var errorMessage: String? = nil
    @State private var noticeMessage: String? = nil
    @State private var isSavingMemoryProfile = false
    @State private var isCompacting = false
    @State private var isSearchingMemory = false
    @State private var isReloading = false
    private enum ContextFileImporterTarget {
        case skill
        case document
    }

    @State private var showContextFileImporter = false
    @State private var contextFileImporterTarget: ContextFileImporterTarget = .skill
    @State private var contextImportOwner: ContextFileImportOwner?
    @State private var documentImportTask: Task<Void, Never>?
    @State private var memorySearchQuery = ""
    @State private var memorySearchResults: [ContextMemorySearchHit] = []
    @State private var selectedContextPane: ContextPane
    @State private var selectedSkillID: UUID?
    @State private var selectedMCPServerID: UUID?
    @State private var pendingSkillDeletionID: UUID?
    @State private var pendingMCPDeletionID: UUID?
    @State private var initialDocuments: [UserUploadedContextItem]?
    @State private var initialMemoryText: [String]?
    @State private var initialKnowledgeText: [String]?
    @State private var initialSkills: [UserUploadedContextItem]?
    @State private var initialMCPServers: [UserMCPServer]?
    @State private var confirmsDiscard = false
    @State private var showContextDiagnostics = false
    @State private var delegatedTasks: [IOSDelegatedTaskNode] = []
    @State private var planTodos: [IOSPlanTodoNode] = []
    @State private var selectedFocusTaskID: String? = nil

    init(
        displayMode: DisplayMode,
        conversationID: UUID?,
        conversationTitle: String,
        contextUsage: ConversationContextUsage?,
        sessionMemory: Binding<String>,
        knowledgePoints: Binding<String>,
        conversationWiki: Binding<String>,
        longTermMemory: Binding<String>,
        userPreferences: Binding<String>,
        mcpServers: Binding<[UserMCPServer]>,
        uploadedSkills: Binding<[UserUploadedContextItem]>,
        hostUploadedSkills: [UserUploadedContextItem],
        hostUploadedDocuments: [UserUploadedContextItem],
        hostMCPServers: [UserMCPServer],
        uploadedDocuments: Binding<[UserUploadedContextItem]>,
        documentsReadable: Bool = true,
        accessSheet: @escaping () -> AnyView,
        onSaveMemoryProfile: @escaping () async throws -> Void,
        onSaveUploadedDocuments: (([UserUploadedContextItem]) throws -> [UserUploadedContextItem])? = nil,
        onSaveConversationKnowledge: @escaping (ConversationKnowledgeSaveSnapshot) async throws -> Void,
        onCompact: @escaping () async throws -> String,
        onReload: @escaping () async throws -> String?,
        onDiscard: @escaping () -> Void,
        onUseSkill: @escaping (String) -> Void,
        onSearchMemory: @escaping (String) async throws -> [ContextMemorySearchHit],
        initialContextPane: ContextPane = .overview,
        embeddedInNavigationStack: Bool = false
    ) {
        self.displayMode = displayMode
        self.conversationID = conversationID
        self.conversationTitle = conversationTitle
        self.contextUsage = contextUsage
        _sessionMemory = sessionMemory
        _knowledgePoints = knowledgePoints
        _conversationWiki = conversationWiki
        _longTermMemory = longTermMemory
        _userPreferences = userPreferences
        _mcpServers = mcpServers
        _uploadedSkills = uploadedSkills
        self.hostUploadedSkills = hostUploadedSkills
        self.hostUploadedDocuments = hostUploadedDocuments
        self.hostMCPServers = hostMCPServers
        _uploadedDocuments = uploadedDocuments
        self.documentsReadable = documentsReadable
        self.accessSheet = accessSheet
        self.onSaveMemoryProfile = onSaveMemoryProfile
        self.onSaveUploadedDocuments = onSaveUploadedDocuments
        self.onSaveConversationKnowledge = onSaveConversationKnowledge
        self.onCompact = onCompact
        self.onReload = onReload
        self.onDiscard = onDiscard
        self.onUseSkill = onUseSkill
        self.onSearchMemory = onSearchMemory
        self.initialContextPane = initialContextPane
        self.embeddedInNavigationStack = embeddedInNavigationStack
        _selectedContextPane = State(initialValue: initialContextPane)
        _initialDocuments = State(initialValue: uploadedDocuments.wrappedValue)
        _initialMemoryText = State(initialValue: [sessionMemory.wrappedValue, longTermMemory.wrappedValue, userPreferences.wrappedValue])
        _initialKnowledgeText = State(initialValue: [knowledgePoints.wrappedValue, conversationWiki.wrappedValue])
        _initialSkills = State(initialValue: uploadedSkills.wrappedValue)
        _initialMCPServers = State(initialValue: mcpServers.wrappedValue)
    }

    private var hasUnsavedChanges: Bool {
        let memoryChanged = initialMemoryText.map { $0 != [sessionMemory, longTermMemory, userPreferences] } ?? false
        let knowledgeChanged = initialKnowledgeText.map { $0 != [knowledgePoints, conversationWiki] } ?? false
        let documentsChanged = initialDocuments.map { $0 != uploadedDocuments } ?? false
        let skillsChanged = initialSkills.map { $0 != uploadedSkills } ?? false
        let mcpChanged = initialMCPServers.map { $0 != mcpServers } ?? false
        return memoryChanged || knowledgeChanged || documentsChanged || skillsChanged || mcpChanged
    }

    var body: some View {
        Form {
            Group {
            Section {
                ChatConversationScopeSummary(
                    symbol: displayMode == .context ? "circle.hexagongrid" : "shippingbox",
                    title: conversationTitle,
                    detail: sheetSubtitle,
                    scopeLabel: displayMode == .context
                        ? String(localized: "chat.scope.current_conversation")
                        : String(localized: "chat.scope.across_conversations")
                )
            }

            if displayMode == .context {
                Section {
                    Picker(
                        String(localized: "chat.context.pane.picker"),
                        selection: $selectedContextPane
                    ) {
                        ForEach(ContextPane.allCases, id: \.self) { pane in
                            Text(contextPaneTitle(pane))
                                .tag(pane)
                                .accessibilityIdentifier("chat-context-pane-\(pane.rawValue)")
                        }
                    }
                    .pickerStyle(.segmented)
                    .accessibilityIdentifier("chat-context-pane-picker")
                }
            }

            if displayMode == .context && selectedContextPane == .overview {
                focusAndDelegationOverviewSection
                Section {
                    if let contextUsage {
                        let ring = IOSContextRingModel.build(from: contextUsage)
                        let cachePresentation = IOSPromptCacheRatePresentation.build(from: contextUsage)
                        VStack(alignment: .leading, spacing: 14) {
                            contextStructureRingCard(ring: ring, hasCommittedTotals: contextUsage.hasCommittedTokenTotals)
                            promptCacheHitRateCard(cachePresentation, promptCacheStatus: contextUsage.promptCacheStatus)

                            DisclosureGroup(isExpanded: $showContextDiagnostics) {
                                LazyVGrid(
                                    columns: [GridItem(.adaptive(minimum: 112), alignment: .leading)],
                                    alignment: .leading,
                                    spacing: 12
                                ) {
                                    contextMetric(title: String(localized: "chat.context.metric.measurement"),
                                        value: contextUsage.contextIsEstimated
                                            ? String(localized: "chat.context.metric.estimated_request")
                                            : String(localized: "chat.context.metric.measured_request"))
                                    if let request = contextUsage.cacheDiagnosticRequestID {
                                        contextMetric(title: String(localized: "chat.context.metric.cache_request"), value: request)
                                    }
                                    if let attempt = contextUsage.cacheDiagnosticAttemptID {
                                        contextMetric(title: String(localized: "chat.context.metric.cache_attempt"), value: attempt)
                                    }
                                    if contextUsage.hasEstimatedBreakdown {
                                        contextMetric(title: String(localized: "chat.context.metric.active"), value: "\(contextUsage.activeMessageTokens)")
                                        contextMetric(title: String(localized: "chat.context.metric.memory"), value: "\(contextUsage.longTermMemoryTokens)")
                                        contextMetric(title: String(localized: "chat.context.metric.preferences"), value: "\(contextUsage.userPreferencesTokens)")
                                        contextMetric(title: String(localized: "chat.context.metric.mcp"), value: "\(contextUsage.mcpServersTokens)")
                                        contextMetric(title: String(localized: "chat.context.metric.skills"), value: "\(contextUsage.uploadedSkillsTokens)")
                                        contextMetric(title: String(localized: "chat.context.metric.documents"), value: "\(contextUsage.uploadedDocumentsTokens)")
                                    }
                                    if let status = contextUsage.promptCacheStatus {
                                        contextMetric(
                                            title: String(localized: "chat.context.metric.prompt_cache"),
                                            value: promptCacheStatusLabel(status)
                                        )
                                    }
                                    contextMetric(
                                        title: String(localized: "chat.context.metric.cache_hit_rate"),
                                        value: cachePresentation.hitRatePercent.map { ($0 / 100.0).formatted(.percent.precision(.fractionLength(1))) }
                                            ?? String(localized: "chat.context.metric.cache_unknown")
                                    )
                                    if let value = contextUsage.cacheReportedRequests {
                                        contextMetric(title: String(localized: "chat.context.metric.cache_reported"), value: value.formatted())
                                    }
                                    if let value = contextUsage.cacheUnreportedRequests, value > 0 {
                                        contextMetric(title: String(localized: "chat.context.metric.cache_unreported"), value: value.formatted())
                                    }
                                    if let value = contextUsage.cachedInputTokens {
                                        contextMetric(
                                            title: String(localized: "chat.context.metric.cache_read"),
                                            value: formattedTokenCount(value)
                                        )
                                    }
                                    if let value = contextUsage.cacheWriteInputTokens {
                                        contextMetric(
                                            title: String(localized: "chat.context.metric.cache_write"),
                                            value: formattedTokenCount(value)
                                        )
                                    }
                                    if contextUsage.hasEstimatedBreakdown {
                                        contextMetric(title: String(localized: "chat.context.metric.supplemental"), value: "\(contextUsage.supplementalTokens)")
                                        contextMetric(title: String(localized: "chat.context.metric.archived"), value: "\(contextUsage.archivedMessageCount)")
                                    }
                                }
                                .padding(.top, 8)
                            } label: {
                                Text(String(localized: "chat.context.diagnostics.header"))
                                    .font(.subheadline.weight(.medium))
                                    .foregroundStyle(DesignTokens.secondaryContentColor)
                                    .frame(minHeight: 40)
                            }
                            .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                            .accessibilityIdentifier("chat.context.diagnostics")

                            if let lastCompactedAt = contextUsage.lastCompactedAt {
                                Text("\(String(localized: "chat.context.last_compact.prefix"))\(lastCompactedAt.formatted(date: .abbreviated, time: .shortened))")
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                            }

                            Button {
                                runCompact()
                            } label: {
                                HStack(spacing: 8) {
                                    if isCompacting {
                                        ProgressView()
                                            .controlSize(.small)
                                    } else {
                                        Image(systemName: "rectangle.compress.vertical")
                                            .font(.subheadline.weight(.medium))
                                    }
                                    Text(
                                        isCompacting
                                            ? String(localized: "chat.context.compact.running", defaultValue: "Compacting…")
                                            : String(localized: "chat.context.compact.now", defaultValue: "Compact Context Now")
                                    )
                                }
                                .font(.subheadline.weight(.medium))
                                .frame(maxWidth: .infinity)
                            }
                            .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 12))
                            .disabled(isSavingMemoryProfile || isCompacting)
                            .accessibilityIdentifier("chat.context.compact.now")

                            if let errorMessage, !errorMessage.isEmpty {
                                Text(errorMessage)
                                    .font(.footnote)
                                    .foregroundColor(.red)
                            } else if let noticeMessage, !noticeMessage.isEmpty {
                                Text(noticeMessage)
                                    .font(.footnote)
                                    .foregroundColor(.secondary)
                            }

                            if !contextUsage.suggestionDetails.isEmpty {
                                VStack(alignment: .leading, spacing: 8) {
                                    ForEach(contextUsage.suggestionDetails) { suggestion in
                                        contextSuggestionCard(suggestion)
                                    }
                                }
                            } else if !contextUsage.suggestions.isEmpty {
                                VStack(alignment: .leading, spacing: 6) {
                                    ForEach(contextUsage.suggestions, id: \.self) { suggestion in
                                        Text("• \(suggestion)")
                                            .font(.caption)
                                            .foregroundColor(.secondary)
                                    }
                                }
                            }
                        }
                        .padding(.vertical, 4)
                    } else {
                        Text(String(localized: "chat.context.usage.empty"))
                            .font(.subheadline)
                            .foregroundColor(.secondary)
                    }
                } header: {
                    Text(String(localized: "chat.context.usage.header"))
                } footer: {
                    Text(String(localized: "chat.context.usage.footer"))
                }
            }

            if displayMode == .context && selectedContextPane == .knowledge {
                Section {
                    HStack(spacing: 8) {
                        TextField(String(localized: "chat.context.search.placeholder"), text: $memorySearchQuery)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled(true)
                        Button {
                            runMemorySearch()
                        } label: {
                            ZStack {
                                Text(String(localized: "chat.context.search.action"))
                                    .opacity(isSearchingMemory ? 0 : 1)
                                if isSearchingMemory {
                                    ProgressView()
                                }
                            }
                            .frame(minWidth: 44)
                        }
                        .buttonStyle(NolaSecondaryButtonStyle())
                        .disabled(isSearchingMemory || memorySearchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }

                    if memorySearchResults.isEmpty {
                        Text(String(localized: "chat.context.search.empty"))
                            .font(.caption)
                            .foregroundColor(.secondary)
                    } else {
                        ForEach(memorySearchResults) { hit in
                            VStack(alignment: .leading, spacing: 6) {
                                HStack(alignment: .top) {
                                    Text(hit.sourceLabel)
                                        .font(.caption.weight(.semibold))
                                        .foregroundColor(.primary)
                                    Spacer()
                                    if hit.score > 0 {
                                        Text("\(String(localized: "chat.context.search.score_prefix")) \(hit.score)")
                                            .font(.caption2)
                                            .foregroundColor(.secondary)
                                    }
                                }
                                Text(hit.preview)
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                                    .lineLimit(3)
                            }
                            .padding(.vertical, 4)
                        }
                    }
                } header: {
                    Text(String(localized: "chat.context.search.header"))
                } footer: {
                    Text(String(localized: "chat.context.search.footer"))
                }
            }

            if displayMode == .context {
                if selectedContextPane == .overview {
                    Section {
                        TextEditor(text: $sessionMemory)
                            .frame(minHeight: 140)
                            .font(.body)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.cardBackgroundColor)
                            .accessibilityIdentifier("chat-context-session-memory")
                    } header: {
                        Text(String(localized: "chat.context.session.header"))
                    } footer: {
                        Text(String(localized: "chat.context.session.footer"))
                    }
                }

                if selectedContextPane == .knowledge {
                    Section {
                        TextEditor(text: $knowledgePoints)
                            .frame(minHeight: 140)
                            .font(.body)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.cardBackgroundColor)
                            .accessibilityIdentifier("chat-context-knowledge")
                    } header: {
                        HStack {
                            Text(String(localized: "chat.context.knowledge.header"))
                            Spacer()
                        }
                    } footer: {
                        Text(String(localized: "chat.context.knowledge.draft_footer"))
                    }

                    Section {
                        TextEditor(text: $conversationWiki)
                            .frame(minHeight: 170)
                            .font(.body)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.cardBackgroundColor)
                            .accessibilityIdentifier("chat-context-wiki")
                    } header: {
                        Text(String(localized: "chat.context.wiki.header"))
                    } footer: {
                        Text(String(localized: "chat.context.wiki.footer"))
                    }

                    Section {
                        TextEditor(text: $longTermMemory)
                            .frame(minHeight: 130)
                            .font(.body)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.cardBackgroundColor)
                    } header: {
                        Text(String(localized: "chat.context.long_term.header"))
                    } footer: {
                        Text(String(localized: "chat.context.long_term.footer"))
                    }

                    Section {
                        TextEditor(text: $userPreferences)
                            .frame(minHeight: 130)
                            .font(.body)
                            .scrollContentBackground(.hidden)
                            .background(DesignTokens.cardBackgroundColor)
                    } header: {
                        Text(String(localized: "chat.context.preferences.header"))
                    } footer: {
                        Text(String(localized: "chat.context.preferences.footer"))
                    }

                    Section {
                        Button {
                            saveChanges(dismissAfterSaving: false)
                        } label: {
                            HStack(spacing: 8) {
                                ZStack {
                                    if isSavingMemoryProfile {
                                        ProgressView()
                                            .controlSize(.small)
                                    }
                                }
                                .frame(width: 20, height: 20)
                                Text(String(localized: "chat.context.memory.save"))
                            }
                            .font(.subheadline.weight(.semibold))
                            .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
                        .disabled(!hasUnsavedChanges || isSavingMemoryProfile || isCompacting)
                    }
                }

                if selectedContextPane == .overview {
                    Section {
                        if let errorMessage, !errorMessage.isEmpty {
                            Text(errorMessage)
                                .font(.footnote)
                                .foregroundColor(.red)
                                .accessibilityIdentifier("chat.context.maintenance.error")
                        }
                        if let noticeMessage, !noticeMessage.isEmpty {
                            Text(noticeMessage)
                                .font(.footnote)
                                .foregroundColor(.secondary)
                                .accessibilityIdentifier("chat.context.maintenance.notice")
                        }
                        Button {
                            runCompact()
                        } label: {
                            HStack(spacing: 8) {
                                ZStack {
                                    if isCompacting {
                                        ProgressView()
                                            .controlSize(.small)
                                    } else {
                                        Image(systemName: "rectangle.compress.vertical")
                                            .font(.subheadline.weight(.medium))
                                    }
                                }
                                .frame(width: 20, height: 20)
                                Text(
                                    isCompacting
                                        ? String(localized: "chat.context.compact.running", defaultValue: "Compacting…")
                                        : String(localized: "chat.context.compact.now", defaultValue: "Compact Context Now")
                                )
                            }
                            .font(.subheadline.weight(.medium))
                            .frame(maxWidth: .infinity)
                        }
                        .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 12))
                        .disabled(isSavingMemoryProfile || isCompacting)
                        .accessibilityIdentifier("chat.context.compact.run")

                        Button(String(localized: "chat.context.reload")) {
                            guard !isReloading else { return }
                            isReloading = true
                            errorMessage = nil
                            Task { @MainActor in
                                defer { isReloading = false }
                                do {
                                    noticeMessage = try await onReload()
                                    await loadDelegationTree()
                                    initialDocuments = uploadedDocuments
                                    initialMemoryText = [sessionMemory, longTermMemory, userPreferences]
                                    initialKnowledgeText = [knowledgePoints, conversationWiki]
                                    initialSkills = uploadedSkills
                                    initialMCPServers = mcpServers
                                } catch { errorMessage = error.localizedDescription }
                            }
                        }
                        .font(.footnote)
                        .disabled(hasUnsavedChanges || isCompacting || isReloading)
                    } header: {
                        Text(String(localized: "chat.context.compact.header"))
                    } footer: {
                        Text(String(localized: "chat.context.compact.footer"))
                    }
                }
            }

            if displayMode == .context && selectedContextPane == .tools {
                Section {
                    if !hostMCPServers.isEmpty {
                        hostMCPServersList(items: hostMCPServers)
                    }
                    if !mcpServers.isEmpty {
                        localMCPServersReadOnlyList(items: mcpServers)
                    }
                    if hostMCPServers.isEmpty && mcpServers.isEmpty {
                        Text(String(localized: "chat.context.mcp.empty"))
                            .font(.subheadline)
                            .foregroundColor(.secondary)
                    }
                } header: {
                    Text(String(localized: "chat.context.mcp.header"))
                } footer: {
                    if !hostMCPServers.isEmpty && !mcpServers.isEmpty {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(String(localized: "chat.context.mcp.host.footer"))
                            Text(String(localized: "chat.context.mcp.local.footer"))
                        }
                    } else if !hostMCPServers.isEmpty {
                        Text(String(localized: "chat.context.mcp.host.footer"))
                    } else {
                        Text(String(localized: "chat.context.mcp.local.footer"))
                    }
                }
            }

            if displayMode == .skills {
                Section {
                    VStack(alignment: .leading, spacing: 10) {
                        Text(String(localized: "chat.context.skills.library"))
                            .font(.title3.weight(.semibold))
                        Text(String(localized: "chat.context.skills.library.footer"))
                            .font(.caption)
                            .foregroundColor(.secondary)
                    }

                    HStack(spacing: 10) {
                        Label(
                            "\(uploadedSkills.filter(\.enabled).count + hostUploadedSkills.filter(\.enabled).count) \(String(localized: "chat.context.skills.enabled_count"))",
                            systemImage: "checkmark.circle.fill"
                        )
                        Spacer()
                        Text("\(uploadedSkills.count + hostUploadedSkills.count) \(String(localized: "chat.context.skills.total_count"))")
                    }
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                } header: {
                    Text(String(localized: "chat.context.skills.header"))
                }

                skillGallery(items: $uploadedSkills, hostItems: hostUploadedSkills)

                Section {
                    Button {
                        uploadedSkills.append(UserUploadedContextItem(
                            name: String(localized: "chat.context.skills.new_skill_name"),
                            content: String(localized: "chat.context.skills.template.body"),
                            description: String(localized: "chat.context.skills.new_skill_description"),
                            enabled: true
                        ))
                        selectedSkillID = uploadedSkills.last?.id
                        noticeMessage = String(localized: "chat.context.skills.template_created")
                    } label: {
                        Label(String(localized: "chat.context.skills.create_template"), systemImage: "plus")
                    }
                    Button {
                        contextFileImporterTarget = .skill
                        contextImportOwner = ContextFileImportOwner(conversationID: conversationID)
                        showContextFileImporter = true
                    } label: {
                        Label(String(localized: "chat.context.skills.upload_file"), systemImage: "square.and.arrow.down")
                    }
                } footer: {
                    Text(String(localized: "chat.context.skills.footer"))
                }
            }

            if displayMode == .context && selectedContextPane == .tools {
                Section {
                    if documentsReadable {
                        uploadedItemsList(
                            items: $uploadedDocuments,
                            emptyText: hostUploadedDocuments.isEmpty ? String(localized: "chat.context.documents.empty") : ""
                        )
                    } else {
                        Text("chat.context.documents.read_error").foregroundStyle(.secondary)
                    }
                    hostDocumentsList(items: hostUploadedDocuments)
                    Button {
                        contextFileImporterTarget = .document
                        contextImportOwner = ContextFileImportOwner(conversationID: conversationID)
                        showContextFileImporter = true
                    } label: {
                        Label(String(localized: "chat.context.documents.upload"), systemImage: "doc.badge.plus")
                    }
                    .disabled(!documentsReadable)
                } header: {
                    Text(String(localized: "chat.context.documents.header"))
                } footer: {
                    Text(String(localized: "chat.context.documents.footer"))
                }



                Section {
                    Button { showsAccess = true } label: {
                        Label(String(localized: "chat.access.title"), systemImage: "hand.raised")
                    }
                    .disabled(conversationID == nil)
                    .sheet(isPresented: $showsAccess) { accessSheet() }
                }

            }

            if !(displayMode == .context && selectedContextPane == .overview),
               let errorMessage, !errorMessage.isEmpty {
                Section {
                    Text(errorMessage)
                        .font(.footnote)
                        .foregroundColor(.red)
                }
            }

            if !(displayMode == .context && selectedContextPane == .overview),
               let noticeMessage, !noticeMessage.isEmpty {
                Section {
                    Text(noticeMessage)
                        .font(.footnote)
                        .foregroundColor(.secondary)
                }
            }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .navigationTitle(sheetTitle)
        .navigationBarTitleDisplayMode(.inline)
        .fileImporter(
            isPresented: $showContextFileImporter,
            allowedContentTypes: [.data],
            allowsMultipleSelection: true
        ) { result in
            guard contextImportOwner?.conversationID == conversationID, contextImportOwner != nil else { return }
            contextImportOwner = nil
            switch contextFileImporterTarget {
            case .skill:
                let count = uploadedSkills.count
                importUploadedFiles(result, into: $uploadedSkills)
                if uploadedSkills.count > count { selectedSkillID = uploadedSkills.last?.id }
            case .document:
                importContextDocuments(result)
            }
        }
        .navigationBarBackButtonHidden(embeddedInNavigationStack && (hasUnsavedChanges || isSavingMemoryProfile))
        .toolbar {
            if !embeddedInNavigationStack || hasUnsavedChanges || isSavingMemoryProfile {
                ToolbarItem(placement: .cancellationAction) {
                    Button {
                        if hasUnsavedChanges { confirmsDiscard = true }
                        else { dismiss() }
                    } label: {
                        if embeddedInNavigationStack {
                            Image(systemName: "chevron.backward").accessibilityLabel(L10n.back)
                        } else {
                            Text(L10n.cancel)
                        }
                    }
                    .disabled(isSavingMemoryProfile || isCompacting)
                    .accessibilityIdentifier("chat.context.cancel")
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.commonSave) {
                    saveChanges(dismissAfterSaving: true)
                }
                .disabled(isSavingMemoryProfile || isCompacting || (displayMode == .context && !hasUnsavedChanges))
                .accessibilityIdentifier("chat.context.save")
            }
        }
        .alert(Text("common.discard_changes"), isPresented: $confirmsDiscard) {
            Button("common.discard", role: .destructive) { onDiscard(); dismiss() }
                .accessibilityIdentifier("chat.context.discard")
            Button("model.setup.keep_editing", role: .cancel) {}
                .accessibilityIdentifier("chat.context.keep_editing")
        }
        .disabled(isSavingMemoryProfile || isCompacting || isReloading || documentImportTask != nil)
        .overlay { if documentImportTask != nil { ProgressView() } }
        .interactiveDismissDisabled(isSavingMemoryProfile || isCompacting || hasUnsavedChanges || documentImportTask != nil)
        .onDisappear {
            documentImportTask?.cancel()
            documentImportTask = nil
        }
        .onChange(of: conversationID) { _, _ in
            documentImportTask?.cancel()
            documentImportTask = nil
            contextImportOwner = nil
            showContextFileImporter = false
            selectedContextPane = .overview
            memorySearchQuery = ""
            memorySearchResults = []
            initialDocuments = uploadedDocuments
            initialMemoryText = [sessionMemory, longTermMemory, userPreferences]
            initialKnowledgeText = [knowledgePoints, conversationWiki]
            initialSkills = uploadedSkills
            initialMCPServers = mcpServers
            errorMessage = nil
            noticeMessage = nil
            selectedFocusTaskID = nil
        }
        .confirmationDialog(
            String(localized: "chat.context.mcp.delete_title"),
            isPresented: Binding(
                get: { pendingMCPDeletionID != nil },
                set: { if !$0 { pendingMCPDeletionID = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button(String(localized: "chat.context.delete"), role: .destructive) {
                deletePendingMCPServer()
            }
            Button(L10n.cancel, role: .cancel) {
                pendingMCPDeletionID = nil
            }
        } message: {
            Text(String(localized: "chat.context.mcp.delete_message"))
        }
    }

    private func contextPaneTitle(_ pane: ContextPane) -> String {
        switch pane {
        case .overview:
            return String(localized: "chat.context.pane.overview")
        case .knowledge:
            return String(localized: "chat.context.pane.knowledge")
        case .tools:
            return String(localized: "chat.context.pane.tools")
        }
    }

    private var sheetTitle: String {
        switch displayMode {
        case .context:
            return NSLocalizedString("chat.context.title", value: "Context", comment: "Chat context title")
        case .skills:
            return String(localized: "chat.context.skills.header")
        }
    }

    private var sheetSubtitle: String {
        switch displayMode {
        case .context:
            return NSLocalizedString("chat.context.sheet.subtitle", value: "Review context usage, organize session memory, and maintain long-term memory and user preferences across conversations.", comment: "Chat context sheet subtitle")
        case .skills:
            return String(localized: "chat.context.skills.sheet_subtitle")
        }
    }

    private func saveChanges(dismissAfterSaving: Bool) {
        switch displayMode {
        case .context:
            let snapshot = knowledgeSaveSnapshot
            isSavingMemoryProfile = true
            errorMessage = nil
            Task { @MainActor in
                defer { isSavingMemoryProfile = false }
                var savedAnyPart = false
                do {
                    let memoryProfileChanged = initialMemoryText != [sessionMemory, longTermMemory, userPreferences]
                        || initialSkills != uploadedSkills
                        || initialMCPServers != mcpServers
                    if memoryProfileChanged {
                        try await onSaveMemoryProfile()
                        initialMemoryText = [sessionMemory, longTermMemory, userPreferences]
                        initialSkills = uploadedSkills
                        initialMCPServers = mcpServers
                        savedAnyPart = true
                    }
                    if let onSaveUploadedDocuments, let initialDocuments, initialDocuments != uploadedDocuments {
                        uploadedDocuments = try onSaveUploadedDocuments(uploadedDocuments)
                        self.initialDocuments = uploadedDocuments
                        savedAnyPart = true
                    }
                    if initialKnowledgeText != [snapshot.knowledgePoints, snapshot.wiki] {
                        try await onSaveConversationKnowledge(snapshot)
                        initialKnowledgeText = [snapshot.knowledgePoints, snapshot.wiki]
                    }
                    if dismissAfterSaving { dismiss() }
                } catch {
                    let partialNotice = savedAnyPart
                        ? NSLocalizedString("chat.context.partial_save", value: "Some changes were saved. Your remaining edits are retained; retry Save to finish.", comment: "Partial context save failure") + "\n"
                        : ""
                    errorMessage = partialNotice + error.localizedDescription
                }
            }
        case .skills:
            isSavingMemoryProfile = true
            errorMessage = nil
            Task {
                do {
                    try await onSaveMemoryProfile()
                    dismiss()
                } catch {
                    errorMessage = error.localizedDescription
                }
                isSavingMemoryProfile = false
            }
        }
    }

    private var knowledgeSaveSnapshot: ConversationKnowledgeSaveSnapshot {
        ConversationKnowledgeSaveSnapshot(
            conversationID: conversationID,
            knowledgePoints: knowledgePoints,
            wiki: conversationWiki
        )
    }

    private func runCompact() {
        guard !isCompacting else { return }
        isCompacting = true
        errorMessage = nil
        noticeMessage = nil
        Task {
            do {
                noticeMessage = try await onCompact()
                NolaHaptics.success()
            } catch {
                errorMessage = error.localizedDescription
            }
            isCompacting = false
        }
    }

    private func runMemorySearch() {
        isSearchingMemory = true
        errorMessage = nil
        Task {
            do {
                memorySearchResults = try await onSearchMemory(memorySearchQuery)
            } catch {
                errorMessage = error.localizedDescription
            }
            isSearchingMemory = false
        }
    }

    private func ringSegmentColor(_ kind: IOSContextRingSegment.Kind) -> Color {
        switch kind {
        case .system: return Color(red: 0.24, green: 0.52, blue: 0.94)
        case .tools: return Color(red: 0.58, green: 0.38, blue: 0.92)
        case .memory: return Color(red: 0.16, green: 0.68, blue: 0.56)
        case .history: return Color(red: 0.92, green: 0.56, blue: 0.20)
        }
    }

    private func cacheTierTint(_ tier: IOSPromptCacheRatePresentation.Tier) -> Color {
        switch tier {
        case .high: return DesignTokens.successColor
        case .medium: return DesignTokens.warningColor
        case .low, .empty: return .secondary
        }
    }

    @ViewBuilder
    private func contextStructureRingCard(ring: IOSContextRingModel, hasCommittedTotals: Bool) -> some View {
        HStack(alignment: .center, spacing: 16) {
            ZStack {
                Circle()
                    .stroke(Color.secondary.opacity(0.14), lineWidth: 12)
                ForEach(ring.segments) { segment in
                    let span = segment.endFraction - segment.startFraction
                    if span > 0.002 {
                        Circle()
                            .trim(from: segment.startFraction, to: segment.endFraction)
                            .stroke(
                                ringSegmentColor(segment.kind),
                                style: StrokeStyle(lineWidth: 12, lineCap: .round)
                            )
                            .rotationEffect(.degrees(-90))
                    }
                }
                VStack(spacing: 2) {
                    Text("\(ring.percentage)%")
                        .font(.title3.weight(.bold).monospacedDigit())
                        .foregroundStyle(ring.percentage >= 80 ? DesignTokens.warningColor : DesignTokens.contentColor)
                    Text("\(IOSContextRingModel.compactTokens(ring.totalTokens)) / \(IOSContextRingModel.compactTokens(ring.tokenLimit))")
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                }
                .padding(.horizontal, 8)
            }
            .frame(width: 112, height: 112)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("chat.context.ring")

            VStack(alignment: .leading, spacing: 8) {
                LazyVGrid(
                    columns: [
                        GridItem(.flexible(), alignment: .leading),
                        GridItem(.flexible(), alignment: .leading),
                    ],
                    alignment: .leading,
                    spacing: 8
                ) {
                    ForEach(ring.segments) { segment in
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Circle()
                                .fill(ringSegmentColor(segment.kind))
                                .frame(width: 8, height: 8)
                            VStack(alignment: .leading, spacing: 1) {
                                Text(NSLocalizedString(segment.kind.titleKey, value: segment.kind.defaultTitle, comment: "Context ring legend segment"))
                                    .font(.caption2.weight(.medium))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                Text(IOSContextRingModel.compactTokens(segment.tokens))
                                    .font(.caption.weight(.semibold).monospacedDigit())
                                    .foregroundStyle(.primary)
                                    .lineLimit(1)
                            }
                        }
                    }
                }

                if !hasCommittedTotals {
                    Label(String(localized: "chat.context.metric.occupancy_unknown"), systemImage: "info.circle")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private func promptCacheHitRateCard(
        _ cache: IOSPromptCacheRatePresentation,
        promptCacheStatus: String?
    ) -> some View {
        let tint = cacheTierTint(cache.tier)
        HStack(spacing: 12) {
            Image(systemName: cache.tier == .empty ? "bolt.slash" : "bolt.fill")
                .font(.subheadline.weight(.semibold))
                .foregroundStyle(tint)
                .frame(width: 32, height: 32)
                .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 9, style: .continuous))

            VStack(alignment: .leading, spacing: 2) {
                Text(NSLocalizedString("chat.context.cache.card_title", value: "Prompt Cache Hit Rate", comment: "Prompt cache hit rate card title"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.primary)
                if cache.hitRatePercent != nil {
                    if let cached = cache.cachedInputTokens, let total = cache.totalInputTokens {
                        Text(String(
                            format: NSLocalizedString("chat.context.cache.hit_ratio_format", value: "Hit %@ / Input %@", comment: "Prompt cache hit over input tokens"),
                            IOSContextRingModel.compactTokens(cached),
                            IOSContextRingModel.compactTokens(total)
                        ))
                        .font(.caption2.monospacedDigit())
                        .foregroundStyle(.secondary)
                    } else if let status = promptCacheStatus {
                        Text(promptCacheStatusLabel(status))
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                    }
                } else {
                    Text(NSLocalizedString("chat.context.cache.no_data", value: "No cache data yet", comment: "No prompt cache data yet"))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }

            Spacer(minLength: 8)

            Text(cache.formattedRate)
                .font(.subheadline.weight(.bold).monospacedDigit())
                .foregroundStyle(tint)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(tint.opacity(0.12), in: Capsule())
        }
        .padding(12)
        .background(tint.opacity(0.07), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(tint.opacity(0.22), lineWidth: 0.75)
        )
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("chat.context.cache_hit_card")
    }

    private func contextMetric(title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title)
                .font(.caption2)
                .foregroundColor(.secondary)
            Text(value)
                .font(.caption.weight(.semibold))
                .foregroundColor(.primary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func formattedTokenCount(_ value: Int) -> String {
        if value >= 1_000_000 {
            return String(format: "%.1fM", Double(value) / 1_000_000)
        }
        if value >= 1_000 {
            return String(format: "%.1fK", Double(value) / 1_000)
        }
        return String(value)
    }

    private func promptCacheStatusLabel(_ status: String) -> String {
        switch status {
        case "disabled": return String(localized: "chat.context.cache.disabled")
        case "invalid_identity": return String(localized: "chat.context.cache.invalid")
        case "first_request": return String(localized: "chat.context.cache.first_request")
        case "hit": return String(localized: "chat.context.cache.hit")
        case "write": return String(localized: "chat.context.cache.write")
        case "miss": return String(localized: "chat.context.cache.miss")
        case "stable_candidate": return String(localized: "chat.context.cache.candidate")
        default: return String(localized: "chat.context.cache.unknown")
        }
    }

    private func contextSuggestionTint(
        _ severity: ConversationContextUsage.ContextSuggestion.Severity
    ) -> Color {
        switch severity {
        case .high:
            return DesignTokens.dangerColor
        case .medium:
            return DesignTokens.warningColor
        case .low:
            return DesignTokens.primaryColor
        case .info:
            return .secondary
        }
    }

    private func contextSuggestionCard(
        _ suggestion: ConversationContextUsage.ContextSuggestion
    ) -> some View {
        let tint = contextSuggestionTint(suggestion.severity)
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 8) {
                Text(suggestion.title)
                    .font(.caption.weight(.semibold))
                    .foregroundColor(.primary)
                Spacer()
                if suggestion.estimatedSavingsTokens > 0 {
                    Text("~\(suggestion.estimatedSavingsTokens) \(String(localized: "chat.context.tokens"))")
                        .font(.caption2)
                        .foregroundColor(.secondary)
                }
            }
            if !suggestion.detail.isEmpty {
                Text(suggestion.detail)
                    .font(.caption)
                    .foregroundColor(.secondary)
            }
        }
        .padding(14)
        .background(tint.opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(tint.opacity(0.28), lineWidth: 1)
        )
    }

    private func uploadedItemsList(items: Binding<[UserUploadedContextItem]>, emptyText: String) -> some View {
        Group {
            if items.wrappedValue.isEmpty && !emptyText.isEmpty {
                Text(emptyText)
                    .font(.subheadline)
                    .foregroundColor(.secondary)
            }
            ForEach(items) { $item in
                VStack(alignment: .leading, spacing: 8) {
                    Toggle(String(localized: "chat.context.toggle.enabled"), isOn: $item.enabled)
                    TextField(String(localized: "chat.context.field.name"), text: $item.name)
                    Text("\(item.content.count) \(String(localized: "chat.context.unit.characters"))")
                        .font(.caption)
                        .foregroundColor(.secondary)
                    TextEditor(text: $item.content)
                        .frame(minHeight: 90)
                        .font(.caption)
                        .scrollContentBackground(.hidden)
                        .background(DesignTokens.cardBackgroundColor)
                }
                .padding(.vertical, 4)
            }
            .onDelete { offsets in
                items.wrappedValue.remove(atOffsets: offsets)
            }
        }
    }

    @ViewBuilder
    private func skillGallery(
        items: Binding<[UserUploadedContextItem]>,
        hostItems: [UserUploadedContextItem]
    ) -> some View {
        let hasSkills = !items.wrappedValue.isEmpty || !hostItems.isEmpty
        if !hasSkills {
            Section {
                ContentUnavailableView(
                    String(localized: "chat.context.skills.empty_title"),
                    systemImage: "shippingbox",
                    description: Text(String(localized: "chat.context.skills.empty"))
                )
            }
        } else {
            ForEach(SkillVisualCategory.allCases) { category in
                let localItems = items.wrappedValue.filter {
                    skillCategory(for: $0) == category
                }
                let remoteItems = hostItems.filter { skillCategory(for: $0) == category }
                if !localItems.isEmpty || !remoteItems.isEmpty {
                    Section {
                        LazyVGrid(
                            columns: [GridItem(.adaptive(minimum: 148), spacing: 12)],
                            alignment: .leading,
                            spacing: 12
                        ) {
                            ForEach(localItems) { skill in
                                localSkillCard(
                                    item: safeSkillBinding(for: skill.id, fallback: skill, in: items),
                                    skillID: skill.id,
                                    items: items,
                                    category: category
                                )
                            }
                            ForEach(remoteItems) { item in
                                hostSkillCard(item: item, category: category)
                            }
                        }
                        .padding(.vertical, 4)
                    } header: {
                        Label(skillCategoryTitle(category), systemImage: skillCategorySymbol(category))
                    }
                }
            }
        }
    }

    private func safeSkillBinding(
        for id: UUID,
        fallback: UserUploadedContextItem,
        in items: Binding<[UserUploadedContextItem]>
    ) -> Binding<UserUploadedContextItem> {
        Binding(
            get: {
                items.wrappedValue.first(where: { $0.id == id }) ?? fallback
            },
            set: { updated in
                if let index = items.wrappedValue.firstIndex(where: { $0.id == id }) {
                    items.wrappedValue[index] = updated
                }
            }
        )
    }

    private func localSkillCard(
        item: Binding<UserUploadedContextItem>,
        skillID: UUID,
        items: Binding<[UserUploadedContextItem]>,
        category: SkillVisualCategory
    ) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top) {
                skillCategoryIcon(category)
                Spacer(minLength: 8)
                Toggle("", isOn: item.enabled)
                    .labelsHidden()
                    .controlSize(.small)
                    .accessibilityLabel(String(localized: "chat.context.toggle.enabled"))
            }

            NavigationLink {
                LocalSkillDetailContainer(exists: items.wrappedValue.contains { $0.id == skillID }) {
                    localSkillDetail(item: item, category: category)
                }
            } label: {
                VStack(alignment: .leading, spacing: 5) {
                    Text(skillDisplayName(item.wrappedValue))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(2)
                    Text(skillSummary(item.wrappedValue))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(3)
                    HStack(spacing: 4) {
                        Text(String(localized: "chat.context.skills.local"))
                        Spacer(minLength: 4)
                    }
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(.tertiary)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(NolaActionButtonStyle())
        }
        .padding(14)
        .frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
        .background(Color.secondary.opacity(0.055), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
    }

    private func hostSkillCard(
        item: UserUploadedContextItem,
        category: SkillVisualCategory
    ) -> some View {
        NavigationLink {
            hostSkillDetail(item: item, category: category)
        } label: {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top) {
                    skillCategoryIcon(category)
                    Spacer(minLength: 8)
                    Image(systemName: item.enabled ? "checkmark.circle.fill" : "circle")
                        .foregroundStyle(item.enabled ? DesignTokens.successColor : Color.secondary)
                }
                Text(skillDisplayName(item))
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(2)
                Text(skillSummary(item))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
                HStack(spacing: 4) {
                    Text(String(localized: "chat.context.skills.host"))
                    Spacer(minLength: 4)
                }
                .font(.caption2.weight(.medium))
                .foregroundStyle(.tertiary)
            }
            .padding(14)
            .frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
            .background(Color.secondary.opacity(0.055), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(NolaActionButtonStyle())
    }

    private func localSkillDetail(
        item: Binding<UserUploadedContextItem>,
        category: SkillVisualCategory
    ) -> some View {
        Form {
            Group {
            Section {
                HStack(spacing: 12) {
                    skillCategoryIcon(category)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(skillCategoryTitle(category))
                            .font(.subheadline.weight(.semibold))
                        Text(String(localized: "chat.context.skills.local_editable"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                    Spacer()
                    Toggle(String(localized: "chat.context.toggle.enabled"), isOn: item.enabled)
                        .labelsHidden()
                }
            }
            Section {
                GitHubSkillSourceLink(reference: item.wrappedValue.packageReference)
                TextField(String(localized: "chat.context.skills.name"), text: item.name)
                TextField(String(localized: "chat.context.skills.description"), text: item.description, axis: .vertical)
                    .lineLimit(2...5)
            } header: {
                Text(String(localized: "chat.context.skills.identity"))
            }
            Section {
                TextEditor(text: item.content)
                    .frame(minHeight: 260)
                    .font(.system(.caption, design: .monospaced))
                    .scrollContentBackground(.hidden)
                    .background(DesignTokens.cardBackgroundColor)
            } header: {
                HStack {
                    Text(String(localized: "chat.context.skills.instructions"))
                    Spacer()
                    Text("\(item.wrappedValue.content.count) \(String(localized: "chat.context.unit.characters"))")
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                }
            }
            Section {
                Button {
                    onUseSkill(skillInvocation(for: item.wrappedValue))
                } label: {
                    Label(String(localized: "chat.context.skills.use"), systemImage: "arrow.turn.down.left")
                }
                Button {
                    let invocation = skillInvocation(for: item.wrappedValue)
                    UIPasteboard.general.string = invocation
                    noticeMessage = String(localized: "chat.context.skills.copied")
                } label: {
                    Label(String(localized: "chat.context.copy"), systemImage: "doc.on.doc")
                }
                Button(role: .destructive) {
                    pendingSkillDeletionID = item.wrappedValue.id
                } label: {
                    Label(String(localized: "chat.context.delete"), systemImage: "trash")
                }
            }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .navigationTitle(skillDisplayName(item.wrappedValue))
        .navigationBarTitleDisplayMode(.inline)
        .confirmationDialog(
            String(localized: "chat.context.skills.delete_title"),
            isPresented: Binding(
                get: { pendingSkillDeletionID == item.wrappedValue.id },
                set: { if !$0 && pendingSkillDeletionID == item.wrappedValue.id { pendingSkillDeletionID = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button(String(localized: "chat.context.delete"), role: .destructive) {
                deletePendingSkill()
            }
            Button(L10n.cancel, role: .cancel) {
                pendingSkillDeletionID = nil
            }
        } message: {
            Text(String(localized: "chat.context.skills.delete_message"))
        }
    }

    private func hostSkillDetail(
        item: UserUploadedContextItem,
        category: SkillVisualCategory
    ) -> some View {
        List {
            Group {
            Section {
                HStack(spacing: 12) {
                    skillCategoryIcon(category)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(skillDisplayName(item))
                            .font(.headline)
                        Text(String(localized: "chat.context.skills.host_managed"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                GitHubSkillSourceLink(reference: item.packageReference)
            }
            if !item.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Section(String(localized: "chat.context.skills.purpose")) {
                    Text(item.description)
                }
            }
            Section(String(localized: "chat.context.skills.instructions")) {
                Text(item.content)
                    .font(.system(.caption, design: .monospaced))
                    .textSelection(.enabled)
            }
            Section {
                Button {
                    onUseSkill(skillInvocation(for: item))
                } label: {
                    Label(String(localized: "chat.context.skills.use"), systemImage: "arrow.turn.down.left")
                }
            }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .navigationTitle(skillDisplayName(item))
        .navigationBarTitleDisplayMode(.inline)
    }

    private func skillCategory(for item: UserUploadedContextItem) -> SkillVisualCategory {
        let value = "\(item.name) \(item.description) \(item.content.prefix(500))".lowercased()
        if value.contains("word") || value.contains("excel") || value.contains("powerpoint") || value.contains("ppt") || value.contains("docx") || value.contains("xlsx") || value.contains("文档") || value.contains("表格") || value.contains("演示文稿") { return .documents }
        if value.contains("data") || value.contains("csv") || value.contains("sql") || value.contains("分析") || value.contains("统计") || value.contains("图表") { return .data }
        if value.contains("figma") || value.contains("design") || value.contains("image") || value.contains("设计") || value.contains("视觉") || value.contains("图片") { return .design }
        if value.contains("email") || value.contains("meeting") || value.contains("translate") || value.contains("邮件") || value.contains("会议") || value.contains("翻译") || value.contains("沟通") { return .communication }
        if value.contains("automation") || value.contains("schedule") || value.contains("workflow") || value.contains("自动化") || value.contains("定时") || value.contains("任务") { return .automation }
        if value.contains("research") || value.contains("search") || value.contains("arxiv") || value.contains("研究") || value.contains("检索") || value.contains("搜索") { return .research }
        if value.contains("file") || value.contains("workspace") || value.contains("git") || value.contains("code") || value.contains("文件") || value.contains("工作区") || value.contains("代码") { return .workspace }
        return .custom
    }

    private func skillCategoryTitle(_ category: SkillVisualCategory) -> String {
        switch category {
        case .documents: return String(localized: "chat.context.skills.category.documents")
        case .data: return String(localized: "chat.context.skills.category.data")
        case .design: return String(localized: "chat.context.skills.category.design")
        case .communication: return String(localized: "chat.context.skills.category.communication")
        case .automation: return String(localized: "chat.context.skills.category.automation")
        case .research: return String(localized: "chat.context.skills.category.research")
        case .workspace: return String(localized: "chat.context.skills.category.workspace")
        case .custom: return String(localized: "chat.context.skills.category.custom")
        }
    }

    private func skillCategorySymbol(_ category: SkillVisualCategory) -> String {
        switch category {
        case .documents: return "doc.text.fill"
        case .data: return "chart.xyaxis.line"
        case .design: return "paintpalette.fill"
        case .communication: return "bubble.left.and.bubble.right.fill"
        case .automation: return "clock.arrow.trianglehead.counterclockwise.rotate.90"
        case .research: return "sparkle.magnifyingglass"
        case .workspace: return "folder.fill"
        case .custom: return "shippingbox.fill"
        }
    }

    private func skillCategoryTint(_ category: SkillVisualCategory) -> Color {
        switch category {
        case .documents: return .blue
        case .data: return .green
        case .design: return .pink
        case .communication: return .cyan
        case .automation: return .orange
        case .research: return .indigo
        case .workspace: return .teal
        case .custom: return .secondary
        }
    }

    private func skillCategoryIcon(_ category: SkillVisualCategory) -> some View {
        let tint = skillCategoryTint(category)
        return Image(systemName: skillCategorySymbol(category))
            .font(.system(size: 15, weight: .semibold))
            .foregroundStyle(tint)
            .frame(width: 36, height: 36)
            .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }

    private func mcpServersList(items: Binding<[UserMCPServer]>) -> some View {
        ForEach(items) { $server in
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 12) {
                    Button {
                        selectedMCPServerID = selectedMCPServerID == server.id ? nil : server.id
                    } label: {
                        HStack(spacing: 12) {
                            Image(systemName: "point.3.connected.trianglepath.dotted")
                                .font(.system(size: 14, weight: .semibold))
                                .foregroundStyle(DesignTokens.primaryColor)
                                .frame(width: 34, height: 34)
                                .background(DesignTokens.primaryColor.opacity(0.10), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
                            VStack(alignment: .leading, spacing: 3) {
                                Text(server.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.context.mcp.default_name") : server.name)
                                    .font(.subheadline.weight(.semibold))
                                    .foregroundStyle(.primary)
                                Text(server.endpoint.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.context.mcp.endpoint_required") : server.endpoint)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                            Spacer(minLength: 8)
                            Image(systemName: selectedMCPServerID == server.id ? "chevron.up" : "chevron.right")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(.tertiary)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(NolaActionButtonStyle())

                    Toggle("", isOn: $server.enabled)
                        .labelsHidden()
                        .accessibilityLabel(String(localized: "chat.context.toggle.enabled"))
                }

                if selectedMCPServerID == server.id {
                    Divider()
                    TextField(String(localized: "chat.context.field.name"), text: $server.name)
                    TextField("https://example.com/mcp", text: $server.endpoint)
                        .textInputAutocapitalization(.never)
                        .keyboardType(.URL)
                    TextField(String(localized: "chat.context.field.description_optional"), text: $server.description, axis: .vertical)
                        .lineLimit(1...3)

                    HStack {
                        Spacer()
                        Button(role: .destructive) {
                            pendingMCPDeletionID = server.id
                        } label: {
                            Label(String(localized: "chat.context.delete"), systemImage: "trash")
                        }
                        .buttonStyle(.borderless)
                    }
                }
            }
            .padding(14)
            .background(Color.secondary.opacity(0.06), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
            }
        }
    }

    private func skillDisplayName(_ item: UserUploadedContextItem) -> String {
        item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? String(localized: "chat.context.skills.untitled")
            : item.name
    }

    private func skillSummary(_ item: UserUploadedContextItem) -> String {
        let description = item.description.trimmingCharacters(in: .whitespacesAndNewlines)
        if !description.isEmpty {
            return description
        }
        return item.enabled
            ? String(localized: "chat.context.skills.enabled_desc")
            : String(localized: "chat.context.skills.disabled_desc")
    }

    private func deletePendingSkill() {
        guard let id = pendingSkillDeletionID else { return }
        uploadedSkills.removeAll { $0.id == id }
        if selectedSkillID == id {
            selectedSkillID = nil
        }
        pendingSkillDeletionID = nil
    }

    private func deletePendingMCPServer() {
        guard let id = pendingMCPDeletionID else { return }
        mcpServers.removeAll { $0.id == id }
        if selectedMCPServerID == id {
            selectedMCPServerID = nil
        }
        pendingMCPDeletionID = nil
    }

    private func hostSkillsList(items: [UserUploadedContextItem]) -> some View {
        Group {
            if !items.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(String(localized: "chat.context.skills.host.header"))
                        .font(.caption.weight(.semibold))
                        .foregroundColor(.secondary)
                    ForEach(items) { item in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.host_skill.default_name") : item.name)
                                    .font(.subheadline.weight(.semibold))
                                Spacer()
                                Text(item.enabled
                                     ? String(localized: "chat.context.skills.host.enabled")
                                     : String(localized: "chat.context.skills.host.disabled"))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundColor(item.enabled ? DesignTokens.successColor : .secondary)
                            }
                            if !item.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                Text(item.description)
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            HStack {
                                Label("\(item.content.count) \(String(localized: "chat.context.unit.characters"))", systemImage: "desktopcomputer")
                                Spacer()
                                Button {
                                    let invocation = skillInvocation(for: item)
                                    onUseSkill(invocation)
                                } label: {
                                    Text(String(localized: "chat.context.use"))
                                }
                                .buttonStyle(.borderless)
                            }
                            .font(.caption)
                            .foregroundColor(.secondary)
                        }
                        .padding(12)
                        .background(DesignTokens.primaryColor.opacity(0.08), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                        }
                    }
                }
                .padding(.vertical, 4)
            }
        }
    }

    private func hostDocumentsList(items: [UserUploadedContextItem]) -> some View {
        Group {
            if !items.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(String(localized: "chat.context.documents.host.header"))
                        .font(.caption.weight(.semibold))
                        .foregroundColor(.secondary)
                    ForEach(items) { item in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.host_document.default_name") : item.name)
                                    .font(.subheadline.weight(.semibold))
                                Spacer()
                                Text(item.enabled
                                     ? String(localized: "chat.context.documents.host.enabled")
                                     : String(localized: "chat.context.documents.host.disabled"))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundColor(item.enabled ? DesignTokens.successColor : .secondary)
                            }
                            if !item.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                Text(item.description)
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            Label("\(item.content.count) \(String(localized: "chat.context.unit.characters"))", systemImage: "doc.text")
                                .font(.caption)
                                .foregroundColor(.secondary)
                        }
                        .padding(12)
                        .background(DesignTokens.primaryColor.opacity(0.08), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                        }
                    }
                }
                .padding(.vertical, 4)
            }
        }
    }

    private func localMCPServersReadOnlyList(items: [UserMCPServer]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(items) { server in
                VStack(alignment: .leading, spacing: 6) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(server.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                             ? String(localized: "chat.context.mcp.default_name")
                             : server.name)
                            .font(.subheadline.weight(.semibold))
                        Spacer()
                        Text(server.enabled
                             ? String(localized: "chat.context.toggle.enabled")
                             : String(localized: "chat.context.sources.disabled"))
                            .font(.caption2.weight(.semibold))
                            .foregroundColor(server.enabled ? DesignTokens.successColor : .secondary)
                    }
                    if !server.endpoint.isEmpty {
                        Text(server.endpoint)
                            .font(.caption)
                            .foregroundColor(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    if !server.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                        Text(server.description)
                            .font(.caption)
                            .foregroundColor(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(12)
                .background(DesignTokens.primaryColor.opacity(0.06), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                .overlay {
                    RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                }
            }
        }
        .padding(.vertical, 4)
    }

    private func hostMCPServersList(items: [UserMCPServer]) -> some View {
        Group {
            if !items.isEmpty {
                VStack(alignment: .leading, spacing: 8) {
                    Text(String(localized: "chat.context.mcp.host.header"))
                        .font(.caption.weight(.semibold))
                        .foregroundColor(.secondary)
                    ForEach(items) { server in
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(alignment: .firstTextBaseline) {
                                Text(server.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.host_mcp.default_name") : server.name)
                                    .font(.subheadline.weight(.semibold))
                                Spacer()
                                Text(server.availability == "available"
                                     ? String(localized: "chat.context.mcp.host.connected")
                                     : String(localized: "chat.context.mcp.host.unavailable"))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundColor(server.availability == "available" ? DesignTokens.successColor : .secondary)
                            }
                            if !server.endpoint.isEmpty {
                                Text(server.endpoint)
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                            if let version = server.protocolVersion, !version.isEmpty {
                                Text("MCP \(version)")
                                    .font(.caption2.monospaced())
                                    .foregroundColor(.secondary)
                            }
                            if !server.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                Text(server.description)
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            let catalogCount = (server.tools?.count ?? 0)
                                + (server.resources?.count ?? 0)
                                + (server.resourceTemplates?.count ?? 0)
                                + (server.prompts?.count ?? 0)
                            DisclosureGroup(
                                String(
                                    format: String(localized: "chat.context.mcp.host.catalog_count"),
                                    catalogCount
                                )
                            ) {
                                hostMCPNames(String(localized: "chat.context.mcp.host.tools"), names: server.tools ?? [])
                                hostMCPNames(String(localized: "chat.context.mcp.host.resources"), names: server.resources ?? [])
                                hostMCPNames(String(localized: "chat.context.mcp.host.templates"), names: server.resourceTemplates ?? [])
                                hostMCPNames(String(localized: "chat.context.mcp.host.prompts"), names: server.prompts ?? [])
                            }
                            .disclosureGroupStyle(NolaRowDisclosureStyle())
                            .font(.caption)
                        }
                        .padding(12)
                        .background(DesignTokens.primaryColor.opacity(0.08), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                        .overlay {
                            RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                                .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                        }
                    }
                }
                .padding(.vertical, 4)
            }
        }
    }

    @ViewBuilder
    private func hostMCPNames(_ title: String, names: [String]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(title) · \(names.count)")
                .font(.caption2.weight(.semibold))
                .foregroundColor(.secondary)
            ForEach(names.prefix(20), id: \.self) { name in
                Text(name)
                    .font(.caption2.monospaced())
                    .textSelection(.enabled)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.top, 4)
    }

    private func skillInvocation(for item: UserUploadedContextItem) -> String {
        let name = item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.context.skills.invocation.default_name") : item.name
        return String(format: String(localized: "chat.context.skills.invocation.format"), name)
    }

    private func importContextDocuments(_ result: Result<[URL], Error>) {
        let owner = conversationID
        documentImportTask?.cancel()
        documentImportTask = Task { @MainActor in
            defer { if !Task.isCancelled { documentImportTask = nil } }
            var problems: [String] = []
            do {
                let urls = try result.get()
                for (index, url) in urls.enumerated() {
                    guard !Task.isCancelled, owner == conversationID else { return }
                    guard uploadedDocuments.count < 30 else {
                        let names = urls[index...].map(\.lastPathComponent).joined(separator: ", ")
                        problems.append(String(format: String(localized: "chat.context.import.limit"), names))
                        break
                    }
                    do {
                        let draft = try await ChatAttachmentPipeline.contextDocument(from: url)
                        guard !Task.isCancelled, owner == conversationID else { return }
                        let text = draft.extractedContent
                        uploadedDocuments.append(UserUploadedContextItem(
                            name: draft.name, content: text,
                            description: IOSContextFileImportPolicy.firstNonEmptyLine(in: text)
                        ))
                        if let warning = draft.importWarning { problems.append("\(draft.name): \(warning)") }
                    } catch {
                        problems.append("\(url.lastPathComponent): \(error.localizedDescription)")
                    }
                }
            } catch {
                if !IOSContextFileImportPolicy.isCancellation(error) { problems.append(error.localizedDescription) }
            }
            if !Task.isCancelled, owner == conversationID, !problems.isEmpty {
                errorMessage = problems.joined(separator: "\n")
            }
        }
    }

    private func importUploadedFiles(_ result: Result<[URL], Error>, into items: Binding<[UserUploadedContextItem]>) {
        do {
            let urls = try result.get()
            let imported = IOSContextFileImportPolicy.importFiles(urls, existing: items.wrappedValue)
            items.wrappedValue = imported.items
            if !imported.problems.isEmpty {
                errorMessage = imported.problems.joined(separator: "\n")
            }
        } catch {
            if !IOSContextFileImportPolicy.isCancellation(error) { errorMessage = error.localizedDescription }
        }
    }


    @ViewBuilder
    private var focusAndDelegationOverviewSection: some View {
        let runningTasks = delegatedTasks.filter(\.isActive)
        let activeTask: IOSDelegatedTaskNode? = {
            if let selectedID = selectedFocusTaskID,
               let matched = delegatedTasks.first(where: { $0.id == selectedID }) {
                return matched
            }
            return runningTasks.first
        }()
        let activeTodo = planTodos.first(where: { $0.status == "in_progress" || $0.status == "running" })
            ?? planTodos.first(where: { $0.status == "pending" })
        let doneTodos = planTodos.filter { $0.status == "completed" || $0.status == "done" }.count
        let focusEyebrow: String = {
            if activeTask != nil { return NSLocalizedString("inspector.focus.subagent", value: "Current Focus · SUBAGENT", comment: "Subagent focus") }
            if activeTodo != nil { return NSLocalizedString("inspector.focus.plan", value: "Current Focus · Plan Step", comment: "Plan focus") }
            return NSLocalizedString("inspector.focus.main", value: "Current Focus · Main Session", comment: "Main focus")
        }()
        let focusTitle: String = {
            if let task = activeTask { return task.title }
            if let todo = activeTodo { return todo.content }
            return conversationTitle.isEmpty ? "Nola" : conversationTitle
        }()
        let focusDetail: String? = {
            if let task = activeTask, let step = task.currentStep, !step.isEmpty, step != task.title { return step }
            return nil
        }()

        Section {
            VStack(alignment: .leading, spacing: 10) {
                // Current Focus Spotlight
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Circle()
                            .fill(activeTask?.isActive == true ? DesignTokens.actionColor : Color.secondary.opacity(0.45))
                            .frame(width: 7, height: 7)
                        Text(focusEyebrow)
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Spacer()
                        if let expert = activeTask?.expertName, !expert.isEmpty {
                            Text("@\(expert)")
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(DesignTokens.contentColor)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(DesignTokens.rowFillColor, in: Capsule())
                        }
                    }
                    Text(focusTitle)
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(3)
                    if let focusDetail {
                        Text(focusDetail)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .lineLimit(2)
                    }
                    if !planTodos.isEmpty {
                        let ratio = CGFloat(doneTodos) / CGFloat(max(1, planTodos.count))
                        HStack(spacing: 8) {
                            GeometryReader { geo in
                                ZStack(alignment: .leading) {
                                    Capsule().fill(Color.secondary.opacity(0.14))
                                    Capsule().fill(DesignTokens.actionColor).frame(width: max(6, geo.size.width * ratio))
                                }
                            }
                            .frame(height: 4)
                            Text("\(doneTodos)/\(planTodos.count)")
                                .font(.caption2.monospacedDigit())
                                .foregroundStyle(.secondary)
                        }
                    }
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                        .strokeBorder(activeTask?.isActive == true ? DesignTokens.actionColor.opacity(0.4) : Color.primary.opacity(0.08), lineWidth: 1)
                )
                .accessibilityIdentifier("ios-inspector-focus-card")

                // Main Session ↔ Subagent Delegation Tree
                VStack(alignment: .leading, spacing: 0) {
                    HStack(spacing: 10) {
                        Text(verbatim: "n")
                            .font(.caption.weight(.bold))
                            .foregroundStyle(DesignTokens.choiceSelectedForegroundColor)
                            .frame(width: 26, height: 26)
                            .background(DesignTokens.choiceSelectedFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(
                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                    .strokeBorder(DesignTokens.choiceSelectedBorderColor, lineWidth: 1)
                            )
                        VStack(alignment: .leading, spacing: 2) {
                            Text(NSLocalizedString("inspector.main_session", value: "Main Session · Nola", comment: "Main session node"))
                                .font(.caption.weight(.semibold))
                            Text(runningTasks.isEmpty
                                 ? NSLocalizedString("inspector.main_session.ready", value: "Coordinator ready · Can delegate directly to configured experts", comment: "Main session ready")
                                 : String(format: NSLocalizedString("inspector.main_session.coordinating", value: "Coordinating %d subtasks", comment: "Coordinating subagents"), runningTasks.count))
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        Spacer()
                        if !delegatedTasks.isEmpty {
                            Text(runningTasks.isEmpty ? "\(delegatedTasks.count)" : "\(runningTasks.count) / \(delegatedTasks.count)")
                                .font(.caption2.weight(.semibold).monospacedDigit())
                                .foregroundStyle(runningTasks.isEmpty ? Color.secondary : DesignTokens.actionColor)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(DesignTokens.rowFillColor, in: Capsule())
                        }
                    }
                    .padding(12)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))

                    if !delegatedTasks.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(delegatedTasks) { task in
                                let isFocused = activeTask?.id == task.id
                                HStack(alignment: .center, spacing: 8) {
                                    Rectangle()
                                        .fill(DesignTokens.borderColor)
                                        .frame(width: 10, height: 1.5)
                                    Button {
                                        selectedFocusTaskID = task.id
                                    } label: {
                                        VStack(alignment: .leading, spacing: 3) {
                                            HStack(spacing: 6) {
                                                Text(task.title)
                                                    .font(.caption.weight(.semibold))
                                                    .foregroundStyle(.primary)
                                                    .lineLimit(1)
                                                Spacer(minLength: 4)
                                                Text(task.localizedStateLabel)
                                                    .font(.caption2)
                                                    .foregroundStyle(task.isActive ? DesignTokens.actionColor : .secondary)
                                            }
                                            if let expert = task.expertName, !expert.isEmpty {
                                                Text(String(format: NSLocalizedString("inspector.subagent.delegated_from_main", value: "@%@ · Delegated from main session", comment: "Subagent delegated from main session"), expert))
                                                    .font(.caption2)
                                                    .foregroundStyle(.secondary)
                                            }
                                            if let step = task.currentStep, !step.isEmpty, step != task.title {
                                                Text(step)
                                                    .font(.caption2)
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(2)
                                            }
                                            if task.isActive, let rawProgress = task.progress {
                                                let clamped = min(max(rawProgress, 0.0), 1.0)
                                                ProgressView(value: clamped)
                                                    .progressViewStyle(.linear)
                                                    .tint(DesignTokens.actionColor)
                                            }
                                        }
                                        .padding(9)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
                                        .overlay(
                                            RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
                                                .stroke(
                                                    isFocused ? DesignTokens.actionColor.opacity(0.55) : DesignTokens.borderColor,
                                                    lineWidth: isFocused ? 1.25 : 0.75
                                                )
                                        )
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                        .padding(.leading, 12)
                        .padding(.top, 6)
                        .overlay(alignment: .leading) {
                            Rectangle()
                                .fill(DesignTokens.borderColor)
                                .frame(width: 1.5)
                                .padding(.leading, 12)
                                .padding(.vertical, 4)
                        }
                    }
                }
                .accessibilityIdentifier("ios-inspector-delegation-tree")
            }
            .padding(.vertical, 4)
        } header: {
            Text(NSLocalizedString("inspector.focus_and_subagents", value: "Current Focus & Subagent Delegation", comment: "Focus and subagents section header"))
        }
        .task(id: conversationID) {
            if let conversationID,
               let execution = container.chatManager.executionForConversation(conversationID),
               execution.selectedModelInfo?.isWebBackend == true || execution.remoteSubmissionProviders[conversationID.uuidString] != nil {
                for await event in execution.remoteTaskObservation.$latestEvent.values {
                    guard !Task.isCancelled else { return }
                    guard let event, event.conversationId == conversationID.uuidString else {
                        delegatedTasks = []
                        planTodos = []
                        continue
                    }
                    if let items = event.items {
                        delegatedTasks = items.filter { $0.kind == "subagent" }.map { item in
                            IOSDelegatedTaskNode(id: item.id, title: item.title, state: item.status, expertName: item.role,
                                currentStep: item.summary, kind: item.kind, progress: nil,
                                lineage: .init(parentTaskID: item.parent_task_id, childSessionID: item.child_session_id))
                        }
                        planTodos = items.filter { $0.kind == "todo" }.map { IOSPlanTodoNode(id: $0.id, content: $0.title, status: $0.status) }
                    } else if let projection = event.projection {
                        delegatedTasks = projection.orderedTasks.map { task in
                            IOSDelegatedTaskNode(id: task.id, title: task.lineage?.title ?? task.id, state: task.state.rawValue,
                                expertName: nil, currentStep: task.currentStep, kind: task.kind.rawValue, progress: task.progress,
                                lineage: .init(parentTaskID: task.lineage?.parentTaskID, childSessionID: task.lineage?.childSessionID))
                        }
                        planTodos = []
                    }
                }
                return
            }
            await loadDelegationTree()
            while !Task.isCancelled && delegatedTasks.contains(where: { $0.isActive }) {
                do {
                    try await Task.sleep(for: .seconds(2))
                } catch {
                    break
                }
                guard !Task.isCancelled else { break }
                await loadDelegationTree()
            }
        }
    }

    @MainActor
    private func loadDelegationTree() async {
        guard let conversationID else {
            delegatedTasks = []
            planTodos = []
            return
        }
        let runtime = container.applicationRuntime
        let convKey = conversationID.uuidString
        let loaded: ([IOSDelegatedTaskNode], [IOSPlanTodoNode]) = await Task.detached(priority: .userInitiated) {
            guard let response = try? runtime.executeAgentCommand(.object([
                "type": .string("load_conversation_task_projection_v1"),
                "conversation_id": .string(convKey)
            ])),
                  case .object(let root) = response else {
                return ([], [])
            }
            let tasksOut = IOSDelegatedTaskNode.decodeList(from: root["task_projection"])
            var todosOut: [IOSPlanTodoNode] = []
            if case .array(let rawTodos)? = root["todos"] {
                for (idx, item) in rawTodos.enumerated() {
                    guard case .object(let obj) = item else { continue }
                    let content: String = {
                        if case .string(let s)? = obj["content"] { return s }
                        if case .string(let s)? = obj["title"] { return s }
                        return ""
                    }()
                    let status: String = {
                        if case .string(let s)? = obj["status"] { return s }
                        return "pending"
                    }()
                    let tid: String = {
                        if case .string(let s)? = obj["id"] { return s }
                        return "todo-\(idx)"
                    }()
                    if !content.isEmpty {
                        todosOut.append(IOSPlanTodoNode(id: tid, content: content, status: status))
                    }
                }
            }
            return (tasksOut, todosOut)
        }.value
        guard !Task.isCancelled else { return }
        delegatedTasks = loaded.0
        planTodos = loaded.1
    }

}

nonisolated struct IOSDelegatedTaskNode: Identifiable, Equatable, Sendable {
    struct Lineage: Equatable, Sendable {
        let parentTaskID: String?
        let childSessionID: String?
    }

    let id: String
    let title: String
    let state: String
    let expertName: String?
    let currentStep: String?
    let kind: String?
    let progress: Double?
    let lineage: Lineage?

    static func decodeList(from taskProjection: AgentCoreJSONValue?) -> [IOSDelegatedTaskNode] {
        guard case .object(let proj)? = taskProjection,
              case .object(let map)? = proj["tasks"] else {
            return []
        }
        let order: [String]
        if case .array(let arr)? = proj["order"] {
            order = arr.compactMap { if case .string(let s) = $0 { return s } else { return nil } }
        } else {
            order = Array(map.keys).sorted()
        }
        var tasksOut: [IOSDelegatedTaskNode] = []
        for tid in order {
            guard case .object(let obj)? = map[tid] else { continue }
            let str: (String) -> String? = { key in
                if case .string(let s)? = obj[key] { return s }
                return nil
            }
            let doubleVal: (String) -> Double? = { key in
                guard let value = obj[key] else { return nil }
                switch value {
                case .number(let n): return n
                case .signedInteger(let i): return Double(i)
                case .unsignedInteger(let u): return Double(u)
                default: return nil
                }
            }
            let lineage: IOSDelegatedTaskNode.Lineage? = {
                guard case .object(let lineageObj)? = obj["lineage"] else { return nil }
                let parentTaskID: String? = {
                    if case .string(let s)? = lineageObj["parent_task_id"] { return s }
                    return nil
                }()
                let childSessionID: String? = {
                    if case .string(let s)? = lineageObj["child_session_id"] { return s }
                    return nil
                }()
                if parentTaskID == nil && childSessionID == nil { return nil }
                return IOSDelegatedTaskNode.Lineage(
                    parentTaskID: parentTaskID,
                    childSessionID: childSessionID
                )
            }()
            tasksOut.append(IOSDelegatedTaskNode(
                id: tid,
                title: str("title") ?? str("expert_name") ?? NSLocalizedString("inspector.subagent.default_title", value: "Subagent Task", comment: "Default delegated subagent task title"),
                state: str("state") ?? "queued",
                expertName: str("expert_name"),
                currentStep: str("current_step"),
                kind: str("kind"),
                progress: doubleVal("progress"),
                lineage: lineage
            ))
        }
        return tasksOut
    }

    var isActive: Bool {
        ["running", "in_progress", "executing", "queued", "waiting", "pending"].contains(state.lowercased())
    }

    var localizedStateLabel: String {
        switch state.lowercased() {
        case "queued", "pending":
            return NSLocalizedString("chat.task.state.queued", value: "Queued", comment: "Queued task state")
        case "running", "in_progress", "executing":
            return NSLocalizedString("chat.task.state.running", value: "Running", comment: "Running task state")
        case "waiting":
            return NSLocalizedString("chat.task.state.waiting", value: "Waiting", comment: "Waiting task state")
        case "suspended", "interrupted":
            return NSLocalizedString("chat.task.state.suspended", value: "Suspended", comment: "Suspended task state")
        case "completed", "done":
            return NSLocalizedString("chat.task.state.completed", value: "Completed", comment: "Completed task state")
        case "failed", "error":
            return NSLocalizedString("chat.task.state.failed", value: "Failed", comment: "Failed task state")
        case "cancelled", "canceled":
            return NSLocalizedString("chat.task.state.cancelled", value: "Cancelled", comment: "Cancelled task state")
        case "sealed", "stopped":
            return NSLocalizedString("chat.task.state.sealed", value: "Execution ended", comment: "Sealed task state")
        case "retry_waiting":
            return NSLocalizedString("chat.task.state.retry_waiting", value: "Waiting to retry", comment: "Retry waiting task state")
        default:
            return state
        }
    }
}

private struct IOSPlanTodoNode: Identifiable, Sendable {
    let id: String
    let content: String
    let status: String
}

struct GitHubSkillSourceLink: View {
    let reference: String?

    var body: some View {
        if let source = IOSGitHubSkillPackages.sourceURL(reference: reference) {
            Link(destination: source) {
                Label("GitHub · " + source.pathComponents.dropFirst().prefix(2).joined(separator: "/"), systemImage: "link")
            }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements ChatContextSheet logic in the iOS UI layer.
// - Interfaces: ChatContextSheet
//
import Combine
import SwiftUI
import UniformTypeIdentifiers
import UIKit

struct ContextFileImportOwner { let conversationID: UUID? }

private struct LocalSkillDetailContainer<Content: View>: View {
    @Environment(\.dismiss) private var dismiss
    let exists: Bool
    @ViewBuilder let content: () -> Content
    var body: some View { content().onChange(of: exists) { _, stillExists in if !stillExists { dismiss() } } }
}

enum IOSContextFileImportPolicy {
    static func importFiles(_ urls: [URL], existing: [UserUploadedContextItem]) -> (items: [UserUploadedContextItem], problems: [String]) {
        var items = existing, problems: [String] = [], overLimit: [String] = []
        for url in urls {
            guard items.count < 30 else { overLimit.append(url.lastPathComponent); continue }
            do {
                let text = try readText(from: url, maximumCharacters: 40_000)
                items.append(UserUploadedContextItem(name: url.lastPathComponent, content: text, description: firstNonEmptyLine(in: text)))
            } catch { problems.append("\(url.lastPathComponent): \(error.localizedDescription)") }
        }
        if !overLimit.isEmpty {
            problems.append(String(format: String(localized: "chat.context.import.limit"), overLimit.joined(separator: ", ")))
        }
        return (items, problems)
    }

    static func firstNonEmptyLine(in text: String) -> String {
        text.split(whereSeparator: \.isNewline)
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .first { !$0.isEmpty }?
            .replacingOccurrences(of: #"^#+\s*"#, with: "", options: .regularExpression)
            .prefix(160).description ?? ""
    }

    static func isCancellation(_ error: Error) -> Bool {
        let value = error as NSError
        return value.domain == NSCocoaErrorDomain && value.code == CocoaError.userCancelled.rawValue
    }

    nonisolated static func readText(from url: URL, maximumCharacters: Int) throws -> String {
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        func invalidError() -> Error {
            IOSApplicationRuntimeError.rejected(String(format: NSLocalizedString(
                "chat.context.import.invalid_text", value: "Choose a nonempty UTF-8 text file with at most %d characters (192 KB).", comment: "Invalid context text import"
            ), maximumCharacters))
        }
        guard (try url.resourceValues(forKeys: [.isRegularFileKey])).isRegularFile == true else { throw invalidError() }
        let handle = try FileHandle(forReadingFrom: url); defer { try? handle.close() }
        let data = try handle.read(upToCount: 192_001) ?? Data()
        guard data.count <= 192_000, let text = String(data: data, encoding: .utf8),
              !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
              text.count <= maximumCharacters else { throw invalidError() }
        return text
    }
}

struct ConversationKnowledgeSaveSnapshot: Equatable, Sendable {
    let conversationID: UUID?; let knowledgePoints: String; let wiki: String
}

nonisolated struct IOSContextRingSegment: Identifiable, Equatable, Sendable {
    enum Kind: String, CaseIterable, Identifiable, Sendable {
        case system, tools, memory, history
        var id: String { rawValue }
        var titleKey: String { "chat.context.ring.segment.\(rawValue)" }
        var defaultTitle: String {
            switch self { case .system: "System"; case .tools: "Tools"; case .memory: "Memory"; case .history: "History" }
        }
    }
    let kind: Kind; let tokens: Int; let startFraction, endFraction: Double
    var id: String { kind.id }
}

nonisolated struct IOSContextRingModel: Equatable, Sendable {
    let totalTokens, tokenLimit, percentage: Int
    let segments: [IOSContextRingSegment]

    static func compactTokens(_ value: Int) -> String {
        let safe = max(0, value)
        if safe >= 1_000_000 { let s = Double(safe) / 1_000_000; return String(format: s >= 10 ? "%.0fM" : "%.1fM", s) }
        if safe >= 1_000 { let s = Double(safe) / 1_000; return String(format: s >= 10 ? "%.0fk" : "%.1fk", s) }
        return String(safe)
    }

    static func build(from usage: ConversationContextUsage) -> IOSContextRingModel {
        let total = usage.totalTokens, limit = usage.estimatedTokenLimit
        let summary = Self(totalTokens: total, tokenLimit: limit, percentage: usage.percentage, segments: [])
        // An older host can provide a total without a breakdown. Never
        // manufacture percentages or mix in a different local transcript.
        guard let counts = usage.coreBreakdown else { return summary }
        let parts: [(IOSContextRingSegment.Kind, UInt64)] = [
            (.system, counts.system), (.tools, counts.tools), (.memory, counts.memory), (.history, counts.history),
        ]
        let denominator = Double(max(limit, total, 1))
        var cursor = 0
        var segments: [IOSContextRingSegment] = []
        for (kind, count) in parts {
            guard let tokens = Int(exactly: count), tokens <= total - cursor else { return summary }
            let start = Double(cursor) / denominator
            cursor += tokens
            segments.append(.init(kind: kind, tokens: tokens, startFraction: start, endFraction: Double(cursor) / denominator))
        }
        guard cursor == total else { return summary }
        return Self(totalTokens: total, tokenLimit: limit, percentage: usage.percentage, segments: segments)
    }
}

nonisolated struct IOSPromptCacheRatePresentation: Equatable, Sendable {
    enum Tier: Equatable, Sendable { case high, medium, low, empty }
    let hitRatePercent: Double?; let cachedInputTokens, totalInputTokens: Int?; let tier: Tier

    static func build(from usage: ConversationContextUsage) -> IOSPromptCacheRatePresentation {
        let reported = usage.cacheReportedRequests.map { $0 > 0 } ?? !((usage.cacheUnreportedRequests ?? 0) > 0)
        let inputTotal: Int? = if let ci = usage.cacheInputTokens, ci > 0 { ci }
            else if let c = usage.cachedInputTokens, usage.totalTokens > 0 { max(usage.totalTokens, c) }
            else if usage.totalTokens > 0 { usage.totalTokens } else { nil }
        let read = max(0, usage.cachedInputTokens ?? 0), input = max(0, inputTotal ?? 0)
        let rate: Double? = if !reported || (read == 0 && input == 0) { nil }
            else if let bps = usage.cacheHitRateBps { min(100, max(0, Double(bps) / 100)) }
            else if let c = usage.cachedInputTokens, input > 0 { min(100, max(0, Double(max(0, c)) / Double(input) * 100)) }
            else { nil }
        let tier: Tier = rate.map { $0 >= 60 ? .high : ($0 >= 25 ? .medium : .low) } ?? .empty
        return .init(hitRatePercent: rate, cachedInputTokens: reported ? usage.cachedInputTokens : nil,
                     totalInputTokens: reported ? inputTotal : nil, tier: tier)
    }

    var formattedRate: String { hitRatePercent.map { String(format: "%.0f%%", $0.rounded()) } ?? "—" }
}

struct ChatConversationScopeSummary: View {
    let symbol, title, detail, scopeLabel: String
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Image(systemName: symbol).font(.body.weight(.medium)).foregroundStyle(DesignTokens.primaryColor)
                Text(title).font(.headline).foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 4)
                Text(scopeLabel).font(.caption.weight(.semibold)).foregroundStyle(DesignTokens.primaryColor)
                    .multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
                    .padding(.horizontal, 8).padding(.vertical, 5)
                    .background(DesignTokens.rowFillColor, in: Capsule())
            }
            Text(detail).font(.subheadline).foregroundStyle(DesignTokens.secondaryContentColor)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.vertical, 4).accessibilityElement(children: .combine)
    }
}

struct ChatContextSheet: View {
    enum DisplayMode { case context, skills }
    enum ContextPane: String, CaseIterable, Hashable {
        case overview, knowledge, tools

        var title: String {
            switch self {
            case .overview: String(localized: "chat.context.pane.overview")
            case .knowledge: String(localized: "chat.context.pane.knowledge")
            case .tools: String(localized: "chat.context.pane.tools")
            }
        }
    }
    private enum SkillVisualCategory: String, CaseIterable, Identifiable {
        case documents, data, design, communication, automation, research, workspace, custom
        var id: String { rawValue }
    }
    private enum ContextFileImporterTarget { case skill, document }

    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @Environment(\.locale) private var locale

    let botTurnActive: Bool
    let botContextLoad: (@MainActor @Sendable () async throws -> AppleBotContextResponse)?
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

    @State private var showsAccess = false
    @State private var errorMessage: String? = nil
    @State private var noticeMessage: String? = nil
    @State private var isSavingMemoryProfile = false
    @State private var isCompacting = false
    @State private var memorySearchTask: Task<Void, Never>?
    @State private var memorySearchFailure: String?
    private var isSearchingMemory: Bool { memorySearchTask != nil }
    @State private var isReloading = false
    @State private var showContextFileImporter = false
    @State private var contextFileImporterTarget: ContextFileImporterTarget = .skill
    @State private var contextImportOwner: ContextFileImportOwner?
    @State private var documentImportTask: Task<Void, Never>?
    @State private var memorySearchQuery = ""
    @State private var memorySearchResults: [ContextMemorySearchHit]?
    @State private var selectedContextPane: ContextPane
    @State private var selectedSkillID: UUID?
    @State private var pendingSkillDeletionID: UUID?
    @State private var initialDocuments: [UserUploadedContextItem]?
    @State private var initialMemoryText: [String]?
    @State private var initialKnowledgeText: [String]?
    @State private var initialSkills: [UserUploadedContextItem]?
    @State private var confirmsDiscard = false
    @State private var showContextDiagnostics = false
    @State private var delegatedTasks: [AppleInspectorTaskList.Item] = []
    @State private var planTodos: [IOSPlanTodoNode] = []
    @State private var selectedFocusTaskID: String? = nil

    init(
        displayMode: DisplayMode, conversationID: UUID?, conversationTitle: String,
        botTurnActive: Bool = false,
        botContextLoad: (@MainActor @Sendable () async throws -> AppleBotContextResponse)? = nil,
        contextUsage: ConversationContextUsage?, sessionMemory: Binding<String>,
        knowledgePoints: Binding<String>, conversationWiki: Binding<String>,
        longTermMemory: Binding<String>, userPreferences: Binding<String>,
        mcpServers: Binding<[UserMCPServer]>, uploadedSkills: Binding<[UserUploadedContextItem]>,
        hostUploadedSkills: [UserUploadedContextItem], hostUploadedDocuments: [UserUploadedContextItem],
        hostMCPServers: [UserMCPServer], uploadedDocuments: Binding<[UserUploadedContextItem]>,
        documentsReadable: Bool = true, accessSheet: @escaping () -> AnyView,
        onSaveMemoryProfile: @escaping () async throws -> Void,
        onSaveUploadedDocuments: (([UserUploadedContextItem]) throws -> [UserUploadedContextItem])? = nil,
        onSaveConversationKnowledge: @escaping (ConversationKnowledgeSaveSnapshot) async throws -> Void,
        onCompact: @escaping () async throws -> String, onReload: @escaping () async throws -> String?,
        onDiscard: @escaping () -> Void, onUseSkill: @escaping (String) -> Void,
        onSearchMemory: @escaping (String) async throws -> [ContextMemorySearchHit],
        initialContextPane: ContextPane = .overview, embeddedInNavigationStack: Bool = false
    ) {
        self.displayMode = displayMode; self.conversationID = conversationID; self.conversationTitle = conversationTitle
        self.botTurnActive = botTurnActive
        self.botContextLoad = botContextLoad
        self.contextUsage = contextUsage; _sessionMemory = sessionMemory; _knowledgePoints = knowledgePoints
        _conversationWiki = conversationWiki; _longTermMemory = longTermMemory; _userPreferences = userPreferences
        _mcpServers = mcpServers; _uploadedSkills = uploadedSkills; self.hostUploadedSkills = hostUploadedSkills
        self.hostUploadedDocuments = hostUploadedDocuments; self.hostMCPServers = hostMCPServers
        _uploadedDocuments = uploadedDocuments; self.documentsReadable = documentsReadable; self.accessSheet = accessSheet
        self.onSaveMemoryProfile = onSaveMemoryProfile; self.onSaveUploadedDocuments = onSaveUploadedDocuments
        self.onSaveConversationKnowledge = onSaveConversationKnowledge; self.onCompact = onCompact
        self.onReload = onReload; self.onDiscard = onDiscard; self.onUseSkill = onUseSkill
        self.onSearchMemory = onSearchMemory; self.initialContextPane = initialContextPane
        self.embeddedInNavigationStack = embeddedInNavigationStack
        _selectedContextPane = State(initialValue: initialContextPane)
        _initialDocuments = State(initialValue: uploadedDocuments.wrappedValue)
        _initialMemoryText = State(initialValue: [sessionMemory.wrappedValue, longTermMemory.wrappedValue, userPreferences.wrappedValue])
        _initialKnowledgeText = State(initialValue: [knowledgePoints.wrappedValue, conversationWiki.wrappedValue])
        _initialSkills = State(initialValue: uploadedSkills.wrappedValue)
    }

    private var hasUnsavedChanges: Bool {
        (initialMemoryText.map { $0 != [sessionMemory, longTermMemory, userPreferences] } ?? false)
            || (initialKnowledgeText.map { $0 != [knowledgePoints, conversationWiki] } ?? false)
            || (initialDocuments.map { $0 != uploadedDocuments } ?? false)
            || (initialSkills.map { $0 != uploadedSkills } ?? false)
    }

    private func captureCleanBaselines() {
        initialDocuments = uploadedDocuments
        initialMemoryText = [sessionMemory, longTermMemory, userPreferences]
        initialKnowledgeText = [knowledgePoints, conversationWiki]
        initialSkills = uploadedSkills
    }

    var body: some View {
        Form {
            Group {
                if displayMode == .skills {
                    Section {
                        ChatConversationScopeSummary(
                            symbol: "shippingbox", title: conversationTitle,
                            detail: String(localized: "chat.context.skills.sheet_subtitle"),
                            scopeLabel: String(localized: "chat.scope.across_conversations"))
                    }
                }
                if displayMode == .context {
                    Section {
                        Label(conversationTitle, systemImage: "bubble.left")
                            .font(.subheadline.weight(.medium)).foregroundStyle(.primary)
                            .lineLimit(2)
                            .accessibilityLabel(Text("chat.scope.current_conversation"))
                            .accessibilityValue(Text(conversationTitle))
                            .listRowInsets(EdgeInsets(top: 0, leading: 4, bottom: 10, trailing: 4))
                            .listRowSeparator(.hidden)
                            .listRowBackground(Color.clear)
                        NolaSlidingTabs(
                            items: ContextPane.allCases, selected: selectedContextPane,
                            title: { $0.title }, identifier: { "chat-context-pane-\($0.rawValue)" },
                            select: { selectedContextPane = $0 }
                        )
                        .accessibilityElement(children: .contain)
                        .accessibilityLabel(Text("chat.context.pane.picker"))
                        .accessibilityIdentifier("chat-context-pane-picker")
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                    }
                }
                if displayMode == .context && selectedContextPane == .overview { overviewPaneSections }
                if displayMode == .context && selectedContextPane == .knowledge { knowledgePaneSections }
                if displayMode == .context && selectedContextPane == .tools { toolsPaneSections }
                if displayMode == .skills { skillsModeSections }
                if !(displayMode == .context && selectedContextPane == .overview) {
                    if let errorMessage, !errorMessage.isEmpty { Section { Text(errorMessage).font(.footnote).foregroundColor(.red) } }
                    if let noticeMessage, !noticeMessage.isEmpty { Section { Text(noticeMessage).font(.footnote).foregroundColor(.secondary) } }
                }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .task(id: displayMode == .context && selectedContextPane == .overview ? conversationID : nil) {
            guard displayMode == .context, selectedContextPane == .overview, conversationID != nil else { return }
            await observeDelegationTree()
        }
        .navigationTitle(displayMode == .context
            ? NSLocalizedString("chat.context.title", value: "Context", comment: "Chat context title")
            : String(localized: "chat.context.skills.header"))
        .navigationBarTitleDisplayMode(.inline)
        .fileImporter(isPresented: $showContextFileImporter, allowedContentTypes: [.data], allowsMultipleSelection: true) { result in
            guard contextImportOwner?.conversationID == conversationID, contextImportOwner != nil else { return }
            contextImportOwner = nil
            switch contextFileImporterTarget {
            case .skill:
                let count = uploadedSkills.count
                importUploadedFiles(result, into: $uploadedSkills)
                if uploadedSkills.count > count { selectedSkillID = uploadedSkills.last?.id }
            case .document: importContextDocuments(result)
            }
        }
        .navigationBarBackButtonHidden(embeddedInNavigationStack && (hasUnsavedChanges || isSavingMemoryProfile))
        .toolbar {
            if !embeddedInNavigationStack || hasUnsavedChanges || isSavingMemoryProfile {
                ToolbarItem(placement: .cancellationAction) {
                    Button { if hasUnsavedChanges { confirmsDiscard = true } else { dismiss() } } label: {
                        if embeddedInNavigationStack { Image(systemName: "chevron.backward").accessibilityLabel(L10n.back) }
                        else { Text(L10n.cancel) }
                    }
                    .disabled(isSavingMemoryProfile || isCompacting).accessibilityIdentifier("chat.context.cancel")
                }
            }
            ToolbarItem(placement: .confirmationAction) {
                Button(L10n.commonSave) { saveChanges(dismissAfterSaving: true) }
                    .disabled(isSavingMemoryProfile || isCompacting || (displayMode == .context && !hasUnsavedChanges))
                    .accessibilityIdentifier("chat.context.save")
            }
        }
        .alert(Text("common.discard_changes"), isPresented: $confirmsDiscard) {
            Button("common.discard", role: .destructive) { onDiscard(); dismiss() }.accessibilityIdentifier("chat.context.discard")
            Button("model.setup.keep_editing", role: .cancel) {}.accessibilityIdentifier("chat.context.keep_editing")
        }
        .disabled(isSavingMemoryProfile || isCompacting || isReloading || documentImportTask != nil)
        .overlay { if documentImportTask != nil { ProgressView() } }
        .interactiveDismissDisabled(isSavingMemoryProfile || isCompacting || hasUnsavedChanges || documentImportTask != nil)
        .onDisappear {
            documentImportTask?.cancel(); documentImportTask = nil
            if isSearchingMemory { resetMemorySearch() }
        }
        .onChange(of: memorySearchQuery) { _, _ in resetMemorySearch() }
        .onChange(of: conversationID) { _, _ in
            documentImportTask?.cancel(); documentImportTask = nil; contextImportOwner = nil; showContextFileImporter = false
            selectedContextPane = .overview
            delegatedTasks = []; planTodos = []
            memorySearchQuery = ""
            resetMemorySearch()
            captureCleanBaselines(); errorMessage = nil; noticeMessage = nil; selectedFocusTaskID = nil
        }
    }

    // MARK: - Pane Sections

    @ViewBuilder
    private var overviewPaneSections: some View {
        if !delegatedTasks.isEmpty || !planTodos.isEmpty {
            focusAndDelegationOverviewSection
        }
        if let botContextLoad, let conversationID {
            Section {
                AppleBotContextDisclosure(revision: String(botTurnActive)) {
                    try await botContextLoad()
                }.id(conversationID)
            }
        }
        Section {
            if let contextUsage {
                let cachePresentation = IOSPromptCacheRatePresentation.build(from: contextUsage)
                VStack(alignment: .leading, spacing: 14) {
                    if contextUsage.hasCommittedTokenTotals {
                        contextStructureRingCard(usage: contextUsage)
                    } else {
                        Text("chat.context.metric.occupancy_unknown").font(.subheadline)
                    }
                    promptCacheHitRateCard(cachePresentation, promptCacheStatus: contextUsage.promptCacheStatus)
                    contextDiagnosticsDisclosure(usage: contextUsage, cache: cachePresentation)
                    if let lastCompactedAt = contextUsage.lastCompactedAt {
                        Text("\(String(localized: "chat.context.last_compact.prefix"))\(lastCompactedAt.formatted(date: .abbreviated, time: .shortened))")
                            .font(.caption).foregroundColor(.secondary)
                    }
                    compactContextButton(identifier: "chat.context.compact.now")
                    if let errorMessage, !errorMessage.isEmpty { Text(errorMessage).font(.footnote).foregroundColor(.red) }
                    else if let noticeMessage, !noticeMessage.isEmpty { Text(noticeMessage).font(.footnote).foregroundColor(.secondary) }
                    if !contextUsage.suggestionDetails.isEmpty {
                        VStack(alignment: .leading, spacing: 8) { ForEach(contextUsage.suggestionDetails, content: contextSuggestionCard) }
                    } else if !contextUsage.suggestions.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(contextUsage.suggestions, id: \.self) { Text("• \($0)").font(.caption).foregroundColor(.secondary) }
                        }
                    }
                }.padding(.vertical, 4)
            } else {
                Text(String(localized: "chat.context.usage.empty")).font(.subheadline).foregroundColor(.secondary)
            }
        } header: { Text(String(localized: "chat.context.usage.header")) } footer: { Text(String(localized: "chat.context.usage.footer")) }

        textEditorSection(text: $sessionMemory, minHeight: 140, header: String(localized: "chat.context.session.header"),
                          footer: String(localized: "chat.context.session.footer"), identifier: "chat-context-session-memory")

        Section {
            if let errorMessage, !errorMessage.isEmpty {
                Text(errorMessage).font(.footnote).foregroundColor(.red).accessibilityIdentifier("chat.context.maintenance.error")
            }
            if let noticeMessage, !noticeMessage.isEmpty {
                Text(noticeMessage).font(.footnote).foregroundColor(.secondary).accessibilityIdentifier("chat.context.maintenance.notice")
            }
            compactContextButton(identifier: "chat.context.compact.run")
            Button(String(localized: "chat.context.reload")) {
                guard !isReloading else { return }
                isReloading = true; errorMessage = nil
                Task { @MainActor in
                    defer { isReloading = false }
                    do {
                        noticeMessage = try await onReload()
                        await loadDelegationTree()
                        captureCleanBaselines()
                    } catch { errorMessage = error.localizedDescription }
                }
            }
            .font(.footnote).disabled(hasUnsavedChanges || isCompacting || isReloading)
        } header: { Text(String(localized: "chat.context.compact.header")) } footer: { Text(String(localized: "chat.context.compact.footer")) }
    }

    @ViewBuilder
    private var knowledgePaneSections: some View {
        Section {
            HStack(spacing: 8) {
                TextField(String(localized: "chat.context.search.placeholder"), text: $memorySearchQuery)
                    .textInputAutocapitalization(.never).autocorrectionDisabled(true)
                    .submitLabel(.search)
                    .onSubmit { runMemorySearch() }
                    .accessibilityIdentifier("chat.context.search.query")
                Button { runMemorySearch() } label: {
                    ZStack {
                        Text(String(localized: "chat.context.search.action")).opacity(isSearchingMemory ? 0 : 1)
                        if isSearchingMemory { ProgressView() }
                    }.frame(minWidth: 44)
                }
                .buttonStyle(NolaSecondaryButtonStyle())
                .disabled(isSearchingMemory || memorySearchQuery.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityIdentifier("chat.context.search.start")
            }
            if let memorySearchFailure {
                Text(memorySearchFailure).font(.subheadline).foregroundStyle(.red)
            } else if let memorySearchResults {
                if memorySearchResults.isEmpty {
                    Text("chat.context.search.empty").font(.subheadline).foregroundStyle(.secondary)
                        .accessibilityIdentifier("chat.context.search.empty")
                }
                ForEach(memorySearchResults) { hit in
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(alignment: .top) {
                            Text(hit.sourceLabel).font(.caption.weight(.semibold)).foregroundColor(.primary)
                            Spacer()
                            if hit.score > 0 { Text("\(String(localized: "chat.context.search.score_prefix")) \(hit.score)").font(.caption2).foregroundColor(.secondary) }
                        }
                        Text(hit.preview).font(.subheadline).foregroundStyle(.primary).lineLimit(4).textSelection(.enabled)
                    }.padding(.vertical, 4)
                }
            }
        } header: { Text("chat.context.search.header") } footer: {
            Text("chat.context.search.footer").font(.subheadline).foregroundStyle(.primary)
        }

        textEditorSection(text: $knowledgePoints, minHeight: 140, header: String(localized: "chat.context.knowledge.header"),
                          footer: String(localized: "chat.context.knowledge.draft_footer"), identifier: "chat-context-knowledge")
        textEditorSection(text: $conversationWiki, minHeight: 170, header: String(localized: "chat.context.wiki.header"),
                          footer: String(localized: "chat.context.wiki.footer"), identifier: "chat-context-wiki")
        textEditorSection(text: $longTermMemory, minHeight: 130, header: String(localized: "chat.context.long_term.header"),
                          footer: String(localized: "chat.context.long_term.footer"))
        textEditorSection(text: $userPreferences, minHeight: 130, header: String(localized: "chat.context.preferences.header"),
                          footer: String(localized: "chat.context.preferences.footer"))

        Section {
            Button { saveChanges(dismissAfterSaving: false) } label: {
                HStack(spacing: 8) {
                    ZStack { if isSavingMemoryProfile { ProgressView().controlSize(.small) } }.frame(width: 20, height: 20)
                    Text(String(localized: "chat.context.memory.save"))
                }.font(.subheadline.weight(.semibold)).frame(maxWidth: .infinity)
            }
            .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 12))
            .disabled(!hasUnsavedChanges || isSavingMemoryProfile || isCompacting)
        }
    }

    @ViewBuilder
    private var toolsPaneSections: some View {
        Section {
            if !hostMCPServers.isEmpty { hostMCPServersList(items: hostMCPServers) }
            if !mcpServers.isEmpty { localMCPServersReadOnlyList(items: mcpServers) }
            NavigationLink {
                PersonalCapabilitiesLibraryView(initialKind: .mcp, onLibraryReloaded: { library in
                    // The library commits directly to Core. Reflect it without marking unrelated
                    // memory and document edits as saved, or replacing a draft Skill.
                    mcpServers = library.mcpServers
                    if initialSkills == uploadedSkills {
                        initialSkills = library.uploadedSkills
                        uploadedSkills = library.uploadedSkills
                    }
                }, hostSkills: hostUploadedSkills)
            } label: {
                Label("chat.context.mcp.manage_local", systemImage: "square.grid.2x2")
            }
            .accessibilityIdentifier("chat.context.mcp.manage")
        } header: { Text("chat.context.mcp.header") } footer: {
            if !hostMCPServers.isEmpty {
                Text("chat.context.mcp.host.footer").font(.subheadline).foregroundStyle(.primary)
            }
        }

        Section {
            if documentsReadable {
                uploadedItemsList(items: $uploadedDocuments, emptyText: hostUploadedDocuments.isEmpty ? String(localized: "chat.context.documents.empty") : "")
            } else {
                Text("chat.context.documents.read_error").foregroundStyle(.secondary)
            }
            hostDocumentsList(items: hostUploadedDocuments)
            Button {
                contextFileImporterTarget = .document; contextImportOwner = ContextFileImportOwner(conversationID: conversationID); showContextFileImporter = true
            } label: { Label(String(localized: "chat.context.documents.upload"), systemImage: "doc.badge.plus") }
                .disabled(!documentsReadable)
        } header: { Text("chat.context.documents.header") } footer: {
            Text("chat.context.documents.footer").font(.subheadline).foregroundStyle(.primary)
        }

        Section {
            Button { showsAccess = true } label: { Label(String(localized: "chat.access.title"), systemImage: "hand.raised") }
                .disabled(conversationID == nil)
                .sheet(isPresented: $showsAccess) { accessSheet() }
        }
    }

    @ViewBuilder
    private var skillsModeSections: some View {
        Section {
            VStack(alignment: .leading, spacing: 10) {
                Text(String(localized: "chat.context.skills.library")).font(.title3.weight(.semibold))
                Text(String(localized: "chat.context.skills.library.footer")).font(.caption).foregroundColor(.secondary)
            }
            HStack(spacing: 10) {
                Label("\(uploadedSkills.filter(\.enabled).count + hostUploadedSkills.filter(\.enabled).count) \(String(localized: "chat.context.skills.enabled_count"))", systemImage: "checkmark.circle.fill")
                Spacer()
                Text("\(uploadedSkills.count + hostUploadedSkills.count) \(String(localized: "chat.context.skills.total_count"))")
            }.font(.caption.weight(.medium)).foregroundStyle(.secondary)
        } header: { Text(String(localized: "chat.context.skills.header")) }

        skillGallery(items: $uploadedSkills, hostItems: hostUploadedSkills)

        Section {
            Button {
                uploadedSkills.append(UserUploadedContextItem(
                    name: String(localized: "chat.context.skills.new_skill_name"),
                    content: String(localized: "chat.context.skills.template.body"),
                    description: String(localized: "chat.context.skills.new_skill_description"), enabled: true))
                selectedSkillID = uploadedSkills.last?.id
                noticeMessage = String(localized: "chat.context.skills.template_created")
            } label: { Label(String(localized: "chat.context.skills.create_template"), systemImage: "plus") }
            Button {
                contextFileImporterTarget = .skill; contextImportOwner = ContextFileImportOwner(conversationID: conversationID); showContextFileImporter = true
            } label: { Label(String(localized: "chat.context.skills.upload_file"), systemImage: "square.and.arrow.down") }
        } footer: { Text(String(localized: "chat.context.skills.footer")) }
    }

    // MARK: - Actions

    private func saveChanges(dismissAfterSaving: Bool) {
        isSavingMemoryProfile = true; errorMessage = nil
        switch displayMode {
        case .context:
            let snapshot = ConversationKnowledgeSaveSnapshot(conversationID: conversationID, knowledgePoints: knowledgePoints, wiki: conversationWiki)
            Task { @MainActor in
                defer { isSavingMemoryProfile = false }
                var savedAnyPart = false
                do {
                    if initialMemoryText != [sessionMemory, longTermMemory, userPreferences]
                        || initialSkills != uploadedSkills {
                        try await onSaveMemoryProfile()
                        initialMemoryText = [sessionMemory, longTermMemory, userPreferences]
                        initialSkills = uploadedSkills; savedAnyPart = true
                    }
                    if let onSaveUploadedDocuments, let initialDocuments, initialDocuments != uploadedDocuments {
                        uploadedDocuments = try onSaveUploadedDocuments(uploadedDocuments)
                        self.initialDocuments = uploadedDocuments; savedAnyPart = true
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
            Task {
                defer { isSavingMemoryProfile = false }
                do { try await onSaveMemoryProfile(); dismiss() }
                catch { errorMessage = error.localizedDescription }
            }
        }
    }

    private func runCompact() {
        guard !isCompacting else { return }
        isCompacting = true; errorMessage = nil; noticeMessage = nil
        Task {
            defer { isCompacting = false }
            do { noticeMessage = try await onCompact(); NolaHaptics.success() }
            catch { errorMessage = error.localizedDescription }
        }
    }

    private func resetMemorySearch() {
        memorySearchTask?.cancel()
        memorySearchTask = nil
        memorySearchFailure = nil
        memorySearchResults = nil
    }

    private func runMemorySearch() {
        let query = memorySearchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !query.isEmpty, !isSearchingMemory else { return }
        resetMemorySearch()
        memorySearchTask = Task { @MainActor in
            defer { if !Task.isCancelled { memorySearchTask = nil } }
            do {
                let hits = try await onSearchMemory(query)
                guard !Task.isCancelled else { return }
                memorySearchResults = hits
            } catch {
                guard !Task.isCancelled else { return }
                memorySearchFailure = error.localizedDescription
            }
        }
    }

    // MARK: - Reusable Builders

    private func ringSegmentColor(_ kind: IOSContextRingSegment.Kind) -> Color {
        switch kind {
        case .system: Color(red: 0.24, green: 0.52, blue: 0.94)
        case .tools: Color(red: 0.58, green: 0.38, blue: 0.92)
        case .memory: Color(red: 0.16, green: 0.68, blue: 0.56)
        case .history: Color(red: 0.92, green: 0.56, blue: 0.20)
        }
    }

    private func cacheTierTint(_ tier: IOSPromptCacheRatePresentation.Tier) -> Color {
        switch tier { case .high: DesignTokens.successColor; case .medium: DesignTokens.warningColor; case .low, .empty: .secondary }
    }

    private func textEditorSection(text: Binding<String>, minHeight: CGFloat, header: String, footer: String, identifier: String? = nil) -> some View {
        Section {
            TextEditor(text: text).frame(minHeight: minHeight).font(.body)
                .scrollContentBackground(.hidden).background(DesignTokens.cardBackgroundColor)
                .accessibilityIdentifier(identifier ?? "")
        } header: { Text(header) } footer: {
            Text(footer).font(.subheadline).foregroundStyle(.primary)
        }
    }

    private func compactContextButton(identifier: String) -> some View {
        Button { runCompact() } label: {
            HStack(spacing: 8) {
                if isCompacting { ProgressView().controlSize(.small) }
                else { Image(systemName: "rectangle.compress.vertical").font(.subheadline.weight(.medium)) }
                Text(isCompacting
                     ? String(localized: "chat.context.compact.running", defaultValue: "Compacting…")
                     : String(localized: "chat.context.compact.now", defaultValue: "Compact Context Now"))
            }.font(.subheadline.weight(.medium)).frame(maxWidth: .infinity)
        }
        .buttonStyle(NolaSecondaryButtonStyle(cornerRadius: 12))
        .disabled(isSavingMemoryProfile || isCompacting).accessibilityIdentifier(identifier)
    }

    private func contextDiagnosticsDisclosure(usage: ConversationContextUsage, cache: IOSPromptCacheRatePresentation) -> some View {
        DisclosureGroup(isExpanded: $showContextDiagnostics) {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 112), alignment: .leading)], alignment: .leading, spacing: 12) {
                contextMetric(title: String(localized: "chat.context.metric.measurement"),
                              value: String(localized: usage.contextIsEstimated ? "chat.context.metric.estimated_request" : "chat.context.metric.measured_request"))
                if let req = usage.cacheDiagnosticRequestID { contextMetric(title: String(localized: "chat.context.metric.cache_request"), value: req) }
                if let att = usage.cacheDiagnosticAttemptID { contextMetric(title: String(localized: "chat.context.metric.cache_attempt"), value: att) }
                if usage.hasEstimatedBreakdown {
                    contextMetric(title: String(localized: "chat.context.metric.active"), value: "\(usage.activeMessageTokens)")
                    contextMetric(title: String(localized: "chat.context.metric.memory"), value: "\(usage.longTermMemoryTokens)")
                    contextMetric(title: String(localized: "chat.context.metric.preferences"), value: "\(usage.userPreferencesTokens)")
                    contextMetric(title: String(localized: "chat.context.metric.mcp"), value: "\(usage.mcpServersTokens)")
                    contextMetric(title: String(localized: "chat.context.metric.skills"), value: "\(usage.uploadedSkillsTokens)")
                    contextMetric(title: String(localized: "chat.context.metric.documents"), value: "\(usage.uploadedDocumentsTokens)")
                }
                if let status = usage.promptCacheStatus { contextMetric(title: String(localized: "chat.context.metric.prompt_cache"), value: promptCacheStatusLabel(status)) }
                contextMetric(title: String(localized: "chat.context.metric.cache_hit_rate"),
                              value: cache.hitRatePercent.map { ($0 / 100).formatted(.percent.precision(.fractionLength(1))) } ?? String(localized: "chat.context.metric.cache_unknown"))
                if let v = usage.cacheReportedRequests { contextMetric(title: String(localized: "chat.context.metric.cache_reported"), value: v.formatted()) }
                if let v = usage.cacheUnreportedRequests, v > 0 { contextMetric(title: String(localized: "chat.context.metric.cache_unreported"), value: v.formatted()) }
                if let v = usage.cachedInputTokens { contextMetric(title: String(localized: "chat.context.metric.cache_read"), value: formattedTokenCount(v)) }
                if let v = usage.cacheWriteInputTokens { contextMetric(title: String(localized: "chat.context.metric.cache_write"), value: formattedTokenCount(v)) }
                if usage.hasEstimatedBreakdown {
                    contextMetric(title: String(localized: "chat.context.metric.supplemental"), value: "\(usage.supplementalTokens)")
                    contextMetric(title: String(localized: "chat.context.metric.archived"), value: "\(usage.archivedMessageCount)")
                }
            }.padding(.top, 8)
        } label: {
            Text(String(localized: "chat.context.diagnostics.header")).font(.subheadline.weight(.medium))
                .foregroundStyle(DesignTokens.secondaryContentColor).frame(minHeight: 40)
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).accessibilityIdentifier("chat.context.diagnostics")
    }

    private func contextStructureRingCard(usage: ConversationContextUsage) -> some View {
        let ring = IOSContextRingModel.build(from: usage)
        let total = IOSContextRingModel.compactTokens(ring.totalTokens)
        let limit = IOSContextRingModel.compactTokens(ring.tokenLimit)
        return VStack(alignment: .leading, spacing: 12) {
            LabeledContent {
                Text(verbatim: "\(total) / \(limit)").monospacedDigit()
                    .accessibilityIdentifier("chat.context.tokens")
            } label: {
                Text(String(localized: usage.contextIsEstimated
                    ? "chat.context.metric.estimated_request" : "chat.context.metric.measured_request"))
            }
            .font(.subheadline)
            if ring.segments.isEmpty {
                ProgressView(value: Double(ring.percentage), total: 100)
            } else {
                let dial = ZStack {
                    Circle().strokeBorder(Color.secondary.opacity(0.14), lineWidth: 10)
                    ForEach(ring.segments) { segment in
                        if segment.endFraction > segment.startFraction {
                            Circle().inset(by: 5)
                                .trim(from: segment.startFraction, to: segment.endFraction)
                                .stroke(ringSegmentColor(segment.kind), lineWidth: 10)
                                .rotationEffect(.degrees(-90))
                        }
                    }
                    Text(verbatim: "\(ring.percentage)%")
                        .font(.title3.weight(.bold).monospacedDigit()).lineLimit(1)
                        .foregroundStyle(ring.percentage >= 80 ? DesignTokens.warningColor : DesignTokens.contentColor)
                }
                .aspectRatio(1, contentMode: .fit)
                .accessibilityElement(children: .combine)
                .accessibilityIdentifier("chat.context.ring")
                let legend = VStack(spacing: 8) {
                    ForEach(ring.segments) { segment in
                        HStack(spacing: 8) {
                            Circle().fill(ringSegmentColor(segment.kind)).frame(width: 8, height: 8)
                            Text(NSLocalizedString(segment.kind.titleKey, value: segment.kind.defaultTitle,
                                                   comment: "Context ring legend segment"))
                                .foregroundStyle(DesignTokens.secondaryContentColor)
                            Spacer(minLength: 4)
                            Text(verbatim: IOSContextRingModel.compactTokens(segment.tokens))
                                .fontWeight(.medium).monospacedDigit()
                                .accessibilityIdentifier("chat.context.tokens." + segment.kind.rawValue)
                        }
                        .font(.subheadline)
                    }
                }
                // Let the legend determine the chart height and adapt to Dynamic Type.
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 20) {
                        dial
                        legend
                    }
                    .fixedSize(horizontal: false, vertical: true)
                    legend
                }
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private func promptCacheHitRateCard(_ cache: IOSPromptCacheRatePresentation, promptCacheStatus: String?) -> some View {
        let tint = cacheTierTint(cache.tier)
        HStack(spacing: 12) {
            Image(systemName: cache.tier == .empty ? "bolt.slash" : "bolt.fill")
                .font(.subheadline.weight(.semibold)).foregroundStyle(tint).frame(width: 32, height: 32)
                .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 9, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(NSLocalizedString("chat.context.cache.card_title", value: "Prompt Cache Hit Rate", comment: "Prompt cache hit rate card title"))
                    .font(.caption.weight(.semibold)).foregroundStyle(.primary)
                if cache.hitRatePercent != nil {
                    if let cached = cache.cachedInputTokens, let total = cache.totalInputTokens {
                        Text(String(format: NSLocalizedString("chat.context.cache.hit_ratio_format", value: "Hit %@ / Input %@", comment: "Prompt cache hit over input tokens"),
                                    IOSContextRingModel.compactTokens(cached), IOSContextRingModel.compactTokens(total)))
                            .font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                    } else if let status = promptCacheStatus {
                        Text(promptCacheStatusLabel(status)).font(.caption2).foregroundStyle(.secondary)
                    }
                } else {
                    Text(NSLocalizedString("chat.context.cache.no_data", value: "No cache data yet", comment: "No prompt cache data yet"))
                        .font(.caption2).foregroundStyle(.secondary)
                }
            }
            Spacer(minLength: 8)
            Text(cache.formattedRate).font(.subheadline.weight(.bold).monospacedDigit()).foregroundStyle(tint)
                .padding(.horizontal, 10).padding(.vertical, 5).background(tint.opacity(0.12), in: Capsule())
        }
        .padding(12)
        .background(tint.opacity(0.07), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(tint.opacity(0.22), lineWidth: 0.75))
        .accessibilityElement(children: .combine).accessibilityIdentifier("chat.context.cache_hit_card")
    }

    private func contextMetric(title: String, value: String) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(title).font(.caption2).foregroundColor(.secondary)
            Text(value).font(.caption.weight(.semibold)).foregroundColor(.primary)
        }.frame(maxWidth: .infinity, alignment: .leading)
    }

    private func formattedTokenCount(_ value: Int) -> String {
        if value >= 1_000_000 { return String(format: "%.1fM", Double(value) / 1_000_000) }
        if value >= 1_000 { return String(format: "%.1fK", Double(value) / 1_000) }
        return String(value)
    }

    private func promptCacheStatusLabel(_ status: String) -> String {
        switch status {
        case "disabled": String(localized: "chat.context.cache.disabled")
        case "invalid_identity": String(localized: "chat.context.cache.invalid")
        case "first_request": String(localized: "chat.context.cache.first_request")
        case "hit": String(localized: "chat.context.cache.hit")
        case "write": String(localized: "chat.context.cache.write")
        case "miss": String(localized: "chat.context.cache.miss")
        case "stable_candidate": String(localized: "chat.context.cache.candidate")
        default: String(localized: "chat.context.cache.unknown")
        }
    }

    private func contextSuggestionCard(_ suggestion: ConversationContextUsage.ContextSuggestion) -> some View {
        let tint: Color = switch suggestion.severity {
        case .high: DesignTokens.dangerColor; case .medium: DesignTokens.warningColor
        case .low: DesignTokens.primaryColor; case .info: .secondary
        }
        return VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .top, spacing: 8) {
                Text(suggestion.title).font(.caption.weight(.semibold)).foregroundColor(.primary)
                Spacer()
                if suggestion.estimatedSavingsTokens > 0 {
                    Text("~\(suggestion.estimatedSavingsTokens) \(String(localized: "chat.context.tokens"))").font(.caption).monospacedDigit().foregroundColor(.secondary)
                }
            }
            if !suggestion.detail.isEmpty { Text(suggestion.detail).font(.caption).foregroundColor(.secondary) }
        }
        .padding(14)
        .background(tint.opacity(0.10), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(tint.opacity(0.28), lineWidth: 1))
    }

    private func uploadedItemsList(items: Binding<[UserUploadedContextItem]>, emptyText: String) -> some View {
        Group {
            if items.wrappedValue.isEmpty && !emptyText.isEmpty {
                Text(emptyText).font(.subheadline).foregroundColor(.secondary)
            }
            ForEach(items) { $item in
                VStack(alignment: .leading, spacing: 8) {
                    Toggle(String(localized: "chat.context.toggle.enabled"), isOn: $item.enabled)
                    TextField(String(localized: "chat.context.field.name"), text: $item.name)
                    Text("\(item.content.count) \(String(localized: "chat.context.unit.characters"))").font(.caption).foregroundColor(.secondary)
                    TextEditor(text: $item.content).frame(minHeight: 90).font(.caption)
                        .scrollContentBackground(.hidden).background(DesignTokens.cardBackgroundColor)
                }.padding(.vertical, 4)
            }.onDelete { items.wrappedValue.remove(atOffsets: $0) }
        }
    }

    private func infoCard<Content: View>(fillOpacity: Double = 0.08, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6, content: content)
            .padding(12)
            .background(DesignTokens.primaryColor.opacity(fillOpacity), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .overlay { RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1) }
    }

    // MARK: - Skills Gallery & Detail

    @ViewBuilder
    private func skillGallery(items: Binding<[UserUploadedContextItem]>, hostItems: [UserUploadedContextItem]) -> some View {
        if items.wrappedValue.isEmpty && hostItems.isEmpty {
            Section {
                ContentUnavailableView(String(localized: "chat.context.skills.empty_title"), systemImage: "shippingbox",
                                       description: Text(String(localized: "chat.context.skills.empty")))
            }
        } else {
            ForEach(SkillVisualCategory.allCases) { category in
                let localItems = items.wrappedValue.filter { skillCategory(for: $0) == category }
                let remoteItems = hostItems.filter { skillCategory(for: $0) == category }
                if !localItems.isEmpty || !remoteItems.isEmpty {
                    Section {
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 148), spacing: 12)], alignment: .leading, spacing: 12) {
                            ForEach(localItems) { skill in
                                localSkillCard(item: safeSkillBinding(for: skill.id, fallback: skill, in: items), skillID: skill.id, items: items, category: category)
                            }
                            ForEach(remoteItems) { hostSkillCard(item: $0, category: category) }
                        }.padding(.vertical, 4)
                    } header: { Label(skillCategoryMeta(category).title, systemImage: skillCategoryMeta(category).symbol) }
                }
            }
        }
    }

    private func safeSkillBinding(for id: UUID, fallback: UserUploadedContextItem, in items: Binding<[UserUploadedContextItem]>) -> Binding<UserUploadedContextItem> {
        Binding(get: { items.wrappedValue.first(where: { $0.id == id }) ?? fallback },
                set: { updated in if let idx = items.wrappedValue.firstIndex(where: { $0.id == id }) { items.wrappedValue[idx] = updated } })
    }

    private func skillCardSurface<Content: View>(@ViewBuilder content: () -> Content) -> some View {
        content().padding(14).frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
            .background(Color.secondary.opacity(0.055), in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }

    private func localSkillCard(item: Binding<UserUploadedContextItem>, skillID: UUID, items: Binding<[UserUploadedContextItem]>, category: SkillVisualCategory) -> some View {
        skillCardSurface {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top) {
                    skillCategoryIcon(category); Spacer(minLength: 8)
                    Toggle("", isOn: item.enabled).labelsHidden().controlSize(.small).accessibilityLabel(String(localized: "chat.context.toggle.enabled"))
                }
                NavigationLink {
                    LocalSkillDetailContainer(exists: items.wrappedValue.contains { $0.id == skillID }) { localSkillDetail(item: item, category: category) }
                } label: {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(skillDisplayName(item.wrappedValue)).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(2)
                        Text(skillSummary(item.wrappedValue)).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                        HStack(spacing: 4) { Text(String(localized: "chat.context.skills.local")); Spacer(minLength: 4) }.font(.caption2.weight(.medium)).foregroundStyle(.tertiary)
                    }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                }.buttonStyle(NolaActionButtonStyle())
            }
        }.accessibilityElement(children: .contain)
    }

    private func hostSkillCard(item: UserUploadedContextItem, category: SkillVisualCategory) -> some View {
        NavigationLink { hostSkillDetail(item: item, category: category) } label: {
            skillCardSurface {
                VStack(alignment: .leading, spacing: 12) {
                    HStack(alignment: .top) {
                        skillCategoryIcon(category); Spacer(minLength: 8)
                        Image(systemName: item.enabled ? "checkmark.circle.fill" : "circle").foregroundStyle(item.enabled ? DesignTokens.successColor : Color.secondary)
                    }
                    Text(skillDisplayName(item)).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(2)
                    Text(skillSummary(item)).font(.caption).foregroundStyle(.secondary).lineLimit(3)
                    HStack(spacing: 4) { Text(String(localized: "chat.context.skills.host")); Spacer(minLength: 4) }.font(.caption2.weight(.medium)).foregroundStyle(.tertiary)
                }
            }.contentShape(Rectangle())
        }.buttonStyle(NolaActionButtonStyle())
    }

    private func localSkillDetail(item: Binding<UserUploadedContextItem>, category: SkillVisualCategory) -> some View {
        Form {
            Group {
                Section {
                    HStack(spacing: 12) {
                        skillCategoryIcon(category)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(skillCategoryMeta(category).title).font(.subheadline.weight(.semibold))
                            Text(String(localized: "chat.context.skills.local_editable")).font(.caption).foregroundStyle(.secondary)
                        }
                        Spacer()
                        Toggle(String(localized: "chat.context.toggle.enabled"), isOn: item.enabled).labelsHidden()
                    }
                }
                Section(String(localized: "chat.context.skills.identity")) {
                    GitHubSkillSourceLink(reference: item.wrappedValue.packageReference)
                    TextField(String(localized: "chat.context.skills.name"), text: item.name)
                    TextField(String(localized: "chat.context.skills.description"), text: item.description, axis: .vertical).lineLimit(2...5)
                }
                Section {
                    TextEditor(text: item.content).frame(minHeight: 260).font(.system(.caption, design: .monospaced))
                        .scrollContentBackground(.hidden).background(DesignTokens.cardBackgroundColor)
                } header: {
                    HStack {
                        Text(String(localized: "chat.context.skills.instructions")); Spacer()
                        Text("\(item.wrappedValue.content.count) \(String(localized: "chat.context.unit.characters"))").font(.caption).monospacedDigit().foregroundStyle(.secondary)
                    }
                }
                Section {
                    Button { onUseSkill(skillInvocation(for: item.wrappedValue)) } label: { Label(String(localized: "chat.context.skills.use"), systemImage: "arrow.turn.down.left") }
                    Button { UIPasteboard.general.string = skillInvocation(for: item.wrappedValue); noticeMessage = String(localized: "chat.context.skills.copied") } label: {
                        Label(String(localized: "chat.context.copy"), systemImage: "doc.on.doc")
                    }
                    Button(role: .destructive) { pendingSkillDeletionID = item.wrappedValue.id } label: { Label(String(localized: "chat.context.delete"), systemImage: "trash") }
                }
            }.listRowBackground(DesignTokens.surfaceColor).listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface().navigationTitle(skillDisplayName(item.wrappedValue)).navigationBarTitleDisplayMode(.inline)
        .confirmationDialog(
            String(localized: "chat.context.skills.delete_title"),
            isPresented: Binding(get: { pendingSkillDeletionID == item.wrappedValue.id },
                                 set: { if !$0 && pendingSkillDeletionID == item.wrappedValue.id { pendingSkillDeletionID = nil } }),
            titleVisibility: .visible
        ) {
            Button(String(localized: "chat.context.delete"), role: .destructive) { deletePendingSkill() }
            Button(L10n.cancel, role: .cancel) { pendingSkillDeletionID = nil }
        } message: { Text(String(localized: "chat.context.skills.delete_message")) }
    }

    private func hostSkillDetail(item: UserUploadedContextItem, category: SkillVisualCategory) -> some View {
        List {
            Group {
                Section {
                    HStack(spacing: 12) {
                        skillCategoryIcon(category)
                        VStack(alignment: .leading, spacing: 3) {
                            Text(skillDisplayName(item)).font(.headline)
                            Text(String(localized: "chat.context.skills.host_managed")).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                    GitHubSkillSourceLink(reference: item.packageReference)
                }
                if !item.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Section(String(localized: "chat.context.skills.purpose")) { Text(item.description) }
                }
                Section(String(localized: "chat.context.skills.instructions")) {
                    Text(item.content).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                }
                Section {
                    Button { onUseSkill(skillInvocation(for: item)) } label: { Label(String(localized: "chat.context.skills.use"), systemImage: "arrow.turn.down.left") }
                }
            }.listRowBackground(DesignTokens.surfaceColor).listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface().navigationTitle(skillDisplayName(item)).navigationBarTitleDisplayMode(.inline)
    }

    private func skillCategory(for item: UserUploadedContextItem) -> SkillVisualCategory {
        let v = "\(item.name) \(item.description) \(item.content.prefix(500))".lowercased()
        let rules: [(SkillVisualCategory, [String])] = [
            (.documents, ["word", "excel", "powerpoint", "ppt", "docx", "xlsx", "文档", "表格", "演示文稿"]),
            (.data, ["data", "csv", "sql", "分析", "统计", "图表"]),
            (.design, ["figma", "design", "image", "设计", "视觉", "图片"]),
            (.communication, ["email", "meeting", "translate", "邮件", "会议", "翻译", "沟通"]),
            (.automation, ["automation", "schedule", "workflow", "自动化", "定时", "任务"]),
            (.research, ["research", "search", "arxiv", "研究", "检索", "搜索"]),
            (.workspace, ["file", "workspace", "git", "code", "文件", "工作区", "代码"]),
        ]
        return rules.first { _, keys in keys.contains(where: v.contains) }?.0 ?? .custom
    }

    private func skillCategoryMeta(_ category: SkillVisualCategory) -> (title: String, symbol: String, tint: Color) {
        switch category {
        case .documents: (String(localized: "chat.context.skills.category.documents"), "doc.text.fill", .blue)
        case .data: (String(localized: "chat.context.skills.category.data"), "chart.xyaxis.line", .green)
        case .design: (String(localized: "chat.context.skills.category.design"), "paintpalette.fill", .pink)
        case .communication: (String(localized: "chat.context.skills.category.communication"), "bubble.left.and.bubble.right.fill", .cyan)
        case .automation: (String(localized: "chat.context.skills.category.automation"), "clock.arrow.trianglehead.counterclockwise.rotate.90", .orange)
        case .research: (String(localized: "chat.context.skills.category.research"), "sparkle.magnifyingglass", .indigo)
        case .workspace: (String(localized: "chat.context.skills.category.workspace"), "folder.fill", .teal)
        case .custom: (String(localized: "chat.context.skills.category.custom"), "shippingbox.fill", .secondary)
        }
    }

    private func skillCategoryIcon(_ category: SkillVisualCategory) -> some View {
        let meta = skillCategoryMeta(category)
        return Image(systemName: meta.symbol).font(.system(size: 15, weight: .semibold)).foregroundStyle(meta.tint)
            .frame(width: 36, height: 36).background(meta.tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }

    private func skillDisplayName(_ item: UserUploadedContextItem) -> String {
        item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.context.skills.untitled") : item.name
    }

    private func skillSummary(_ item: UserUploadedContextItem) -> String {
        let d = item.description.trimmingCharacters(in: .whitespacesAndNewlines)
        return d.isEmpty ? String(localized: item.enabled ? "chat.context.skills.enabled_desc" : "chat.context.skills.disabled_desc") : d
    }

    private func deletePendingSkill() {
        guard let id = pendingSkillDeletionID else { return }
        uploadedSkills.removeAll { $0.id == id }; if selectedSkillID == id { selectedSkillID = nil }; pendingSkillDeletionID = nil
    }

    // MARK: - Documents & MCP Lists

    @ViewBuilder
    private func hostDocumentsList(items: [UserUploadedContextItem]) -> some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(String(localized: "chat.context.documents.host.header")).font(.caption.weight(.semibold)).foregroundColor(.secondary)
                ForEach(items) { item in
                    infoCard {
                        HStack {
                            Text(item.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.host_document.default_name") : item.name).font(.subheadline.weight(.semibold))
                            Spacer()
                            Text(item.enabled ? String(localized: "chat.context.documents.host.enabled") : String(localized: "chat.context.documents.host.disabled"))
                                .font(.caption2.weight(.semibold)).foregroundColor(item.enabled ? DesignTokens.successColor : .secondary)
                        }
                        if !item.description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            Text(item.description).font(.caption).foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                        Label("\(item.content.count) \(String(localized: "chat.context.unit.characters"))", systemImage: "doc.text").font(.caption).foregroundColor(.secondary)
                    }
                }
            }.padding(.vertical, 4)
        }
    }

    private func localMCPServersReadOnlyList(items: [UserMCPServer]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(items) { server in
                infoCard(fillOpacity: 0.06) {
                    mcpServerHeader(name: server.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.context.mcp.default_name") : server.name,
                                    badge: String(localized: server.enabled ? "chat.context.toggle.enabled" : "chat.context.sources.disabled"),
                                    active: server.enabled, endpoint: server.endpoint, description: server.description)
                }
            }
        }.padding(.vertical, 4)
    }

    @ViewBuilder
    private func hostMCPServersList(items: [UserMCPServer]) -> some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(String(localized: "chat.context.mcp.host.header")).font(.caption.weight(.semibold)).foregroundColor(.secondary)
                ForEach(items) { server in
                    infoCard {
                        mcpServerHeader(name: server.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.host_mcp.default_name") : server.name,
                                        badge: String(localized: server.availability == "available" ? "chat.context.mcp.host.connected" : "chat.context.mcp.host.unavailable"),
                                        active: server.availability == "available", endpoint: server.endpoint, description: server.description)
                        if let version = server.protocolVersion, !version.isEmpty {
                            Text("MCP \(version)").font(.caption2.monospaced()).foregroundColor(.secondary)
                        }
                        let catalogCount = (server.tools?.count ?? 0) + (server.resources?.count ?? 0) + (server.resourceTemplates?.count ?? 0) + (server.prompts?.count ?? 0)
                        DisclosureGroup(String(format: String(localized: "chat.context.mcp.host.catalog_count"), catalogCount)) {
                            hostMCPNames(String(localized: "chat.context.mcp.host.tools"), names: server.tools ?? [])
                            hostMCPNames(String(localized: "chat.context.mcp.host.resources"), names: server.resources ?? [])
                            hostMCPNames(String(localized: "chat.context.mcp.host.templates"), names: server.resourceTemplates ?? [])
                            hostMCPNames(String(localized: "chat.context.mcp.host.prompts"), names: server.prompts ?? [])
                        }.disclosureGroupStyle(NolaRowDisclosureStyle()).font(.caption)
                    }
                }
            }.padding(.vertical, 4)
        }
    }

    @ViewBuilder
    private func mcpServerHeader(name: String, badge: String, active: Bool, endpoint: String, description: String) -> some View {
        HStack(alignment: .firstTextBaseline) {
            Text(name).font(.subheadline.weight(.semibold))
            Spacer()
            Text(badge).font(.caption2.weight(.semibold)).foregroundColor(active ? DesignTokens.successColor : .secondary)
        }
        if !endpoint.isEmpty { Text(endpoint).font(.caption).foregroundColor(.secondary).lineLimit(1).truncationMode(.middle) }
        if !description.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
            Text(description).font(.caption).foregroundColor(.secondary).fixedSize(horizontal: false, vertical: true)
        }
    }

    private func hostMCPNames(_ title: String, names: [String]) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text("\(title) · \(names.count)").font(.caption2.weight(.semibold)).foregroundColor(.secondary)
            ForEach(names.prefix(20), id: \.self) { Text($0).font(.caption2.monospaced()).textSelection(.enabled) }
        }.frame(maxWidth: .infinity, alignment: .leading).padding(.top, 4)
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
                        problems.append(String(format: String(localized: "chat.context.import.limit"), urls[index...].map(\.lastPathComponent).joined(separator: ", ")))
                        break
                    }
                    do {
                        let draft = try await ChatAttachmentPipeline.contextDocument(from: url)
                        guard !Task.isCancelled, owner == conversationID else { return }
                        uploadedDocuments.append(UserUploadedContextItem(name: draft.name, content: draft.extractedContent,
                                                                         description: IOSContextFileImportPolicy.firstNonEmptyLine(in: draft.extractedContent)))
                        if let warning = draft.importWarning { problems.append("\(draft.name): \(warning)") }
                    } catch { problems.append("\(url.lastPathComponent): \(error.localizedDescription)") }
                }
            } catch { if !IOSContextFileImportPolicy.isCancellation(error) { problems.append(error.localizedDescription) } }
            if !Task.isCancelled, owner == conversationID, !problems.isEmpty { errorMessage = problems.joined(separator: "\n") }
        }
    }

    private func importUploadedFiles(_ result: Result<[URL], Error>, into items: Binding<[UserUploadedContextItem]>) {
        do {
            let imported = IOSContextFileImportPolicy.importFiles(try result.get(), existing: items.wrappedValue)
            items.wrappedValue = imported.items
            if !imported.problems.isEmpty { errorMessage = imported.problems.joined(separator: "\n") }
        } catch { if !IOSContextFileImportPolicy.isCancellation(error) { errorMessage = error.localizedDescription } }
    }

    // MARK: - Focus & Delegation Tree

    @ViewBuilder
    private var focusAndDelegationOverviewSection: some View {
        let runningTasks = delegatedTasks.filter(\.isActive)
        let activeTask = selectedFocusTaskID.flatMap { id in delegatedTasks.first { $0.id == id } } ?? runningTasks.first
        let activeTodo = planTodos.first { $0.status == "in_progress" || $0.status == "running" } ?? planTodos.first { $0.status == "pending" }
        let doneTodos = planTodos.filter { $0.status == "completed" || $0.status == "done" }.count
        let focusEyebrow = activeTask != nil
            ? NSLocalizedString("inspector.focus.subagent", value: "Current Focus · SUBAGENT", comment: "Subagent focus")
            : (activeTodo != nil
               ? NSLocalizedString("inspector.focus.plan", value: "Current Focus · Plan Step", comment: "Plan focus")
               : NSLocalizedString("inspector.focus.main", value: "Current Focus · Main Session", comment: "Main focus"))
        let focusTitle = activeTask?.focusTitle(locale: locale) ?? activeTodo?.content ?? (conversationTitle.isEmpty ? "Nola" : conversationTitle)
        let focusDetail = activeTask.flatMap { task in task.current_step.flatMap { !$0.isEmpty && $0 != focusTitle ? $0 : nil } }

        Section {
            VStack(alignment: .leading, spacing: 10) {
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Circle().fill(activeTask?.isActive == true ? DesignTokens.actionColor : Color.secondary.opacity(0.45)).frame(width: 7, height: 7)
                        Text(focusEyebrow).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                        Spacer()
                        if let expert = activeTask?.displayedExpertName, !expert.isEmpty {
                            Text("@\(expert)").font(.caption2.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                                .padding(.horizontal, 7).padding(.vertical, 2).background(DesignTokens.rowFillColor, in: Capsule())
                        }
                    }
                    Text(focusTitle).font(.subheadline.weight(.semibold)).foregroundStyle(.primary).lineLimit(3)
                    AppleTaskAssignmentLabel(detail: activeTask?.assignmentDetail(locale: locale))
                    if activeTask?.awaitingCoordinator == true {
                        IOSCoordinatorWaitStatus()
                    } else if let focusDetail {
                        Text(focusDetail).font(.caption).foregroundStyle(.secondary).lineLimit(2)
                    }
                    if !planTodos.isEmpty {
                        let ratio = CGFloat(doneTodos) / CGFloat(max(1, planTodos.count))
                        HStack(spacing: 8) {
                            GeometryReader { geo in
                                ZStack(alignment: .leading) {
                                    Capsule().fill(Color.secondary.opacity(0.14))
                                    Capsule().fill(DesignTokens.actionColor).frame(width: max(6, geo.size.width * ratio))
                                }
                            }.frame(height: 4)
                            Text("\(doneTodos)/\(planTodos.count)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                }
                .padding(14).frame(maxWidth: .infinity, alignment: .leading)
                .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous)
                    .strokeBorder(activeTask?.isActive == true ? DesignTokens.actionColor.opacity(0.4) : Color.primary.opacity(0.08), lineWidth: 1))
                .accessibilityIdentifier("ios-inspector-focus-card")

                VStack(alignment: .leading, spacing: 0) {
                    HStack(spacing: 10) {
                        Text(verbatim: "n").font(.caption.weight(.bold)).foregroundStyle(DesignTokens.choiceSelectedForegroundColor)
                            .frame(width: 26, height: 26)
                            .background(DesignTokens.choiceSelectedFillColor, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: 8, style: .continuous).strokeBorder(DesignTokens.choiceSelectedBorderColor, lineWidth: 1))
                        VStack(alignment: .leading, spacing: 2) {
                            Text(NSLocalizedString("inspector.main_session", value: "Main Session · Nola", comment: "Main session node")).font(.caption.weight(.semibold))
                            Text(runningTasks.isEmpty
                                 ? NSLocalizedString("inspector.main_session.ready", value: "Coordinator ready · Can delegate directly to configured experts", comment: "Main session ready")
                                 : String(format: NSLocalizedString("inspector.main_session.coordinating", value: "Coordinating %d subtasks", comment: "Coordinating subagents"), runningTasks.count))
                                .font(.caption2).foregroundStyle(.secondary)
                        }
                        Spacer()
                        if !delegatedTasks.isEmpty {
                            Text(runningTasks.isEmpty ? "\(delegatedTasks.count)" : "\(runningTasks.count) / \(delegatedTasks.count)")
                                .font(.caption2.weight(.semibold).monospacedDigit())
                                .foregroundStyle(runningTasks.isEmpty ? Color.secondary : DesignTokens.actionColor)
                                .padding(.horizontal, 7).padding(.vertical, 2).background(DesignTokens.rowFillColor, in: Capsule())
                        }
                    }
                    .padding(12)
                    .background(DesignTokens.rowFillColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_card, style: .continuous).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))

                    if !delegatedTasks.isEmpty {
                        VStack(alignment: .leading, spacing: 6) {
                            ForEach(delegatedTasks) { task in
                                let isFocused = activeTask?.id == task.id
                                let title = task.focusTitle(locale: locale)
                                HStack(alignment: .center, spacing: 8) {
                                    Rectangle().fill(DesignTokens.borderColor).frame(width: 10, height: 1.5)
                                    Button { selectedFocusTaskID = task.id } label: {
                                        VStack(alignment: .leading, spacing: 3) {
                                            HStack(spacing: 6) {
                                                Text(title).font(.caption.weight(.semibold)).foregroundStyle(.primary).lineLimit(1)
                                                Spacer(minLength: 4)
                                                if !task.awaitingCoordinator {
                                                    Text(task.localizedStateLabel).font(.caption2).foregroundStyle(task.isActive ? DesignTokens.actionColor : .secondary)
                                                }
                                            }
                                            AppleTaskAssignmentLabel(detail: task.assignmentDetail(locale: locale))
                                            if let expert = task.displayedExpertName, !expert.isEmpty {
                                                Text(String(format: NSLocalizedString("inspector.subagent.delegated_from_main", value: "@%@ · Delegated from main session", comment: "Subagent delegated from main session"), expert))
                                                    .font(.caption2).foregroundStyle(.secondary)
                                            }
                                            if let routingPill = task.routingPillText {
                                                Text(routingPill).font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                                    .lineLimit(1).truncationMode(.middle).padding(.horizontal, 6).padding(.vertical, 1.5)
                                                    .background(DesignTokens.rowFillColor, in: Capsule())
                                                    .accessibilityIdentifier("ios-inspector-subagent-routing-" + task.id)
                                            }
                                            if task.awaitingCoordinator {
                                                IOSCoordinatorWaitStatus(showsHint: false)
                                            } else if let step = task.current_step, !step.isEmpty, step != title {
                                                Text(step).font(.caption2).foregroundStyle(.secondary).lineLimit(2)
                                            }
                                            if task.isActive, !task.awaitingCoordinator, let rawProgress = task.progress {
                                                ProgressView(value: min(max(rawProgress, 0), 1)).progressViewStyle(.linear).tint(DesignTokens.actionColor)
                                            }
                                        }
                                        .padding(9).frame(maxWidth: .infinity, alignment: .leading)
                                        .background(DesignTokens.surfaceColor, in: RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous))
                                        .overlay(RoundedRectangle(cornerRadius: DesignTokens.radius_sm, style: .continuous)
                                            .stroke(isFocused ? DesignTokens.actionColor.opacity(0.55) : DesignTokens.borderColor, lineWidth: isFocused ? 1.25 : 0.75))
                                    }.buttonStyle(.plain)
                                }
                            }
                        }
                        .padding(.leading, 12).padding(.top, 6)
                        .overlay(alignment: .leading) { Rectangle().fill(DesignTokens.borderColor).frame(width: 1.5).padding(.leading, 12).padding(.vertical, 4) }
                    }
                }.accessibilityIdentifier("ios-inspector-delegation-tree")
            }.padding(.vertical, 4)
        } header: {
            Text(NSLocalizedString("inspector.focus_and_subagents", value: "Current Focus & Subagent Delegation", comment: "Focus and subagents section header"))
        }
    }

    @MainActor
    private func observeDelegationTree() async {
        if let conversationID, let execution = container.chatManager.executionForConversation(conversationID),
           execution.selectedModelInfo?.isWebBackend == true || execution.remoteSubmissionProviders[conversationID.uuidString] != nil {
            for await event in execution.remoteTaskObservation.$latestEvent.values {
                guard !Task.isCancelled else { return }
                guard let event, event.conversationId == conversationID.uuidString else { delegatedTasks = []; planTodos = []; continue }
                if let items = event.items {
                    delegatedTasks = items.filter { $0.kind == "subagent" }.map {
                        AppleInspectorTaskList.Item(
                            id: $0.id, owner_session_id: event.conversationId, state: $0.status, current_step: $0.summary,
                            kind: $0.kind, title: $0.title, expert_name: $0.role, execution_backend: $0.execution_backend,
                            resolved_model: $0.resolved_model, reasoning_effort: $0.reasoning_effort,
                            waiting_for_coordinator: $0.waiting_for_coordinator, verify_check_number: $0.verify_check_number,
                            assignment: $0.assignment, claimed_by_node_id: $0.claimed_by_node_id, model_source: $0.model_source)
                    }
                    planTodos = items.filter { $0.kind == "todo" }.map { IOSPlanTodoNode(id: $0.id, content: $0.title, status: $0.status) }
                } else if let projection = event.projection {
                    delegatedTasks = projection.orderedTasks.map {
                        AppleInspectorTaskList.Item(
                            id: $0.id, owner_session_id: $0.ownerSessionId, state: $0.state.rawValue, current_step: $0.currentStep,
                            kind: $0.kind.rawValue, title: $0.lineage?.title, execution_backend: $0.executionBackend,
                            resolved_model: $0.resolvedModel, reasoning_effort: $0.reasoningEffort, progress: $0.progress,
                            waiting_for_coordinator: $0.waitingForCoordinator, verify_check_number: $0.verifyCheckNumber,
                            assignment: $0.assignment, claimed_by_node_id: $0.claimedByNodeID, model_source: $0.modelSource)
                    }
                    planTodos = []
                }
            }
            return
        }
        await loadDelegationTree()
        while !Task.isCancelled && delegatedTasks.contains(where: \.isActive) {
            do { try await Task.sleep(for: .seconds(2)) } catch { break }
            guard !Task.isCancelled else { break }
            await loadDelegationTree()
        }
    }

    @MainActor
    private func loadDelegationTree() async {
        guard let conversationID else { delegatedTasks = []; planTodos = []; return }
        let runtime = container.applicationRuntime, convKey = conversationID.uuidString
        let loaded: ([AppleInspectorTaskList.Item], [IOSPlanTodoNode]) = await Task.detached(priority: .userInitiated) {
            guard let response = try? runtime.executeAgentCommand(.object(["type": .string("load_conversation_task_projection_v1"), "conversation_id": .string(convKey)])),
                  case .object(let root) = response, root["conversation_id"]?.stringScalar == convKey else { return ([], []) }
            let tasksOut = root["task_projection"].flatMap { value -> [AppleInspectorTaskList.Item]? in
                guard let data = try? AppleJSONCodec.encoder.encode(value),
                      let projection = try? AppleJSONCodec.decoder.decode(AppleInspectorTaskList.self, from: data) else { return nil }
                return projection.items(for: convKey)
            } ?? []
            var todosOut: [IOSPlanTodoNode] = []
            if case .array(let rawTodos)? = root["todos"] {
                for (idx, item) in rawTodos.enumerated() {
                    guard case .object(let obj) = item else { continue }
                    let content = obj["content"]?.stringScalar ?? obj["title"]?.stringScalar ?? ""
                    if !content.isEmpty {
                        todosOut.append(.init(id: obj["id"]?.stringScalar ?? "todo-\(idx)", content: content, status: obj["status"]?.stringScalar ?? "pending"))
                    }
                }
            }
            return (tasksOut, todosOut)
        }.value
        guard !Task.isCancelled else { return }
        delegatedTasks = loaded.0; planTodos = loaded.1
    }
}

private extension AppleInspectorTaskList.Item {
    var awaitingCoordinator: Bool { isActive && waiting_for_coordinator == true }

    func focusTitle(locale: Locale) -> String {
        for candidate in [displayTitle(locale: locale), lineage?.title, displayedExpertName] {
            if let text = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty { return text }
        }
        return NSLocalizedString("inspector.subagent.default_title", value: "Subagent Task", comment: "Default delegated subagent task title")
    }

    var localizedStateLabel: String {
        switch state.lowercased() {
        case "queued", "pending": NSLocalizedString("chat.task.state.queued", value: "Queued", comment: "Queued task state")
        case "running", "in_progress", "executing": NSLocalizedString("chat.task.state.running", value: "Running", comment: "Running task state")
        case "waiting": NSLocalizedString("chat.task.state.waiting", value: "Waiting", comment: "Waiting task state")
        case "suspended", "interrupted": NSLocalizedString("chat.task.state.suspended", value: "Suspended", comment: "Suspended task state")
        case "completed", "done": NSLocalizedString("chat.task.state.completed", value: "Completed", comment: "Completed task state")
        case "failed", "error": NSLocalizedString("chat.task.state.failed", value: "Failed", comment: "Failed task state")
        case "cancelled", "canceled": NSLocalizedString("chat.task.state.cancelled", value: "Cancelled", comment: "Cancelled task state")
        case "sealed", "stopped": NSLocalizedString("chat.task.state.sealed", value: "Execution ended", comment: "Sealed task state")
        case "retry_waiting": NSLocalizedString("chat.task.state.retry_waiting", value: "Waiting to retry", comment: "Retry waiting task state")
        default: state
        }
    }
}

private struct IOSPlanTodoNode: Identifiable, Sendable { let id, content, status: String }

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

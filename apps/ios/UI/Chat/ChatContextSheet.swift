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

enum IOSContextFileImportPolicy {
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

struct ChatContextSheet: View {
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
    @EnvironmentObject var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss

    let botTurnActive: Bool
    let botContextLoad: (@MainActor @Sendable () async throws -> AppleBotContextResponse)?
    let conversationID: UUID?
    let conversationTitle: String
    let contextUsage: ConversationContextUsage?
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
    let onReadNotes: () throws -> ConversationNotes?
    let onSaveNotes: (_ notes: ConversationNotes, _ base: ConversationNotes, _ owner: UUID?) async throws -> SavedConversationNotes
    let onCompact: () async throws -> String
    let onDiscard: () -> Void
    var initialContextPane: ContextPane = .overview
    var embeddedInNavigationStack: Bool = false

    @State private var showsAccess = false
    @State private var errorMessage: String? = nil
    @State private var noticeMessage: String? = nil
    @State private var isSavingMemoryProfile = false
    @State private var isCompacting = false
    @State private var showContextFileImporter = false
    @State private var contextImportOwner: ContextFileImportOwner?
    @State private var documentImportTask: Task<Void, Never>?
    @State private var selectedContextPane: ContextPane
    @State private var initialDocuments: [UserUploadedContextItem]?
    @State private var initialMemoryText: [String]?
    /// The text the edits began from. Core compares it when they are saved.
    @State private var initialNotes: ConversationNotes
    /// Saving was refused because the text also changed elsewhere. Saving again replaces it.
    @State private var notesConflict = false
    @State private var confirmsDiscard = false
    @State private var showContextDiagnostics = false

    init(
        conversationID: UUID?, conversationTitle: String,
        botTurnActive: Bool = false,
        botContextLoad: (@MainActor @Sendable () async throws -> AppleBotContextResponse)? = nil,
        contextUsage: ConversationContextUsage?,
        knowledgePoints: Binding<String>, conversationWiki: Binding<String>,
        longTermMemory: Binding<String>, userPreferences: Binding<String>,
        mcpServers: Binding<[UserMCPServer]>, uploadedSkills: Binding<[UserUploadedContextItem]>,
        hostUploadedSkills: [UserUploadedContextItem], hostUploadedDocuments: [UserUploadedContextItem],
        hostMCPServers: [UserMCPServer], uploadedDocuments: Binding<[UserUploadedContextItem]>,
        documentsReadable: Bool = true, accessSheet: @escaping () -> AnyView,
        onSaveMemoryProfile: @escaping () async throws -> Void,
        onSaveUploadedDocuments: (([UserUploadedContextItem]) throws -> [UserUploadedContextItem])? = nil,
        onReadNotes: @escaping () throws -> ConversationNotes?,
        onSaveNotes: @escaping (ConversationNotes, ConversationNotes, UUID?) async throws -> SavedConversationNotes,
        onCompact: @escaping () async throws -> String, onDiscard: @escaping () -> Void,
        initialContextPane: ContextPane = .overview, embeddedInNavigationStack: Bool = false
    ) {
        self.conversationID = conversationID; self.conversationTitle = conversationTitle
        self.botTurnActive = botTurnActive
        self.botContextLoad = botContextLoad
        self.contextUsage = contextUsage; _knowledgePoints = knowledgePoints
        _conversationWiki = conversationWiki; _longTermMemory = longTermMemory; _userPreferences = userPreferences
        _mcpServers = mcpServers; _uploadedSkills = uploadedSkills; self.hostUploadedSkills = hostUploadedSkills
        self.hostUploadedDocuments = hostUploadedDocuments; self.hostMCPServers = hostMCPServers
        _uploadedDocuments = uploadedDocuments; self.documentsReadable = documentsReadable; self.accessSheet = accessSheet
        self.onSaveMemoryProfile = onSaveMemoryProfile; self.onSaveUploadedDocuments = onSaveUploadedDocuments
        self.onReadNotes = onReadNotes; self.onSaveNotes = onSaveNotes; self.onCompact = onCompact
        self.onDiscard = onDiscard; self.initialContextPane = initialContextPane
        self.embeddedInNavigationStack = embeddedInNavigationStack
        _selectedContextPane = State(initialValue: initialContextPane)
        _initialDocuments = State(initialValue: uploadedDocuments.wrappedValue)
        _initialMemoryText = State(initialValue: [longTermMemory.wrappedValue, userPreferences.wrappedValue])
        _initialNotes = State(initialValue: ConversationNotes(points: knowledgePoints.wrappedValue, wiki: conversationWiki.wrappedValue))
    }

    private var hasUnsavedChanges: Bool {
        (initialMemoryText.map { $0 != [longTermMemory, userPreferences] } ?? false)
            || initialNotes != notes
            || (initialDocuments.map { $0 != uploadedDocuments } ?? false)
    }

    private var notes: ConversationNotes { ConversationNotes(points: knowledgePoints, wiki: conversationWiki) }

    /// Shows a change from elsewhere. A text that was edited here keeps the edit and its base.
    private func followNotes() {
        guard !isSavingMemoryProfile, let now = try? onReadNotes() else { return }
        if knowledgePoints == initialNotes.points { knowledgePoints = now.points; initialNotes.points = now.points }
        if conversationWiki == initialNotes.wiki { conversationWiki = now.wiki; initialNotes.wiki = now.wiki }
    }

    private func saveNotes() async throws {
        let sent = notes, base = initialNotes
        guard sent != base else { return }
        let saved = try await onSaveNotes(sent, base, conversationID)
        // What was not edited here follows Core. A refused edit stays as it was typed.
        if knowledgePoints == sent.points, !saved.refused || sent.points == base.points { knowledgePoints = saved.notes.points }
        if conversationWiki == sent.wiki, !saved.refused || sent.wiki == base.wiki { conversationWiki = saved.notes.wiki }
        initialNotes = saved.notes
        notesConflict = saved.refused
        if saved.refused { throw IOSApplicationRuntimeError.rejected(String(localized: "chat.context.notes_changed_elsewhere")) }
    }

    @ViewBuilder private var notesChoice: some View {
        if notesConflict {
            HStack(spacing: 20) {
                Button("chat.context.notes_use_mine") { saveChanges(dismissAfterSaving: false) }
                    .accessibilityIdentifier("chat.context.notes.mine")
                Button("chat.context.notes_see_other") {
                    knowledgePoints = initialNotes.points; conversationWiki = initialNotes.wiki
                    notesConflict = false; errorMessage = nil
                }
                .accessibilityIdentifier("chat.context.notes.other")
            }
            .buttonStyle(.borderless).font(.footnote.weight(.medium))
        }
    }

    private func captureCleanBaselines() {
        initialDocuments = uploadedDocuments
        initialMemoryText = [longTermMemory, userPreferences]
        initialNotes = notes; notesConflict = false
    }

    var body: some View {
        Form {
            Group {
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
                if let errorMessage, !errorMessage.isEmpty {
                    Section {
                        Text(errorMessage).font(.footnote).foregroundColor(DesignTokens.dangerColor).accessibilityIdentifier("chat.context.error")
                        notesChoice
                    }
                } else if let noticeMessage, !noticeMessage.isEmpty {
                    Section { Text(noticeMessage).font(.footnote).foregroundColor(.secondary).accessibilityIdentifier("chat.context.notice") }
                }
                switch selectedContextPane {
                case .overview: overviewPaneSections
                case .knowledge: knowledgePaneSections
                case .tools: toolsPaneSections
                }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .navigationTitle(NSLocalizedString("chat.context.title", value: "Context", comment: "Chat context title"))
        .navigationBarTitleDisplayMode(.inline)
        .fileImporter(isPresented: $showContextFileImporter, allowedContentTypes: [.data], allowsMultipleSelection: true) { result in
            guard contextImportOwner?.conversationID == conversationID, contextImportOwner != nil else { return }
            contextImportOwner = nil
            importContextDocuments(result)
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
                    .disabled(isSavingMemoryProfile || isCompacting || !hasUnsavedChanges)
                    .accessibilityIdentifier("chat.context.save")
            }
        }
        .alert(Text("common.discard_changes"), isPresented: $confirmsDiscard) {
            Button("common.discard", role: .destructive) { onDiscard(); dismiss() }.accessibilityIdentifier("chat.context.discard")
            Button("model.setup.keep_editing", role: .cancel) {}.accessibilityIdentifier("chat.context.keep_editing")
        }
        .disabled(isSavingMemoryProfile || isCompacting || documentImportTask != nil)
        .overlay { if documentImportTask != nil { ProgressView() } }
        .interactiveDismissDisabled(isSavingMemoryProfile || isCompacting || hasUnsavedChanges || documentImportTask != nil)
        .onDisappear {
            documentImportTask?.cancel(); documentImportTask = nil
        }
        .onCoreChange([.conversationState]) { followNotes() }
        .onChange(of: conversationID) { _, _ in
            documentImportTask?.cancel(); documentImportTask = nil; contextImportOwner = nil; showContextFileImporter = false
            selectedContextPane = .overview
            captureCleanBaselines(); errorMessage = nil; noticeMessage = nil
        }
    }

    // MARK: - Pane Sections

    @ViewBuilder
    private var overviewPaneSections: some View {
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
                    promptCacheHitRateCard(cachePresentation, limit: contextUsage.estimatedTokenLimit, promptCacheStatus: contextUsage.promptCacheStatus)
                    contextDiagnosticsDisclosure(usage: contextUsage, cache: cachePresentation)
                    compactContextButton
                }.padding(.vertical, 4)
            } else {
                Text(String(localized: "chat.context.usage.empty")).font(.subheadline).foregroundColor(.secondary)
            }
        } header: { Text(String(localized: "chat.context.usage.header")) } footer: { Text(String(localized: "chat.context.compact.footer")) }
    }

    @ViewBuilder
    private var knowledgePaneSections: some View {
        textEditorSection(text: $knowledgePoints, minHeight: 140, header: String(localized: "chat.context.knowledge.header"),
                          footer: String(localized: "chat.context.knowledge.draft_footer"), identifier: "chat-context-knowledge")
        textEditorSection(text: $conversationWiki, minHeight: 170, header: String(localized: "chat.context.wiki.header"),
                          footer: String(localized: "chat.context.wiki.footer"), identifier: "chat-context-wiki")
        textEditorSection(text: $longTermMemory, minHeight: 130, header: String(localized: "chat.context.long_term.header"),
                          footer: String(localized: "chat.context.long_term.footer"))
        textEditorSection(text: $userPreferences, minHeight: 130, header: String(localized: "chat.context.preferences.header"),
                          footer: String(localized: "chat.context.preferences.footer"))
    }

    @ViewBuilder
    private var toolsPaneSections: some View {
        Section {
            if !hostMCPServers.isEmpty { hostMCPServersList(items: hostMCPServers) }
            if !mcpServers.isEmpty { localMCPServersReadOnlyList(items: mcpServers) }
            NavigationLink {
                PersonalCapabilitiesLibraryView(initialKind: .mcp, onLibraryReloaded: { library in
                    // The library commits directly to Core. Reflect it without marking unrelated
                    // memory and document edits as saved.
                    mcpServers = library.mcpServers
                    uploadedSkills = library.uploadedSkills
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
                contextImportOwner = ContextFileImportOwner(conversationID: conversationID); showContextFileImporter = true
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

    // MARK: - Actions

    private func saveChanges(dismissAfterSaving: Bool) {
        isSavingMemoryProfile = true; errorMessage = nil
        Task { @MainActor in
            defer { isSavingMemoryProfile = false }
            var savedAnyPart = false
            do {
                if initialMemoryText != [longTermMemory, userPreferences] {
                    try await onSaveMemoryProfile()
                    initialMemoryText = [longTermMemory, userPreferences]; savedAnyPart = true
                }
                if let onSaveUploadedDocuments, let initialDocuments, initialDocuments != uploadedDocuments {
                    uploadedDocuments = try onSaveUploadedDocuments(uploadedDocuments)
                    self.initialDocuments = uploadedDocuments; savedAnyPart = true
                }
                try await saveNotes()
                if dismissAfterSaving { dismiss() }
            } catch {
                let partialNotice = savedAnyPart
                    ? NSLocalizedString("chat.context.partial_save", value: "Some changes were saved. Your remaining edits are retained; retry Save to finish.", comment: "Partial context save failure") + "\n"
                    : ""
                errorMessage = partialNotice + error.localizedDescription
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

    // MARK: - Reusable Builders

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

    private var compactContextButton: some View {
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
        .disabled(isSavingMemoryProfile || isCompacting).accessibilityIdentifier("chat.context.compact")
    }

    private func contextDiagnosticsDisclosure(usage: ConversationContextUsage, cache: IOSPromptCacheRatePresentation) -> some View {
        DisclosureGroup(isExpanded: $showContextDiagnostics) {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 112), alignment: .leading)], alignment: .leading, spacing: 12) {
                contextMetric(title: String(localized: "chat.context.metric.measurement"),
                              value: String(localized: usage.contextIsEstimated ? "chat.context.metric.estimated_request" : "chat.context.metric.measured_request"))
                if let req = usage.cacheDiagnosticRequestID { contextMetric(title: String(localized: "chat.context.metric.cache_request"), value: req) }
                if let att = usage.cacheDiagnosticAttemptID { contextMetric(title: String(localized: "chat.context.metric.cache_attempt"), value: att) }
                if let status = usage.promptCacheStatus { contextMetric(title: String(localized: "chat.context.metric.prompt_cache"), value: promptCacheStatusLabel(status)) }
                contextMetric(title: String(localized: "chat.context.metric.cache_hit_rate"),
                              value: cache.hitRatePercent.map { ($0 / 100).formatted(.percent.precision(.fractionLength(1))) } ?? String(localized: "chat.context.metric.cache_unknown"))
                if let v = usage.cacheReportedRequests { contextMetric(title: String(localized: "chat.context.metric.cache_reported"), value: v.formatted()) }
                if let v = usage.cacheUnreportedRequests, v > 0 { contextMetric(title: String(localized: "chat.context.metric.cache_unreported"), value: v.formatted()) }
                if let v = usage.cachedInputTokens { contextMetric(title: String(localized: "chat.context.metric.cache_read"), value: ApplePromptUsage.tokens(v, of: usage.estimatedTokenLimit)) }
                if let v = usage.cacheWriteInputTokens { contextMetric(title: String(localized: "chat.context.metric.cache_write"), value: ApplePromptUsage.tokens(v, of: usage.estimatedTokenLimit)) }
            }.padding(.top, 8)
        } label: {
            Text(String(localized: "chat.context.diagnostics.header")).font(.subheadline.weight(.medium))
                .foregroundStyle(DesignTokens.secondaryContentColor).frame(minHeight: 40)
        }
        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true)).accessibilityIdentifier("chat.context.diagnostics")
    }

    private func contextStructureRingCard(usage: ConversationContextUsage) -> some View {
        let prompt = ApplePromptUsage(used: usage.totalTokens, limit: usage.estimatedTokenLimit)
        return VStack(alignment: .leading, spacing: 12) {
            LabeledContent {
                Text(verbatim: prompt.ratio).monospacedDigit()
                    .accessibilityIdentifier("chat.context.tokens")
            } label: {
                Text(String(localized: usage.contextIsEstimated
                    ? "chat.context.metric.estimated_request" : "chat.context.metric.measured_request"))
            }
            .font(.subheadline)
            ApplePromptUsageChart(usage: prompt, breakdown: usage.coreBreakdown)
            if let window = usage.contextWindowTokens, window > 0 {
                LabeledContent("model.parameters.max_context_length", value: window.formatted())
                    .font(.subheadline).monospacedDigit()
                    .accessibilityIdentifier("chat.context.window")
            }
        }
        .padding(.vertical, 4)
    }

    @ViewBuilder
    private func promptCacheHitRateCard(_ cache: IOSPromptCacheRatePresentation, limit: Int, promptCacheStatus: String?) -> some View {
        let tint = cacheTierTint(cache.tier)
        HStack(spacing: 12) {
            Image(systemName: cache.tier == .empty ? "bolt.slash" : "bolt.fill")
                .font(.subheadline.weight(.semibold)).foregroundStyle(tint).frame(width: 32, height: 32)
                .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: DesignTokens.radius_control, style: .continuous))
            VStack(alignment: .leading, spacing: 2) {
                Text(NSLocalizedString("chat.context.cache.card_title", value: "Prompt Cache Hit Rate", comment: "Prompt cache hit rate card title"))
                    .font(.caption.weight(.semibold)).foregroundStyle(.primary)
                if cache.hitRatePercent != nil {
                    if let cached = cache.cachedInputTokens, let total = cache.totalInputTokens {
                        Text(String(format: NSLocalizedString("chat.context.cache.hit_ratio_format", value: "Hit %@ / Input %@", comment: "Prompt cache hit over input tokens"),
                                    ApplePromptUsage.tokens(cached, of: limit), ApplePromptUsage.tokens(total, of: limit)))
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

    private func hostMCPBadge(_ availability: String?) -> String {
        switch availability {
        case "available": String(localized: "mcp.state.available")
        case "authorization_required": String(localized: "mcp.state.sign_in")
        case "unavailable": String(localized: "mcp.state.unavailable")
        default: String(localized: "mcp.state.unknown")
        }
    }

    @ViewBuilder
    private func hostMCPServersList(items: [UserMCPServer]) -> some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 8) {
                Text(String(localized: "chat.context.mcp.host.header")).font(.caption.weight(.semibold)).foregroundColor(.secondary)
                ForEach(items) { server in
                    infoCard {
                        mcpServerHeader(name: server.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? String(localized: "chat.host_mcp.default_name") : server.name,
                                        badge: hostMCPBadge(server.availability),
                                        active: server.availability == "available", endpoint: server.endpoint, description: server.description)
                        if server.availability == "authorization_required" {
                            Text("mcp.sign_in_on_computer").font(.caption).foregroundColor(.secondary)
                        }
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
}

struct GitHubSkillSourceLink: View {
    let reference: String?
    var body: some View {
        if let source = GitHubSkillSource.url(reference) {
            Link(destination: source) {
                Label("GitHub · " + source.pathComponents.dropFirst().prefix(2).joined(separator: "/"), systemImage: "link")
            }
        }
    }
}

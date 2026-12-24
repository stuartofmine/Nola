// SPDX-License-Identifier: Apache-2.0
import SwiftUI
import UniformTypeIdentifiers

struct MacRoomCanonicalMessage: View {
    @Bindable var model: MacWorkspaceModel
    let message: MacChatMessage
    let contextID: String
    let isCurrentOwner: () -> Bool
    let participantName: String
    let senderIdentity: String
    let showsSender: Bool
    let width: CGFloat
    @State private var journalResidency = MacJournalPresentationResidency()
    @AppStorage(AppleExpertAppearance.storageKey) private var appearance = Data()
    @Environment(\.colorScheme) private var scheme
    @ScaledMetric(relativeTo: .caption) private var identityColumnWidth: CGFloat = 48
    var isExpert = true
    var isSearchMatch = false
    private var usesExpertIdentity: Bool { message.role != .user && isExpert }
    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            if usesExpertIdentity {
                AppleExpertIdentityColumn(
                    name: participantName, avatarSize: 32,
                    columnWidth: identityColumnWidth, showsSender: showsSender, topPadding: 3
                )
            }
            let context = contextID
            let streaming = model.isSelectedConversationVisiblyRunning && message.role == .assistant && message.id == model.selectedMessages.last?.id
            VStack(alignment: .leading, spacing: 6) {
                MacMessageSurfaceContent(scope: .init(conversationID: context,
                        messageID: message.canonicalMessageID ?? message.journalReference?.cursor.identity.assistant_message_id ?? "",
                        runID: message.journalReference?.cursor.identity.run_id),
                    context: .init(readChanges: model.readUISurfaceChanges, preview: model.previewUISurface,
                        readRevision: model.readUISurfaceRevision, pendingSubmission: model.pendingUIInteraction,
                        submit: model.submitUIInteraction, permitsFollowupActions: !isExpert,
                        readLocalSource: { try model.isLocalConversationSource(context) }),
                    isCurrent: { isCurrentOwner() && model.selectedConversationID == context }) {
                let resolvedTaskRunID = model.taskParentRunID(for: context, message: message)
                MacMessageView(conversationID: context, message: message,
                    transcriptWidth: MacChatBubbleLayout.transcriptWidth(availableWidth: width - (usesExpertIdentity ? identityColumnWidth + 12 : 0)),
                    isStreaming: streaming, liveActivities: streaming ? model.visibleActivity : [], isSearchMatch: isSearchMatch,
                    onSendTaskGuidance: { taskID, text in
                        guard let runID = resolvedTaskRunID else { return }
                        model.sendTaskGuidance(conversationID: context, parentRunID: runID, taskID: taskID, message: text)
                    },
                    onRequestTaskCancellation: { taskID in
                        guard let runID = resolvedTaskRunID else { return }
                        model.requestTaskCancellation(conversationID: context, parentRunID: runID, taskID: taskID)
                    },
                    canControlTasks: resolvedTaskRunID != nil,
                    showsRoleAvatar: !isExpert,
                    assistantBubbleFill: isExpert ? AppleExpertAppearance.selected(appearance, agentID: senderIdentity).fill(scheme) : nil,
                    journalPresentationOwner: message.journalReference.map { journalResidency.owner(for: $0) })
                }
            }
        }
        .onDisappear { journalResidency.removeAll() }
    }
}

private struct MacRoomOwnerControls: View {
    @Bindable var model: MacWorkspaceModel
    let name: String
    let open: () -> Void
    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.isRunning, let context = model.selectedConversationID {
                Button(String(format: String(localized: "Stop response · %@"), name), role: .destructive) { _ = model.stopComposerRun(conversationID: context) }
            }
            if let request = model.selectedPendingRemotePermission {
                MacHostPermissionCard(request: request,
                    allowOnce: { model.resolvePermission(allow: true, scope: .once, requestID: request.id, expectedRequest: request) },
                    allowConversation: { model.resolvePermission(allow: true, scope: .conversation, requestID: request.id, expectedRequest: request) },
                    allowAlways: { model.resolvePermission(allow: true, scope: .always, requestID: request.id, expectedRequest: request) },
                    deny: { model.resolvePermission(allow: false, requestID: request.id, expectedRequest: request) },
                    isResolving: model.isResolvingPermission,
                    provideInstruction: { try await model.providePermissionInstruction($0, requestID: request.id, expectedRequest: request) },
                    availableHeight: 280)
                    .id(request.presentationIdentity)
            }
            if let request = model.selectedPendingUserInputRequest {
                MacUserInputCard(request: request, submit: { model.resolveUserInput(request: request, answers: $0) },
                    cancel: { model.resolveUserInput(request: request, answers: [], decline: true) },
                    later: { model.deferUserInputWait(request) },
                    errorMessage: model.selectedUserInputSubmissionError)
                    .id(request.id).disabled(model.resolvingUserInputWaitIDs.contains(request.id))
            } else if let error = model.selectedUserInputSubmissionError {
                MacInlineNotice(message: error, kind: .failure, dismiss: { model.dismissUserInputSubmissionError() })
            }
            if model.hasDeferredUserInputWaits {
                Button(String(localized: "Show pending questions")) { model.reopenUserInputWaits() }
            }
            if let presentation = model.currentUnknownEffectRecovery {
                MacUnknownEffectRecoveryView(presentation: presentation,
                    isBusy: model.isResolvingUnknownEffects,
                    submit: { decision in
                        Task { await model.resolveUnknownEffects(decision, presentation: presentation) }
                    }, recoverPending: {
                        Task { await model.recoverUnknownEffectDecision(presentation: presentation) }
                    }).id(presentation.id)
            }
            if model.localRunRecovery != nil {
                if let error = model.localRecoveryError { Text(error).font(.caption).foregroundStyle(MacDesignColor.danger) }
                Button(String(format: String(localized: "Check execution status · %@"), name)) { Task { await model.checkLocalRunRecovery() } }
                    .disabled(!model.canCheckLocalRunRecovery)
                if model.canResumeLocalRun {
                    Button(String(format: String(localized: "Resume response · %@"), name)) { Task { await model.resumeLocalRun() } }
                }
            }
            if model.remoteRunRecovery != nil {
                if let error = model.remoteRecoveryError { Text(error).font(.caption).foregroundStyle(MacDesignColor.danger) }
                Button(String(format: String(localized: "Resume response · %@"), name)) { Task { await model.resumeRemoteRun() } }
                    .disabled(!model.canRecoverRemoteRun)
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityLabel(name)
        .accessibilityIdentifier("room.owner.controls." + (model.selectedConversationID ?? ""))
    }
}


struct MacUnifiedExpertTranscript: View {
    @Bindable var model: MacWorkspaceModel
    @ObservedObject var workspace: MacAgentRoomWorkspace
    let width: CGFloat
    var viewportStore: MacTranscriptViewportStore? = nil
    @State private var scrollController = MacTranscriptScrollController()
    @State private var compactionSourceNotice: String?
    @State private var compactionNavigationID: UUID?

    private var rows: [MacRoomTranscriptRow] {
        MacExpertTranscriptProjector.rows(conversationID: model.selectedConversationID ?? "",
            parentMessages: model.selectedMessages, association: workspace.conversationAssociation,
            receipts: workspace.conversationAssociation.flatMap { workspace.submissions[$0.roomID] } ?? [],
            contexts: workspace.transcriptOwners.mapValues(\.selectedMessages),
            peerExchanges: workspace.peerExchanges)
    }

    private var visibleParentIDs: [String] {
        model.selectedMessages.filter { $0.role == .user }.compactMap(\.canonicalMessageID).sorted()
    }
    var body: some View {
        let transcriptRows = rows
        let conversationID = model.selectedConversationID ?? ""
        VStack(spacing: 0) {
            if let compactionSourceNotice {
                MacInlineNotice(
                    title: String(localized: "Original context", table: "Chat"),
                    message: compactionSourceNotice,
                    kind: .failure,
                    dismiss: { self.compactionSourceNotice = nil }
                )
                .padding(.horizontal, MacDesignTokens.Layout.chatTranscriptHorizontalPadding)
                .padding(.top, MacDesignTokens.Spacing.sm)
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
            ScrollViewReader { proxy in
                ScrollView {
                    transcriptListContent(transcriptRows: transcriptRows)
                }.background(MacDesignColor.canvas)
                    .overlay(alignment: .bottomTrailing) { MacTranscriptFollowControl(controller: scrollController, bottomClearance: 0) }
                    .onChange(of: model.transcriptSearchNavigationToken) { _, _ in
                        handleSearchNavigation(proxy: proxy)
                    }
                    .onReceive(NotificationCenter.default.publisher(for: .macCompactionSourceRequested)) { notification in
                        handleCompactionSource(notification, conversationID: conversationID, proxy: proxy)
                    }
                    .task(id: model.selectedConversationID) {
                        compactionNavigationID = nil
                        compactionSourceNotice = nil
                        scrollController.reset(conversationID: model.selectedConversationID ?? "", viewportStore: viewportStore)
                    }
                    .task(id: [model.selectedConversationID ?? "", workspace.conversationAssociation?.roomID ?? ""] + visibleParentIDs) {
                        guard let owner = model.selectedConversationID else { return }
                        await workspace.refreshResumableExpertMessages(conversationID: owner, messageIDs: visibleParentIDs)
                    }
                    .onDisappear {
                        scrollController.saveViewport()
                        compactionNavigationID = nil
                    }
            }
        }
        .animation(.easeOut(duration: 0.18), value: compactionSourceNotice)
    }

    private func handleSearchNavigation(proxy: ScrollViewProxy) {
        guard let targetID = model.transcriptSearchFocusedMessageID else { return }
        _ = scrollController.beginNavigation()
        Task { @MainActor in
            await Task.yield()
            withAnimation(.easeOut(duration: 0.18)) {
                proxy.scrollTo(targetID, anchor: .center)
            }
        }
    }

    private func handleCompactionSource(
        _ notification: Notification,
        conversationID: String,
        proxy: ScrollViewProxy
    ) {
        guard let request = notification.object as? MacCompactionSourceRequest,
              !request.sourceItemIDs.isEmpty,
              request.matches(conversationID: conversationID, messages: model.selectedMessages) else { return }
        guard compactionNavigationID == nil else { return }
        let requestID = UUID()
        compactionNavigationID = requestID
        let navigationGeneration = scrollController.beginNavigation()
        Task { @MainActor in
            let outcome = await model.locateCompactionSource(request: request)
            guard compactionNavigationID == requestID else { return }
            compactionNavigationID = nil
            guard scrollController.acceptsNavigation(navigationGeneration) else { return }
            switch outcome {
            case .found(let target, _):
                await Task.yield()
                guard scrollController.acceptsNavigation(navigationGeneration) else { return }
                proxy.scrollTo(target, anchor: .center)
            case .end:
                compactionSourceNotice = String(localized: "mac.chat.compaction_source.not_found")
            case .stalled:
                compactionSourceNotice = String(localized: "mac.chat.compaction_source.cursor_stalled")
            case .snapshotChanged:
                compactionSourceNotice = String(localized: "mac.chat.compaction_source.snapshot_changed")
            case .readError:
                compactionSourceNotice = String(localized: "mac.chat.compaction_source.read_failed")
            case .cancelled:
                break
            }
        }
    }

    private func transcriptListContent(transcriptRows: [MacRoomTranscriptRow]) -> some View {
        VStack(alignment: .leading, spacing: 18) {
            historyNavigationControls
            ForEach(Array(transcriptRows.enumerated()), id: \.element.id) { index, row in
                transcriptRowView(index: index, row: row, transcriptRows: transcriptRows)
            }
            roomErrorSection
            resumableExpertSection
            if let error = workspace.expertResumeError {
                Text(error).font(.caption).foregroundStyle(.red)
            }
            Color.clear.frame(height: 1).background { MacTranscriptLatestAnchor(controller: scrollController) }
        }
        .padding(24)
        .frame(maxWidth: 720, alignment: .leading)
        .frame(maxWidth: .infinity, alignment: .center)
        .onGeometryChange(for: CGSize.self) { $0.size } action: { _ in scrollController.contentChanged() }
        .background { MacTranscriptScrollObserver(controller: scrollController).frame(width: 0, height: 0) }
    }

    @ViewBuilder
    private var historyNavigationControls: some View {
        if model.isViewingStoredHistory {
            Button {
                Task { await model.returnToLatestStoredMessages() }
            } label: {
                Label(String(localized: "Go to Latest Message"), systemImage: "arrow.down.circle")
            }
            .buttonStyle(.plain)
            .font(.system(size: 12, weight: .medium))
            .disabled(model.isLoadingHistoryPage)
            .frame(maxWidth: .infinity)
            .accessibilityIdentifier("chat.history.returnToLatest")
        }
        if model.hasEarlierStoredMessages {
            Button {
                Task { await model.loadEarlierStoredMessages() }
            } label: {
                Label(String(localized: "Load earlier messages"), systemImage: "arrow.up.circle")
            }
            .buttonStyle(.plain)
            .font(.system(size: 12, weight: .medium))
            .foregroundStyle(.secondary)
            .padding(.vertical, 6)
            .disabled(model.isLoadingHistoryPage)
            .frame(maxWidth: .infinity)
            .accessibilityIdentifier("chat.history.loadEarlier")
        }
    }

    @ViewBuilder
    private func transcriptRowView(index: Int, row: MacRoomTranscriptRow, transcriptRows: [MacRoomTranscriptRow]) -> some View {
        let message = row.message
        let owner = row.name == nil ? model : workspace.executionService?.owners[row.context]
        if let owner {
            let parentID = model.selectedConversationID
            let isMatch = !model.transcriptSearchText.isEmpty
                && message.text.localizedCaseInsensitiveContains(model.transcriptSearchText)
            MacRoomCanonicalMessage(
                model: owner,
                message: message,
                contextID: row.context,
                isCurrentOwner: {
                    model.selectedConversationID == parentID && owner.selectedConversationID == row.context
                        && (row.name == nil || workspace.executionService?.owners[row.context] === owner)
                },
                participantName: row.name ?? "Nola",
                senderIdentity: row.agentID ?? "nola",
                showsSender: index == 0 || transcriptRows[index - 1].context != row.context || transcriptRows[index - 1].message.role != message.role,
                width: min(720, width),
                isExpert: row.name != nil,
                isSearchMatch: isMatch
            )
            .id(message.id)
            .background { MacTranscriptMessageAnchor(messageID: message.id, controller: scrollController) }
        }
    }

    @ViewBuilder
    private var roomErrorSection: some View {
        if let association = workspace.conversationAssociation {
            if let error = workspace.errors[association.roomID] {
                Text(error).foregroundStyle(.red).textSelection(.enabled)
                    .accessibilityIdentifier("chat.expert-execution-error")
            }
            ForEach(workspace.pending[association.roomID] ?? []) { item in
                if let failure = item.failure {
                    Text(failure).foregroundStyle(.red)
                    Button("Retry expert reply") { workspace.retry(item) }
                }
            }
        }
    }

    @ViewBuilder
    private var resumableExpertSection: some View {
        ForEach(workspace.resumableExpertMessages.keys.sorted(), id: \.self) { messageID in
            if let manifest = workspace.resumableExpertMessages[messageID],
               manifest.input.conversation_id == model.selectedConversationID,
               !workspace.isDeliveringExpertMessage(manifest) {
                AppleResumableExpertMessageCard(
                    previewText: manifest.input.text,
                    errorMessage: nil,
                    isResuming: workspace.resumingExpertMessage != nil,
                    resumeIdentifier: "mac-experts-resume-" + messageID,
                    onResume: { Task { await workspace.resumeCompleteExpertMessage(messageID) } }
                )
            }
        }
    }
}

struct MacExpertPermissionDock: View {
    @ObservedObject var workspace: MacAgentRoomWorkspace
    let conversationID: String?

    static func hasControls(workspace: MacAgentRoomWorkspace?, conversationID: String?) -> Bool {
        guard let workspace,
              let association = workspace.conversationAssociation,
              association.conversationID == conversationID else { return false }
        return association.room.room.participants.contains { participant in
            guard let owner = workspace.executionService?.owners[participant.contextConversationID] else { return false }
            return owner.isRunning
                || owner.selectedPendingRemotePermission != nil
                || owner.selectedPendingUserInputRequest != nil
                || owner.hasDeferredUserInputWaits
                || owner.currentUnknownEffectRecovery != nil
                || owner.localRunRecovery != nil
                || owner.remoteRunRecovery != nil
        }
    }

    var body: some View {
        if let association = workspace.conversationAssociation, association.conversationID == conversationID {
            ForEach(association.room.room.participants) { participant in
                if let owner = workspace.executionService?.owners[participant.contextConversationID] {
                    MacRoomOwnerControls(model: owner, name: participant.displayName, open: {})
                }
            }
        }
    }
}


/// Directory management does not open conversations or change selected peers.
struct MacExpertDirectoryManagementView: View {
    @ObservedObject var workspace: MacAgentRoomWorkspace
    var showsCloseButton: Bool = true
    var onUnsavedChangesChanged: ((Bool) -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme
    @AppStorage(AppleExpertAppearance.storageKey) private var appearanceData = Data()
    @State private var builtinPreview: AppleExpertRoleTemplate?
    @State private var draftBubbleColor: AppleExpertBubbleColor = .blue
    @State private var hasChosenEditor = false
    @State private var selected: MacPersistentAgent?
    @State private var name = ""
    @State private var responsibilities = ""
    @State private var isEnabled = true
    @State private var isSaving = false
    @State private var configuration = AppleExpertConfigurationDraft()
    @State private var supportsExecutors = false
    @State private var executorOptions: [AppleExpertExecutorOption] = []
    @State private var modelOptions: [MacChatModelOption] = []
    @State private var configurationError: String?
    @State private var showsTemplateLibrary = false
    @State private var showsTemplateOverride = false
    @State private var roleTemplates: [AppleExpertRoleTemplate] = []
    @State private var supportsExpertReasoning = false
    @State private var previewRoleID = ""
    @State private var confirmsRoleReplacement = false
    @State private var reasoningEfforts: [String] = []
    @Environment(\.locale) private var locale
    @State private var sidebarQuery = ""
    @State private var hoveredRecentConvID: String?
    @State private var confirmsDelete = false
    @State private var showsDiscardConfirmation = false
    @State private var allowsConfirmedClose = false
    @State private var pendingNavigation: Navigation?
    @State private var copiedPromptRoleID: String?
    @State private var showsAdvancedSettings = false
    @StateObject private var templates = MacPromptLibrary.service

    private enum Navigation { case select(MacPersistentAgent?), preview(AppleExpertRoleTemplate), close }

    private var readableTemplates: [PromptTemplate] { templates.templates.filter(templates.canReadTemplate) }
    private var filteredRoleTemplates: [AppleExpertRoleTemplate] {
        AppleExpertDirectoryFilter.filterRoles(roleTemplates, query: sidebarQuery, locale: locale)
    }
    private var filteredCustomAgents: [MacPersistentAgent] {
        AppleExpertDirectoryFilter.filterAgents(workspace.directory, query: sidebarQuery)
    }
    private var hasUnsavedChanges: Bool {
        guard builtinPreview == nil else { return false }
        return AppleExpertDraftHelpers.isEditorDirty(
            name: name, description: responsibilities, configuration: configuration,
            bubbleColor: draftBubbleColor, savedBubbleColor: savedBubbleColor,
            original: selected, isEnabled: isEnabled
        )
    }

    /// The persisted bubble color for the edited expert; the draft only persists on Save.
    private var savedBubbleColor: AppleExpertBubbleColor {
        selected.map { AppleExpertAppearance.selected(appearanceData, agentID: $0.id) } ?? .blue
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if showsCloseButton {
                HStack {
                    Text(String(localized: "Expert Library", table: "ExpertLibrary")).font(.headline)
                    Spacer()
                    Button("Done") { requestNavigation(.close) }.buttonStyle(MacActionButtonStyle()).keyboardShortcut(.cancelAction)
                        .disabled(isSaving).accessibilityIdentifier("mac-expert-done")
                }
            }
            HSplitView {
                VStack(alignment: .leading, spacing: 10) {
                    Button { requestNavigation(.select(nil)) } label: {
                        Label(String(localized: "Create expert"), systemImage: "plus")
                            .font(.system(size: 13, weight: .semibold))
                            .frame(maxWidth: .infinity)
                    }
                    .buttonStyle(.nolaProminent)
                    .controlSize(.regular)
                    .accessibilityIdentifier("mac-expert-create")
                    AppleExpertDirectorySearchBar(
                        query: $sidebarQuery,
                        placeholder: String(localized: "Search experts", table: "ExpertLibrary"),
                        clearLabel: String(localized: "Clear search")
                    )
                    ScrollView {
                        LazyVStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 6) {
                                Text(String(localized: "Built-in experts", table: "ExpertLibrary"))
                                    .font(.system(size: 11.5, weight: .semibold))
                                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.68) : Color.secondary)
                                Spacer(minLength: 4)
                                Text("\(filteredRoleTemplates.count)")
                                    .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                            }
                            .padding(.horizontal, 8)
                            .padding(.top, 4)
                            .padding(.bottom, 2)
                            ForEach(filteredRoleTemplates) { role in
                                let roleName = role.localizedName(locale: locale)
                                let roleDesc = role.localizedDescription(locale: locale)
                                let isSelected = builtinPreview?.id == role.id
                                let roleTint = AppleExpertBubbleColor.deterministic(for: role.id)
                                Button { requestNavigation(.preview(role)) } label: {
                                    HStack(spacing: 10) {
                                        AppleExpertAvatar(name: roleName, size: 28, tint: roleTint)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(roleName)
                                                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                                                .foregroundStyle(.primary)
                                                .lineLimit(1)
                                            if !roleDesc.isEmpty {
                                                Text(roleDesc)
                                                    .font(.system(size: 11))
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                            }
                                        }
                                        Spacer(minLength: 0)
                                    }
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 6)
                                    .frame(maxWidth: .infinity, minHeight: 42, alignment: .leading)
                                    .background(
                                        isSelected ? MacDesignColor.subtleFill : Color.clear,
                                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                                            .strokeBorder(isSelected ? roleTint.accent(colorScheme).opacity(0.32) : Color.clear, lineWidth: 1)
                                    )
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("mac-expert-builtin-" + role.id)
                            }

                            HStack(spacing: 6) {
                                Text(String(localized: "My experts", table: "ExpertLibrary"))
                                    .font(.system(size: 11.5, weight: .semibold))
                                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.68) : Color.secondary)
                                Spacer(minLength: 4)
                                Text("\(filteredCustomAgents.count)")
                                    .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                            }
                            .padding(.horizontal, 8)
                            .padding(.top, 12)
                            .padding(.bottom, 2)
                            if filteredCustomAgents.isEmpty {
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(workspace.directory.isEmpty
                                         ? String(localized: "No custom experts yet", table: "ExpertLibrary")
                                         : String(localized: "No matching experts", table: "ExpertLibrary"))
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                .padding(.horizontal, 10)
                                .padding(.vertical, 8)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(MacDesignColor.subtleFill.opacity(0.55), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            }
                            ForEach(filteredCustomAgents, id: \.id) { agent in
                                let isSelected = builtinPreview == nil && selected?.id == agent.id
                                let agentTint = AppleExpertAppearance.selected(appearanceData, agentID: agent.id)
                                Button { requestNavigation(.select(agent)) } label: {
                                    HStack(spacing: 10) {
                                        AppleExpertAvatar(name: agent.name, size: 28, tint: agentTint)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(agent.name)
                                                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                                                .foregroundStyle(.primary)
                                                .lineLimit(1)
                                            if !agent.description.isEmpty {
                                                Text(agent.description)
                                                    .font(.system(size: 11))
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                            }
                                        }
                                        Spacer(minLength: 4)
                                        if agent.availability != "active" {
                                            Image(systemName: "pause.circle.fill")
                                                .font(.system(size: 12))
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 6)
                                    .frame(maxWidth: .infinity, minHeight: 42, alignment: .leading)
                                    .background(
                                        isSelected ? MacDesignColor.subtleFill : Color.clear,
                                        in: RoundedRectangle(cornerRadius: 10, style: .continuous)
                                    )
                                    .overlay(
                                        RoundedRectangle(cornerRadius: 10, style: .continuous)
                                            .strokeBorder(isSelected ? agentTint.accent(colorScheme).opacity(0.32) : Color.clear, lineWidth: 1)
                                    )
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("mac-expert-edit-" + agent.id)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    .scrollIndicators(.hidden)
                }
                .padding(.trailing, 8)
                .frame(minWidth: 220, idealWidth: 250, maxWidth: 290, maxHeight: .infinity, alignment: .topLeading)
                .background(MacDesignColor.canvas)
                if let role = builtinPreview {
                    builtinDetail(role)
                } else {
                    VStack(spacing: 0) {
                        Form {
                            Section {
                                expertLiveIdentityBanner
                            }
                            Section(String(localized: "Identity", table: "ExpertLibrary")) {
                                let promptColor = colorScheme == .dark ? Color.white.opacity(0.45) : Color.secondary
                                TextField("Expert name", text: $name, prompt: Text("Expert name").foregroundColor(promptColor))
                                    .accessibilityIdentifier("mac-expert-name")
                                TextField("Responsibilities and strengths", text: $responsibilities, prompt: Text("Responsibilities and strengths").foregroundColor(promptColor), axis: .vertical)
                                    .lineLimit(2...5).accessibilityIdentifier("mac-expert-description")
                            }
                            Section(String(localized: "Role & Prompt", table: "ExpertLibrary")) {
                                roleControls
                                templateControls
                                editablePromptControls
                            }
                            Section {
                                Button {
                                    withAnimation(.easeOut(duration: 0.18)) {
                                        showsAdvancedSettings.toggle()
                                    }
                                } label: {
                                    HStack(spacing: 8) {
                                        Image(systemName: "chevron.right")
                                            .font(.system(size: 11, weight: .semibold))
                                            .foregroundStyle(.secondary)
                                            .rotationEffect(.degrees(showsAdvancedSettings ? 90 : 0))
                                            .frame(width: 14)
                                        Text(MacBotL10n.advancedSettings(locale))
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(.primary)
                                        Spacer()
                                        Text(MacBotL10n.expertAdvancedSummary(locale))
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                    }
                                    .padding(.vertical, 4)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                    .contentShape(Rectangle())
                                }
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("mac-expert-advanced")

                                if showsAdvancedSettings {
                                    AppleExpertExecutorControls(selected: $configuration.executor, catalog: executorOptions,
                                        executorLabel: "Execution Engine", modelLabel: "Model", defaultLabel: "Use default model")
                                    if configuration.executor == nil {
                                        AppleExpertModelPicker(
                                            selectedModelID: $configuration.modelID,
                                            options: modelOptions.map { .init(id: $0.id, displayName: $0.displayName) },
                                            title: "Model",
                                            defaultLabel: "Use application default model",
                                            unavailableLabel: { "Unavailable model: \($0)" },
                                            accessibilityIdentifier: "mac-expert-model",
                                            onModelChange: { refreshReasoningEfforts() }
                                        )
                                        reasoningControls
                                    }
                                    AppleExpertToolsets(selection: $configuration.toolsetIDs) { try MacApplicationPort.shared.listToolsets() }
                                    toolSuiteControls
                                    AppleExpertSubagentToggle(
                                        isOn: $configuration.subagentCallable,
                                        title: String(localized: "Callable as Subagent"),
                                        caption: String(localized: "Allow Nola to automatically delegate tasks to this expert (does not affect manual @ mentions)."),
                                        accessibilityIdentifier: "mac-expert-subagent-callable"
                                    )
                                    .toggleStyle(.macSwitch)
                                    Toggle("Enabled", isOn: $isEnabled)
                                        .toggleStyle(.macSwitch)
                                        .accessibilityIdentifier("mac-expert-enabled")
                                    if selected != nil {
                                        Text("Changes apply to future selections. Existing conversations retain their expert snapshot.")
                                            .font(.caption).foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                        .formStyle(.grouped)
                        .scrollContentBackground(.hidden)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)

                        Divider()
                        VStack(alignment: .leading, spacing: 8) {
                            if let error = workspace.directoryError {
                                Text(error).font(.callout).foregroundStyle(.red).textSelection(.enabled)
                            }
                            if let configurationError {
                                Text(configurationError).font(.callout).foregroundStyle(.red).textSelection(.enabled)
                            }
                            HStack(spacing: 10) {
                                if selected != nil {
                                    Button(String(localized: "Delete", table: "ExpertLibrary"), role: .destructive) {
                                        confirmsDelete = true
                                    }
                                    .buttonStyle(MacActionButtonStyle())
                                    .disabled(isSaving)
                                    .accessibilityIdentifier("mac-expert-delete")
                                }
                                Spacer()
                                if hasUnsavedChanges && !isSaving {
                                    HStack(spacing: 5) {
                                        Circle()
                                            .fill(Color.orange)
                                            .frame(width: 6, height: 6)
                                        Text(String(localized: "Unsaved changes", table: "ExpertLibrary"))
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                    }
                                }
                                if isSaving { ProgressView().controlSize(.small) }
                                Button(selected == nil ? String(localized: "Create expert") : String(localized: "Save")) {
                                    saveExpert()
                                }
                                .buttonStyle(.nolaProminent)
                                .disabled(isSaving || name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                .accessibilityIdentifier("mac-expert-save")
                            }
                        }
                        .padding(.horizontal, 20)
                        .padding(.vertical, 12)
                        .background(MacDesignColor.chrome.opacity(0.65))
                    }
                    .frame(minWidth: 320, maxHeight: .infinity)
                }
            }.disabled(isSaving)
        }
        .confirmationDialog(
            String(localized: "Delete this custom expert?", table: "ExpertLibrary"),
            isPresented: $confirmsDelete,
            titleVisibility: .visible
        ) {
            Button(String(localized: "Delete", table: "ExpertLibrary"), role: .destructive) {
                guard let original = selected else { return }
                isSaving = true
                Task {
                    await workspace.updateAgent(
                        original,
                        name: original.name,
                        description: original.description,
                        isEnabled: false,
                        defaults: original.defaults
                    )
                    isSaving = false
                    if workspace.directoryError == nil {
                        selected = nil
                        builtinPreview = roleTemplates.first
                    }
                }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(String(localized: "This disables the expert for future conversations. Existing conversations keep their saved history.", table: "ExpertLibrary"))
        }
        .padding(16)
        .background(MacPageBackground())
        .frame(
            minWidth: showsCloseButton ? 760 : 0,
            idealWidth: showsCloseButton ? 860 : nil,
            maxWidth: showsCloseButton ? nil : .infinity,
            minHeight: showsCloseButton ? 560 : 0,
            idealHeight: showsCloseButton ? 640 : nil,
            maxHeight: showsCloseButton ? nil : .infinity
        )
            .interactiveDismissDisabled(showsCloseButton && (isSaving || hasUnsavedChanges))
            .onChange(of: hasUnsavedChanges, initial: true) { _, dirty in
                onUnsavedChangesChanged?(dirty)
            }
            .background {
                if showsCloseButton {
                    MacEditorWindowCloseGuard(
                        shouldPreventClose: { (isSaving || hasUnsavedChanges) && !allowsConfirmedClose },
                        onCloseAttempt: { requestNavigation(.close) }
                    )
                }
            }
            .confirmationDialog(String(localized: "Discard unsaved changes?"), isPresented: $showsDiscardConfirmation) {
                Button(String(localized: "Discard Changes"), role: .destructive) {
                    let action = pendingNavigation; pendingNavigation = nil
                    if let action { performNavigation(action) }
                }.accessibilityIdentifier("mac-expert-discard")
                Button(String(localized: "Keep Editing"), role: .cancel) { pendingNavigation = nil }
                    .accessibilityIdentifier("mac-expert-keep-editing")
            }
            .confirmationDialog(String(localized: "Replace prompt template?"), isPresented: $confirmsRoleReplacement) {
                Button("Apply role template") { applyPreviewRole() }
                Button("Keep current template", role: .cancel) {}
            } message: {
                Text("The expert will use this role instead. Your custom prompt template is kept in the library.")
            }
            .task {
                await workspace.refreshExpertDirectory()
                refreshModelOptions()
                let service = workspace.service
                do {
                    let catalog = try await Task.detached { try service.roleTemplates() }.value
                    roleTemplates = catalog.templates
                    if !hasChosenEditor && builtinPreview == nil { builtinPreview = catalog.templates.first }
                    if roleTemplates.contains(where: { $0.id == configuration.templateID }) { previewRoleID = configuration.templateID }
                    supportsExecutors = catalog.features.externalExpertExecutors
                    supportsExpertReasoning = catalog.features.reasoningEffort && catalog.features.explicitGenerationReasoning
                }
                catch { configurationError = error.localizedDescription }
            }
            .task(id: supportsExecutors) {
                guard supportsExecutors else { executorOptions = []; return }
                let store = MacExecutionBackendCatalogStore.shared
                let initial = store.backends.filter { $0.id != "nola" }
                if !initial.isEmpty {
                    executorOptions = initial.map { item in
                        .init(id: item.id, name: item.displayName, available: item.isAvailable,
                            models: item.models.map { .init(id: $0.id, display_name: $0.displayName, provider_id: $0.providerID) })
                    }
                }
                let refreshed = await store.refresh(forceRefresh: false, withUsage: false)
                executorOptions = refreshed.filter { $0.id != "nola" }.map { item in
                    .init(id: item.id, name: item.displayName, available: item.isAvailable,
                        models: item.models.map { .init(id: $0.id, display_name: $0.displayName, provider_id: $0.providerID) })
                }
                if let error = store.lastError, executorOptions.isEmpty {
                    configurationError = error
                }
            }
            .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in refreshModelOptions() }
            .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in
                if configuration.modelID.isEmpty { refreshReasoningEfforts() }
            }
    }

    private var expertLiveIdentityBanner: some View {
        AppleExpertLiveIdentityBanner(
            name: name,
            descriptionText: responsibilities,
            fallbackTitle: String(localized: "New expert"),
            fallbackDescription: String(localized: "Responsibilities and strengths"),
            bubbleColor: $draftBubbleColor,
            showsColorPicker: true,
            colorPickerTitle: String(localized: "Bubble & avatar accent", table: "ExpertLibrary"),
            showsCardChrome: false
        )
    }

    private func builtinDetail(_ role: AppleExpertRoleTemplate) -> some View {
        let roleName = role.localizedName(locale: locale)
        let roleTint = AppleExpertBubbleColor.deterministic(for: role.id)
        return ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                HStack(alignment: .top, spacing: 14) {
                    AppleExpertAvatar(name: roleName, size: 48, tint: roleTint)
                    VStack(alignment: .leading, spacing: 6) {
                        Text(roleName).font(.title2.weight(.semibold))
                        Text(role.localizedDescription(locale: locale))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        HStack(spacing: 6) {
                            if !role.toolPack.tools.isEmpty {
                                Label("\(role.toolPack.tools.count) tools", systemImage: "wrench.and.screwdriver")
                                    .font(.system(size: 11, weight: .medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                            }
                            if !role.skills.isEmpty {
                                Label("\(role.skills.count) skills", systemImage: "sparkles")
                                    .font(.system(size: 11, weight: .medium))
                                    .foregroundStyle(.secondary)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 3)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                            }
                        }
                        .padding(.top, 2)
                    }
                    Spacer(minLength: 8)
                    Button(String(localized: "Customize a copy", table: "ExpertLibrary")) {
                        edit(nil)
                        draftBubbleColor = roleTint
                        previewRoleID = role.id
                        applyPreviewRole()
                    }
                    .buttonStyle(.nolaProminent)
                    .accessibilityIdentifier("mac-expert-customize-builtin")
                }
                .padding(16)
                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))

                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Text(String(localized: "Prompt", table: "ExpertLibrary"))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(role.prompt, forType: .string)
                            copiedPromptRoleID = role.id
                            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                                if copiedPromptRoleID == role.id { copiedPromptRoleID = nil }
                            }
                        } label: {
                            Label(
                                copiedPromptRoleID == role.id ? String(localized: "Copied") : String(localized: "Copy"),
                                systemImage: copiedPromptRoleID == role.id ? "checkmark" : "doc.on.doc"
                            )
                            .font(.caption.weight(.medium))
                        }
                        .buttonStyle(.plain)
                        .foregroundStyle(copiedPromptRoleID == role.id ? Color.green : .secondary)
                    }
                    Text(role.prompt)
                        .font(.system(size: 13))
                        .lineSpacing(4)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(16)
                        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
                }

                if !role.toolPack.tools.isEmpty {
                    VStack(alignment: .leading, spacing: 8) {
                        Text("Tools")
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.secondary)
                        AppleExpertRoleToolsGrid(tools: role.toolPack.tools) {
                            MacToolPresentationPolicy.displayTitle(for: $0)
                        }
                    }
                }

                ForEach(role.skills) { skill in
                    VStack(alignment: .leading, spacing: 6) {
                        Text(skill.localizedName(locale: locale))
                            .font(.subheadline.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Text(skill.instructions)
                            .font(.callout)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(16)
                            .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                            .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
                    }
                }
            }.frame(maxWidth: .infinity, alignment: .leading).padding(20)
        }.frame(minWidth: 320).accessibilityIdentifier("mac-expert-builtin-preview")
    }

    @ViewBuilder private var templateControls: some View {
        EmptyView()
    }

    @ViewBuilder private var reasoningControls: some View {
        AppleExpertReasoningPicker(
            reasoningEffort: $configuration.reasoningEffort,
            efforts: reasoningEfforts,
            supportsExpertReasoning: supportsExpertReasoning,
            title: String(localized: "reasoning.effort.title", table: "Reasoning"),
            automaticLabel: String(localized: "reasoning.effort.automatic", table: "Reasoning"),
            effortLabel: { String(localized: String.LocalizationValue("reasoning.effort." + $0), table: "Reasoning") },
            unavailableLabel: { "\(String(localized: "Unavailable")) · \($0)" },
            emptyCaption: String(localized: "This model has no declared reasoning levels. Automatic inherits its configuration."),
            accessibilityIdentifier: "mac-expert-reasoning-effort"
        )
    }

    @ViewBuilder private var roleControls: some View {
        Picker("Role template", selection: $previewRoleID) {
            Text("Choose a role").tag("")
            ForEach(roleTemplates) { role in Text(role.localizedName(locale: locale)).tag(role.id) }
        }.accessibilityIdentifier("mac-expert-role")
        if let role = roleTemplates.first(where: { $0.id == previewRoleID }) {
            Text(role.localizedDescription(locale: locale)).font(.caption).foregroundStyle(.secondary)
            DisclosureGroup("Prompt") {
                Text(role.prompt).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
            }.disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-expert-role-prompt", isPlain: true))
            DisclosureGroup("Tools") {
                AppleExpertRoleToolsGrid(tools: role.toolPack.tools) {
                    MacToolPresentationPolicy.displayTitle(for: $0)
                }
                Text("Role tools guide the workflow; they do not grant permissions.")
                    .font(.caption).foregroundStyle(.secondary)
            }.disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-expert-role-tools", isPlain: true))
            ForEach(role.skills) { skill in
                DisclosureGroup(skill.localizedName(locale: locale)) {
                    Text(skill.instructions).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                }.disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-expert-role-skill-" + skill.id, isPlain: true))
            }
            Button("Apply role template") {
                if !configuration.templateID.isEmpty, configuration.templateID != role.id { confirmsRoleReplacement = true }
                else { applyPreviewRole() }
            }.buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac-expert-apply-role")
                .disabled(configuration.templateID == role.id)
        }
    }

    @ViewBuilder private var editablePromptControls: some View {
        let rolePrompt = roleTemplates.first(where: { $0.id == previewRoleID })?.prompt
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(String(localized: "System prompt (editable)"))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Spacer()
                if let rolePrompt, configuration.systemPrompt != rolePrompt {
                    Button(String(localized: "Reset from role")) {
                        configuration.systemPrompt = rolePrompt
                    }
                    .font(.caption.weight(.medium))
                    .buttonStyle(.plain)
                    .foregroundStyle(Color.accentColor)
                }
            }
            MacInspectorDocumentEditor(
                text: $configuration.systemPrompt,
                placeholder: String(localized: "Define this expert's persona, workflow, and boundaries...", table: "ExpertLibrary"),
                minHeight: 150
            )
            .accessibilityIdentifier("mac-expert-prompt")
        }
    }

    @ViewBuilder private var toolSuiteControls: some View {
        AppleExpertToolSuitePicker(
            allowedTools: $configuration.allowedTools,
            roleTools: roleTemplates.first(where: { $0.id == previewRoleID })?.toolPack.tools ?? [],
            allDefaultSummary: String(localized: "Using all default tools"),
            selectedSummary: { String(format: String(localized: "%lld tool(s) selected"), $0) },
            resetAllLabel: String(localized: "Use all defaults"),
            loadRoleToolsLabel: String(localized: "Load role tools"),
            hintText: String(localized: "Leave unselected to inherit all tools. Selecting tools scopes this expert's tool suite when invoked as a subagent."),
            displayTitle: { MacToolPresentationPolicy.displayTitle(for: $0.id) },
            identifierPrefix: "mac-expert-tool-"
        )
    }

    private func applyPreviewRole() {
        guard let role = roleTemplates.first(where: { $0.id == previewRoleID }) else { return }
        AppleExpertDraftHelpers.applyRole(role, locale: locale, configuration: &configuration, name: &name, description: &responsibilities)
        showsTemplateOverride = false
    }

    private func refreshReasoningEfforts() {
        do { reasoningEfforts = try workspace.agentReasoningEfforts?(configuration.modelID) ?? [] }
        catch { reasoningEfforts = []; configurationError = error.localizedDescription }
    }

    private func edit(_ agent: MacPersistentAgent?) {
        hasChosenEditor = true
        builtinPreview = nil
        selected = agent; name = agent?.name ?? ""; responsibilities = agent?.description ?? ""
        draftBubbleColor = agent.map { AppleExpertAppearance.selected(appearanceData, agentID: $0.id) } ?? .blue
        showsTemplateOverride = false
        isEnabled = agent?.availability == "active" || agent == nil
        do {
            configuration = try AppleExpertConfigurationDraft(defaults: agent?.defaults ?? .object([:]))
            previewRoleID = roleTemplates.contains(where: { $0.id == configuration.templateID }) ? configuration.templateID : ""
            refreshReasoningEfforts()
            configurationError = nil
        } catch { configurationError = error.localizedDescription }
    }

    private func requestNavigation(_ action: Navigation) {
        guard !isSaving else { return }
        if hasUnsavedChanges { pendingNavigation = action; showsDiscardConfirmation = true }
        else { performNavigation(action) }
    }

    private func performNavigation(_ action: Navigation) {
        switch action {
        case .close: allowsConfirmedClose = true; dismiss()
        case .select(let agent): edit(agent)
        case .preview(let role): builtinPreview = role
        }
    }

    private func saveExpert() {
        isSaving = true
        let original = selected
        let editedName = name.trimmingCharacters(in: .whitespacesAndNewlines)
        let description = responsibilities.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            let defaults: MacCanonicalJSONValue
            do {
                let initial = original?.defaults ?? .object([:])
                let currentOptions = try workspace.agentModelOptions?() ?? []
                defaults = try AppleExpertEditorValidator.validateAndApply(
                    configuration: configuration,
                    originalDefaults: initial,
                    availableModelIDs: Set(currentOptions.map(\.id)),
                    supportsExpertReasoning: supportsExpertReasoning,
                    supportedReasoningEfforts: { try workspace.agentReasoningEfforts?(configuration.modelID) ?? [] },
                    isReadableTemplate: { id in
                        readableTemplates.contains(where: { $0.id.uuidString == id })
                            || roleTemplates.contains(where: { $0.id == id })
                    },
                    unavailableModelMessage: String(localized: "Choose an available expert model."),
                    unavailableTemplateMessage: String(localized: "Choose a readable prompt template."),
                    unsupportedReasoningMessage: String(localized: "This Host does not support expert reasoning levels."),
                    unavailableReasoningMessage: String(localized: "Choose an available expert reasoning level.")
                )
                configurationError = nil
            } catch {
                configurationError = error.localizedDescription
                isSaving = false
                return
            }
            let savedID: String?
            if let original {
                savedID = original.id
                await workspace.updateAgent(original, name: editedName, description: description, isEnabled: isEnabled, defaults: defaults)
            } else {
                savedID = await workspace.createAgent(name: editedName, description: description, defaults: defaults)
                // A new expert honors the Enabled toggle: createAgent always yields an active agent.
                if !isEnabled, let savedID, workspace.directoryError == nil,
                   let created = workspace.directory.first(where: { $0.id == savedID }) {
                    await workspace.updateAgent(created, name: editedName, description: description, isEnabled: false)
                }
            }
            isSaving = false
            if workspace.directoryError == nil {
                if let savedID,
                   let updated = AppleExpertAppearance.saving(draftBubbleColor, agentID: savedID, in: appearanceData) {
                    appearanceData = updated
                }
                edit(workspace.directory.first { $0.id == savedID })
            }
        }
    }

    private func refreshModelOptions() {
        do { modelOptions = try workspace.agentModelOptions?() ?? []; refreshReasoningEfforts(); configurationError = nil }
        catch { configurationError = error.localizedDescription }
    }
}

private enum MacBotL10n {
    private static func pick(_ locale: Locale, zhHans: String, zhHant: String, en: String, ja: String, ko: String, de: String, es: String, fr: String, ru: String) -> String {
        let id = locale.identifier.lowercased()
        if id.hasPrefix("zh-hant") || id.hasPrefix("zh_hant") || id.hasPrefix("zh-tw") || id.hasPrefix("zh-hk") || id.hasPrefix("zh-mo") { return zhHant }
        if id.hasPrefix("zh") { return zhHans }
        if id.hasPrefix("ja") { return ja }
        if id.hasPrefix("ko") { return ko }
        if id.hasPrefix("de") { return de }
        if id.hasPrefix("es") { return es }
        if id.hasPrefix("fr") { return fr }
        if id.hasPrefix("ru") { return ru }
        return en
    }

    static func newBot(_ l: Locale) -> String { pick(l, zhHans: "新建 Bot", zhHant: "新增 Bot", en: "New Bot", ja: "新しい Bot", ko: "새 Bot", de: "Neuer Bot", es: "Nuevo Bot", fr: "Nouveau Bot", ru: "Новый Bot") }
    static func newLongLivedBot(_ l: Locale) -> String { pick(l, zhHans: "新建长期 Bot", zhHant: "新增長期 Bot", en: "New Long-lived Bot", ja: "長期 Bot を作成", ko: "장기 Bot 만들기", de: "Neuer langlebiger Bot", es: "Nuevo Bot persistente", fr: "Nouveau Bot persistant", ru: "Новый постоянный Bot") }
    static func searchBots(_ l: Locale) -> String { pick(l, zhHans: "搜索 Bot", zhHant: "搜尋 Bot", en: "Search Bots", ja: "Bot を検索", ko: "Bot 검색", de: "Bots suchen", es: "Buscar Bots", fr: "Rechercher des Bots", ru: "Поиск Bot") }
    static func mobileFilter(_ l: Locale) -> String { pick(l, zhHans: "移动端", zhHant: "行動端", en: "Mobile", ja: "モバイル", ko: "모바일", de: "Mobil", es: "Móvil", fr: "Mobile", ru: "Мобильный") }
    static func emptyNoBots(_ l: Locale) -> String { pick(l, zhHans: "还没有长期 Bot。每个 Bot 拥有独立工作区，维护专属的 soul.md、agents.md 与 memory.md。", zhHant: "尚無長期 Bot。每個 Bot 擁有獨立工作區，維護專屬的 soul.md、agents.md 與 memory.md。", en: "No long-lived Bots yet. Each Bot has its own workspace with soul.md, agents.md, and memory.md.", ja: "長期 Bot はまだありません。各 Bot は専用のワークスペースに soul.md / agents.md / memory.md を持ちます。", ko: "아직 장기 Bot이 없습니다. 각 Bot은 전용 워크스페이스에 soul.md, agents.md, memory.md를 유지합니다.", de: "Noch keine Bots. Jeder Bot besitzt einen eigenen Arbeitsbereich mit soul.md, agents.md und memory.md.", es: "Aún no hay Bots. Cada Bot tiene su propio espacio con soul.md, agents.md y memory.md.", fr: "Aucun Bot pour l'instant. Chaque Bot dispose de son espace dédié avec soul.md, agents.md et memory.md.", ru: "Пока нет Bot. У каждого Bot есть отдельная рабочая область с soul.md, agents.md и memory.md.") }
    static func emptyFiltered(_ l: Locale) -> String { pick(l, zhHans: "当前筛选条件下没有匹配的 Bot。", zhHant: "目前篩選條件下沒有符合的 Bot。", en: "No Bots match the current filter.", ja: "条件に一致する Bot がありません。", ko: "현재 필터와 일치하는 Bot이 없습니다.", de: "Keine Bots entsprechen dem Filter.", es: "Ningún Bot coincide con el filtro.", fr: "Aucun Bot ne correspond au filtre.", ru: "Нет Bot, подходящих под фильтр.") }
    static func selectPrompt(_ l: Locale) -> String { pick(l, zhHans: "选择一个长期 Bot，或点击左侧「新建 Bot」创建。", zhHant: "選擇一個長期 Bot，或點擊左側「新增 Bot」建立。", en: "Select a long-lived Bot or click New Bot to create one.", ja: "長期 Bot を選択するか、新しい Bot を作成してください。", ko: "장기 Bot을 선택하거나 새 Bot을 만드세요.", de: "Wähle einen Bot aus oder erstelle einen neuen.", es: "Selecciona un Bot o crea uno nuevo.", fr: "Sélectionnez un Bot ou créez-en un nouveau.", ru: "Выберите Bot или создайте новый.") }
    static func overview(_ l: Locale) -> String { pick(l, zhHans: "概览", zhHant: "概覽", en: "Overview", ja: "概要", ko: "개요", de: "Übersicht", es: "Resumen", fr: "Aperçu", ru: "Обзор") }
    static func mobileEnabled(_ l: Locale) -> String { pick(l, zhHans: "移动端可访问", zhHant: "行動端可存取", en: "Mobile Enabled", ja: "モバイル利用可", ko: "모바일 허용", de: "Mobil freigegeben", es: "Móvil habilitado", fr: "Mobile autorisé", ru: "Доступен с мобильного") }
    static func hostOnly(_ l: Locale) -> String { pick(l, zhHans: "仅宿主机", zhHant: "僅宿主機", en: "Host Only", ja: "ホストのみ", ko: "호스트 전용", de: "Nur Host", es: "Solo host", fr: "Hôte uniquement", ru: "Только хост") }
    static func chatsCount(_ l: Locale, _ n: Int) -> String { pick(l, zhHans: "\(n) 个会话", zhHant: "\(n) 個對話", en: "\(n) chats", ja: "\(n) 件の会話", ko: "대화 \(n)개", de: "\(n) Chats", es: "\(n) chats", fr: "\(n) discussions", ru: "Чатов: \(n)") }
    static func startChat(_ l: Locale) -> String { pick(l, zhHans: "开始对话", zhHant: "開始對話", en: "Start Chat", ja: "会話を開始", ko: "대화 시작", de: "Chat starten", es: "Iniciar chat", fr: "Démarrer", ru: "Начать чат") }
    static func identity(_ l: Locale) -> String { pick(l, zhHans: "基础身份", zhHant: "基礎身分", en: "Identity", ja: "基本情報", ko: "기본 정보", de: "Identität", es: "Identidad", fr: "Identité", ru: "Основное") }
    static func botName(_ l: Locale) -> String { pick(l, zhHans: "Bot 名称", zhHant: "Bot 名稱", en: "Bot name", ja: "Bot 名", ko: "Bot 이름", de: "Bot-Name", es: "Nombre del Bot", fr: "Nom du Bot", ru: "Имя Bot") }
    static func botNamePlaceholder(_ l: Locale) -> String { pick(l, zhHans: "例如：研发搭档 / 个人助理", zhHant: "例如：研發搭檔 / 個人助理", en: "e.g. Research Partner", ja: "例：開発パートナー", ko: "예: 개발 파트너", de: "z. B. Forschungspartner", es: "ej. Asistente personal", fr: "ex. Partenaire de recherche", ru: "напр., Рабочий ассистент") }
    static func botRole(_ l: Locale) -> String { pick(l, zhHans: "长期职责与定位", zhHant: "長期職責與定位", en: "Long-term role & purpose", ja: "役割と目的", ko: "장기 역할 및 목적", de: "Rolle & Aufgabe", es: "Rol y propósito", fr: "Rôle et objectif", ru: "Роль и назначение") }
    static func accentColor(_ l: Locale) -> String { pick(l, zhHans: "头像与主题色", zhHant: "頭像與主題色", en: "Avatar & Accent Color", ja: "アバターとアクセントカラー", ko: "아바타 및 강조 색상", de: "Avatar & Akzentfarbe", es: "Avatar y color", fr: "Avatar et couleur", ru: "Аватар и цвет") }
    static func uploadAvatar(_ l: Locale) -> String { pick(l, zhHans: "上传头像", zhHant: "上傳頭像", en: "Upload Avatar", ja: "アバターをアップロード", ko: "아바타 업로드", de: "Avatar hochladen", es: "Subir avatar", fr: "Importer un avatar", ru: "Загрузить аватар") }
    static func changeAvatar(_ l: Locale) -> String { pick(l, zhHans: "更换头像", zhHant: "更換頭像", en: "Change", ja: "変更", ko: "변경", de: "Ändern", es: "Cambiar", fr: "Modifier", ru: "Изменить") }
    static func clearAvatar(_ l: Locale) -> String { pick(l, zhHans: "移除", zhHant: "移除", en: "Remove", ja: "削除", ko: "제거", de: "Entfernen", es: "Quitar", fr: "Supprimer", ru: "Удалить") }
    static func hostMobileAccess(_ l: Locale) -> String { pick(l, zhHans: "宿主机移动端访问权限", zhHant: "宿主機行動端存取權限", en: "Host & Mobile Access", ja: "ホスト・モバイルアクセス", ko: "호스트 및 모바일 접근", de: "Host- & Mobilzugriff", es: "Acceso móvil", fr: "Accès mobile", ru: "Доступ с мобильных") }
    static func allowMobileToggle(_ l: Locale) -> String { pick(l, zhHans: "允许配对的移动端（iOS / Android）访问此 Bot", zhHant: "允許配對的行動端（iOS / Android）存取此 Bot", en: "Allow paired mobile clients (iOS / Android) to access this Bot", ja: "ペアリング済みのモバイル（iOS / Android）からのアクセスを許可", ko: "페어링된 모바일(iOS / Android)에서 이 Bot 접근 허용", de: "Gekoppelten Mobilgeräten (iOS / Android) Zugriff erlauben", es: "Permitir acceso desde clientes móviles (iOS / Android)", fr: "Autoriser l'accès depuis les appareils mobiles (iOS / Android)", ru: "Разрешить доступ с мобильных устройств (iOS / Android)") }
    static func allowMobileHint(_ l: Locale) -> String { pick(l, zhHans: "关闭时仅限本机宿主机使用，移动端无法查看或调用此 Bot。", zhHant: "關閉時僅限本機宿主機使用，行動端無法查看或呼叫此 Bot。", en: "When off, this Bot stays host-only and cannot be listed or invoked by paired mobile devices.", ja: "オフにするとホスト専用となり、モバイルからは表示・利用できません。", ko: "끄면 호스트 전용으로 유지되며 모바일에서 표시되거나 호출되지 않습니다.", de: "Deaktiviert bleibt dieser Bot nur auf dem Host verfügbar.", es: "Si está desactivado, solo estará disponible en este host.", fr: "Désactivé, ce Bot reste réservé à cet hôte.", ru: "Если выключено, Bot доступен только на этом хосте.") }
    static func advancedSettings(_ l: Locale) -> String { pick(l, zhHans: "高级设置", zhHant: "進階設定", en: "Advanced Settings", ja: "詳細設定", ko: "고급 설정", de: "Erweiterte Einstellungen", es: "Configuración avanzada", fr: "Paramètres avancés", ru: "Расширенные настройки") }
    static func botAdvancedSummary(_ l: Locale) -> String { pick(l, zhHans: "引擎 · 模型 · 推理 · 权限 · 工作区 · 标签", zhHant: "引擎 · 模型 · 推理 · 權限 · 工作區 · 標籤", en: "Engine · Model · Reasoning · Permissions · Workspace · Tags", ja: "エンジン・モデル・推論・権限・作業領域・タグ", ko: "엔진 · 모델 · 추론 · 권한 · 워크스페이스 · 태그", de: "Engine · Modell · Reasoning · Rechte · Workspace · Tags", es: "Motor · Modelo · Razonamiento · Permisos · Espacio · Etiquetas", fr: "Moteur · Modèle · Raisonnement · Droits · Espace · Tags", ru: "Движок · Модель · Рассуждение · Права · Папка · Теги") }
    static func expertAdvancedSummary(_ l: Locale) -> String { pick(l, zhHans: "引擎 · 模型 · 工具 · 子代理", zhHant: "引擎 · 模型 · 工具 · 子代理", en: "Engine · Model · Tools · Subagent", ja: "エンジン・モデル・ツール・サブエージェント", ko: "엔진 · 모델 · 도구 · 서브에이전트", de: "Engine · Modell · Tools · Subagent", es: "Motor · Modelo · Herramientas · Subagente", fr: "Moteur · Modèle · Outils · Sous-agent", ru: "Движок · Модель · Инструменты · Субагент") }
    static func tagsLabel(_ l: Locale) -> String { pick(l, zhHans: "标签", zhHant: "標籤", en: "Tags", ja: "タグ", ko: "태그", de: "Tags", es: "Etiquetas", fr: "Tags", ru: "Теги") }
    static func addTagPlaceholder(_ l: Locale) -> String { pick(l, zhHans: "输入标签后按回车", zhHant: "輸入標籤後按 Enter", en: "Add tag (press Enter)", ja: "タグを入力して Enter", ko: "태그 입력 후 Enter", de: "Tag eingeben (Enter)", es: "Añadir etiqueta (Enter)", fr: "Ajouter un tag (Entrée)", ru: "Введите тег и нажмите Enter") }
    static func add(_ l: Locale) -> String { pick(l, zhHans: "添加", zhHant: "新增", en: "Add", ja: "追加", ko: "추가", de: "Hinzufügen", es: "Añadir", fr: "Ajouter", ru: "Добавить") }
    static func workspacePath(_ l: Locale) -> String { pick(l, zhHans: "独有工作区路径（留空自动创建）", zhHant: "獨有工作區路徑（留空自動建立）", en: "Dedicated workspace path (auto-created if blank)", ja: "専用ワークスペースパス（空欄で自動作成）", ko: "전용 워크스페이스 경로 (비우면 자동 생성)", de: "Eigener Workspace-Pfad (leer = automatisch)", es: "Ruta del espacio de trabajo (vacío = automático)", fr: "Chemin de l'espace dédié (vide = automatique)", ru: "Путь рабочей области (пусто = авто)") }
    static func executionEngine(_ l: Locale) -> String { pick(l, zhHans: "执行引擎", zhHant: "執行引擎", en: "Execution Engine", ja: "実行エンジン", ko: "실행 엔진", de: "Ausführungs-Engine", es: "Motor de ejecución", fr: "Moteur d'exécution", ru: "Движок выполнения") }
    static func modelOverride(_ l: Locale) -> String { pick(l, zhHans: "模型覆盖（可选）", zhHant: "模型覆寫（選填）", en: "Model override (optional)", ja: "モデル上書き（任意）", ko: "모델 재정의 (선택)", de: "Modell-Überschreibung (optional)", es: "Modelo específico (opcional)", fr: "Modèle personnalisé (optionnel)", ru: "Модель (необязательно)") }
    static func modelPlaceholder(_ l: Locale) -> String { pick(l, zhHans: "留空继承全局默认模型", zhHant: "留空繼承全域預設模型", en: "Inherit default model", ja: "空欄でデフォルトを継承", ko: "비우면 기본 모델 상속", de: "Standardmodell verwenden", es: "Heredar modelo predeterminado", fr: "Hériter du modèle par défaut", ru: "По умолчанию") }
    static func reasoningEffort(_ l: Locale) -> String { pick(l, zhHans: "推理强度", zhHant: "推理強度", en: "Reasoning Effort", ja: "推論強度", ko: "추론 강도", de: "Reasoning-Stufe", es: "Nivel de razonamiento", fr: "Effort de raisonnement", ru: "Глубина рассуждения") }
    static func automatic(_ l: Locale) -> String { pick(l, zhHans: "自动（继承默认）", zhHant: "自動（繼承預設）", en: "Automatic", ja: "自動", ko: "자동", de: "Automatisch", es: "Automático", fr: "Automatique", ru: "Автоматически") }
    static func permissionProfile(_ l: Locale) -> String { pick(l, zhHans: "默认权限模式", zhHant: "預設權限模式", en: "Default Permission Profile", ja: "既定の権限プロファイル", ko: "기본 권한 프로필", de: "Standard-Berechtigungsprofil", es: "Perfil de permisos", fr: "Profil d'autorisation", ru: "Профиль разрешений") }
    static func inheritHostDefault(_ l: Locale) -> String { pick(l, zhHans: "继承宿主机默认", zhHant: "繼承宿主機預設", en: "Inherit host default", ja: "ホスト既定を継承", ko: "호스트 기본값 상속", de: "Host-Standard übernehmen", es: "Heredar del host", fr: "Hériter de l'hôte", ru: "Как на хосте") }
    static func enabled(_ l: Locale) -> String { pick(l, zhHans: "启用此 Bot", zhHant: "啟用此 Bot", en: "Enabled", ja: "有効", ko: "활성화", de: "Aktiviert", es: "Habilitado", fr: "Activé", ru: "Включён") }
    static func recentConversations(_ l: Locale) -> String { pick(l, zhHans: "该 Bot 的历史会话", zhHant: "此 Bot 的歷史對話", en: "Recent Conversations", ja: "最近の会話", ko: "최근 대화", de: "Letzte Chats", es: "Conversaciones recientes", fr: "Conversations récentes", ru: "Недавние чаты") }
    static func noRecentConversations(_ l: Locale) -> String { pick(l, zhHans: "暂无历史会话，点击「开始对话」开启第一条会话。", zhHant: "尚無歷史對話，點擊「開始對話」開啟第一條對話。", en: "No conversations yet. Click Start Chat to begin.", ja: "まだ会話がありません。「チャット開始」から始めましょう。", ko: "아직 대화가 없습니다. '채팅 시작'을 눌러 시작하세요.", de: "Noch keine Unterhaltungen. Klicke auf Chat starten.", es: "Aún no hay conversaciones. Haz clic en Iniciar chat.", fr: "Aucune conversation. Cliquez sur Démarrer le chat.", ru: "Пока нет бесед. Нажмите «Начать чат».") }
    static func removeBot(_ l: Locale) -> String { pick(l, zhHans: "移除 Bot", zhHant: "移除 Bot", en: "Remove Bot", ja: "Bot を削除", ko: "Bot 제거", de: "Bot entfernen", es: "Eliminar Bot", fr: "Supprimer le Bot", ru: "Удалить Bot") }
    static func saveBot(_ l: Locale) -> String { pick(l, zhHans: "保存 Bot", zhHant: "儲存 Bot", en: "Save Bot", ja: "Bot を保存", ko: "Bot 저장", de: "Bot speichern", es: "Guardar Bot", fr: "Enregistrer", ru: "Сохранить Bot") }
    static func unsaved(_ l: Locale) -> String { pick(l, zhHans: "未保存", zhHant: "未儲存", en: "Unsaved", ja: "未保存", ko: "저장 안 됨", de: "Ungespeichert", es: "Sin guardar", fr: "Non enregistré", ru: "Не сохранено") }
    static func revert(_ l: Locale) -> String { pick(l, zhHans: "还原", zhHant: "還原", en: "Revert", ja: "元に戻す", ko: "되돌리기", de: "Zurücksetzen", es: "Revertir", fr: "Rétablir", ru: "Отменить") }
    static func saveDoc(_ l: Locale, _ doc: String) -> String { pick(l, zhHans: "保存 \(doc)", zhHant: "儲存 \(doc)", en: "Save \(doc)", ja: "\(doc) を保存", ko: "\(doc) 저장", de: "\(doc) speichern", es: "Guardar \(doc)", fr: "Enregistrer \(doc)", ru: "Сохранить \(doc)") }
    static func savedBotNotice(_ l: Locale) -> String { pick(l, zhHans: "已保存 Bot，独立工作区与三份核心文档已就绪。", zhHant: "已儲存 Bot，獨立工作區與三份核心文件已就緒。", en: "Saved Bot and initialized workspace docs.", ja: "Bot を保存し、専用ワークスペースのドキュメントを初期化しました。", ko: "Bot을 저장하고 전용 워크스페이스 문서를 초기화했습니다.", de: "Bot gespeichert und Workspace-Dokumente initialisiert.", es: "Bot guardado y documentos inicializados.", fr: "Bot enregistré et documents initialisés.", ru: "Bot сохранён, документы рабочей области инициализированы.") }
    static func savedDocNotice(_ l: Locale, _ doc: String) -> String { pick(l, zhHans: "已保存 \(doc)", zhHant: "已儲存 \(doc)", en: "Saved \(doc)", ja: "\(doc) を保存しました", ko: "\(doc) 저장됨", de: "\(doc) gespeichert", es: "\(doc) guardado", fr: "\(doc) enregistré", ru: "\(doc) сохранён") }
    static func removedBotNotice(_ l: Locale, _ name: String) -> String { pick(l, zhHans: "已移除 Bot「\(name)」（工作区文件已保留）", zhHant: "已移除 Bot「\(name)」（工作區檔案已保留）", en: "Removed Bot \"\(name)\" (workspace preserved).", ja: "Bot「\(name)」を削除しました（ワークスペースは保持）", ko: "Bot \"\(name)\" 삭제됨 (워크스페이스 보존)", de: "Bot „\(name)“ entfernt (Arbeitsbereich erhalten).", es: "Bot «\(name)» eliminado (espacio de trabajo conservado).", fr: "Bot « \(name) » supprimé (espace de travail conservé).", ru: "Бот «\(name)» удалён (рабочая папка сохранена).") }
    static func removeConfirmTitle(_ l: Locale) -> String { pick(l, zhHans: "确认移除此 Bot？", zhHant: "確認移除此 Bot？", en: "Remove this Bot?", ja: "この Bot を削除しますか？", ko: "이 Bot을 제거할까요?", de: "Diesen Bot entfernen?", es: "¿Eliminar este Bot?", fr: "Supprimer ce Bot ?", ru: "Удалить этот Bot?") }
    static func removeConfirmMessage(_ l: Locale) -> String { pick(l, zhHans: "仅移除 Bot 注册记录，其独立工作区目录中的 soul.md、agents.md 与 memory.md 文件会完整保留。", zhHant: "僅移除 Bot 註冊記錄，其獨立工作區目錄中的 soul.md、agents.md 與 memory.md 檔案會完整保留。", en: "Only unregisters this Bot. Its dedicated workspace files (soul.md, agents.md, memory.md) remain intact on disk.", ja: "登録のみを削除します。ワークスペース内の soul.md・agents.md・memory.md は保持されます。", ko: "등록만 해제되며 전용 워크스페이스의 soul.md, agents.md, memory.md 파일은 그대로 유지됩니다.", de: "Entfernt nur die Registrierung. Die Dateien soul.md, agents.md und memory.md bleiben erhalten.", es: "Solo elimina el registro. Los archivos soul.md, agents.md y memory.md se conservan.", fr: "Supprime uniquement l'enregistrement. Les fichiers soul.md, agents.md et memory.md sont conservés.", ru: "Удаляется только регистрация. Файлы soul.md, agents.md и memory.md на диске сохранятся.") }
    static func soulPlaceholder(_ l: Locale) -> String { pick(l, zhHans: "定义该 Bot 的灵魂、性格、语气与核心价值观…", zhHant: "定義此 Bot 的靈魂、性格、語氣與核心價值觀…", en: "Define this Bot's soul, personality, and values...", ja: "この Bot の性格・トーン・価値観を定義…", ko: "이 Bot의 정체성, 성격, 가치관을 정의하세요...", de: "Seele, Persönlichkeit und Werte dieses Bots definieren...", es: "Define la identidad, tono y valores de este Bot...", fr: "Définissez l'identité, le ton et les valeurs de ce Bot...", ru: "Опишите характер, стиль общения и ценности этого Bot...") }
    static func agentsPlaceholder(_ l: Locale) -> String { pick(l, zhHans: "定义该 Bot 的工作准则、边界与协作规范…", zhHant: "定義此 Bot 的工作準則、邊界與協作規範…", en: "Define operating rules, boundaries, and collaboration guidelines...", ja: "運用ルール・境界・協働ガイドラインを定義…", ko: "운영 규칙, 경계 및 협업 가이드라인을 정의하세요...", de: "Arbeitsregeln, Grenzen und Zusammenarbeit definieren...", es: "Define reglas operativas y límites de colaboración...", fr: "Définissez les règles de travail et les limites...", ru: "Опишите рабочие правила, границы и нормы взаимодействия...") }
    static func memoryPlaceholder(_ l: Locale) -> String { pick(l, zhHans: "沉淀该 Bot 跨会话的长期记忆与关键结论…", zhHant: "沉澱此 Bot 跨對話的長期記憶與關鍵結論…", en: "Durable cross-session memory...", ja: "セッションをまたぐ長期記憶と決定事項…", ko: "세션을 넘어 유지되는 장기 기억과 결정 사항...", de: "Dauerhaftes sitzungsübergreifendes Gedächtnis...", es: "Memoria duradera entre conversaciones...", fr: "Mémoire durable entre sessions...", ru: "Долгосрочная память между сессиями...") }
    static func finder(_ l: Locale) -> String { pick(l, zhHans: "在访达中打开", zhHant: "在 Finder 中打開", en: "Finder", ja: "Finder", ko: "Finder", de: "Finder", es: "Finder", fr: "Finder", ru: "Finder") }
    static func linesChars(_ l: Locale, lines: Int, chars: Int) -> String { pick(l, zhHans: "\(lines) 行 · \(chars) 字", zhHant: "\(lines) 行 · \(chars) 字", en: "\(lines) L · \(chars) ch", ja: "\(lines) 行・\(chars) 文字", ko: "\(lines)줄 · \(chars)자", de: "\(lines) Z. · \(chars) Zch.", es: "\(lines) lín · \(chars) car", fr: "\(lines) lig · \(chars) car", ru: "\(lines) стр · \(chars) симв") }
}

extension Notification.Name {
    static let macBotDidSave = Notification.Name("NolaMacBotDidSave")
}

/// Dedicated top-level Long-lived Bot center with per-bot workspace (`soul.md` / `agents.md` / `memory.md`),
/// tags, and host-side mobile client access authorization.
struct MacBotsCenterView: View {
    var onOpenConversation: ((String) -> Void)? = nil

    private enum DetailTab: String, CaseIterable, Identifiable {
        case overview = "Overview"
        case soul = "soul.md"
        case agents = "agents.md"
        case memory = "memory.md"
        var id: String { rawValue }
    }

    private enum BotFocusField: Hashable { case name, description, tag, workspace, model }

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @FocusState private var focusedField: BotFocusField?
    @State private var bots: [MacBotRecord] = []
    @State private var selectionVersion = 0
    @State private var selectedBot: MacBotRecord?
    @State private var docs = MacBotWorkspaceDocs(soul_md: "", agents_md: "", memory_md: "")
    @State private var docDrafts = MacBotWorkspaceDocs(soul_md: "", agents_md: "", memory_md: "")
    @State private var recentConversations: [MacBotRecentConversation] = []
    @State private var conversationCount = 0
    @State private var activeTab: DetailTab = .overview
    @State private var isCreating = false
    @State private var isBusy = false
    @State private var hoveredRecentConvID: String?
    @State private var confirmsDelete = false
    @State private var searchQuery = ""
    @State private var notice: String?
    @State private var errorMessage: String?

    @State private var formName = ""
    @State private var formDescription = ""
    @State private var formColor: AppleExpertBubbleColor = .blue
    @State private var formAvatarImage: String? = nil
    @State private var formWorkspace = ""
    @State private var formBackend = ""
    @State private var formModel = ""
    @State private var formReasoningEffort = ""
    @State private var formPermissionProfile = ""
    @State private var formEnabled = true
    @State private var formMobileAccessible = false
    @State private var formCapabilities = AppleBotCapabilities()
    @State private var formTags: [String] = []
    @State private var tagInput = ""
    @State private var filterMobileOnly = false
    @State private var filterTag: String?
    @State private var showsBotAdvanced = false

    private var allTags: [String] {
        Array(Set(bots.flatMap(\.resolvedTags))).sorted()
    }

    private var visibleBots: [MacBotRecord] {
        let needle = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        return bots.filter { bot in
            if filterMobileOnly && !bot.isMobileAccessible { return false }
            if let filterTag, !bot.resolvedTags.contains(where: { $0.caseInsensitiveCompare(filterTag) == .orderedSame }) {
                return false
            }
            if !needle.isEmpty {
                let hay = "\(bot.name) \(bot.description) \(bot.resolvedTags.joined(separator: " "))"
                if !hay.localizedCaseInsensitiveContains(needle) { return false }
            }
            return true
        }
    }

    private var soulDirty: Bool { docDrafts.soul_md != docs.soul_md }
    private var agentsDirty: Bool { docDrafts.agents_md != docs.agents_md }
    private var memoryDirty: Bool { docDrafts.memory_md != docs.memory_md }

    private var activeDocDirty: Bool {
        switch activeTab {
        case .overview: return false
        case .soul: return soulDirty
        case .agents: return agentsDirty
        case .memory: return memoryDirty
        }
    }

    private var activeDocStats: (lines: Int, chars: Int) {
        let text: String
        switch activeTab {
        case .overview: return (0, 0)
        case .soul: text = docDrafts.soul_md
        case .agents: text = docDrafts.agents_md
        case .memory: text = docDrafts.memory_md
        }
        let lines = text.isEmpty ? 0 : text.split(separator: "\n", omittingEmptySubsequences: false).count
        return (lines, text.count)
    }

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 10) {
                Button {
                    isCreating = true
                    selectedBot = nil
                    activeTab = .overview
                    formName = ""
                    formDescription = ""
                    formColor = .blue
                    formAvatarImage = nil
                    formWorkspace = ""
                    formBackend = ""
                    formModel = ""
                    formReasoningEffort = ""
                    formPermissionProfile = ""
                    formEnabled = true
                    formMobileAccessible = false
                    formTags = []
                    formCapabilities = AppleBotCapabilities()
                    tagInput = ""
                    showsBotAdvanced = false
                    notice = nil
                    errorMessage = nil
                    DispatchQueue.main.async { focusedField = .name }
                } label: {
                    Label(MacBotL10n.newBot(locale), systemImage: "plus")
                        .font(.system(size: 13, weight: .semibold))
                        .frame(maxWidth: .infinity)
                }
                .buttonStyle(.nolaProminent)
                .accessibilityIdentifier("mac-bot-create")

                if !bots.isEmpty {
                    AppleExpertDirectorySearchBar(
                        query: $searchQuery,
                        placeholder: MacBotL10n.searchBots(locale),
                        clearLabel: String(localized: "Clear search")
                    )
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            Button {
                                filterMobileOnly.toggle()
                            } label: {
                                Label(MacBotL10n.mobileFilter(locale), systemImage: "iphone")
                                    .font(.system(size: 11, weight: .medium))
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 4)
                                    .background(filterMobileOnly ? Color.accentColor.opacity(0.18) : MacDesignColor.subtleFill, in: Capsule())
                                    .foregroundStyle(filterMobileOnly ? Color.accentColor : .secondary)
                            }
                            .buttonStyle(.plain)

                            ForEach(allTags, id: \.self) { tag in
                                let active = filterTag == tag
                                Button {
                                    filterTag = active ? nil : tag
                                } label: {
                                    Text("#\(tag)")
                                        .font(.system(size: 11, weight: .medium))
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 4)
                                        .background(active ? Color.accentColor.opacity(0.18) : MacDesignColor.subtleFill, in: Capsule())
                                        .foregroundStyle(active ? Color.accentColor : .secondary)
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }

                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        if visibleBots.isEmpty && !isCreating {
                            Text(bots.isEmpty ? MacBotL10n.emptyNoBots(locale) : MacBotL10n.emptyFiltered(locale))
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .padding(10)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(MacDesignColor.subtleFill.opacity(0.6), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                        }
                        ForEach(visibleBots) { bot in
                            let isSelected = !isCreating && selectedBot?.id == bot.id
                            let tint = bot.avatar_color.flatMap(AppleExpertBubbleColor.init(rawValue:)) ?? AppleExpertBubbleColor.deterministic(for: bot.id)
                            Button { selectBot(bot.id) } label: {
                                HStack(spacing: 10) {
                                    AppleBotAvatarBadge(
                                        bot: AppleBotReplyIdentity(id: bot.id, name: bot.name, avatarColor: tint.rawValue, avatarImage: bot.avatar_image),
                                        size: 28
                                    )
                                    VStack(alignment: .leading, spacing: 2) {
                                        HStack(spacing: 5) {
                                            Text(bot.name)
                                                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                                                .foregroundStyle(.primary)
                                                .lineLimit(1)
                                            if bot.isMobileAccessible {
                                                Image(systemName: "iphone")
                                                    .font(.system(size: 10, weight: .semibold))
                                                    .foregroundStyle(Color.green)
                                            }
                                        }
                                        Text(bot.description.isEmpty ? bot.workspace_path : bot.description)
                                            .font(.system(size: 11))
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                        if !bot.resolvedTags.isEmpty {
                                            HStack(spacing: 4) {
                                                ForEach(bot.resolvedTags.prefix(3), id: \.self) { tag in
                                                    Text("#\(tag)")
                                                        .font(.system(size: 10))
                                                        .foregroundStyle(.secondary)
                                                }
                                            }
                                        }
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 8)
                                .padding(.vertical, 6)
                                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                                .background(isSelected ? MacDesignColor.subtleFill : Color.clear, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                                .overlay(
                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                        .strokeBorder(isSelected ? tint.accent(colorScheme).opacity(0.35) : Color.clear, lineWidth: 1)
                                )
                                .contentShape(Rectangle())
                            }
                            .buttonStyle(.plain)
                        }
                    }
                }
                .scrollIndicators(.hidden)
            }
            .padding(14)
            .frame(width: 256)
            .frame(maxHeight: .infinity, alignment: .topLeading)
            .background(MacDesignColor.canvas)

            Divider()

            VStack(alignment: .leading, spacing: 14) {
                if let errorMessage {
                    MacInlineNotice(message: errorMessage, kind: .failure, dismiss: { self.errorMessage = nil })
                }
                if let notice {
                    MacInlineNotice(message: notice, kind: .success, dismiss: { self.notice = nil })
                }

                if isCreating || selectedBot != nil {
                    HStack(spacing: 12) {
                        AppleExpertAvatar(name: formName.isEmpty ? "B" : formName, size: 42, tint: formColor)
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 8) {
                                Text(isCreating ? MacBotL10n.newLongLivedBot(locale) : (formName.isEmpty ? (selectedBot?.name ?? "Bot") : formName))
                                    .font(.title3.weight(.semibold))
                                if let bot = selectedBot {
                                    Text(bot.isMobileAccessible ? MacBotL10n.mobileEnabled(locale) : MacBotL10n.hostOnly(locale))
                                        .font(.system(size: 10.5, weight: .semibold))
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 2)
                                        .background(
                                            (bot.isMobileAccessible ? Color.green : Color.secondary).opacity(0.16),
                                            in: Capsule()
                                        )
                                        .foregroundStyle(bot.isMobileAccessible ? Color.green : .secondary)
                                    if conversationCount > 0 {
                                        Text(MacBotL10n.chatsCount(locale, conversationCount))
                                            .font(.system(size: 10.5, weight: .medium).monospacedDigit())
                                            .padding(.horizontal, 8)
                                            .padding(.vertical, 2)
                                            .background(MacDesignColor.subtleFill, in: Capsule())
                                            .foregroundStyle(.secondary)
                                    }
                                }
                            }
                            if let ws = selectedBot?.workspace_path {
                                Text(ws)
                                    .font(.system(size: 11, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                            }
                        }
                        Spacer()
                        if let bot = selectedBot {
                            Button {
                                startBotConversation(bot)
                            } label: {
                                Label(MacBotL10n.startChat(locale), systemImage: "bubble.left.and.bubble.right")
                            }
                            .buttonStyle(.nolaProminent)
                            .disabled(isBusy)

                            Button {
                                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: bot.workspace_path)])
                            } label: {
                                Label(MacBotL10n.finder(locale), systemImage: "folder")
                            }
                            .buttonStyle(MacActionButtonStyle())
                        }
                    }

                    if !isCreating && selectedBot != nil {
                        Picker("", selection: $activeTab) {
                            ForEach(DetailTab.allCases) { tab in
                                let dirty = (tab == .soul && soulDirty) || (tab == .agents && agentsDirty) || (tab == .memory && memoryDirty)
                                let baseLabel = tab == .overview ? MacBotL10n.overview(locale) : tab.rawValue
                                Text(dirty ? "\(baseLabel) •" : baseLabel).tag(tab)
                            }
                        }
                        .pickerStyle(.segmented)
                        .labelsHidden()
                    }

                    if isCreating || activeTab == .overview {
                        ScrollView {
                            VStack(alignment: .leading, spacing: 14) {
                                // Card 1: Core Identity
                                VStack(alignment: .leading, spacing: 12) {
                                    Text(MacBotL10n.identity(locale))
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)

                                    VStack(alignment: .leading, spacing: 5) {
                                        Text(MacBotL10n.botName(locale))
                                            .font(.caption.weight(.medium))
                                            .foregroundStyle(.secondary)
                                        MacBotAppKitTextField(
                                            text: $formName,
                                            placeholder: MacBotL10n.botNamePlaceholder(locale),
                                            autoFocus: isCreating
                                        )
                                    }

                                    VStack(alignment: .leading, spacing: 5) {
                                        Text(MacBotL10n.botRole(locale))
                                            .font(.caption.weight(.medium))
                                            .foregroundStyle(.secondary)
                                        MacBotAppKitTextField(
                                            text: $formDescription,
                                            placeholder: MacBotL10n.botRole(locale)
                                        )
                                    }

                                    VStack(alignment: .leading, spacing: 8) {
                                        Text(MacBotL10n.accentColor(locale))
                                            .font(.caption.weight(.medium))
                                            .foregroundStyle(.secondary)
                                        HStack(spacing: 12) {
                                            AppleBotAvatarBadge(
                                                bot: AppleBotReplyIdentity(
                                                    id: selectedBot?.id ?? "draft",
                                                    name: formName.isEmpty ? "Bot" : formName,
                                                    avatarColor: formColor.rawValue,
                                                    avatarImage: formAvatarImage
                                                ),
                                                size: 44
                                            )
                                            VStack(alignment: .leading, spacing: 6) {
                                                HStack(spacing: 8) {
                                                    Button {
                                                        pickBotAvatarImage()
                                                    } label: {
                                                        Label(
                                                            formAvatarImage == nil ? MacBotL10n.uploadAvatar(locale) : MacBotL10n.changeAvatar(locale),
                                                            systemImage: "photo.badge.plus"
                                                        )
                                                    }
                                                    .buttonStyle(MacActionButtonStyle())
                                                    if formAvatarImage != nil {
                                                        Button(MacBotL10n.clearAvatar(locale)) {
                                                            formAvatarImage = nil
                                                        }
                                                        .buttonStyle(MacActionButtonStyle())
                                                    }
                                                }
                                                AppleBadgeFlowLayout(spacing: 4) {
                                                    ForEach(AppleExpertBubbleColor.allCases) { swatch in
                                                        let isSelected = formColor == swatch
                                                        let swatchAccent = swatch.accent(colorScheme)
                                                        Button { formColor = swatch } label: {
                                                            Circle()
                                                                .fill(swatchAccent.opacity(colorScheme == .dark ? 0.85 : 0.88))
                                                                .frame(width: 20, height: 20)
                                                                .padding(3)
                                                                .overlay(Circle().stroke(isSelected ? swatchAccent : Color.clear, lineWidth: 2))
                                                                .overlay {
                                                                    if isSelected {
                                                                        Image(systemName: "checkmark")
                                                                            .font(.system(size: 8.5, weight: .bold))
                                                                            .foregroundStyle(Color.white)
                                                                    }
                                                                }
                                                                .frame(width: 26, height: 26)
                                                                .contentShape(Circle())
                                                        }
                                                        .buttonStyle(.plain)
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                                .padding(16)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))

                                // Card 2: Host & Mobile Access
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(MacBotL10n.hostMobileAccess(locale))
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    Toggle(MacBotL10n.allowMobileToggle(locale), isOn: $formMobileAccessible)
                                        .toggleStyle(.macSwitch)
                                    Text(MacBotL10n.allowMobileHint(locale))
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                }
                                .padding(16)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))

                                AppleBotCapabilitiesEditor(value: $formCapabilities) {
                                    let id = selectedBot?.id
                                    return try await Task.detached(priority: .utility) {
                                        try MacApplicationPort.shared.botCapabilityCatalog(botID: id)
                                    }.value
                                }
                                .id(selectedBot?.id)
                                .padding(16)
                                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card))
                                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card).strokeBorder(MacDesignColor.glassRim))

                                // Advanced settings
                                VStack(alignment: .leading, spacing: 12) {
                                    Button {
                                        withAnimation(.easeOut(duration: 0.18)) {
                                            showsBotAdvanced.toggle()
                                        }
                                    } label: {
                                        HStack(spacing: 8) {
                                            Image(systemName: "chevron.right")
                                                .font(.system(size: 11, weight: .semibold))
                                                .foregroundStyle(.secondary)
                                                .rotationEffect(.degrees(showsBotAdvanced ? 90 : 0))
                                                .frame(width: 14)
                                            Text(MacBotL10n.advancedSettings(locale))
                                                .font(.subheadline.weight(.semibold))
                                                .foregroundStyle(.primary)
                                            Spacer()
                                            Text(MacBotL10n.botAdvancedSummary(locale))
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                                .lineLimit(1)
                                        }
                                        .padding(.vertical, 2)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(.plain)

                                    if showsBotAdvanced {
                                        Divider()

                                        VStack(alignment: .leading, spacing: 6) {
                                            Text(MacBotL10n.tagsLabel(locale))
                                                .font(.caption.weight(.medium))
                                                .foregroundStyle(.secondary)
                                            HStack(spacing: 6) {
                                                MacBotAppKitTextField(
                                                    text: $tagInput,
                                                    placeholder: MacBotL10n.addTagPlaceholder(locale),
                                                    onSubmit: { appendTag() }
                                                )
                                                Button(MacBotL10n.add(locale)) { appendTag() }
                                                    .buttonStyle(MacActionButtonStyle())
                                                    .disabled(tagInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                            }
                                            if !formTags.isEmpty {
                                                AppleBadgeFlowLayout(spacing: 6) {
                                                    ForEach(formTags, id: \.self) { tag in
                                                        HStack(spacing: 4) {
                                                            Text("#\(tag)").font(.caption.weight(.medium))
                                                            Button {
                                                                formTags.removeAll { $0 == tag }
                                                            } label: {
                                                                Image(systemName: "xmark")
                                                                    .font(.system(size: 9, weight: .bold))
                                                            }
                                                            .buttonStyle(.plain)
                                                        }
                                                        .padding(.horizontal, 8)
                                                        .padding(.vertical, 3)
                                                        .background(MacDesignColor.subtleFill, in: Capsule())
                                                    }
                                                }
                                            }
                                        }

                                        VStack(alignment: .leading, spacing: 5) {
                                            Text(MacBotL10n.workspacePath(locale))
                                                .font(.caption.weight(.medium))
                                                .foregroundStyle(.secondary)
                                            MacBotAppKitTextField(
                                                text: $formWorkspace,
                                                placeholder: "~/.nola/bots/..."
                                            )
                                        }

                                        HStack(spacing: 12) {
                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(MacBotL10n.executionEngine(locale))
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(.secondary)
                                                Picker("", selection: $formBackend) {
                                                    Text("Nola (Default)").tag("")
                                                    Text("Codex").tag("codex")
                                                    Text("Claude Code").tag("claude_code")
                                                    Text("Antigravity").tag("antigravity")
                                                    Text("OpenCode").tag("opencode")
                                                }
                                                .labelsHidden()
                                                .frame(maxWidth: .infinity, alignment: .leading)
                                            }

                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(MacBotL10n.modelOverride(locale))
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(.secondary)
                                                MacBotAppKitTextField(
                                                    text: $formModel,
                                                    placeholder: MacBotL10n.modelPlaceholder(locale)
                                                )
                                            }
                                        }

                                        HStack(spacing: 12) {
                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(MacBotL10n.reasoningEffort(locale))
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(.secondary)
                                                Picker("", selection: $formReasoningEffort) {
                                                    Text(MacBotL10n.automatic(locale)).tag("")
                                                    Text("none").tag("none")
                                                    Text("minimal").tag("minimal")
                                                    Text("low").tag("low")
                                                    Text("medium").tag("medium")
                                                    Text("high").tag("high")
                                                    Text("xhigh").tag("xhigh")
                                                    Text("max").tag("max")
                                                }
                                                .labelsHidden()
                                            }

                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(MacBotL10n.permissionProfile(locale))
                                                    .font(.caption.weight(.medium))
                                                    .foregroundStyle(.secondary)
                                                Picker("", selection: $formPermissionProfile) {
                                                    Text(MacBotL10n.inheritHostDefault(locale)).tag("")
                                                    Text("workspace_auto").tag("workspace_auto")
                                                    Text("cautious").tag("cautious")
                                                    Text("allow_all").tag("allow_all")
                                                }
                                                .labelsHidden()
                                            }
                                        }

                                        Toggle(MacBotL10n.enabled(locale), isOn: $formEnabled)
                                            .toggleStyle(.macSwitch)
                                    }
                                }
                                .padding(16)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))

                                if let bot = selectedBot, !isCreating {
                                    recentConversationsCard(for: bot)
                                }
                            }
                            .padding(.vertical, 2)
                        }
                        .scrollIndicators(.hidden)

                        Divider()
                        HStack {
                            if selectedBot != nil {
                                Button(MacBotL10n.removeBot(locale), role: .destructive) {
                                    confirmsDelete = true
                                }
                                .buttonStyle(MacActionButtonStyle())
                                .disabled(isBusy)
                            }
                            Spacer()
                            Button(MacBotL10n.saveBot(locale)) {
                                saveBot()
                            }
                            .buttonStyle(.nolaProminent)
                            .keyboardShortcut("s", modifiers: [.command])
                            .disabled(isBusy || formName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    } else {
                        HStack(spacing: 8) {
                            Text(activeTab.rawValue)
                                .font(.system(size: 13, weight: .semibold, design: .monospaced))
                            Text(MacBotL10n.linesChars(locale, lines: activeDocStats.lines, chars: activeDocStats.chars))
                                .font(.system(size: 11).monospacedDigit())
                                .foregroundStyle(.secondary)
                            Spacer()
                            if activeDocDirty {
                                Text(MacBotL10n.unsaved(locale))
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(Color.orange)
                                Button(MacBotL10n.revert(locale)) {
                                    revertActiveDoc()
                                }
                                .buttonStyle(MacActionButtonStyle())
                                .disabled(isBusy)
                            }
                            Button(MacBotL10n.saveDoc(locale, activeTab.rawValue)) {
                                saveActiveDoc()
                            }
                            .buttonStyle(.nolaProminent)
                            .keyboardShortcut("s", modifiers: [.command])
                            .disabled(isBusy || !activeDocDirty)
                        }

                        if activeTab == .soul {
                            MacInspectorDocumentEditor(text: $docDrafts.soul_md, placeholder: MacBotL10n.soulPlaceholder(locale), minHeight: 260, isMonospaced: true)
                        } else if activeTab == .agents {
                            MacInspectorDocumentEditor(text: $docDrafts.agents_md, placeholder: MacBotL10n.agentsPlaceholder(locale), minHeight: 260, isMonospaced: true)
                        } else {
                            MacInspectorDocumentEditor(text: $docDrafts.memory_md, placeholder: MacBotL10n.memoryPlaceholder(locale), minHeight: 260, isMonospaced: true)
                        }
                    }
                } else {
                    VStack(spacing: 10) {
                        Image(systemName: "person.crop.rectangle.stack")
                            .font(.system(size: 28))
                            .foregroundStyle(.secondary)
                        Text(MacBotL10n.selectPrompt(locale))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .padding(16)
            .frame(minWidth: 340, maxHeight: .infinity, alignment: .topLeading)
        }
        .background(MacPageBackground())
        .confirmationDialog(
            MacBotL10n.removeConfirmTitle(locale),
            isPresented: $confirmsDelete,
            titleVisibility: .visible
        ) {
            Button(MacBotL10n.removeBot(locale), role: .destructive) {
                if let bot = selectedBot { deleteBot(bot) }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(MacBotL10n.removeConfirmMessage(locale))
        }
        .task { loadBots() }
    }

    private func revertActiveDoc() {
        switch activeTab {
        case .soul: docDrafts.soul_md = docs.soul_md
        case .agents: docDrafts.agents_md = docs.agents_md
        case .memory: docDrafts.memory_md = docs.memory_md
        case .overview: break
        }
    }

    private func appendTag() {
        let parts = tagInput.split(whereSeparator: { $0 == "," || $0 == "，" }).map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        for part in parts where !formTags.contains(where: { $0.caseInsensitiveCompare(part) == .orderedSame }) {
            formTags.append(String(part.prefix(32)))
        }
        tagInput = ""
    }

    private func loadBots(preferID: String? = nil) {
        isBusy = true
        Task {
            do {
                let list = try await Task.detached(priority: .userInitiated) {
                    try MacApplicationPort.shared.botsList()
                }.value
                bots = list
                isBusy = false
                if let targetID = preferID ?? selectedBot?.id ?? list.first?.id, !isCreating {
                    selectBot(targetID)
                }
            } catch {
                errorMessage = error.localizedDescription
                isBusy = false
            }
        }
    }

    private func selectBot(_ id: String) {
        selectionVersion += 1
        let version = selectionVersion
        isCreating = false
        errorMessage = nil
        Task {
            do {
                let detail = try await Task.detached(priority: .userInitiated) {
                    try MacApplicationPort.shared.botGet(botID: id)
                }.value
                guard version == selectionVersion, !isCreating else { return }
                selectedBot = detail.bot
                docs = detail.docs
                docDrafts = detail.docs
                recentConversations = detail.recent_conversations ?? []
                conversationCount = detail.conversation_count ?? recentConversations.count
                formName = detail.bot.name
                formDescription = detail.bot.description
                formColor = detail.bot.avatar_color.flatMap(AppleExpertBubbleColor.init(rawValue:)) ?? AppleExpertBubbleColor.deterministic(for: detail.bot.id)
                formAvatarImage = detail.bot.avatar_image
                formWorkspace = detail.bot.workspace_path
                formBackend = detail.bot.execution_backend ?? ""
                formModel = detail.bot.model_override ?? ""
                formReasoningEffort = detail.bot.reasoning_effort ?? ""
                formPermissionProfile = detail.bot.permission_profile ?? ""
                formEnabled = detail.bot.enabled
                formMobileAccessible = detail.bot.isMobileAccessible
                formTags = detail.bot.resolvedTags
                formCapabilities = detail.bot.capabilities ?? AppleBotCapabilities()
                tagInput = ""
            } catch {
                guard version == selectionVersion, !isCreating else { return }
                errorMessage = error.localizedDescription
            }
        }
    }

    private func saveBot() {
        appendTag()
        isBusy = true
        errorMessage = nil
        notice = nil
        let targetID = selectedBot?.id
        let name = formName.trimmingCharacters(in: .whitespacesAndNewlines)
        let desc = formDescription.trimmingCharacters(in: .whitespacesAndNewlines)
        let color = formColor.rawValue
        let avatarImage = formAvatarImage
        let ws = formWorkspace.trimmingCharacters(in: .whitespacesAndNewlines)
        let backend = formBackend
        let model = formModel.trimmingCharacters(in: .whitespacesAndNewlines)
        let effort = formReasoningEffort
        let perm = formPermissionProfile
        let enabled = formEnabled
        let mobileAccessible = formMobileAccessible
        let tags = formTags
        let capabilities = formCapabilities
        Task {
            defer { isBusy = false }
            do {
                let detail = try await Task.detached(priority: .userInitiated) {
                    try MacApplicationPort.shared.botUpsert(
                        id: targetID,
                        name: name,
                        description: desc,
                        avatarColor: color,
                        avatarImage: avatarImage,
                        workspacePath: ws.isEmpty ? nil : ws,
                        executionBackend: backend.isEmpty ? nil : backend,
                        modelOverride: model.isEmpty ? nil : model,
                        reasoningEffort: effort.isEmpty ? nil : effort,
                        permissionProfile: perm.isEmpty ? nil : perm,
                        enabled: enabled,
                        mobileAccessible: mobileAccessible,
                        tags: tags, capabilities: capabilities
                    )
                }.value
                isCreating = false
                selectedBot = detail.bot
                docs = detail.docs
                docDrafts = detail.docs
                NotificationCenter.default.post(name: .macBotDidSave, object: detail.bot)
                notice = MacBotL10n.savedBotNotice(locale)
                loadBots(preferID: detail.bot.id)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    @ViewBuilder
    private func recentConversationsCard(for bot: MacBotRecord) -> some View {
        let botAccent = (bot.avatar_color.flatMap { AppleExpertBubbleColor(rawValue: $0.lowercased()) } ?? .teal).accent(colorScheme)
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text(MacBotL10n.recentConversations(locale))
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(.secondary)
                Text("\(recentConversations.count)")
                    .font(.system(size: 10.5, weight: .semibold, design: .rounded))
                    .foregroundStyle(.secondary)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 1.5)
                    .background(MacDesignColor.subtleFill, in: Capsule())
                Spacer()
                Button {
                    startBotConversation(bot)
                } label: {
                    Label(MacBotL10n.startChat(locale), systemImage: "plus")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(MacDesignColor.brand)
                }
                .buttonStyle(.plain)
                .disabled(isBusy)
            }

            if recentConversations.isEmpty {
                HStack(spacing: 10) {
                    Image(systemName: "bubble.left.and.bubble.right")
                        .font(.system(size: 14))
                        .foregroundStyle(.tertiary)
                    Text(MacBotL10n.noRecentConversations(locale))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 10)
                .padding(.horizontal, 12)
                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            } else {
                VStack(spacing: 4) {
                    ForEach(recentConversations) { conv in
                        recentConversationRow(conv, botName: bot.name, botAccent: botAccent)
                    }
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))
    }

    @ViewBuilder
    private func recentConversationRow(_ conv: MacBotRecentConversation, botName: String, botAccent: Color) -> some View {
        let isHovered = hoveredRecentConvID == conv.conversation_id
        Button {
            onOpenConversation?(conv.conversation_id)
        } label: {
            HStack(spacing: 10) {
                Circle()
                    .fill(botAccent.opacity(0.16))
                    .frame(width: 28, height: 28)
                    .overlay {
                        Image(systemName: "bubble.left.fill")
                            .font(.system(size: 11, weight: .semibold))
                            .foregroundStyle(botAccent)
                    }
                VStack(alignment: .leading, spacing: 2) {
                    Text(conv.title.isEmpty ? botName : conv.title)
                        .font(.system(size: 13, weight: .medium))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                    if let ms = conv.updated_at_ms, ms > 0 {
                        Text(Self.formatRelativeTime(ms: ms))
                            .font(.system(size: 11))
                            .foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 8)
                Image(systemName: "chevron.right")
                    .font(.system(size: 10.5, weight: .semibold))
                    .foregroundStyle(isHovered ? .secondary : .tertiary)
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 8)
            .background(
                isHovered ? MacDesignColor.hover : MacDesignColor.subtleFill.opacity(0.65),
                in: RoundedRectangle(cornerRadius: 10, style: .continuous)
            )
            .overlay(
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .strokeBorder(isHovered ? MacDesignColor.glassRim : Color.clear, lineWidth: 1)
            )
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            hoveredRecentConvID = hovering ? conv.conversation_id : (hoveredRecentConvID == conv.conversation_id ? nil : hoveredRecentConvID)
        }
    }

    private static func formatRelativeTime(ms: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(ms) / 1000.0)
        let formatter = RelativeDateTimeFormatter()
        formatter.unitsStyle = .short
        return formatter.localizedString(for: date, relativeTo: Date())
    }

    private func pickBotAvatarImage() {
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.image]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        guard panel.runModal() == .OK, let url = panel.url, let source = NSImage(contentsOf: url) else { return }
        let targetSide: CGFloat = 160
        let rep = NSBitmapImageRep(
            bitmapDataPlanes: nil,
            pixelsWide: Int(targetSide),
            pixelsHigh: Int(targetSide),
            bitsPerSample: 8,
            samplesPerPixel: 4,
            hasAlpha: true,
            isPlanar: false,
            colorSpaceName: .deviceRGB,
            bytesPerRow: 0,
            bitsPerPixel: 0
        )
        guard let rep else { return }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        NSGraphicsContext.current?.imageInterpolation = .high
        let srcSize = source.size
        let minSide = min(srcSize.width, srcSize.height)
        let cropRect = NSRect(
            x: (srcSize.width - minSide) / 2,
            y: (srcSize.height - minSide) / 2,
            width: minSide,
            height: minSide
        )
        source.draw(
            in: NSRect(x: 0, y: 0, width: targetSide, height: targetSide),
            from: cropRect,
            operation: .copy,
            fraction: 1.0
        )
        NSGraphicsContext.restoreGraphicsState()
        guard let jpeg = rep.representation(using: .jpeg, properties: [.compressionFactor: 0.84]) else { return }
        formAvatarImage = "data:image/jpeg;base64," + jpeg.base64EncodedString()
    }

    private func startBotConversation(_ bot: MacBotRecord) {
        isBusy = true
        errorMessage = nil
        let botID = bot.id
        Task {
            defer { isBusy = false }
            do {
                let resp = try await Task.detached(priority: .userInitiated) {
                    try MacApplicationPort.shared.botConversationCreate(botID: botID)
                }.value
                onOpenConversation?(resp.conversation_id)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func saveActiveDoc() {
        guard let bot = selectedBot, activeTab != .overview else { return }
        isBusy = true
        errorMessage = nil
        notice = nil
        let botID = bot.id
        let docName = activeTab.rawValue
        let nextDrafts = docDrafts
        let content: String
        switch activeTab {
        case .soul: content = docDrafts.soul_md
        case .agents: content = docDrafts.agents_md
        case .memory: content = docDrafts.memory_md
        case .overview: return
        }
        Task {
            defer { isBusy = false }
            do {
                try await Task.detached(priority: .userInitiated) {
                    try MacApplicationPort.shared.botDocWrite(botID: botID, doc: docName, content: content)
                }.value
                docs = nextDrafts
                notice = MacBotL10n.savedDocNotice(locale, docName)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func deleteBot(_ bot: MacBotRecord) {
        isBusy = true
        errorMessage = nil
        notice = nil
        let botID = bot.id
        let botName = bot.name
        Task {
            defer { isBusy = false }
            do {
                try await Task.detached(priority: .userInitiated) {
                    try MacApplicationPort.shared.botDelete(botID: botID)
                }.value
                selectedBot = nil
                notice = MacBotL10n.removedBotNotice(locale, botName)
                loadBots()
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

/// Direct AppKit `NSTextField` wrapped in Nola's rounded input surface, ensuring reliable
/// key-window focus and CJK/IME input while matching the macOS Liquid Glass card styling.
private struct MacBotAppKitTextField: View {
    @Binding var text: String
    var placeholder: String = ""
    var autoFocus: Bool = false
    var onSubmit: (() -> Void)? = nil
    @State private var isFocused = false

    var body: some View {
        MacBotRawAppKitTextField(
            text: $text,
            placeholder: placeholder,
            autoFocus: autoFocus,
            isFocused: $isFocused,
            onSubmit: onSubmit
        )
        .frame(height: 20)
        .padding(.horizontal, 11)
        .padding(.vertical, 7)
        .background(
            MacDesignColor.subtleFill,
            in: RoundedRectangle(cornerRadius: 9, style: .continuous)
        )
        .overlay(
            RoundedRectangle(cornerRadius: 9, style: .continuous)
                .strokeBorder(
                    isFocused ? MacDesignColor.brand.opacity(0.82) : MacDesignColor.controlOutline,
                    lineWidth: isFocused ? 1.5 : 1
                )
        )
        .animation(.easeOut(duration: 0.14), value: isFocused)
    }
}

private struct MacBotRawAppKitTextField: NSViewRepresentable {
    @Binding var text: String
    var placeholder: String = ""
    var autoFocus: Bool = false
    @Binding var isFocused: Bool
    var onSubmit: (() -> Void)? = nil

    final class ClickableTextField: NSTextField {
        override func mouseDown(with event: NSEvent) {
            if let window, !window.isKeyWindow {
                window.makeKeyAndOrderFront(nil)
            }
            window?.makeFirstResponder(self)
            super.mouseDown(with: event)
        }
    }

    final class Coordinator: NSObject, NSTextFieldDelegate {
        var parent: MacBotRawAppKitTextField
        var didAutoFocus = false

        init(parent: MacBotRawAppKitTextField) {
            self.parent = parent
        }

        func controlTextDidBeginEditing(_ obj: Notification) {
            if !parent.isFocused {
                parent.isFocused = true
            }
        }

        func controlTextDidEndEditing(_ obj: Notification) {
            if parent.isFocused {
                parent.isFocused = false
            }
        }

        func controlTextDidChange(_ obj: Notification) {
            guard let field = obj.object as? NSTextField else { return }
            if let editor = field.currentEditor() as? NSTextView, editor.hasMarkedText() {
                return
            }
            if parent.text != field.stringValue {
                parent.text = field.stringValue
            }
        }

        func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
            if commandSelector == #selector(NSResponder.insertNewline(_:)), !textView.hasMarkedText() {
                if let onSubmit = parent.onSubmit {
                    onSubmit()
                    return true
                }
            }
            return false
        }
    }

    func makeCoordinator() -> Coordinator { Coordinator(parent: self) }

    func makeNSView(context: Context) -> NSTextField {
        let field = ClickableTextField()
        field.delegate = context.coordinator
        field.placeholderString = placeholder
        field.stringValue = text
        field.isBordered = false
        field.isBezeled = false
        field.drawsBackground = false
        field.focusRingType = .none
        field.isEditable = true
        field.isSelectable = true
        field.usesSingleLineMode = true
        field.lineBreakMode = .byTruncatingTail
        field.font = .systemFont(ofSize: 13)
        field.textColor = .labelColor
        return field
    }

    func updateNSView(_ nsView: NSTextField, context: Context) {
        context.coordinator.parent = self
        nsView.placeholderString = placeholder
        let isComposing = (nsView.currentEditor() as? NSTextView)?.hasMarkedText() ?? false
        if !isComposing && nsView.stringValue != text {
            nsView.stringValue = text
        }
        if autoFocus && !context.coordinator.didAutoFocus {
            context.coordinator.didAutoFocus = true
            DispatchQueue.main.async {
                nsView.window?.makeKeyAndOrderFront(nil)
                nsView.window?.makeFirstResponder(nsView)
            }
        }
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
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
                    errorMessage: model.selectedUserInputSubmissionError,
                    draft: model.userInputDraft(for: request))
                    .id(request).disabled(model.resolvingUserInputWaits.contains(request))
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
                        let deadline = ContinuousClock.now + .milliseconds(400)
                        while ContinuousClock.now < deadline {
                            guard !Task.isCancelled else { return }
                            scrollController.reconcileLayout()
                            if scrollController.initialViewportReady { break }
                            do { try await Task.sleep(for: .milliseconds(16)) } catch { return }
                        }
                        guard !Task.isCancelled else { return }
                        scrollController.reconcileLayout()
                        scrollController.markInitialViewportRevealed()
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
            .foregroundStyle(.secondary)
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
                && (message.text.localizedCaseInsensitiveContains(model.transcriptSearchText)
                    || model.transcriptJournalMatchIDs.contains(message.id))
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
    private var botCopy: AppleBotText { AppleBotText(locale) }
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
                                        AppleExpertAvatar(name: agent.displayName, size: 28, tint: agentTint)
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(agent.displayName)
                                                .font(.system(size: 13, weight: isSelected ? .semibold : .medium))
                                                .foregroundStyle(.primary)
                                                .lineLimit(1)
                                            if !agent.description.isEmpty {
                                                Text(agent.displayDescription)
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
                                        Text(botCopy("advancedSettings"))
                                            .font(.subheadline.weight(.semibold))
                                            .foregroundStyle(.primary)
                                        Spacer()
                                        Text(botCopy("expertAdvancedSummary"))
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
            .onCoreChange([.models]) { refreshModelOptions() }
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
                        let promptCopyLabel = copiedPromptRoleID == role.id ? String(localized: "Copied") : String(localized: "Copy")
                        Button {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(role.prompt, forType: .string)
                            copiedPromptRoleID = role.id
                            DispatchQueue.main.asyncAfter(deadline: .now() + 1.5) {
                                if copiedPromptRoleID == role.id { copiedPromptRoleID = nil }
                            }
                        } label: {
                            Image(systemName: copiedPromptRoleID == role.id ? "checkmark" : "doc.on.doc")
                                .font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(copiedPromptRoleID == role.id ? MacDesignColor.success : .secondary)
                                .frame(width: 24, height: 24)
                                .contentShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                        }
                        .buttonStyle(.plain)
                        .help(promptCopyLabel)
                        .accessibilityLabel(promptCopyLabel)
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

extension Notification.Name {
    static let macBotDidSave = Notification.Name("NolaMacBotDidSave")
}

private struct MacBotSettingsDraft: Equatable {
    var name = ""
    var description = ""
    var color: AppleExpertBubbleColor = .blue
    var avatarImage: String?
    var workspace = ""
    var backend = ""
    var model = ""
    var reasoningEffort = ""
    var permissionProfile = ""
    var enabled = true
    var mobileAccessible = false
    var capabilities = AppleBotCapabilities()
    var tags: [String] = []
    var tagInput = ""

    init(_ bot: MacBotRecord? = nil) {
        guard let bot else { return }
        name = bot.name
        description = bot.description
        color = bot.avatar_color.flatMap(AppleExpertBubbleColor.init(rawValue:)) ?? .deterministic(for: bot.id)
        avatarImage = bot.avatar_image
        workspace = bot.workspace_path
        backend = bot.execution_backend ?? ""
        model = bot.model_override ?? ""
        reasoningEffort = bot.reasoning_effort ?? ""
        permissionProfile = bot.permission_profile ?? ""
        enabled = bot.enabled
        mobileAccessible = bot.isMobileAccessible
        capabilities = bot.capabilities ?? AppleBotCapabilities()
        tags = bot.resolvedTags
    }
}

private struct MacBotDocumentStats: View {
    let text: String
    @Environment(\.locale) private var locale
    @State private var stats: (lines: Int, chars: Int)?

    var body: some View {
        Text(stats.map { AppleBotText(locale)("linesChars", ["lines": String($0.lines), "chars": String($0.chars)]) } ?? " ")
            .font(.system(size: 11).monospacedDigit())
            .foregroundStyle(.secondary)
            .task(id: text) {
                // Avoid scanning the whole document on every keystroke or focus change.
                if stats != nil { try? await Task.sleep(for: .milliseconds(160)) }
                guard !Task.isCancelled else { return }
                let value = await Task.detached(priority: .utility) { [text] in
                    let lines = text.isEmpty ? 0 : text.utf8.reduce(1) { $1 == 10 ? $0 + 1 : $0 }
                    return (lines, text.count)
                }.value
                if !Task.isCancelled { stats = value }
            }
    }
}

struct MacBotDocumentReview: View {
    let doc: AppleBotWorkspaceDocs.Document
    let latest: String
    @Binding var draft: String
    let onResolve: (Bool) -> Void
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @State private var confirmDiscard = false
    private var botCopy: AppleBotText { AppleBotText(locale) }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(verbatim: doc.rawValue).font(.title2.weight(.semibold))
            Text(botCopy("reviewConflict", ["doc": doc.rawValue])).foregroundStyle(.secondary)
            Text(botCopy("latest")).font(.headline)
            MacInspectorDocumentEditor(
                text: .constant(latest), placeholder: "", minHeight: 108,
                isMonospaced: true, isEditable: false, fillsHeight: true
            )
            Text(botCopy("unsaved")).font(.headline)
            MacInspectorDocumentEditor(
                text: $draft, placeholder: "", minHeight: 108, isMonospaced: true, fillsHeight: true
            )
            HStack(spacing: 10) {
                Button(botCopy("useLatest"), role: .destructive) { confirmDiscard = true }
                    .buttonStyle(MacActionButtonStyle())
                Spacer()
                Button(botCopy("cancel")) { dismiss() }
                    .keyboardShortcut(.cancelAction)
                    .buttonStyle(MacActionButtonStyle())
                Button(botCopy("continueEditing")) { onResolve(true) }
                    .buttonStyle(.nolaProminent)
            }
        }
        .padding(20)
        .frame(minWidth: 550, idealWidth: 680, minHeight: 420, idealHeight: 550)
        .background(MacPageBackground())
        .confirmationDialog(botCopy("discardDocs"), isPresented: $confirmDiscard, titleVisibility: .visible) {
            Button(botCopy("discard"), role: .destructive) { onResolve(false) }
            Button(botCopy("cancel"), role: .cancel) {}
        }
    }
}

private struct MacBotFilter {
    var searchQuery = ""
    var filterMobileOnly = false
    var filterTag: String?

    func matching(_ bots: [MacBotRecord]) -> [MacBotRecord] {
        let needle = searchQuery.trimmingCharacters(in: .whitespacesAndNewlines)
        if needle.isEmpty && !filterMobileOnly && filterTag == nil { return bots }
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
}

private struct MacBotDirectory: View {
    let bots: [MacBotRecord]
    let selectedID: String?
    let isCreating: Bool
    let loading: Bool
    @Binding var filter: MacBotFilter
    let onSelect: (String?) -> Void
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    private var botCopy: AppleBotText { AppleBotText(locale) }

    var body: some View {
        let visibleBots = filter.matching(bots)
        let allTags = Array(Set(bots.flatMap(\.resolvedTags))).sorted()
        VStack(alignment: .leading, spacing: 10) {
            Button {
                onSelect(nil)
            } label: {
                Label(botCopy("newBot"), systemImage: "plus")
                    .font(.system(size: 13, weight: .semibold))
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.nolaProminent)
            .accessibilityIdentifier("mac-bot-create")

            if !bots.isEmpty {
                AppleExpertDirectorySearchBar(
                    query: $filter.searchQuery,
                    placeholder: botCopy("searchBots"),
                    clearLabel: String(localized: "Clear search")
                )
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        Button {
                            filter.filterMobileOnly.toggle()
                        } label: {
                            Label(botCopy("mobileFilter"), systemImage: "iphone")
                                .font(.system(size: 11, weight: .medium))
                                .padding(.horizontal, 8)
                                .padding(.vertical, 4)
                                .background(filter.filterMobileOnly ? Color.accentColor.opacity(0.18) : MacDesignColor.subtleFill, in: Capsule())
                                .foregroundStyle(filter.filterMobileOnly ? Color.accentColor : .secondary)
                        }
                        .buttonStyle(.plain)

                        ForEach(allTags, id: \.self) { tag in
                            let active = filter.filterTag == tag
                            Button {
                                filter.filterTag = active ? nil : tag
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
                    if visibleBots.isEmpty && !isCreating && !loading {
                        Text(bots.isEmpty ? botCopy("emptyNoBots") : botCopy("emptyFiltered"))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .padding(10)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(MacDesignColor.subtleFill.opacity(0.6), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                    ForEach(visibleBots) { bot in
                        let isSelected = !isCreating && selectedID == bot.id
                        let tint = bot.avatar_color.flatMap(AppleExpertBubbleColor.init(rawValue:)) ?? AppleExpertBubbleColor.deterministic(for: bot.id)
                        Button { onSelect(bot.id) } label: {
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
                                        if !bot.enabled {
                                            Image(systemName: "pause.circle")
                                                .foregroundStyle(.secondary)
                                                .accessibilityLabel(botCopy("paused"))
                                        }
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
        .onChange(of: allTags) { _, tags in
            if let tag = filter.filterTag, !tags.contains(tag) { filter.filterTag = nil }
        }
    }
}

/// Dedicated top-level Long-lived Bot center with per-bot workspace (`soul.md` / `agents.md` / `memory.md`),
/// tags, and host-side mobile client access authorization.
struct MacBotsCenterView: View {
    let port: MacApplicationPort
    var onOpenConversation: ((String) -> Void)? = nil

    private enum DetailTab: String, CaseIterable, Identifiable {
        case overview = "Overview"
        case soul = "soul.md"
        case agents = "agents.md"
        case memory = "memory.md"
        var id: String { rawValue }
    }

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    private var botCopy: AppleBotText { AppleBotText(locale) }
    @State private var nameFocusRequest = 0
    @State private var bots: [MacBotRecord] = []
    @State private var models: [AppleCanonicalModelProfile] = []
    private enum Destination { case create, existing(String), start, conversation(String) }
    private struct DocumentChange: Identifiable {
        let doc: AppleBotWorkspaceDocs.Document
        let latest: String
        var id: String { doc.rawValue }
    }
    @State private var pendingDestination: Destination?
    @State private var selectionVersion = 0
    @State private var selectedBot: MacBotRecord?
    @State private var docs = AppleBotWorkspaceDocs()
    @State private var docDrafts = AppleBotWorkspaceDocs()
    @State private var recentConversations: [MacBotRecentConversation] = []
    @State private var conversationCount = 0
    @State private var activeTab: DetailTab = .overview
    @State private var isCreating = false
    @State private var isBusy = true
    @State private var hoveredRecentConvID: String?
    @State private var confirmsDelete = false
    @State private var notice: String?
    @State private var errorMessage: String?

    @State private var form = MacBotSettingsDraft()
    @State private var savedForm = MacBotSettingsDraft()
    @State private var conflict: DocumentChange?
    @State private var confirmRevert = false

    @State private var filter = MacBotFilter()
    @State private var showsBotAdvanced = false

    private var hasDocEdits: Bool { docs != docDrafts }
    private var hasSettingsEdits: Bool { form != savedForm }
    private var activeDocument: AppleBotWorkspaceDocs.Document? {
        AppleBotWorkspaceDocs.Document(rawValue: activeTab.rawValue)
    }
    private var activeDocDirty: Bool {
        activeDocument.map { docDrafts.changed($0, since: docs) } ?? false
    }

    private func documentBinding(_ doc: AppleBotWorkspaceDocs.Document) -> Binding<String> {
        Binding(get: { docDrafts[doc] }, set: { docDrafts[doc] = $0 })
    }

    var body: some View {
        HStack(spacing: 0) {
            MacBotDirectory(
                bots: bots, selectedID: selectedBot?.id, isCreating: isCreating,
                loading: isBusy, filter: $filter
            ) { id in
                requestDestination(id.map(Destination.existing) ?? .create)
            }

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
                        AppleBotAvatarBadge(
                            bot: AppleBotReplyIdentity(id: selectedBot?.id ?? "new", name: form.name,
                                                       avatarColor: form.color.rawValue, avatarImage: form.avatarImage),
                            size: 42
                        )
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 8) {
                                Text(isCreating ? botCopy("newLongLivedBot") : (form.name.isEmpty ? (selectedBot?.name ?? botCopy("newBot")) : form.name))
                                    .font(.title3.weight(.semibold))
                                if let bot = selectedBot {
                                    Text(bot.isMobileAccessible ? botCopy("mobileEnabled") : botCopy("hostOnly"))
                                        .font(.system(size: 10.5, weight: .semibold))
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 2)
                                        .background(
                                            (bot.isMobileAccessible ? Color.green : Color.secondary).opacity(0.16),
                                            in: Capsule()
                                        )
                                        .foregroundStyle(bot.isMobileAccessible ? Color.green : .secondary)
                                    if conversationCount > 0 {
                                        Text(botCopy("chatsCount", ["n": String(conversationCount)]))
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
                                requestDestination(.start)
                            } label: {
                                Label(bot.enabled ? botCopy("startChat") : botCopy("paused"), systemImage: "bubble.left.and.bubble.right")
                            }
                            .buttonStyle(.nolaProminent)
                            .disabled(isBusy || !bot.enabled)

                            Button {
                                NSWorkspace.shared.activateFileViewerSelecting([URL(fileURLWithPath: bot.workspace_path)])
                            } label: {
                                Label(botCopy("finder"), systemImage: "folder")
                            }
                            .buttonStyle(MacActionButtonStyle())
                        }
                    }

                    if !isCreating && selectedBot != nil {
                        Picker(String(), selection: $activeTab) {
                            ForEach(DetailTab.allCases) { tab in
                                let dirty = AppleBotWorkspaceDocs.Document(rawValue: tab.rawValue)
                                    .map { docDrafts.changed($0, since: docs) } ?? hasSettingsEdits
                                let baseLabel = tab == .overview ? botCopy("overview") : tab.rawValue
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
                                    Text(botCopy("identity"))
                                        .font(.callout.weight(.semibold))
                                        .foregroundStyle(.primary)

                                    VStack(alignment: .leading, spacing: 5) {
                                        Text(botCopy("botName"))
                                            .font(.callout.weight(.medium))
                                            .foregroundStyle(.primary)
                                        MacBotAppKitTextField(
                                            text: $form.name,
                                            placeholder: botCopy("botNamePlaceholder"),
                                            focusRequest: isCreating ? nameFocusRequest : nil
                                        )
                                    }

                                    VStack(alignment: .leading, spacing: 5) {
                                        Text(botCopy("botRole"))
                                            .font(.callout.weight(.medium))
                                            .foregroundStyle(.primary)
                                        MacBotAppKitTextField(
                                            text: $form.description,
                                            placeholder: botCopy("roleExample")
                                        )
                                        Text(botCopy("roleHint"))
                                            .font(.callout)
                                            .foregroundStyle(.primary)
                                            .fixedSize(horizontal: false, vertical: true)
                                    }

                                    VStack(alignment: .leading, spacing: 8) {
                                        Text(botCopy("accentColor"))
                                            .font(.callout.weight(.medium))
                                            .foregroundStyle(.primary)
                                        HStack(spacing: 12) {
                                            AppleBotAvatarBadge(
                                                bot: AppleBotReplyIdentity(
                                                    id: selectedBot?.id ?? "draft",
                                                    name: form.name.isEmpty ? "Bot" : form.name,
                                                    avatarColor: form.color.rawValue,
                                                    avatarImage: form.avatarImage
                                                ),
                                                size: 44
                                            )
                                            VStack(alignment: .leading, spacing: 6) {
                                                HStack(spacing: 8) {
                                                    Button {
                                                        pickBotAvatarImage()
                                                    } label: {
                                                        Label(
                                                            form.avatarImage == nil ? botCopy("uploadAvatar") : botCopy("changeAvatar"),
                                                            systemImage: "photo.badge.plus"
                                                        )
                                                    }
                                                    .buttonStyle(MacActionButtonStyle())
                                                    if form.avatarImage != nil {
                                                        Button(botCopy("clearAvatar")) {
                                                            form.avatarImage = nil
                                                        }
                                                        .buttonStyle(MacActionButtonStyle())
                                                    }
                                                }
                                                AppleBadgeFlowLayout(spacing: 4) {
                                                    ForEach(AppleExpertBubbleColor.allCases) { swatch in
                                                        let isSelected = form.color == swatch
                                                        let swatchAccent = swatch.accent(colorScheme)
                                                        Button { form.color = swatch } label: {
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
                                    Text(botCopy("hostMobileAccess"))
                                        .font(.callout.weight(.semibold))
                                        .foregroundStyle(.primary)
                                    Toggle(botCopy("allowMobileToggle"), isOn: $form.mobileAccessible)
                                        .toggleStyle(.macSwitch)
                                    Text(botCopy("allowMobileHint"))
                                        .font(.callout)
                                        .foregroundStyle(.primary)
                                }
                                .padding(16)
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 1))

                                AppleBotCapabilitiesEditor(value: $form.capabilities) {
                                    let id = selectedBot?.id
                                    return try await Task.detached(priority: .utility) {
                                        try port.botCapabilityCatalog(botID: id)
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
                                            Text(botCopy("advancedSettings"))
                                                .font(.subheadline.weight(.semibold))
                                                .foregroundStyle(.primary)
                                            Spacer()
                                            if selectedModelMissing && !showsBotAdvanced {
                                                missingModelWarning
                                            } else {
                                                Text(botCopy("botAdvancedSummary"))
                                                    .font(.caption)
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                            }
                                        }
                                        .padding(.vertical, 2)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                        .contentShape(Rectangle())
                                    }
                                    .buttonStyle(.plain)

                                    if showsBotAdvanced {
                                        Divider()

                                        VStack(alignment: .leading, spacing: 6) {
                                            Text(botCopy("tagsLabel"))
                                                .font(.callout.weight(.medium))
                                                .foregroundStyle(.primary)
                                            HStack(spacing: 6) {
                                                MacBotAppKitTextField(
                                                    text: $form.tagInput,
                                                    placeholder: botCopy("addTagPlaceholder"),
                                                    onSubmit: { appendTag() }
                                                )
                                                Button(botCopy("add")) { appendTag() }
                                                    .buttonStyle(MacActionButtonStyle())
                                                    .disabled(form.tagInput.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                            }
                                            if !form.tags.isEmpty {
                                                AppleBadgeFlowLayout(spacing: 6) {
                                                    ForEach(form.tags, id: \.self) { tag in
                                                        HStack(spacing: 4) {
                                                            Text("#\(tag)").font(.caption.weight(.medium))
                                                            Button {
                                                                form.tags.removeAll { $0 == tag }
                                                            } label: {
                                                                Image(systemName: "xmark")
                                                                    .font(.system(size: 9, weight: .bold))
                                                                    .foregroundStyle(.secondary)
                                                            }
                                                            .buttonStyle(.plain)
                                                            .accessibilityLabel(String(localized: "Remove"))
                                                        }
                                                        .padding(.horizontal, 8)
                                                        .padding(.vertical, 3)
                                                        .background(MacDesignColor.subtleFill, in: Capsule())
                                                    }
                                                }
                                            }
                                        }

                                        VStack(alignment: .leading, spacing: 5) {
                                            Text(botCopy("workspacePath"))
                                                .font(.callout.weight(.medium))
                                                .foregroundStyle(.primary)
                                            MacBotAppKitTextField(
                                                text: $form.workspace,
                                                placeholder: "~/.nola/bots/..."
                                            )
                                        }

                                        HStack(spacing: 12) {
                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(botCopy("executionEngine"))
                                                    .font(.callout.weight(.medium))
                                                    .foregroundStyle(.primary)
                                                Picker(botCopy("executionEngine"), selection: $form.backend) {
                                                    Text("Nola (Default)").tag("")
                                                    Text(verbatim: "Codex").tag("codex")
                                                    Text(verbatim: "Claude Code").tag("claude_code")
                                                    Text(verbatim: "Antigravity CLI").tag("antigravity")
                                                    Text(verbatim: "OpenCode").tag("opencode")
                                                    Text(verbatim: "DeepSeek Harness").tag("dsh")
                                                    Text(verbatim: "Cursor Agent").tag("cursor_agent")
                                                    Text(verbatim: "Kimi Code").tag("kimi_code")
                                                    Text(verbatim: "Qwen Code").tag("qwen_code")
                                                    Text(verbatim: "GitHub Copilot CLI").tag("copilot_cli")
                                                    Text(verbatim: "Goose").tag("goose")
                                                }
                                                .labelsHidden()
                                                .frame(maxWidth: .infinity, alignment: .leading)
                                            }

                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(botCopy("modelOverride"))
                                                    .font(.callout.weight(.medium))
                                                    .foregroundStyle(.primary)
                                                if form.backend.isEmpty {
                                                    modelPicker
                                                } else {
                                                    MacBotAppKitTextField(
                                                        text: $form.model,
                                                        placeholder: botCopy("modelPlaceholder")
                                                    )
                                                }
                                            }
                                        }

                                        HStack(spacing: 12) {
                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(botCopy("reasoningEffort"))
                                                    .font(.callout.weight(.medium))
                                                    .foregroundStyle(.primary)
                                                Picker(botCopy("reasoningEffort"), selection: $form.reasoningEffort) {
                                                    Text(botCopy("automatic")).tag("")
                                                    Text(String(localized: "reasoning.effort.none", table: "Reasoning")).tag("none")
                                                    Text(String(localized: "reasoning.effort.minimal", table: "Reasoning")).tag("minimal")
                                                    Text(String(localized: "reasoning.effort.low", table: "Reasoning")).tag("low")
                                                    Text(String(localized: "reasoning.effort.medium", table: "Reasoning")).tag("medium")
                                                    Text(String(localized: "reasoning.effort.high", table: "Reasoning")).tag("high")
                                                    Text(String(localized: "reasoning.effort.xhigh", table: "Reasoning")).tag("xhigh")
                                                    Text(String(localized: "reasoning.effort.max", table: "Reasoning")).tag("max")
                                                }
                                                .labelsHidden()
                                            }

                                            VStack(alignment: .leading, spacing: 5) {
                                                Text(botCopy("permissionProfile"))
                                                    .font(.callout.weight(.medium))
                                                    .foregroundStyle(.primary)
                                                Picker(botCopy("permissionProfile"), selection: $form.permissionProfile) {
                                                    Text(botCopy("inheritHostDefault")).tag("")
                                                    ForEach(MacPermissionMode.allCases) { mode in
                                                        Text(mode.title).tag(mode.permissionProfile)
                                                    }
                                                }
                                                .labelsHidden()
                                            }
                                        }

                                        Toggle(botCopy("enabled"), isOn: $form.enabled)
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
                                Button(botCopy("removeBot"), role: .destructive) {
                                    confirmsDelete = true
                                }
                                .buttonStyle(MacActionButtonStyle())
                                .disabled(isBusy)
                            }
                            Spacer()
                            Button(botCopy("saveBot")) {
                                saveBot()
                            }
                            .buttonStyle(.nolaProminent)
                            .keyboardShortcut("s", modifiers: [.command])
                            .disabled(isBusy || !hasSettingsEdits || form.name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    } else {
                        HStack(spacing: 8) {
                            Text(activeTab.rawValue)
                                .font(.system(size: 13, weight: .semibold, design: .monospaced))
                            if let doc = activeDocument { MacBotDocumentStats(text: docDrafts[doc]).id(doc) }
                            Spacer()
                            if activeDocDirty {
                                Text(botCopy("unsaved"))
                                    .font(.caption.weight(.medium))
                                    .foregroundStyle(Color.orange)
                                Button(botCopy("revert")) {
                                    confirmRevert = true
                                }
                                .buttonStyle(MacActionButtonStyle())
                                .disabled(isBusy)
                            }
                            Button(botCopy("saveDoc", ["doc": activeTab.rawValue])) {
                                saveActiveDoc()
                            }
                            .buttonStyle(.nolaProminent)
                            .keyboardShortcut("s", modifiers: [.command])
                            .disabled(isBusy || !activeDocDirty)
                        }

                        if let doc = activeDocument {
                            MacInspectorDocumentEditor(
                                text: documentBinding(doc),
                                placeholder: botCopy(doc == .soul ? "soulPlaceholder" : doc == .agents ? "agentsPlaceholder" : "memoryPlaceholder"),
                                minHeight: 150, isMonospaced: true, isEditable: !isBusy, fillsHeight: true
                            )
                            .id(doc)
                            .accessibilityLabel(doc.rawValue)
                        }
                    }
                } else if isBusy {
                    ProgressView()
                        .controlSize(.small)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    VStack(spacing: 10) {
                        Image(systemName: "person.crop.rectangle.stack")
                            .font(.system(size: 28))
                            .foregroundStyle(.secondary)
                        Text(botCopy("selectPrompt"))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .padding(16)
            .frame(minWidth: 340, maxHeight: .infinity, alignment: .topLeading)
        }
        .disabled(isBusy)
        .background(MacPageBackground())
        .sheet(item: $conflict) { change in
            MacBotDocumentReview(doc: change.doc, latest: change.latest, draft: documentBinding(change.doc)) { keepDraft in
                docs[change.doc] = change.latest
                if !keepDraft { docDrafts[change.doc] = change.latest }
                conflict = nil
            }
        }
        .confirmationDialog(botCopy("discardDocs"), isPresented: $confirmRevert, titleVisibility: .visible) {
            Button(botCopy("discard"), role: .destructive) {
                if let doc = activeDocument { docDrafts[doc] = docs[doc] }
            }
            Button(botCopy("cancel"), role: .cancel) {}
        }
        .confirmationDialog(botCopy("discardTitle"), isPresented: Binding(
            get: { pendingDestination != nil },
            set: { if !$0 { pendingDestination = nil } }
        ), titleVisibility: .visible, presenting: pendingDestination) { destination in
            Button(botCopy("discard"), role: .destructive) { openDestination(destination) }
            Button(String(localized: "Cancel"), role: .cancel) {}
        }
        .confirmationDialog(
            botCopy("removeConfirmTitle"),
            isPresented: $confirmsDelete,
            titleVisibility: .visible
        ) {
            Button(botCopy("removeBot"), role: .destructive) {
                if let bot = selectedBot { deleteBot(bot) }
            }
            Button(String(localized: "Cancel"), role: .cancel) {}
        } message: {
            Text(botCopy("removeConfirmMessage"))
        }
        .task { if selectedBot == nil && !isCreating { loadBots() } }
        .task { await loadModels() }
        .onCoreChange([.agents, .models]) { followCore() }
    }

    private func requestDestination(_ destination: Destination) {
        guard !isBusy else { return }
        if case .existing(let id) = destination, id == selectedBot?.id { return }
        if case .create = destination, isCreating {
            nameFocusRequest &+= 1
            return
        }
        if hasDocEdits || hasSettingsEdits {
            pendingDestination = destination
        } else {
            openDestination(destination)
        }
    }

    private func openDestination(_ destination: Destination) {
        switch destination {
        case .start:
            if let bot = selectedBot, bot.enabled { startBotConversation(bot) }
        case .conversation(let id): onOpenConversation?(id)
        case .existing(let id):
            selectBot(id)
        case .create:
            selectionVersion &+= 1
            docs = AppleBotWorkspaceDocs()
            docDrafts = docs
            recentConversations = []
            conversationCount = 0
            isCreating = true
            selectedBot = nil
            activeTab = .overview
            form = MacBotSettingsDraft()
            savedForm = form
            showsBotAdvanced = false
            notice = nil
            errorMessage = nil
            nameFocusRequest &+= 1
        }
    }

    private func appendTag() {
        let parts = form.tagInput.split(whereSeparator: { $0 == "," || $0 == "，" }).map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
        for part in parts where !form.tags.contains(where: { $0.caseInsensitiveCompare(part) == .orderedSame }) {
            form.tags.append(String(part.prefix(32)))
        }
        form.tagInput = ""
    }

    private func loadBots() {
        isBusy = true
        Task {
            do {
                let list = try await Task.detached(priority: .userInitiated) {
                    try port.botsList()
                }.value
                bots = list
                isBusy = false
                if let targetID = list.first?.id, !isCreating && selectedBot == nil {
                    selectBot(targetID)
                }
            } catch {
                errorMessage = error.localizedDescription
                isBusy = false
            }
        }
    }

    /// The same catalog a conversation chooses from. A removed choice stays visible.
    private var modelPicker: some View {
        VStack(alignment: .leading, spacing: 5) {
            Picker(botCopy("modelOverride"), selection: $form.model) {
                Text(botCopy("followDefault")).tag("")
                if !form.model.isEmpty, !models.contains(where: { $0.id == form.model }) {
                    Text(verbatim: form.model).tag(form.model)
                }
                ForEach(models, id: \.id) { model in
                    Text(verbatim: model.displayName).tag(model.id)
                }
            }
            .labelsHidden()
            .frame(maxWidth: .infinity, alignment: .leading)
            if selectedModelMissing { missingModelWarning }
        }
    }

    private var selectedModelMissing: Bool {
        guard let selectedBot, let current = bots.first(where: { $0.id == selectedBot.id }) else { return false }
        return current.model_missing == true && form.model == current.model_override
    }

    private var missingModelWarning: some View {
        Label(botCopy("missingModel"), systemImage: "exclamationmark.triangle")
            .font(.callout)
            .foregroundStyle(.primary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private func loadModels() async {
        let loaded = await Task.detached(priority: .userInitiated) { try? port.listModelProfiles() }.value
        guard let loaded, !Task.isCancelled else { return }
        models = loaded.filter { $0.enabled && $0.deletedAtMs == nil }
    }

    /// Another module changed a Bot or a model. Update the list in place and the
    /// open Bot only while it has no edits to keep.
    private func followCore() {
        let version = selectionVersion
        let openID = selectedBot?.id
        Task {
            await loadModels()
            let latest = await Task.detached(priority: .userInitiated) { () -> ([MacBotRecord], MacBotDetailResponse?)? in
                guard let list = try? port.botsList() else { return nil }
                guard let openID, list.contains(where: { $0.id == openID }) else { return (list, nil) }
                return (list, try? port.botGet(botID: openID))
            }.value
            guard let latest else { return }
            bots = latest.0
            guard let detail = latest.1, version == selectionVersion, !isBusy, !isCreating,
                  selectedBot?.id == openID, !hasSettingsEdits, !hasDocEdits else { return }
            selectedBot = detail.bot
            docs = detail.docs
            docDrafts = detail.docs
            recentConversations = detail.recent_conversations ?? []
            conversationCount = detail.conversation_count ?? recentConversations.count
            form = MacBotSettingsDraft(detail.bot)
            savedForm = form
        }
    }

    private func selectBot(_ id: String) {
        selectionVersion &+= 1
        isBusy = true
        let version = selectionVersion
        errorMessage = nil
        Task {
            defer { if version == selectionVersion { isBusy = false } }
            do {
                let detail = try await Task.detached(priority: .userInitiated) {
                    try port.botGet(botID: id)
                }.value
                guard version == selectionVersion else { return }
                isCreating = false
                activeTab = .overview
                selectedBot = detail.bot
                docs = detail.docs
                docDrafts = detail.docs
                recentConversations = detail.recent_conversations ?? []
                conversationCount = detail.conversation_count ?? recentConversations.count
                form = MacBotSettingsDraft(detail.bot)
                savedForm = form
                showsBotAdvanced = detail.bot.model_missing == true
                notice = nil
            } catch {
                guard version == selectionVersion else { return }
                errorMessage = error.localizedDescription
            }
        }
    }

    private func saveBot() {
        guard !isBusy, hasSettingsEdits else { return }
        let ws = form.workspace.trimmingCharacters(in: .whitespacesAndNewlines)
        if let bot = selectedBot, hasDocEdits, !ws.isEmpty && ws != bot.workspace_path {
            errorMessage = botCopy("docWorkspace")
            return
        }
        appendTag()
        isBusy = true
        errorMessage = nil
        notice = nil
        let targetID = selectedBot?.id
        let revision = selectedBot?.updated_at_ms
        let submission = form
        Task {
            defer { isBusy = false }
            do {
                let detail = try await Task.detached(priority: .userInitiated) {
                    try port.botUpsert(
                        id: targetID,
                        name: submission.name.trimmingCharacters(in: .whitespacesAndNewlines),
                        description: submission.description.trimmingCharacters(in: .whitespacesAndNewlines),
                        avatarColor: submission.color.rawValue,
                        avatarImage: submission.avatarImage,
                        workspacePath: ws.isEmpty ? nil : ws,
                        executionBackend: submission.backend,
                        modelOverride: submission.model.trimmingCharacters(in: .whitespacesAndNewlines),
                        reasoningEffort: submission.reasoningEffort,
                        permissionProfile: submission.permissionProfile,
                        enabled: submission.enabled,
                        mobileAccessible: submission.mobileAccessible,
                        tags: submission.tags, capabilities: submission.capabilities,
                        expectedUpdatedAtMs: revision
                    )
                }.value
                isCreating = false
                selectedBot = detail.bot
                docs.refresh(detail.docs, drafts: &docDrafts)
                bots.removeAll { $0.id == detail.bot.id }
                bots.insert(detail.bot, at: 0)
                form = MacBotSettingsDraft(detail.bot)
                savedForm = form
                NotificationCenter.default.post(name: .macBotDidSave, object: detail.bot)
                notice = botCopy("savedBotNotice")
            } catch MacApplicationServiceError.rejected("bot_settings_changed") {
                errorMessage = botCopy("settingsChanged")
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
                Text(botCopy("recentConversations"))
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
                    requestDestination(.start)
                } label: {
                    Label(botCopy("startChat"), systemImage: "plus")
                        .font(.caption.weight(.medium))
                        .foregroundStyle(MacDesignColor.brand)
                }
                .buttonStyle(.plain)
                .disabled(isBusy || !bot.enabled)
            }

            if recentConversations.isEmpty {
                HStack(spacing: 10) {
                    Image(systemName: "bubble.left.and.bubble.right")
                        .font(.system(size: 14))
                        .foregroundStyle(.tertiary)
                    Text(botCopy("noRecentConversations"))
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
            requestDestination(.conversation(conv.conversation_id))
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
        guard !isBusy else { return }
        let panel = NSOpenPanel()
        panel.allowedContentTypes = [.image]
        panel.allowsMultipleSelection = false
        panel.canChooseDirectories = false
        let version = selectionVersion
        isBusy = true
        Task {
            defer { if selectionVersion == version { isBusy = false } }
            guard await panel.begin() == .OK, let url = panel.url else { return }
            errorMessage = nil
            let avatar = await Task.detached(priority: .userInitiated) {
                AppleInlineImage.avatarDataURL(file: url)
            }.value
            guard version == selectionVersion else { return }
            if let avatar { form.avatarImage = avatar }
            else { errorMessage = botCopy("photoFailed") }
        }
    }

    private func startBotConversation(_ bot: MacBotRecord) {
        isBusy = true
        errorMessage = nil
        let botID = bot.id
        Task {
            defer { isBusy = false }
            do {
                let resp = try await Task.detached(priority: .userInitiated) {
                    try port.botConversationCreate(botID: botID)
                }.value
                onOpenConversation?(resp.conversation_id)
            } catch MacApplicationServiceError.rejected("bot_paused") {
                errorMessage = botCopy("paused")
            } catch MacApplicationServiceError.rejected("bot_settings_changed") {
                errorMessage = botCopy("createFailed")
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func saveActiveDoc() {
        guard !isBusy, let bot = selectedBot, let doc = activeDocument, activeDocDirty else { return }
        isBusy = true
        errorMessage = nil
        notice = nil
        let botID = bot.id
        let docName = activeTab.rawValue
        let content = docDrafts[doc]
        let expected = docs[doc]
        Task {
            defer { isBusy = false }
            do {
                try await Task.detached(priority: .userInitiated) {
                    try port.botDocWrite(botID: botID, doc: docName, content: content, expected: expected)
                }.value
                guard selectedBot?.id == botID else { return }
                docs[doc] = content
                notice = botCopy("savedDocNotice", ["doc": docName])
            } catch MacApplicationServiceError.rejected("bot_document_changed") {
                do {
                    let latest = try await Task.detached(priority: .userInitiated) {
                        try port.botDocRead(botID: botID, doc: docName)
                    }.value
                    guard selectedBot?.id == botID else { return }
                    conflict = DocumentChange(doc: doc, latest: latest)
                } catch {
                    errorMessage = botCopy("docConflict", ["doc": docName])
                }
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
            do {
                try await Task.detached(priority: .userInitiated) {
                    try port.botDelete(botID: botID)
                }.value
                selectedBot = nil
                docs = AppleBotWorkspaceDocs()
                docDrafts = docs
                form = MacBotSettingsDraft()
                savedForm = form
                bots.removeAll { $0.id == botID }
                notice = botCopy("removedBotNotice", ["name": botName])
                isBusy = false
                if let first = filter.matching(bots).first ?? bots.first { selectBot(first.id) }
            } catch {
                isBusy = false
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
    var focusRequest: Int?
    var onSubmit: (() -> Void)? = nil
    @State private var isFocused = false

    var body: some View {
        MacBotRawAppKitTextField(
            text: $text,
            placeholder: placeholder,
            focusRequest: focusRequest,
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
    var focusRequest: Int?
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
        var lastFocusRequest: Int?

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
        if nsView.isEditable != context.environment.isEnabled {
            nsView.isEditable = context.environment.isEnabled
        }
        nsView.placeholderString = placeholder
        let isComposing = (nsView.currentEditor() as? NSTextView)?.hasMarkedText() ?? false
        if !isComposing && nsView.stringValue != text {
            nsView.stringValue = text
        }
        if let focusRequest, context.coordinator.lastFocusRequest != focusRequest, nsView.isEditable {
            context.coordinator.lastFocusRequest = focusRequest
            DispatchQueue.main.async { [weak nsView] in
                guard let nsView, nsView.isEditable else { return }
                nsView.window?.makeFirstResponder(nsView)
            }
        }
    }
}

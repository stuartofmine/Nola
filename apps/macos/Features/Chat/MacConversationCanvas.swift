// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Composes transcript, readiness, permission, user-input, and composer surfaces.

import Observation
import SwiftUI
import UniformTypeIdentifiers

@MainActor @Observable
private final class MacTranscriptScrollTrigger { var token: Int = 0 }

private struct MacCanvasStack<Content: View>: View {
    let spacing: CGFloat
    @ViewBuilder let content: () -> Content
    var body: some View { VStack(spacing: spacing, content: content) }
}

struct MacConversationCanvas: View {
    @Bindable var model: MacWorkspaceModel
    var composerFocused: FocusState<Bool>.Binding
    var composerFocusRequest: Int
    var showsComposer: Bool
    var expertWorkspace: MacAgentRoomWorkspace?
    var modelSetupRequired: Bool
    let hostNotice: AppleHostConnectionNotice?
    let checkHost: () -> Void
    var conversationControls, leadingComposerControls, trailingComposerControls, modelControls: AnyView
    var onCommand: (ComposerCommand, String) -> Void
    var quotedMessage: MacComposerQuotedMessage? = nil
    var onDismissQuote: ((MacComposerQuotedMessage) -> Void)? = nil

    @State private var localComposerFocusRequest = 0
    @State private var selectionRange: NSRange?
    @State private var composing = false
    @State private var caretRequest: AppleMentionEditor.Caret?
    @State private var pendingExpertReintroduction: ExpertMentionIntent?
    @State private var selectingExpertID: String?
    @State private var highlightedExpertID: String?
    @State private var dismissedExpertMention: String?
    @State private var expertMentionFailure: (conversationID: String, message: String)?
    @State private var viewportStore = MacTranscriptViewportStore()
    @State private var scrollTrigger: MacTranscriptScrollTrigger
    @State private var commandError: String?
    @State private var pendingCommand: UUID?
    @State private var highlightedCommand: String?
    @State private var dismissedCommand: String?
    @State private var slashCommandOutput: (title: String, output: String)?
    @State private var showsCommandHelp = false
    @State private var isCanvasDropTargeted = false
    @State private var composerActions: MacComposerActionSink

    private var mentions: [AppleDraftMention] { model.draftMentions(model.selectedComposerState.conversationID) }
    private var currentQuery: ExpertMentionQuery? {
        guard !composing else { return nil }
        let text = model.selectedComposerState.draft
        return .atCaret(in: text, selection: selectionRange ?? NSRange(location: text.utf16.count, length: 0), mentions: mentions)
    }
    private struct ExpertMentionIntent {
        let query: ExpertMentionQuery
        let agent: MacPersistentAgent
        let owner, draft: String
        let persisted: Bool
    }

    init(
        model: MacWorkspaceModel, composerFocused: FocusState<Bool>.Binding,
        composerFocusRequest: Int = 0, showsComposer: Bool = true,
        sendToExperts: (() -> Void)? = nil, expertWorkspace: MacAgentRoomWorkspace? = nil,
        modelSetupRequired: Bool = false,
        hostNotice: AppleHostConnectionNotice? = nil, checkHost: @escaping () -> Void = {},
        conversationControls: AnyView = AnyView(EmptyView()), leadingComposerControls: AnyView = AnyView(EmptyView()),
        trailingComposerControls: AnyView = AnyView(EmptyView()), modelControls: AnyView = AnyView(EmptyView()),
        quotedMessage: MacComposerQuotedMessage? = nil, onDismissQuote: ((MacComposerQuotedMessage) -> Void)? = nil,
        consumeQuoteForSend: ((String) -> String?)? = nil,
        onCommand: @escaping (ComposerCommand, String) -> Void = { _, _ in }
    ) {
        self.model = model; self.composerFocused = composerFocused; self.composerFocusRequest = composerFocusRequest
        self.showsComposer = showsComposer; self.expertWorkspace = expertWorkspace
        self.hostNotice = hostNotice; self.checkHost = checkHost
        self.modelSetupRequired = modelSetupRequired; self.conversationControls = conversationControls
        self.leadingComposerControls = leadingComposerControls; self.trailingComposerControls = trailingComposerControls
        self.modelControls = modelControls; self.quotedMessage = quotedMessage
        self.onDismissQuote = onDismissQuote; self.onCommand = onCommand
        let scrollTrigger = MacTranscriptScrollTrigger()
        _scrollTrigger = State(initialValue: scrollTrigger)
        _composerActions = State(initialValue: MacComposerActionSink { action in
            switch action {
            case .updateDraft(let cid, let draft): model.setDraft(draft, conversationID: cid); return true
            case .replaceDraft(let cid, let expected, let revision, let value):
                guard model.selectedConversationID == cid, model.draft == expected,
                      model.draftRevision(for: cid) == revision, model.draftMentions(cid).isEmpty,
                      value.isEmpty || model.selectedComposerState.attachments.isEmpty else { return false }
                model.setDraft(value, conversationID: cid)
                return true
            case .submitQueued(let cid, let item, let acknowledged):
                guard model.submitQueuedText(item, conversationID: cid, acknowledged: acknowledged) else { return false }
                scrollTrigger.token &+= 1
                return true
            case .submit(let cid):
                guard model.selectedConversationID == cid, model.selectedComposerState.canSend else { return false }
                if model.draft.hasPrefix("//") {
                    let shifted = AppleDraftMention.replacing(model.draftMentions(cid), range: NSRange(location: 0, length: 1), with: "")
                    model.setDraft(String(model.draft.dropFirst()), conversationID: cid, mentions: shifted)
                }
                if let prefix = consumeQuoteForSend?(cid), !prefix.isEmpty {
                    let shifted = AppleDraftMention.replacing(model.draftMentions(cid), range: NSRange(location: 0, length: 0), with: prefix)
                    model.setDraft(prefix + model.draft, conversationID: cid, mentions: shifted)
                }
                if !model.draftMentions(cid).isEmpty {
                    guard let sendToExperts else { return false }
                    scrollTrigger.token &+= 1; sendToExperts(); return true
                }
                scrollTrigger.token &+= 1; model.send(); return true
            case .stop(let cid): return model.stopComposerRun(conversationID: cid)
            case .importFiles(let cid, let urls): model.importFiles(urls, conversationID: cid); return true
            case .importDroppedAttachments(let cid, let p): return model.importDroppedAttachments(p, conversationID: cid)
            case .importPasteboardAttachments(let cid, let pb): return model.importPasteboardAttachments(pb, conversationID: cid)
            case .removeAttachment(let cid, let id): return model.removeAttachment(attachmentID: id, conversationID: cid)
            case .dismissAttachmentImportNotice(let cid): model.dismissAttachmentImportNotice(conversationID: cid); return true
            case .selectReasoningPreference(let cid, let pref): return model.selectComposerReasoningPreference(pref, conversationID: cid)
            case .selectPermissionMode(let cid, let mode): return model.selectComposerPermissionMode(mode, conversationID: cid)
            case .setPlanMode(let cid, let enabled): return model.selectComposerPlanMode(enabled, conversationID: cid)
            case .reloadPermissionConfiguration(let cid): return model.reloadComposerPermissionConfiguration(conversationID: cid)
            }
        })
    }

    var body: some View {
        GeometryReader { viewport in
            VStack(spacing: 0) {
                MacCanvasStack(spacing: 0) {
                    VStack(spacing: 0) {
                        if model.isTranscriptSearchVisible {
                            MacConversationSearchBar(model: model).transition(.move(edge: .top).combined(with: .opacity))
                        }
                    }
                    .animation(.spring(response: 0.24, dampingFraction: 0.86), value: model.isTranscriptSearchVisible)
                    MacExecutionReadinessBanner(location: model.executionLocation)
                    if let expertWorkspace, expertWorkspace.conversationAssociation?.conversationID == model.selectedConversationID {
                        VStack(spacing: 0) {
                            MacUnifiedExpertTranscript(model: model, workspace: expertWorkspace, width: viewport.size.width, viewportStore: viewportStore)
                                .id(model.selectedConversationID)
                        }
                    } else if model.isSelectedConversationPendingLoad && model.selectedMessages.isEmpty {
                        // Only the model's delayed indicator owns the loading animation.
                        if model.isSelectedConversationLoading { MacConversationLoadingView() }
                        else { Color.clear }
                    } else if model.selectedMessages.isEmpty {
                        if modelSetupRequired && hostNotice == nil {
                            let setup = modelControls.frame(maxWidth: 520).padding(24)
                            ViewThatFits(in: .vertical) {
                                setup.fixedSize(horizontal: false, vertical: true)
                                ScrollView { setup }
                            }.frame(maxWidth: .infinity, maxHeight: .infinity)
                        } else {
                            MacEmptyConversationView { prompt in
                                if let owner = model.selectedConversationID {
                                    let prev = model.draft, next = ComposerSuggestion.inserting(prompt, into: prev)
                                    let snap = AppleMentionEditor.Snapshot(text: prev, mentions: model.draftMentions(owner), caret: selectionRange.map(NSMaxRange) ?? prev.utf16.count)
                                    if next != prev { model.setDraft(next, conversationID: owner, mentions: snap.mentions) }
                                    caretRequest = .init(location: next.utf16.count, before: next == prev ? nil : snap)
                                    selectionRange = NSRange(location: next.utf16.count, length: 0)
                                }
                                localComposerFocusRequest &+= 1; composerFocused.wrappedValue = true
                            }
                        }
                    } else {
                        let cid = model.selectedConversationID ?? ""
                        MacTranscriptView(
                            conversationID: cid, messages: model.selectedMessages,
                            isRunning: model.isSelectedConversationVisiblyRunning && !model.isViewingStoredHistory,
                            liveActivities: model.visibleActivity, searchText: model.transcriptSearchText,
                            focusedSearchMessageID: model.transcriptSearchFocusedMessageID, searchNavigationToken: model.transcriptSearchNavigationToken,
                            bottomClearance: 24, viewportStore: viewportStore,
                            terminalRevision: model.selectedTerminalTranscriptRevision, scrollToLatestToken: scrollTrigger.token,
                            onSendTaskGuidance: { model.sendTaskGuidance(conversationID: cid, parentRunID: $1, taskID: $0, message: $2) },
                            onRequestTaskCancellation: { model.requestTaskCancellation(conversationID: cid, parentRunID: $1, taskID: $0) },
                            resolveTaskRunID: { model.taskParentRunID(for: cid, message: $0) },
                            hasEarlierStoredMessages: model.hasEarlierStoredMessages, isViewingHistory: model.isViewingStoredHistory,
                            isLoadingHistoryPage: model.isLoadingHistoryPage,
                            onLoadEarlierHistory: { Task { await model.loadEarlierStoredMessages() } },
                            onReturnToLatestHistory: { Task { await model.returnToLatestStoredMessages() } },
                            onLocateCompactionSource: model.locateCompactionSource,
                            previewUI: model.previewUISurface, readUIChanges: model.readUISurfaceChanges,
                            readUIRevision: model.readUISurfaceRevision, pendingUI: model.pendingUIInteraction,
                            submitUI: model.submitUIInteraction, readLocalSource: { try model.isLocalConversationSource(cid) },
                            botIdentity: model.selectedConversation?.botReplyIdentity,
                            activityWait: model.selectedPendingRemotePermission.map { .permission($0.callID) }
                                ?? model.selectedPendingUserInputRequest.map { _ in .input },
                            modelRetry: model.modelRetry
                        )
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity).clipped()
                .accessibilityElement(children: .contain).accessibilityIdentifier("chat.transcript-region")

                MacCanvasStack(spacing: MacDesignTokens.Spacing.md) {
                    if hasInterruption {
                        let maxH = min(320, viewport.size.height * 0.42)
                        MacConversationInterruptionSurface(maxHeight: maxH) { interruptionContent(maxHeight: maxH) }
                            .transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                    if model.isSelectedConversationDeleting {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text(String(localized: "Deleting conversation…", table: "Chat")).font(.callout).foregroundStyle(.secondary)
                        }.accessibilityElement(children: .combine)
                    }
                    if model.selectedDraftPersistenceFailed {
                        interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger,
                                           text: String(localized: "Local draft storage is unavailable. Keep this window open.", table: "Chat")) {
                            Button(String(localized: "Retry")) { model.retrySelectedDraftStorage() }
                                .font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
                        }.accessibilityIdentifier("chat.draft-storage-error")
                    }
                    if showsComposer { composerDock(viewport: viewport.size) }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: MacDesignTokens.Layout.chatTranscriptMaxWidth).frame(maxWidth: .infinity)
                .padding(.horizontal, MacDesignTokens.Layout.chatTranscriptHorizontalPadding)
                .padding(.top, MacDesignTokens.Spacing.md).padding(.bottom, MacDesignTokens.Spacing.lg)
                .background(MacDesignColor.canvas).zIndex(1)
                .animation(.spring(response: 0.24, dampingFraction: 0.86), value: hasInterruption)
                .accessibilityElement(children: .contain).accessibilityIdentifier("chat.composer-region")
            }
            .clipped()
            .overlay {
                if isCanvasDropTargeted {
                    RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.28), lineWidth: 1.5)
                        .padding(6).allowsHitTesting(false)
                }
            }
            .animation(MacDesignTokens.Motion.responsive, value: isCanvasDropTargeted)
            .onDrop(of: [UTType.fileURL.identifier, UTType.image.identifier], isTargeted: $isCanvasDropTargeted) { providers in
                guard showsComposer, let cid = model.selectedConversationID else { return false }
                return model.importDroppedAttachments(providers, conversationID: cid)
            }
            // Do not animate this ancestor: permission changes can coincide with streamed text reflow.
        }
        .onChange(of: model.selectedComposerState.conversationID) { _, _ in
            pendingExpertReintroduction = nil; expertMentionFailure = nil; commandError = nil
            pendingCommand = nil
            slashCommandOutput = nil
            showsCommandHelp = false
            selectionRange = nil; composing = false; caretRequest = nil
            highlightedCommand = nil; dismissedCommand = nil; highlightedExpertID = nil; dismissedExpertMention = nil
        }
        .confirmationDialog(String(localized: "Use the expert’s latest configuration?"), isPresented: expertReintroductionPresented) {
            Button(String(localized: "Reintroduce expert")) {
                guard let intent = pendingExpertReintroduction else { return }
                pendingExpertReintroduction = nil; performExpertMention(intent, allowReintroduction: true)
            }
            Button(String(localized: "Cancel"), role: .cancel) { pendingExpertReintroduction = nil }
        } message: {
            Text(String(localized: "This adds a new expert context with the latest model and template. Previous replies stay in this conversation."))
        }
    }

    private func interruptionBanner<Actions: View>(icon: String, tint: Color, text: String, @ViewBuilder actions: () -> Actions) -> some View {
        HStack(spacing: 8) {
            Image(systemName: icon).font(.system(size: 13)).foregroundStyle(tint).accessibilityHidden(true)
            Text(text).font(.caption).foregroundStyle(.secondary).lineLimit(3).truncationMode(.tail).textSelection(.enabled).help(text)
            Spacer(minLength: 4)
            actions()
        }.padding(.horizontal, 4).padding(.vertical, 4)
    }

    private func dismissButton(identifier: String? = nil, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: "xmark").font(.system(size: 12)).foregroundStyle(.secondary)
        }
        .buttonStyle(.plain)
        .accessibilityLabel(String(localized: "Dismiss", table: "Chat"))
        .accessibilityIdentifier(identifier ?? "")
    }

    @ViewBuilder
    private func interruptionContent(maxHeight: CGFloat) -> some View {
        if let expertWorkspace { MacExpertPermissionDock(workspace: expertWorkspace, conversationID: model.selectedConversationID) }
        if let failure = model.localSubmissionFailure, failure.conversationID == model.selectedConversationID {
            let text = failure.message.isEmpty ? String(localized: "Message was not submitted", table: "Chat") : failure.message
            interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger, text: text) {
                HStack(spacing: 10) {
                    if failure.recoveryAction == .compactAndRetry {
                        Button(String(localized: "Compact", table: "Chat")) {
                            Task {
                                _ = await model.compactSelectedConversation()
                                model.dismissLocalSubmissionFailure()
                            }
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(MacDesignColor.brand)
                        .buttonStyle(.plain)
                    } else if failure.recoveryAction == .configureModel || failure.recoveryAction == .reauthenticate || failure.recoveryAction == .switchModel {
                        Button(String(localized: "Models", table: "ModelCenter")) {
                            MacMainChatNavigationHandoff.openSectionInMainWorkspace("models", openWindow: nil)
                        }
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(MacDesignColor.brand)
                        .buttonStyle(.plain)
                    }
                    dismissButton(identifier: "chat.local.dismissSubmissionFailure") { model.dismissLocalSubmissionFailure() }
                }
            }.accessibilityIdentifier("chat.local.submissionFailure")
        }
        if let recovery = model.localRunRecovery, recovery.conversationID == model.selectedConversationID {
            let text = model.localRecoveryError ?? (model.isAwaitingUserInput ? String(localized: "Waiting for your answer") : recovery.title)
            let icon = model.localRecoveryError != nil ? "exclamationmark.circle.fill" : (model.isAwaitingUserInput || recovery.restoredFromStorage ? "pause.circle" : "exclamationmark.triangle.fill")
            VStack(alignment: .leading, spacing: 6) {
                interruptionBanner(icon: icon, tint: model.localRecoveryError != nil ? MacDesignColor.danger : MacDesignColor.warning, text: text) {
                    HStack(spacing: 8) { localRecoveryActions }.font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
                }
                if let p = model.currentUnknownEffectRecovery {
                    MacUnknownEffectRecoveryView(
                        presentation: p, isBusy: model.isResolvingUnknownEffects,
                        submit: { d in Task { await model.resolveUnknownEffects(d, presentation: p) } },
                        recoverPending: { Task { await model.recoverUnknownEffectDecision(presentation: p) } }
                    ).id(p.id)
                }
            }.frame(maxWidth: .infinity, alignment: .leading)
        }
        if model.canCancelRejectedUIQueue {
            interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger,
                               text: model.remoteRecoveryError ?? String(localized: "Form action was not executed", table: "Chat")) {
                Button(String(localized: "Remove pending form action", table: "Chat")) { Task { await model.cancelRejectedUIQueue() } }
                    .font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
                    .accessibilityIdentifier("chat.ui.cancelRejectedQueue")
            }
        }
        if let pending = model.remotePendingSubmission, pending.identity.conversation_id == model.selectedConversationID {
            interruptionBanner(icon: "exclamationmark.triangle.fill", tint: MacDesignColor.warning,
                               text: String(localized: "Waiting for the host to confirm this submission.", table: "Chat")) {
                Button(String(localized: "Retry")) { model.recheckRemoteRun() }
                    .font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
                Button(String(localized: "Cancel")) { Task { await model.cancelPendingRemoteSubmission() } }
                    .font(.caption.weight(.medium)).foregroundStyle(.secondary).buttonStyle(.plain)
                    .accessibilityIdentifier("chat.remote.cancelSubmission")
            }
        }
        if hostNotice == nil, let recovery = model.remoteRunRecovery, recovery.conversationID == model.selectedConversationID {
            let text = model.remoteRecoveryError ?? (recovery.expectedRunID == nil
                ? String(localized: "Remote run state needs confirmation. No canonical Run ID is available.", table: "Chat")
                : model.remoteRecoveryIsCancellationPending
                    ? String(localized: "Cancellation requested. Waiting for the remote run to confirm its final state.", table: "Chat")
                    : String(localized: "Connection interrupted. Resume the existing remote run without sending a new message.", table: "Chat"))
            interruptionBanner(icon: model.remoteRecoveryError != nil ? "exclamationmark.circle.fill" : "exclamationmark.triangle.fill",
                               tint: model.remoteRecoveryError != nil ? MacDesignColor.danger : MacDesignColor.warning, text: text) {
                Button(model.remoteRecoveryIsCancellationPending
                       ? String(localized: "Check cancellation status", table: "Chat")
                       : String(localized: "Resume remote run", table: "Chat")) { Task { await model.resumeRemoteRun() } }
                    .font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
                    .disabled(!model.canRecoverRemoteRun).accessibilityIdentifier("chat.remote.resume")
                Button(String(localized: "Check run status", table: "Chat")) { model.recheckRemoteRun() }
                    .font(.caption.weight(.medium)).foregroundStyle(.secondary).buttonStyle(.plain)
                    .disabled(!model.canRecheckRemoteRun).accessibilityIdentifier("chat.remote.recheck")
            }
        }
        if hostNotice == nil, model.remoteRunRecovery == nil, model.remoteObservationNeedsAttention {
            interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger,
                               text: model.remoteRecoveryError ?? String(localized: "Connection interrupted. Resume the existing remote run without sending a new message.", table: "Chat")) {
                Button(String(localized: "Retry")) { model.recheckRemoteRun() }
                    .font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
                    .accessibilityIdentifier("chat.remote.recheck")
            }
        }
        if let err = model.selectedPermissionResolutionError {
            interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger, text: err) {
                dismissButton { model.dismissPermissionResolutionError() }
            }
        }
        if let summary = model.v2CompactionSummary, !summary.isEmpty {
            MacInlineNotice(message: summary, kind: .information, dismiss: { model.dismissV2CompactionSummary() })
                .accessibilityIdentifier("chat.v2.compactionBanner")
        }
        if let request = model.selectedPendingRemotePermission {
            MacHostPermissionCard(
                request: request,
                allowOnce: { model.resolvePermission(allow: true, scope: .once, requestID: request.id, expectedRequest: request) },
                allowConversation: { model.resolvePermission(allow: true, scope: .conversation, requestID: request.id, expectedRequest: request) },
                allowAlways: { model.resolvePermission(allow: true, scope: .always, requestID: request.id, expectedRequest: request) },
                deny: { model.resolvePermission(allow: false, requestID: request.id, expectedRequest: request) },
                isResolving: model.isResolvingPermission,
                provideInstruction: { try await model.providePermissionInstruction($0, requestID: request.id, expectedRequest: request) },
                availableHeight: maxHeight
            ).id(request.presentationIdentity).transition(.move(edge: .bottom).combined(with: .opacity))
        }
        if let request = model.selectedPendingUserInputRequest {
            MacUserInputCard(
                request: request,
                submit: { model.resolveUserInput(request: request, answers: $0) },
                cancel: { model.resolveUserInput(request: request, answers: [], decline: true) },
                later: { model.deferUserInputWait(request) },
                errorMessage: model.selectedUserInputSubmissionError,
                draft: model.userInputDraft(for: request)
            ).id(request).disabled(model.resolvingUserInputWaits.contains(request))
                .transition(.move(edge: .bottom).combined(with: .opacity))
        } else if let error = model.selectedUserInputSubmissionError {
            interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger, text: error) {
                dismissButton { model.dismissUserInputSubmissionError() }
            }
        }
        if model.hasDeferredUserInputWaits {
            Button(String(localized: "Show pending questions")) { model.reopenUserInputWaits() }.buttonStyle(MacActionButtonStyle())
        }
        if let error = model.selectedUserInputWaitError {
            let text = error.isEmpty ? String(localized: "Unable to refresh pending questions. Please retry.") : error
            interruptionBanner(icon: "exclamationmark.circle.fill", tint: MacDesignColor.danger, text: text) {
                Button(String(localized: "Show pending questions")) { model.reopenUserInputWaits() }
                    .font(.caption.weight(.medium)).foregroundStyle(MacDesignColor.brand).buttonStyle(.plain)
            }
        }
    }

    @ViewBuilder
    private func composerDock(viewport: CGSize) -> some View {
        Group {
            if let commandError {
                Text(commandError)
                    .foregroundStyle(MacDesignColor.danger)
                    .font(.callout)
                    .transition(.opacity.combined(with: .move(edge: .bottom)))
            }
            if let slashResult = slashCommandOutput {
                MacCommandOutputPanel(title: slashResult.title, output: slashResult.output, viewport: viewport) {
                    withAnimation(.spring(response: 0.22, dampingFraction: 0.88)) {
                        slashCommandOutput = nil
                    }
                    localComposerFocusRequest &+= 1
                    composerFocused.wrappedValue = true
                }
                .transition(.opacity.combined(with: .move(edge: .bottom)).combined(with: .scale(scale: 0.985, anchor: .bottom)))
            }
        }
        .animation(.spring(response: 0.24, dampingFraction: 0.86), value: slashCommandOutput?.title)
        .animation(.easeOut(duration: 0.18), value: commandError)
        if hostNotice == nil && (!modelSetupRequired || !model.selectedMessages.isEmpty) { modelControls }
        conversationControls
        MacComposerView(
            toolsetRuntime: model.modelApplication, queueIsRemote: model.composerQueueIsRemote,
            hostNotice: hostNotice, checkHost: checkHost,
            resolveQueue: { model.composerQueue() }, state: model.selectedComposerState, actions: composerActions,
            composerFocused: composerFocused, focusRequest: composerFocusRequest &+ localComposerFocusRequest,
            isModelConfigured: !modelSetupRequired && hostNotice == nil, leadingControls: leadingComposerControls, trailingControls: trailingComposerControls,
            mentionCommand: handleComposerKey,
            mentionEditor: AppleMentionEditor(
                mentions: mentions, caretRequest: caretRequest,
                selectionChanged: { selectionRange = $0; composing = $1 },
                applyEdit: { old, range, replacement in
                    let owner = model.selectedComposerState.conversationID
                    guard model.draft == old else { return false }
                    model.setDraft((old as NSString).replacingCharacters(in: range, with: replacement), conversationID: owner,
                                   mentions: AppleDraftMention.replacing(model.draftMentions(owner), range: range, with: replacement))
                    return true
                },
                restore: { model.setDraft($0, conversationID: model.selectedComposerState.conversationID, mentions: $1) },
                pasted: { dismissedExpertMention = $0 }
            ),
            localCommand: executeCommand, currentRunID: { model.selectedComposerRunID },
            queueCompletion: { model.composerQueueCompletion }, quotedMessage: quotedMessage, onDismissQuote: onDismissQuote,
            showsSlashCommands: commandsVisible,
            onToggleSlashCommands: {
                if commandsVisible {
                    showsCommandHelp = false
                    dismissedCommand = model.draft
                } else {
                    dismissedCommand = nil
                    showsCommandHelp = true
                    localComposerFocusRequest &+= 1
                    composerFocused.wrappedValue = true
                }
            }
        )
        .overlay(alignment: .topLeading) {
            ZStack {
                if commandsVisible {
                    let candidates = visibleCommandCandidates
                    AppleSlashCommandPanel(
                        commands: candidates,
                        highlightedID: highlightedCommand ?? candidates.first?.rawValue,
                        select: { completeCommand($0) },
                        accessibilityTitle: "composer.command.help",
                        identifierPrefix: "chat.command."
                    )
                    .shadow(color: Color.black.opacity(0.16), radius: 18, y: 6)
                    .transition(.asymmetric(
                        insertion: .opacity.combined(with: .move(edge: .bottom)).combined(with: .scale(scale: 0.985, anchor: .bottom)),
                        removal: .opacity.combined(with: .scale(scale: 0.99, anchor: .bottom))
                    ))
                } else if expertMentionsVisible, let expertWorkspace {
                    ExpertMentionPanel(
                        candidates: expertMentionCandidates, highlightedID: highlightedExpertID ?? expertMentionCandidates.first?.id,
                        error: expertMentionFailure?.conversationID == model.selectedComposerState.conversationID ? expertMentionFailure?.message : expertWorkspace.directoryError,
                        select: selectExpertMention
                    )
                    .disabled(selectingExpertID != nil)
                    .shadow(color: Color.black.opacity(0.14), radius: 12, y: 4)
                    .transition(.asymmetric(
                        insertion: .opacity.combined(with: .move(edge: .bottom)).combined(with: .scale(scale: 0.985, anchor: .bottom)),
                        removal: .opacity.combined(with: .scale(scale: 0.99, anchor: .bottom))
                    ))
                    .task(id: expertWorkspace.mainSourceReady) { await expertWorkspace.refreshExpertDirectory() }
                }
            }
            .alignmentGuide(.top) { $0[.bottom] + 8 }
            .zIndex(20)
            .animation(.spring(response: 0.24, dampingFraction: 0.86), value: commandsVisible)
            .animation(.spring(response: 0.24, dampingFraction: 0.86), value: expertMentionsVisible)
        }
        .onChange(of: model.selectedComposerState.draft) { _, newDraft in
            if !newDraft.isEmpty { showsCommandHelp = false }
            highlightedCommand = nil; dismissedCommand = nil; commandError = nil; highlightedExpertID = nil
            if dismissedExpertMention != model.draft { dismissedExpertMention = nil }
        }
        .onChange(of: model.isRunning) { _, running in if running { commandError = nil } }
        .sheet(isPresented: $model.isModelSettingsPresented) {
            MacConversationModelSettingsView(model: model).id(model.conversationModelKey)
        }
    }

    @ViewBuilder private var localRecoveryActions: some View {
        if model.canCancelLocalRecovery {
            Button(String(localized: "Cancel unfinished task", table: "Chat")) { model.stop() }
                .accessibilityIdentifier("chat.local.cancelUnfinished")
        }
        Button { Task { await model.checkLocalRunRecovery() } } label: {
            HStack(spacing: 6) {
                if model.isCheckingLocalRunRecovery { ProgressView().controlSize(.small) }
                Text(String(localized: "Check execution status", table: "Chat"))
            }
        }.disabled(!model.canCheckLocalRunRecovery).accessibilityIdentifier("chat.local.checkStatus")
        if model.canRetryLocalRunCancellation || model.isDeliveringLocalCancellation {
            Button { Task { await model.retryLocalRunCancellation() } } label: {
                HStack(spacing: 6) {
                    if model.isDeliveringLocalCancellation { ProgressView().controlSize(.small) }
                    Text(String(localized: "Retry cancellation delivery", table: "Chat"))
                }
            }.disabled(!model.canRetryLocalRunCancellation).accessibilityIdentifier("chat.local.retryCancellation")
        }
        if model.canResumeLocalRun || model.isResumingLocalRun {
            Button { Task { await model.resumeLocalRun() } } label: {
                HStack(spacing: 6) {
                    if model.isResumingLocalRun { ProgressView().controlSize(.small) }
                    Text(String(localized: "Resume existing run", table: "Chat"))
                }
            }.disabled(!model.canResumeLocalRun).accessibilityIdentifier("chat.local.resume")
        }
    }

    private var expertReintroductionPresented: Binding<Bool> {
        Binding(get: { pendingExpertReintroduction != nil }, set: { if !$0 { pendingExpertReintroduction = nil } })
    }
    private var expertMentionsVisible: Bool {
        composerFocused.wrappedValue && dismissedExpertMention != model.selectedComposerState.draft && currentQuery != nil
    }
    private var expertMentionCandidates: [ExpertMentionCandidate] {
        guard let query = currentQuery?.query else { return [] }
        let members = expertWorkspace?.conversationAssociation.flatMap {
            $0.conversationID == model.selectedComposerState.conversationID ? $0.room.room.participants : nil
        } ?? []
        let candidates = (expertWorkspace?.directory ?? []).filter {
            $0.availability == "active" && (query.isEmpty || $0.matches(query))
        }.map { ExpertMentionCandidate(id: $0.id, name: $0.displayName, detail: $0.displayDescription) }
        return ExpertMentionCandidate.ordered(candidates, members: Set(members.filter(\.active).map(\.agentID)))
    }

    private func selectExpertMention(_ id: String) {
        let draft = model.selectedComposerState.draft
        guard selectingExpertID == nil, let workspace = expertWorkspace,
              expertMentionCandidates.contains(where: { $0.id == id }),
              let agent = workspace.directory.first(where: { $0.id == id }), let query = currentQuery else { return }
        performExpertMention(.init(query: query, agent: agent, owner: model.selectedComposerState.conversationID,
                                   draft: draft, persisted: model.selectedConversation?.isPersisted == true), allowReintroduction: true)
    }

    private func performExpertMention(_ intent: ExpertMentionIntent, allowReintroduction: Bool) {
        guard selectingExpertID == nil, let workspace = expertWorkspace,
              model.selectedComposerState.conversationID == intent.owner,
              model.selectedComposerState.draft == intent.draft else { return }
        selectingExpertID = intent.agent.id; expertMentionFailure = nil
        Task { @MainActor in
            defer { selectingExpertID = nil }
            do {
                try await workspace.prepareExpertMention(
                    agentID: intent.agent.id, expectedRevision: intent.agent.revision, conversationID: intent.owner,
                    isPersisted: intent.persisted, allowReintroduction: allowReintroduction, useMemberSnapshot: false
                )
                guard model.selectedComposerState.conversationID == intent.owner,
                      model.draft == intent.draft, currentQuery == intent.query else { return }
                let member = workspace.conversationAssociation.flatMap {
                    $0.conversationID == intent.owner ? $0.room.room.participants.first { $0.active && $0.agentID == intent.agent.id } : nil
                }
                let inserted = AppleDraftMention.insertion(
                    text: intent.draft, range: intent.query.range, name: member?.displayName ?? intent.agent.name,
                    expert: .init(agentID: intent.agent.id, agentRevision: member?.agentRevision ?? intent.agent.revision,
                                  participantID: member?.id, contextConversationID: member?.contextConversationID),
                    mentions: mentions, sourceID: model.mainExpertDraftSource(intent.owner), epoch: workspace.mainSourceEpoch?(intent.owner)
                )
                let previous = AppleMentionEditor.Snapshot(text: intent.draft, mentions: mentions, caret: NSMaxRange(intent.query.range))
                model.setDraft(inserted.text, conversationID: intent.owner, mentions: inserted.mentions)
                caretRequest = .init(location: inserted.caret, before: previous)
                selectionRange = NSRange(location: inserted.caret, length: 0)
                highlightedExpertID = nil; localComposerFocusRequest &+= 1; composerFocused.wrappedValue = true
            } catch MacExpertMentionPreparationError.reintroductionRequired {
                guard model.selectedComposerState.conversationID == intent.owner else { return }
                pendingExpertReintroduction = intent
            } catch {
                expertMentionFailure = (intent.owner, error.localizedDescription)
                await workspace.refreshExpertDirectory()
            }
        }
    }

    nonisolated static func shouldShowCommandPanel(focused: Bool, dismissedCommand: String?, draft: String, showsHelp: Bool = false) -> Bool {
        if showsHelp { return !ComposerCommand.candidates(draft.isEmpty ? "/" : draft).isEmpty }
        guard dismissedCommand != draft, ComposerCommand.query(draft) != nil else { return false }
        return !ComposerCommand.candidates(draft).isEmpty && (focused || draft.first == "/")
    }
    /// The text in the composer, without a command in front of it.
    private var writtenText: String {
        (ComposerCommand.parse(model.draft)?.argument ?? model.draft).trimmingCharacters(in: .whitespacesAndNewlines)
    }
    private var visibleCommandCandidates: [ComposerCommand] {
        let queryDraft = (showsCommandHelp && ComposerCommand.query(model.draft) == nil) ? "/" : model.draft
        let candidates = ComposerCommand.candidates(queryDraft,
            running: model.selectedComposerState.isVisiblyRunning,
            hasConversation: !model.selectedComposerState.conversationID.isEmpty)
        // Text that is already there becomes the argument, so nothing gets lost.
        return writtenText.isEmpty ? candidates : candidates.filter(\.acceptsArgument)
    }
    private var commandsVisible: Bool {
        // Show immediately when toggled via the `/` button or whenever the active draft
        // starts with `/` (not relying exclusively on SwiftUI @FocusState over NSTextView).
        (showsCommandHelp || (ComposerCommand.query(model.draft) != nil && dismissedCommand != model.draft))
            && !visibleCommandCandidates.isEmpty
    }

    private func completeCommand(_ id: String, executeIfNoArg: Bool = true) {
        showsCommandHelp = false
        let convID = model.selectedComposerState.conversationID, written = writtenText
        if executeIfNoArg, written.isEmpty, let cmd = ComposerCommand(rawValue: id) {
            if cmd == .btw {
                commandError = nil
                model.presentSideQuestion(owner: convID, prompt: "")
                return
            }
            if !cmd.needsArgument {
                model.setDraft("/" + id, conversationID: convID); _ = executeCommand(); return
            }
        }
        let command = "/" + id + " ", draft = model.draft as NSString
        let start = written.isEmpty ? draft.length : draft.range(of: written, options: .backwards).location
        writeCommand(command + written, mentions: AppleDraftMention.replacing(model.draftMentions(convID),
            range: NSRange(location: 0, length: min(start, draft.length)), with: command))
    }

    private func writeCommand(_ text: String, mentions: [AppleDraftMention] = []) {
        model.setDraft(text, conversationID: model.selectedComposerState.conversationID, mentions: mentions)
        caretRequest = .init(location: text.utf16.count, before: nil)
        selectionRange = NSRange(location: text.utf16.count, length: 0)
        localComposerFocusRequest &+= 1; composerFocused.wrappedValue = true
    }

    private func handleComposerKey(_ key: String) -> Bool {
        guard commandsVisible else { return handleExpertMentionKey(key) }
        let candidates = visibleCommandCandidates
        guard !candidates.isEmpty else { return false }
        if key == "dismiss" { showsCommandHelp = false; dismissedCommand = model.draft; return true }
        let index = candidates.firstIndex { $0.rawValue == highlightedCommand } ?? 0
        if key == "complete" { completeCommand(candidates[index].rawValue, executeIfNoArg: false) }
        else if key == "accept" {
            if highlightedCommand == nil, !showsCommandHelp, let parsed = ComposerCommand.parse(model.draft), parsed.command != nil {
                // Enter must follow the same ID-bound queue path as the Send button.
                if parsed.command == .now { return false }
                _ = executeCommand()
            }
            else { completeCommand(candidates[index].rawValue, executeIfNoArg: true) }
        } else {
            highlightedCommand = candidates[(index + (key == "up" ? -1 : 1) + candidates.count) % candidates.count].rawValue
        }
        return true
    }

    private func executeCommand() -> Bool {
        let original = model.draft
        guard let parsed = ComposerCommand.parse(original) else { return false }
        guard pendingCommand == nil else { return true }
        guard let command = parsed.command else { commandError = ComposerCommand.invalidMessage; return true }
        let convID = model.selectedComposerState.conversationID
        let running = model.selectedComposerState.isVisiblyRunning
        if let error = command.validationError(running: running, hasConversation: !convID.isEmpty, argument: parsed.argument) {
            commandError = error
            return true
        }
        if command == .btw {
            showsCommandHelp = false
            commandError = nil
            model.presentSideQuestion(owner: convID, prompt: parsed.argument)
            return true
        }
        if command == .help {
            commandError = nil
            writeCommand("/")
            return true
        }
        if command == .now {
            // An idle send must never issue a remote stop, even if another
            // client has started a turn since this composer was rendered.
            guard !running, model.selectedComposerState.canSend, !parsed.argument.isEmpty else { return true }
            let range = (original as NSString).range(of: parsed.argument, options: .backwards)
            guard range.location != NSNotFound else { return true }
            let mentions = AppleDraftMention.replacing(model.draftMentions(convID),
                range: NSRange(location: 0, length: range.location), with: "")
            model.setDraft(parsed.argument, conversationID: convID, mentions: mentions)
            _ = composerActions.perform(.submit(conversationID: convID))
            return true
        }
        if command.runsInCore(argument: parsed.argument) {
            let ticket = UUID(), runID = model.selectedComposerRunID
            let revision = model.draftRevision(for: convID)
            let target = model.composerQueue()
            pendingCommand = ticket
            showsCommandHelp = false
            commandError = nil
            dismissedCommand = original
            Task { @MainActor in
                defer { if pendingCommand == ticket { pendingCommand = nil } }
                do {
                    let result: CoreSlashCommandResult
                    if command == .guide, running, case .local = target, !parsed.argument.isEmpty {
                        guard let runID else { throw ComposerCommand.GuidanceUnavailable() }
                        result = try await model.sendGuidance(
                            conversationID: convID, runID: runID, input: original)
                    } else {
                        result = try await target.executeCommand(original, conversationID: convID.isEmpty ? nil : convID)
                    }
                    guard pendingCommand == ticket, model.selectedComposerState.conversationID == convID else { return }
                    slashCommandOutput = nil
                    if !result.ok || result.kind == "error" {
                        commandError = result.output ?? ComposerCommand.invalidMessage
                        return
                    }
                    if command == .guide && running && result.kind != "message" { throw ComposerCommand.GuidanceUnavailable() }
                    let unchanged = model.draftRevision(for: convID) == revision && model.draft.utf8.elementsEqual(original.utf8)
                    if result.stateChanged == true {
                        if command == .permissions { _ = model.reloadComposerPermissionConfiguration(conversationID: convID) }
                        else if command == .compact { _ = model.refreshCanonicalContextUsage(conversationID: convID) }
                        else { model.reloadPersistentData() }
                    }
                    if result.kind == "message" {
                        if unchanged { model.setDraft("", conversationID: convID) }
                        if let out = result.output, !out.isEmpty { slashCommandOutput = (result.title ?? "/\(command.rawValue)", out) }
                        return
                    }
                    guard unchanged else { return }
                    if result.kind == "action" && result.action == "new_conversation" {
                        model.requestNewConversation(onCreated: { _, _ in
                            if model.draftRevision(for: convID) == revision {
                                model.setDraft("", conversationID: convID)
                            }
                            slashCommandOutput = nil
                        })
                    } else if result.action == "open_conversation", let copy = result.argument, !copy.isEmpty {
                        model.setDraft("", conversationID: convID)
                        // A copy on another host stays there until its list syncs.
                        if case .local = target { model.openPromotedSideConversation(id: copy) }
                        else if let out = result.output { slashCommandOutput = (result.title ?? "/\(command.rawValue)", out) }
                    } else if result.kind == "prompt" || result.action == "steer_now" {
                        if result.action == "steer_now", running, model.selectedComposerRunID == runID {
                            _ = model.stopComposerRun(conversationID: convID)
                        }
                        let prompt = result.prompt ?? ""
                        model.setDraft(prompt, conversationID: convID)
                        if !prompt.isEmpty && model.selectedComposerState.canSend { model.send() }
                    } else {
                        commandError = ComposerCommand.invalidMessage
                    }
                } catch {
                    if pendingCommand == ticket {
                        slashCommandOutput = nil
                        commandError = error.localizedDescription
                    }
                }
            }
            return true
        }
        if command == .model, (!MacExecutionBackendPolicy.requiresNolaModel(model.executionBackend.id) || model.selectedModelOption == nil) {
            commandError = String(localized: "Model settings are unavailable for the current backend."); return true
        }
        if command == .stop, !model.stopComposerRun(conversationID: convID) {
            commandError = NSLocalizedString("composer.command.noRun", value: "No task is running.", comment: "Command feedback"); return true
        }
        showsCommandHelp = false; model.setDraft("", conversationID: convID)
        switch command {
        case .model: model.isModelSettingsPresented = true
        case .search: model.transcriptSearchText = parsed.argument; model.isTranscriptSearchVisible = true
        case .stop: break
        default: onCommand(command, parsed.argument)
        }
        return true
    }

    private func handleExpertMentionKey(_ command: String) -> Bool {
        guard expertMentionsVisible else { return false }
        if command == "dismiss" { dismissedExpertMention = model.selectedComposerState.draft; return true }
        let candidates = expertMentionCandidates
        guard !candidates.isEmpty else { return false }
        let index = candidates.firstIndex { $0.id == highlightedExpertID } ?? 0
        if command == "accept" || command == "complete" { selectExpertMention(candidates[index].id) }
        else { highlightedExpertID = candidates[(index + (command == "up" ? -1 : 1) + candidates.count) % candidates.count].id }
        return true
    }

    private var hasInterruption: Bool {
        model.localRunRecovery?.conversationID == model.selectedConversationID && model.localRunRecovery != nil
            || model.localSubmissionFailure?.conversationID == model.selectedConversationID && model.localSubmissionFailure != nil
            || model.remotePendingSubmission?.identity.conversation_id == model.selectedConversationID && model.remotePendingSubmission != nil
            || hostNotice == nil && ((model.remoteRunRecovery?.conversationID == model.selectedConversationID && model.remoteRunRecovery != nil)
                || (model.remoteRunRecovery == nil && model.remoteObservationNeedsAttention))
            || model.selectedPendingRemotePermission != nil || model.selectedPermissionResolutionError != nil
            || model.selectedPendingUserInputRequest != nil || model.hasDeferredUserInputWaits
            || model.selectedUserInputWaitError != nil || model.selectedUserInputSubmissionError != nil
            || model.canCancelRejectedUIQueue || model.v2CompactionSummary != nil
            || MacExpertPermissionDock.hasControls(workspace: expertWorkspace, conversationID: model.selectedConversationID)
    }
}

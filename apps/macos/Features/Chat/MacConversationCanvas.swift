// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Composes transcript, readiness, permission, user-input, and composer surfaces.

import Observation
import SwiftUI
import UniformTypeIdentifiers

@MainActor @Observable
private final class MacTranscriptScrollTrigger {
    var token: Int = 0
}

// Let SwiftUI evaluate the transcript and dock separately. A plain nested
// VStack builds both result builders on the GeometryReader callback's stack.
private struct MacCanvasStack<Content: View>: View {
    let spacing: CGFloat
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(spacing: spacing, content: content)
    }
}

struct MacConversationCanvas: View {
    @Bindable var model: MacWorkspaceModel
    var composerFocused: FocusState<Bool>.Binding
    var composerFocusRequest: Int
    var showsComposer: Bool
    var expertWorkspace: MacAgentRoomWorkspace?
    @State private var localComposerFocusRequest = 0
    @State private var selectionRange: NSRange?
    @State private var composing = false
    @State private var caretRequest: AppleMentionEditor.Caret?
    private var mentions: [AppleDraftMention] { model.draftMentions(model.selectedComposerState.conversationID) }
    private var currentQuery: ExpertMentionQuery? {
        guard !composing else { return nil }
        let text = model.selectedComposerState.draft
        return .atCaret(in: text, selection: selectionRange ?? NSRange(location: text.utf16.count, length: 0), mentions: mentions)
    }
    private struct ExpertMentionIntent {
        let query: ExpertMentionQuery
        let agent: MacPersistentAgent
        let owner: String
        let draft: String
        let persisted: Bool
    }
    @State private var pendingExpertReintroduction: ExpertMentionIntent?
    @State private var selectingExpertID: String?
    @State private var expertMentionFailure: (conversationID: String, message: String)?
    @State private var highlightedExpertID: String?
    @State private var dismissedExpertMention: String?
    var modelSetupRequired: Bool
    var conversationControls: AnyView
    var leadingComposerControls: AnyView
    var trailingComposerControls: AnyView
    var modelControls: AnyView
    var onCommand: (ComposerCommand, String) -> Void
    var quotedMessage: MacComposerQuotedMessage? = nil
    var onDismissQuote: (() -> Void)? = nil
    @State private var viewportStore = MacTranscriptViewportStore()
    @State private var scrollTrigger: MacTranscriptScrollTrigger
    @State private var commandError: String?
    @State private var slashCommandOutput: (title: String, output: String)?
    @State private var highlightedCommand: String?
    @State private var dismissedCommand: String?
    @State private var showsCommandHelp = false
    @State private var isCanvasDropTargeted = false
    @State private var composerActions: MacComposerActionSink

    init(
        model: MacWorkspaceModel,
        composerFocused: FocusState<Bool>.Binding,
        composerFocusRequest: Int = 0,
        showsComposer: Bool = true,
        sendToExperts: (() -> Void)? = nil,
        expertWorkspace: MacAgentRoomWorkspace? = nil,
        modelSetupRequired: Bool = false,
        conversationControls: AnyView = AnyView(EmptyView()),
        leadingComposerControls: AnyView = AnyView(EmptyView()),
        trailingComposerControls: AnyView = AnyView(EmptyView()),
        modelControls: AnyView = AnyView(EmptyView()),
        quotedMessage: MacComposerQuotedMessage? = nil,
        onDismissQuote: (() -> Void)? = nil,
        consumeQuoteForSend: ((String) -> String?)? = nil,
        onCommand: @escaping (ComposerCommand, String) -> Void = { _, _ in }
    ) {
        self.modelSetupRequired = modelSetupRequired
        self.conversationControls = conversationControls
        self.leadingComposerControls = leadingComposerControls
        self.trailingComposerControls = trailingComposerControls
        self.modelControls = modelControls
        self.quotedMessage = quotedMessage
        self.onDismissQuote = onDismissQuote
        self.onCommand = onCommand
        self.model = model
        self.composerFocused = composerFocused
        self.composerFocusRequest = composerFocusRequest
        self.showsComposer = showsComposer
        self.expertWorkspace = expertWorkspace
        let scrollTrigger = MacTranscriptScrollTrigger()
        _scrollTrigger = State(initialValue: scrollTrigger)
        _composerActions = State(initialValue: MacComposerActionSink { action in
            switch action {
            case .updateDraft(let conversationID, let draft):
                model.setDraft(draft, conversationID: conversationID)
                return true
            case .submit(let conversationID):
                guard model.selectedConversationID == conversationID,
                      model.selectedComposerState.canSend else { return false }
                if let quotedPrefix = consumeQuoteForSend?(conversationID), !quotedPrefix.isEmpty {
                    let currentDraft = model.draft
                    let currentMentions = model.draftMentions(conversationID)
                    let shiftedMentions = AppleDraftMention.replacing(
                        currentMentions,
                        range: NSRange(location: 0, length: 0),
                        with: quotedPrefix
                    )
                    model.setDraft(quotedPrefix + currentDraft, conversationID: conversationID, mentions: shiftedMentions)
                }
                if !model.draftMentions(conversationID).isEmpty {
                    guard let sendToExperts else { return false }
                    scrollTrigger.token &+= 1
                    sendToExperts()
                    return true
                }
                scrollTrigger.token &+= 1
                model.send()
                return true
            case .stop(let conversationID):
                return model.stopComposerRun(conversationID: conversationID)
            case .importFiles(let conversationID, let urls):
                model.importFiles(urls, conversationID: conversationID)
                return true
            case .importDroppedAttachments(let conversationID, let providers):
                return model.importDroppedAttachments(providers, conversationID: conversationID)
            case .importPasteboardAttachments(let conversationID, let pasteboard):
                return model.importPasteboardAttachments(pasteboard, conversationID: conversationID)
            case .removeAttachment(let conversationID, let attachmentID):
                return model.removeAttachment(attachmentID: attachmentID, conversationID: conversationID)
            case .dismissAttachmentImportNotice(let conversationID):
                model.dismissAttachmentImportNotice(conversationID: conversationID)
                return true
            case .selectReasoningPreference(let conversationID, let preference):
                return model.selectComposerReasoningPreference(preference, conversationID: conversationID)
            case .selectPermissionMode(let conversationID, let mode):
                return model.selectComposerPermissionMode(mode, conversationID: conversationID)
            case .setPlanMode(let conversationID, let enabled):
                return model.selectComposerPlanMode(enabled, conversationID: conversationID)
            case .reloadPermissionConfiguration(let conversationID):
                return model.reloadComposerPermissionConfiguration(conversationID: conversationID)
            }
        })
    }

    var body: some View {
        GeometryReader { viewport in
            VStack(spacing: 0) {
                MacCanvasStack(spacing: 0) {
                    if model.isTranscriptSearchVisible {
                        MacConversationSearchBar(model: model)
                            .transition(.move(edge: .top).combined(with: .opacity))
                    }
                    MacExecutionReadinessBanner(location: model.executionLocation)
                    if let expertWorkspace, expertWorkspace.conversationAssociation?.conversationID == model.selectedConversationID {
                        VStack(spacing: 0) {
                            MacUnifiedExpertTranscript(model: model, workspace: expertWorkspace, width: viewport.size.width, viewportStore: viewportStore)
                                .id(model.selectedConversationID)
                            if model.isSelectedConversationVisiblyRunning && !model.isViewingStoredHistory,
                               let activeStep = model.visibleActivity.last(where: { !$0.state.isTerminal }) ?? model.visibleActivity.last {
                                HStack(spacing: 8) {
                                    ProgressView()
                                        .controlSize(.small)
                                    Text(activeStep.title)
                                        .font(.caption.weight(.medium))
                                        .lineLimit(1)
                                    if !activeStep.detail.isEmpty {
                                        Text(activeStep.detail)
                                            .font(.caption)
                                            .foregroundStyle(.secondary)
                                            .lineLimit(1)
                                            .truncationMode(.tail)
                                    }
                                    Spacer(minLength: 0)
                                }
                                .padding(.horizontal, 16)
                                .padding(.vertical, 8)
                                .background(.bar)
                            }
                        }
                    } else if model.isSelectedConversationLoading {
                        MacConversationLoadingView()
                    } else if model.selectedMessages.isEmpty {
                        if modelSetupRequired {
                            modelControls.frame(maxWidth: 520).padding(24)
                                .frame(maxWidth: .infinity, maxHeight: .infinity)
                        } else {
                            MacEmptyConversationView { prompt in
                                if let owner = model.selectedConversationID {
                                    let previous = model.draft
                                    let next = ComposerSuggestion.inserting(prompt, into: previous)
                                    let snapshot = AppleMentionEditor.Snapshot(text: previous, mentions: model.draftMentions(owner),
                                        caret: selectionRange.map(NSMaxRange) ?? previous.utf16.count)
                                    if next != previous {
                                        model.setDraft(next, conversationID: owner, mentions: snapshot.mentions)
                                    }
                                    caretRequest = .init(location: next.utf16.count, before: next == previous ? nil : snapshot)
                                    selectionRange = NSRange(location: next.utf16.count, length: 0)
                                }
                                localComposerFocusRequest &+= 1
                                composerFocused.wrappedValue = true
                            }
                        }
                    } else {
                        let conversationID = model.selectedConversationID ?? ""
                        MacTranscriptView(
                            conversationID: conversationID,
                            messages: model.selectedMessages,
                            isRunning: model.isSelectedConversationVisiblyRunning && !model.isViewingStoredHistory,
                            liveActivities: model.visibleActivity,
                            searchText: model.transcriptSearchText,
                            focusedSearchMessageID: model.transcriptSearchFocusedMessageID,
                            searchNavigationToken: model.transcriptSearchNavigationToken,
                            bottomClearance: 24,
                            viewportStore: viewportStore,
                            terminalRevision: model.selectedTerminalTranscriptRevision,
                            scrollToLatestToken: scrollTrigger.token,
                            onSendTaskGuidance: { taskID, parentRunID, message in
                                model.sendTaskGuidance(conversationID: conversationID, parentRunID: parentRunID, taskID: taskID, message: message)
                            },
                            onRequestTaskCancellation: { taskID, parentRunID in
                                model.requestTaskCancellation(conversationID: conversationID, parentRunID: parentRunID, taskID: taskID)
                            },
                            resolveTaskRunID: { message in
                                model.taskParentRunID(for: conversationID, message: message)
                            },
                            hasEarlierStoredMessages: model.hasEarlierStoredMessages,
                            isViewingHistory: model.isViewingStoredHistory,
                            isLoadingHistoryPage: model.isLoadingHistoryPage,
                            onLoadEarlierHistory: { Task { await model.loadEarlierStoredMessages() } },
                            onReturnToLatestHistory: { Task { await model.returnToLatestStoredMessages() } },
                            onLocateCompactionSource: model.locateCompactionSource,
                            previewUI: model.previewUISurface, readUIChanges: model.readUISurfaceChanges,
                            readUIRevision: model.readUISurfaceRevision,
                            pendingUI: model.pendingUIInteraction,
                            submitUI: model.submitUIInteraction,
                            readLocalSource: { try model.isLocalConversationSource(conversationID) }
                        )
                        .id(model.selectedConversationID)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .clipped()
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("chat.transcript-region")

                MacCanvasStack(spacing: MacDesignTokens.Spacing.md) {
                    if hasInterruption {
                    let interruptionMaxHeight = min(320, viewport.size.height * 0.42)
                    MacConversationInterruptionSurface(maxHeight: interruptionMaxHeight) {
                    if let expertWorkspace {
                        MacExpertPermissionDock(workspace: expertWorkspace, conversationID: model.selectedConversationID)
                    }
                    if let failure = model.localSubmissionFailure,
                       failure.conversationID == model.selectedConversationID {
                        let failureText = failure.message.isEmpty
                            ? String(localized: "Message was not submitted", table: "Chat")
                            : failure.message
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(failureText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(failureText)
                            Spacer(minLength: 4)
                            Button {
                                model.dismissLocalSubmissionFailure()
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 12))
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(String(localized: "Dismiss", table: "Chat"))
                            .accessibilityIdentifier("chat.local.dismissSubmissionFailure")
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                        .accessibilityIdentifier("chat.local.submissionFailure")
                    }
                    if let recovery = model.localRunRecovery,
                       recovery.conversationID == model.selectedConversationID {
                        let recoveryText = model.localRecoveryError
                            ?? (model.isAwaitingUserInput ? String(localized: "Waiting for your answer") : recovery.title)
                        VStack(alignment: .leading, spacing: 6) {
                            HStack(spacing: 8) {
                                Image(systemName: model.localRecoveryError != nil
                                    ? "exclamationmark.circle.fill"
                                    : (model.isAwaitingUserInput || recovery.restoredFromStorage ? "pause.circle" : "exclamationmark.triangle.fill"))
                                    .font(.system(size: 13))
                                    .foregroundStyle(model.localRecoveryError != nil ? MacDesignColor.danger : MacDesignColor.warning)
                                    .accessibilityHidden(true)
                                Text(recoveryText)
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                                    .lineLimit(3)
                                    .truncationMode(.tail)
                                    .textSelection(.enabled)
                                    .help(recoveryText)
                                Spacer(minLength: 4)
                                HStack(spacing: 8) {
                                    localRecoveryActions
                                }
                                .font(.caption.weight(.medium))
                                .foregroundStyle(MacDesignColor.brand)
                                .buttonStyle(.plain)
                            }
                            .padding(.horizontal, 4)
                            .padding(.vertical, 4)
                            if let presentation = model.currentUnknownEffectRecovery {
                                MacUnknownEffectRecoveryView(presentation: presentation,
                                    isBusy: model.isResolvingUnknownEffects,
                                    submit: { decision in
                                        Task { await model.resolveUnknownEffects(decision, presentation: presentation) }
                                    }, recoverPending: {
                                        Task { await model.recoverUnknownEffectDecision(presentation: presentation) }
                                    })
                                    .id(presentation.id)
                            }
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    if model.canCancelRejectedUIQueue {
                        let rejectedUIText = model.remoteRecoveryError ?? String(localized: "Form action was not executed", table: "Chat")
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(rejectedUIText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(rejectedUIText)
                            Spacer(minLength: 4)
                            Button(String(localized: "Remove pending form action", table: "Chat")) {
                                Task { await model.cancelRejectedUIQueue() }
                            }
                            .font(.caption.weight(.medium))
                            .foregroundStyle(MacDesignColor.brand)
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("chat.ui.cancelRejectedQueue")
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    if let pending = model.remotePendingSubmission, pending.identity.conversation_id == model.selectedConversationID {
                        let pendingSubmissionText = String(localized: "Waiting for the host to confirm this submission.", table: "Chat")
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.warning)
                                .accessibilityHidden(true)
                            Text(pendingSubmissionText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(pendingSubmissionText)
                            Spacer(minLength: 4)
                            Button(String(localized: "Retry")) { model.recheckRemoteRun() }
                                .font(.caption.weight(.medium))
                                .foregroundStyle(MacDesignColor.brand)
                                .buttonStyle(.plain)
                            Button(String(localized: "Cancel")) {
                                Task { await model.cancelPendingRemoteSubmission() }
                            }
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("chat.remote.cancelSubmission")
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    if let recovery = model.remoteRunRecovery,
                       recovery.conversationID == model.selectedConversationID {
                        let remoteRecoveryText = model.remoteRecoveryError ?? (recovery.expectedRunID == nil
                            ? String(localized: "Remote run state needs confirmation. No canonical Run ID is available.", table: "Chat")
                            : model.remoteRecoveryIsCancellationPending
                                ? String(localized: "Cancellation requested. Waiting for the remote run to confirm its final state.", table: "Chat")
                            : String(localized: "Connection interrupted. Resume the existing remote run without sending a new message.", table: "Chat"))
                        HStack(spacing: 8) {
                            Image(systemName: model.remoteRecoveryError != nil ? "exclamationmark.circle.fill" : "exclamationmark.triangle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(model.remoteRecoveryError != nil ? MacDesignColor.danger : MacDesignColor.warning)
                                .accessibilityHidden(true)
                            Text(remoteRecoveryText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(remoteRecoveryText)
                            Spacer(minLength: 4)
                            Button(model.remoteRecoveryIsCancellationPending
                                ? String(localized: "Check cancellation status", table: "Chat")
                                : String(localized: "Resume remote run", table: "Chat")) {
                                Task { await model.resumeRemoteRun() }
                            }
                            .font(.caption.weight(.medium))
                            .foregroundStyle(MacDesignColor.brand)
                            .buttonStyle(.plain)
                            .disabled(!model.canRecoverRemoteRun)
                            .accessibilityIdentifier("chat.remote.resume")
                            Button(String(localized: "Check run status", table: "Chat")) {
                                model.recheckRemoteRun()
                            }
                            .font(.caption.weight(.medium))
                            .foregroundStyle(.secondary)
                            .buttonStyle(.plain)
                            .disabled(!model.canRecheckRemoteRun)
                            .accessibilityIdentifier("chat.remote.recheck")
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    if model.remoteRunRecovery == nil, model.remoteObservationNeedsAttention {
                        let observationText = model.remoteRecoveryError ?? String(localized: "Connection interrupted. Resume the existing remote run without sending a new message.", table: "Chat")
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(observationText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(observationText)
                            Spacer(minLength: 4)
                            Button(String(localized: "Retry")) { model.recheckRemoteRun() }
                                .font(.caption.weight(.medium))
                                .foregroundStyle(MacDesignColor.brand)
                                .buttonStyle(.plain)
                                .accessibilityIdentifier("chat.remote.recheck")
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    if let permissionError = model.selectedPermissionResolutionError {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(permissionError)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(permissionError)
                            Spacer(minLength: 4)
                            Button {
                                model.dismissPermissionResolutionError()
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 12))
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(String(localized: "Dismiss", table: "Chat"))
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    if let compactionSummary = model.v2CompactionSummary, !compactionSummary.isEmpty {
                        MacInlineNotice(
                            message: compactionSummary,
                            kind: .information,
                            dismiss: { model.dismissV2CompactionSummary() }
                        )
                        .accessibilityIdentifier("chat.v2.compactionBanner")
                    }
                    if let request = model.selectedPendingRemotePermission {
                        MacHostPermissionCard(
                            request: request,
                            allowOnce: {
                                model.resolvePermission(allow: true, scope: .once, requestID: request.id, expectedRequest: request)
                            },
                            allowConversation: {
                                model.resolvePermission(allow: true, scope: .conversation, requestID: request.id, expectedRequest: request)
                            },
                            allowAlways: {
                                model.resolvePermission(allow: true, scope: .always, requestID: request.id, expectedRequest: request)
                            },
                            deny: { model.resolvePermission(allow: false, requestID: request.id, expectedRequest: request) },
                            isResolving: model.isResolvingPermission,
                            provideInstruction: { text in
                                try await model.providePermissionInstruction(text, requestID: request.id, expectedRequest: request)
                            },
                            availableHeight: interruptionMaxHeight
                        )
                        .id(request.presentationIdentity)
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                    if let request = model.selectedPendingUserInputRequest {
                        MacUserInputCard(
                            request: request,
                            submit: { model.resolveUserInput(request: request, answers: $0) },
                            cancel: { model.resolveUserInput(request: request, answers: [], decline: true) },
                            later: { model.deferUserInputWait(request) },
                            errorMessage: model.selectedUserInputSubmissionError
                        )
                        .id(request.id)
                        .disabled(model.resolvingUserInputWaitIDs.contains(request.id))
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                    } else if let error = model.selectedUserInputSubmissionError {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(error)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(error)
                            Spacer(minLength: 4)
                            Button {
                                model.dismissUserInputSubmissionError()
                            } label: {
                                Image(systemName: "xmark")
                                    .font(.system(size: 12))
                                    .foregroundStyle(.secondary)
                            }
                            .buttonStyle(.plain)
                            .accessibilityLabel(String(localized: "Dismiss", table: "Chat"))
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    if model.hasDeferredUserInputWaits {
                        Button(String(localized: "Show pending questions")) { model.reopenUserInputWaits() }
                            .buttonStyle(MacActionButtonStyle())
                    }
                    if let error = model.selectedUserInputWaitError {
                        let waitErrorText = error.isEmpty
                            ? String(localized: "Unable to refresh pending questions. Please retry.")
                            : error
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(waitErrorText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(waitErrorText)
                            Spacer(minLength: 4)
                            Button(String(localized: "Show pending questions")) { model.reopenUserInputWaits() }
                                .font(.caption.weight(.medium))
                                .foregroundStyle(MacDesignColor.brand)
                                .buttonStyle(.plain)
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                    }
                    }
                    }
                    if model.isSelectedConversationDeleting {
                        HStack(spacing: 8) {
                            ProgressView().controlSize(.small)
                            Text(String(localized: "Deleting conversation…", table: "Chat"))
                                .font(.callout)
                                .foregroundStyle(.secondary)
                        }
                        .accessibilityElement(children: .combine)
                    }
                    if model.selectedDraftPersistenceFailed {
                        let draftErrorText = String(localized: "Local draft storage is unavailable. Keep this window open.", table: "Chat")
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.circle.fill")
                                .font(.system(size: 13))
                                .foregroundStyle(MacDesignColor.danger)
                                .accessibilityHidden(true)
                            Text(draftErrorText)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(3)
                                .truncationMode(.tail)
                                .textSelection(.enabled)
                                .help(draftErrorText)
                            Spacer(minLength: 4)
                            Button(String(localized: "Retry")) { model.retrySelectedDraftStorage() }
                                .font(.caption.weight(.medium))
                                .foregroundStyle(MacDesignColor.brand)
                                .buttonStyle(.plain)
                        }
                        .padding(.horizontal, 4)
                        .padding(.vertical, 4)
                        .accessibilityIdentifier("chat.draft-storage-error")
                    }
                    if showsComposer {
                    if let commandError { Text(commandError).foregroundStyle(MacDesignColor.danger).font(.callout) }
                    if let slashResult = slashCommandOutput {
                        VStack(alignment: .leading, spacing: 6) {
                            HStack {
                                Text(slashResult.title)
                                    .font(.callout.monospaced().weight(.semibold))
                                    .foregroundStyle(.primary)
                                Spacer()
                                Button {
                                    slashCommandOutput = nil
                                } label: {
                                    Image(systemName: "xmark")
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                }
                                .buttonStyle(.plain)
                            }
                            ScrollView {
                                Text(slashResult.output)
                                    .font(.callout)
                                    .textSelection(.enabled)
                                    .frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .frame(maxHeight: 200)
                        }
                        .padding(10)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                    }
                    if !modelSetupRequired || !model.selectedMessages.isEmpty { modelControls }
                    conversationControls
                    MacComposerView(
                        toolsetRuntime: model.composerToolsetRuntime,
                        state: model.selectedComposerState,
                        actions: composerActions,
                        composerFocused: composerFocused,
                        focusRequest: composerFocusRequest &+ localComposerFocusRequest,
                        isModelConfigured: !modelSetupRequired,
                        leadingControls: leadingComposerControls,
                        trailingControls: trailingComposerControls,
                        mentionCommand: handleComposerKey,
                        mentionEditor: AppleMentionEditor(mentions: mentions, caretRequest: caretRequest, selectionChanged: { range, marked in
                            selectionRange = range; composing = marked
                        }, applyEdit: { old, range, replacement in
                            let owner = model.selectedComposerState.conversationID
                            guard model.draft == old else { return false }
                            model.setDraft((old as NSString).replacingCharacters(in: range, with: replacement), conversationID: owner,
                                mentions: AppleDraftMention.replacing(model.draftMentions(owner), range: range, with: replacement))
                            return true
                        }, restore: { value, spans in model.setDraft(value, conversationID: model.selectedComposerState.conversationID, mentions: spans) },
                        pasted: { dismissedExpertMention = $0 }), localCommand: executeCommand,
                        quotedMessage: quotedMessage,
                        onDismissQuote: onDismissQuote
                    )
                    .overlay(alignment: .topLeading) {
                        if commandsVisible {
                            let candidates = visibleCommandCandidates
                            ExpertMentionPanel(candidates: candidates.map {
                                ExpertMentionCandidate(id: $0.rawValue, name: "/" + $0.rawValue, detail: $0.title)
                            }, highlightedID: highlightedCommand ?? candidates.first?.rawValue,
                            error: nil, select: completeCommand, accessibilityTitle: "composer.command.help", identifierPrefix: "chat.command.", showsAvatar: false)
                            .shadow(color: Color.black.opacity(0.14), radius: 12, y: 4)
                            .alignmentGuide(.top) { $0[.bottom] + 8 }
                        } else if expertMentionsVisible, let expertWorkspace {
                            ExpertMentionPanel(candidates: expertMentionCandidates,
                                highlightedID: highlightedExpertID ?? expertMentionCandidates.first?.id,
                                error: expertMentionFailure?.conversationID == model.selectedComposerState.conversationID
                                    ? expertMentionFailure?.message : expertWorkspace.directoryError, select: selectExpertMention)
                                .disabled(selectingExpertID != nil)
                                .shadow(color: Color.black.opacity(0.14), radius: 12, y: 4)
                                .alignmentGuide(.top) { $0[.bottom] + 8 }
                                .task(id: expertWorkspace.mainSourceReady) { await expertWorkspace.refreshExpertDirectory() }
                        }
                    }
                    .onChange(of: model.selectedComposerState.draft) { _, newDraft in
                        if !newDraft.isEmpty { showsCommandHelp = false }
                        highlightedCommand = nil
                        dismissedCommand = nil
                        commandError = nil
                        highlightedExpertID = nil
                        if dismissedExpertMention != model.draft { dismissedExpertMention = nil }
                    }
                    .onChange(of: model.isRunning) { _, running in if running { commandError = nil } }
                    .sheet(isPresented: $model.isModelSettingsPresented) {
                        MacConversationModelSettingsView(model: model)
                            .id(model.conversationModelKey)
                    }
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: MacDesignTokens.Layout.chatTranscriptMaxWidth)
                .frame(maxWidth: .infinity)
                .padding(.horizontal, MacDesignTokens.Layout.chatTranscriptHorizontalPadding)
                .padding(.top, MacDesignTokens.Spacing.md)
                .padding(.bottom, MacDesignTokens.Spacing.lg)
                .background(MacDesignColor.canvas)
                .zIndex(1)
                .accessibilityElement(children: .contain)
                .accessibilityIdentifier("chat.composer-region")
            }
            .clipped()
            .overlay {
                if isCanvasDropTargeted {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .strokeBorder(Color.primary.opacity(0.28), lineWidth: 1.5)
                        .padding(6)
                        .allowsHitTesting(false)
                }
            }
            .animation(MacDesignTokens.Motion.responsive, value: isCanvasDropTargeted)
            .onDrop(
                of: [UTType.fileURL.identifier, UTType.image.identifier],
                isTargeted: $isCanvasDropTargeted
            ) { providers in
                guard showsComposer, let conversationID = model.selectedConversationID else { return false }
                return model.importDroppedAttachments(providers, conversationID: conversationID)
            }
            // Do not animate this ancestor: permission changes can coincide
            // with streamed text reflow and must not animate the transcript.
        }
        .onChange(of: model.selectedComposerState.conversationID) { _, _ in
            pendingExpertReintroduction = nil
            expertMentionFailure = nil
            commandError = nil
            selectionRange = nil
            composing = false
            caretRequest = nil
            highlightedCommand = nil
            dismissedCommand = nil
            highlightedExpertID = nil
            dismissedExpertMention = nil
        }
        .confirmationDialog(String(localized: "Use the expert’s latest configuration?"), isPresented: expertReintroductionPresented) {
            Button(String(localized: "Reintroduce expert")) {
                guard let intent = pendingExpertReintroduction else { return }
                pendingExpertReintroduction = nil
                performExpertMention(intent, allowReintroduction: true)
            }
            Button(String(localized: "Cancel"), role: .cancel) { pendingExpertReintroduction = nil }
        } message: {
            Text(String(localized: "This adds a new expert context with the latest model and template. Previous replies stay in this conversation."))
        }
    }

    @ViewBuilder private var localRecoveryActions: some View {
        if model.canCancelLocalRecovery {
            Button(String(localized: "Cancel unfinished task", table: "Chat")) {
                model.stop()
            }
            .accessibilityIdentifier("chat.local.cancelUnfinished")
        }
        Button {
            Task { await model.checkLocalRunRecovery() }
        } label: {
            HStack(spacing: 6) {
                if model.isCheckingLocalRunRecovery {
                    ProgressView().controlSize(.small)
                }
                Text(String(localized: "Check execution status", table: "Chat"))
            }
        }
        .disabled(!model.canCheckLocalRunRecovery)
        .accessibilityIdentifier("chat.local.checkStatus")
        if model.canRetryLocalRunCancellation || model.isDeliveringLocalCancellation {
            Button {
                Task { await model.retryLocalRunCancellation() }
            } label: {
                HStack(spacing: 6) {
                    if model.isDeliveringLocalCancellation { ProgressView().controlSize(.small) }
                    Text(String(localized: "Retry cancellation delivery", table: "Chat"))
                }
            }
            .disabled(!model.canRetryLocalRunCancellation)
            .accessibilityIdentifier("chat.local.retryCancellation")
        }
        if model.canResumeLocalRun || model.isResumingLocalRun {
            Button {
                Task { await model.resumeLocalRun() }
            } label: {
                HStack(spacing: 6) {
                    if model.isResumingLocalRun { ProgressView().controlSize(.small) }
                    Text(String(localized: "Resume existing run", table: "Chat"))
                }
            }
            .disabled(!model.canResumeLocalRun)
            .accessibilityIdentifier("chat.local.resume")
        }
    }

    private var expertReintroductionPresented: Binding<Bool> {
        Binding(get: { pendingExpertReintroduction != nil }, set: { if !$0 { pendingExpertReintroduction = nil } })
    }
    private var expertMentionsVisible: Bool {
        composerFocused.wrappedValue && dismissedExpertMention != model.selectedComposerState.draft &&
            currentQuery != nil
    }
    private var expertMentionCandidates: [ExpertMentionCandidate] {
        guard let query = currentQuery?.query else { return [] }
        let members = expertWorkspace?.conversationAssociation.flatMap { $0.conversationID == model.selectedComposerState.conversationID ? $0.room.room.participants : nil } ?? []
        let candidates = (expertWorkspace?.directory ?? []).filter { agent in
            agent.availability == "active" && (query.isEmpty || agent.name.localizedCaseInsensitiveContains(query) || agent.description.localizedCaseInsensitiveContains(query))
        }.map { ExpertMentionCandidate(id: $0.id, name: $0.name, detail: $0.description) }
        return ExpertMentionCandidate.ordered(candidates, members: Set(members.filter(\.active).map(\.agentID)))
    }
    private func selectExpertMention(_ id: String) {
        let draft = model.selectedComposerState.draft
        guard selectingExpertID == nil, let workspace = expertWorkspace,
              expertMentionCandidates.contains(where: { $0.id == id }),
              let agent = workspace.directory.first(where: { $0.id == id }),
              let query = currentQuery else { return }
        performExpertMention(.init(query: query, agent: agent, owner: model.selectedComposerState.conversationID,
            draft: draft, persisted: model.selectedConversation?.isPersisted == true), allowReintroduction: false)
    }

    private func performExpertMention(_ intent: ExpertMentionIntent, allowReintroduction: Bool) {
        guard selectingExpertID == nil, let workspace = expertWorkspace,
              model.selectedComposerState.conversationID == intent.owner,
              model.selectedComposerState.draft == intent.draft else { return }
        selectingExpertID = intent.agent.id
        expertMentionFailure = nil
        Task { @MainActor in
            defer { selectingExpertID = nil }
            do {
                try await workspace.prepareExpertMention(agentID: intent.agent.id, expectedRevision: intent.agent.revision,
                    conversationID: intent.owner, isPersisted: intent.persisted, allowReintroduction: allowReintroduction, useMemberSnapshot: false)
                guard model.selectedComposerState.conversationID == intent.owner else { return }
                guard model.draft == intent.draft, currentQuery == intent.query else { return }
                let member = workspace.conversationAssociation.flatMap { $0.conversationID == intent.owner ? $0.room.room.participants.first { $0.active && $0.agentID == intent.agent.id } : nil }
                let inserted = AppleDraftMention.insertion(text: intent.draft, range: intent.query.range, name: member?.displayName ?? intent.agent.name,
                    expert: .init(agentID: intent.agent.id, agentRevision: member?.agentRevision ?? intent.agent.revision,
                        participantID: member?.id, contextConversationID: member?.contextConversationID),
                    mentions: mentions, sourceID: model.mainExpertDraftSource(intent.owner), epoch: workspace.mainSourceEpoch?(intent.owner))
                let previous = AppleMentionEditor.Snapshot(text: intent.draft, mentions: mentions, caret: NSMaxRange(intent.query.range))
                model.setDraft(inserted.text, conversationID: intent.owner, mentions: inserted.mentions)
                caretRequest = .init(location: inserted.caret, before: previous)
                selectionRange = NSRange(location: inserted.caret, length: 0)
                highlightedExpertID = nil
                localComposerFocusRequest &+= 1
                composerFocused.wrappedValue = true
            } catch MacExpertMentionPreparationError.reintroductionRequired {
                guard model.selectedComposerState.conversationID == intent.owner else { return }
                pendingExpertReintroduction = intent
            } catch {
                expertMentionFailure = (intent.owner, error.localizedDescription)
                await workspace.refreshExpertDirectory()
            }
        }
    }
    nonisolated static func shouldShowCommandPanel(
        focused: Bool,
        dismissedCommand: String?,
        draft: String
    ) -> Bool {
        focused && dismissedCommand != draft && !ComposerCommand.candidates(draft).isEmpty
    }

    private var visibleCommandCandidates: [ComposerCommand] {
        if showsCommandHelp && model.draft.isEmpty {
            return ComposerCommand.candidates("/")
        }
        return ComposerCommand.candidates(model.draft)
    }

    private var commandsVisible: Bool {
        (showsCommandHelp && composerFocused.wrappedValue) || Self.shouldShowCommandPanel(
            focused: composerFocused.wrappedValue,
            dismissedCommand: dismissedCommand,
            draft: model.draft
        )
    }
    private func completeCommand(_ id: String) {
        showsCommandHelp = false
        model.setDraft("/" + id + " ", conversationID: model.selectedComposerState.conversationID)
        localComposerFocusRequest &+= 1
        composerFocused.wrappedValue = true
    }
    private func handleComposerKey(_ key: String) -> Bool {
        guard commandsVisible else { return handleExpertMentionKey(key) }
        let candidates = visibleCommandCandidates
        guard !candidates.isEmpty else { return false }
        if key == "dismiss" {
            showsCommandHelp = false
            dismissedCommand = model.draft
            return true
        }
        let index = candidates.firstIndex { $0.rawValue == highlightedCommand } ?? 0
        if key == "accept" {
            if !showsCommandHelp, let parsed = ComposerCommand.parse(model.draft), parsed.command != nil {
                _ = executeCommand()
            } else {
                completeCommand(candidates[index].rawValue)
            }
        } else {
            highlightedCommand = candidates[(index + (key == "up" ? -1 : 1) + candidates.count) % candidates.count].rawValue
        }
        return true
    }
    private func executeCommand() -> Bool {
        guard let parsed = ComposerCommand.parse(model.draft) else { return false }
        let rawDraft = model.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let command = parsed.command else {
            commandError = ComposerCommand.invalidMessage; return true
        }
        if command.runsInCore(argument: parsed.argument) {
            let convID = model.selectedComposerState.conversationID
            showsCommandHelp = false
            commandError = nil
            model.setDraft("", conversationID: convID)
            do {
                let result = try MacApplicationPort.shared.executeSlashCommand(
                    conversationID: convID.isEmpty ? nil : convID,
                    input: rawDraft
                )
                if !result.ok || result.kind == "error" {
                    commandError = result.output ?? ComposerCommand.invalidMessage
                } else if result.kind == "prompt", let prompt = result.prompt, !prompt.isEmpty {
                    model.setDraft(prompt, conversationID: convID)
                    model.send()
                } else if result.kind == "action" {
                    if let out = result.output, !out.isEmpty {
                        slashCommandOutput = (result.title ?? "/\(command.rawValue)", out)
                    }
                    if result.action == "new_conversation" {
                        slashCommandOutput = nil
                        model.newConversation()
                    } else if result.action == "stop" {
                        _ = model.stopComposerRun(conversationID: convID)
                    } else if result.action == "steer_now" {
                        _ = model.stopComposerRun(conversationID: convID)
                        if let prompt = result.prompt, !prompt.isEmpty {
                            model.setDraft(prompt, conversationID: convID)
                            model.send()
                        }
                    }
                } else if let out = result.output, !out.isEmpty {
                    slashCommandOutput = (result.title ?? "/\(command.rawValue)", out)
                }
            } catch {
                commandError = error.localizedDescription
            }
            return true
        }
        if command == .model {
            guard MacExecutionBackendPolicy.requiresNolaModel(model.executionBackend.id),
                  model.selectedModelOption != nil else {
                commandError = String(localized: "Model settings are unavailable for the current backend.")
                return true
            }
        }
        if command == .stop {
            guard model.stopComposerRun(conversationID: model.selectedComposerState.conversationID) else {
                commandError = NSLocalizedString("composer.command.noRun", value: "No task is running.", comment: "Command feedback"); return true
            }
        }
        showsCommandHelp = false
        model.setDraft("", conversationID: model.selectedComposerState.conversationID)
        switch command {
        case .model: model.isModelSettingsPresented = true
        case .search: model.transcriptSearchText = parsed.argument; model.isTranscriptSearchVisible = true
        case .help:
            showsCommandHelp = true
            localComposerFocusRequest &+= 1
            composerFocused.wrappedValue = true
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
        if command == "accept" { selectExpertMention(candidates[index].id) }
        else { highlightedExpertID = candidates[(index + (command == "up" ? -1 : 1) + candidates.count) % candidates.count].id }
        return true
    }

    private var hasInterruption: Bool {
        (model.localRunRecovery?.conversationID == model.selectedConversationID && model.localRunRecovery != nil)
            || (model.localSubmissionFailure?.conversationID == model.selectedConversationID && model.localSubmissionFailure != nil)
            || (model.remotePendingSubmission?.identity.conversation_id == model.selectedConversationID && model.remotePendingSubmission != nil)
            || (model.remoteRunRecovery?.conversationID == model.selectedConversationID && model.remoteRunRecovery != nil)
            || (model.remoteRunRecovery == nil && model.remoteObservationNeedsAttention)
            || model.selectedPendingRemotePermission != nil
            || model.selectedPermissionResolutionError != nil
            || model.selectedPendingUserInputRequest != nil
            || model.hasDeferredUserInputWaits
            || model.selectedUserInputWaitError != nil
            || model.selectedUserInputSubmissionError != nil
            || model.canCancelRejectedUIQueue
            || model.v2CompactionSummary != nil
            || MacExpertPermissionDock.hasControls(workspace: expertWorkspace, conversationID: model.selectedConversationID)
    }
}

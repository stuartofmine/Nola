// SPDX-License-Identifier: AGPL-3.0-only
// File Overview:
// - Purpose: Implements the chat-first macOS workspace and its native desktop interaction model.

import AppKit
import Combine
import Observation
import SwiftUI

@MainActor
private final class TitleEditorAnchorRef {
    weak var view: NSView?
}

private struct TitleEditorBoundsAnchor: NSViewRepresentable {
    let ref: TitleEditorAnchorRef

    func makeNSView(context: Context) -> NSView {
        let view = NSView(frame: .zero)
        ref.view = view
        return view
    }

    func updateNSView(_ nsView: NSView, context: Context) {
        ref.view = nsView
    }
}

private func macHostText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    guard keyed == key else { return keyed }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

/// A navigation intent includes its model mutations, not just its destination.
/// In particular, a cancelled editor exit must not create/select a conversation.
@MainActor
struct MacWorkspaceNavigationActions {
    let model: MacWorkspaceModel
    let extensions: MacExtensionsNavigationState
    let currentSection: () -> MacWorkspaceSection
    let setSection: (MacWorkspaceSection) -> Void
    var focusNewConversation: (String) -> Void = { _ in }

    func navigate(to section: MacWorkspaceSection,
                  ifStillValid: @escaping () -> Bool = { true },
                  then action: @escaping () -> Void = {}) {
        let commit = {
            guard ifStillValid() else { return }
            setSection(section)
            action()
        }
        if currentSection() == .extensions && section != .extensions {
            extensions.requestLeave(commit)
        } else { commit() }
    }

    func newConversation() {
        navigate(to: .chat, then: {
            model.requestNewConversation(shouldSelect: { currentSection() == .chat }) { id, selected in
                if selected { focusNewConversation(id) }
            }
        })
    }

    func selectConversation(_ id: String) {
        navigate(to: .chat, ifStillValid: { model.conversations.contains(where: { $0.id == id }) }) {
            model.selectedConversationID = id
        }
    }
}

@MainActor
struct MacDeferredTextReader: View {
    private struct Request: Hashable {
        var partIndex = 0
        var offset: UInt64 = 0
        var retry = 0
    }

    let content: MacDeferredMessageContent
    var store: MacApplicationPort = .shared
    var onPageLoaded: ((MacCanonicalTextRange) -> Void)? = nil
    @Environment(\.dismiss) private var dismiss
    @State private var request = Request()
    @State private var previous: [Request] = []
    @State private var readModel = MacOriginalTextReadModel()
    private var page: MacCanonicalTextRange? { readModel.page }
    private var failed: Bool { readModel.failed }

    var body: some View {
        VStack(spacing: 0) {
            HStack {
                Text("history.reader.title", tableName: "Chat")
                    .font(.headline)
                Spacer()
                Button {
                    readModel.invalidate()
                    dismiss()
                } label: { Text("history.reader.close", tableName: "Chat") }
                .keyboardShortcut(.cancelAction)
            }
            .padding(20)
            Divider()
            Group {
                if let page {
                    // Range loading bounds storage work; native text storage
                    // also bounds layout work to the viewport. A single SwiftUI
                    // Text still measures the entire multilingual page on every
                    // size proposal and can stall navigation for minutes.
                    MacSelectableResponseText(text: page.text)
                    .id(request)
                    .accessibilityIdentifier("chat.deferredText.page")
                } else if failed {
                    VStack(spacing: 12) {
                        Text("history.reader.failure", tableName: "Chat")
                        Button {
                            readModel.invalidate()
                            request.retry += 1
                        } label: { Text("history.reader.retry", tableName: "Chat") }
                    }
                } else { ProgressView() }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            Divider()
            HStack(spacing: 12) {
                Button {
                    readModel.invalidate()
                    previous.removeAll()
                    request = Request()
                } label: { Text("history.reader.start", tableName: "Chat") }
                .disabled(request.partIndex == 0 && request.offset == 0)
                .accessibilityIdentifier("chat.deferredText.start")
                .keyboardShortcut(.upArrow, modifiers: [.command, .option])
                Button {
                    if let prior = previous.popLast() {
                        readModel.invalidate()
                        request = prior
                    }
                } label: { Text("history.reader.previous", tableName: "Chat") }
                .disabled(previous.isEmpty)
                .accessibilityIdentifier("chat.deferredText.previous")
                .keyboardShortcut(.leftArrow, modifiers: [.command, .option])
                Spacer()
                if let page {
                    let progress = page.totalUTF8Bytes > 0
                        ? min(100, max(1, Int((Double(page.nextOffsetBytes) / Double(page.totalUTF8Bytes)) * 100.0))) : 100
                    Text(verbatim: "#\(previous.count + 1) · \(progress)%")
                        .font(.caption.monospacedDigit())
                        .foregroundStyle(.secondary)
                }
                Button { advance() } label: { Text("history.reader.next", tableName: "Chat") }
                .disabled(page == nil || (page?.endOfContent == true && request.partIndex + 1 >= content.parts.count))
                .accessibilityIdentifier("chat.deferredText.next")
                .keyboardShortcut(.rightArrow, modifiers: [.command, .option])
            }
            .padding(20)
        }
        .frame(minWidth: 560, idealWidth: 760, minHeight: 420, idealHeight: 600)
        .background(MacDesignColor.canvas)
        .task(id: request) { await load() }
        .onDisappear { readModel.invalidate() }
    }

    private func advance() {
        guard let page else { return }
        readModel.invalidate()
        previous.append(request)
        // Navigation metadata is bounded too; older pages remain reachable from Start.
        if previous.count > 64 { previous.removeFirst() }
        if page.endOfContent {
            request = Request(partIndex: request.partIndex + 1)
        } else { request = Request(partIndex: request.partIndex, offset: page.nextOffsetBytes) }
    }

    private func load() async {
        guard content.parts.indices.contains(request.partIndex) else {
            readModel.rejectInvalidSelection()
            return
        }
        let requested = request
        let reference = content.parts[requested.partIndex]
        let conversationID = content.conversationID
        let reader = store
        let input = MacOriginalTextReadModel.Request(conversationID: conversationID,
            reference: reference, offsetBytes: requested.offset)
        let result = await readModel.load(input) { input, cancellation in
            let task = Task.detached(priority: .userInitiated) {
                try Task.checkCancellation()
                return try reader.readConversationTextRange(input.conversationID,
                    messageID: input.reference.messageID, partID: input.reference.partID,
                    offsetBytes: input.offsetBytes, cancellation: cancellation)
            }
            return try await withTaskCancellationHandler {
                try await task.value
            } onCancel: {
                cancellation.cancel()
                task.cancel()
            }
        }
        guard !Task.isCancelled, request == requested, readModel.selection == input,
              let result else { return }
        onPageLoaded?(result)
    }
}

enum MacWorkspaceLayoutMode: Equatable {
    case threeColumn
    case inspectorOverlay
    case compactOverlay

    static func resolve(width: CGFloat, sidebarWidth: CGFloat = MacDesignTokens.Layout.sidebarWidth) -> MacWorkspaceLayoutMode {
        let requiredWidth = sidebarWidth + MacWorkspaceColumnMetrics.minimumConversationWidth
            + MacWorkspaceColumnMetrics.minimumInspectorWidth + 2
        if width >= max(962, requiredWidth) { return .threeColumn }
        if width >= 701 { return .inspectorOverlay }
        return .compactOverlay
    }
}

enum MacWorkspaceColumnMetrics {
    static let minimumSidebarWidth: CGFloat = 220
    static let maximumSidebarWidth: CGFloat = 360
    static let preferredSidebarWidth: CGFloat = MacDesignTokens.Layout.sidebarWidth
    static let minimumConversationWidth: CGFloat = 420
    static let minimumInspectorWidth: CGFloat = 320
    static let maximumInspectorWidth: CGFloat = 480
    static let preferredInspectorWidth: CGFloat = 360

    static func inspectorWidth(availableWidth: CGFloat, sidebarWidth: CGFloat, storedWidth: CGFloat
    ) -> CGFloat {
        let spaceAfterConversation = availableWidth - sidebarWidth - minimumConversationWidth - 2
        let availableInspectorWidth = min(availableWidth <= 1_000 ? 380 : maximumInspectorWidth, spaceAfterConversation)
        let effectiveMaximum = max(minimumInspectorWidth, availableInspectorWidth)
        return min(effectiveMaximum, max(minimumInspectorWidth, storedWidth))
    }
}

private enum MacWorkspaceOverlay: Equatable {
    case sidebar
    case inspector
}

/// Owns the reference-backed workspace model through SwiftUI's lazy
/// `StateObject` initialization boundary. `State(initialValue:)` evaluates its
/// model expression every time SwiftUI reconstructs the View value, even when
/// the existing State is retained; because `MacWorkspaceModel` restores the
/// canonical transcript in its initializer, that produced repeated database
/// reads and observation publications during one window launch.
@MainActor
private final class MacWorkspaceModelOwner: ObservableObject {
    let model: MacWorkspaceModel

    init(model: MacWorkspaceModel) { self.model = model }

    deinit {
        // SwiftUI may release the window owner without another view callback.
        // The owner is not retained by the model's tasks, so this still breaks
        // a detached projection task's strong reference to its Workspace.
        let detachedModel = model
        Task { @MainActor in detachedModel.presentationDidDetach() }
    }
}

struct MacChatWorkspaceView: View {
    private let forcesInspectorVisible: Bool
    private let remoteHost: any MacRemoteAgentRunning
    private let hostConfigurationStore: MacRemoteHostConfigurationStore
    private let inspectorDependencies: MacInspectorDependencies
    private let previewRepository: MacCanonicalConversationRepository
    @Environment(\.macActivityApplicationClient) private var activityClient
    @StateObject private var modelOwner: MacWorkspaceModelOwner
    @StateObject private var roomWorkspace: MacAgentRoomWorkspace
    @State private var returningExpertChild: (parentID: String, agentID: String)?
    @State private var expertChildPresentation: MacExpertChildPresentation?
    @State private var showsExpertManagement = false
    @State private var opensLibraryAfterPicker = false
    @State private var showsAgentRooms = false
    @State private var showsExternalTerminal = false
    private struct WorktreeRequest: Identifiable {
        let id = UUID()
        let conversationID: String?
        let repository: URL
    }
    @State private var worktreeRequest: WorktreeRequest?
    @State private var openPeerTabs: [MacWorkspacePeerTab] = []
    @State private var activePeerTab: MacWorkspacePeerTab?
    @State private var connectionsSection: MacConnectionsSection = .sharing
    @State private var connectionsSectionRevision = 0
    private struct HostChatsRequest: Identifiable {
        let id = UUID()
        let savedHostID: String?
    }
    @State private var hostChatsRequest: HostChatsRequest?
    @State private var verifyTabSession: AppleVerifySession?
    @State private var lastWorkerPanel: AppleVerifySession?
    @State private var selectingPickerExpertID: String?
    @State private var pendingPickerReintroduction: (agent: MacPersistentAgent, owner: String)?
    @State private var messageEditSession: MacMessageEditSession?
    @State private var messageEditError: String?
    @State private var quotesByConversation: [String: MacComposerQuotedMessage] = [:]
    private var expertSelection: Set<String> { Set((model.selectedConversationID.map(model.draftMentions) ?? []).map { $0.expert.agentID }) }
    private func appendMention(_ expert: AppleMainExpertSelectionEntry, name: String, owner: String) {
        let insertion = AppleDraftMention.insertion(text: model.draft, range: NSRange(location: model.draft.utf16.count, length: 0),
            name: name, expert: expert, mentions: model.draftMentions(owner),
            sourceID: model.mainExpertDraftSource(owner), epoch: roomWorkspace.mainSourceEpoch?(owner))
        model.setDraft(insertion.text, conversationID: owner, mentions: insertion.mentions)
    }

    private func selectExpertFromPicker(_ agent: MacPersistentAgent, owner: String, allowReintroduction: Bool) {
        guard selectingPickerExpertID == nil else { return }
        selectingPickerExpertID = agent.id
        roomWorkspace.directoryError = nil
        let persisted = model.selectedConversation?.isPersisted == true
        Task { @MainActor in
            defer { selectingPickerExpertID = nil }
            do {
                try await roomWorkspace.prepareExpertMention(agentID: agent.id, expectedRevision: agent.revision,
                    conversationID: owner, isPersisted: persisted, allowReintroduction: allowReintroduction,
                    useMemberSnapshot: false)
                guard model.selectedConversationID == owner else { return }
                let member = roomWorkspace.conversationAssociation.flatMap {
                    $0.conversationID == owner ? $0.room.room.participants.first { $0.active && $0.agentID == agent.id } : nil
                }
                appendMention(.init(agentID: agent.id, agentRevision: member?.agentRevision ?? agent.revision,
                        participantID: member?.id, contextConversationID: member?.contextConversationID),
                    name: member?.displayName ?? agent.name, owner: owner)
                showsAgentRooms = false
            } catch MacExpertMentionPreparationError.reintroductionRequired {
                guard model.selectedConversationID == owner else { return }
                pendingPickerReintroduction = (agent, owner)
            } catch {
                roomWorkspace.directoryError = error.localizedDescription
                await roomWorkspace.refreshExpertDirectory()
            }
        }
    }
    private var model: MacWorkspaceModel { modelOwner.model }
    @Environment(\.desktopPluginClient) private var pluginClient
    @State private var pluginLibrary: MacDesktopPluginLibrary?
    @State private var pluginLibraryError: String?
    @State private var daemonPluginPages: [MacPluginPageSummary] = []
    @State private var selectedPluginPage: MacPluginPageSummary?
    @State private var showCreateProgress = false
    @State private var pluginPageBadges: [String: Int] = [:]
    @State private var pluginRefresh = 0
    @State private var selectedSection: MacWorkspaceSection

    private var mergedPluginPages: [MacPluginPageSummary] {
        var result = daemonPluginPages
        var seenIDs = Set(daemonPluginPages.map(\.id))
        if let legacyPages = pluginLibrary?.workspacePages {
            for legacy in legacyPages where seenIDs.insert(legacy.id).inserted {
                result.append(MacPluginPageSummary(id: legacy.id, pluginId: legacy.package, title: legacy.title,
                        renderMode: "html"))
            }
        }
        return result
    }

    private var navigationActions: MacWorkspaceNavigationActions {
        MacWorkspaceNavigationActions(model: model, extensions: extensionsNavigation,
            currentSection: { selectedSection }, setSection: {
                if $0 != .pluginPage { selectedPluginPage = nil }
                selectedSection = $0
            },
            focusNewConversation: { focusComposer(in: $0) })
    }

    private func focusComposer(in conversationID: String?) {
        composerFocusTask?.cancel()
        composerFocusTask = Task { @MainActor in
            await Task.yield()
            guard !Task.isCancelled, model.selectedConversationID == conversationID, selectedSection == .chat,
                  !model.isTranscriptSearchVisible, !model.selectedHandoffLocked else { return }
            composerFocusRequest &+= 1
            composerFocused = true
        }
    }

    private func requestComposerFocus() {
        guard !model.selectedHandoffLocked else { return }
        composerFocusTask?.cancel()
        composerFocusRequest &+= 1
        composerFocused = true
    }
    private var sectionSelection: Binding<MacWorkspaceSection> {
        Binding(get: { selectedSection }, set: { section in
            guard section != selectedSection else { return }
            navigationActions.navigate(to: section)
        })
    }
    @State private var pendingPaletteNavigation: (() -> Void)?

    private func performAfterPaletteDismissal(_ action: @escaping () -> Void) {
        pendingPaletteNavigation = action
        showsCommandPalette = false
    }
    @StateObject private var inspectorNavigation: MacInspectorNavigationState
    @StateObject private var dataNavigation: MacDataCenterNavigationState = {
        let state = MacDataCenterNavigationState()
        #if DEBUG
        if ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] != nil,
           let raw = ProcessInfo.processInfo.environment["NOLA_CAPTURE_DATA_SECTION"]
               ?? ProcessInfo.processInfo.environment["NOLA_CAPTURE_SECTION"],
           let parsed = MacDataCenterSection(rawValue: raw) { state.section = parsed }
        #endif
        return state
    }()
    @StateObject private var automationNavigation = MacAutomationCenterNavigationState()
    @StateObject private var extensionsNavigation = MacExtensionsNavigationState()
    @State private var columnVisibility = NavigationSplitViewVisibility.all
    @AppStorage("nola.mac.sidebar.width") private var storedSidebarWidth = Double(
        MacWorkspaceColumnMetrics.preferredSidebarWidth)
    @State private var showsInspector = false
    @State private var dispatch = MacDispatchModel()
    @AppStorage("nola.mac.inspector.width") private var storedInspectorWidth = Double(
        MacWorkspaceColumnMetrics.preferredInspectorWidth)
    @State private var layoutMode = MacWorkspaceLayoutMode.threeColumn
    @State private var hasResolvedLayout = false
    @State private var activeOverlay: MacWorkspaceOverlay?
    @State private var codeReference: MacCodeReference?
    @State private var blockedFileReference: MacCodeReference?
    @State private var detailScrollPositions = MacDetailScrollPositions()
    @State private var localPreviewOwner: String?
    @State private var localPreviewSourceConfirmed = false
    private var canReadLocalConversationFiles: Bool {
        localPreviewSourceConfirmed && localPreviewOwner == model.selectedConversationID && model.executionHost == .local
    }
    private var isManagementContent: Bool { selectedSection != .chat || activePeerTab != nil }
    private var handoffCovered: Bool {
        selectedSection == .chat && activePeerTab == nil && model.selectedHandoffLocked
    }
    @State private var sidebarDragStartWidth: CGFloat?
    @State private var inspectorDragStartWidth: CGFloat?
    @State private var showsCommandPalette = false
    @State private var remoteHostConnectionState: MacRemoteHostConnectionState
    @State private var recheckingFailedHost = false
    @State private var executionBackendCatalog = MacExecutionBackendCatalogStore.shared
    @State private var externalModelPreferencesRevision = 0
    @State private var remoteExecutionBackends: [MacRemoteExecutionBackend] = []
    @State private var remoteHostVerificationRevision = 0
    private struct RemoteWorkspaceBrowserSession: Identifiable {
        let id = UUID()
        let configuration: MacRemoteHostConfiguration
    }

    @State private var showsRemoteHostWorkspacePopover = false
    @State private var showsHeaderRemoteHostWorkspacePopover = false
    @State private var remoteWorkspaceBrowserSession: RemoteWorkspaceBrowserSession?
    @State private var activeRemoteWorkspaceRoot: String?
    @State private var activeRemoteWorkspaceIsScratch = false
    @State private var isSwitchingRemoteWorkspace = false
    @State private var remoteWorkspaceSwitchError: String?
    @FocusState private var composerFocused: Bool
    @State private var composerFocusRequest = 0
    @State private var composerFocusTask: Task<Void, Never>?
    @State private var isEditingTitle = false
    @State private var editingTitleConversationID: String?
    @State private var inlineTitleDraft = ""
    @State private var titleClickOutsideMonitor: Any?
    @State private var titleEditorAnchor = TitleEditorAnchorRef()
    @State private var isTitleHovered = false
    @State private var isSidebarDividerHovered = false
    @State private var isInspectorDividerHovered = false
    @State private var liveSidebarDragWidth: CGFloat?
    @State private var liveInspectorDragWidth: CGFloat?
    @State private var leadingTrafficLightInset: CGFloat = 76
    @State private var trafficLightCenterY: CGFloat = 16
    @FocusState private var titleFocused: Bool
    private let isMainChatWindow: Bool
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale

    init(initialConversationID: String? = nil, initialInspectorCaptureTab: String? = nil,
        forcesInspectorVisible: Bool = false, canonicalRepository: MacCanonicalConversationRepository,
        localAgentRuntime: any MacLocalAgentRuntime, remoteHost: any MacRemoteAgentRunning,
        inspectorDependencies: MacInspectorDependencies, model injectedModel: MacWorkspaceModel? = nil,
        hostConfigurationStore: MacRemoteHostConfigurationStore = .shared) {
        self.isMainChatWindow = initialConversationID == nil
        self.forcesInspectorVisible = forcesInspectorVisible
        _showsInspector = State(initialValue: forcesInspectorVisible)
        self.remoteHost = remoteHost
        self.hostConfigurationStore = hostConfigurationStore
        _remoteHostConnectionState = State(initialValue: hostConfigurationStore.isConfigured ? .unverified : .notConfigured)
        self.inspectorDependencies = inspectorDependencies
        self.previewRepository = canonicalRepository
        let roomExecution = MacRoomExecutionService(repository: canonicalRepository,
            localRuntime: localAgentRuntime, remoteHost: remoteHost)
        let roomWorkspace = MacAgentRoomWorkspace(service: canonicalRepository.makeAgentRoomService(),
            executeOwner: { try await roomExecution.execute($0, intent: $1) })
        roomWorkspace.requiresMainSource = true
        roomWorkspace.prepareOwner = { try await roomExecution.prepare($0) }
        roomWorkspace.recoverOwner = { receipt, _ in
            guard let context = receipt.contextConversationID else { throw MacEditedResendError.sourceUnavailable }
            roomExecution.observe(contextID: context)
        }
        roomWorkspace.cancelPreparedOwner = { try await roomExecution.cancelPrepared($0) }
        roomWorkspace.executionService = roomExecution
        roomWorkspace.agentModelOptions = { try canonicalRepository.agentModelOptions() }
        roomWorkspace.agentReasoningEfforts = { try canonicalRepository.agentReasoningEfforts(modelSelectionID: $0) }
        let roomRouting = canonicalRepository.makeRoomRoutingService()
        roomWorkspace.routeSubmission = { try await roomRouting.route($0, room: $1) }
        _roomWorkspace = StateObject(wrappedValue: roomWorkspace)
        _inspectorNavigation = StateObject(wrappedValue: MacInspectorNavigationState(captureTab: initialInspectorCaptureTab))
        _modelOwner = StateObject(wrappedValue: MacWorkspaceModelOwner(model: injectedModel ?? MacWorkspaceModel(
                        initialConversationID: initialConversationID, createMissingConversation: false,
                        canonicalRepository: canonicalRepository, localAgentRuntime: localAgentRuntime,
                        remoteHost: remoteHost)))
        _selectedSection = State(initialValue: forcesInspectorVisible ? .chat : MacWorkspaceSection.initialSection())
    }

    private var workspaceCanvas: some View {
        GeometryReader { geometry in
            let resolvedLayoutMode = MacWorkspaceLayoutMode.resolve(width: geometry.size.width,
                sidebarWidth: columnVisibility == .detailOnly ? 0 : sidebarWidth(availableWidth: geometry.size.width))

            ZStack {
                if isMainChatWindow {
                    MacMainChatWindowIdentifierTag(identifier: "nola.main.chat")
                        .frame(width: 0, height: 0)
                }
                MacWorkspaceBackground()
                    .ignoresSafeArea()

                VStack(spacing: 0) {
                workspaceHeader(availableWidth: geometry.size.width, resolvedLayoutMode: resolvedLayoutMode)
                HStack(spacing: 0) {
                    if resolvedLayoutMode != .compactOverlay,
                       columnVisibility != .detailOnly {
                        HStack(spacing: 0) {
                            workspaceSidebar
                                .frame(width: sidebarWidth(availableWidth: geometry.size.width))
                                .background(MacDesignColor.sidebar)
                            sidebarResizeHandle(availableWidth: geometry.size.width)
                        }
                        .transition(.move(edge: .leading).combined(with: .opacity))
                    }

                    workspaceContent
                        .environment(\.macUsesGlobalWorkspaceChrome, true)
                        // Chrome transitions must not interpolate transcript layout or text.
                        .transaction(value: showsInspector) { $0.animation = nil }
                        .transaction(value: activeOverlay) { $0.animation = nil }
                        .transaction(value: columnVisibility) { $0.animation = nil }
                        .frame(minWidth: MacWorkspaceColumnMetrics.minimumConversationWidth, maxWidth: .infinity,
                            maxHeight: .infinity)
                        .disabled(handoffCovered)
                        .allowsHitTesting(!handoffCovered)
                        .accessibilityHidden(handoffCovered)
                        .opacity(handoffCovered ? 0 : 1)
                        .overlay {
                            if handoffCovered {
                                MacHandoffCover(recentUserRows: model.selectedMessages.suffix(6).map { $0.role == .user })
                            }
                        }
                        .transaction(value: handoffCovered) { $0.animation = nil }

                    if resolvedLayoutMode == .threeColumn,
                       !isManagementContent, !handoffCovered, (showsInspector || forcesInspectorVisible) {
                        HStack(spacing: 0) {
                            inspectorResizeHandle(availableWidth: geometry.size.width)
                            inspectorContent(showsHeader: false)
                                .frame(width: inspectorWidth(availableWidth: geometry.size.width))
                        }
                        .transition(.move(edge: .trailing).combined(with: .opacity))
                    }
                }

                }
                workspaceOverlay(availableWidth: geometry.size.width)
                    .padding(.top, 52)
                    .zIndex(10)
            }
            .task(id: resolvedLayoutMode) {
                await Task.yield()
                guard !Task.isCancelled else { return }
                let previousLayoutMode = layoutMode
                layoutMode = resolvedLayoutMode
                if hasResolvedLayout, previousLayoutMode == .threeColumn, resolvedLayoutMode != .threeColumn,
                   showsInspector || forcesInspectorVisible {
                    if forcesInspectorVisible { activeOverlay = .inspector }
                    else { showsInspector = false; activeOverlay = nil }
                } else if resolvedLayoutMode == .threeColumn { activeOverlay = nil }
                hasResolvedLayout = true
                if forcesInspectorVisible, resolvedLayoutMode != .threeColumn { activeOverlay = .inspector }
            }
        }
        .ignoresSafeArea(.container, edges: .top)
        .animation(MacDesignTokens.Motion.structure, value: columnVisibility)
        .animation(MacDesignTokens.Motion.structure, value: showsInspector)
        .animation(MacDesignTokens.Motion.structure, value: activeOverlay)
        .animation(MacDesignTokens.Motion.pageChange, value: selectedSection)
        .toolbar(removing: .sidebarToggle)
        .controlSize(.regular)
        .font(.system(size: 13))
        .onAppear {
            model.remoteObservationForegroundChanged(NSApplication.shared.isActive)
            model.presentationDidAttach()
        }
        .onDisappear {
            composerFocusTask?.cancel()
            model.presentationDidDetach()
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            model.remoteObservationForegroundChanged(true)
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.willResignActiveNotification)) { _ in
            model.remoteObservationForegroundChanged(false)
        }
        .background {
            MacDesignColor.canvas.ignoresSafeArea()
                .onReceive(NotificationCenter.default.publisher(for: .macBotDidSave)) { notification in
                    if let bot = notification.object as? MacBotRecord { model.applySavedBot(bot) }
                }
        }
    }

    private var mentionProfile: AppleMentionProfileActions {
        .init(description: { expert in
            guard let association = roomWorkspace.conversationAssociation, association.conversationID == model.selectedConversationID else { return nil }
            return association.room.room.participants.first { $0.id == expert.participantID && $0.contextConversationID == expert.contextConversationID && $0.agentRevision == expert.agentRevision }?.description
        }, history: openMentionHistory)
    }

    private func childPage(parent: String, offset: Int) async throws -> AppleExpertChildConversations {
        guard model.selectedConversationID == parent else { throw CancellationError() }
        let service = roomWorkspace.service
        if try model.isLocalConversationSource(parent) {
            return try await MacConversationReadTask.run { try service.childConversations(conversationID: parent, offset: offset) }
        }
        guard model.executionHost == .remote else { throw MacRemoteHostError.invalidResponse }
        let value = try await model.expertRoomCommand(owner: parent, command: .object([
            "type": .string("child_conversations"), "conversation_id": .string(parent),
            "limit": .signedInteger(32), "offset": .signedInteger(Int64(offset))]))
        let page = try JSONDecoder().decode(AppleExpertChildConversations.self, from: JSONEncoder().encode(value))
        try page.validate(parentID: parent, offset: offset)
        return page
    }

    private func readRemoteChild(_ presentation: MacExpertChildPresentation, before: Int64?) async throws -> MacExpertChildHistoryReader.Page {
        let parent = presentation.parentID
        guard let identity = presentation.remoteIdentity, model.executionHost == .remote,
              identity == model.mainExpertSourceIdentity(parent), try !model.isLocalConversationSource(parent) else { throw MacRemoteHostError.invalidResponse }
        let value = try await model.expertRoomCommand(owner: parent, command: .object([
            "type": .string("child_history"), "conversation_id": .string(parent),
            "child_conversation_id": .string(presentation.child.id), "before_ordinal": before.map(MacCanonicalJSONValue.signedInteger) ?? .null,
            "limit": .signedInteger(16), "content_byte_limit": .signedInteger(160_000)]))
        guard identity == model.mainExpertSourceIdentity(parent) else { throw CancellationError() }
        let page = try JSONDecoder().decode(MacExpertChildHistoryReader.Page.self, from: JSONEncoder().encode(value))
        guard page.sourceOwner == .local else { throw MacRemoteHostError.invalidResponse }
        return page
    }

    private func presentChild(parent: String, child: AppleExpertChildConversation) throws {
        guard parent == model.selectedConversationID else { throw CancellationError() }
        var remoteIdentity: String?
        if try !model.isLocalConversationSource(parent) {
            guard model.executionHost == .remote, let identity = model.mainExpertSourceIdentity(parent) else { throw MacRemoteHostError.invalidResponse }
            remoteIdentity = identity
        }
        expertChildPresentation = .init(parentID: parent, child: child, sourceID: ObjectIdentifier(roomWorkspace.service), remoteIdentity: remoteIdentity)
    }

    private func openMentionHistory(_ expert: AppleMainExpertSelectionEntry) {
        guard let parent = model.selectedConversationID else { return }
        Task { @MainActor in
            do {
                let (_, child) = try await AppleExpertChildConversations.child(for: expert, parentID: parent) { offset in
                    try await childPage(parent: parent, offset: offset)
                }
                try presentChild(parent: parent, child: child)
            } catch { if parent == model.selectedConversationID { roomWorkspace.directoryError = error.localizedDescription } }
        }
    }

    private var contextualComposerPlaceholder: String {
        if model.executionHost == .remote { return String(format: String(localized: "Message %@…"), hostSelectorTitle) }
        return String(localized: "Message Nola")
    }

    private var presentedWorkspace: some View {
        workspaceCanvas
        .environment(\.expertMentionProfile, mentionProfile)
        .environment(\.macComposerEditorPlaceholder, contextualComposerPlaceholder)
        .environment(\.macMessageEditAction, MacMessageEditAction(sourceAllowsEditing: canReadLocalConversationFiles, enabled: !model.inspectorSelectedConversationIsRunning && !roomWorkspace.hasUnsettledExpertWork(conversationID: model.selectedConversationID)) { conversation, message in
            Task { @MainActor in
                do { messageEditSession = .init(draft: try await model.editedResendDraft(conversationID: conversation, message: message)) }
                catch { messageEditError = error.localizedDescription }
            }
        })
        .environment(\.macMessageRegenerateAction, MacMessageRegenerateAction(
            sourceAllowsRegenerating: canReadLocalConversationFiles,
            latestAssistantMessageID: model.selectedLatestAssistantMessageID,
            enabled: !model.inspectorSelectedConversationIsRunning && !roomWorkspace.hasUnsettledExpertWork(conversationID: model.selectedConversationID)
        ) { conversation, assistantMessage in
            Task { @MainActor in
                let messages = model.selectedMessages
                guard let assistantIndex = messages.lastIndex(where: { $0.id == assistantMessage.id }),
                      let precedingUser = messages[..<assistantIndex].last(where: { $0.role == .user }) else { return }
                do {
                    let draft = try await model.editedResendDraft(conversationID: conversation, message: precedingUser)
                    try await model.performEditedResend(draft, expertWorkspace: roomWorkspace)
                } catch { messageEditError = error.localizedDescription }
            }
        })
        .environment(\.macMessageQuoteAction, MacMessageQuoteAction(enabled: model.selectedConversationID != nil
        ) { conversation, message in
            Task { @MainActor in
                let selection = MacMessageTextSelection(message: message)
                let rawText: String
                do { rawText = try await selection.markdown() }
                catch { messageEditError = error.localizedDescription; return }
                let plain = message.role == .assistant ? MacMarkdownTextParser.plainText(rawText) : rawText
                let lines = plain
                    .components(separatedBy: .newlines)
                    .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
                    .filter { !$0.isEmpty }
                    .prefix(3)
                guard !lines.isEmpty else { return }
                let preview = lines.joined(separator: " ")
                let quotedBlock = lines.map { "> \($0)" }.joined(separator: "\n") + "\n\n"
                let targetID = conversation.isEmpty ? (model.selectedConversationID ?? "") : conversation
                guard !targetID.isEmpty else { return }
                quotesByConversation[targetID] = MacComposerQuotedMessage(conversationID: targetID, preview: preview,
                    markdownBlock: quotedBlock)
                if model.selectedConversationID == targetID { requestComposerFocus() }
            }
        })
        .sheet(item: $remoteWorkspaceBrowserSession) { session in
            MacRemoteWorkspaceBrowserSheet(configuration: session.configuration,
                initialWorkspaceRoot: effectiveRemoteWorkspacePath, initialConversationID: model.selectedConversationID
            ) { updatedPath, isScratch in
                activeRemoteWorkspaceRoot = updatedPath
                activeRemoteWorkspaceIsScratch = isScratch
                if let conversationID = model.selectedConversationID, !conversationID.isEmpty {
                    model.syncConversationWorkspaceRoot(isScratch ? nil : updatedPath, conversationID: conversationID,
                        persistToCore: false)
                }
                if let activeID = hostConfigurationStore.activeHostID() {
                    hostConfigurationStore.updateHostMetadata(id: activeID, workspaceRoot: updatedPath,
                        modelCount: nil)
                }
                Task { await refreshRemoteHostConnection() }
            }
        }
        .sheet(item: $messageEditSession) { session in
            MacMessageEditSheet(draft: session.draft, candidates: roomWorkspace.directory.filter { $0.availability == "active" }.map { agent in
                let member = roomWorkspace.conversationAssociation.flatMap { $0.conversationID == session.draft.sourceConversationID ? $0.room.room.participants.first { $0.active && $0.agentID == agent.id } : nil }
                return .init(expert: .init(agentID: agent.id, agentRevision: member?.agentRevision ?? agent.revision,
                    participantID: member?.id, contextConversationID: member?.contextConversationID), name: member?.displayName ?? agent.name, detail: agent.description)
            }, submit: { draft in
                try await model.performEditedResend(draft, expertWorkspace: roomWorkspace)
                messageEditSession = nil
            }, cancel: {
                if let source = session.draft.sourceConversationID { model.selectedConversationID = source }
                messageEditSession = nil
            })
        }
        .alert(String(localized: "Edit and resend"), isPresented: Binding(get: { messageEditError != nil }, set: { if !$0 { messageEditError = nil } })) {
            Button("OK", role: .cancel) { messageEditError = nil }
        } message: { Text(messageEditError ?? "") }
        .alert(String(localized: "Remote Host File", table: "Chat"),
            isPresented: Binding(get: { blockedFileReference != nil }, set: { if !$0 { blockedFileReference = nil } })) {
            if let blockedFileReference {
                Button(String(localized: "Copy Path")) {
                    NSPasteboard.general.clearContents()
                    NSPasteboard.general.setString(blockedFileReference.url.path, forType: .string)
                    self.blockedFileReference = nil
                }
            }
            Button("OK", role: .cancel) { blockedFileReference = nil }
        } message: {
            Text(String(localized: "This file belongs to a remote Host and cannot be opened directly from this Mac.", table: "Chat"))
        }
        .sheet(item: $codeReference) { reference in
            MacCodeReferenceInspector(reference: reference, canReadLocally: canReadLocalConversationFiles,
                close: { self.codeReference = nil }
            )
            .frame(minWidth: 720, idealWidth: 920, maxWidth: 1120, minHeight: 540, idealHeight: 680, maxHeight: 860)
        }
        .environment(\.macDetailScrollPositions, detailScrollPositions)
        .environment(\.macFileReferenceBaseURL, model.effectiveWorkspaceURL)
        .environment(\.macOpenFileReference,
            MacOpenFileReferenceAction { reference in
                openCodeReference(reference)
            }
        )
        .background {
            MacChatWindowChromeConfigurator(title: model.selectedConversationDisplayTitle,
                onTrafficLightInsetChange: { inset in
                    leadingTrafficLightInset = inset
                },
                onTrafficLightCenterYChange: { centerY in
                    trafficLightCenterY = centerY
                }
            )
            .frame(width: 0, height: 0)
        }
    }

    private var connectedWorkspace: some View {
        presentedWorkspace
        // Mounting loads the initial selection. Subsequent selections are
        // loaded by MacWorkspaceModel.selectedConversationID's observer;
        // keying this task by the same ID duplicated recovery/storage work.
        .task { [model] in
            roomWorkspace.mainCommand = { [weak model] owner, command in
                guard let model else { throw CancellationError() }
                return try await model.expertRoomCommand(owner: owner, command: command)
            }
            roomWorkspace.mainIsRemote = { [weak model] in model?.executionHost == .remote }
            roomWorkspace.mainSourceEpoch = { [weak model] owner in model?.mainExpertSelectionSourceEpoch(owner) }
            roomWorkspace.mainSourceIdentity = { [weak model] owner in model?.mainExpertSourceIdentity(owner) }
            await Task.yield()
            guard !Task.isCancelled else { return }
            await model.loadSelectedConversationIfNeeded()
        }
        .task {
            if isMainChatWindow {
                let pendingNotificationID = MacNotificationRouter.shared.consumePendingConversationID()
                openPendingMainChatSessionIfNeeded(fallback: pendingNotificationID)
                if let pendingTab = MacMainChatNavigationHandoff.consumePendingPeerTab() {
                    let pendingSection = MacMainChatNavigationHandoff.consumePendingConnectionsSection()
                    handleIncomingPeerTab(pendingTab, section: pendingSection)
                }
                if let pendingSectionRaw = MacMainChatNavigationHandoff.pendingWorkspaceSection,
                   let section = MacWorkspaceSection(rawValue: pendingSectionRaw) {
                    MacMainChatNavigationHandoff.pendingWorkspaceSection = nil
                    activePeerTab = nil
                    selectedSection = section
                }
            }
            await refreshRemoteHostConnection()
            if !executionBackendCatalog.hasExternalBackends {
                await executionBackendCatalog.refresh(forceRefresh: false, withUsage: false)
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacOpenConversation)) { notification in
            guard isMainChatWindow else { return }
            guard let conversationID = notification.userInfo?["conversation_id"] as? String else { return }
            _ = MacNotificationRouter.shared.consumePendingConversationID()
            openPendingMainChatSessionIfNeeded(fallback: conversationID)
        }
        .onReceive(NotificationCenter.default.publisher(for: Notification.Name("NolaMacOpenConversationInMainChat"))) { notification in
            guard isMainChatWindow else { return }
            openPendingMainChatSessionIfNeeded(fallback: notification.userInfo?["sessionId"] as? String)
        }
        .onReceive(NotificationCenter.default.publisher(for: Notification.Name("NolaMacOpenWorkspaceSection"))) { notification in
            guard isMainChatWindow else { return }
            let raw = (notification.userInfo?["section"] as? String) ?? MacMainChatNavigationHandoff.pendingWorkspaceSection
            MacMainChatNavigationHandoff.pendingWorkspaceSection = nil
            if let raw, let section = MacWorkspaceSection(rawValue: raw) {
                activePeerTab = nil
                selectedSection = section
            }
        }
        .onChange(of: model.remoteObservationNeedsAttention) { _, needsAttention in
            if needsAttention, case .connected = remoteHostConnectionState { checkComposerHost() }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacPersistentDataDidChange)) { _ in
            MacAssistantPreferences.invalidateCache()
            model.reloadPersistentData()
        }
        .onCoreChange([.models, .agents, .settings]) {
            MacAssistantPreferences.invalidateCache()
            model.refreshModelConfiguration()
        }
        .onCoreChange([.settings]) { Task { await MacConversationPreferences.shared.refresh() } }
        .onCoreChange([.conversations]) { Task { await model.followConversationDirectory() } }
        .onCoreChange([.models, .conversationState]) { model.refreshSelectedContextUsage() }
        .onCoreChange([.agents]) { Task { await roomWorkspace.refreshExpertDirectory() } }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            model.refreshModelConfiguration()
            Task { await refreshRemoteHostConnection() }
        }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            if selectedSection == .extensions || selectedPluginPage != nil {
                pluginRefresh += 1
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .macDesktopPluginsChanged)) { _ in pluginRefresh += 1 }
        .task(id: pluginRefresh) {
            let daemonPages: [MacPluginPageSummary] = (try? await Task.detached(priority: .utility) {
                try MacApplicationPort.shared.listPluginPages()
            }.value) ?? []
            if !Task.isCancelled { daemonPluginPages = daemonPages }
            do {
                let library = try await pluginClient.library()
                guard !Task.isCancelled else { return }
                pluginLibrary = library
                pluginLibraryError = nil
            } catch {
                if !Task.isCancelled { pluginLibraryError = error.localizedDescription }
            }
            guard !Task.isCancelled else { return }
            let availablePages = mergedPluginPages
            if let selected = selectedPluginPage {
                if let current = availablePages.first(where: { $0.id == selected.id }) {
                    selectedPluginPage = current
                } else { navigationActions.navigate(to: .chat) }
            }
        }
    }

    private var continuityWorkspace: some View {
        connectedWorkspace
            .task(id: [selectedSection.rawValue, model.selectedConversationID ?? "",
                       model.executionHost.rawValue, String(remoteHostVerificationRevision)]) {
                guard selectedSection == .chat else { return }
                while !Task.isCancelled {
                    await model.continuity.refresh(model)
                    do { try await Task.sleep(for: .seconds(2)) } catch { return }
                }
            }
            .onChange(of: handoffCovered) { _, covered in
                guard covered else { return }
                composerFocusTask?.cancel()
                composerFocused = false
                if activeOverlay != .sidebar { activeOverlay = nil }
                if isEditingTitle { cancelInlineTitle() }
                showsExternalTerminal = false
                messageEditSession = nil
                remoteWorkspaceBrowserSession = nil
                codeReference = nil
                worktreeRequest = nil
                showsCommandPalette = false
                model.continuity.question = nil
                model.isTranscriptSearchVisible = false
            }
            .sheet(item: Binding(get: { model.continuity.question }, set: { model.continuity.question = $0 })) {
                MacSideQuestionSheet(item: $0)
            }
    }

    private var configuredWorkspace: some View {
        continuityWorkspace
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in
            model.refreshModelConfiguration()
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacLocalModelRuntimeDidChange)) { _ in
            Task { await refreshRemoteHostConnection() }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacWorkspaceDirectoryDidSwitch)) { notification in
            guard let url = notification.userInfo?["url"] as? URL else { return }
            model.switchWorkspace(to: url)
        }
        .onChange(of: selectedSection) { _, section in
            if section != .chat {
                composerFocusTask?.cancel()
                activeOverlay = nil
            }
            if section == .memory { dataNavigation.section = .memory }
        }
        .task(id: "\(model.selectedConversationID ?? "")/\(model.executionHost)/\(model.selectedStoredMessageCount)/\(model.selectedConversation?.isPersisted ?? false)") {
            localPreviewSourceConfirmed = false
            let owner = model.selectedConversationID
            localPreviewOwner = owner
            guard model.executionHost == .local else { return }
            if owner == nil || model.selectedConversation?.isPersisted == false {
                localPreviewSourceConfirmed = true
            } else if let owner {
                let repo = previewRepository
                let isLocal = await Task.detached(priority: .userInitiated) {
                    (try? repo.conversationSourceOwner(conversationID: owner)) == .local
                }.value
                guard !Task.isCancelled, localPreviewOwner == owner else { return }
                localPreviewSourceConfirmed = isLocal
            }
        }
        .task(id: "\(model.selectedConversationID ?? "")/\(model.executionHost)/\(roomWorkspace.mainSourceReady)/\(!expertSelection.isEmpty)") {
            guard let owner = model.selectedConversationID, roomWorkspace.mainSourceReady, model.executionHost == .remote,
                  !expertSelection.isEmpty, model.mainExpertDraftSource(owner) == nil else { return }
            await roomWorkspace.refreshExpertDirectory()
        }
        .task(id: model.selectedConversationID) {
            if let id = model.selectedConversationID, model.selectedConversation?.isPersisted == true {
                await roomWorkspace.restoreConversation(id)
            }
        }
        .task(id: "\(model.selectedConversationID ?? "")/\(model.inspectorSelectedConversationIsRunning)/\(model.selectedStoredMessageCount)") {
            guard let id = model.selectedConversationID,
                  model.selectedConversation?.isPersisted == true else { return }
            await roomWorkspace.refreshPeerExchanges(for: id)
            while model.inspectorSelectedConversationIsRunning, !Task.isCancelled {
                do { try await Task.sleep(for: .seconds(2)) } catch { return }
                guard !Task.isCancelled else { return }
                await roomWorkspace.refreshPeerExchanges(for: id)
            }
        }
        .onChange(of: model.selectedConversationID) { _, selectedID in
            if isEditingTitle { commitInlineTitle() }
            isTitleHovered = false
            if returningExpertChild?.parentID != selectedID { returningExpertChild = nil }
            activeOverlay = nil
            codeReference = nil
            if let session = verifyTabSession, !workerSessionMatches(session) {
                verifyTabSession = nil
                lastWorkerPanel = nil
                if activePeerTab == .connections || activePeerTab == .deviceTasks {
                    ensureVerifyTabSession()
                }
            }
            if model.selectedConversation?.isPersisted == false { focusComposer(in: selectedID) }
        }
        .onChange(of: model.workspaceURL, initial: true) { _, url in
            verifyTabSession?.setRepository(url?.macRepositoryPath ?? "")
        }
        .onChange(of: model.isTranscriptSearchVisible) { _, visible in
            if visible {
                composerFocusTask?.cancel()
            } else { focusComposer(in: model.selectedConversationID) }
        }
        .onChange(of: selectedSection) { _, _ in
            if isEditingTitle { cancelInlineTitle() }
            isTitleHovered = false
        }
        .onChange(of: titleFocused) { _, focused in
            if !focused && isEditingTitle { commitInlineTitle() }
        }
    }

    private func installTitleClickOutsideMonitor() {
        removeTitleClickOutsideMonitor()
        titleClickOutsideMonitor = NSEvent.addLocalMonitorForEvents(matching: .leftMouseDown) { event in
            guard isEditingTitle else { return event }
            guard let anchorView = titleEditorAnchor.view,
                  let hostingWindow = anchorView.window,
                  event.window === hostingWindow else { return event }
            let localPoint = anchorView.convert(event.locationInWindow, from: nil)
            if anchorView.bounds.contains(localPoint) {
                return event
            }
            commitInlineTitle()
            hostingWindow.makeFirstResponder(nil)
            return event
        }
    }

    private func removeTitleClickOutsideMonitor() {
        if let monitor = titleClickOutsideMonitor {
            NSEvent.removeMonitor(monitor)
            titleClickOutsideMonitor = nil
        }
    }

    var body: some View {
        configuredWorkspace
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacOpenWorkspacePeerTab)) { notification in
            guard isMainChatWindow else { return }
            let userInfo = notification.userInfo
            let rawTab = userInfo?["tab"] as? String
            if rawTab == "connections" {
                let rawSection = (userInfo?["section"] as? String)
                    ?? MacMainChatNavigationHandoff.consumePendingConnectionsSection()?.rawValue
                let section = MacConnectionsSection.parse(rawSection)
                _ = MacMainChatNavigationHandoff.consumePendingPeerTab()
                _ = MacMainChatNavigationHandoff.consumePendingConnectionsSection()
                openConnectionsPeerTab(section: section)
            } else if rawTab == "deviceTasks" {
                _ = MacMainChatNavigationHandoff.consumePendingPeerTab()
                openDeviceTasksPeerTab()
            } else if rawTab == "automation", let cid = userInfo?["conversation_id"] as? String, !cid.isEmpty {
                let title = (userInfo?["title"] as? String) ?? ""
                _ = MacMainChatNavigationHandoff.consumePendingPeerTab()
                openWorkspacePeerTab(.automationConversation(id: cid, title: title))
            } else if let pending = MacMainChatNavigationHandoff.consumePendingPeerTab() {
                let section = MacMainChatNavigationHandoff.consumePendingConnectionsSection()
                handleIncomingPeerTab(pending, section: section)
            }
        }
        .focusedSceneValue(\.nolaMacCommandActions, MacCommandActions(newConversation: navigationActions.newConversation,
                focusComposer: { navigationActions.navigate(to: .chat, then: { requestComposerFocus() }) },
                openWorkspace: { Task { await model.chooseWorkspace() } },
                reviewWorkspace: reviewWorkspace,
                showCommandPalette: { showsCommandPalette = true },
                toggleSidebar: toggleSidebar, toggleInspector: toggleInspector,
                stop: { model.stop() },
                openConversationWindow: openSelectedConversationWindow,
                findInConversation: {
                    navigationActions.navigate(to: .chat, then: {
                        if model.isTranscriptSearchVisible {
                            model.isTranscriptSearchVisible = false
                            requestComposerFocus()
                        } else {
                            composerFocusTask?.cancel()
                            composerFocused = false
                            model.isTranscriptSearchVisible = true
                        }
                    })
                }
            ))
        .sheet(item: $hostChatsRequest) { request in
            MacHostChatsPanel(store: hostConfigurationStore, initialHostID: request.savedHostID) {
                openConnectionsPeerTab(section: .remoteHost)
            }
        }
        .sheet(item: $expertChildPresentation) { presentation in
            MacExpertChildHistoryView(presentation: presentation,
                execution: presentation.remoteIdentity == nil ? roomWorkspace.executionService : nil,
                remoteRead: { before in try await readRemoteChild(presentation, before: before) },
                remoteText: { cursor in try await model.expertHistoryMarkdown(parent: presentation.parentID, child: presentation.child.id,
                    identity: presentation.remoteIdentity, cursor: cursor) }) {
                guard presentation.sourceID == ObjectIdentifier(roomWorkspace.service) else {
                    throw MacApplicationPortError.serviceUnavailable
                }
                try await roomWorkspace.selectCurrentChild(presentation.child, parentID: presentation.parentID)
                guard expertChildPresentation?.id == presentation.id else { throw CancellationError() }
                returningExpertChild = (presentation.parentID, presentation.child.agentID)
                navigationActions.selectConversation(presentation.parentID)
                guard model.selectedConversationID == presentation.parentID else { throw CancellationError() }
                if let member = roomWorkspace.conversationAssociation?.room.room.participants.first(where: { $0.id == presentation.child.participantID && $0.active }) {
                    appendMention(.init(agentID: member.agentID, agentRevision: member.agentRevision, participantID: member.id,
                        contextConversationID: member.contextConversationID), name: member.displayName, owner: presentation.parentID)
                }
                requestComposerFocus()
            }
        }
        .sheet(isPresented: $showsExpertManagement) { MacExpertDirectoryManagementView(workspace: roomWorkspace) }
        .sheet(item: $worktreeRequest) { request in
            MacWorktreeFanoutSheet(
                parentConversationID: request.conversationID,
                repoRoot: request.repository.path,
                onOpenConversation: { cid in
                    if !model.conversations.contains(where: { $0.id == cid }) { model.reloadPersistentData() }
                    navigationActions.selectConversation(cid)
                },
                onClose: { worktreeRequest = nil },
                onCreated: { model.reloadPersistentData() }
            )
        }
        .sheet(isPresented: $showsAgentRooms, onDismiss: {
            pendingPickerReintroduction = nil
            if opensLibraryAfterPicker { opensLibraryAfterPicker = false; showsExpertManagement = true }
        }) {
            VStack {
                MacChatExpertPicker(agents: roomWorkspace.directory, selection: .constant(expertSelection),
                    manage: model.executionHost == .remote ? nil : { opensLibraryAfterPicker = true; showsAgentRooms = false }, selected: { agent in
                        if let owner = model.selectedConversationID {
                            selectExpertFromPicker(agent, owner: owner, allowReintroduction: true)
                        }
                    })
                    .disabled(selectingPickerExpertID != nil)
                if let error = roomWorkspace.directoryError {
                    MacInlineNotice(message: error, kind: .failure, dismiss: { roomWorkspace.directoryError = nil })
                        .padding(.horizontal, 16)
                        .padding(.bottom, 12)
                }
            }.frame(minWidth: 420, minHeight: 400)
                .task(id: roomWorkspace.mainSourceReady) { await roomWorkspace.refreshExpertDirectory() }
                .confirmationDialog(String(localized: "Use the expert’s latest configuration?"), isPresented: Binding(
                        get: { pendingPickerReintroduction != nil },
                        set: { if !$0 { pendingPickerReintroduction = nil } }
                    )) {
                    Button(String(localized: "Reintroduce expert")) {
                        guard let pending = pendingPickerReintroduction else { return }
                        pendingPickerReintroduction = nil
                        selectExpertFromPicker(pending.agent, owner: pending.owner, allowReintroduction: true)
                    }
                    Button(String(localized: "Cancel"), role: .cancel) { pendingPickerReintroduction = nil }
                } message: {
                    Text(String(localized: "This adds a new expert context with the latest model and template. Previous replies stay in this conversation."))
                }
        }
        .sheet(isPresented: $showsCommandPalette, onDismiss: {
            let action = pendingPaletteNavigation
            pendingPaletteNavigation = nil
            action?()
        }) {
            MacCommandPaletteView(model: model,
                newConversation: { performAfterPaletteDismissal(navigationActions.newConversation) },
                selectConversation: { id in
                    performAfterPaletteDismissal { navigationActions.selectConversation(id) }
                },
                focusComposer: {
                    performAfterPaletteDismissal {
                        navigationActions.navigate(to: .chat, then: { requestComposerFocus() })
                    }
                },
                toggleSidebar: toggleSidebar, toggleInspector: toggleInspector,
                dismiss: { showsCommandPalette = false }
            )
        }
    }

    private var inspectorParticipants: [MacInspectorParticipant] {
        guard let association = roomWorkspace.conversationAssociation,
              association.conversationID == model.selectedConversationID else { return [] }
        return association.room.room.participants.map { MacInspectorParticipant(id: $0.id, name: $0.displayName, color: .init(core: $0.color)) }
    }

    @ViewBuilder
    private func inspectorContent(showsHeader: Bool) -> some View {
        MacChatInspector(model: model, hostDisplayName: hostSelectorTitle, dependencies: inspectorDependencies,
            navigation: inspectorNavigation,
            close: { activeOverlay = nil; showsInspector = false },
            showsHeader: showsHeader, showsHeaderNavigation: showsHeader, participants: inspectorParticipants,
            expertHistory: AnyView(expertHistory), canReadLocalFiles: canReadLocalConversationFiles,
            inspectFile: openCodeReference,
            openWorktrees: { repository in
                worktreeRequest = WorktreeRequest(conversationID: model.selectedConversationID, repository: repository)
            },
            openReview: { openWindow(value: MacWorkspaceReviewRoute(path: $0.path)) }
        )
    }

    @ViewBuilder
    private var expertHistory: some View {
        if let conversation = model.selectedConversation {
            MacExpertChildrenDisclosure(parentID: conversation.id, refreshRevision: conversation.updatedAt,
                roomRevision: roomWorkspace.conversationAssociation?.room.revision,
                load: { parent, offset in try await childPage(parent: parent, offset: offset) },
                open: { child in
                    do { try presentChild(parent: conversation.id, child: child) }
                    catch { roomWorkspace.directoryError = error.localizedDescription }
                })
                .id(conversation.id + ":" + String(describing: ObjectIdentifier(roomWorkspace.service)))
        }
    }

    private func inspectorWidth(availableWidth: CGFloat) -> CGFloat {
        let sidebarWidth = columnVisibility == .detailOnly ? 0 : sidebarWidth(availableWidth: availableWidth)
        return MacWorkspaceColumnMetrics.inspectorWidth(availableWidth: availableWidth, sidebarWidth: sidebarWidth,
            storedWidth: liveInspectorDragWidth ?? CGFloat(storedInspectorWidth))
    }

    private func sidebarWidth(availableWidth: CGFloat) -> CGFloat {
        let availableMaximum = max(MacWorkspaceColumnMetrics.minimumSidebarWidth,
            availableWidth - MacWorkspaceColumnMetrics.minimumConversationWidth)
        return min(min(MacWorkspaceColumnMetrics.maximumSidebarWidth, availableMaximum),
            max(MacWorkspaceColumnMetrics.minimumSidebarWidth, liveSidebarDragWidth ?? CGFloat(storedSidebarWidth)))
    }

    private func columnResizeHandle(isHovered: Binding<Bool>, dragStartWidth: Binding<CGFloat?>,
        liveDragWidth: Binding<CGFloat?>, storedWidth: Binding<Double>, currentWidth: CGFloat, minWidth: CGFloat,
        maxWidth: CGFloat, invertDrag: Bool, label: String, helpText: String
    ) -> some View {
        let active = isHovered.wrappedValue || dragStartWidth.wrappedValue != nil
        return Rectangle()
            .fill(active ? MacDesignColor.controlOutline : MacDesignColor.borderSubtle)
            .frame(width: 1)
            .animation(.easeOut(duration: MacDesignTokens.Motion.hover), value: active)
            .overlay {
                Rectangle()
                    .fill(Color.clear).frame(width: 10).contentShape(Rectangle())
                    .background { MacResizeCursorRectView() }
                    .onHover { isHovered.wrappedValue = $0 }
                    .onDisappear { isHovered.wrappedValue = false }
                    .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global)
                            .onChanged { value in
                                let start = dragStartWidth.wrappedValue ?? currentWidth
                                if dragStartWidth.wrappedValue == nil { dragStartWidth.wrappedValue = start }
                                let raw = invertDrag ? (start - value.translation.width) : (start + value.translation.width)
                                liveDragWidth.wrappedValue = invertDrag ? max(minWidth, raw) : min(maxWidth, max(minWidth, raw))
                            }
                            .onEnded { _ in
                                storedWidth.wrappedValue = Double(currentWidth)
                                liveDragWidth.wrappedValue = nil
                                dragStartWidth.wrappedValue = nil
                                isHovered.wrappedValue = false
                            }
                    )
            }
            .accessibilityLabel(label)
            .accessibilityValue("\(Int(currentWidth))")
            .accessibilityAdjustableAction { direction in
                let delta: CGFloat = direction == .increment ? 10 : -10
                storedWidth.wrappedValue = Double(min(maxWidth, max(minWidth, currentWidth + delta)))
            }
            .onKeyPress(.rightArrow) {
                let next = invertDrag ? max(minWidth, currentWidth - 10) : min(maxWidth, currentWidth + 10)
                storedWidth.wrappedValue = Double(next); return .handled
            }
            .onKeyPress(.leftArrow) {
                let next = invertDrag ? min(maxWidth, currentWidth + 10) : max(minWidth, currentWidth - 10)
                storedWidth.wrappedValue = Double(next); return .handled
            }
            .focusable().focusEffectDisabled(true).help(helpText)
    }

    private func sidebarResizeHandle(availableWidth: CGFloat) -> some View {
        columnResizeHandle(isHovered: $isSidebarDividerHovered, dragStartWidth: $sidebarDragStartWidth,
            liveDragWidth: $liveSidebarDragWidth, storedWidth: $storedSidebarWidth,
            currentWidth: sidebarWidth(availableWidth: availableWidth),
            minWidth: MacWorkspaceColumnMetrics.minimumSidebarWidth, maxWidth: MacWorkspaceColumnMetrics.maximumSidebarWidth,
            invertDrag: false, label: String(localized: "Sidebar width"), helpText: String(localized: "Drag to resize the sidebar")
        )
    }

    private func inspectorResizeHandle(availableWidth: CGFloat) -> some View {
        columnResizeHandle(isHovered: $isInspectorDividerHovered, dragStartWidth: $inspectorDragStartWidth,
            liveDragWidth: $liveInspectorDragWidth, storedWidth: $storedInspectorWidth,
            currentWidth: inspectorWidth(availableWidth: availableWidth),
            minWidth: MacWorkspaceColumnMetrics.minimumInspectorWidth, maxWidth: MacWorkspaceColumnMetrics.maximumInspectorWidth,
            invertDrag: true, label: String(localized: "Inspector width"), helpText: String(localized: "Drag to resize the inspector")
        )
    }

    @ViewBuilder
    private func workspaceOverlay(availableWidth: CGFloat) -> some View {
        if let activeOverlay, activeOverlay == .sidebar || (!isManagementContent && !handoffCovered) {
            ZStack {
                Color.black.opacity(0.16)
                    .ignoresSafeArea()
                    .contentShape(Rectangle())
                    .onTapGesture {
                        withAnimation(MacDesignTokens.Motion.structure) { self.activeOverlay = nil }
                    }

                if activeOverlay == .sidebar {
                    HStack(spacing: 0) {
                        workspaceSidebar
                            .frame(width: max(180, min(CGFloat(storedSidebarWidth), availableWidth - 48)))
                            .background(MacDesignColor.sidebar)
                            .shadow(color: .black.opacity(0.20), radius: 20, x: 8)
                        Spacer(minLength: 0)
                    }
                    .transition(.move(edge: .leading).combined(with: .opacity))
                } else {
                    HStack(spacing: 0) {
                        Spacer(minLength: 0)
                        inspectorContent(showsHeader: true)
                        .frame(width: min(min(availableWidth <= 1_000 ? 380 : 480, max(320, CGFloat(storedInspectorWidth))),
                                max(300, availableWidth - 56)))
                        .shadow(color: .black.opacity(0.20), radius: 20, x: -8)
                    }
                    .transition(.move(edge: .trailing).combined(with: .opacity))
                }
            }
            .transition(.opacity)
            .onExitCommand {
                withAnimation(MacDesignTokens.Motion.structure) { self.activeOverlay = nil }
            }
        }
    }

    @ViewBuilder
    private var workspaceContent: some View {
        switch selectedSection {
        case .pluginPage:
            if let selectedPluginPage {
                MacPluginPageHostView(page: selectedPluginPage, onSendToChat: sendPluginPromptToChat,
                    onSetBadge: { pageID, count in
                        if let count, count > 0 {
                            pluginPageBadges[pageID] = count
                        } else { pluginPageBadges.removeValue(forKey: pageID) }
                    }
                )
                .id(selectedPluginPage.id)
            }
        case .chat:
            conversationContent
        case .bots:
            MacBotsCenterView(port: model.modelApplication, onOpenConversation: { convID in
                Task { @MainActor in
                    model.reloadPersistentData()
                    model.selectedConversationID = convID
                    selectedSection = .chat
                    requestComposerFocus()
                }
            })
            .transition(.opacity)
        case .models:
            MacModelCenterView(remoteHost: remoteHost, navigation: .shared)
                .transition(.opacity)
        case .extensions:
            MacExpertsAndSkillsCenterView(roomWorkspace: roomWorkspace, remoteHost: remoteHost,
                skillsNavigation: extensionsNavigation, activeWorkspaceURL: model.workspaceURL,
                pluginLibrary: pluginLibrary, pluginLibraryError: pluginLibraryError, onOpenPluginPage: openPluginPage)
            .transition(.opacity)
        case .automations:
            MacAutomationCenterView(navigation: automationNavigation)
                .transition(.opacity)
        case .memory:
            MacDataCenterView(navigation: dataNavigation, automationNavigation: automationNavigation)
                .transition(.opacity)
        }
    }

    private var conversationContent: some View {
            VStack(spacing: 0) {
                if let activePeerTab {
                    peerTabContent(for: activePeerTab)
                } else {
                let scopedAdmissionError = roomWorkspace.admissionError(for: model.selectedConversationID)
                if let error = scopedAdmissionError ?? roomWorkspace.directoryError {
                    MacInlineNotice(message: error, kind: .failure, dismiss: scopedAdmissionError == nil
                            ? { roomWorkspace.directoryError = nil }
                            : { roomWorkspace.dismissAdmissionError() }
                    )
                    .padding(.horizontal, 24)
                    .padding(.top, 10)
                    .accessibilityIdentifier("chat.expert-admission-error")
                    if !expertSelection.isEmpty, let owner = model.selectedConversationID {
                        HStack {
                            Button(String(localized: "Keep names as plain text")) {
                                model.setDraft(model.draft, conversationID: owner)
                                roomWorkspace.directoryError = nil
                            }
                            .buttonStyle(MacActionButtonStyle())
                            Spacer()
                        }
                        .padding(.horizontal, 24)
                        .padding(.top, 6)
                    }
                }
                if model.selectedWorkspaceSaveFailed {
                    HStack(spacing: 10) {
                        Label(String(localized: "mac.workspace.save_failed"), systemImage: "exclamationmark.triangle")
                            .foregroundStyle(MacDesignColor.warning)
                        Spacer()
                        Button(String(localized: "Retry")) { model.retryWorkspaceSave() }
                            .buttonStyle(MacActionButtonStyle())
                    }
                    .font(.callout)
                    .padding(.horizontal, 20)
                    .padding(.vertical, 10)
                    .accessibilityIdentifier("chat.workspace-save-failed")
                }
                let terminalVisible = showsExternalTerminal && model.selectedConversationID != nil && model.executionBackend.id != "nola"
                ZStack {
                    MacConversationCanvas(model: model, composerFocused: $composerFocused,
                        composerFocusRequest: composerFocusRequest,
                        sendToExperts: {
                            do {
                                guard let owner = model.selectedConversationID else { return }
                                let spans = model.draftMentions(owner)
                                guard let wire = AppleDraftMention.segments(spans, in: model.draft),
                                      !model.attachments.isEmpty || wire.segments.contains(where: { $0.agentID == nil && !$0.text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }) else {
                                    roomWorkspace.directoryError = String(localized: "Write what you want the expert to do.")
                                    return
                                }
                                let epoch = roomWorkspace.mainSourceEpoch?(owner)
                                let source = model.mainExpertDraftSource(owner)
                                guard model.executionHost == .local || (source != nil && epoch != nil) else { throw MacApplicationPortError.serviceUnavailable }
                                let selected = try AppleDraftMention.selected(spans, sourceID: source, epoch: epoch)
                                model.send(selectedExperts: selected, expertSelectionSourceEpoch: epoch)
                            } catch { roomWorkspace.directoryError = String(localized: "The expert selection changed. Remove the mention and select the expert again.") }
                        },
                        expertWorkspace: roomWorkspace, modelSetupRequired: modelSetupRequired,
                        hostNotice: remoteConnectionNotice, checkHost: checkComposerHost,
                        conversationControls: AnyView(MacDispatchHint(model: dispatch) {
                            inspectorNavigation.selectedTab = .task
                            showsInspector = true
                            activeOverlay = layoutMode == .threeColumn ? nil : .inspector
                        }),
                        leadingComposerControls: AnyView(composerLeadingControls),
                        trailingComposerControls: AnyView(composerTrailingControls),
                        modelControls: AnyView(composerModelControls),
                        quotedMessage: model.selectedConversationID.flatMap { quotesByConversation[$0] },
                        onDismissQuote: { quote in
                            if quotesByConversation[quote.conversationID] == quote { quotesByConversation[quote.conversationID] = nil }
                        },
                        consumeQuoteForSend: { quotesByConversation.removeValue(forKey: $0)?.markdownBlock },
                        onCommand: { command, argument in
                            let trimmedArgument = argument.trimmingCharacters(in: .whitespacesAndNewlines)
                            switch command {
                            case .experts: showsAgentRooms = true
                            case .resources:
                                inspectorNavigation.selectedTab = .artifacts
                                showsInspector = true
                                activeOverlay = layoutMode == .threeColumn ? nil : .inspector
                            case .permissions:
                                inspectorNavigation.selectedTab = .context
                                showsInspector = true
                                activeOverlay = layoutMode == .threeColumn ? nil : .inspector
                            case .plan, .goal:
                                if !trimmedArgument.isEmpty {
                                    inspectorNavigation.goalDrafts.draft(for: model.selectedConversationID ?? "").objective = trimmedArgument
                                }
                                inspectorNavigation.selectedTab = .task
                                showsInspector = true
                                activeOverlay = layoutMode == .threeColumn ? nil : .inspector
                            default: break
                            }
                        }
                    )
                    .task(id: model.selectedConversationID) { await loadDispatch() }
                    .onCoreChange([.activity]) { Task { await loadDispatch() } }
                    .opacity(terminalVisible ? 0 : 1)
                    .allowsHitTesting(!terminalVisible)
                    .accessibilityHidden(terminalVisible)

                    if terminalVisible, let cid = model.selectedConversationID {
                        MacExternalTerminalPanel(
                            conversationID: cid,
                            backendID: model.executionBackend.id,
                            workspacePath: model.workspaceURL?.path,
                            onClose: { showsExternalTerminal = false }
                        )
                        .id(cid + ":" + model.executionBackend.id)
                        .transition(.opacity)
                    }
                }
                .animation(.easeOut(duration: 0.18), value: terminalVisible)
                }
            }
    }

    @ViewBuilder
    private func peerTabContent(for tab: MacWorkspacePeerTab) -> some View {
        switch tab {
        case .connections:
            MacConnectionsWorkspacePage(
                requestedSection: connectionsSection,
                sectionRequestRevision: connectionsSectionRevision,
                hostConfigurationStore: hostConfigurationStore,
                onOpenHostChats: { openHostChats(savedHostID: $0) },
                onSectionChanged: { section in
                    connectionsSection = section
                }
            )
        case .deviceTasks:
            if let verifyTabSession {
                MacVerifyWorkspace(
                    session: verifyTabSession,
                    chooseRepository: model.isSelectedConversationVisiblyRunning ? nil : {
                        guard workerSessionMatches(verifyTabSession) else { return nil }
                        return await model.chooseWorkspace()
                    },
                    isWorkspaceTab: true,
                    onOpenPairingTab: { openConnectionsPeerTab(section: .workerPairing) }
                )
            } else {
                VStack(spacing: 16) {
                    Image(systemName: "point.3.connected.trianglepath.dotted")
                        .font(.system(size: 36, weight: .medium))
                        .foregroundStyle(.secondary)
                    Text(AppleRelayText(locale)("connections.deviceTasksTabTitle"))
                        .font(.system(size: 20, weight: .semibold))
                    Text(AppleWorkerText(locale)("serverStoppedBody"))
                        .font(.system(size: 15.5))
                        .foregroundStyle(.secondary)
                        .multilineTextAlignment(.center)
                        .frame(maxWidth: 460)
                    Button {
                        openConnectionsPeerTab(section: .workerPairing)
                    } label: {
                        Label(MacConnectionsSection.workerPairing.title(locale: locale), systemImage: MacConnectionsSection.workerPairing.symbol)
                            .font(.system(size: 15, weight: .semibold))
                    }
                    .buttonStyle(.nolaProminent)
                    .controlSize(.large)
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(MacDesignColor.canvas)
            }
        case .automationConversation(let cid, let title):
            MacAutomationSessionTabView(
                conversationID: cid,
                fallbackTitle: title,
                history: previewRepository.makeWindowModel(),
                onBackToAutomations: {
                    activePeerTab = nil
                    navigationActions.navigate(to: .automations)
                },
                onContinueInChat: { branchedID in
                    activePeerTab = nil
                    navigationActions.navigate(to: .chat)
                    model.reloadPersistentData()
                    model.selectedConversationID = branchedID
                }
            )
            .id(cid)
        }
    }

    private func handleIncomingPeerTab(_ tab: MacWorkspacePeerTab, section: MacConnectionsSection?) {
        switch tab {
        case .connections:
            openConnectionsPeerTab(section: section ?? .sharing)
        case .deviceTasks:
            openDeviceTasksPeerTab()
        case .automationConversation:
            openWorkspacePeerTab(tab)
        }
    }

    private func openHostChats(savedHostID: String? = nil) {
        guard hostChatsRequest == nil else { return }
        // Browsing another computer must not change the execution host,
        // selected conversation or draft of the underlying workspace.
        guard savedHostID != nil || hostConfigurationStore.listSavedHosts().contains(where: \.hasConversationIdentity) else {
            openConnectionsPeerTab(section: .remoteHost)
            return
        }
        composerFocusTask?.cancel()
        composerFocused = false
        activeOverlay = nil
        hostChatsRequest = HostChatsRequest(savedHostID: savedHostID)
    }

    private func openConnectionsPeerTab(section: MacConnectionsSection = .sharing) {
        connectionsSection = section
        connectionsSectionRevision &+= 1
        openWorkspacePeerTab(.connections)
    }

    private func openDeviceTasksPeerTab() {
        ensureVerifyTabSession()
        openWorkspacePeerTab(.deviceTasks)
    }

    private func ensureVerifyTabSession() {
        guard model.executionHost != .remote, let id = model.selectedConversationID,
              case .ready(let info) = MacManagedNolaServer.shared.state else {
            verifyTabSession = nil
            return
        }
        if let previous = lastWorkerPanel, workerSessionMatches(previous),
           previous.repository == (model.workspaceURL?.macRepositoryPath ?? "") {
            previous.edit()
            verifyTabSession = previous
        } else {
            let session = AppleVerifySession(
                client: info.localClient, owner: id,
                repository: model.workspaceURL?.macRepositoryPath ?? ""
            )
            verifyTabSession = session
            lastWorkerPanel = session
        }
    }

    private func openWorkspacePeerTab(_ tab: MacWorkspacePeerTab) {
        if selectedSection != .chat {
            navigationActions.navigate(to: .chat)
        }
        if case .connections = tab {
            ensureVerifyTabSession()
        } else if case .deviceTasks = tab {
            ensureVerifyTabSession()
        }
        if let existingIndex = openPeerTabs.firstIndex(where: { $0.id == tab.id }) {
            if case .automationConversation(_, let title) = tab, !title.isEmpty {
                openPeerTabs[existingIndex] = tab
            }
            activePeerTab = openPeerTabs[existingIndex]
        } else {
            openPeerTabs.append(tab)
            activePeerTab = tab
        }
        composerFocusTask?.cancel()
        composerFocused = false
        activeOverlay = nil
    }

    private func closeWorkspacePeerTab(_ tab: MacWorkspacePeerTab) {
        guard let index = openPeerTabs.firstIndex(where: { $0.id == tab.id }) else { return }
        openPeerTabs.remove(at: index)
        if activePeerTab?.id == tab.id {
            if openPeerTabs.isEmpty {
                activePeerTab = nil
                requestComposerFocus()
            } else {
                activePeerTab = index > 0 ? openPeerTabs[index - 1] : openPeerTabs.first
            }
        }
    }

    private func workspaceHeader(availableWidth: CGFloat, resolvedLayoutMode: MacWorkspaceLayoutMode) -> some View {
        let sidebarOpen = resolvedLayoutMode != .compactOverlay && columnVisibility != .detailOnly
        let inspectorColumnOpen = resolvedLayoutMode == .threeColumn && !isManagementContent && !handoffCovered
            && (showsInspector || forcesInspectorVisible)
        let leadingPadding = leadingTrafficLightInset > 0 ? max(78, leadingTrafficLightInset - 4) : 10
        let trafficLightButtonTop = leadingTrafficLightInset > 0 ? max(0, trafficLightCenterY - 14) : 12

        return HStack(spacing: 0) {
            if sidebarOpen {
                HStack(spacing: 6) {
                    sidebarToggleButton(listIsVisible: true)
                        .accessibilityIdentifier("workspace.toggleSidebar")
                    Spacer(minLength: 4)
                    newConversationButton
                }
                .padding(.leading, leadingPadding)
                .padding(.trailing, 10)
                .padding(.top, trafficLightButtonTop)
                .frame(width: sidebarWidth(availableWidth: availableWidth) + 1, height: 52, alignment: .top)
                .overlay(alignment: .trailing) { Rectangle().fill(MacDesignColor.hairline).frame(width: 1) }
            } else {
                HStack(spacing: 6) {
                    sidebarToggleButton(listIsVisible: activeOverlay == .sidebar)
                        .accessibilityIdentifier("workspace.toggleSidebar")
                    newConversationButton
                }
                .padding(.leading, leadingPadding)
                .padding(.trailing, 10)
                .padding(.top, trafficLightButtonTop)
                .frame(height: 52, alignment: .top)
            }

            HStack(spacing: 8) {
                if selectedSection == .chat {
                    if openPeerTabs.isEmpty {
                        conversationTitleControl
                    } else {
                        MacWorkspacePeerTabStrip(
                            conversationTitle: model.selectedConversationDisplayTitle,
                            botIdentity: model.selectedConversation?.botReplyIdentity,
                            openTabs: openPeerTabs,
                            activeTab: activePeerTab,
                            onSelectConversation: {
                                activePeerTab = nil
                                requestComposerFocus()
                            },
                            onSelectTab: { tab in
                                if case .connections = tab { ensureVerifyTabSession() }
                                else if case .deviceTasks = tab { ensureVerifyTabSession() }
                                activePeerTab = tab
                            },
                            onCloseTab: closeWorkspacePeerTab,
                            activeConversationControl: { conversationTitleControl }
                        )
                    }
                } else {
                    HStack(spacing: 7) {
                        Image(systemName: selectedSection.symbol)
                            .font(.system(size: 13, weight: .semibold))
                            .foregroundStyle(.secondary)
                        (selectedPluginPage.map { Text(verbatim: $0.localizedTitle()) } ?? Text(selectedSection.title))
                            .font(.system(size: 16, weight: .semibold))
                            .lineLimit(1)
                            .accessibilityIdentifier("workspace.heading." + selectedSection.rawValue)
                    }
                }
                Spacer(minLength: 8)
                if selectedSection == .chat, activePeerTab == nil, !handoffCovered,
                   let conversation = model.selectedConversation, conversation.isPersisted {
                    conversationActionsMenu(conversation)
                }
                if selectedSection == .chat && model.executionHost == .remote { headerRemoteHostStatusPill }
                MacRunningLocalModelIndicator(showsModelName: availableWidth >= 1_040) {
                    MacModelCenterNavigationState.shared.showLocalModels()
                    selectedSection = .models
                }
                if selectedSection == .chat && inspectorColumnOpen {
                    workerPanelButton
                    externalTerminalHeaderButton
                    searchConversationButton
                }
            }
            .padding(.leading, 14)
            .padding(.trailing, inspectorColumnOpen ? 10 : 8)
            .frame(maxWidth: .infinity, alignment: .leading)

            if selectedSection == .chat && !handoffCovered {
                if inspectorColumnOpen {
                    HStack(spacing: 6) {
                        inspectorButtons(showsLabels: true)
                        Spacer(minLength: 0)
                        Button {
                            activeOverlay = nil
                            showsInspector = false
                            codeReference = nil
                        } label: {
                            Image(systemName: "xmark")
                                .font(.system(size: 13, weight: .semibold))
                                .frame(width: 32, height: 32)
                        }
                        .macToolbarIcon()
                        .help(String(localized: "Close"))
                        .accessibilityLabel(String(localized: "Close"))
                        .accessibilityIdentifier("mac-inspector-close")
                    }
                    .padding(.horizontal, 12)
                    .frame(width: inspectorWidth(availableWidth: availableWidth) + 1, height: 52)
                    .overlay(alignment: .leading) { Rectangle().fill(MacDesignColor.hairline).frame(width: 1) }
                } else {
                    HStack(spacing: 8) {
                        workerPanelButton
                        externalTerminalHeaderButton
                        searchConversationButton
                        inspectorButtons(showsLabels: false)
                    }
                    .padding(.trailing, 14)
                }
            }
        }
        .frame(height: 52)
        .background { MacWindowDragRegion() }
        .background(MacDesignColor.canvas.opacity(0.86))
        .overlay(alignment: .bottom) {
            Rectangle()
                .fill(MacDesignColor.hairline)
                .frame(height: 1)
        }
        .accessibilityElement(children: .contain)
    }

    private var composerPermissionModeMenu: some View {
        let state = model.selectedComposerState
        return AppleConversationAccessMenu(toolsetRuntime: model.modelApplication, owner: state.conversationID,
            showsToolsets: state.localToolsetsEnabled && !state.conversationID.isEmpty, toolsetsEnabled: !state.isRunning,
            ensureOwner: { nil }
        ) {
            ForEach(ApplePermissionMode.allCases) { mode in
                Button {
                    _ = model.selectComposerPermissionMode(mode, conversationID: state.conversationID)
                } label: { Label(mode.title, systemImage: state.permissionMode == mode ? "checkmark" : "shield") }
                .help(mode.detail)
            }
        } trigger: { name, extra in
            let count = extra > 0 ? " +\(extra)" : ""
            let suffix = name.map { " · " + $0 + count } ?? ""
            Label(state.permissionMode.title + suffix, systemImage: "shield.lefthalf.filled")
                .lineLimit(1)
                .truncationMode(.middle)
                .font(.system(size: 12.5, weight: .medium))
                .foregroundStyle(state.permissionMode == .allowAll ? MacDesignColor.warning : Color.primary.opacity(0.84))
        }
        .menuStyle(MacPillMenuStyle(height: 32, maxWidth: 240))
        .fixedSize(horizontal: true, vertical: false)
        .help(state.activePermissionMode.map { "\(state.permissionMode.detail) (\(String(localized: "Permissions active", table: "Permissions")): \($0.title))" }
            ?? state.permissionMode.detail)
        .accessibilityLabel(String(localized: "Permission Mode") + " · " + state.permissionMode.title)
        .accessibilityIdentifier("mac-composer-permission-mode")
        .disabled(state.permissionConfigurationState == .saving)
    }

    private func workerSessionMatches(_ session: AppleVerifySession) -> Bool {
        guard model.executionHost != .remote, model.selectedConversationID == session.owner,
              case .ready(let info) = MacManagedNolaServer.shared.state else { return false }
        return info.origin == session.client.baseURL && info.accessToken == session.client.token
    }

    private var workerPanelButton: some View {
        MacDeviceActivityButton(
            server: MacManagedNolaServer.shared,
            session: activePeerTab == .deviceTasks ? verifyTabSession : nil,
            selected: activePeerTab == .deviceTasks
        ) { receiving in
            if model.executionHost != .remote, model.selectedConversationID != nil,
               case .ready = MacManagedNolaServer.shared.state {
                openDeviceTasksPeerTab()
            } else {
                openConnectionsPeerTab(section: receiving ? .workerPairing : model.executionHost == .remote ? .remoteHost : .sharing)
            }
        }
    }

    @ViewBuilder
    private var externalTerminalHeaderButton: some View {
        if model.executionBackend.id != "nola" {
            Button {
                showsExternalTerminal.toggle()
            } label: {
                Image(systemName: "terminal")
                    .font(.system(size: 14, weight: .medium))
                    .frame(width: 36, height: 36)
            }
            .macToolbarIcon(isActive: showsExternalTerminal)
            .help(String(localized: "Toggle External CLI Terminal / PTY"))
            .accessibilityLabel(String(localized: "External CLI Terminal"))
            .accessibilityIdentifier("workspace.toggleExternalTerminal")
        }
    }

    private var searchConversationButton: some View {
        Button {
            if model.isTranscriptSearchVisible {
                model.isTranscriptSearchVisible = false
                requestComposerFocus()
            } else {
                composerFocusTask?.cancel()
                composerFocused = false
                model.isTranscriptSearchVisible = true
            }
        } label: {
            Image("nola-search").renderingMode(.template).resizable().scaledToFit()
                .frame(width: 18, height: 18).frame(width: 36, height: 36)
        }
        .macToolbarIcon(isActive: model.isTranscriptSearchVisible)
        .help(String(localized: "Search Conversation"))
        .accessibilityLabel(String(localized: "Search Conversation"))
        .accessibilityIdentifier("workspace.searchConversation")
    }

    private var newConversationButton: some View {
        Button {
            // A rendered disabled state can lag behind Core's commit by one frame.
            // Gate the click against the current operation, including before closing a peer tab.
            guard !model.isCreatingConversation else { return }
            activePeerTab = nil
            navigationActions.newConversation()
        } label: {
            ZStack {
                Image(systemName: "square.and.pencil")
                    .font(.system(size: 14, weight: .medium))
                    .opacity(showCreateProgress ? 0 : 1)
                if showCreateProgress { ProgressView().controlSize(.small) }
            }
            .frame(width: 28, height: 28)
            .contentShape(Rectangle())
        }
        .macPlainTitlebarIcon()
        .task(id: model.isCreatingConversation) {
            showCreateProgress = false
            guard model.isCreatingConversation else { return }
            do { try await Task.sleep(for: .milliseconds(150)) } catch { return }
            if !Task.isCancelled && model.isCreatingConversation { showCreateProgress = true }
        }
        .help(String(localized: "New Conversation"))
        .accessibilityLabel(String(localized: "New Conversation"))
        .accessibilityIdentifier("workspace.newConversation")
    }

    private func openPluginPageSummary(_ page: MacPluginPageSummary) {
        navigationActions.navigate(to: .pluginPage, ifStillValid: { mergedPluginPages.contains(where: { $0.id == page.id }) }) {
            selectedPluginPage = page
            activeOverlay = nil
        }
    }

    private func openPluginPage(_ page: MacDesktopPluginPage) {
        let summary = mergedPluginPages.first(where: { $0.id == page.id })
            ?? MacPluginPageSummary(id: page.id, pluginId: page.package, title: page.title, renderMode: "html")
        openPluginPageSummary(summary)
    }

    private func togglePluginPagePinned(_ page: MacPluginPageSummary) {
        let nextPinned = !page.defaultPinned
        let pageID = page.id
        Task.detached(priority: .userInitiated) {
            try? MacApplicationPort.shared.patchPluginPageSidebar(id: pageID, pinned: nextPinned, order: nil)
            await MainActor.run { NotificationCenter.default.post(name: .macDesktopPluginsChanged, object: nil) }
        }
    }

    private func openPendingMainChatSessionIfNeeded(fallback: String? = nil) {
        let sessionId = MacMainChatNavigationHandoff.consumePendingSessionID() ?? fallback
        guard let sessionId, !sessionId.isEmpty else { return }
        if AppleActivityConversation.isAutomation(sessionId) {
            openWorkspacePeerTab(.automationConversation(id: sessionId, title: ""))
            return
        }
        activePeerTab = nil
        activeOverlay = nil
        navigationActions.navigate(to: .chat)
        model.reloadPersistentData()
        model.ensureConversationPresent(id: sessionId)
        navigationActions.selectConversation(sessionId)
    }

    private func sendPluginPromptToChat(_ prompt: String, newConversation: Bool) {
        navigationActions.navigate(to: .chat, then: {
            activePeerTab = nil
            if newConversation || model.selectedConversationID == nil {
                model.requestNewConversation(shouldSelect: { selectedSection == .chat }) { id, selected in
                    if !prompt.isEmpty { model.setDraft(prompt, conversationID: id) }
                    if selected {
                        focusComposer(in: id)
                        activeOverlay = nil
                    }
                }
            } else if let conversationID = model.selectedConversationID {
                if !prompt.isEmpty { model.setDraft(prompt, conversationID: conversationID) }
                focusComposer(in: conversationID)
                activeOverlay = nil
            }
        })
    }

    private var workspaceSidebar: some View {
        MacConversationSidebar(model: model, selectedSection: sectionSelection,
            selectConversation: { id in
                activePeerTab = nil
                navigationActions.selectConversation(id)
                activeOverlay = nil
            },
            loadParticipantNames: { id in
                let service = roomWorkspace.service
                return try await Task.detached {
                    try service.forConversation(id)?.room.room.participants
                        .filter(\.active).map(\.displayName) ?? []
                }.value
            },
            pluginPages: mergedPluginPages, selectedPluginID: selectedPluginPage?.id, pluginBadges: pluginPageBadges,
            openPluginPage: openPluginPageSummary, togglePluginPagePinned: togglePluginPagePinned,
            refreshPluginPages: { pluginRefresh += 1 },
            isConnectionsSelected: selectedSection == .chat && activePeerTab == .connections,
            onOpenConnections: { openConnectionsPeerTab(section: connectionsSection) },
            onOpenHostChats: { openHostChats() },
            onOpenSettings: { openSettings() }
        )
    }

    private func loadDispatch() async {
        guard let owner = model.selectedConversationID else { return }
        await dispatch.load(.conversation(owner), client: activityClient)
    }

    private func inspectorButtons(showsLabels: Bool) -> some View {
        MacConversationInspectorButtons(selection: inspectorNavigation.selectedTab,
            isVisible: !isManagementContent && (layoutMode == .threeColumn ? showsInspector : activeOverlay == .inspector),
            showsLabels: showsLabels) { tab in
                    if isManagementContent {
                        navigationActions.navigate(to: .chat, then: {
                            inspectorNavigation.selectedTab = tab
                            showsInspector = true
                            activeOverlay = layoutMode == .threeColumn ? nil : .inspector
                        })
                        return
                    }
                    if codeReference != nil {
                        codeReference = nil
                        inspectorNavigation.selectedTab = tab
                        showsInspector = true
                        if layoutMode != .threeColumn { activeOverlay = .inspector }
                        return
                    }
                    let visible = layoutMode == .threeColumn ? showsInspector : activeOverlay == .inspector
                    let nextVisible = inspectorNavigation.select(tab, isVisible: visible)
                    if !nextVisible { toggleInspector() }
                    else {
                        codeReference = nil
                        showsInspector = true
                        if layoutMode != .threeColumn { activeOverlay = .inspector }
                    }
        }
    }

    private func sidebarToggleButton(listIsVisible: Bool) -> some View {
        // The list is out of sight, so the button says that another chat needs the person.
        let waiting = listIsVisible ? nil : AppleLiveChats.shared.waiting(except: model.selectedConversationID)
        let label = [String(localized: "Toggle Sidebar"), waiting?.text].compactMap { $0 }.joined(separator: " · ")
        return Button(action: toggleSidebar) {
            Image(systemName: "sidebar.leading")
                .font(.system(size: 14, weight: .medium))
                .frame(width: 28, height: 28)
                .contentShape(Rectangle())
                .overlay(alignment: .topTrailing) {
                    if let waiting { AppleLiveDot(chat: waiting) }
                }
        }
        .macPlainTitlebarIcon(isActive: layoutMode == .compactOverlay && activeOverlay == .sidebar)
        .help(label)
        .accessibilityLabel(label)
    }

    private func conversationActionsMenu(_ conversation: MacConversation) -> some View {
        let copied = model.continuity.copiedOwner == conversation.id
        return Menu {
            MacConversationActions(model: model, conversation: conversation)
        } label: {
            Image(systemName: copied ? "checkmark" : "ellipsis")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(.primary)
                .frame(width: 28, height: 28)
                .contentShape(Circle())
        }
        .menuStyle(.borderlessButton)
        .menuIndicator(.hidden)
        .fixedSize()
        .accessibilityLabel(copied ? AppleContinuityText(locale)("copiedID") : AppleContinuityText(locale)("actions"))
        .accessibilityIdentifier("chat.conversation.actions")
        .help(copied ? AppleContinuityText(locale)("copiedID") : AppleContinuityText(locale)("actions"))
    }

    @ViewBuilder
    private var conversationTitleControl: some View {
        let canRename = model.selectedConversation?.isPersisted == true
        if handoffCovered {
            Label(model.selectedConversationDisplayTitle, systemImage: "lock.fill")
                .font(.system(size: 14.5, weight: .semibold))
                .lineLimit(1)
                .help(AppleContinuityText(locale)("locked"))
        } else if isEditingTitle, canRename {
            HStack(spacing: 6) {
                TextField(String(localized: "Conversation name"), text: $inlineTitleDraft)
                    .textFieldStyle(.plain)
                    .font(.system(size: 14, weight: .semibold))
                    .multilineTextAlignment(.leading)
                    .focused($titleFocused)
                    .onSubmit { commitInlineTitle() }
                    .onExitCommand { cancelInlineTitle() }
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
            .frame(maxWidth: 460, alignment: .leading)
            .background(TitleEditorBoundsAnchor(ref: titleEditorAnchor))
            .macGlassSurface(in: Capsule(style: .continuous), strong: true, showShadow: false, interactive: false)
            .onAppear { installTitleClickOutsideMonitor() }
            .onDisappear { removeTitleClickOutsideMonitor() }
        } else if canRename {
            Button(action: beginInlineTitle) {
                HStack(spacing: 6) {
                    if let botIdentity = model.selectedConversation?.botReplyIdentity {
                        AppleBotAvatarBadge(bot: botIdentity, size: 18)
                    }
                    Text(model.selectedConversationDisplayTitle)
                        .font(.system(size: 14.5, weight: .semibold))
                        .foregroundStyle(.primary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .minimumScaleFactor(0.85)
                    if isTitleHovered {
                        Image(systemName: "pencil")
                            .font(.system(size: 11, weight: .medium))
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 6)
                .macGlassSurface(in: Capsule(style: .continuous), strong: isTitleHovered, showShadow: false, interactive: true)
                .contentShape(Capsule(style: .continuous))
            }
            .buttonStyle(.plain)
            .onHover { isTitleHovered = $0 }
            .help(model.selectedConversationDisplayTitle)
        } else {
            HStack(spacing: 6) {
                if let botIdentity = model.selectedConversation?.botReplyIdentity {
                    AppleBotAvatarBadge(bot: botIdentity, size: 18)
                }
                Text(model.selectedConversationDisplayTitle)
                    .font(.system(size: 14.5, weight: .semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                    .truncationMode(.middle)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 6)
            .macGlassSurface(in: Capsule(style: .continuous), strong: false, showShadow: false, interactive: false)
        }
    }

    // Borderless AppKit menus do not tint custom SVG labels consistently.
    // Bake only the menu image tint under the selected appearance; keep the
    // shared vector asset and native menu/keyboard behavior unchanged.
    @MainActor
    private static var cachedMenuIcons: [String: NSImage] = [:]

    private func conversationMenuIcon(_ asset: String, tint: NSColor = .secondaryLabelColor) -> some View {
        let cacheKey = "\(asset):\(colorScheme == .dark ? "d" : "l"):\(tint.description)"
        let image: NSImage
        if let cached = Self.cachedMenuIcons[cacheKey] {
            image = cached
        } else {
            let appearance = NSAppearance(named: colorScheme == .dark ? .darkAqua : .aqua)
            let rendered = NSImage(size: NSSize(width: 14, height: 14), flipped: false) { bounds in
                guard let source = NSImage(named: asset) else { return false }
                appearance?.performAsCurrentDrawingAppearance {
                    source.draw(in: bounds)
                    tint.setFill()
                    bounds.fill(using: .sourceIn)
                }
                return true
            }
            Self.cachedMenuIcons[cacheKey] = rendered
            image = rendered
        }
        return Image(nsImage: image).renderingMode(.original)
            .resizable().scaledToFit().frame(width: 14, height: 14)
            .accessibilityHidden(true)
    }

    @ViewBuilder
    private var headerRemoteHostStatusPill: some View {
        let isOnline: Bool = {
            if case .connected = remoteHostConnectionState { return true }
            return false
        }()
        let pillTint: Color = {
            switch remoteHostConnectionState {
            case .connected: return .green
            case .checking: return .orange
            case .failed: return MacDesignColor.danger
            case .notConfigured, .unverified: return .secondary
            }
        }()
        let statusSuffix: String = {
            switch remoteHostConnectionState {
            case .connected: return String(localized: "Online")
            case .checking: return String(localized: "Connecting…")
            case .failed: return String(localized: "Offline")
            case .notConfigured: return String(localized: "Not Configured")
            case .unverified: return String(localized: "Unverified")
            }
        }()
        Button {
            if remoteHostConnectionState.isConfigured {
                showsHeaderRemoteHostWorkspacePopover.toggle()
            } else { openConnectionsPeerTab(section: .remoteHost) }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "desktopcomputer")
                    .font(.system(size: 12, weight: .semibold))
                Text("\(hostSelectorTitle) · \(statusSuffix)")
                    .font(.system(size: 12.5, weight: .medium))
                    .lineLimit(1)
            }
            .foregroundStyle(isOnline ? MacDesignColor.success : pillTint)
            .padding(.horizontal, 12)
            .padding(.vertical, 6)
            .background(pillTint.opacity(0.12), in: Capsule(style: .continuous))
            .overlay {
                Capsule(style: .continuous)
                    .strokeBorder(pillTint.opacity(0.32), lineWidth: 0.75)
            }
        }
        .buttonStyle(.plain)
        .help(hostConnectionStatusTitle)
        .accessibilityIdentifier("workspace.remoteHostStatusPill")
        .popover(isPresented: $showsHeaderRemoteHostWorkspacePopover, arrowEdge: .bottom) {
            remoteHostWorkspacePopoverContent
        }
    }

    private var effectiveRemoteWorkspacePath: String? {
        if let active = activeRemoteWorkspaceRoot, !active.isEmpty { return active }
        if case .connected(let report) = remoteHostConnectionState {
            return report.workspaceRoot ?? report.defaultWorkspaceDir
        }
        return nil
    }

    private var effectiveRemoteWorkspaceIsScratch: Bool {
        if activeRemoteWorkspaceRoot != nil { return activeRemoteWorkspaceIsScratch }
        if case .connected(let report) = remoteHostConnectionState { return report.isScratchWorkspace }
        return false
    }

    private var shortRemoteWorkspaceLabel: String {
        guard let raw = effectiveRemoteWorkspacePath, !raw.isEmpty else { return String(localized: "Default Workspace") }
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        if raw.hasPrefix(home) { return "~" + raw.dropFirst(home.count) }
        let parts = raw.split(separator: "/")
        if parts.count >= 2 { return "…/" + parts.suffix(2).joined(separator: "/") }
        return raw
    }

    @ViewBuilder
    private var workspaceSelector: some View {
        if model.executionHost != .local {
            Button { showsRemoteHostWorkspacePopover.toggle() } label: {
                HStack(spacing: 6) {
                    Image(systemName: "desktopcomputer").font(.system(size: 12, weight: .medium))
                        .foregroundStyle(MacDesignColor.brand).accessibilityHidden(true)
                    Text(hostSelectorTitle).lineLimit(1).truncationMode(.tail).frame(maxWidth: 108, alignment: .leading)
                    Text("·").foregroundStyle(.secondary)
                    Image(systemName: "folder").font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(effectiveRemoteWorkspaceIsScratch ? MacDesignColor.warning : MacDesignColor.brand).accessibilityHidden(true)
                    Text(shortRemoteWorkspaceLabel).lineLimit(1).truncationMode(.middle).frame(maxWidth: 160, alignment: .leading)
                    Image(systemName: "chevron.down").font(.system(size: 10, weight: .semibold)).foregroundStyle(.secondary)
                }
                .font(.system(size: 12.5, weight: .medium)).foregroundStyle(.primary)
                .padding(.horizontal, 12).frame(height: 32)
                .background(MacDesignColor.brand.opacity(0.09), in: Capsule(style: .continuous))
                .overlay(Capsule(style: .continuous).strokeBorder(MacDesignColor.brand.opacity(0.32), lineWidth: 1))
            }
            .buttonStyle(.plain)
            .help(effectiveRemoteWorkspacePath ?? String(localized: "Switch Host or Host Workspace Directory"))
            .accessibilityLabel("\(hostSelectorTitle) · \(shortRemoteWorkspaceLabel)")
            .accessibilityIdentifier("chat.remoteHostWorkspaceSelector")
            .popover(isPresented: $showsRemoteHostWorkspacePopover, arrowEdge: .top) { remoteHostWorkspacePopoverContent }
        } else {
            Menu {
                Section(String(localized: "Working Environment")) {
                    Button { model.useSessionSandbox() } label: {
                        Label(String(localized: "Temporary Workspace"), systemImage: model.usesSessionSandbox ? "checkmark" : "folder.badge.questionmark")
                    }.disabled(model.isSelectedConversationVisiblyRunning)
                    Button { Task { await model.chooseWorkspace() } } label: {
                        Label(String(localized: "Choose Folder…"), systemImage: model.usesSessionSandbox ? "folder.badge.plus" : "checkmark")
                    }.disabled(model.isSelectedConversationVisiblyRunning)
                }
                Divider()
                Button { NSWorkspace.shared.open(model.effectiveWorkspaceURL) } label: {
                    Label(String(localized: "Open Workspace in Finder"), systemImage: "folder")
                }
                Button { openWindow(value: MacWorkspaceReviewRoute(path: model.effectiveWorkspaceURL.path)) } label: {
                    Label(String(localized: "Review Workspace Changes"), systemImage: "doc.text.magnifyingglass")
                }
                if !model.usesSessionSandbox {
                    Divider()
                    Button(role: .destructive) { model.useSessionSandbox() } label: {
                        Label(String(localized: "Disconnect Folder"), systemImage: "xmark.circle")
                    }.disabled(model.isSelectedConversationVisiblyRunning)
                }
            } label: {
                Label {
                    Text(model.usesSessionSandbox ? String(localized: "Temporary Workspace") : model.workspaceDisplayName)
                        .lineLimit(1).truncationMode(.middle)
                } icon: { conversationMenuIcon("nola-folder") }
                .font(.system(size: 12.5, weight: .medium)).foregroundStyle(.primary.opacity(0.84))
            }
            .menuStyle(MacPillMenuStyle(height: 32, maxWidth: 176)).frame(maxWidth: 176)
            .help(model.effectiveWorkspaceURL.path)
            .accessibilityLabel("\(String(localized: "Workspace")): \(model.workspaceDisplayName)")
        }
    }

    private var selectedExecutionBackendDisplayName: String {
        activeExecutionBackendCatalog.first(where: { $0.id == model.executionBackend.id })?.displayName ?? model.executionBackend.displayName
    }

    private var activeExecutionBackendCatalog: [MacRemoteExecutionBackend] {
        model.executionHost == .remote ? remoteExecutionBackends : executionBackendCatalog.backends
    }

    private var activeExecutionBackendDescriptor: MacRemoteExecutionBackend? {
        activeExecutionBackendCatalog.first(where: { $0.id == model.executionBackend.id })
    }

    private func executionBackendLabel(_ option: MacExecutionBackendOption, descriptor: MacRemoteExecutionBackend?) -> String {
        var parts = [option.displayName]
        if let summary = descriptor?.usageQuota?.summary, !summary.isEmpty { parts.append(summary) }
        else if let version = descriptor?.version, !version.isEmpty { parts.append(version) }
        return parts.joined(separator: " · ")
    }

    private func executionBackendAvailabilityLabel(_ descriptor: MacRemoteExecutionBackend?) -> String {
        switch descriptor?.availability {
        case "unauthenticated": String(localized: "Sign in required")
        case "incompatible": String(localized: "Incompatible version")
        case "unreachable": String(localized: "Unavailable")
        default: String(localized: "Not installed")
        }
    }

    private var expertManagementButton: some View {
        Button { showsAgentRooms = true } label: {
            HStack(spacing: 4) {
                Text(verbatim: "@").font(.system(size: 13, weight: .semibold, design: .rounded))
                Text("chat.experts.title").lineLimit(1)
            }
            .font(.system(size: 12.5, weight: .medium)).foregroundStyle(.primary.opacity(0.84))
            .padding(.horizontal, 10).frame(height: 32).fixedSize(horizontal: true, vertical: false)
            .macComposerPill(isActive: showsAgentRooms)
        }
        .buttonStyle(.plain).fixedSize(horizontal: true, vertical: false).layoutPriority(1)
        .disabled(model.selectedConversationID == nil).accessibilityIdentifier("chat.experts")
    }

    private var composerLeadingControls: some View {
        HStack(spacing: 6) {
            if remoteConnectionNotice == nil { workspaceSelector }
            composerPermissionModeMenu
            expertManagementButton
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("chat.conversationControls")
    }

    private var composerTrailingControls: some View {
        HStack(spacing: 6) {
            if !usesNolaModelBackend, let summary = activeExecutionBackendDescriptor?.usageQuota?.summary, !summary.isEmpty {
                Button { MacModelCenterNavigationState.shared.showExternalAgents(); selectedSection = .models } label: {
                    HStack(spacing: 4) {
                        Circle().fill(activeExecutionBackendDescriptor?.usageQuota?.limitReached == true ? MacDesignColor.warning : Color.teal).frame(width: 6, height: 6)
                        Text(verbatim: summary).font(.system(size: 11, weight: .medium)).foregroundStyle(.secondary)
                            .lineLimit(1).truncationMode(.tail).frame(maxWidth: 120)
                    }
                    .padding(.horizontal, 8).padding(.vertical, 5)
                    .background(Color.primary.opacity(0.055), in: Capsule(style: .continuous))
                    .overlay(Capsule(style: .continuous).strokeBorder(MacDesignColor.glassRim, lineWidth: 0.75))
                }
                .buttonStyle(.plain).help(summary).accessibilityIdentifier("chat.externalAgentUsagePill")
            }
            modelSelector
        }
    }

    private var modelSetupRequired: Bool {
        MacExecutionBackendPolicy.requiresNolaModel(model.executionBackend.id) && model.selectedModelOption == nil
    }

    @ViewBuilder
    private var composerModelControls: some View {
        if modelSetupRequired {
            let canConnectHost = model.executionHost == .local && model.selectedMessages.isEmpty && model.availableModelOptions.isEmpty
            if canConnectHost {
                MacFirstConversationSetup(model: model, addModel: manageChatModels,
                    connectComputer: { openConnectionsPeerTab(section: .remoteHost) })
            } else {
                VStack(alignment: .leading, spacing: 10) {
                    if model.selectedMessages.isEmpty {
                        Text(String(localized: "Choose a model to start chatting", table: "Chat"))
                            .font(.title.bold()).accessibilityAddTraits(.isHeader)
                    }
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 12) {
                            modelSetupHint
                            Spacer(minLength: 0)
                            modelSetupActions
                        }
                        VStack(alignment: .leading, spacing: 10) {
                            modelSetupHint
                            modelSetupActions
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 8)
                .accessibilityIdentifier("chat.modelSetupPrompt")
            }
        }
    }

    private var modelSetupHint: some View {
        Text(String(localized: "chat.setup.choose", table: "Chat"))
            .font(.body).lineSpacing(3).foregroundStyle(.primary)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var modelSetupActions: some View {
        Button(action: manageChatModels) {
            Label(String(localized: "Configure Model", table: "Chat"), systemImage: "square.3.layers.3d")
        }
        .buttonStyle(.nolaProminent).controlSize(.large).accessibilityIdentifier("chat.configureModel")
    }

    private func manageChatModels() {
        if model.executionHost == .remote {
            Task {
                do { NSWorkspace.shared.open(try await remoteHost.requestWebManagementURL(target: "/models?tab=api")) }
                catch { remoteHostConnectionState = .failed(macRemoteHostUserFacingError(error)) }
            }
        } else {
            if let option = model.selectedModelOption {
                MacModelCenterNavigationState.shared.showSelectedModel(remoteProfileID: option.isLocal ? nil : option.configurationID)
            } else { MacModelCenterNavigationState.shared.showRemoteModels() }
            selectedSection = .models
        }
    }

    private var usesNolaModelBackend: Bool { MacExecutionBackendPolicy.requiresNolaModel(model.executionBackend.id) }

    private var modelSelectorTitle: String {
        let baseTitle: String
        if usesNolaModelBackend {
            baseTitle = model.activeModelName
        } else {
            let extEffort = model.effectiveModelParameters.reasoningPreference.flatMap { $0.isEmpty || $0 == "automatic" ? nil : $0.capitalized }
            baseTitle = [selectedExecutionBackendDisplayName, model.selectedExternalModel(in: activeExecutionBackendDescriptor)?.displayName, extEffort]
                .compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
        }
        return model.executionHost == .remote ? "\(hostSelectorTitle) · \(baseTitle)" : baseTitle
    }

    private var showsHostInModelMenu: Bool {
        model.canUseRemoteHost || model.executionHost == .remote || remoteHostConnectionState.isConfigured
    }

    private var modelSelector: some View {
        let _ = externalModelPreferencesRevision
        let externalBackends = activeExecutionBackendCatalog.filter { $0.id != "nola" }
        return Menu {
            Button {
                if !usesNolaModelBackend { model.selectExecutionBackend(MacExecutionBackendOption(id: "nola", displayName: "Nola"), available: true) }
                model.restoreDefaultModelInheritance()
            } label: {
                Label(String(localized: "Use default chat model", table: "ModelCenter"),
                      systemImage: usesNolaModelBackend && model.inheritsDefaultModel ? "checkmark" : "arrow.uturn.backward")
            }
            Divider()
            if model.configuredModelOptions.isEmpty && model.downloadedModelOptions.isEmpty { Text(String(localized: "Not configured")) }
            if !model.configuredModelOptions.isEmpty {
                Section(model.executionHost == .remote
                    ? String(format: String(localized: "Host: %@ (%lld)"), hostSelectorTitle, Int64(model.configuredModelOptions.count))
                    : String(format: String(localized: "Provider Models (%lld)"), Int64(model.configuredModelOptions.count))) {
                    ForEach(model.configuredModelOptions) { modelOptionButton($0) }
                }
            }
            if !model.downloadedModelOptions.isEmpty {
                Section(String(format: String(localized: "Local Models (%lld)"), Int64(model.downloadedModelOptions.count))) {
                    ForEach(model.downloadedModelOptions) { modelOptionButton($0) }
                }
            }
            if !externalBackends.isEmpty || model.executionHost == .local {
                Divider()
                Section(String(localized: "External Agents")) {
                    ForEach(externalBackends) { descriptor in
                        let option = MacExecutionBackendOption(id: descriptor.id, displayName: descriptor.displayName)
                        let available = descriptor.isAvailable
                        let enabledIDs = MacAssistantPreferences.enabledExternalModelIDs(for: descriptor.id)
                        let enabledModels: [MacRemoteExecutionBackend.Model] = {
                            if !enabledIDs.isEmpty {
                                let matched = enabledIDs.compactMap { id in descriptor.models.first(where: { $0.id == id }) }
                                if !matched.isEmpty { return matched }
                            }
                            let preferredID = MacAssistantPreferences.preferredExternalModelID(for: descriptor.id)
                            if let fallback = descriptor.models.first(where: { $0.id == preferredID })
                                ?? descriptor.models.first(where: { $0.id == descriptor.defaultModelID })
                                ?? descriptor.models.first {
                                return [fallback]
                            }
                            return []
                        }()
                        if available && !enabledModels.isEmpty {
                            let activeModelID = model.executionBackend.id == option.id
                                ? model.selectedExternalModel(in: descriptor)?.id
                                : nil
                            ForEach(enabledModels) { extModel in
                                Button {
                                    model.selectExecutionBackend(option, available: true)
                                    model.selectExternalModel(extModel, backendID: option.id)
                                    if model.conversationModelOverride.reasoningPreference == nil,
                                       let preferredEffort = MacAssistantPreferences.preferredExternalReasoningEffort(for: option.id) {
                                        model.selectExternalReasoningEffort(preferredEffort)
                                    }
                                } label: {
                                    Label("\(option.displayName) · \(extModel.displayName)",
                                          systemImage: activeModelID == extModel.id ? "checkmark" : "terminal")
                                }
                            }
                        } else {
                            Button {
                                model.selectExecutionBackend(option, available: available)
                                if model.selectedConversation?.externalExecutionModelIDs?[option.id] == nil {
                                    let preferredID = MacAssistantPreferences.preferredExternalModelID(for: option.id)
                                    if let initial = descriptor.models.first(where: { $0.id == preferredID })
                                        ?? descriptor.models.first(where: { $0.id == descriptor.defaultModelID })
                                        ?? descriptor.models.first { model.selectExternalModel(initial, backendID: option.id) }
                                }
                                if model.conversationModelOverride.reasoningPreference == nil,
                                   let preferredEffort = MacAssistantPreferences.preferredExternalReasoningEffort(for: option.id) {
                                    model.selectExternalReasoningEffort(preferredEffort)
                                }
                            } label: {
                                Label(available ? executionBackendLabel(option, descriptor: descriptor) : "\(option.displayName) · \(executionBackendAvailabilityLabel(descriptor))",
                                      systemImage: model.executionBackend.id == option.id ? "checkmark" : "terminal")
                            }
                            .disabled(!available)
                            .help(descriptor.diagnostic ?? executionBackendAvailabilityLabel(descriptor))
                        }
                    }
                    if model.executionHost == .local {
                        Button { Task { await executionBackendCatalog.refresh(forceRefresh: true, withUsage: true) } } label: {
                            Label(executionBackendCatalog.isLoading
                                  ? String(localized: "Discovering Local Execution Units…", table: "Chat")
                                  : String(localized: "Refresh External Agents"), systemImage: "arrow.clockwise")
                        }
                        .disabled(executionBackendCatalog.isLoading)
                        .accessibilityIdentifier("chat.discoverExecutionBackends")
                        if let error = executionBackendCatalog.lastError { Text(error) }
                    }
                }
                if !usesNolaModelBackend, let descriptor = activeExecutionBackendDescriptor, !descriptor.models.isEmpty {
                    let selected = model.selectedExternalModel(in: descriptor)
                    Section(String(localized: "Execution Model")) {
                        ForEach(descriptor.models) { option in
                            Button { model.selectExternalModel(option, backendID: descriptor.id) } label: {
                                Label(option.displayName, systemImage: selected?.id == option.id ? "checkmark" : "cpu")
                            }
                        }
                    }
                    let externalEfforts = selected?.reasoningEfforts.isEmpty == false ? (selected?.reasoningEfforts ?? []) : (descriptor.models.first?.reasoningEfforts ?? [])
                    if !externalEfforts.isEmpty {
                        let preferredEffort = MacAssistantPreferences.preferredExternalReasoningEffort(for: descriptor.id)
                        let currentEffort = model.conversationModelOverride.reasoningPreference ?? preferredEffort ?? model.effectiveModelParameters.reasoningPreference ?? "automatic"
                        let defaultHint = preferredEffort ?? selected?.defaultReasoningEffort ?? descriptor.defaultReasoningEffort
                        Section(String(localized: "Reasoning", table: "Chat")) {
                            Button { model.selectExternalReasoningEffort("automatic") } label: {
                                Label(defaultHint.map { "\(String(localized: "Default")) (\($0))" } ?? String(localized: "Default"),
                                      systemImage: currentEffort == "automatic" ? "checkmark" : "sparkles")
                            }
                            ForEach(externalEfforts, id: \.self) { level in
                                Button { model.selectExternalReasoningEffort(level) } label: {
                                    Label(level.capitalized, systemImage: currentEffort.caseInsensitiveCompare(level) == .orderedSame ? "checkmark" : "dial.medium")
                                }
                            }
                        }
                    }
                }
            }
            if showsHostInModelMenu {
                Divider()
                Section(String(localized: "Execution")) {
                    Button { model.selectExecutionHost(.local) } label: {
                        Label(MacExecutionHost.local.title, systemImage: model.executionHost == .local ? "checkmark" : "desktopcomputer")
                    }
                    Button { model.selectExecutionHost(.remote); Task { await refreshRemoteHostConnection() } } label: {
                        Label(MacExecutionHost.remote.title, systemImage: model.executionHost == .remote ? "checkmark" : "network")
                    }.disabled(!model.canUseRemoteHost)
                    Label(hostConnectionStatusTitle, systemImage: hostConnectionStatusSymbol)
                    if remoteHostConnectionState.isConfigured {
                        Button { Task { await refreshRemoteHostConnection() } } label: {
                            Label(macHostText("mac.host.action.retry", "Test Again"), systemImage: "arrow.clockwise")
                        }.disabled({ if case .checking = remoteHostConnectionState { return true }; return false }())
                    }
                    Button { openConnectionsPeerTab(section: .remoteHost) } label: {
                        Label(remoteHostConnectionState.isConfigured ? macHostText("mac.host.action.edit", "Edit Host Connection…") : macHostText("mac.host.action.configure", "Set Up Host…"),
                              systemImage: "gearshape")
                    }
                }
            }
            Divider()
            Button(String(localized: "Conversation model parameters", table: "ModelCenter")) { model.isModelSettingsPresented = true }
                .disabled(!usesNolaModelBackend || model.selectedModelOption == nil)
            if model.executionHost == .remote && !showsHostInModelMenu {
                Button { Task { await refreshRemoteHostConnection() } } label: { Label(String(localized: "Refresh"), systemImage: "arrow.clockwise") }
            }
            if model.executionHost == .local {
                Button { MacModelCenterNavigationState.shared.showLocalModels(); selectedSection = .models } label: {
                    Label(String(localized: "管理与下载本地模型…", table: "ModelCenter"), systemImage: "arrow.down.circle")
                }
            }
            Button(action: manageChatModels) { Label(String(localized: "Manage Models…"), systemImage: "slider.horizontal.3") }
        } label: {
            Label { Text(modelSelectorTitle).lineLimit(1).truncationMode(.tail) }
            icon: { Image(systemName: model.executionHost == .remote ? "network" : "cpu") }
            .font(.system(size: 12.5, weight: .medium))
            .foregroundStyle(model.executionHost == .remote ? hostSelectorColor : .primary)
        }
        .menuStyle(MacPillMenuStyle(height: 32, maxWidth: 260)).frame(maxWidth: 260).fixedSize(horizontal: true, vertical: false)
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            externalModelPreferencesRevision &+= 1
        }
        .help(usesNolaModelBackend ? (model.selectedModelCapabilityStatus?.label.map { "\(modelSelectorTitle) · \($0)" } ?? modelSelectorTitle) : modelSelectorTitle)
        .accessibilityIdentifier("chat.modelSelector")
    }

    private var hostSelectorTitle: String {
        guard model.executionHost == .remote else { return MacExecutionHost.local.title }
        switch remoteHostConnectionState {
        case .notConfigured:
            return macHostText("mac.host.status.not_configured", "Set Up Host")
        case .unverified:
            return MacExecutionHost.remote.title
        case .checking:
            return macHostText("mac.host.status.checking", "Connecting…")
        case .connected(let report):
            return report.displayName
        case .failed:
            return macHostText("mac.host.status.offline", "Host Offline")
        }
    }

    private var hostConnectionStatusTitle: String {
        switch remoteHostConnectionState {
        case .notConfigured:
            return macHostText("mac.host.detail.not_configured", "No host configured")
        case .unverified:
            return macHostText("mac.host.detail.unverified", "Host is configured but not verified")
        case .checking:
            return macHostText("mac.host.detail.checking", "Checking host connection…")
        case .connected(let report):
            return "\(report.displayName) · \(macHostText("mac.host.status.connected", "Connected"))"
        case .failed:
            return macHostText("mac.host.detail.failed", "Host is currently unreachable")
        }
    }

    private var hostConnectionStatusSymbol: String {
        switch remoteHostConnectionState {
        case .notConfigured: return "network.slash"
        case .unverified: return "network.badge.shield.half.filled"
        case .checking: return "network"
        case .connected: return "checkmark.circle.fill"
        case .failed: return "exclamationmark.triangle.fill"
        }
    }

    private var hostSelectorColor: Color {
        guard model.executionHost == .remote else { return .secondary }
        switch remoteHostConnectionState {
        case .notConfigured: return .secondary
        case .unverified: return MacDesignColor.warning
        case .checking: return .secondary
        case .connected: return .secondary
        case .failed: return MacDesignColor.danger
        }
    }

    private var remoteConnectionNotice: AppleHostConnectionNotice? {
        guard model.executionHost == .remote, case .failed(let reason) = remoteHostConnectionState else { return nil }
        return AppleHostConnectionNotice(reason: reason, checking: recheckingFailedHost,
            retry: checkComposerHost, settings: { openConnectionsPeerTab(section: .remoteHost) })
    }

    private func checkComposerHost() {
        guard model.executionHost == .remote, !recheckingFailedHost, remoteHostConnectionState != .checking else { return }
        Task { await refreshRemoteHostConnection() }
    }

    private func refreshRemoteHostConnection() async {
        remoteHostVerificationRevision &+= 1
        let revision = remoteHostVerificationRevision
        if case .failed = remoteHostConnectionState { recheckingFailedHost = true }
        defer { if revision == remoteHostVerificationRevision { recheckingFailedHost = false } }
        let configured = await remoteHost.isConfigured()
        guard revision == remoteHostVerificationRevision else { return }
        model.updateRemoteHostConfigurationState(configured)
        guard configured else {
            remoteHostConnectionState = .notConfigured
            remoteExecutionBackends = []
            return
        }
        if !recheckingFailedHost { remoteHostConnectionState = .checking }
        model.updateRemoteModelCatalog(nil)
        do {
            let report = try await remoteHost.testSavedConnection()
            async let backends = remoteHost.fetchExecutionBackends()
            async let profiles = remoteHost.fetchRemoteModelCatalog()
            let (resolvedBackends, resolvedProfiles) = try await (backends, profiles)
            guard revision == remoteHostVerificationRevision else { return }
            remoteHostConnectionState = .connected(report)
            activeRemoteWorkspaceRoot = report.workspaceRoot ?? report.defaultWorkspaceDir
            activeRemoteWorkspaceIsScratch = report.isScratchWorkspace
            remoteExecutionBackends = resolvedBackends
            model.updateRemoteModelCatalog(resolvedProfiles)
            if recheckingFailedHost, model.executionHost == .remote, model.remoteObservationNeedsAttention {
                model.recheckRemoteRun()
            }
        } catch {
            guard revision == remoteHostVerificationRevision else { return }
            remoteHostConnectionState = .failed(macRemoteHostUserFacingError(error))
            remoteExecutionBackends = []
            model.updateRemoteModelCatalog(nil)
        }
    }

    private func dismissRemoteHostWorkspacePopovers() {
        showsRemoteHostWorkspacePopover = false
        showsHeaderRemoteHostWorkspacePopover = false
    }

    private func presentRemoteWorkspaceBrowser() {
        guard let activeConfig = hostConfigurationStore.load() else { return }
        remoteWorkspaceBrowserSession = RemoteWorkspaceBrowserSession(configuration: activeConfig)
    }

    private var remoteHostWorkspacePopoverContent: some View {
        let savedHosts = hostConfigurationStore.listSavedHosts()
        let activeHostID = hostConfigurationStore.activeHostID()
        let connectedReport: MacRemoteHostConnectionReport? = {
            if case .connected(let report) = remoteHostConnectionState { return report }
            return nil
        }()
        let currentWorkspace = effectiveRemoteWorkspacePath ?? ""
        let isScratch = effectiveRemoteWorkspaceIsScratch
        let workspaceChoices: [String] = {
            var seen = Set<String>()
            var result: [String] = []
            for path in (connectedReport?.recentWorkspaces ?? []) + (connectedReport?.sharedRootDirs ?? []) {
                let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty, seen.insert(trimmed).inserted { result.append(trimmed) }
            }
            if !currentWorkspace.isEmpty, seen.insert(currentWorkspace).inserted { result.insert(currentWorkspace, at: 0) }
            return result
        }()

        return VStack(alignment: .leading, spacing: 10) {
            Text(String(localized: "Switch Host")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 3) {
                Button { model.selectExecutionHost(.local); dismissRemoteHostWorkspacePopovers() } label: {
                    HStack(spacing: 8) {
                        Image(systemName: model.executionHost == .local ? "checkmark" : "desktopcomputer").font(.system(size: 11, weight: .semibold)).frame(width: 14)
                        Text(String(localized: "Local")).font(.callout)
                        Spacer()
                    }
                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary)
                    .padding(.horizontal, 8).padding(.vertical, 5)
                    .background(model.executionHost == .local ? MacDesignColor.brand.opacity(0.14) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                }.buttonStyle(.plain)

                ForEach(savedHosts) { host in
                    let isSelected = model.executionHost == .remote && host.id == activeHostID
                    Button {
                        _ = hostConfigurationStore.selectActiveHost(id: host.id)
                        model.selectExecutionHost(.remote)
                        activeRemoteWorkspaceRoot = host.lastWorkspaceRoot
                        activeRemoteWorkspaceIsScratch = false
                        dismissRemoteHostWorkspacePopovers()
                        Task { await refreshRemoteHostConnection() }
                    } label: {
                        HStack(spacing: 8) {
                            if isSelected {
                                Image(systemName: "checkmark").font(.system(size: 11, weight: .semibold)).foregroundStyle(MacDesignColor.brand).frame(width: 14)
                            } else { Circle().fill(MacDesignColor.success.opacity(0.85)).frame(width: 7, height: 7).frame(width: 14) }
                            Text(host.displayName).font(.callout.weight(isSelected ? .semibold : .regular))
                                .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary).lineLimit(1)
                            Spacer()
                            if let ms = host.lastLatencyMs { Text("\(ms)ms").font(.caption2).foregroundStyle(.secondary) }
                        }
                        .padding(.horizontal, 8).padding(.vertical, 5)
                        .background(isSelected ? MacDesignColor.brand.opacity(0.14) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                    }.buttonStyle(.plain)
                }
            }
            Divider()
            HStack {
                Text(String(localized: "Host Workspace Directory")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                Spacer()
                if isSwitchingRemoteWorkspace { ProgressView().controlSize(.mini) }
            }
            if let error = remoteWorkspaceSwitchError { Text(error).font(.caption2).foregroundStyle(MacDesignColor.danger) }
            VStack(alignment: .leading, spacing: 3) {
                ForEach(workspaceChoices.prefix(6), id: \.self) { path in
                    let isCurrent = path == currentWorkspace
                    Button { Task { await switchRemoteConversationWorkspace(to: path) } } label: {
                        HStack(spacing: 8) {
                            Image(systemName: isCurrent ? "checkmark" : "folder").font(.system(size: 11, weight: .medium))
                                .foregroundStyle(isCurrent ? MacDesignColor.brand : .secondary).frame(width: 14)
                            Text(path).font(.system(.caption, design: .monospaced))
                                .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary).lineLimit(1).truncationMode(.middle)
                            Spacer()
                        }
                        .padding(.horizontal, 8).padding(.vertical, 4)
                        .background(isCurrent ? MacDesignColor.brand.opacity(0.10) : Color.clear, in: RoundedRectangle(cornerRadius: 6))
                    }.buttonStyle(.plain).disabled(isSwitchingRemoteWorkspace)
                }
            }
            if isScratch {
                HStack(spacing: 6) {
                    Image(systemName: "exclamationmark.triangle.fill").font(.caption2).foregroundStyle(MacDesignColor.warning)
                    Text(String(localized: "Sandbox directory notice: temporary sandbox files are not synced across hosts."))
                        .font(.caption2).foregroundStyle(MacDesignColor.warning).fixedSize(horizontal: false, vertical: true)
                }
                .padding(.horizontal, 8).padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading)
                .background(MacDesignColor.warning.opacity(0.12), in: RoundedRectangle(cornerRadius: 7))
            }
            Divider()
            HStack(spacing: 8) {
                Button { dismissRemoteHostWorkspacePopovers(); presentRemoteWorkspaceBrowser() } label: {
                    Label(String(localized: "Browse…"), systemImage: "folder.badge.gearshape")
                }.buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(!remoteHostConnectionState.isConfigured)
                Spacer()
                Button { dismissRemoteHostWorkspacePopovers(); openConnectionsPeerTab(section: .remoteHost) } label: {
                    Label(String(localized: "Hosts…"), systemImage: "gearshape")
                }.buttonStyle(.borderless).controlSize(.small).foregroundStyle(.secondary)
            }
        }
        .padding(12).frame(width: 300)
    }

    private func switchRemoteConversationWorkspace(to path: String) async {
        guard let conversationID = model.selectedConversationID, !conversationID.isEmpty else {
            dismissRemoteHostWorkspacePopovers()
            presentRemoteWorkspaceBrowser()
            return
        }
        isSwitchingRemoteWorkspace = true
        remoteWorkspaceSwitchError = nil
        defer { isSwitchingRemoteWorkspace = false }
        do {
            let result = try await MacRemoteHostService.shared.updateRemoteConversationWorkspace(
                conversationId: conversationID, workspaceRoot: path)
            activeRemoteWorkspaceRoot = result.workspaceRoot
            activeRemoteWorkspaceIsScratch = result.isScratch
            model.syncConversationWorkspaceRoot(result.isScratch ? nil : result.workspaceRoot,
                conversationID: conversationID, persistToCore: false)
            if let activeID = hostConfigurationStore.activeHostID() {
                hostConfigurationStore.updateHostMetadata(id: activeID, workspaceRoot: result.workspaceRoot,
                    modelCount: nil)
            }
            dismissRemoteHostWorkspacePopovers()
        } catch { remoteWorkspaceSwitchError = macRemoteHostUserFacingError(error) }
    }

    private func modelOptionButton(_ option: MacChatModelOption) -> some View {
        let isHostDefault = model.executionHost == .remote
            && model.remoteDefaultModelResolution.profileID == option.configurationID
        let labelTitle = isHostDefault ? "\(option.displayName) · \(String(localized: "Default"))" : option.displayName
        return Button {
            if !usesNolaModelBackend {
                model.selectExecutionBackend(MacExecutionBackendOption(id: "nola", displayName: "Nola"), available: true)
            }
            model.selectModel(option)
        } label: {
            Label(labelTitle,
                systemImage: usesNolaModelBackend && model.selectedModelOption?.id == option.id ? "checkmark" : option.symbol
            )
        }
    }

    private func beginInlineTitle() {
        guard let conversation = model.selectedConversation, conversation.isPersisted else { return }
        editingTitleConversationID = conversation.id
        inlineTitleDraft = MacConversationTitlePolicy.displayTitle(conversation.title, conversationID: conversation.id)
        isEditingTitle = true
        Task { @MainActor in
            await Task.yield()
            titleFocused = true
        }
    }

    private func commitInlineTitle() {
        let targetID = editingTitleConversationID
        let draft = inlineTitleDraft
        isEditingTitle = false
        editingTitleConversationID = nil
        titleFocused = false
        isTitleHovered = false
        guard let targetID else { return }
        model.renameConversation(id: targetID, to: draft)
    }

    private func cancelInlineTitle() {
        isEditingTitle = false
        editingTitleConversationID = nil
        titleFocused = false
        isTitleHovered = false
    }

    private func toggleSidebar() {
        withAnimation(MacDesignTokens.Motion.structure) {
            if layoutMode == .compactOverlay {
                activeOverlay = activeOverlay == .sidebar ? nil : .sidebar
            } else {
                activeOverlay = nil
                columnVisibility = columnVisibility == .detailOnly ? .all : .detailOnly
            }
        }
    }

    private func toggleInspector() {
        withAnimation(MacDesignTokens.Motion.structure) {
            if layoutMode == .threeColumn {
                activeOverlay = nil
                if showsInspector {
                    showsInspector = false
                    codeReference = nil
                } else { showsInspector = true }
            } else {
                let opening = activeOverlay != .inspector
                activeOverlay = opening ? .inspector : nil
                showsInspector = opening
                if !opening { codeReference = nil }
            }
        }
    }

    private func openCodeReference(_ reference: MacCodeReference) {
        // A file URI carries no Host authority. Recheck canonical ownership at
        // the action boundary; selecting a local endpoint cannot relabel history.
        let sourceOwner: AppleConversationSourceOwner?
        if model.selectedConversationID == nil || model.selectedConversation?.isPersisted == false {
            sourceOwner = model.executionHost == .local ? .local : nil
        } else if let owner = model.selectedConversationID {
            sourceOwner = try? previewRepository.conversationSourceOwner(conversationID: owner)
        } else { sourceOwner = nil }
        guard MacFilePreviewPolicy.allowsLocalRead(sourceOwner: sourceOwner,
            isLocalExecutionHost: model.executionHost == .local, url: reference.url
        ) else {
            blockedFileReference = reference
            return
        }
        codeReference = reference
    }

    private func openSelectedConversationWindow() {
        guard let selectedConversationID = model.selectedConversationID else {
            openWindow(id: "chat")
            return
        }
        openWindow(value: selectedConversationID)
    }

    private func reviewWorkspace() {
        Task {
            guard let workspaceURL = await model.workspaceForReview() else { return }
            openWindow(value: MacWorkspaceReviewRoute(path: workspaceURL.path))
        }
    }
}

private struct MacMainChatWindowIdentifierTag: NSViewRepresentable {
    let identifier: String

    func makeNSView(context: Context) -> MainWindowTagView {
        let view = MainWindowTagView(frame: .zero)
        view.desiredIdentifier = identifier
        return view
    }

    func updateNSView(_ nsView: MainWindowTagView, context: Context) {
        nsView.desiredIdentifier = identifier
        nsView.applyIdentifier()
    }

    final class MainWindowTagView: NSView {
        var desiredIdentifier = "nola.main.chat"

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            applyIdentifier()
        }

        func applyIdentifier() {
            guard let window else { return }
            if window.identifier?.rawValue != desiredIdentifier {
                window.identifier = NSUserInterfaceItemIdentifier(desiredIdentifier)
            }
            MacMainChatNavigationHandoff.registerMainChatWindow(window)
        }
    }
}

struct MacRunningLocalModelIndicator: View {
    let showsModelName: Bool
    let onOpenLocalModels: () -> Void

    @State private var runtimeStatus: MacLocalModelRuntimeStatus = MacMLXOpenAIService.shared.status
    @State private var activeEndpoint: MacMLXOpenAIService.Endpoint? = MacMLXOpenAIService.shared.activeEndpoint
    @State private var showsPopover = false
    @State private var isStopping = false

    private var isVisible: Bool { runtimeStatus.phase == .ready || runtimeStatus.isStarting }

    private var modelDisplayName: String {
        if let name = runtimeStatus.displayName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            return name
        }
        if let id = runtimeStatus.modelID ?? activeEndpoint?.modelID,
           let profile = MacLocalModelProfile.resolve(id) { return profile.displayName }
        return runtimeStatus.modelID ?? activeEndpoint?.modelID ?? String(localized: "local.runtime.indicator.default_name")
    }

    private var engineTitle: String {
        if let endpoint = activeEndpoint { return endpoint.engine.title }
        if let id = runtimeStatus.modelID, let profile = MacLocalModelProfile.resolve(id),
           let engine = profile.engine { return engine.title }
        return MacLocalInferenceEngine.mlx.title
    }

    private var contextWindowText: String {
        let tokens: Int
        if let endpoint = activeEndpoint {
            tokens = endpoint.contextWindowTokens
        } else if let id = runtimeStatus.modelID,
                  let profile = MacLocalModelProfile.resolve(id) {
            tokens = profile.defaultParameters.maxContextLength
        } else { tokens = MacLocalModelProfile.defaultContextTokens }
        if tokens >= 1_024 && tokens % 1_024 == 0 { return "\(tokens / 1_024)K" }
        return tokens.formatted()
    }

    var body: some View {
        Group {
            if isVisible {
                Button { showsPopover.toggle() } label: {
                    HStack(spacing: 6) {
                        Circle().fill(runtimeStatus.isStarting ? MacDesignColor.warning : MacDesignColor.success).frame(width: 7, height: 7)
                        Image(systemName: "cpu").font(.system(size: 12, weight: .semibold)).foregroundStyle(.primary)
                        if showsModelName {
                            Text(verbatim: modelDisplayName).font(.system(size: 11.5, weight: .medium)).foregroundStyle(.primary)
                                .lineLimit(1).truncationMode(.tail).frame(maxWidth: 140, alignment: .leading)
                        }
                    }
                    .padding(.horizontal, 9).frame(height: 28)
                    .background(MacDesignColor.subtleFill, in: Capsule(style: .continuous))
                    .overlay {
                        Capsule(style: .continuous)
                            .strokeBorder((runtimeStatus.isStarting ? MacDesignColor.warning : MacDesignColor.success).opacity(0.35), lineWidth: 0.75)
                    }
                }
                .buttonStyle(.plain)
                .help("\(modelDisplayName) · \(engineTitle) · \(contextWindowText)")
                .accessibilityLabel(String(format: String(localized: "local.runtime.indicator.accessibility"), modelDisplayName))
                .accessibilityIdentifier("workspace.runningLocalModelIndicator")
                .popover(isPresented: $showsPopover, arrowEdge: .bottom) { popoverContent }
            }
        }
        .onAppear(perform: syncRuntimeState)
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacLocalModelRuntimeDidChange)) { _ in syncRuntimeState() }
    }

    private var popoverContent: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 10) {
                Circle().fill(runtimeStatus.isStarting ? MacDesignColor.warning : MacDesignColor.success).frame(width: 8, height: 8).padding(.top, 5)
                VStack(alignment: .leading, spacing: 3) {
                    Text(verbatim: modelDisplayName).font(.headline).lineLimit(2)
                    Text(runtimeStatus.isStarting ? String(localized: "local.runtime.indicator.starting") : String(localized: "local.runtime.indicator.running"))
                        .font(.caption).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            Divider().opacity(0.5)
            VStack(alignment: .leading, spacing: 6) {
                HStack { Text(String(localized: "local.runtime.indicator.engine")).foregroundStyle(.secondary); Spacer(); Text(verbatim: engineTitle).fontWeight(.medium) }
                HStack { Text(String(localized: "local.runtime.indicator.context")).foregroundStyle(.secondary); Spacer(); Text(verbatim: contextWindowText).fontWeight(.medium).monospacedDigit() }
            }.font(.caption)
            Divider().opacity(0.5)
            HStack(spacing: 8) {
                Button(role: .destructive, action: stopLocalModel) {
                    Label(String(localized: "local.runtime.indicator.stop"), systemImage: "stop.fill").frame(maxWidth: .infinity)
                }.buttonStyle(.nolaDestructiveProminent).disabled(isStopping).accessibilityIdentifier("workspace.runningLocalModel.stop")
                Button { showsPopover = false; onOpenLocalModels() } label: {
                    Text(String(localized: "local.runtime.indicator.open_models"))
                }.buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("workspace.runningLocalModel.openModels")
            }
        }.padding(14).frame(width: 280)
    }

    private func syncRuntimeState() {
        runtimeStatus = MacMLXOpenAIService.shared.status
        activeEndpoint = MacMLXOpenAIService.shared.activeEndpoint
        if !isVisible {
            showsPopover = false
            isStopping = false
        }
    }

    private func stopLocalModel() {
        guard !isStopping else { return }
        isStopping = true
        showsPopover = false
        Task.detached(priority: .userInitiated) {
            MacMLXOpenAIService.shared.stop()
            await MainActor.run {
                syncRuntimeState()
                NotificationCenter.default.post(name: .nolaMacConfigurationDidChange, object: nil)
            }
        }
    }
}

#if DEBUG
#endif

/// Isolate device polling and animation from the message list. The open
/// workspace already reads this snapshot and takes over while visible.
/// Strictly reflects cross-device collaboration status — ordinary local
/// conversations never activate or spin this indicator.
struct MacDeviceActivityButton: View {
    let server: MacManagedNolaServer
    let session: AppleVerifySession?
    let selected: Bool
    let open: (Bool) -> Void
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scene
    @State private var lastHost: AppleVerifyHostInfo?
    @State private var worker: MacWorkerInfo.Activity?
    @State private var changes = 0

    private var info: MacManagedNolaServerInfo? {
        if case .ready(let value) = server.state { return value }
        return nil
    }

    private struct ObservationKey: Equatable {
        let visible: Bool
        let info: MacManagedNolaServerInfo?
        let session: UUID?
        let changes: Int
    }

    var body: some View {
        let key = ObservationKey(visible: scene == .active, info: info, session: session?.id, changes: changes)
        let host = session == nil ? lastHost : session?.nodesFailed == false ? session?.nodes?.host : nil
        let receiving = info == nil && worker?.connected == true
        let shared = receiving || (info != nil && (host?.isSharing == true || info?.canConnectDirectly == true || info?.tailcatIngressActive == true))
        let busy = (info != nil && (host?.hasActivity == true || session?.active == true))
            || (receiving && (worker?.busy ?? 0) > 0)
        let text = AppleWorkerText(locale)
        let status = text(busy ? "activity" : shared ? "sharing" : "hostIdle")
        Button { open(receiving) } label: {
            AppleCollaborationGlyph(shared: shared, active: busy)
                .frame(width: 36, height: 36)
                .background(Circle().fill(Color.accentColor.opacity(shared || busy ? 0.10 : 0)))
                .contentShape(Rectangle())
        }
        .macToolbarIcon(isActive: selected)
        .help(text("title") + " · " + status)
        .accessibilityLabel(text("title"))
        .accessibilityValue(status)
        .accessibilityIdentifier("workspace.workerPanel")
        .task(id: key) {
            guard key.visible, key.session == nil else { return }
            while !Task.isCancelled {
                let active: Bool
                if let info = key.info {
                    let snapshot = try? await AppleVerifyHostAPI.fetchNodes(info.localClient)
                    guard !Task.isCancelled else { return }
                    if lastHost != snapshot?.host { lastHost = snapshot?.host }
                    active = snapshot?.host.hasActivity == true
                } else {
                    let value = await MacWorkerInfo.activity(environment: server.environment)
                    guard !Task.isCancelled else { return }
                    if worker != value { worker = value }
                    active = value?.connected == true
                }
                do { try await Task.sleep(for: .seconds(active ? 3 : 12)) } catch { return }
            }
        }
        .onCoreChange([.activity, .devices, .conversations]) { changes &+= 1 }
    }
}

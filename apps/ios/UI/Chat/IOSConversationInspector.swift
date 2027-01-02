// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

enum IOSConversationInspectorPane: String, Identifiable {
    case progress, goals, resources
    var id: String { rawValue }
}

typealias IOSInspectorProgressFacts = AppleInspectorProgress

nonisolated struct IOSInspectorProgressSnapshot: Sendable {
    var supportsGoalControl = false
    var pendingGoalControl: AppleGoalControlIntent? = nil
    var goalControlNotice: String? = nil
    var goalDraft: AppleGoalDraft? = nil
    let facts: IOSInspectorProgressFacts?
    let plan: IOSInspectorProgressFacts.Plan?

    static func decode(_ value: AgentCoreJSONValue, sourceHostID: String?, conversationID: String) throws -> Self {
        guard case .object(let fields) = value, sourceHostID?.isEmpty != true else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let base: Set<String> = ["conversation_id", "goal_projection", "plan"]
        let required = sourceHostID == nil ? base : base.union(["source_host_id"])
        let keys = Set(fields.keys)
        guard keys == required || keys == required.union(["task_projection"]) else {
            throw IOSApplicationRuntimeError.invalidResponse
        }
        let projection = try AppleJSONCodec.decoder.decode(AppleInspectorProgress.self, from: AppleJSONCodec.encoder.encode(value))
        guard projection.matches(owner: conversationID, host: sourceHostID) else { throw IOSApplicationRuntimeError.invalidResponse }
        return Self(facts: projection, plan: projection.plan)
    }
}

struct IOSInspectorDisplayEntry {
    let facts: IOSInspectorProgressFacts?
    let plan: IOSInspectorProgressFacts.Plan?
}

struct IOSConversationInspector: View {
    let pane: IOSConversationInspectorPane
    let conversationID: String?
    let displayCache: AppleInspectorDisplayCache<IOSInspectorDisplayEntry>
    let loadProgress: @MainActor (String) async throws -> IOSInspectorProgressSnapshot
    var submitGoalControl: (@MainActor (String, AppleGoalControl?) async throws -> Bool)? = nil
    var discardGoalControl: (@MainActor (String) async throws -> Void)? = nil
    let controlDispatch: IOSDispatchControl
    let documents: [UserUploadedContextItem]
    let processingState: ChatProcessingState
    var initialObjective: String = ""
    var embeddedInNavigationStack: Bool = false
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.locale) private var locale
    @State private var facts: IOSInspectorProgressFacts?
    @State private var plan: IOSInspectorProgressFacts.Plan?
    @State private var loadedOwner: String?
    @State private var appliedInitialObjective = false
    @State private var loading: Bool
    @State private var failed = false
    @State private var retry = 0
    @State private var changedMeanwhile = false
    @State private var pause: Task<Void, Never>?
    @State private var supportsGoalControl: Bool
    @State private var pendingGoalControl: AppleGoalControlIntent?
    @State private var goalControlNotice: String?
    @State private var sendingGoalControl = false
    private enum GoalSheet: Identifiable {
        case start
        case schedule(owner: String, goalID: String, token: String)
        var id: String {
            switch self {
            case .start: "start"
            case .schedule: "schedule"
            }
        }
    }
    @State private var activeGoalSheet: GoalSheet?
    @State private var goalObjective = ""
    @State private var goalConstraints = ""
    @FocusState private var goalObjectiveFocused: Bool
    @State private var goalToCancel: AppleGoalControl?
    @State private var goalWake = Date().addingTimeInterval(3600)
    @State private var copiedResourceID: UserUploadedContextItem.ID?
    @State private var dispatch = IOSDispatchModel()

    init(
        pane: IOSConversationInspectorPane, conversationID: String?,
        displayCache: AppleInspectorDisplayCache<IOSInspectorDisplayEntry>,
        loadProgress: @escaping @MainActor (String) async throws -> IOSInspectorProgressSnapshot,
        submitGoalControl: (@MainActor (String, AppleGoalControl?) async throws -> Bool)? = nil,
        discardGoalControl: (@MainActor (String) async throws -> Void)? = nil,
        controlDispatch: @escaping IOSDispatchControl, documents: [UserUploadedContextItem], processingState: ChatProcessingState,
        initialObjective: String = "", embeddedInNavigationStack: Bool = false
    ) {
        self.displayCache = displayCache
        self.pane = pane; self.conversationID = conversationID; self.loadProgress = loadProgress
        self.submitGoalControl = submitGoalControl; self.discardGoalControl = discardGoalControl; self.controlDispatch = controlDispatch
        self.documents = documents; self.processingState = processingState
        self.initialObjective = initialObjective; self.embeddedInNavigationStack = embeddedInNavigationStack
        let cached = conversationID.flatMap { displayCache[$0] }
        _facts = State(initialValue: cached?.facts)
        _plan = State(initialValue: cached?.plan)
        _loadedOwner = State(initialValue: cached != nil ? conversationID : nil)
        _loading = State(initialValue: cached == nil)
        _supportsGoalControl = State(initialValue: false)
    }

    private var inspectorContent: some View {
        List {
            Group {
                if pane == .resources {
                    if documents.isEmpty {
                        ContentUnavailableView(String(localized: "inspector.no_resources", table: "ConversationInspector"), systemImage: "folder")
                            .listRowBackground(Color.clear).listRowSeparator(.hidden)
                    }
                    ForEach(documents) { item in
                        DisclosureGroup {
                            VStack(alignment: .leading, spacing: 10) {
                                HStack(spacing: 12) {
                                    Button {
                                        UIPasteboard.general.string = item.content
                                        NolaHaptics.selection()
                                        copiedResourceID = item.id
                                        Task { @MainActor in
                                            try? await Task.sleep(for: .seconds(1.5))
                                            if copiedResourceID == item.id { copiedResourceID = nil }
                                        }
                                    } label: {
                                        Label(
                                            copiedResourceID == item.id
                                                ? NSLocalizedString("chat.message.copied", value: "Copied", comment: "Copied resource")
                                                : NSLocalizedString("chat.message.copy", value: "Copy", comment: "Copy resource"),
                                            systemImage: copiedResourceID == item.id ? "checkmark" : "doc.on.doc"
                                        )
                                        .font(.caption.weight(.medium)).frame(minHeight: 44)
                                    }
                                    .buttonStyle(NolaSecondaryButtonStyle()).controlSize(.small)
                                    ShareLink(item: item.content) {
                                        Label(NSLocalizedString("chat.message.share", value: "Share", comment: "Share resource"), systemImage: "square.and.arrow.up")
                                            .font(.caption.weight(.medium)).frame(minHeight: 44)
                                    }
                                    .buttonStyle(NolaSecondaryButtonStyle()).controlSize(.small)
                                    Spacer()
                                }
                                Text(item.content).textSelection(.enabled).font(.callout).frame(maxWidth: .infinity, alignment: .leading)
                            }
                            .padding(.vertical, 8)
                        } label: {
                            let ext = (item.name as NSString).pathExtension.lowercased()
                            let icon = ext == "pdf" ? "doc.richtext" : (["png", "jpg", "jpeg", "webp", "heic"].contains(ext) ? "photo" : "doc.text")
                            Label(item.name, systemImage: icon)
                        }
                        .disclosureGroupStyle(NolaRowDisclosureStyle(isPlain: true))
                    }
                } else if conversationID == nil {
                    ContentUnavailableView {
                        Label(String(localized: "inspector.progress", table: "ConversationInspector"), systemImage: "bubble.left.and.bubble.right")
                    } description: {
                        Text(String(localized: "inspector.conversation_needed", table: "ConversationInspector"))
                    }
                    .listRowBackground(Color.clear).listRowSeparator(.hidden)
                } else if (loading && facts == nil && plan == nil) || loadedOwner != conversationID {
                    ProgressView().frame(maxWidth: .infinity).listRowBackground(Color.clear).listRowSeparator(.hidden)
                } else if failed && facts == nil && plan == nil {
                    Text("inspector.failed", tableName: "ConversationInspector")
                    Button(String(localized: "inspector.retry", table: "ConversationInspector")) { retry += 1 }
                } else {
                    if failed {
                        Text("inspector.failed", tableName: "ConversationInspector")
                        Button(String(localized: "inspector.retry", table: "ConversationInspector")) { retry += 1 }
                    }
                    // The goal has its own status. An idle composer is not a
                    // second status for a paused or scheduled goal.
                    if pane != .goals || processingState.blocksInput {
                        Section {
                            HStack {
                                Text(goalText("inspector.section.status", "Session status")).font(.subheadline.weight(.medium))
                                Spacer()
                                status(processingState.blocksInput ? "running" : "idle")
                            }
                        }
                    }
                    let allTasks = facts?.task_projection?.items(for: conversationID ?? "") ?? []
                    let dispatched = allTasks.filter { $0.view != nil }, currentTasks = allTasks.filter { $0.view == nil }
                    if pane == .goals, facts?.goal_projection?.active == nil, supportsGoalControl, submitGoalControl != nil {
                        Section { goalControls }
                    }
                    if pane == .goals, let goal = facts?.goal_projection?.active {
                        Section {
                            VStack(alignment: .leading, spacing: 8) { Text(goal.objective).font(.headline); status(goal.status) }
                            if let wake = goal.next_wake_at_epoch_ms, wake > 0 {
                                LabeledContent(goalText("goal.wake", "Continue at")) {
                                    Text(Date(timeIntervalSince1970: TimeInterval(wake) / 1_000.0), format: .dateTime.month().day().hour().minute())
                                }
                                .font(.subheadline).foregroundStyle(.primary)
                            }
                            if supportsGoalControl && submitGoalControl != nil { goalControls }
                        }
                        let constraints = goal.constraintsOutsideRequirements
                        if !constraints.isEmpty {
                            Section(goalText("goal.constraints", "Constraints")) {
                                ForEach(constraints.indices, id: \.self) { Text(verbatim: constraints[$0]).accessibilityIdentifier("goal.constraint.\($0)") }
                            }
                        }
                        let sortedRequirements = goal.requirements.values.sorted { $0.id < $1.id }
                        if !sortedRequirements.isEmpty {
                            Section(goalText("goal.section.requirements", "Requirements")) {
                                ForEach(sortedRequirements) { inspectorStatusRow(title: $0.description, state: $0.status) }
                            }
                        }
                        let workEntries = goal.work.current
                        if !workEntries.isEmpty {
                            Section(goalText("goal.section.work", "Progress")) {
                                ForEach(workEntries) { entry in
                                    if let value = entry.progress { inspectorStatusRow(title: entry.content, state: value) }
                                    else { Text(entry.content) }
                                }
                            }
                        }
                    }
                    if pane != .goals {
                        if let owner = conversationID, !dispatched.isEmpty {
                            IOSDispatchedWork(tasks: dispatched, model: dispatch, control: { try await controlDispatch(owner, $0, $1, $2) }) { retry += 1 }
                        }
                        let todos = plan?.todos ?? []
                        if !todos.isEmpty {
                            Section(goalText("inspector.section.checklist", "Checklist")) {
                                ForEach(todos) { inspectorStatusRow(title: $0.content, state: $0.status) }
                            }
                        }
                        if !currentTasks.isEmpty {
                            Section(goalText("inspector.section.tasks", "Tasks")) {
                                ForEach(currentTasks) { task in
                                    if task.isActive, task.waiting_for_coordinator == true {
                                        VStack(alignment: .leading, spacing: 6) {
                                            Text(taskDisplayTitle(task)).font(.body)
                                            AppleTaskAssignmentLabel(detail: task.assignmentDetail(locale: locale))
                                            IOSCoordinatorWaitStatus()
                                        }
                                        .listRowBackground(DesignTokens.cardBackgroundColor)
                                    } else {
                                        inspectorStatusRow(title: taskDisplayTitle(task), state: task.state, task: task)
                                    }
                                }
                            }
                        }
                    }
                    if facts?.goal_projection?.active == nil && (pane == .goals || ((plan?.todos.isEmpty ?? true) && allTasks.isEmpty)) {
                        ContentUnavailableView(
                            pane == .goals ? String(localized: "work.tools.noGoal") : String(localized: "inspector.no_plan", table: "ConversationInspector"),
                            systemImage: pane == .goals ? "target" : "checklist"
                        )
                        .listRowBackground(Color.clear).listRowSeparator(.hidden)
                    }
                }
            }
            .listRowBackground(DesignTokens.surfaceColor)
            .listRowSeparatorTint(DesignTokens.borderColor)
        }
        .nolaGroupedSurface()
        .presentsDispatch(dispatch)
        .navigationTitle(pane == .goals ? String(localized: "work.tools.goals") : pane == .progress
            ? String(localized: "inspector.progress", table: "ConversationInspector")
            : String(localized: "inspector.resources", table: "ConversationInspector"))
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if !embeddedInNavigationStack {
                ToolbarItem(placement: .confirmationAction) {
                    Button(L10n.close) { dismiss() }.accessibilityIdentifier("chat.inspector.close")
                }
            }
        }
    }

    var body: some View {
        Group {
            if embeddedInNavigationStack { inspectorContent } else { NavigationStack { inspectorContent } }
        }
        .task(id: "\(conversationID ?? ""):\(pane.rawValue):\(scenePhase):\(sendingGoalControl):\(retry)") {
            if loadedOwner != conversationID {
                let cached = conversationID.flatMap { displayCache[$0] }
                facts = cached?.facts; plan = cached?.plan; supportsGoalControl = false
                appliedInitialObjective = false
                pendingGoalControl = nil; goalControlNotice = nil; sendingGoalControl = false
                activeGoalSheet = nil; goalObjective = ""; goalConstraints = ""; goalToCancel = nil
            }
            guard !sendingGoalControl else { return }
            if scenePhase != .active && loadedOwner == conversationID && supportsGoalControl { return }
            loadedOwner = conversationID; loading = (facts == nil && plan == nil); failed = false
            guard pane != .resources, let owner = conversationID else { loading = false; return }
            repeat {
                changedMeanwhile = false
                do {
                    let result = try await loadProgress(owner)
                    guard !Task.isCancelled, conversationID == owner else { return }
                    guard result.facts.map({ $0.conversation_id == owner }) ?? true,
                          result.plan.map({ $0.conversation_id == owner }) ?? true else { throw IOSApplicationRuntimeError.invalidResponse }
                    if facts != result.facts { facts = result.facts }
                    if plan != result.plan { plan = result.plan }
                    loading = false; failed = false
                    supportsGoalControl = result.supportsGoalControl
                    displayCache[owner] = .init(facts: result.facts, plan: result.plan)
                    if let pending = pendingGoalControl, result.pendingGoalControl == nil, result.goalControlNotice == nil {
                        goalControlNotice = nil
                        if pending.control.action == .start { goalObjective = ""; goalConstraints = "" }
                    }
                    pendingGoalControl = result.pendingGoalControl
                    if !appliedInitialObjective {
                        appliedInitialObjective = true
                        let prefill = initialObjective.trimmingCharacters(in: .whitespacesAndNewlines)
                        if !prefill.isEmpty, facts?.goal_projection?.active == nil, pendingGoalControl == nil {
                            goalObjective = prefill
                            if canStartNewGoal { activeGoalSheet = .start }
                        }
                    }
                    if goalObjective.isEmpty, let draft = result.goalDraft {
                        goalObjective = draft.objective
                        if goalConstraints.isEmpty { goalConstraints = draft.constraints.joined(separator: "\n") }
                    }
                    if let notice = result.goalControlNotice { goalControlNotice = notice }
                } catch {
                    guard !Task.isCancelled, conversationID == owner else { return }
                    supportsGoalControl = false
                    failed = true; loading = false; return
                }
                guard scenePhase == .active else { return }
                let hasTasks = facts?.task_projection?.tasks.values.contains { $0.isActive || $0.view?.tone == "active" } ?? false
                let active = processingState.blocksInput || hasTasks || pendingGoalControl != nil
                    || ["running", "pending"].contains(facts?.goal_projection?.active?.status ?? "")
                // A change in Core ends the wait, never a read. The wait covers a chat on another computer.
                guard !changedMeanwhile else { continue }
                let wait = Task { _ = try? await Task.sleep(for: .seconds(active ? 3 : 15)) }
                pause = wait
                await withTaskCancellationHandler { await wait.value } onCancel: { wait.cancel() }
            } while !Task.isCancelled
        }
        .onCoreChange([.activity, .goals, .conversationState]) {
            if failed { retry += 1 } else { changedMeanwhile = true; pause?.cancel() }
        }
    }

    @ViewBuilder private var goalControls: some View {
        Group {
            if let notice = goalControlNotice {
                Text(notice).font(.subheadline).foregroundStyle(.primary)
            } else if pendingGoalControl != nil {
                Text(goalText("goal.pending", "Waiting for Host confirmation"))
            }
            if pendingGoalControl != nil {
                HStack {
                    Button(goalText("goal.retry", "Retry saved action")) { sendGoalControl(nil) }
                        .buttonStyle(NolaSecondaryButtonStyle()).disabled(sendingGoalControl)
                    if discardGoalControl != nil {
                        Spacer()
                        Button(goalText("goal.discard", "Discard"), role: .destructive, action: discardPendingControl)
                            .buttonStyle(NolaSecondaryButtonStyle()).disabled(sendingGoalControl)
                    }
                }
            } else if let projection = facts?.goal_projection, projection.hasControls {
                HStack {
                    if projection.can_pause {
                        Button { sendObservedGoalControl(.pause) } label: {
                            Label(goalText("goal.pause", "Pause"), systemImage: "pause.fill")
                        }
                        .buttonStyle(NolaSecondaryButtonStyle())
                        .accessibilityIdentifier("goal.pause")
                    }
                    if projection.can_resume {
                        Button { sendObservedGoalControl(.resume) } label: {
                            Label(goalText("goal.resume", "Continue"), systemImage: "play.fill")
                        }
                        .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 16))
                        .accessibilityIdentifier("goal.resume")
                    }
                    Spacer()
                    if projection.can_cancel, let owner = conversationID, let goal = projection.active, let token = projection.control_token {
                        Menu {
                            Button(goalText("goal.schedule", "Schedule continuation")) {
                                if goalWake <= Date() { goalWake = Date().addingTimeInterval(3600) }
                                activeGoalSheet = .schedule(owner: owner, goalID: goal.id, token: token)
                            }
                            Button(goalText("goal.cancel", "Cancel Goal"), role: .destructive) {
                                goalToCancel = AppleGoalControl(action: .cancel, expectedGoalId: goal.id, expectedControlToken: token)
                            }
                        } label: {
                            Image(systemName: "ellipsis.circle")
                                .foregroundStyle(DesignTokens.contentColor)
                                .frame(width: 44, height: 44).contentShape(Rectangle())
                                .accessibilityLabel(goalText("goal.actions", "Goal actions"))
                        }
                        .buttonStyle(.borderless)
                    }
                }
                .disabled(sendingGoalControl)
            } else if canStartNewGoal {
                Button(goalText("goal.start", "Start a Goal")) { activeGoalSheet = .start }.disabled(sendingGoalControl)
            }
            if sendingGoalControl { ProgressView().accessibilityLabel(goalText("goal.sending", "Sending Goal action")) }
        }
        .confirmationDialog(goalText("goal.cancel_title", "End this goal?"), isPresented: Binding(get: { goalToCancel != nil }, set: { if !$0 { goalToCancel = nil } })) {
            Button(goalText("goal.cancel", "Cancel Goal"), role: .destructive) {
                guard let observed = goalToCancel else { return }
                goalToCancel = nil; sendGoalControl(observed)
            }
            Button(L10n.close, role: .cancel) { goalToCancel = nil }
        } message: {
            Text(goalText("goal.cancel_explanation", "Automatic work on this goal will stop. Your conversation and completed results remain."))
        }
        .sheet(item: $activeGoalSheet) { sheet in
            switch sheet {
            case .start:
                NavigationStack {
                    Form {
                        Group {
                            Text(goalText("goal.guidance", "Describe a result. Nola keeps working and pauses when it needs your input or permission.")).foregroundStyle(.primary)
                            TextField(goalText("goal.objective", "What should this Goal achieve?"), text: $goalObjective, axis: .vertical).lineLimit(3...8).focused($goalObjectiveFocused)
                            TextField(goalText("goal.optional_constraints", "Constraints (optional)"), text: $goalConstraints, axis: .vertical).lineLimit(2...5)
                            Text(goalText("goal.example", "Example: review the CLI, fix interaction issues, and run tests.")).font(.callout).foregroundStyle(.secondary)
                            Text(facts?.source_host_id == nil
                                 ? goalText("goal.model_note", "Uses this conversation’s selected model and current tool permissions.")
                                 : goalText("goal.feedback.host_model", "Uses the model and tool permissions set on the host."))
                                .font(.subheadline).foregroundStyle(.primary)
                        }
                        .listRowBackground(DesignTokens.surfaceColor)
                    }
                    .nolaGroupedSurface()
                    .navigationTitle(goalText("goal.start", "Start a Goal"))
                    .onAppear { goalObjectiveFocused = true }
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { activeGoalSheet = nil } }
                        ToolbarItem(placement: .confirmationAction) {
                            Button(goalText("goal.start_action", "Start")) {
                                let objective = goalObjective.trimmingCharacters(in: .whitespacesAndNewlines)
                                let parsedConstraints = goalConstraints.components(separatedBy: .newlines).map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }.filter { !$0.isEmpty }
                                activeGoalSheet = nil
                                sendGoalControl(AppleGoalControl(action: .start, objective: objective, constraints: parsedConstraints))
                            }
                            .disabled(goalObjective.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                        }
                    }
                }
                .toggleStyle(NolaSwitchToggleStyle())
            case .schedule(let owner, let goalID, let token):
                NavigationStack {
                    Form {
                        Section {
                            DatePicker(goalText("goal.wake", "Continue at"), selection: $goalWake, in: Date()...)
                                .listRowBackground(DesignTokens.cardBackgroundColor)
                        } footer: {
                            if facts?.source_host_id == nil {
                                Text("goal.feedback.foreground", tableName: "ConversationInspector")
                            }
                        }
                    }
                    .nolaGroupedSurface()
                    .navigationTitle(goalText("goal.schedule", "Schedule continuation"))
                    .toolbar {
                        ToolbarItem(placement: .cancellationAction) { Button(L10n.close) { activeGoalSheet = nil } }
                        ToolbarItem(placement: .confirmationAction) {
                            Button(goalText("goal.schedule_action", "Schedule")) {
                                activeGoalSheet = nil
                                guard conversationID == owner, loadedOwner == owner else { return }
                                guard facts?.goal_projection?.active?.id == goalID, facts?.goal_projection?.control_token == token else {
                                    goalControlNotice = goalText("goal.feedback.conflict", "The goal changed. Check its status and try again.")
                                    return
                                }
                                sendGoalControl(.init(action: .schedule, expectedGoalId: goalID, expectedControlToken: token,
                                                      wakeAtEpochMs: Int64(goalWake.timeIntervalSince1970 * 1_000)))
                            }
                            .disabled(sendingGoalControl || goalWake <= Date())
                        }
                    }
                }
                .toggleStyle(NolaSwitchToggleStyle())
            }
        }
    }

    private func sendObservedGoalControl(_ action: AppleGoalControl.Action) {
        guard let projection = facts?.goal_projection, let goal = projection.active, let token = projection.control_token else { return }
        sendGoalControl(AppleGoalControl(action: action, expectedGoalId: goal.id, expectedControlToken: token))
    }

    private func sendGoalControl(_ control: AppleGoalControl?) {
        guard !sendingGoalControl, let owner = conversationID, loadedOwner == owner, supportsGoalControl, let submitGoalControl else { return }
        sendingGoalControl = true; goalControlNotice = nil
        Task { @MainActor in
            do {
                let confirmed = try await submitGoalControl(owner, control)
                guard loadedOwner == owner, conversationID == owner else { return }
                if !confirmed { goalControlNotice = goalText("goal.pending", "Waiting for Host confirmation") }
                else if control?.action == .start || pendingGoalControl?.control.action == .start { goalObjective = ""; goalConstraints = "" }
            } catch {
                guard loadedOwner == owner, conversationID == owner else { return }
                goalControlNotice = error.localizedDescription
            }
            sendingGoalControl = false; retry += 1
        }
    }

    private func discardPendingControl() {
        guard !sendingGoalControl, let owner = conversationID, loadedOwner == owner, supportsGoalControl, let discardGoalControl else { return }
        sendingGoalControl = true; goalControlNotice = nil
        Task { @MainActor in
            defer { if loadedOwner == owner && conversationID == owner { sendingGoalControl = false; retry += 1 } }
            do {
                try await discardGoalControl(owner)
                guard loadedOwner == owner, conversationID == owner else { return }
                pendingGoalControl = nil
            } catch {
                guard loadedOwner == owner, conversationID == owner else { return }
                goalControlNotice = error.localizedDescription
            }
        }
    }

    private var canStartNewGoal: Bool { facts?.goal_projection?.canStart ?? true }

    private func taskDisplayTitle(_ task: AppleInspectorTaskList.Item) -> String {
        let step = task.isActive && task.waiting_for_coordinator == true ? nil : task.current_step
        let title = task.displayTitle(locale: locale)
        let prefersTitle = task.assignment != nil || task.verify_check_number != nil
        for candidate in [prefersTitle ? title : step, title, task.lineage?.title] {
            if let text = candidate?.trimmingCharacters(in: .whitespacesAndNewlines), !text.isEmpty { return text }
        }
        switch AgentCoreTaskKind(rawValue: task.kind ?? "") ?? .tool {
        case .agent: return NSLocalizedString("chat.task.agent", value: "Background agent", comment: "Core task kind")
        case .tool: return NSLocalizedString("chat.task.tool", value: "Background tool", comment: "Core task kind")
        case .skill: return NSLocalizedString("chat.task.skill", value: "Skill task", comment: "Core task kind")
        case .dataRefresh: return NSLocalizedString("chat.task.data_refresh", value: "Data refresh", comment: "Core task kind")
        }
    }

    private func goalText(_ key: String, _ fallback: String) -> String {
        NSLocalizedString(key, tableName: "ConversationInspector", value: fallback, comment: "Goal control")
    }

    private func inspectorStatusRow(title: String, state: String, task: AppleInspectorTaskList.Item? = nil) -> some View {
        let normalized = state.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        let isCompleted = ["completed", "done", "succeeded", "satisfied", "verified"].contains(normalized)
        let style = statusStyle(for: normalized)
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: style.symbol).font(.body).foregroundStyle(style.tint).padding(.top, 1).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 5) {
                Text(title).font(.body).foregroundStyle(isCompleted ? .secondary : .primary)
                    .strikethrough(isCompleted && task?.assignment == nil)
                AppleTaskAssignmentLabel(detail: task?.assignmentDetail(locale: locale))
                if task?.assignment != nil, let step = task?.current_step, !step.isEmpty, step != title {
                    Text(verbatim: step).font(.subheadline).lineLimit(3)
                }
                status(state)
            }
        }
        .padding(.vertical, 2)
    }

    private func statusStyle(for normalized: String) -> (symbol: String, tint: Color) {
        switch normalized {
        case "completed", "done", "succeeded", "satisfied", "verified": return ("checkmark.circle.fill", DesignTokens.successColor)
        case "running", "in_progress", "active": return ("clock.arrow.circlepath", DesignTokens.actionColor)
        case "failed", "error", "cancelled", "canceled": return ("exclamationmark.circle.fill", DesignTokens.dangerColor)
        case "paused", "needs_user", "waiting": return ("pause.circle.fill", DesignTokens.warningColor)
        default: return ("circle", DesignTokens.secondaryContentColor)
        }
    }

    private func status(_ value: String) -> some View {
        let tint = statusStyle(for: value.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()).tint
        let key = "inspector.state." + value
        let localized = NSLocalizedString(key, tableName: "ConversationInspector", comment: "Canonical progress state")
        let label = localized == key ? String(localized: "inspector.state.unknown", table: "ConversationInspector") + " · " + value : localized
        return Text(label).font(.caption2.weight(.semibold)).foregroundStyle(tint)
            .padding(.horizontal, 8).padding(.vertical, 3).background(tint.opacity(0.12), in: Capsule())
    }
}

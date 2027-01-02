// SPDX-License-Identifier: AGPL-3.0-only
// Current Core facts only; work reports never imply verified completion.
import SwiftUI
import Observation

nonisolated struct MacInspectorRefreshState {
    private(set) var owner: String?
    private(set) var loaded = false
    private(set) var failed = false
    private(set) var controlsConfirmed = false

    mutating func begin(owner next: String?) -> Bool {
        let changed = owner != next
        if changed { owner = next; loaded = false; controlsConfirmed = false }
        failed = false
        return changed
    }

    mutating func finish(succeeded: Bool) {
        if succeeded { loaded = true }
        failed = !succeeded
        controlsConfirmed = succeeded
    }

    static func seeded(owner: String) -> MacInspectorRefreshState {
        var state = MacInspectorRefreshState()
        state.seedLoaded(owner: owner)
        return state
    }

    mutating func seedLoaded(owner next: String) {
        owner = next; loaded = true; failed = false; controlsConfirmed = false
    }
}

typealias MacInspectorProgressSnapshot = AppleInspectorGoalProjection

@MainActor @Observable
final class MacInspectorGoalDraft {
    var objective = ""
    var constraints = ""
    var wakeAt = Date().addingTimeInterval(3600)
    var isSubmitting = false
    var error: String?
}

@MainActor
final class MacInspectorGoalDraftStore {
    private var values: [String: MacInspectorGoalDraft] = [:]
    func draft(for owner: String) -> MacInspectorGoalDraft {
        if let value = values[owner] { return value }
        let value = MacInspectorGoalDraft()
        values[owner] = value
        return value
    }
}

enum MacInspectorProgressMode { case progress, goal, combined }

nonisolated struct MacInspectorDisplayEntry: Equatable, Sendable {
    let snapshot: MacInspectorProgressSnapshot?
    let todos: [MacInspectorProgressSnapshot.Todo]
    let tasks: [AppleInspectorTaskList.Item]

    init(owner: String, projection: AppleInspectorProgress) {
        snapshot = projection.goal_projection
        todos = projection.plan?.todos ?? []
        tasks = projection.task_projection?.items(for: owner) ?? []
    }
}

struct MacInspectorProgressView: View {
    @Bindable var model: MacWorkspaceModel
    var mode: MacInspectorProgressMode = .progress
    @State private var refresh: MacInspectorRefreshState
    @State private var snapshot: MacInspectorProgressSnapshot?
    @State private var todos: [MacInspectorProgressSnapshot.Todo]
    @State private var tasks: [MacInspectorProgressSnapshot.Tasks.Item]
    @State private var retry = 0
    @State private var localDrafts = MacInspectorGoalDraftStore()
    @State private var goalToCancel: AppleGoalControl?
    @State private var isGoalComposerExpanded = false
    @State private var isScheduleExpanded = false
    @State private var controlPending = false
    @State private var dispatch = MacDispatchModel()
    @State private var stoppingTaskID: String?
    @State private var taskFailure: TaskFailure?
    @Environment(\.macActivityApplicationClient) private var activityClient
    @Environment(\.scenePhase) private var scenePhase
    var draftStore: MacInspectorGoalDraftStore? = nil

    init(model: MacWorkspaceModel, mode: MacInspectorProgressMode = .progress, draftStore: MacInspectorGoalDraftStore? = nil) {
        self.model = model; self.mode = mode; self.draftStore = draftStore
        if let owner = model.selectedConversationID, let cached = model.inspectorDisplayCache[owner] {
            _refresh = State(initialValue: .seeded(owner: owner))
            _snapshot = State(initialValue: cached.snapshot)
            _todos = State(initialValue: cached.todos)
            _tasks = State(initialValue: cached.tasks)
        } else {
            _refresh = State(initialValue: MacInspectorRefreshState())
            _snapshot = State(initialValue: nil); _todos = State(initialValue: []); _tasks = State(initialValue: [])
        }
    }

    private var draft: MacInspectorGoalDraft { (draftStore ?? localDrafts).draft(for: model.selectedConversationID ?? "") }
    private var objective: String { get { draft.objective } nonmutating set { draft.objective = newValue } }
    private var constraints: String { get { draft.constraints } nonmutating set { draft.constraints = newValue } }
    private var controlBusy: Bool { draft.isSubmitting }
    private var controlError: String? { get { draft.error } nonmutating set { draft.error = newValue } }
    private var wakeAt: Date { get { draft.wakeAt } nonmutating set { draft.wakeAt = newValue } }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            if model.selectedConversationID == nil {
                Text(String(localized: "inspector.conversation_needed", table: "ConversationInspector"))
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else if refresh.owner != model.selectedConversationID || (!refresh.loaded && !refresh.failed) {
                ProgressView().accessibilityIdentifier("mac-inspector-progress-loading")
            } else {
                if refresh.failed {
                    Text("inspector.failed", tableName: "ConversationInspector").font(.callout).foregroundStyle(.secondary)
                    Button(String(localized: "Retry")) { retry += 1 }.buttonStyle(MacActionButtonStyle())
                }
                if refresh.loaded {
                    if mode != .progress, let goal = snapshot?.active {
                        goalCard(goal)
                    }
                    if mode != .goal, !dispatch.runs.isEmpty { delegatedWork }
                    if mode != .goal || snapshot?.active != nil {
                        MacInspectorProgressContent(
                            snapshot: mode == .progress ? nil : snapshot,
                            todos: mode == .goal ? [] : todos, tasks: mode == .goal ? [] : ownTasks,
                            showsEmptyState: dispatch.runs.isEmpty,
                            mainSessionTitle: model.selectedConversationDisplayTitle,
                            mainSessionRunning: model.inspectorSelectedConversationIsRunning,
                            stoppingTaskID: stoppingTaskID, taskFailure: taskFailure, onTaskAction: perform
                        ).equatable().id(refresh.owner)
                    }
                    if mode != .progress && snapshot?.active == nil {
                        if mode == .combined { Divider() }
                        goalControls.disabled(!refresh.controlsConfirmed)
                    }
                }
            }
        }
        .onChange(of: model.selectedConversationID) { _, _ in
            goalToCancel = nil
            isGoalComposerExpanded = false
            isScheduleExpanded = false
        }
        .onChange(of: snapshot?.control_token) { _, _ in
            goalToCancel = nil
            isScheduleExpanded = false
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: "\(model.selectedConversationID ?? ""):\(model.inspectorSelectedConversationIsRunning):\(model.selectedStoredMessageCount):\(controlBusy):\(scenePhase):\(retry)") {
            guard !controlBusy else { return }
            if scenePhase == .background && refresh.controlsConfirmed && refresh.owner == model.selectedConversationID { return }
            await pollProgress()
        }
        .task(id: model.selectedConversationID) { await loadDispatch() }
        .onCoreChange([.activity]) { Task { await loadDispatch() } }
        .onCoreChange([.activity, .goals, .conversationState]) { retry += 1 }
        .sheet(item: $dispatch.diff) { diff in
            MacDispatchDiffDetail(diff: diff) { dispatch.diff = nil }.frame(minWidth: 640, idealWidth: 860, minHeight: 420, idealHeight: 620)
        }
    }

    /// Work handed to other agents has its own list with the next steps. A chat on another computer has only the rows below.
    private var ownTasks: [MacInspectorProgressSnapshot.Tasks.Item] {
        dispatch.runs.isEmpty ? tasks : tasks.filter { $0.view == nil }
    }

    nonisolated struct TaskFailure: Equatable { let id, text: String }

    private func perform(_ action: AppleCoreAction, _ task: MacInspectorProgressSnapshot.Tasks.Item) {
        guard let owner = model.selectedConversationID else { return }
        if let child = action.conversation_id {
            MacMainChatNavigationHandoff.openTaskConversation(.init(id: task.id, conversationID: child, parentID: owner, title: task.title ?? ""))
            return
        }
        guard action.id == "cancel", stoppingTaskID == nil else { return }
        (stoppingTaskID, taskFailure) = (task.id, nil)
        Task { @MainActor in
            do { try await model.stopTask(task.id, conversationID: owner) }
            catch { taskFailure = .init(id: task.id, text: error.localizedDescription) }
            stoppingTaskID = nil
            retry += 1
        }
    }

    private func loadDispatch() async {
        guard let owner = model.selectedConversationID else { return }
        await dispatch.load(.conversation(owner), client: activityClient)
    }

    private var delegatedWork: some View {
        let shape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        return VStack(alignment: .leading, spacing: 8) {
            Text(dispatchText("title")).font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .medium))
                .foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            MacDispatchPanel(model: dispatch, client: activityClient, scrolls: false) { retry += 1 }
                .background(MacDesignColor.panel, in: shape)
                .overlay(shape.strokeBorder(MacDesignColor.glassRim))
        }
        .accessibilityIdentifier("mac-inspector-dispatch")
    }

    private func pollProgress() async {
        let requestedOwner = model.selectedConversationID
        if refresh.begin(owner: requestedOwner) {
            if let requestedOwner, let cached = model.inspectorDisplayCache[requestedOwner] {
                snapshot = cached.snapshot; todos = cached.todos; tasks = cached.tasks; refresh.seedLoaded(owner: requestedOwner)
            } else { snapshot = nil; todos = []; tasks = [] }
            controlPending = false
        }
        guard let requestedOwner else { refresh.finish(succeeded: true); return }
        repeat {
            do {
                let (entry, pending, reconciled) = try await model.inspectorProgress(conversationID: requestedOwner)
                guard !Task.isCancelled, model.selectedConversationID == requestedOwner else { return }
                if reconciled { controlError = nil }
                controlPending = pending != nil
                if let pending, pending.control.action == .start, objective.isEmpty {
                    objective = pending.control.objective ?? ""
                    constraints = pending.control.constraints?.joined(separator: "\n") ?? ""
                }
                guard !Task.isCancelled, model.selectedConversationID == requestedOwner else { return }
                if snapshot != entry.snapshot { snapshot = entry.snapshot }
                if todos != entry.todos { todos = entry.todos }
                if tasks != entry.tasks { tasks = entry.tasks }
                model.inspectorDisplayCache[requestedOwner] = entry
                refresh.finish(succeeded: true)
            } catch {
                guard !Task.isCancelled, model.selectedConversationID == requestedOwner else { return }
                refresh.finish(succeeded: false); return
            }
            guard scenePhase != .background else { return }
            let activeGoal = ["pending", "running"].contains(snapshot?.active?.status ?? "")
            let active = model.inspectorSelectedConversationIsRunning || activeGoal || controlPending
            let pollSeconds = tasks.contains(where: \.isActive) ? 2 : (active ? 3 : 15)
            do { try await Task.sleep(for: .seconds(pollSeconds)) } catch { return }
        } while !Task.isCancelled && model.selectedConversationID == requestedOwner
    }

    private func goalCard(_ goal: MacInspectorProgressSnapshot.Goal) -> some View {
        let shape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        return VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .firstTextBaseline) {
                Label(String(localized: "inspector.section.goal", table: "ConversationInspector"), systemImage: "target")
                    .font(.subheadline.weight(.medium)).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 6)
                MacProgressStatus(value: goal.status)
            }
            Text(goal.objective).font(.system(size: 13.5, weight: .semibold))
                .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            if let wakeMs = goal.next_wake_at_epoch_ms, wakeMs > 0 {
                let wake = Date(timeIntervalSince1970: TimeInterval(wakeMs) / 1_000)
                Label(String(format: String(localized: "Scheduled resume: %@"), wake.formatted(date: .abbreviated, time: .shortened)), systemImage: "clock")
                    .font(.callout).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            }
            goalControls.disabled(!refresh.controlsConfirmed)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(MacDesignColor.panel, in: shape)
        .overlay(shape.strokeBorder(MacDesignColor.glassRim))
        .accessibilityIdentifier("mac-goal-card")
    }

    @ViewBuilder private var goalControls: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let error = controlError { MacInlineNotice(message: error, kind: .failure, dismiss: { controlError = nil }) }
            if let workspaceError = model.goalControlError, workspaceError != controlError {
                MacInlineNotice(message: workspaceError, kind: .failure, dismiss: { model.goalControlError = nil })
            }
            if controlPending {
                Text("Goal action awaiting confirmation").font(.callout).foregroundStyle(.primary)
                HStack(spacing: 8) {
                    Button("Retry saved action") { submit(nil) }
                        .buttonStyle(MacActionButtonStyle()).disabled(controlBusy).accessibilityIdentifier("mac-goal-retry")
                    Button("Discard", role: .destructive) { discardPending() }
                        .buttonStyle(MacActionButtonStyle()).disabled(controlBusy).accessibilityIdentifier("mac-goal-discard")
                }
            } else if snapshot?.hasControls == true, let goal = snapshot?.active, let token = snapshot?.control_token {
                HStack(spacing: 8) {
                    if snapshot?.can_pause == true {
                        Button("Pause") { submit(.init(action: .pause, expectedGoalId: goal.id, expectedControlToken: token)) }
                            .buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac-goal-pause")
                    }
                    if snapshot?.can_resume == true {
                        Button("Resume") { submit(.init(action: .resume, expectedGoalId: goal.id, expectedControlToken: token)) }
                            .buttonStyle(.nolaProminent).accessibilityIdentifier("mac-goal-resume")
                    }
                    if snapshot?.can_cancel == true {
                        Button("Cancel", role: .destructive) { goalToCancel = .init(action: .cancel, expectedGoalId: goal.id, expectedControlToken: token) }
                            .buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac-goal-cancel")
                    }
                }.disabled(controlBusy)
                if snapshot?.can_cancel == true {
                    DisclosureGroup(isExpanded: $isScheduleExpanded) {
                        VStack(alignment: .leading, spacing: 8) {
                            DatePicker("Resume at", selection: Binding(get: { wakeAt }, set: { wakeAt = $0 }), in: Date()...)
                                .labelsHidden().accessibilityIdentifier("mac-goal-schedule-time")
                            Button("Schedule resume") {
                                submit(.init(action: .schedule, expectedGoalId: goal.id, expectedControlToken: token, wakeAtEpochMs: Int64(wakeAt.timeIntervalSince1970 * 1000)))
                            }.buttonStyle(MacActionButtonStyle()).disabled(wakeAt <= Date())
                                .accessibilityIdentifier("mac-goal-schedule")
                        }.padding(.top, 6)
                    } label: {
                        Label(String(localized: "goal.feedback.schedule", table: "ConversationInspector"), systemImage: "calendar")
                            .font(.callout.weight(.medium))
                    }
                    .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-goal-schedule-toggle"))
                    .disabled(controlBusy)
                    .onChange(of: isScheduleExpanded) { _, expanded in
                        if expanded, wakeAt <= Date() { wakeAt = Date().addingTimeInterval(3600) }
                    }
                }
            } else if snapshot?.canStart ?? true {
                if mode == .goal {
                    newGoalComposerContent
                } else {
                    DisclosureGroup(isExpanded: Binding(get: { isGoalComposerExpanded || !objective.isEmpty }, set: { isGoalComposerExpanded = $0 })) {
                        newGoalComposerContent.padding(.top, 8)
                    } label: {
                        Label(String(localized: "New Goal", table: "ConversationInspector"), systemImage: "target").font(.system(size: 13, weight: .medium))
                    }.disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-goal-new-toggle"))
                }
            } else {
                Text("Goal controls are unavailable. Refresh to confirm the current goal state.", tableName: "ConversationInspector")
                    .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                Button(String(localized: "Refresh")) { retry += 1 }.buttonStyle(MacPressFeedbackButtonStyle())
            }
        }
        .confirmationDialog(String(localized: "goal.cancel_title", table: "ConversationInspector"),
                            isPresented: Binding(get: { goalToCancel != nil }, set: { if !$0 { goalToCancel = nil } })) {
            Button(String(localized: "Cancel"), role: .destructive) {
                guard let observed = goalToCancel else { return }
                goalToCancel = nil; submit(observed)
            }
            Button(String(localized: "Close"), role: .cancel) { goalToCancel = nil }
        } message: { Text(String(localized: "goal.cancel_explanation", table: "ConversationInspector")) }
    }

    @ViewBuilder private var newGoalComposerContent: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(String(localized: "goal.guidance", table: "ConversationInspector"))
                .font(.callout).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            MacInspectorDocumentEditor(text: Binding(get: { objective }, set: { objective = $0 }), placeholder: String(localized: "goal.example", table: "ConversationInspector"), minHeight: 88)
                .accessibilityLabel(String(localized: "Goal")).accessibilityIdentifier("mac-goal-objective")
            DisclosureGroup {
                MacInspectorDocumentEditor(text: Binding(get: { constraints }, set: { constraints = $0 }), placeholder: String(localized: "goal.constraints"), minHeight: 64)
                    .accessibilityLabel(String(localized: "goal.constraints"))
            } label: {
                Label(String(localized: "goal.optional_constraints", table: "ConversationInspector"), systemImage: "slider.horizontal.3").font(.system(size: 13, weight: .medium))
            }.disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "mac-goal-optional-constraints"))
            Button("goal.start") {
                submit(.init(action: .start, objective: objective, constraints: constraints.split(separator: "\n").map(String.init)))
            }
            .buttonStyle(.nolaProminent)
            .disabled(controlBusy || model.selectedConversationID == nil || objective.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            .accessibilityIdentifier("mac-goal-start")
        }
    }

    private func performGoalAction(_ operation: @escaping (String, MacInspectorGoalDraft) async throws -> Bool) {
        guard let owner = model.selectedConversationID, refresh.owner == owner, refresh.controlsConfirmed else { return }
        let submittedDraft = draft
        guard !submittedDraft.isSubmitting else { return }
        submittedDraft.isSubmitting = true; submittedDraft.error = nil
        Task { @MainActor in
            defer {
                submittedDraft.isSubmitting = false
                if model.selectedConversationID == owner { retry += 1 }
            }
            do {
                let pending = try await operation(owner, submittedDraft)
                guard model.selectedConversationID == owner else { return }
                controlPending = pending
                if !pending { isScheduleExpanded = false }
            } catch { submittedDraft.error = error.localizedDescription }
        }
    }

    private func submit(_ control: AppleGoalControl?) {
        performGoalAction { owner, submittedDraft in
            let applied = try await model.controlGoal(conversationID: owner, control: control)
            if applied, control?.action == .start { submittedDraft.objective = ""; submittedDraft.constraints = "" }
            return !applied
        }
    }

    private func discardPending() {
        performGoalAction { owner, _ in
            try await model.discardPendingGoalControl(conversationID: owner)
            return false
        }
    }
}

struct MacInspectorProgressContent: View, Equatable {
    let snapshot: MacInspectorProgressSnapshot?
    let todos: [MacInspectorProgressSnapshot.Todo]
    let tasks: [MacInspectorProgressSnapshot.Tasks.Item]
    var showsEmptyState = true
    var mainSessionTitle: String = "Nola"
    var mainSessionRunning: Bool = false
    var stoppingTaskID: String? = nil
    var taskFailure: MacInspectorProgressView.TaskFailure? = nil
    var onTaskAction: (AppleCoreAction, MacInspectorProgressSnapshot.Tasks.Item) -> Void = { _, _ in }

    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.locale) private var locale
    @State private var expandedTaskIDs: Set<String> = []
    @State private var selectedFocusTaskID: String?

    private struct DelegationTreeNode: Identifiable {
        let task: MacInspectorProgressSnapshot.Tasks.Item
        let depth: Int
        var id: String { task.id }
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.snapshot == rhs.snapshot && lhs.todos == rhs.todos && lhs.tasks == rhs.tasks
            && lhs.showsEmptyState == rhs.showsEmptyState
            && lhs.stoppingTaskID == rhs.stoppingTaskID && lhs.taskFailure == rhs.taskFailure
            && lhs.mainSessionTitle == rhs.mainSessionTitle && lhs.mainSessionRunning == rhs.mainSessionRunning
    }

    private var focusedTask: MacInspectorProgressSnapshot.Tasks.Item? {
        selectedFocusTaskID.flatMap { id in tasks.first(where: { $0.id == id }) } ?? tasks.first(where: \.isActive)
    }
    private var activeTodo: MacInspectorProgressSnapshot.Todo? {
        todos.first(where: { $0.status == "in_progress" || $0.status == "running" }) ?? todos.first(where: { $0.status == "pending" })
    }
    private var completedTodoCount: Int { todos.filter { $0.status == "completed" || $0.status == "done" }.count }

    private var delegationNodes: [DelegationTreeNode] {
        let ids = Set(tasks.map(\.id))
        var roots: [DelegationTreeNode] = []
        var children: [String: [MacInspectorProgressSnapshot.Tasks.Item]] = [:]
        for task in tasks {
            if let parent = task.lineage?.parent_task_id, !parent.isEmpty, ids.contains(parent) {
                children[parent, default: []].append(task)
            } else {
                roots.append(.init(task: task, depth: 0))
            }
        }
        var result: [DelegationTreeNode] = []
        var visited = Set<String>()
        var stack = Array(roots.reversed())
        func drainStack() {
            while let node = stack.popLast() {
                guard visited.insert(node.id).inserted else { continue }
                result.append(node)
                if let nested = children[node.id] {
                    for task in nested.reversed() {
                        stack.append(.init(task: task, depth: min(node.depth + 1, 4)))
                    }
                }
            }
        }
        drainStack()
        // A cycle in recovered lineage must not hide real tasks.
        for task in tasks where !visited.contains(task.id) {
            stack.append(.init(task: task, depth: 0))
            drainStack()
        }
        return result
    }

    private var focusSummary: (eyebrow: String, title: String, subtitle: String?, state: String, badge: String?)? {
        if let focused = focusedTask {
            let expertLabel = focused.displayedExpertName?.trimmingCharacters(in: .whitespacesAndNewlines)
            let headline = taskDisplayTitle(focused)
            let step = focused.waiting_for_coordinator == true ? AppleWorkerText(locale)("coordinatorHint")
                : focused.current_step?.trimmingCharacters(in: .whitespacesAndNewlines)
            return (String(localized: "Focus · Subagent"), headline, (step != nil && step != headline) ? step : nil,
                    focused.state, expertLabel.flatMap { $0.isEmpty ? nil : "@\($0)" })
        }
        if let todo = activeTodo {
            return (String(localized: "Focus · Plan Step"), todo.content, nil,
                    todo.status, todos.isEmpty ? nil : "\(completedTodoCount)/\(todos.count)")
        }
        if mainSessionRunning, snapshot?.active == nil {
            return (String(localized: "Focus · Main Session"), mainSessionTitle.isEmpty ? "Nola" : mainSessionTitle,
                    String(localized: "Main assistant is handling the current request…"), "running", nil)
        }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let focus = focusSummary { focusSpotlightCard(focus) }
            if !tasks.isEmpty || mainSessionRunning { delegationTopologySection }
            if !todos.isEmpty {
                section("inspector.section.plan") {
                    panelCard {
                        VStack(alignment: .leading, spacing: 8) {
                            ForEach(todos) { row($0.content, state: $0.status) }
                        }
                    }
                }
            }
            if let goal = snapshot?.active {
                if !goal.constraintsOutsideRequirements.isEmpty {
                    section("inspector.section.constraints") {
                        ForEach(Array(goal.constraintsOutsideRequirements.enumerated()), id: \.offset) { _, constraint in
                            Text(constraint).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
                if !goal.requirements.isEmpty {
                    section("inspector.section.requirements") {
                        ForEach(goal.requirements.values.sorted { $0.id < $1.id }) { row($0.description, state: $0.status) }
                    }
                }
                if !goal.work.current.isEmpty {
                    section("inspector.section.work") {
                        ForEach(goal.work.current) { row($0.content, state: $0.progress) }
                    }
                }
            }
            if showsEmptyState && snapshot?.active == nil && todos.isEmpty && tasks.isEmpty && !mainSessionRunning {
                MacInspectorEmptyState(symbol: "checklist", message: String(localized: "inspector.no_plan", table: "ConversationInspector"))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func panelCard<Content: View>(padding: CGFloat = 14, @ViewBuilder content: () -> Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        return content()
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.panel, in: shape)
            .overlay(shape.strokeBorder(MacDesignColor.glassRim))
    }

    private func focusSpotlightCard(_ focus: (eyebrow: String, title: String, subtitle: String?, state: String, badge: String?)) -> some View {
        let isLive = ["running", "in_progress", "executing", "queued", "waiting"].contains(focus.state.lowercased())
        return panelCard {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 6) {
                    Circle().fill(isLive ? MacDesignColor.brand : Color.secondary.opacity(0.5)).frame(width: 7, height: 7)
                    Text(focus.eyebrow).font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.secondary).textCase(.uppercase)
                    Spacer(minLength: 4)
                    if let badge = focus.badge {
                        Text(badge).font(.system(size: 10.5, weight: .semibold)).foregroundStyle(.primary)
                            .padding(.horizontal, 7).padding(.vertical, 2)
                            .background(MacDesignColor.chrome, in: Capsule())
                            .overlay(Capsule().stroke(MacDesignColor.controlOutline, lineWidth: 0.75))
                    }
                }
                Text(focus.title).font(.system(size: 13.5, weight: .semibold)).foregroundStyle(.primary).lineLimit(3).fixedSize(horizontal: false, vertical: true)
                AppleTaskAssignmentLabel(detail: focusedTask?.assignmentDetail(locale: locale))
                if let sub = focus.subtitle, !sub.isEmpty {
                    Text(sub).font(.caption).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
                if !todos.isEmpty {
                    let ratio = Double(completedTodoCount) / Double(max(1, todos.count))
                    VStack(alignment: .leading, spacing: 4) {
                        GeometryReader { geo in
                            ZStack(alignment: .leading) {
                                Capsule().fill(Color.primary.opacity(0.08))
                                Capsule().fill(MacDesignColor.primaryAction).frame(width: geo.size.width * ratio)
                            }
                        }.frame(height: 4)
                        HStack {
                            focusStatus(focus.state)
                            Spacer()
                            Text("\(completedTodoCount) / \(todos.count)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                } else { focusStatus(focus.state) }
            }
        }
        .accessibilityIdentifier("mac-inspector-focus-card")
    }

    private var delegationTopologySection: some View {
        let runningCount = tasks.filter(\.isActive).count
        return VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text(String(localized: "Session & Delegations"))
                    .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .medium))
                    .foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
                Spacer()
                if !tasks.isEmpty {
                    Text(runningCount > 0
                         ? String(format: String(localized: "%lld running · %lld total"), runningCount, tasks.count)
                         : String(format: String(localized: "%lld subtasks"), tasks.count))
                        .font(.caption2).foregroundStyle(.secondary)
                }
            }
            // One card: the main conversation first, then a row for each task it handed out.
            panelCard(padding: 4) {
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 10) {
                        Text(verbatim: "n").font(.system(size: 12, weight: .semibold, design: .rounded))
                            .foregroundStyle(MacDesignColor.onPrimaryAction).frame(width: 26, height: 26)
                            .background(MacDesignColor.primaryAction, in: Circle())
                        VStack(alignment: .leading, spacing: 2) {
                            HStack(spacing: 6) {
                                Text(String(localized: "Main Session")).font(.system(size: 12.5, weight: .semibold))
                                Text(runningCount > 0 ? String(localized: "Coordinating") : (mainSessionRunning ? String(localized: "Running") : String(localized: "Standby")))
                                    .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                    .padding(.horizontal, 6).padding(.vertical, 1.5).background(MacDesignColor.subtleFill, in: Capsule())
                            }
                            Text(mainSessionTitle.isEmpty ? "Nola" : mainSessionTitle).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                        }
                        Spacer(minLength: 0)
                    }
                    .padding(10)
                    ForEach(delegationNodes) { node in
                        VStack(alignment: .leading, spacing: 2) {
                            Divider().overlay(MacDesignColor.hairline)
                            delegatedSubagentNode(node.task)
                        }
                        .padding(.leading, CGFloat(node.depth) * 10)
                    }
                }
            }
        }
        .accessibilityIdentifier("mac-inspector-delegation-tree")
    }

    private func delegatedSubagentNode(_ task: MacInspectorProgressSnapshot.Tasks.Item) -> some View {
        let isExpanded = expandedTaskIDs.contains(task.id), isFocused = focusedTask?.id == task.id
        let title = taskDisplayTitle(task)
        return VStack(alignment: .leading, spacing: 7) {
            Button {
                selectedFocusTaskID = task.id
                if isExpanded { expandedTaskIDs.remove(task.id) } else { expandedTaskIDs.insert(task.id) }
            } label: {
                taskFacts(task, title: title, isExpanded: isExpanded)
                    .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("mac-inspector-subagent-" + task.id)
            if let actions = task.actions, !actions.isEmpty {
                HStack(spacing: 6) {
                    ForEach(actions) { action in
                        Button(action.label) { onTaskAction(action, task) }.buttonStyle(MacActionButtonStyle())
                            .disabled(action.conversation_id == nil && stoppingTaskID != nil)
                            .accessibilityIdentifier("mac-inspector-task-\(action.id)")
                    }
                    if stoppingTaskID == task.id { ProgressView().controlSize(.mini) }
                }
                .controlSize(.small).font(.system(size: 11))
            }
            if let taskFailure, taskFailure.id == task.id {
                Text(taskFailure.text).font(.caption).foregroundStyle(MacDesignColor.danger).textSelection(.enabled)
            }
        }
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(isFocused ? MacDesignColor.selected : .clear, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel, style: .continuous))
    }

    private func taskFacts(_ task: MacInspectorProgressSnapshot.Tasks.Item, title: String, isExpanded: Bool) -> some View {
        let expertName = task.displayedExpertName?.trimmingCharacters(in: .whitespacesAndNewlines)
        let stepText = (task.view?.notice?.text ?? task.current_step)?.trimmingCharacters(in: .whitespacesAndNewlines)
        let primaryInk = colorScheme == .dark ? Color.white : Color.primary
        let secondaryInk = colorScheme == .dark ? Color.white.opacity(0.70) : Color.secondary
        let badgeInk = colorScheme == .dark ? Color.white.opacity(0.80) : Color.secondary
        return VStack(alignment: .leading, spacing: 5) {
            HStack(alignment: .center, spacing: 6) {
                Image(systemName: Self.symbol(task.state)).font(.system(size: 11.5, weight: .semibold))
                    .foregroundStyle(task.isActive ? MacDesignColor.brand : secondaryInk)
                Text(title).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(primaryInk).lineLimit(isExpanded ? 4 : 1)
                Spacer(minLength: 4)
                taskStatus(task)
            }
            AppleTaskAssignmentLabel(detail: task.assignmentDetail(locale: locale))
            let showsExpertBadge = expertName.map { !$0.isEmpty && $0 != title } ?? false
            let routingPill = task.routingPillText
            if showsExpertBadge, let expertName, let routingPill {
                ViewThatFits(in: .horizontal) {
                    HStack(spacing: 6) {
                        subagentMetadataPill("@\(expertName)", ink: badgeInk).fixedSize(horizontal: true, vertical: false)
                        subagentMetadataPill(routingPill, ink: badgeInk).fixedSize(horizontal: true, vertical: false)
                            .accessibilityIdentifier("mac-inspector-subagent-routing-" + task.id)
                    }
                    VStack(alignment: .leading, spacing: 4) {
                        subagentMetadataPill("@\(expertName)", ink: badgeInk)
                        subagentMetadataPill(routingPill, ink: badgeInk).accessibilityIdentifier("mac-inspector-subagent-routing-" + task.id)
                    }
                }
            } else if showsExpertBadge, let expertName {
                subagentMetadataPill("@\(expertName)", ink: badgeInk)
            } else if let routingPill {
                subagentMetadataPill(routingPill, ink: badgeInk).accessibilityIdentifier("mac-inspector-subagent-routing-" + task.id)
            }
            if let stepText, !stepText.isEmpty, stepText != title {
                Text(stepText).font(.caption).foregroundStyle(secondaryInk).lineLimit(isExpanded ? 8 : 2).fixedSize(horizontal: false, vertical: true)
            }
            if task.isActive, let rawProgress = task.progress {
                ProgressView(value: min(max(rawProgress, 0.0), 1.0)).progressViewStyle(.linear).controlSize(.small).tint(MacDesignColor.brand)
            }
        }
    }

    private func subagentMetadataPill(_ text: String, ink: Color) -> some View {
        Text(text).font(.caption2.weight(.medium)).foregroundStyle(ink).lineLimit(1).truncationMode(.middle)
            .padding(.horizontal, 6).padding(.vertical, 1.5)
            .background(MacDesignColor.surfaceRaised, in: Capsule())
            .overlay(Capsule().strokeBorder(MacDesignColor.hairline, lineWidth: 0.5))
    }

    private func taskDisplayTitle(_ task: MacInspectorProgressSnapshot.Tasks.Item) -> String {
        if let title = task.displayTitle(locale: locale)?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { return title }
        if let expert = task.displayedExpertName?.trimmingCharacters(in: .whitespacesAndNewlines), !expert.isEmpty { return expert }
        return Self.taskStepTitle(task)
    }

    private func heading(_ key: String) -> some View {
        Text(NSLocalizedString(key, tableName: "ConversationInspector", comment: "Progress section"))
            .font(.system(size: MacDesignTokens.Typography.inspectorDetail, weight: .medium))
            .foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
    }

    private func section<Content: View>(_ key: String, @ViewBuilder content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: 6) { heading(key); content() }
    }

    private func row(_ text: String, state: String?) -> some View {
        let active = state == "in_progress" || state == "running"
        return HStack(alignment: .top, spacing: 10) {
            Image(systemName: Self.symbol(state)).foregroundStyle(active ? MacDesignColor.brand : Color.secondary)
                .frame(width: 16).padding(.top, 2).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(text).font(.system(size: 13)).textSelection(.enabled).fontWeight(active ? .medium : .regular).fixedSize(horizontal: false, vertical: true)
                if let state { status(state) }
            }
        }
    }

    private static func taskStepTitle(_ task: MacInspectorProgressSnapshot.Tasks.Item) -> String {
        if let step = task.current_step?.trimmingCharacters(in: .whitespacesAndNewlines), !step.isEmpty { return step }
        let id = task.id.trimmingCharacters(in: .whitespacesAndNewlines)
        if !id.isEmpty && UUID(uuidString: id) == nil { return id }
        return NSLocalizedString("inspector.section.execution", tableName: "ConversationInspector", comment: "Execution fallback title")
    }

    static func symbol(_ state: String?) -> String {
        switch state {
        case "completed", "verified", "done": "checkmark.circle"
        case "in_progress", "running": "circle.inset.filled"
        case "blocked", "failed": "exclamationmark.circle"
        case "cancelled": "minus.circle"
        default: "circle"
        }
    }

    @ViewBuilder private func focusStatus(_ value: String) -> some View {
        if let task = focusedTask { taskStatus(task) } else { status(value) }
    }

    /// Core names the state of a task, here and in every other app.
    private func taskStatus(_ task: MacInspectorProgressSnapshot.Tasks.Item) -> some View {
        Text(verbatim: task.view?.status ?? task.status_text ?? task.state)
            .font(.caption.weight(.medium)).foregroundStyle(dispatchTone(task.view?.tone ?? task.tone ?? ""))
    }

    private func status(_ value: String) -> some View { MacProgressStatus(value: value) }
}

private struct MacProgressStatus: View {
    let value: String
    @Environment(\.colorScheme) private var colorScheme

    var body: some View {
        let key = "inspector.state." + value
        let localized = NSLocalizedString(key, tableName: "ConversationInspector", comment: "Canonical progress state")
        return Text(localized == key ? String(localized: "inspector.state.unknown", table: "ConversationInspector") : localized)
            .font(.caption).foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.68) : Color.secondary)
    }
}

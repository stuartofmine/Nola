// SPDX-License-Identifier: Apache-2.0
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

nonisolated struct MacInspectorProgressSnapshot: Decodable, Equatable, Sendable {
    struct Todo: Decodable, Equatable, Identifiable, Sendable { let id, content, status: String }
    struct Tasks: Decodable, Equatable, Sendable {
        struct Lineage: Decodable, Equatable, Sendable { let parent_task_id, child_session_id: String? }
        struct Item: Decodable, Equatable, Identifiable, Sendable {
            let id, owner_session_id, state: String
            let current_step, kind, title, expert_id, expert_name, execution_backend, resolved_model, reasoning_effort: String?
            let progress: Double?
            let lineage: Lineage?

            init(
                id: String, owner_session_id: String, state: String, current_step: String?,
                kind: String? = nil, title: String? = nil, expert_id: String? = nil, expert_name: String? = nil,
                execution_backend: String? = nil, resolved_model: String? = nil, reasoning_effort: String? = nil,
                progress: Double? = nil, lineage: Lineage? = nil
            ) {
                self.id = id; self.owner_session_id = owner_session_id; self.state = state; self.current_step = current_step
                self.kind = kind; self.title = title; self.expert_id = expert_id; self.expert_name = expert_name
                self.execution_backend = execution_backend; self.resolved_model = resolved_model
                self.reasoning_effort = reasoning_effort; self.progress = progress; self.lineage = lineage
            }

            var isActive: Bool { ["running", "in_progress", "executing", "queued", "waiting", "pending"].contains(state.lowercased()) }
            var routingPillText: String? { appleTaskRoutingPillText(executionBackend: execution_backend, resolvedModel: resolved_model) }
        }
        let order: [String]
        let tasks: [String: Item]
    }
    struct Requirement: Decodable, Equatable, Identifiable, Sendable { let id, description, status: String }
    struct Work: Decodable, Equatable, Sendable {
        struct Entry: Decodable, Equatable, Identifiable, Sendable { let id, content: String; let progress, supersedes: String? }
        let entries: [Entry]
        var current: [Entry] {
            let replaced = Set(entries.compactMap(\.supersedes))
            return entries.filter { !replaced.contains($0.id) }
        }
    }
    struct Goal: Decodable, Equatable, Sendable {
        let id, objective, status: String
        let constraints: [String]?
        let next_wake_at_epoch_ms: Int64?
        let requirements: [String: Requirement]
        let work: Work
        var constraintsOutsideRequirements: [String] {
            let descriptions = Set(requirements.values.map(\.description))
            return (constraints ?? []).filter { !descriptions.contains($0) }
        }
    }
    let active: Goal?
    let can_submit: Bool?
    let can_pause, can_resume, can_cancel: Bool
    let control_token: String?
    let applied_operations: [String: AppleGoalOperation]?
}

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

nonisolated enum MacInspectorGoalControlPolicy {
    static func canStart(_ snapshot: MacInspectorProgressSnapshot?) -> Bool {
        guard snapshot?.can_submit != false else { return false }
        guard let active = snapshot?.active else { return true }
        return ["completed", "cancelled"].contains(active.status)
    }

    static func canControl(_ snapshot: MacInspectorProgressSnapshot?) -> Bool {
        guard let active = snapshot?.active, !["completed", "cancelled"].contains(active.status),
              let token = snapshot?.control_token, !token.isEmpty else { return false }
        return true
    }
}

enum MacInspectorProgressMode { case progress, goal, combined }

@MainActor
private enum MacInspectorProgressCache {
    struct Entry {
        let snapshot: MacInspectorProgressSnapshot?
        let todos: [MacInspectorProgressSnapshot.Todo]
        let tasks: [MacInspectorProgressSnapshot.Tasks.Item]
    }
    static var byConversationID: [String: Entry] = [:]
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
    @State private var controlPending = false
    var draftStore: MacInspectorGoalDraftStore? = nil

    init(model: MacWorkspaceModel, mode: MacInspectorProgressMode = .progress, draftStore: MacInspectorGoalDraftStore? = nil) {
        self.model = model; self.mode = mode; self.draftStore = draftStore
        if let owner = model.selectedConversationID, let cached = MacInspectorProgressCache.byConversationID[owner] {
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
                if mode == .goal {
                    goalControls.disabled(!refresh.controlsConfirmed || refresh.owner != model.selectedConversationID)
                }
                if mode != .goal || snapshot?.active != nil {
                    MacInspectorProgressContent(
                        snapshot: mode == .progress ? nil : snapshot,
                        todos: mode == .goal ? [] : todos, tasks: mode == .goal ? [] : tasks,
                        mainSessionTitle: model.selectedConversationDisplayTitle,
                        mainSessionRunning: model.inspectorSelectedConversationIsRunning
                    ).equatable()
                }
                if mode == .combined {
                    Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 1)
                    goalControls.disabled(!refresh.controlsConfirmed || refresh.owner != model.selectedConversationID)
                }
            }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .task(id: "\(model.selectedConversationID ?? ""):\(model.inspectorSelectedConversationIsRunning):\(model.selectedStoredMessageCount):\(retry)") {
            await pollProgress()
        }
    }

    private func pollProgress() async {
        let requestedOwner = model.selectedConversationID
        if refresh.begin(owner: requestedOwner) {
            if let requestedOwner, let cached = MacInspectorProgressCache.byConversationID[requestedOwner] {
                snapshot = cached.snapshot; todos = cached.todos; tasks = cached.tasks; refresh.seedLoaded(owner: requestedOwner)
            } else { snapshot = nil; todos = []; tasks = [] }
            controlPending = false
        }
        guard let requestedOwner else { refresh.finish(succeeded: true); return }
        repeat {
            do {
                let projection = try await model.inspectorSessionProjection(owner: requestedOwner)
                let plan = try await model.inspectorConversationPlan(owner: requestedOwner)
                guard projection.map({ $0.conversationID == requestedOwner }) ?? true,
                      plan.map({ $0.conversationID == requestedOwner }) ?? true else { throw MacApplicationPortError.invalidResponse }
                let decodedTodos = try plan.map { try AppleJSONCodec.decoder.decode([MacInspectorProgressSnapshot.Todo].self, from: AppleJSONCodec.encoder.encode($0.todos)) } ?? []
                let taskProjection = try projection.map { try AppleJSONCodec.decoder.decode(MacInspectorProgressSnapshot.Tasks.self, from: $0.taskProjection) }
                let previousPending = try await model.pendingGoalControl(conversationID: requestedOwner)
                let decoded = try await model.inspectorGoalSnapshot(conversationID: requestedOwner)
                let pending = try await model.pendingGoalControl(conversationID: requestedOwner)
                guard !Task.isCancelled, model.selectedConversationID == requestedOwner else { return }
                if let previousPending, pending == nil, decoded?.applied_operations?[previousPending.control.operationId]?.rejection == nil { controlError = nil }
                controlPending = pending != nil
                if let pending, pending.control.action == .start, objective.isEmpty {
                    objective = pending.control.objective ?? ""
                    constraints = pending.control.constraints?.joined(separator: "\n") ?? ""
                }
                guard !Task.isCancelled, model.selectedConversationID == requestedOwner else { return }
                let decodedTasks = taskProjection.map { value in
                    value.order.compactMap { value.tasks[$0] }.filter {
                        $0.owner_session_id == requestedOwner || $0.owner_session_id.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || $0.kind?.lowercased() == "agent"
                    }
                } ?? []
                if snapshot != decoded { snapshot = decoded }
                if todos != decodedTodos { todos = decodedTodos }
                if tasks != decodedTasks { tasks = decodedTasks }
                MacInspectorProgressCache.byConversationID[requestedOwner] = .init(snapshot: decoded, todos: decodedTodos, tasks: decodedTasks)
                refresh.finish(succeeded: true)
            } catch {
                guard !Task.isCancelled, model.selectedConversationID == requestedOwner else { return }
                refresh.finish(succeeded: false); return
            }
            let pollSeconds = tasks.contains(where: \.isActive) ? 2 : (model.inspectorSelectedConversationIsRunning ? 3 : 15)
            do { try await Task.sleep(for: .seconds(pollSeconds)) } catch { return }
        } while !Task.isCancelled && model.selectedConversationID == requestedOwner
    }

    @ViewBuilder private var goalControls: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let error = controlError { MacInlineNotice(message: error, kind: .failure, dismiss: { controlError = nil }) }
            if let workspaceError = model.goalControlError, workspaceError != controlError {
                MacInlineNotice(message: workspaceError, kind: .failure, dismiss: { model.goalControlError = nil })
            }
            if controlPending {
                Text("Goal action awaiting confirmation").font(.caption).foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Button("Retry saved action") { submit(nil) }
                        .buttonStyle(MacActionButtonStyle()).disabled(controlBusy).accessibilityIdentifier("mac-goal-retry")
                    Button("Discard", role: .destructive) { discardPending() }
                        .buttonStyle(MacActionButtonStyle()).disabled(controlBusy).accessibilityIdentifier("mac-goal-discard")
                }
            } else if MacInspectorGoalControlPolicy.canControl(snapshot), let goal = snapshot?.active, let token = snapshot?.control_token {
                HStack(spacing: 8) {
                    if snapshot?.can_pause == true {
                        Button("Pause") { submit(.init(action: .pause, expectedGoalId: goal.id, expectedControlToken: token)) }
                            .buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac-goal-pause")
                    }
                    if snapshot?.can_resume == true {
                        Button("Resume") { submit(.init(action: .resume, expectedGoalId: goal.id, expectedControlToken: token)) }
                            .buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac-goal-resume")
                    }
                    if snapshot?.can_cancel == true {
                        Button("Cancel", role: .destructive) { goalToCancel = .init(action: .cancel, expectedGoalId: goal.id, expectedControlToken: token) }
                            .buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac-goal-cancel")
                    }
                }.disabled(controlBusy)
                VStack(alignment: .leading, spacing: 4) {
                    Text("Resume at").font(.caption).foregroundStyle(.secondary)
                    DatePicker("Resume at", selection: Binding(get: { wakeAt }, set: { wakeAt = $0 }), in: Date()...).labelsHidden()
                }
                Button("Schedule resume") {
                    submit(.init(action: .schedule, expectedGoalId: goal.id, expectedControlToken: token, wakeAtEpochMs: Int64(wakeAt.timeIntervalSince1970 * 1000)))
                }.buttonStyle(MacActionButtonStyle()).disabled(controlBusy)
            } else if MacInspectorGoalControlPolicy.canStart(snapshot) {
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
        .onChange(of: model.selectedConversationID) { _, _ in goalToCancel = nil }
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
    var mainSessionTitle: String = "Nola"
    var mainSessionRunning: Bool = false

    @Environment(\.colorScheme) private var colorScheme
    @State private var expandedTaskIDs: Set<String> = []
    @State private var selectedFocusTaskID: String?

    private struct DelegationTreeNode: Identifiable {
        let task: MacInspectorProgressSnapshot.Tasks.Item
        let depth: Int
        var id: String { task.id }
    }

    static func == (lhs: Self, rhs: Self) -> Bool {
        lhs.snapshot == rhs.snapshot && lhs.todos == rhs.todos && lhs.tasks == rhs.tasks
            && lhs.mainSessionTitle == rhs.mainSessionTitle && lhs.mainSessionRunning == rhs.mainSessionRunning
    }

    private var focusedTask: MacInspectorProgressSnapshot.Tasks.Item? {
        selectedFocusTaskID.flatMap { id in tasks.first(where: { $0.id == id }) } ?? tasks.first(where: \.isActive)
    }
    private var activeTask: MacInspectorProgressSnapshot.Tasks.Item? { focusedTask ?? tasks.last }
    private var activeTodo: MacInspectorProgressSnapshot.Todo? {
        todos.first(where: { $0.status == "in_progress" || $0.status == "running" }) ?? todos.first(where: { $0.status == "pending" })
    }
    private var completedTodoCount: Int { todos.filter { $0.status == "completed" || $0.status == "done" }.count }

    private var rootTasks: [MacInspectorProgressSnapshot.Tasks.Item] {
        let ids = Set(tasks.map(\.id))
        return tasks.filter { task in
            guard let parent = task.lineage?.parent_task_id, !parent.isEmpty else { return true }
            return !ids.contains(parent)
        }
    }

    private var delegationNodes: [DelegationTreeNode] {
        var result: [DelegationTreeNode] = [], visited: Set<String> = []
        func visit(_ task: MacInspectorProgressSnapshot.Tasks.Item, depth: Int) {
            guard depth <= 4, visited.insert(task.id).inserted else { return }
            result.append(DelegationTreeNode(task: task, depth: depth))
            for child in tasks where child.lineage?.parent_task_id == task.id { visit(child, depth: depth + 1) }
        }
        rootTasks.forEach { visit($0, depth: 0) }
        return result
    }

    private var focusSummary: (eyebrow: String, title: String, subtitle: String?, state: String, badge: String?)? {
        if let focused = focusedTask {
            let expertLabel = focused.expert_name?.trimmingCharacters(in: .whitespacesAndNewlines)
            let headline = Self.taskDisplayTitle(focused)
            let step = focused.current_step?.trimmingCharacters(in: .whitespacesAndNewlines)
            return (String(localized: "Focus · Subagent"), headline, (step != nil && step != headline) ? step : nil,
                    focused.state, expertLabel.flatMap { $0.isEmpty ? nil : "@\($0)" })
        }
        if let todo = activeTodo {
            return (String(localized: "Focus · Plan Step"), todo.content, snapshot?.active?.objective,
                    todo.status, todos.isEmpty ? nil : "\(completedTodoCount)/\(todos.count)")
        }
        if let goal = snapshot?.active {
            return (String(localized: "Focus · Goal"), goal.objective, goal.work.current.last?.content, goal.status, nil)
        }
        if mainSessionRunning {
            return (String(localized: "Focus · Main Session"), mainSessionTitle.isEmpty ? "Nola" : mainSessionTitle,
                    String(localized: "Main assistant is handling the current request…"), "running", nil)
        }
        return nil
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            if let focus = focusSummary { focusSpotlightCard(focus) }
            if !tasks.isEmpty || mainSessionRunning { delegationTopologySection }
            if let goal = snapshot?.active {
                VStack(alignment: .leading, spacing: 8) {
                    heading("inspector.section.goal")
                    panelCard {
                        VStack(alignment: .leading, spacing: 6) {
                            Text(goal.objective).font(.system(size: 13.5, weight: .semibold)).textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
                            status(goal.status)
                            if let wakeMs = goal.next_wake_at_epoch_ms {
                                let wakeText = Date(timeIntervalSince1970: TimeInterval(wakeMs) / 1_000).formatted(date: .abbreviated, time: .shortened)
                                Label(String(format: String(localized: "Scheduled resume: %@"), wakeText), systemImage: "clock").font(.caption).foregroundStyle(.secondary)
                            }
                            if goal.status == "needs_user" || goal.status == "paused" {
                                Text(String(localized: "Reply in chat to continue this goal.")).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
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
            if snapshot?.active == nil && todos.isEmpty && tasks.isEmpty && !mainSessionRunning {
                MacInspectorEmptyState(symbol: "checklist", message: String(localized: "inspector.no_plan", table: "ConversationInspector"))
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func panelCard<Content: View>(padding: CGFloat = 14, borderColor: Color = MacDesignColor.glassRim, borderWidth: CGFloat = 1, @ViewBuilder content: () -> Content) -> some View {
        let shape = RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        return content()
            .padding(padding)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(MacDesignColor.panel, in: shape)
            .overlay(shape.strokeBorder(borderColor, lineWidth: borderWidth))
    }

    private func focusSpotlightCard(_ focus: (eyebrow: String, title: String, subtitle: String?, state: String, badge: String?)) -> some View {
        let isLive = ["running", "in_progress", "executing", "queued", "waiting"].contains(focus.state.lowercased())
        return panelCard(borderColor: isLive ? MacDesignColor.brand.opacity(0.45) : MacDesignColor.glassRim) {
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
                if let sub = focus.subtitle, !sub.isEmpty {
                    Text(sub).font(.caption).foregroundStyle(.secondary).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                }
                if !todos.isEmpty {
                    let ratio = Double(completedTodoCount) / Double(max(1, todos.count))
                    VStack(alignment: .leading, spacing: 4) {
                        GeometryReader { geo in
                            ZStack(alignment: .leading) {
                                Capsule().fill(Color.primary.opacity(0.08))
                                Capsule().fill(MacDesignColor.primaryAction).frame(width: max(6, geo.size.width * ratio))
                            }
                        }.frame(height: 4)
                        HStack {
                            status(focus.state)
                            Spacer()
                            Text("\(completedTodoCount) / \(todos.count)").font(.caption2.monospacedDigit()).foregroundStyle(.secondary)
                        }
                    }
                } else { status(focus.state) }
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
            VStack(alignment: .leading, spacing: 0) {
                panelCard {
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
                }
                if !delegationNodes.isEmpty {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(delegationNodes) { delegatedSubagentNode($0.task, depth: $0.depth) }
                    }
                    .padding(.leading, 12).padding(.top, 6)
                    .overlay(alignment: .leading) {
                        Rectangle().fill(MacDesignColor.controlOutline).frame(width: 1.5).padding(.leading, 12).padding(.vertical, 4)
                    }
                }
            }
        }
        .accessibilityIdentifier("mac-inspector-delegation-tree")
    }

    private func delegatedSubagentNode(_ task: MacInspectorProgressSnapshot.Tasks.Item, depth: Int) -> some View {
        let isExpanded = expandedTaskIDs.contains(task.id), isFocused = focusedTask?.id == task.id
        let title = Self.taskDisplayTitle(task)
        let expertName = task.expert_name?.trimmingCharacters(in: .whitespacesAndNewlines)
        let stepText = task.current_step?.trimmingCharacters(in: .whitespacesAndNewlines)
        let primaryInk = colorScheme == .dark ? Color.white : Color.primary
        let secondaryInk = colorScheme == .dark ? Color.white.opacity(0.70) : Color.secondary
        let badgeInk = colorScheme == .dark ? Color.white.opacity(0.80) : Color.secondary
        let border = isFocused ? MacDesignColor.brand.opacity(0.6) : (task.isActive ? MacDesignColor.brand.opacity(0.35) : MacDesignColor.glassRim)
        return HStack(alignment: .top, spacing: 8) {
            Rectangle().fill(MacDesignColor.controlOutline).frame(width: CGFloat(10 + min(depth, 4) * 10), height: 1.5).padding(.top, 16)
            Button {
                selectedFocusTaskID = task.id
                if isExpanded { expandedTaskIDs.remove(task.id) } else { expandedTaskIDs.insert(task.id) }
            } label: {
                panelCard(padding: 12, borderColor: border, borderWidth: isFocused ? 1.25 : 1) {
                    VStack(alignment: .leading, spacing: 5) {
                        HStack(alignment: .center, spacing: 6) {
                            Image(systemName: Self.symbol(task.state)).font(.system(size: 11.5, weight: .semibold))
                                .foregroundStyle(task.isActive ? MacDesignColor.brand : secondaryInk)
                            Text(title).font(.system(size: 12.5, weight: .semibold)).foregroundStyle(primaryInk).lineLimit(isExpanded ? 4 : 1)
                            Spacer(minLength: 4)
                            status(task.state)
                        }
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
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("mac-inspector-subagent-" + task.id)
        }
    }

    private func subagentMetadataPill(_ text: String, ink: Color) -> some View {
        Text(text).font(.caption2.weight(.medium)).foregroundStyle(ink).lineLimit(1).truncationMode(.middle)
            .padding(.horizontal, 6).padding(.vertical, 1.5)
            .background(MacDesignColor.surfaceRaised, in: Capsule())
            .overlay(Capsule().strokeBorder(MacDesignColor.hairline, lineWidth: 0.5))
    }

    private static func taskDisplayTitle(_ task: MacInspectorProgressSnapshot.Tasks.Item) -> String {
        if let title = task.title?.trimmingCharacters(in: .whitespacesAndNewlines), !title.isEmpty { return title }
        if let expert = task.expert_name?.trimmingCharacters(in: .whitespacesAndNewlines), !expert.isEmpty { return expert }
        return taskStepTitle(task)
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
        case "completed": "checkmark.circle"
        case "in_progress", "running": "circle.inset.filled"
        case "blocked", "failed": "exclamationmark.circle"
        case "cancelled": "minus.circle"
        default: "circle"
        }
    }

    private func status(_ value: String) -> some View {
        let key = "inspector.state." + value
        let localized = NSLocalizedString(key, tableName: "ConversationInspector", comment: "Canonical progress state")
        return Text(localized == key ? String(localized: "inspector.state.unknown", table: "ConversationInspector") + " · " + value : localized)
            .font(.caption).foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.68) : Color.secondary)
    }
}

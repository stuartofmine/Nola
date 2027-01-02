// SPDX-License-Identifier: AGPL-3.0-only
// What Nola does on time on this iPhone: the tasks, how the last run of each went, and their editor.
import SwiftUI

private func taskText(_ key: String) -> String { NSLocalizedString(key, tableName: "AutomationCenter", comment: "Scheduled tasks") }

struct ScheduledActionsView: View {
    private struct Draft: Identifiable {
        let id = UUID()
        var task: IOSScheduledTask?
        /// Switched on again after its time: the editor opens with a new one.
        var renews = false
    }

    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.locale) private var locale
    @State private var tasks: [IOSScheduledTask]?
    @State private var search = ""
    @State private var editing: Draft?
    @State private var deleting: IOSScheduledTask?
    @State private var failure: String?

    private var shown: [IOSScheduledTask] {
        let words = search.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let tasks, !words.isEmpty else { return tasks ?? [] }
        return tasks.filter { $0.name.localizedCaseInsensitiveContains(words) || $0.prompt.localizedCaseInsensitiveContains(words) }
    }

    var body: some View {
        NolaPage {
            if let failure {
                NolaProblemNotice(text: failure) {
                    Button("common.retry") { Task { await load() } }.font(.footnote.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                }
            }
            if let tasks, tasks.isEmpty {
                NolaEmptyPage(icon: "calendar.badge.clock", title: "scheduled.actions.ai_only.empty.title", message: "scheduled.timeline.create.detail") {
                    Button("scheduled.timeline.create") { editing = Draft() }.accessibilityIdentifier("scheduled.create")
                }
            } else if tasks != nil {
                if (tasks?.count ?? 0) > 5 {
                    IOSHubSearchField(searchText: $search, prompt: NSLocalizedString("scheduled.filter.search", comment: "Search tasks"), identifier: "scheduled.search")
                }
                if shown.isEmpty {
                    NolaEmptyPage(icon: "magnifyingglass", title: "scheduled.filter.empty.title", message: nil) {
                        Button("scheduled.filter.reset") { search = "" }
                    }
                }
                ForEach(shown) { task in card(task) }
            }
        }
        .navigationTitle(IOSWorkspaceDestination.plans.informationTitle)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            // An empty page has the labelled button instead.
            if tasks?.isEmpty == false {
                ToolbarItem(placement: .topBarTrailing) {
                    Button { editing = Draft() } label: { Image(systemName: "plus") }
                        .accessibilityLabel(Text("scheduled.timeline.create")).accessibilityIdentifier("scheduled.create")
                }
            }
        }
        .refreshable { await load() }
        .task { await load() }
        .onCoreChange([.automations, .activity]) { Task { await load() } }
        .sheet(item: $editing) { draft in IOSScheduledTaskEditor(task: draft.task, renews: draft.renews).environmentObject(container) }
        .confirmationDialog(taskText("Delete Automation?"), isPresented: Binding(get: { deleting != nil }, set: { if !$0 { deleting = nil } }),
                            titleVisibility: .visible, presenting: deleting) { task in
            Button(taskText("Delete"), role: .destructive) { change { try $0.deleteScheduledTask(task.id) } }
            Button(taskText("Cancel"), role: .cancel) {}
        } message: { _ in Text(verbatim: taskText("This removes the schedule and its future runs. Existing run history is kept.")) }
    }

    private func card(_ task: IOSScheduledTask) -> some View {
        NolaSettingsCard {
            HStack(alignment: .top, spacing: 4) {
                Button { editing = Draft(task: task) } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: task.name).font(.body.weight(.semibold)).foregroundStyle(DesignTokens.contentColor)
                        Text(verbatim: when(task)).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor)
                        if !task.prompt.isEmpty {
                            Text(verbatim: task.prompt).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                        }
                    }
                    .multilineTextAlignment(.leading)
                    .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityHint(Text(verbatim: taskText("Edit")))
                .accessibilityIdentifier("scheduled.action.edit.\(task.id)")
                Toggle(isOn: Binding(get: { task.enabled }, set: { on in
                    if on && task.isOver { editing = Draft(task: task, renews: true) } else { change { try $0.setScheduledTask(task.id, enabled: on) } }
                })) { EmptyView() }
                    .labelsHidden().fixedSize()
                    .accessibilityLabel(Text(String(format: NSLocalizedString("scheduled.actions.toggle.accessibility", comment: "Switch of a task"), task.name)))
                    .accessibilityIdentifier("scheduled.action.toggle.\(task.id)")
                Menu {
                    Button { run(task) } label: { Label(taskText("Run Now"), systemImage: "play") }
                        .disabled(task.lastRun?.running == true).accessibilityIdentifier("scheduled.action.run.\(task.id)")
                    Button { editing = Draft(task: task) } label: { Label(taskText("Edit"), systemImage: "pencil") }
                    Button(role: .destructive) { deleting = task } label: { Label(taskText("Delete"), systemImage: "trash") }
                        .accessibilityIdentifier("scheduled.action.delete.\(task.id)")
                } label: {
                    Image(systemName: "ellipsis").font(.body.weight(.medium)).foregroundStyle(DesignTokens.secondaryContentColor)
                        .frame(width: 44, height: 32).contentShape(Rectangle())
                }
                .accessibilityLabel(Text(verbatim: taskText("More")))
                .accessibilityIdentifier("scheduled.action.more.\(task.id)")
            }
            .padding(.leading, 14).padding(.trailing, 4).padding(.vertical, 14)
            if let last = task.lastRun {
                NolaDivider(leading: 14)
                NavigationLink { IOSActivityView(task: task) } label: { lastRun(last) }
                    .buttonStyle(NolaPressableButtonStyle())
                    .accessibilityIdentifier("scheduled.action.history.\(task.id)")
            }
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("scheduled.action.card.\(task.id)")
    }

    private func when(_ task: IOSScheduledTask) -> String {
        // A task for one time says when, also after that.
        guard let next = task.schedule.frequency == "once" ? task.schedule.runAt : task.enabled ? task.next : nil else { return task.scheduleText }
        return "\(task.scheduleText) · \(next.formatted(.dateTime.month().day().hour().minute().locale(locale)))"
    }

    private func lastRun(_ run: AppleAutomationLastRun) -> some View {
        HStack(spacing: 10) {
            Circle().fill(run.wentWrong ? DesignTokens.dangerColor : run.running ? DesignTokens.infoColor : DesignTokens.successColor)
                .frame(width: 7, height: 7).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: [run.statusText, run.running ? nil : run.date.map { appleRelativeTime($0, locale: locale) }].compactMap { $0 }.joined(separator: " · "))
                    .font(.footnote.weight(.medium)).foregroundStyle(DesignTokens.contentColor)
                if let text = run.previewText, !text.isEmpty {
                    Text(verbatim: text).font(.footnote).foregroundStyle(DesignTokens.secondaryContentColor).lineLimit(2)
                }
            }
            .multilineTextAlignment(.leading)
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.forward").font(.caption.weight(.semibold)).foregroundStyle(.tertiary).accessibilityHidden(true)
        }
        .padding(.horizontal, 14).padding(.vertical, 10).frame(minHeight: 44).contentShape(Rectangle())
    }

    private func load() async {
        let runtime = container.applicationRuntime
        do {
            let found = try await Task.detached { try runtime.scheduledTasks() }.value
            guard !Task.isCancelled else { return }
            // What runs next comes first, what is off comes last.
            tasks = found.sorted {
                if $0.enabled != $1.enabled { return $0.enabled }
                let times = ($0.next ?? .distantFuture, $1.next ?? .distantFuture)
                return times.0 == times.1 ? $0.name.localizedStandardCompare($1.name) == .orderedAscending : times.0 < times.1
            }
            failure = nil
        } catch is CancellationError {}
        catch { failure = error.localizedDescription }
    }

    private func change(_ write: @escaping @Sendable (IOSApplicationRuntime) throws -> Void) {
        let runtime = container.applicationRuntime
        Task {
            do { try await Task.detached { try write(runtime) }.value; await load() }
            catch { failure = error.localizedDescription }
        }
    }

    private func run(_ task: IOSScheduledTask) {
        NolaHaptics.selection()
        Task {
            do { try await container.scheduler.runNow(task) } catch { failure = error.localizedDescription }
        }
    }
}

private struct IOSScheduledTaskEditor: View {
    let task: IOSScheduledTask?
    @EnvironmentObject private var container: ServiceContainer
    @Environment(\.dismiss) private var dismiss
    @State private var name: String
    @State private var prompt: String
    @State private var schedule: IOSTaskSchedule
    @State private var sourceID: String
    @State private var modelID: String
    @State private var sources: [URLDataSource] = []
    @State private var models: [ModelInfo] = []
    @State private var addingSource = false
    @State private var isSaving = false
    @State private var failure: String?

    private static var nextHour: Date? { Calendar.current.nextDate(after: .now, matching: DateComponents(minute: 0), matchingPolicy: .nextTime) }

    init(task: IOSScheduledTask?, renews: Bool) {
        self.task = task
        _name = State(initialValue: task?.name ?? "")
        _prompt = State(initialValue: task?.prompt ?? "")
        var schedule = task?.schedule ?? IOSTaskSchedule(time: "09:00")
        if renews { schedule.runAt = Self.nextHour }
        _schedule = State(initialValue: schedule)
        _sourceID = State(initialValue: task?.sourceID ?? "")
        _modelID = State(initialValue: task?.model ?? "")
    }

    private var hint: String { taskText(sourceID.isEmpty ? "instructions.help" : "instructions.optional") }
    private var words: String { prompt.trimmingCharacters(in: .whitespacesAndNewlines) }
    private var source: URLDataSource? { sources.first { $0.id.uuidString.caseInsensitiveCompare(sourceID) == .orderedSame } }
    private var cronIsWrong: Bool { schedule.frequency == "custom_cron" && !AppleAutomationSchedule.validCron(schedule.cron ?? "") }
    private var canSave: Bool { !isSaving && !cronIsWrong && (!words.isEmpty || !sourceID.isEmpty) }

    private var time: Binding<Date> {
        Binding {
            let parts = (schedule.time ?? "09:00").split(separator: ":").compactMap { Int($0) }
            return Calendar.current.date(bySettingHour: parts.first ?? 9, minute: parts.dropFirst().first ?? 0, second: 0, of: .now) ?? .now
        } set: {
            let parts = Calendar.current.dateComponents([.hour, .minute], from: $0)
            schedule.time = String(format: "%02d:%02d", locale: Locale(identifier: "en_US_POSIX"), parts.hour ?? 9, parts.minute ?? 0)
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                if let failure { Section { Text(verbatim: failure).font(.callout).foregroundStyle(DesignTokens.dangerColor) } }
                Section {
                    TextField(taskText("Name"), text: $name).accessibilityIdentifier("scheduled.action.editor.name")
                    TextField(String(localized: "Task instructions"), text: $prompt, prompt: Text(verbatim: hint), axis: .vertical)
                        .lineLimit(3...10).accessibilityIdentifier("scheduled.action.editor.prompt")
                }
                Section { timing }
                Section {
                    Picker("scheduled.run_detail.source.section", selection: $sourceID) {
                        Text(verbatim: taskText("source.none")).tag("")
                        ForEach(sources) { Text(verbatim: $0.name).tag($0.id.uuidString) }
                        // The source was deleted or blocked. The task shows it until another one is chosen.
                        if !sourceID.isEmpty, source == nil { Text("data_sources.runtime.status.unavailable").tag(sourceID) }
                    }
                    .pickerStyle(.menu).accessibilityIdentifier("scheduled.action.editor.source")
                    Button("data_sources.inline.empty.action") { addingSource = true }.foregroundStyle(DesignTokens.contentColor)
                    Picker("settings.model", selection: $modelID) {
                        Text(verbatim: taskText("Automatic")).tag("")
                        ForEach(models) { Text(verbatim: $0.name).tag($0.id) }
                        if !modelID.isEmpty, !models.contains(where: { $0.id == modelID }) { Text("data_sources.runtime.status.unavailable").tag(modelID) }
                    }
                    .pickerStyle(.menu).accessibilityIdentifier("scheduled.action.editor.model")
                }
            }
            .nolaGroupedSurface()
            .navigationTitle(taskText(task == nil ? "New Automation" : "Edit Automation"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(taskText("Cancel")) { dismiss() }.disabled(isSaving).accessibilityIdentifier("scheduled.action.editor.cancel")
                }
                ToolbarItem(placement: .confirmationAction) {
                    Button(taskText("Save"), action: save).disabled(!canSave).accessibilityIdentifier("scheduled.action.editor.save")
                }
            }
            .task { readChoices() }
            .onReceive(NotificationCenter.default.publisher(for: .nolaCustomSourcesUpdated)) { _ in readChoices() }
            .sheet(isPresented: $addingSource) {
                AddURLDataSourceSheet { added in
                    readChoices()
                    if sources.contains(where: { $0.id == added.id }) { sourceID = added.id.uuidString }
                }
                .environmentObject(container)
            }
        }
    }

    @ViewBuilder
    private var timing: some View {
        Picker(taskText("Frequency"), selection: $schedule.frequency) {
            ForEach(IOSTaskSchedule.frequencies, id: \.self) { Text(verbatim: IOSTaskSchedule.title($0)).tag($0) }
        }
        .pickerStyle(.menu).accessibilityIdentifier("scheduled.action.editor.frequency")
        .onChange(of: schedule.frequency) { _, frequency in
            // What a picker shows counts, also when nobody touched it.
            if frequency == "weekly", schedule.weekday == nil { schedule.weekday = Calendar.current.component(.weekday, from: .now) }
            if frequency == "once", schedule.runAt.map({ $0 <= .now }) ?? true {
                schedule.runAt = Self.nextHour
            }
        }
        if schedule.frequency == "weekly" {
            Picker(taskText("Weekday"), selection: $schedule.weekday) {
                ForEach(Array(Calendar.current.weekdaySymbols.enumerated()), id: \.offset) { Text(verbatim: $1).tag(Int?.some($0 + 1)) }
            }
            .pickerStyle(.menu)
        }
        if schedule.hasTime {
            DatePicker(taskText("Time"), selection: time, displayedComponents: .hourAndMinute)
        } else if schedule.frequency == "once" {
            DatePicker(taskText("Time"), selection: Binding(get: { schedule.runAt ?? .now }, set: { schedule.runAt = $0 }), in: Date.now...)
        } else if schedule.frequency == "custom_cron" {
            TextField(taskText("cron.expression"), text: Binding(get: { schedule.cron ?? "" }, set: { schedule.cron = $0.trimmingCharacters(in: .whitespaces) }))
                .font(.body.monospaced()).textInputAutocapitalization(.never).autocorrectionDisabled()
                .accessibilityIdentifier("scheduled.action.editor.cron")
            if cronIsWrong { Text(verbatim: taskText("cron.invalid")).font(.caption).foregroundStyle(DesignTokens.dangerColor) }
        }
    }

    private func readChoices() {
        sources = (container.urlFetcher?.sources ?? []).filter { $0.accessPolicy != .blocked }
        do { models = try ModelSelectionManager.availableModels(using: container.applicationRuntime).filter { !$0.isWebBackend } }
        catch { failure = error.localizedDescription }
    }

    private func save() {
        guard canSave else { return }
        isSaving = true
        failure = nil
        let runtime = container.applicationRuntime, task = task, schedule = schedule, words = words
        let title = name.trimmingCharacters(in: .whitespacesAndNewlines)
        // Without a name it is called what it is about.
        let label = !title.isEmpty ? title : source?.name ?? String(words.split(whereSeparator: \.isNewline).first?.prefix(40) ?? "")
        let chosen = (source: sourceID.isEmpty ? nil : sourceID, model: modelID.isEmpty ? nil : modelID)
        Task {
            defer { isSaving = false }
            do {
                try await Task.detached {
                    try runtime.saveScheduledTask(task, name: label, prompt: words, schedule: schedule, sourceID: chosen.source, model: chosen.model)
                }.value
                dismiss()
            } catch { failure = error.localizedDescription }
        }
    }
}

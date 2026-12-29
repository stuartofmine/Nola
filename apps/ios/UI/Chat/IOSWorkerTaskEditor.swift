// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

struct IOSWorkerTaskEditor: View {
    @Bindable var session: AppleVerifySession
    var onChooseProject: (() -> Void)? = nil
    let onFinish: () -> Void
    @Environment(\.locale) private var locale
    @Environment(\.dismiss) private var dismiss
    @Environment(\.dynamicTypeSize) private var typeSize
    @FocusState private var editing: Field?
    private enum Field { case goal, files, command }
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    private var busy: Bool { session.submitting || session.refreshing }
    private var reviewing: Bool { session.confirmation != nil }

    var body: some View {
        NavigationStack {
            Group {
                if let task = session.confirmation {
                    preview(task)
                } else if session.nodes == nil && !session.nodesFailed {
                    ProgressView()
                } else {
                    editor
                }
            }
            .nolaGroupedSurface()
            .navigationTitle(reviewing ? workerLabel("checkDispatch") : workerLabel("newTask"))
            .navigationBarTitleDisplayMode(.inline)
            .safeAreaInset(edge: .bottom, spacing: 0) { footer }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    if reviewing {
                        Button { session.edit() } label: {
                            Label(workerLabel("backToEdit"), systemImage: "chevron.backward")
                        }
                    } else {
                        Button(workerLabel("workerCancel")) { dismiss() }
                    }
                }
                if !reviewing {
                    ToolbarItem(placement: .topBarTrailing) {
                        Button { Task { await session.refresh(manual: true) } } label: {
                            Label(workerLabel("refresh"), systemImage: "arrow.clockwise")
                        }
                        .disabled(busy)
                    }
                }
            }
            .disabled(session.submitting)
        }
        .interactiveDismissDisabled(session.submitting)
        .task { if !reviewing { await session.refresh(manual: true) } }
    }

    private var editor: some View {
        Form {
            Section {
                Group {
                    if typeSize.isAccessibilitySize { taskKind.pickerStyle(.menu) }
                    else { taskKind.pickerStyle(.segmented) }
                }
                .accessibilityIdentifier("worker.task.kind")
                .onChange(of: session.forModel) { _, _ in
                    if session.target == nil { session.selection = nil }
                    editing = nil
                }
                if session.forModel {
                    TextField(workerLabel("goal"), text: $session.goal, axis: .vertical)
                        .lineLimit(2...6).focused($editing, equals: .goal)
                        .accessibilityIdentifier("worker.task.goal")
                    TextField(workerLabel("paths"), text: $session.fileText, axis: .vertical)
                        .font(.callout.monospaced()).lineLimit(2...6).focused($editing, equals: .files)
                        .autocorrectionDisabled().textInputAutocapitalization(.never)
                        .accessibilityIdentifier("worker.task.files")
                } else {
                    TextField(workerLabel("enterCommand"), text: $session.command, axis: .vertical)
                        .font(.callout.monospaced()).lineLimit(2...8).focused($editing, equals: .command)
                        .autocorrectionDisabled().textInputAutocapitalization(.never)
                        .accessibilityIdentifier("worker.task.command")
                }
            } header: {
                Text(workerLabel("taskDetails"))
            } footer: {
                Text(session.forModel ? workerLabel("modelNotice") : workerLabel("commandNotice"))
            }
            Section(workerLabel("destination")) {
                if session.options.isEmpty {
                    Text(workerLabel("noMatch")).foregroundStyle(.secondary)
                } else {
                    ForEach(session.options) { group in
                        let selected = session.target == group
                        Button { session.selection = group.id } label: {
                            HStack(spacing: 12) {
                                destination(group)
                                Spacer(minLength: 0)
                                Image(systemName: selected ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(selected ? Color.accentColor : Color.secondary)
                                    .accessibilityHidden(true)
                            }
                            .frame(minHeight: 44)
                            .contentShape(Rectangle())
                        }
                        .accessibilityAddTraits(selected ? .isSelected : [])
                    }
                }
            }
            if !session.repository.isEmpty { folder(session.repository, edit: true) }
        }
        .scrollDismissesKeyboard(.interactively)
        .textCase(nil)
    }

    private func folder(_ path: String, edit: Bool = false) -> some View {
        Section(workerLabel("projectOnHost")) {
            Label {
                Text(verbatim: path).font(.footnote.monospaced())
                    .textSelection(.enabled).fixedSize(horizontal: false, vertical: true)
            } icon: { Image(systemName: "folder") }
            if edit, let onChooseProject {
                Button(workerLabel("chooseProject"), action: onChooseProject)
                    .accessibilityIdentifier("worker.task.project")
            }
        }
    }

    private func destination(_ group: AppleVerifyDestination) -> some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(verbatim: workerLabel.destinationTitle(group)).fontWeight(.medium).foregroundStyle(.primary)
            Text(verbatim: workerLabel.memberNames(group)).font(.subheadline).foregroundStyle(.secondary)
        }
        .multilineTextAlignment(.leading)
        .foregroundStyle(Color.primary)
        .fixedSize(horizontal: false, vertical: true)
    }

    private var taskKind: some View {
        Picker(workerLabel("taskKind"), selection: $session.forModel) {
            Text(workerLabel("modelCheck")).tag(true)
            Text(workerLabel("commandCheck")).tag(false)
        }
    }

    private func preview(_ task: AppleReadOnlyTask) -> some View {
        Form {
            Section {
                destination(task.destination)
            } header: {
                Text(workerLabel("destination"))
            } footer: {
                Text(workerLabel("snapshotNotice"))
            }
            folder(task.repository)
            Section {
                switch task.work {
                case let .review(goal, files):
                    Text(verbatim: goal).textSelection(.enabled)
                    VStack(alignment: .leading, spacing: 5) {
                        Text(workerLabel("files")).font(.subheadline).foregroundStyle(.secondary)
                        Text(verbatim: files.joined(separator: "\n")).font(.footnote.monospaced()).textSelection(.enabled)
                    }
                case let .command(command):
                    Text(verbatim: command).font(.callout.monospaced()).textSelection(.enabled)
                }
            } header: {
                Text(task.work.isModel ? workerLabel("modelCheck") : workerLabel("taskCommand"))
            } footer: {
                Text(task.work.isModel ? workerLabel("modelNotice") : workerLabel("commandNotice"))
            }
        }
        .textCase(nil)
    }

    private var footer: some View {
        let chooseProject = !reviewing && session.repository.isEmpty && !session.shouldReload ? onChooseProject : nil
        return VStack(spacing: 10) {
            if let issue = session.issue {
                Label(workerLabel(issue), systemImage: "exclamationmark.triangle")
                    .font(.subheadline).foregroundStyle(DesignTokens.dangerColor)
                    .fixedSize(horizontal: false, vertical: true)
            } else if !busy && !reviewing, chooseProject == nil, let missing = session.missing {
                Text(workerLabel(missing)).font(.subheadline).foregroundStyle(DesignTokens.contentColor)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                if let chooseProject {
                    Button {
                        editing = nil
                        chooseProject()
                    } label: {
                        Label(workerLabel("chooseProject"), systemImage: "folder")
                            .frame(maxWidth: .infinity, minHeight: 48)
                    }
                    .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 24, horizontalPadding: 14))
                    .disabled(busy)
                    .accessibilityIdentifier("worker.task.project")
                } else {
                    reviewButton
                }
                if editing != nil {
                    NolaKeyboardDismissButton { editing = nil }
                        .accessibilityIdentifier("worker.task.keyboard.done")
                }
            }
        }
        .padding(.horizontal, 20).padding(.vertical, 10)
        .background(DesignTokens.backgroundColor)
    }

    private var reviewButton: some View {
        Button {
            editing = nil
            if reviewing {
                Task {
                    await session.send()
                    if session.showingHistory { onFinish() }
                }
            } else {
                session.review()
            }
        } label: {
            HStack {
                if busy { ProgressView().controlSize(.small) }
                if session.submitting { Text(workerLabel("startingRun")) }
                else { Text(reviewing ? workerLabel("sendTask") : workerLabel("checkDispatch")) }
            }
            .fontWeight(.semibold)
            .frame(maxWidth: .infinity, minHeight: 48)
        }
        .frame(minHeight: 48)
        .buttonStyle(NolaPrimaryButtonStyle(cornerRadius: 24, horizontalPadding: 14))
        .disabled(busy || session.shouldReload || session.missing != nil)
        .accessibilityIdentifier(reviewing ? "worker.task.send" : "worker.task.review")
    }
}

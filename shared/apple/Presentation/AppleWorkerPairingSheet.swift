// SPDX-License-Identifier: Apache-2.0
import SwiftUI

struct AppleWorkerPairingButton: View {
    let client: AppleRemoteHostEndpoint
    @Environment(\.locale) private var locale
    @State private var presented = false

    var body: some View {
        Button { presented = true } label: {
            Label(AppleWorkerText(locale)("deviceSetup"), systemImage: "plus.rectangle.on.rectangle")
        }
        .accessibilityIdentifier("worker.pair.open")
        .sheet(isPresented: $presented) {
            AppleWorkerPairingSheet(model: AppleWorkerPairing(client: client))
        }
    }
}

struct AppleWorkerPairingSheet: View {
    @State var model: AppleWorkerPairing
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss
    @State private var removing: AppleWorkerAccess?
    @State private var options = false
    @State private var editing = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 12) {
                Image(systemName: "point.3.connected.trianglepath.dotted")
                    .font(.title2).foregroundStyle(.tint).accessibilityHidden(true)
                Text(workerLabel("deviceSetup")).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                Spacer(minLength: 0)
                Button { Task { await model.refresh() } } label: {
                    Label(workerLabel("refresh"), systemImage: "arrow.clockwise").labelStyle(.iconOnly)
                        .frame(minWidth: 22, minHeight: 22)
                }
                .help(workerLabel("refresh")).disabled(model.checking || model.mutating)
                Button(workerLabel("done")) { dismiss() }
                    .keyboardShortcut(.cancelAction).disabled(model.mutating)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)
            Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if model.readFailed || model.actionFailed {
                        Label(workerLabel(model.readFailed ? "pairingsUnavailable" : "pairFailed"),
                              systemImage: "exclamationmark.triangle.fill")
                            .font(.callout).foregroundStyle(.red)
                    }
                    if editing || model.invitation == nil { setup }
                    else { activeInvitation }
                    if !model.connectedName.isEmpty {
                        Label(workerLabel("pairComplete", ["name": model.connectedName]), systemImage: "checkmark.circle.fill")
                            .foregroundStyle(.green).font(.headline)
                    } else {
                        nextStep
                    }
                    if !model.entries.isEmpty { accessList }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(20)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.16), value: model.invitation?.id)
                .animation(reduceMotion ? nil : .easeOut(duration: 0.16), value: editing)
            }
            .scrollDismissesKeyboard(.interactively)
        }
        #if os(macOS)
        .frame(width: 540, height: 532)
        #else
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        #endif
        .interactiveDismissDisabled(model.mutating)
        .task(id: scenePhase == .active ? (model.invitation == nil ? 1 : 2) : 0) {
            guard scenePhase == .active else { return }
            while !Task.isCancelled {
                await model.refresh()
                do {
                    try await Task.sleep(for: .seconds(model.invitation == nil && !model.readFailed ? 20 : 3))
                } catch { return }
            }
        }
        .onChange(of: model.invitation?.id) { _, _ in editing = false }
        .onDisappear { model.clear() }
        .alert(workerLabel("revokePair"), isPresented: Binding(
            get: { removing != nil }, set: { if !$0 { removing = nil } }
        ), presenting: removing) { entry in
            Button(workerLabel("confirmRevoke"), role: .destructive) { Task { await model.revoke(entry) } }
            Button(workerLabel("keepPair"), role: .cancel) {}
        } message: { entry in
            Text(verbatim: entry.node_id + "\n\n" + workerLabel(entry.bound ? "revokeNotice" : "revokePending")
                + (entry.bound && entry.source == "delegated" ? "\n\n" + workerLabel("rotateNotice") : ""))
        }
    }

    private func step(_ number: Int, _ title: String) -> some View {
        HStack(spacing: 8) {
            Text(verbatim: String(number)).font(.subheadline.bold())
                .frame(width: 23, height: 23)
                .foregroundStyle(.tint)
                .background(.tint.opacity(0.11), in: Circle())
            Text(title).font(.headline)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }


    private var activeInvitation: some View {
        VStack(alignment: .leading, spacing: 10) {
            if let invitation = model.invitation {
                HStack {
                    Image(systemName: "desktopcomputer")
                        .font(.title3).foregroundStyle(.secondary).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(verbatim: invitation.target.name).font(.headline)
                        Text([invitation.target.platform, workerLabel(invitation.target.modelSource + "Model"),
                              workerLabel(invitation.target.capability + "Cap")].joined(separator: " · "))
                            .foregroundStyle(.secondary).font(.callout)
                    }
                    Spacer()
                    Button(workerLabel("editOptions")) { editing = true }
                        .disabled(model.mutating)
                }
            }
        }
    }

    private var deviceSelector: some View {
        Picker(workerLabel("pairDeviceOS"), selection: $model.draft.os) {
            Text(verbatim: "Windows").tag("windows")
            Text(verbatim: "macOS").tag("macos")
            Text(verbatim: "Linux").tag("linux")
        }
        .pickerStyle(.segmented).labelsHidden()
        .controlSize(.large)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityIdentifier("worker.pair.os")
    }

    private var sourcePicker: some View {
        HStack(spacing: 12) {
            Text(workerLabel("modelSource")).font(.body.weight(.medium))
            Spacer(minLength: 4)
            Picker(workerLabel("modelSource"), selection: $model.draft.modelSource) {
                ForEach(["host", "worker", "delegated"], id: \.self) { source in
                    Text(workerLabel(source + "Model")).tag(source)
                }
            }.labelsHidden().pickerStyle(.menu)
        }
    }

    private var setup: some View {
        VStack(alignment: .leading, spacing: 11) {
            step(1, workerLabel("pairHost"))
            deviceSelector
            sourcePicker
            Text(workerLabel(model.draft.modelSource + "Note"))
                .font(.callout)
                .foregroundStyle(model.draft.modelSource == "delegated" ? Color.orange : Color.secondary)
            DisclosureGroup(workerLabel("deviceOptions"), isExpanded: $options) {
                VStack(spacing: 10) {
                    LabeledContent(workerLabel("nodeIdLabel")) {
                        TextField(workerLabel("nodeIdLabel"), text: $model.draft.name, prompt: Text(verbatim: model.target.name))
                            .textFieldStyle(.roundedBorder)
                            .autocorrectionDisabled()
                            .labelsHidden()
                            .frame(maxWidth: 250)
                    }
                    LabeledContent(workerLabel("capLabel")) {
                        Picker(workerLabel("capLabel"), selection: $model.draft.capability) {
                            ForEach(["default", "gui", "headless"], id: \.self) { key in
                                Text(workerLabel(key + "Cap")).tag(key)
                            }
                        }.labelsHidden().pickerStyle(.menu)
                    }
                }.padding(.top, 8)
            }
            if model.nameInUse {
                Label(workerLabel("nameInUse"), systemImage: "exclamationmark.triangle").foregroundStyle(.red)
            }
            HStack {
                Button {
                    Task { await model.issue() }
                } label: {
                    Label(workerLabel(model.invitation == nil ? "mintToken" : "newPairCode"),
                          systemImage: model.invitation == nil ? "number" : "arrow.triangle.2.circlepath")
                }
                #if os(macOS)
                .buttonStyle(.nolaProminent)
                #else
                .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
                #endif
                .controlSize(.large)
                .disabled(!model.loaded || model.readFailed || model.nameInUse)
                .accessibilityIdentifier("worker.pair.issue")
                if editing, let invitation = model.invitation {
                    Button(workerLabel("workerCancel")) {
                        model.draft = invitation.target
                        editing = false
                    }
                }
                if model.mutating || (!model.loaded && model.checking) { ProgressView().controlSize(.small) }
            }
        }
        .disabled(model.mutating)
    }

    private var nextStep: some View {
        let target = model.target
        return VStack(alignment: .leading, spacing: 10) {
            step(2, workerLabel("finishThere", ["os": target.platform]))
            Text(workerLabel(target.instructions)).font(.callout)
            if let invitation = model.invitation, invitation.target == target {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    let remaining = Int(ceil(invitation.deadline.timeIntervalSince(context.date)))
                    if remaining > 0 {
                        invitationDetails(invitation, seconds: remaining)
                    } else {
                        Text(workerLabel("pairCodeEnded")).foregroundStyle(.secondary)
                    }
                }
            } else {
                let note = model.invitation != nil ? "pairOptionsChanged" : (model.expired ? "pairCodeEnded" : "pairWaiting")
                Text(workerLabel(note)).font(.callout).foregroundStyle(.secondary)
                Text(workerLabel("tokenScopeNote")).font(.caption).foregroundStyle(.secondary)
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 14))
    }

    private func invitationDetails(_ invitation: AppleWorkerInvitation, seconds: Int) -> some View {
        VStack(alignment: .leading, spacing: 9) {
            Divider()
            LabeledContent(workerLabel("workerHost")) {
                Text(verbatim: invitation.address).font(.body.monospaced().weight(.medium))
                    .textSelection(.enabled).foregroundStyle(.primary)
            }
            HStack {
                Text(workerLabel("codeLabel")).font(.callout)
                Spacer(minLength: 6)
                Label(String(format: "%d:%02d", seconds / 60, seconds % 60), systemImage: "timer")
                    .font(.callout.monospacedDigit())
                    .foregroundStyle(seconds <= 30 ? Color.orange : Color.secondary)
            }
            Text(verbatim: "\(invitation.code.prefix(4)) \(invitation.code.suffix(4))")
                .font(.largeTitle.monospacedDigit().weight(.semibold)).tracking(2)
                .lineLimit(1).minimumScaleFactor(0.6)
                .accessibilityLabel(Text(verbatim: invitation.code.map(String.init).joined(separator: " ")))
                .privacySensitive()
                .accessibilityIdentifier("worker.pair.code")
            Text(workerLabel("tokenScopeNote")).font(.caption).foregroundStyle(.secondary)
            if invitation.target.os == "linux" {
                Text(verbatim: "nola worker --pair \(invitation.address) --model-source \(invitation.target.modelSource)")
                    .font(.callout.monospaced()).textSelection(.enabled)
            } else {
                Text(workerLabel("pairCompare")).font(.callout)
            }
            Text(workerLabel("workerPin")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
            Text(verbatim: invitation.fingerprint)
                .textSelection(.enabled).font(.caption.monospaced())
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var accessList: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(workerLabel("pairAccess")).font(.headline).accessibilityAddTraits(.isHeader)
            ForEach(model.entries) { entry in
                Divider()
                HStack(spacing: 12) {
                    Image(systemName: entry.bound ? "desktopcomputer" : "clock")
                        .foregroundStyle(.secondary).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: entry.node_id).font(.body.weight(.medium)).textSelection(.enabled)
                        Text([AppleWorkerTarget(os: entry.os).platform, workerLabel(entry.source + "Model"),
                              workerLabel(entry.bound ? "bound" : "awaitingPair")].joined(separator: " · "))
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 2)
                    Button(workerLabel("revokePair"), role: .destructive) { removing = entry }
                        .disabled(model.mutating || model.readFailed)
                        .accessibilityIdentifier("worker.pair.revoke")
                }
            }
        }
    }
}

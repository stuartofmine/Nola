// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

enum AppleWorkerPairingPresentation: Sendable, Equatable {
    case sheet
    case workspacePage
}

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
    var presentation: AppleWorkerPairingPresentation = .sheet
    var embeddedInScrollPage: Bool = false
    var onOpenVerifyTab: (() -> Void)? = nil
    var onOpenRelayTab: (() -> Void)? = nil
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    @Environment(\.dismiss) private var dismiss
    @State private var removing: AppleWorkerAccess?
    @State private var options = false
    @State private var editing = false
    @State private var pairMode = "lan"
    @State private var copiedRelayCmd = false
    @State private var copiedLinuxCmd = false

    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    private var relayLabel: AppleRelayText { AppleRelayText(locale) }
    private var isPage: Bool { presentation == .workspacePage }

    // Unified main-conversation typography scale for full-page workspace tabs (15.5pt prose / 15pt controls / 14pt code).
    private var titleFont: Font { isPage ? .system(size: 20, weight: .semibold) : .title3.bold() }
    private var stepTitleFont: Font { isPage ? .system(size: 16.5, weight: .semibold) : .headline }
    private var labelFont: Font { isPage ? .system(size: 15, weight: .semibold) : .subheadline.weight(.semibold) }
    private var bodyFont: Font { isPage ? .system(size: 15.5) : .subheadline }
    private var controlFont: Font { isPage ? .system(size: 15) : .callout }
    private var codeFont: Font { isPage ? .system(size: 14, design: .monospaced) : .callout.monospaced() }
    private var metaFont: Font { isPage ? .system(size: 13.5) : .caption }
    private var stepBadgeSize: CGFloat { isPage ? 26 : 23 }

    var body: some View {
        VStack(spacing: 0) {
            if !isPage {
                sheetHeader
                Divider()
            }
            if embeddedInScrollPage {
                pageContent(useTwoColumns: true)
            } else {
                GeometryReader { proxy in
                    let useTwoColumns = isPage && proxy.size.width >= 780
                    ScrollView {
                        pageContent(useTwoColumns: useTwoColumns)
                    }
                    .scrollDismissesKeyboard(.interactively)
                }
            }
        }
        #if os(macOS)
        .modifier(MacPresentationFrameModifier(isPage: isPage, embedded: embeddedInScrollPage))
        #else
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        #endif
        .interactiveDismissDisabled(!isPage && model.mutating)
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
        .onChange(of: model.relayInvitation?.deviceID) { _, _ in editing = false }
        .onDisappear { if !isPage { model.clear() } }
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

    private func pageContent(useTwoColumns: Bool) -> some View {
        VStack(alignment: .leading, spacing: isPage ? 22 : 18) {
            if isPage && !embeddedInScrollPage {
                workspacePageHeader
            }
            if model.readFailed || model.actionFailed {
                Label(workerLabel(model.readFailed ? "pairingsUnavailable" : "pairFailed"),
                      systemImage: "exclamationmark.triangle.fill")
                    .font(controlFont)
                    .foregroundStyle(Color("NolaDanger"))
                    .padding(12)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(Color("NolaDanger").opacity(0.09), in: RoundedRectangle(cornerRadius: 12))
            }

            if useTwoColumns {
                HStack(alignment: .top, spacing: 24) {
                    leftColumn
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                    rightColumn
                        .frame(maxWidth: .infinity, alignment: .topLeading)
                }
            } else {
                VStack(alignment: .leading, spacing: isPage ? 20 : 18) {
                    leftColumn
                    rightColumn
                }
            }

            if !model.entries.isEmpty {
                accessList
            }
        }
        .frame(maxWidth: isPage && !embeddedInScrollPage ? 1040 : .infinity, alignment: .leading)
        .padding(.horizontal, embeddedInScrollPage ? 0 : (isPage ? 28 : 20))
        .padding(.vertical, embeddedInScrollPage ? 0 : (isPage ? 24 : 20))
        .frame(maxWidth: .infinity, alignment: .center)
        .animation(.easeOut(duration: 0.16), value: model.invitation?.id)
        .animation(.easeOut(duration: 0.16), value: editing)
    }

    private var sheetHeader: some View {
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
    }

    private var workspacePageHeader: some View {
        HStack(alignment: .center, spacing: 14) {
            Image(systemName: "point.3.connected.trianglepath.dotted")
                .font(.system(size: 22, weight: .semibold))
                .foregroundStyle(.tint)
                .frame(width: 40, height: 40)
                .background(.tint.opacity(0.11), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 4) {
                Text(workerLabel("deviceSetup"))
                    .font(titleFont)
                    .foregroundStyle(.primary)
                    .accessibilityAddTraits(.isHeader)
                Text(workerLabel("setupIntro"))
                    .font(bodyFont)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 12)
            if let onOpenVerifyTab {
                Button { onOpenVerifyTab() } label: {
                    Label(workerLabel("title"), systemImage: "network")
                        .font(.system(size: 14, weight: .medium))
                }
                .controlSize(.large)
            }
            if let onOpenRelayTab {
                Button { onOpenRelayTab() } label: {
                    Label(relayLabel("title"), systemImage: "network.badge.shield.half.filled")
                        .font(.system(size: 14, weight: .medium))
                }
                .controlSize(.large)
            }
            Button { Task { await model.refresh() } } label: {
                Label(workerLabel("refresh"), systemImage: "arrow.clockwise")
                    .font(.system(size: 14, weight: .medium))
            }
            .controlSize(.large)
            .help(workerLabel("refresh"))
            .disabled(model.checking || model.mutating)
        }
    }

    private var supportsRelayWorkerAdmin: Bool {
        #if os(macOS)
        true
        #else
        false
        #endif
    }

    private var leftColumn: some View {
        VStack(alignment: .leading, spacing: isPage ? 16 : 14) {
            if supportsRelayWorkerAdmin {
                VStack(alignment: .leading, spacing: 8) {
                    Text(relayLabel("connectionMode"))
                        .font(labelFont)
                        .foregroundStyle(.primary)
                    Picker(relayLabel("connectionMode"), selection: $pairMode) {
                        Text(relayLabel("modeLan")).tag("lan")
                        Text(relayLabel("modeRelay")).tag("relay")
                    }
                    .pickerStyle(.segmented)
                    .controlSize(.large)
                    .labelsHidden()
                    .accessibilityIdentifier("worker.pair.mode")
                }
                .onChange(of: pairMode) { _, mode in
                    if mode == "relay" && model.draft.modelSource == "delegated" {
                        model.draft.modelSource = "host"
                    }
                }
            }
            if editing || (pairMode == "lan" && model.invitation == nil) || (pairMode == "relay" && model.relayInvitation == nil) {
                setup
            } else {
                activeInvitation
            }
        }
        .padding(isPage ? 20 : 0)
        .background {
            if isPage {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(Color.primary.opacity(0.035))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    )
            }
        }
    }

    @ViewBuilder
    private var rightColumn: some View {
        if !model.connectedName.isEmpty {
            HStack(spacing: 10) {
                Image(systemName: "checkmark.circle.fill")
                    .font(.system(size: 20))
                    .foregroundStyle(Color("NolaSuccess"))
                Text(workerLabel("pairComplete", ["name": model.connectedName]))
                    .foregroundStyle(Color("NolaSuccess"))
                    .font(stepTitleFont)
            }
            .padding(isPage ? 20 : 16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(Color("NolaSuccess").opacity(0.09), in: RoundedRectangle(cornerRadius: isPage ? 16 : 14))
        } else {
            nextStep
        }
    }

    private func step(_ number: Int, _ title: String) -> some View {
        HStack(spacing: 10) {
            Text(verbatim: String(number))
                .font(.system(size: isPage ? 14 : 13, weight: .bold))
                .frame(width: stepBadgeSize, height: stepBadgeSize)
                .foregroundStyle(.tint)
                .background(.tint.opacity(0.12), in: Circle())
            Text(title)
                .font(stepTitleFont)
                .foregroundStyle(.primary)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }

    private var modelSourceNoteText: String {
        if model.draft.modelSource == "worker" && model.draft.os == "windows" {
            return workerLabel("workerNoteWindows")
        }
        return workerLabel(model.draft.modelSource + "Note")
    }

    private func relayPrepStep2(_ target: AppleWorkerTarget) -> String {
        switch target.modelSource {
        case "worker":
            return target.os == "windows" ? relayLabel("workerPrep2WorkerWin") : relayLabel("workerPrep2WorkerUnix")
        case "delegated":
            return relayLabel("workerPrep2Delegated")
        default:
            return relayLabel("workerPrep2Host")
        }
    }

    private var activeInvitation: some View {
        let activeTarget: AppleWorkerTarget? = pairMode == "relay" ? model.relayInvitation?.target : model.invitation?.target
        return VStack(alignment: .leading, spacing: 12) {
            if let activeTarget {
                HStack(spacing: 12) {
                    Image(systemName: pairMode == "relay" ? "network.badge.shield.half.filled" : "desktopcomputer")
                        .font(.title3).foregroundStyle(.tint).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: activeTarget.name).font(stepTitleFont).foregroundStyle(.primary)
                        Text([activeTarget.platform, workerLabel(activeTarget.modelSource + "Model"),
                              workerLabel(activeTarget.capability + "Cap")].joined(separator: " · "))
                            .foregroundStyle(.primary.opacity(0.78)).font(bodyFont)
                    }
                    Spacer()
                    Button(workerLabel("editOptions")) { editing = true }
                        .controlSize(isPage ? .large : .regular)
                        .disabled(model.mutating)
                }
                .padding(14)
                .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: 12))
            }
        }
    }

    private var deviceSelector: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(workerLabel("pairDeviceOS"))
                .font(labelFont)
                .foregroundStyle(.primary)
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
    }

    private var sourcePicker: some View {
        HStack(spacing: 12) {
            Text(workerLabel("modelSource")).font(labelFont).foregroundStyle(.primary)
            Spacer(minLength: 4)
            Picker(workerLabel("modelSource"), selection: $model.draft.modelSource) {
                let choices = pairMode == "relay" ? ["host", "worker"] : ["host", "worker", "delegated"]
                ForEach(choices, id: \.self) { source in
                    Text(workerLabel(source + "Model")).tag(source)
                }
            }
            .labelsHidden()
            .pickerStyle(.menu)
            .controlSize(isPage ? .large : .regular)
        }
    }

    private var setup: some View {
        VStack(alignment: .leading, spacing: isPage ? 14 : 12) {
            step(1, workerLabel("pairHost"))
            deviceSelector
            sourcePicker
            Text(modelSourceNoteText)
                .font(bodyFont)
                .foregroundStyle(model.draft.modelSource == "delegated" ? Color("NolaWarning") : Color.primary.opacity(0.88))
                .fixedSize(horizontal: false, vertical: true)
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(
                    (model.draft.modelSource == "delegated" ? Color("NolaWarning").opacity(0.10) : Color.primary.opacity(0.045)),
                    in: RoundedRectangle(cornerRadius: 10)
                )
            DisclosureGroup(isExpanded: $options) {
                VStack(spacing: 12) {
                    LabeledContent(workerLabel("nodeIdLabel")) {
                        TextField(workerLabel("nodeIdLabel"), text: $model.draft.name, prompt: Text(verbatim: model.target.name))
                            .font(controlFont)
                            .textFieldStyle(.roundedBorder)
                            .autocorrectionDisabled()
                            .labelsHidden()
                            .frame(maxWidth: 260)
                    }
                    .font(controlFont)
                    LabeledContent(workerLabel("capLabel")) {
                        Picker(workerLabel("capLabel"), selection: $model.draft.capability) {
                            ForEach(["default", "gui", "headless"], id: \.self) { key in
                                Text(workerLabel(key + "Cap")).tag(key)
                            }
                        }
                        .labelsHidden()
                        .pickerStyle(.menu)
                        .controlSize(isPage ? .large : .regular)
                    }
                    .font(controlFont)
                }.padding(.top, 8)
            } label: {
                HStack(spacing: 8) {
                    Text(workerLabel("deviceOptions"))
                        .font(labelFont)
                    Spacer(minLength: 4)
                    Text(verbatim: "\(model.target.name) · \(workerLabel(model.draft.capability + "Cap"))")
                        .font(metaFont.weight(.medium))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            .disclosureGroupStyle(AppleFullRowDisclosureStyle(isCard: true))
            if model.nameInUse {
                Label(workerLabel("nameInUse"), systemImage: "exclamationmark.triangle")
                    .font(bodyFont)
                    .foregroundStyle(Color("NolaDanger"))
            }
            HStack(spacing: 10) {
                if pairMode == "relay" {
                    Button {
                        Task { await model.issueRelay() }
                    } label: {
                        Label(
                            relayLabel(model.relayInvitation == nil ? "pairWorker" : "reissueWorker"),
                            systemImage: model.relayInvitation == nil ? "network.badge.shield.half.filled" : "arrow.triangle.2.circlepath"
                        )
                        .font(.system(size: isPage ? 15 : 14, weight: .semibold))
                    }
                    #if os(macOS)
                    .buttonStyle(.nolaProminent)
                    #else
                    .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
                    #endif
                    .controlSize(.large)
                    .disabled(model.nameInUse)
                    .accessibilityIdentifier("worker.pair.issue_relay")
                } else {
                    Button {
                        Task { await model.issue() }
                    } label: {
                        Label(workerLabel(model.invitation == nil ? "mintToken" : "newPairCode"),
                              systemImage: model.invitation == nil ? "number" : "arrow.triangle.2.circlepath")
                        .font(.system(size: isPage ? 15 : 14, weight: .semibold))
                    }
                    #if os(macOS)
                    .buttonStyle(.nolaProminent)
                    #else
                    .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 14))
                    #endif
                    .controlSize(.large)
                    .disabled(!model.loaded || model.readFailed || model.nameInUse)
                    .accessibilityIdentifier("worker.pair.issue")
                }
                if editing, let activeTarget = (pairMode == "relay" ? model.relayInvitation?.target : model.invitation?.target) {
                    Button(workerLabel("workerCancel")) {
                        model.draft = activeTarget
                        editing = false
                    }
                    .controlSize(.large)
                }
                if model.mutating || (!model.loaded && model.checking) { ProgressView().controlSize(.small) }
            }
            .padding(.top, 2)
        }
        .disabled(model.mutating)
    }

    private var nextStep: some View {
        let target = model.target
        return VStack(alignment: .leading, spacing: isPage ? 14 : 12) {
            step(2, workerLabel("finishThere", ["os": target.platform]))
            if pairMode == "relay" {
                if let relay = model.relayInvitation, relay.target == target {
                    let cmd = target.os == "windows" ? relay.powershellCommand : relay.posixCommand
                    let shellTitle = target.os == "windows"
                        ? relayLabel("shellPowerShell")
                        : relayLabel("shellTerminal", ["os": target.platform])
                    VStack(alignment: .leading, spacing: 12) {
                        HStack(spacing: 8) {
                            Label(shellTitle, systemImage: "terminal")
                                .font(labelFont)
                                .foregroundStyle(.primary)
                            Spacer(minLength: 6)
                            Button {
                                #if os(macOS)
                                NSPasteboard.general.clearContents()
                                NSPasteboard.general.setString(cmd, forType: .string)
                                #elseif canImport(UIKit)
                                UIPasteboard.general.string = cmd
                                #endif
                                copiedRelayCmd = true
                                Task {
                                    try? await Task.sleep(for: .seconds(2))
                                    copiedRelayCmd = false
                                }
                            } label: {
                                Label(
                                    copiedRelayCmd ? relayLabel("copied") : relayLabel("copyCmd"),
                                    systemImage: copiedRelayCmd ? "checkmark" : "doc.on.doc"
                                )
                                .font(.system(size: isPage ? 14 : 13, weight: .semibold))
                            }
                            #if os(macOS)
                            .buttonStyle(.nolaProminent)
                            #else
                            .buttonStyle(NolaPrimaryButtonStyle(horizontalPadding: 12))
                            #endif
                            .controlSize(isPage ? .regular : .small)
                            .accessibilityIdentifier("worker.pair.copy_relay_cmd")
                        }
                        Text(verbatim: cmd)
                            .font(codeFont)
                            .foregroundStyle(.primary)
                            .textSelection(.enabled)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(14)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
                            .overlay(
                                RoundedRectangle(cornerRadius: 10)
                                    .strokeBorder(Color.primary.opacity(0.12), lineWidth: 1)
                            )
                        VStack(alignment: .leading, spacing: 8) {
                            Text(target.os == "windows" ? relayLabel("workerRunStep1Win") : relayLabel("workerRunStep1Unix", ["os": target.platform]))
                            Text(relayLabel("workerRunStep2"))
                            Text(relayLabel("workerRunStep3"))
                            if target.modelSource == "worker" {
                                Text(relayPrepStep2(target))
                                    .foregroundStyle(.primary)
                            }
                        }
                        .font(bodyFont)
                        .foregroundStyle(.primary.opacity(0.88))
                        .fixedSize(horizontal: false, vertical: true)
                    }
                } else {
                    if model.relayInvitation != nil {
                        Label(relayLabel("optionsChanged"), systemImage: "exclamationmark.circle.fill")
                            .font(labelFont)
                            .foregroundStyle(Color("NolaWarning"))
                            .fixedSize(horizontal: false, vertical: true)
                    } else {
                        Text(relayLabel("workerWaitingTitle"))
                            .font(labelFont)
                            .foregroundStyle(.primary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    VStack(alignment: .leading, spacing: 8) {
                        Text(relayLabel("workerPrep1", ["os": target.platform]))
                        Text(relayPrepStep2(target))
                        if target.os == "windows" {
                            Text(workerLabel("sandboxNote"))
                                .foregroundStyle(.secondary)
                        }
                    }
                    .font(bodyFont)
                    .foregroundStyle(.primary.opacity(0.88))
                    .fixedSize(horizontal: false, vertical: true)
                }
            } else {
                Text(workerLabel(target.instructions))
                    .font(labelFont)
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                if let invitation = model.invitation, invitation.target == target {
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        let remaining = Int(ceil(invitation.deadline.timeIntervalSince(context.date)))
                        if remaining > 0 {
                            invitationDetails(invitation, seconds: remaining)
                        } else {
                            Text(workerLabel("pairCodeEnded")).font(bodyFont).foregroundStyle(Color("NolaWarning"))
                        }
                    }
                } else {
                    let note = model.invitation != nil ? "pairOptionsChanged" : (model.expired ? "pairCodeEnded" : "pairWaiting")
                    Text(workerLabel(note)).font(bodyFont).foregroundStyle(.primary.opacity(0.86))
                        .fixedSize(horizontal: false, vertical: true)
                    Text(workerLabel("tokenScopeNote")).font(metaFont).foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(isPage ? 20 : 16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.primary.opacity(0.045), in: RoundedRectangle(cornerRadius: isPage ? 16 : 14))
        .overlay(RoundedRectangle(cornerRadius: isPage ? 16 : 14).strokeBorder(Color.primary.opacity(0.08), lineWidth: 1))
    }

    private func invitationDetails(_ invitation: AppleWorkerInvitation, seconds: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            Divider()
            LabeledContent(workerLabel("workerHost")) {
                Text(verbatim: invitation.address).font(codeFont.weight(.medium))
                    .textSelection(.enabled).foregroundStyle(.primary)
            }
            .font(controlFont)
            HStack {
                Text(workerLabel("codeLabel")).font(controlFont)
                Spacer(minLength: 6)
                Label(String(format: "%d:%02d", seconds / 60, seconds % 60), systemImage: "timer")
                    .font(controlFont.monospacedDigit())
                    .foregroundStyle(seconds <= 30 ? Color("NolaWarning") : Color.secondary)
            }
            Text(verbatim: "\(invitation.code.prefix(4)) \(invitation.code.suffix(4))")
                .font(.system(size: isPage ? 36 : 32, weight: .semibold, design: .monospaced)).tracking(2)
                .lineLimit(1).minimumScaleFactor(0.6)
                .accessibilityLabel(Text(verbatim: invitation.code.map(String.init).joined(separator: " ")))
                .privacySensitive()
                .accessibilityIdentifier("worker.pair.code")
            Text(workerLabel("tokenScopeNote")).font(metaFont).foregroundStyle(.secondary)
            if invitation.localOnly {
                Label(relayLabel("connections.share.worker.localOnly"), systemImage: "exclamationmark.triangle")
                    .font(bodyFont).foregroundStyle(Color("NolaWarning"))
                    .fixedSize(horizontal: false, vertical: true)
            }
            if invitation.target.os == "linux" {
                let linuxCmd = "nola worker --pair \(invitation.address) --model-source \(invitation.target.modelSource)"
                HStack(alignment: .top, spacing: 10) {
                    Text(verbatim: linuxCmd)
                        .font(codeFont).textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button {
                        #if os(macOS)
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(linuxCmd, forType: .string)
                        #else
                        UIPasteboard.general.string = linuxCmd
                        #endif
                        copiedLinuxCmd = true
                    } label: {
                        Image(systemName: copiedLinuxCmd ? "checkmark" : "doc.on.doc")
                            .foregroundStyle(copiedLinuxCmd ? Color("NolaSuccess") : Color.primary)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .help(copiedLinuxCmd ? relayLabel("copied") : relayLabel("copyCmd"))
                    .accessibilityLabel(copiedLinuxCmd ? relayLabel("copied") : relayLabel("copyCmd"))
                    .task(id: copiedLinuxCmd) {
                        guard copiedLinuxCmd else { return }
                        try? await Task.sleep(for: .seconds(1.8))
                        copiedLinuxCmd = false
                    }
                }
                .padding(12)
                .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 10))
            } else {
                Text(workerLabel("pairCompare")).font(bodyFont).fixedSize(horizontal: false, vertical: true)
            }
            Text(workerLabel("workerPin")).font(metaFont.weight(.medium)).foregroundStyle(.secondary)
            Text(verbatim: invitation.fingerprint)
                .textSelection(.enabled).font(codeFont)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var accessList: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(workerLabel("pairAccess")).font(stepTitleFont).accessibilityAddTraits(.isHeader)
            ForEach(model.entries) { entry in
                Divider()
                HStack(spacing: 12) {
                    Image(systemName: entry.bound ? "desktopcomputer" : "clock")
                        .font(.system(size: isPage ? 16 : 14))
                        .foregroundStyle(.secondary).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: entry.node_id).font(controlFont.weight(.medium)).textSelection(.enabled)
                        Text([AppleWorkerTarget(os: entry.os).platform, workerLabel(entry.source + "Model"),
                              workerLabel(entry.bound ? "bound" : "awaitingPair")].joined(separator: " · "))
                            .font(metaFont).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 2)
                    Button(workerLabel("revokePair"), role: .destructive) { removing = entry }
                        .font(isPage ? .system(size: 14, weight: .medium) : .callout)
                        .disabled(model.mutating || model.readFailed)
                        .accessibilityIdentifier("worker.pair.revoke")
                }
            }
        }
        .padding(isPage ? 20 : 0)
        .background {
            if isPage {
                RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(Color.primary.opacity(0.035))
                    .overlay(
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .strokeBorder(Color.primary.opacity(0.08), lineWidth: 1)
                    )
            }
        }
    }
}

#if os(macOS)
private struct MacPresentationFrameModifier: ViewModifier {
    let isPage: Bool
    var embedded: Bool = false

    func body(content: Content) -> some View {
        if embedded {
            content.frame(maxWidth: .infinity, alignment: .leading)
        } else if isPage {
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            content.frame(minWidth: 560, idealWidth: 620, minHeight: 560, idealHeight: 640)
        }
    }
}
#endif

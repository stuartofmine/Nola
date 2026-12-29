// SPDX-License-Identifier: AGPL-3.0-only
import SwiftUI

nonisolated struct MacWorkerInfo: Decodable, Equatable, Sendable {
    /// A grant refers to the exact local version the user reviewed. Never
    /// serialize the catalog itself or infer consent from a matching name.
    nonisolated struct Grant: Hashable, Sendable {
        let id: String
        let revision: Int64
    }

    nonisolated struct Bot: Decodable, Equatable, Identifiable, Sendable {
        let id, name, duty: String
        let revision: Int64
        let changed: Bool?
        var grant: Grant { Grant(id: id, revision: revision) }
    }

    let installed, enabled, running, connected: Bool
    let host, fingerprint, source, tasks: String?
    let slots, busy: Int?
    let desktop: Bool?
    let available_bots, shared_bots: [Bot]?
    let share_read_failed: Bool?

    func supportsSharing(tasks: String?) -> Bool {
        source == "worker" && (tasks == "models" || tasks == "all")
    }

    var stopped: Bool { installed && desktop == true && !enabled && !running && !connected }
    var canEditSharing: Bool { stopped && supportsSharing(tasks: tasks) && available_bots != nil && share_read_failed != true }

    var availableGrants: Set<Grant> {
        Set((available_bots ?? []).filter { $0.changed != true }.map(\.grant))
    }

    var approvedGrants: Set<Grant> {
        guard canEditSharing else { return [] }
        return Set((shared_bots ?? []).filter { $0.changed != true }.map(\.grant)).intersection(availableGrants)
    }

    func confirms(_ selection: Set<Grant>) -> Bool {
        let published = shared_bots ?? []
        return published.count == selection.count && published.allSatisfy { $0.changed != true && selection.contains($0.grant) }
    }

    func sharingPayload(_ selection: Set<Grant>) throws -> [[String: Any]] {
        guard selection.count <= 16, Set(selection.map(\.id)).count == selection.count,
              selection.isSubset(of: availableGrants) else { throw CocoaError(.coderInvalidValue) }
        return selection.sorted { $0.id < $1.id }.map { ["id": $0.id, "revision": $0.revision] }
    }

    static func request(_ action: String, data: Data? = nil, environment: MacAppEnvironment) async throws -> Self {
        try await withCheckedThrowingContinuation { continuation in
            DispatchQueue.global(qos: .userInitiated).async {
                continuation.resume(with: Result { try invoke(action, data: data, environment: environment) })
            }
        }
    }

    static func invoke(_ action: String, data: Data?, environment: MacAppEnvironment = .shared) throws -> MacWorkerInfo {
        let reply = try command(action, data: data, environment: environment)
        return try JSONDecoder().decode(Self.self, from: reply)
    }

    nonisolated struct Activity: Decodable, Equatable, Sendable {
        let connected: Bool
        let busy: Int
    }

    /// Only used when the Mac is a worker without a running Host. Skip
    /// process creation entirely on machines without a service heartbeat.
    static func activity(environment: MacAppEnvironment) async -> Activity? {
        await Task.detached(priority: .utility) {
            let heartbeat = environment.configDirectory.appendingPathComponent("worker-service/heartbeat.json")
            guard let values = try? heartbeat.resourceValues(forKeys: [.isRegularFileKey, .contentModificationDateKey]),
                  values.isRegularFile == true, let modified = values.contentModificationDate,
                  modified.timeIntervalSinceNow > -35 else { return nil as Activity? }
            let data = try? command("status", data: nil, environment: environment, activityOnly: true)
            return data.flatMap { try? JSONDecoder().decode(Activity.self, from: $0) }
        }.value
    }

    private static func command(_ action: String, data: Data?, environment: MacAppEnvironment, activityOnly: Bool = false) throws -> Data {
        guard let binary = MacAgentHostExecutableLocator.resolve() else { throw CocoaError(.fileNoSuchFile) }
        try environment.prepare()
        let process = Process(), input = Pipe(), output = Pipe()
        process.executableURL = binary
        process.environment = environment.launchAgentEnvironment(projectURL: environment.scratchWorkspaceURL)
        process.arguments = ["worker", action, "--desktop"] + (activityOnly ? ["--activity-only"] : data == nil ? [] : ["--stdin"])
        process.currentDirectoryURL = environment.scratchWorkspaceURL
        process.standardInput = input
        process.standardOutput = output
        process.standardError = FileHandle.nullDevice
        guard (data?.count ?? 0) <= 16_384 else { throw CocoaError(.fileReadTooLarge) }
        try process.run()
        let children = MacOwnedChildProcessRegistry.shared
        children.register(process)
        defer { children.unregister(process) }
        let deadline = DispatchWorkItem { [weak process] in
            if let process, process.isRunning { children.stop(process) }
        }
        DispatchQueue.global(qos: .utility).asyncAfter(
            deadline: .now() + (action == "status" || action == "preview" ? 15 : 60), execute: deadline
        )
        defer { deadline.cancel() }
        do {
            if let data { try input.fileHandleForWriting.write(contentsOf: data) }
            try input.fileHandleForWriting.close()
        } catch {
            try? input.fileHandleForWriting.close()
            children.stop(process)
            throw error
        }
        let reply = output.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else { throw CocoaError(.executableRuntimeMismatch) }
        return reply
    }
}

struct MacWorkerBotSelector: View {
    let info: MacWorkerInfo
    @Binding var selection: Set<MacWorkerInfo.Grant>
    @Environment(\.locale) private var locale
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }

    var body: some View {
        let available = info.available_bots ?? []
        let availableIDs = Set(available.map(\.id))
        let approved = info.shared_bots ?? []
        let changed = Set(approved.map(\.grant)).subtracting(info.approvedGrants)
        let changedIDs = Set(changed.map(\.id))
        LazyVStack(alignment: .leading, spacing: 10) {
            Text(workerLabel("shareBotsIntro"))
                .font(.body).foregroundStyle(.primary).fixedSize(horizontal: false, vertical: true)
            if available.isEmpty {
                Text(workerLabel("shareUnavailable")).font(.body)
            }
            if selection.count >= 16 {
                Label(workerLabel("shareLimit"), systemImage: "info.circle").font(.body)
            }
            ForEach(available) { bot in
                let selected = selection.contains(bot.grant)
                Toggle(isOn: Binding(get: { selection.contains(bot.grant) }, set: { value in
                    if value {
                        guard selection.count < 16 else { return }
                        selection.insert(bot.grant)
                    } else {
                        selection.remove(bot.grant)
                    }
                })) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(verbatim: bot.name).font(.body.weight(.medium))
                        if changedIDs.contains(bot.id) && !selected {
                            Label(workerLabel("shareChanged"), systemImage: "arrow.triangle.2.circlepath")
                                .font(.callout).foregroundStyle(.primary)
                        }
                        if !bot.duty.isEmpty {
                            Text(verbatim: bot.duty).font(.body).lineLimit(selected ? nil : 2)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        let edited = Date(timeIntervalSince1970: Double(bot.revision) / 1000)
                            .formatted(Date.FormatStyle(date: .abbreviated, time: .shortened).locale(locale))
                        Text(workerLabel("shareUpdated", ["time": edited]))
                            .font(.caption).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                            .help(bot.id + " · " + String(bot.revision))
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .contentShape(Rectangle())
                }
                .toggleStyle(.checkbox)
                .disabled(bot.changed == true || (!selected && selection.count >= 16))
                .privacySensitive()
                .accessibilityIdentifier("worker.receiver.bot." + bot.id)
            }
            ForEach(approved.filter { !availableIDs.contains($0.id) }) { bot in
                Label(bot.name + " · " + workerLabel("shareMissing"), systemImage: "exclamationmark.circle")
                    .font(.body).fixedSize(horizontal: false, vertical: true)
            }
        }
        .controlSize(.regular)
        .padding(.horizontal, MacRowDisclosureStyle.plainInset)
    }
}

struct MacWorkerSettings: View {
    var environment: MacAppEnvironment = .shared
    @Environment(\.locale) private var locale
    @Environment(\.scenePhase) private var scenePhase
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    @State private var status: MacWorkerInfo?
    @State private var preview: MacWorkerInfo?
    @State private var address = ""
    @State private var code = ""
    @State private var slots = 1
    @State private var scope = "models"
    @State private var busy = false
    @State private var checking = false
    @State private var readFailed = false
    @State private var revision = 0
    @State private var error = ""
    @State private var removing = false
    @State private var sharingExpanded = false
    @State private var shareDraft: Set<MacWorkerInfo.Grant>?
    private enum Field { case address, code }
    @FocusState private var focus: Field?

    private var ready: Bool {
        !busy && !readFailed && !address.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && code.count == 8
    }

    private func workerStatusLabel(_ info: MacWorkerInfo) -> String {
        if info.desktop == false { return workerLabel("workerManaged") }
        if info.connected { return workerLabel("workerOnline") }
        return workerLabel(info.enabled ? "workerWaiting" : "workerStopped")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 8) {
                Label(workerLabel("workerTitle"), systemImage: "desktopcomputer")
                    .font(.system(size: 16.5, weight: .semibold))
                if busy { ProgressView().controlSize(.small) }
            }
            if let status {
                Group {
                    if status.installed {
                        installed(status)
                    } else if let preview {
                        proposal(preview)
                    } else {
                        entry
                    }
                }
                .disabled(busy || readFailed)
            } else if !readFailed {
                HStack { ProgressView().controlSize(.small); Text(workerLabel("workerTitle")).foregroundStyle(.secondary) }
            }
            if readFailed || !error.isEmpty {
                HStack {
                    let message = readFailed ? workerLabel("workerCheckFailed") : workerLabel(error)
                    Label(message, systemImage: "exclamationmark.triangle")
                        .font(.callout).foregroundStyle(MacDesignColor.danger).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 6)
                    if readFailed || error == "shareFailed" {
                        Button(workerLabel("refresh")) { Task { await refresh() } }.disabled(checking || busy)
                    }
                }
            }
        }
        .font(.system(size: 15))
        .foregroundStyle(.primary)
        .controlSize(.large)
        .animation(MacDesignTokens.Motion.reveal, value: preview != nil)
        .confirmationDialog(workerLabel("workerRemove"), isPresented: $removing, titleVisibility: .visible) {
            Button(workerLabel("workerRemove"), role: .destructive) { Task { await perform("uninstall") } }
            Button(workerLabel("workerCancel"), role: .cancel) {}
        } message: {
            Text(workerLabel("removeWarning"))
        }
        .task(id: scenePhase) {
            if scenePhase != .active {
                if status == nil { await refresh() }
                return
            }
            while !Task.isCancelled {
                if !removing && preview == nil { await refresh() }
                do { try await Task.sleep(for: .seconds(pollInterval)) }
                catch { return }
            }
        }
        .onDisappear { code = ""; preview = nil; resetSharing() }
    }

    private var pollInterval: Int {
        if readFailed { return 5 }
        if status?.enabled == true { return status?.connected == true ? 10 : 3 }
        return 30
    }

    private var pairingPath: String {
        let relayLabel = AppleRelayText(locale)
        return [relayLabel("connections.tabTitle"), relayLabel("connections.nav.workerPairing"),
                relayLabel("connections.share.kind.workerTitle")].joined(separator: " → ")
    }

    private var entry: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text(workerLabel("workerIntro", ["path": pairingPath])).fixedSize(horizontal: false, vertical: true)
            VStack(alignment: .leading, spacing: 6) {
                Text(workerLabel("workerHost")).fontWeight(.semibold)
                TextField(workerLabel("workerHost"), text: $address, prompt: Text(verbatim: "192.168.1.2:42351"))
                    .labelsHidden()
                    .font(.system(size: 15, design: .monospaced))
                    .focused($focus, equals: .address)
                    .onSubmit { focus = .code }
                    .onChange(of: address) { _, value in
                        if value.count > 128 { address = String(value.prefix(128)) }
                    }
                    .accessibilityIdentifier("worker.receiver.address")
            }
            VStack(alignment: .leading, spacing: 6) {
                Text(workerLabel("codeLabel")).fontWeight(.semibold)
                SecureField(workerLabel("codeLabel"), text: $code, prompt: Text(verbatim: "0000 0000"))
                    .labelsHidden()
                    .monospacedDigit()
                    .focused($focus, equals: .code)
                    .onChange(of: code) { _, value in
                        code = String(value.lazy.filter { $0.isASCII && $0.isNumber }.prefix(8))
                    }
                    .onSubmit { if ready { Task { await perform("preview") } } }
                    .accessibilityIdentifier("worker.receiver.code")
            }
            Button(workerLabel("reviewPair")) { Task { await perform("preview") } }
                .buttonStyle(.nolaProminent)
                .disabled(!ready)
                .accessibilityIdentifier("worker.receiver.preview")
        }
        .textFieldStyle(.roundedBorder)
    }

    private var cancelButton: some View {
        Button(workerLabel("workerCancel")) {
            resetSharing()
            preview = nil
            code = ""
            error = ""
        }.buttonStyle(MacActionButtonStyle())
    }

    @ViewBuilder
    private func installed(_ info: MacWorkerInfo) -> some View {
        Toggle(isOn: Binding(get: { info.enabled }, set: { value in
            Task { await perform(value ? "start" : "stop") }
        })) {
            Label(workerStatusLabel(info), systemImage: info.connected ? "checkmark.circle.fill" : "network")
                .foregroundStyle(info.connected ? MacDesignColor.success : Color.primary)
        }
        .toggleStyle(.macSwitch)
        .disabled(info.desktop != true || shareDraft != nil)
        if let source = info.source {
            connection(info, source: source)
            LabeledContent(workerLabel("taskScope"), value: workerLabel(
                info.tasks == "models" ? "modelsOnly" : info.tasks == "commands" ? "commandsOnly" : "bothTasks"
            ))
            LabeledContent(workerLabel("workerSlots"), value: String(info.slots ?? 1))
        }
        if info.desktop == true {
            if info.supportsSharing(tasks: info.tasks) {
                if info.canEditSharing {
                    sharingEditor(info)
                } else if let approved = info.shared_bots {
                    sharingSummary(approved, stopped: info.stopped)
                }
                if info.share_read_failed == true { sharingRetry(proposal: false) }
            }
            Button(workerLabel("workerRemove"), role: .destructive) { removing = true }
        }
    }

    private func sharingRetry(proposal: Bool) -> some View {
        HStack {
            Label(workerLabel("shareReadFailed"), systemImage: "exclamationmark.triangle")
                .font(.body).fixedSize(horizontal: false, vertical: true)
            Spacer()
            Button(workerLabel("refresh")) {
                Task {
                    if proposal { await perform("preview") }
                    else { await refresh() }
                }
            }
            .disabled(checking || busy)
            .accessibilityIdentifier("worker.receiver.bots.retry")
        }
    }

    private func sharedBotRow(_ bot: MacWorkerInfo.Bot, notice: String? = nil) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 3) {
                Text(verbatim: bot.name).fontWeight(.medium)
                if let notice { Text(notice) }
            }
        } icon: {
            Image(systemName: notice == nil ? "checkmark.circle" : "exclamationmark.circle")
        }
        .font(.body)
        .fixedSize(horizontal: false, vertical: true)
    }

    private func sharingSummary(_ approved: [MacWorkerInfo.Bot], stopped: Bool) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(workerLabel("shareBots"), systemImage: "person.2")
                .font(.body.weight(.medium))
            if approved.isEmpty {
                Text(workerLabel("shareNone")).font(.body)
            }
            ForEach(approved) { bot in
                sharedBotRow(bot, notice: bot.changed == true ? workerLabel("shareChanged") : nil)
            }
            if !stopped {
                Text(workerLabel("shareStopHint"))
                    .font(.body).fixedSize(horizontal: false, vertical: true)
            } else if shareDraft != nil {
                cancelSharingEdits
            }
        }
        .accessibilityIdentifier("worker.receiver.approved")
    }

    private func sharingEditor(_ info: MacWorkerInfo) -> some View {
        let approved = info.approvedGrants
        let selected = shareDraft ?? approved
        let retired = (info.shared_bots ?? []).filter { !approved.contains($0.grant) }
        let selection = Binding<Set<MacWorkerInfo.Grant>>(
            get: { shareDraft ?? approved },
            set: { value in
                shareDraft = value == approved ? nil : value
                if error == "shareFailed" || error == "shareChanged" { error = "" }
            }
        )
        return VStack(alignment: .leading, spacing: 10) {
            DisclosureGroup(isExpanded: $sharingExpanded) {
                MacWorkerBotSelector(info: info, selection: selection)
            } label: {
                Label(workerLabel("shareBots"), systemImage: "person.2").font(.body.weight(.medium))
                Spacer(minLength: 4)
                Text(selected.isEmpty ? workerLabel("shareNone") : "\(selected.count) / 16")
                    .font(.callout.monospacedDigit()).foregroundStyle(.secondary)
            }
            .disclosureGroupStyle(MacRowDisclosureStyle(toggleIdentifier: "worker.receiver.bots", isPlain: true))
            if !sharingExpanded {
                let names = (info.available_bots ?? []).filter { selected.contains($0.grant) }.map(\.name)
                if !names.isEmpty {
                    Text(verbatim: names.joined(separator: " · ")).font(.body)
                        .fixedSize(horizontal: false, vertical: true)
                }
                let selectedIDs = Set(selected.map(\.id))
                ForEach(retired.filter { !selectedIDs.contains($0.id) }) { bot in
                    let available = info.available_bots?.contains { $0.id == bot.id } == true
                    sharedBotRow(bot, notice: workerLabel(available ? "shareChanged" : "shareMissing"))
                }
            }
            if info.canEditSharing && (shareDraft != nil || (!retired.isEmpty && sharingExpanded)) {
                HStack {
                    Spacer()
                    if shareDraft != nil { cancelSharingEdits }
                    Button(workerLabel("shareSave")) { Task { await perform("share") } }
                        .buttonStyle(.nolaProminent)
                        .accessibilityIdentifier("worker.receiver.bots.save")
                }
            }
        }
    }

    private var cancelSharingEdits: some View {
        Button(workerLabel("workerCancel")) {
            shareDraft = nil
            error = ""
        }
        .accessibilityIdentifier("worker.receiver.bots.cancel")
    }

    private func resetSharing() {
        shareDraft = nil
        sharingExpanded = false
    }

    @ViewBuilder
    private func connection(_ info: MacWorkerInfo, source: String) -> some View {
        LabeledContent(workerLabel("workerHost")) {
            Text(verbatim: info.host ?? "").font(.body.monospaced()).textSelection(.enabled)
        }
        LabeledContent(workerLabel("modelSource"), value: workerLabel(source + "Model"))
        VStack(alignment: .leading, spacing: 6) {
            Label(workerLabel("workerPin"), systemImage: "lock.shield")
                .font(.callout.weight(.semibold))
            Text(verbatim: info.fingerprint ?? "").font(.system(size: 14, design: .monospaced))
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("worker.receiver.fingerprint")
            if preview != nil {
                Text(workerLabel("checkPin")).font(.body)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }.padding(.vertical, 3)
    }

    @ViewBuilder
    private func proposal(_ info: MacWorkerInfo) -> some View {
        if let source = info.source {
            connection(info, source: source)
            Picker(workerLabel("taskScope"), selection: $scope) {
                Text(workerLabel("modelsOnly")).tag("models")
                Text(workerLabel("commandsOnly")).tag("commands")
                Text(workerLabel("bothTasks")).tag("all")
            }
            .onChange(of: scope) { _, value in
                if !info.supportsSharing(tasks: value) { resetSharing() }
            }
            Stepper(value: $slots, in: 1...32) {
                LabeledContent(workerLabel("workerSlots"), value: String(slots))
            }
            VStack(alignment: .leading, spacing: 6) {
                if scope != "commands" {
                    Text(workerLabel(source + "Note"))
                        .foregroundStyle(.primary)
                        .padding(source == "delegated" ? 10 : 0)
                        .background(MacDesignColor.warning.opacity(source == "delegated" ? 0.12 : 0), in: RoundedRectangle(cornerRadius: 10))
                }
                Text(workerLabel("workerAuto")).foregroundStyle(.primary)
            }.font(.body).fixedSize(horizontal: false, vertical: true)
            if info.supportsSharing(tasks: scope) {
                if info.share_read_failed == true { sharingRetry(proposal: true) }
                else if info.available_bots != nil { sharingEditor(info) }
            }
            HStack {
                Spacer()
                cancelButton
                Button(workerLabel("workerEnable")) { Task { await perform("install") } }
                    .buttonStyle(.nolaProminent)
                    .accessibilityIdentifier("worker.receiver.install")
            }
        }
    }

    private func refresh() async {
        guard !checking && !busy else { return }
        let current = revision
        checking = true
        defer { if current == revision { checking = false } }
        do {
            let next = try await MacWorkerInfo.request("status", environment: environment)
            guard current == revision else { return }
            if error == "shareFailed" { error = "" }
            if let status, status.fingerprint != next.fingerprint || status.stopped != next.stopped
                || status.source != next.source || status.tasks != next.tasks
                || status.shared_bots?.map(\.grant) != next.shared_bots?.map(\.grant) {
                if shareDraft != nil { error = "shareFailed" }
                resetSharing()
            } else if next.canEditSharing, let draft = shareDraft, !draft.isSubset(of: next.availableGrants) {
                // An edit on another page can retire a grant mid-selection.
                // Never substitute a new revision or reselect a removed Bot.
                shareDraft = draft.intersection(next.availableGrants)
                sharingExpanded = true
                error = "shareChanged"
            }
            if status != next { status = next }
            readFailed = false
            if next.installed {
                code = ""
                preview = nil
                if error == "workerStartFailed" && next.connected { error = "" }
            }
        } catch {
            if current == revision { readFailed = true }
        }
    }

    private func saveSharing() async throws {
        guard let status, status.canEditSharing,
              let fingerprint = status.fingerprint, fingerprint.count == 64, fingerprint.allSatisfy(\.isHexDigit)
        else { throw CocoaError(.coderInvalidValue) }
        let selection = shareDraft ?? status.approvedGrants
        let fields: [String: Any] = [
            "fingerprint": fingerprint, "share_bots": try status.sharingPayload(selection)
        ]
        let payload = try JSONSerialization.data(withJSONObject: fields)
        let result = try await MacWorkerInfo.request("share", data: payload, environment: environment)
        guard result.stopped, result.fingerprint == fingerprint, result.shared_bots != nil,
              result.confirms(selection)
        else { throw URLError(.badServerResponse) }
        self.status = result
        shareDraft = nil
    }

    private func perform(_ action: String) async {
        guard !busy && !readFailed, action != "start" || shareDraft == nil else { return }
        let pairing = action == "preview" || action == "install"
        guard !pairing || ready, action != "install" || preview != nil else { return }
        revision += 1
        checking = false
        busy = true
        error = ""
        defer { busy = false }
        do {
            if action == "share" {
                try await saveSharing()
                return
            }
            let payload: Data?
            var grants = Set<MacWorkerInfo.Grant>()
            if pairing {
                var fields: [String: Any] = [
                    "address": address.trimmingCharacters(in: .whitespacesAndNewlines), "code": code,
                    "fingerprint": preview?.fingerprint ?? "", "source": preview?.source ?? "",
                    "tasks": scope, "slots": slots
                ]
                if action == "install", let preview, preview.supportsSharing(tasks: scope), preview.available_bots != nil {
                    grants = shareDraft ?? []
                    fields["share_bots"] = try preview.sharingPayload(grants)
                }
                payload = try JSONSerialization.data(withJSONObject: fields)
            } else {
                payload = nil
            }
            let result = try await MacWorkerInfo.request(action, data: payload, environment: environment)
            if action == "preview" {
                guard let pin = result.fingerprint, pin.count == 64, pin.allSatisfy(\.isHexDigit),
                      let source = result.source, ["worker", "host", "delegated"].contains(source),
                      result.host?.isEmpty == false else { throw URLError(.badServerResponse) }
                guard !code.isEmpty else { return }
                resetSharing()
                preview = result
                slots = result.slots ?? 1
                scope = "models"
                return
            }
            status = result
            resetSharing()
            if action == "install" {
                let expectedFingerprint = preview?.fingerprint
                preview = nil
                code = ""
                guard result.installed, result.fingerprint == expectedFingerprint, result.confirms(grants) else {
                    error = "shareFailed"
                    return
                }
                do { status = try await MacWorkerInfo.request("start", environment: environment) }
                catch { self.error = "workerStartFailed" }
            }
        } catch {
            if pairing {
                resetSharing()
                preview = nil
                code = ""
                focus = .code
                self.error = action == "preview" ? "workerPreviewFailed" : "workerInstallFailed"
            } else if action == "share" {
                self.error = "shareFailed"
            } else {
                self.error = "workerChangeFailed"
            }
        }
    }
}

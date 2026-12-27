// SPDX-License-Identifier: Apache-2.0
import SwiftUI

nonisolated struct MacWorkerInfo: Decodable, Equatable, Sendable {
    let installed, enabled, running, connected: Bool
    let host, fingerprint, source, tasks: String?
    let slots, busy: Int?
    let desktop: Bool?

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
                        .font(.callout).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 6)
                    if readFailed {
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
        .onDisappear { code = ""; preview = nil }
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
                .foregroundStyle(info.connected ? Color.green : Color.primary)
        }
        .toggleStyle(.macSwitch)
        .disabled(info.desktop != true)
        if let source = info.source {
            connection(info, source: source)
            LabeledContent(workerLabel("taskScope"), value: workerLabel(
                info.tasks == "models" ? "modelsOnly" : info.tasks == "commands" ? "commandsOnly" : "bothTasks"
            ))
            LabeledContent(workerLabel("workerSlots"), value: String(info.slots ?? 1))
        }
        if info.desktop == true {
            Button(workerLabel("workerRemove"), role: .destructive) { removing = true }
        }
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
            Stepper(value: $slots, in: 1...32) {
                LabeledContent(workerLabel("workerSlots"), value: String(slots))
            }
            VStack(alignment: .leading, spacing: 6) {
                if scope != "commands" {
                    Text(workerLabel(source + "Note"))
                        .foregroundStyle(.primary)
                        .padding(source == "delegated" ? 10 : 0)
                        .background(Color.orange.opacity(source == "delegated" ? 0.12 : 0), in: RoundedRectangle(cornerRadius: 10))
                }
                Text(workerLabel("workerAuto")).foregroundStyle(.primary)
            }.font(.body).fixedSize(horizontal: false, vertical: true)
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

    private func perform(_ action: String) async {
        guard !busy && !readFailed else { return }
        let pairing = action == "preview" || action == "install"
        guard !pairing || ready, action != "install" || preview != nil else { return }
        revision += 1
        checking = false
        busy = true
        error = ""
        defer { busy = false }
        do {
            let payload: Data? = pairing ? try JSONSerialization.data(withJSONObject: [
                "address": address.trimmingCharacters(in: .whitespacesAndNewlines), "code": code,
                "fingerprint": preview?.fingerprint ?? "", "source": preview?.source ?? "",
                "tasks": scope, "slots": slots
            ]) : nil
            let result = try await MacWorkerInfo.request(action, data: payload, environment: environment)
            if action == "preview" {
                guard let pin = result.fingerprint, pin.count == 64, pin.allSatisfy(\.isHexDigit),
                      let source = result.source, ["worker", "host", "delegated"].contains(source),
                      result.host?.isEmpty == false else { throw URLError(.badServerResponse) }
                guard !code.isEmpty else { return }
                preview = result
                slots = result.slots ?? 1
                scope = "models"
                return
            }
            status = result
            if action == "install" {
                preview = nil
                code = ""
                do { status = try await MacWorkerInfo.request("start", environment: environment) }
                catch { self.error = "workerStartFailed" }
            }
        } catch {
            if pairing {
                preview = nil
                code = ""
                focus = .code
                self.error = action == "preview" ? "workerPreviewFailed" : "workerInstallFailed"
            } else {
                self.error = "workerChangeFailed"
            }
        }
    }
}

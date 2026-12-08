// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Defines the native macOS application lifecycle, windows, menus, and global settings.

import SwiftUI
import UserNotifications
import AppKit
import Darwin
import ServiceManagement

enum MacHostURLDraftEdit {
    static func apply(
        newURL: String,
        hostURL: inout String,
        hostToken: inout String,
        hostExpectedID: inout String,
        importedHostOrigin: inout URL?
    ) -> Bool {
        guard newURL != hostURL else { return false }
        if let origin = importedHostOrigin,
           AppleHostConnectionSetup.endpoint(newURL).map({ AppleHostConnectionSetup.sameOrigin($0, origin) }) != true {
            // A setup link authorizes this token for its original host only.
            hostToken = ""
            importedHostOrigin = nil
            hostExpectedID = ""
        }
        hostURL = newURL
        return true
    }
}

private func macSettingsText(_ key: String, _ fallback: String) -> String {
    let keyed = Bundle.main.localizedString(forKey: key, value: nil, table: nil)
    guard keyed == key else { return keyed }
    let serverCenter = Bundle.main.localizedString(
        forKey: key,
        value: nil,
        table: "ServerCenter"
    )
    guard serverCenter == key else { return serverCenter }
    return Bundle.main.localizedString(forKey: fallback, value: fallback, table: nil)
}

@MainActor
private enum MacBackgroundGoalRunner {
    static func run(sessionIDs: Set<String>) async -> Bool {
        var succeeded = true
        for sessionID in sessionIDs.sorted() {
            do {
                try await run(sessionID: sessionID)
            } catch {
                succeeded = false
                Logger.shared.log(
                    .error,
                    "MacBackgroundGoal",
                    "Scheduled Goal continuation failed",
                    metadata: [
                        "conversation": String(sessionID.prefix(12)),
                        "error": error.localizedDescription,
                    ]
                )
            }
        }
        return succeeded
    }

    private static func run(sessionID: String) async throws {
        let repository = MacCanonicalConversationRepository(store: MacApplicationPort.shared)
        guard var archive = try repository.load(conversationID: sessionID) else {
            throw failure("The scheduled Goal conversation is unavailable.")
        }
        let goal = try loadGoalControl(
            sessionID: sessionID,
            repository: repository
        )
        let workspace = MacSecurityScopedBookmarkStore.shared.restoreWorkspace(
            conversationID: sessionID
        ) ?? MacAppEnvironment.shared.scratchWorkspaceURL
        // A wake supplies only Goal identity. The native Host restores the
        // committed model/policy/vault binding; current model selection is not
        // a continuation authority.
        var request = try MacLocalAgentRunRequest(
            conversationID: sessionID,
            prompt: "",
            projectURL: workspace,
            attachmentURLs: [],
            inputOrigin: "scheduled_action"
        )
        request.goalWakeID = goal.id
        var terminalFailure: String?
        var reachedSuccessfulTerminal = false
        let stream = await MacAgentHostRuntime.shared.run(request)
        for try await event in stream {
            if event.detail == "external_session_started",
               let eventBackend = event.title,
               !event.text.isEmpty {
                var updated = archive.conversation
                var sessions = updated.externalExecutionSessionIDs ?? [:]
                sessions[eventBackend] = event.text
                updated.externalExecutionSessionIDs = sessions
                archive = MacStoredConversation(
                    conversation: updated,
                    messages: archive.messages,
                    knowledge: archive.knowledge
                )
                try repository.saveMetadata(
                    conversation: updated,
                    knowledge: nil
                )
            }
            if event.kind == .finished {
                reachedSuccessfulTerminal = true
                terminalFailure = nil
            } else if event.kind == .failed || event.kind == .cancelled {
                terminalFailure = event.detail ?? event.text
            }
        }
        if let terminalFailure {
            throw failure(terminalFailure)
        }
        if !reachedSuccessfulTerminal {
            Logger.shared.log(
                .info,
                "MacBackgroundGoal",
                "Scheduled Goal continuation slice ended cleanly",
                metadata: ["conversation": String(sessionID.prefix(12))]
            )
            return
        }
        Logger.shared.log(
            .info,
            "MacBackgroundGoal",
            "Scheduled Goal continuation completed",
            metadata: ["conversation": String(sessionID.prefix(12))]
        )
    }

    private static func selectedModelID(_ selectionID: String?) -> String? {
        MacChatModelOption.parse(selectionID)?.modelID
    }

    private static func loadGoalControl(
        sessionID: String,
        repository: MacCanonicalConversationRepository
    ) throws
        -> (id: String, objective: String, constraints: [String]) {
        guard let session = try repository.sessionProjection(conversationID: sessionID) else {
            throw failure("The scheduled Goal session is unavailable.")
        }
        guard let projection = try JSONSerialization.jsonObject(
            with: session.goalProjection
        ) as? [String: Any],
              let active = projection["active"] as? [String: Any],
              let id = active["id"] as? String, !id.isEmpty,
              let objective = active["objective"] as? String,
              !objective.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw failure("The scheduled Goal is not active.")
        }
        return (
            id, objective,
            active["constraints"] as? [String] ?? []
        )
    }

    private static func failure(_ message: String) -> NSError {
        NSError(
            domain: "NolaMac.BackgroundGoal",
            code: 1,
            userInfo: [NSLocalizedDescriptionKey: message]
        )
    }
}

@MainActor
final class NolaMacApplicationDelegate: NSObject, NSApplicationDelegate {
    func applicationWillFinishLaunching(_ notification: Notification) {
        AppleAppearancePreference.applyToApplication()
    }

    func applicationWillTerminate(_ notification: Notification) {
        // stopAll also owns the managed sharing server during application exit.
        MacMLXOpenAIService.shared.stop()
        MacApplicationServiceSupervisor.shared.stopOwnedProcesses()
        MacOwnedChildProcessRegistry.shared.stopAll()
        if ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] == nil {
            MacChromeMessagingService.shared.stop()
        }
    }
}

@main
struct NolaMacApp: App {
    @NSApplicationDelegateAdaptor(NolaMacApplicationDelegate.self)
    private var applicationDelegate
    private let conversationRepository: MacCanonicalConversationRepository
    private let localAgentRuntime: any MacLocalAgentRuntime
    private let remoteHost: MacRemoteHostService
    private let inspectorDependencies: MacInspectorDependencies

    init() {
        // Chrome launches this executable as a Native Messaging adapter, not
        // as an interactive application. Dispatch before constructing any
        // canonical repositories, agent runtimes or startup integrations.
        // Browser transport must not depend on the chat service opening its
        // Store successfully, and must not recursively warm up the bridge.
        if CommandLine.arguments.contains("--nola-chrome-native-host") {
            NSApplication.shared.setActivationPolicy(.prohibited)
            exit(MacChromeNativeHostProcess.run())
        }
        if CommandLine.arguments.contains("--nola-register-background-scheduler") {
            NSApplication.shared.setActivationPolicy(.prohibited)
            MacBackgroundSchedulerService.registerIfNeeded()
            switch MacBackgroundSchedulerService.status {
            case .enabled, .requiresApproval:
                exit(0)
            case .notRegistered, .notFound:
                exit(1)
            @unknown default:
                exit(1)
            }
        }
        if CommandLine.arguments.contains("--nola-background-scheduler-tick") {
            NSApplication.shared.setActivationPolicy(.prohibited)
            guard let hostURL = Bundle.main.url(forAuxiliaryExecutable: "nola-runtime") else {
                exit(127)
            }
            let process = Process()
            process.executableURL = hostURL
            process.arguments = ["scheduler", "tick"]
            process.environment = MacAppEnvironment.shared.launchAgentEnvironment(
                projectURL: MacAppEnvironment.shared.scratchWorkspaceURL
            )
            do {
                try process.run()
                process.waitUntilExit()
                exit(process.terminationStatus)
            } catch {
                NSLog("Nola background scheduler tick failed: %@", error.localizedDescription)
                exit(126)
            }
        }
        conversationRepository = MacCanonicalConversationRepository(store: MacApplicationPort.shared)
        localAgentRuntime = MacAgentHostRuntime.shared
        remoteHost = MacRemoteHostService.shared
        inspectorDependencies = MacInspectorDependencies(
            dataRegistry: MacDataSourceRegistry.shared,
            platformData: MacPlatformDataService.shared,
            webSources: MacWebSourceStore.shared,
            chromeMessaging: MacChromeMessagingService.shared
        )
        MacDebugLoggingConfiguration.apply()
        if !MacProcessRuntimePolicy.isRunningTests,
           UserDefaults.standard.bool(forKey: MacManagedNolaServer.enabledKey),
           ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] == nil {
            Task { @MainActor in
                guard UserDefaults.standard.bool(forKey: MacManagedNolaServer.enabledKey) else { return }
                await MacManagedNolaServer.shared.start()
            }
        }
        if !MacProcessRuntimePolicy.isRunningTests,
           ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] == nil {
            Task.detached(priority: .utility) {
                do {
                    try MacChromeMessagingService.shared.ensureStarted()
                } catch {
                    await Logger.shared.log(
                        "Chrome bridge warm-up failed",
                        level: .debug,
                        category: "MacChromeBridge",
                        metadata: ["error": error.localizedDescription]
                    )
                }
            }
        }
        Logger.shared.log(
            .info,
            "MacAppLifecycle",
            "Mac application runtime started",
            metadata: [
                "debugLogging": MacDebugLoggingConfiguration.isEnabled() ? "enabled" : "disabled",
                "runtime": MacProcessRuntimePolicy.allowsPersistentBackgroundSchedulerRegistration
                    ? "installed"
                    : "development",
            ]
        )
        if CommandLine.arguments.contains("--nola-background-scheduler-run") {
            NSApplication.shared.setActivationPolicy(.prohibited)
            let automationOccurrences: [MacAutomationOccurrence] = {
                guard let marker = CommandLine.arguments.firstIndex(of: "--automation-occurrences"),
                      CommandLine.arguments.indices.contains(marker + 1) else { return [] }
                return CommandLine.arguments[marker + 1]
                    .split(separator: ",")
                    .compactMap { raw in
                        let fields = raw.split(separator: "@", maxSplits: 1)
                        guard fields.count == 2,
                              let id = UUID(uuidString: String(fields[0])),
                              let seconds = Int64(fields[1]) else { return nil }
                        return MacAutomationOccurrence(
                            automationID: id,
                            occurrenceKey: "scheduled:\(seconds)",
                            trigger: "schedule",
                            scheduledForMs: seconds * 1_000
                        )
                    }
            }()
            let refreshWebSources = CommandLine.arguments.contains("--refresh-web-sources")
            let goalSessionIDs: Set<String> = {
                guard let marker = CommandLine.arguments.firstIndex(of: "--goal-session-ids"),
                      CommandLine.arguments.indices.contains(marker + 1) else { return [] }
                return Set(CommandLine.arguments[marker + 1]
                    .split(separator: ",")
                    .map(String.init)
                    .filter { !$0.isEmpty })
            }()
            Task { @MainActor in
                var succeeded = true
                if refreshWebSources {
                    let store = MacWebSourceStore.shared
                    await store.refreshDueSources()
                    succeeded = succeeded && store.errorMessage == nil
                }
                succeeded = await MacAutomationStore.shared.runScheduledAutomations(
                    occurrences: automationOccurrences
                ) && succeeded
                succeeded = await MacBackgroundGoalRunner.run(sessionIDs: goalSessionIDs)
                    && succeeded
                exit(succeeded ? 0 : 1)
            }
            return
        }
        if let marker = CommandLine.arguments.firstIndex(of: "--nola-background-refresh-web-source"),
           CommandLine.arguments.indices.contains(marker + 1),
           let sourceID = UUID(uuidString: CommandLine.arguments[marker + 1]) {
            NSApplication.shared.setActivationPolicy(.prohibited)
            Task { @MainActor in
                let store = MacWebSourceStore.shared
                guard let source = store.sources.first(where: { $0.id == sourceID }) else {
                    exit(2)
                }
                await store.refresh(source, synchronizeSchedule: false)
                let failed = store.sources.first(where: { $0.id == sourceID })?.lastError != nil
                exit(failed ? 1 : 0)
            }
            return
        }
        if CommandLine.arguments.contains("--nola-background-refresh-data") {
            NSApplication.shared.setActivationPolicy(.prohibited)
            Task { @MainActor in
                await MacPlatformDataService.shared.refresh(synchronizeAutomations: false)
                exit(MacPlatformDataService.shared.automationContextError == nil ? 0 : 1)
            }
            return
        }
        UNUserNotificationCenter.current().delegate = MacNotificationRouter.shared
        let isVisualSnapshot = ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] != nil
        if MacProcessRuntimePolicy.allowsStartupIntegrations,
           !isVisualSnapshot {
            Task { @MainActor in
                MacBackgroundSchedulerService.registerIfNeeded()
            }
        }
    }

    var body: some Scene {
        let environment = ProcessInfo.processInfo.environment
        let isVisualSnapshot = environment["NOLA_CAPTURE_UI"] != nil
        let isRuntimeAcceptance = environment["NOLA_MAC_RUNTIME_ACCEPTANCE"] != nil
        let suppressProductWindow = MacProcessRuntimePolicy.isRunningTests
            && !isVisualSnapshot
            && !isRuntimeAcceptance
        WindowGroup(id: "chat") {
            if isVisualSnapshot || suppressProductWindow {
                Color.clear
                    .frame(minWidth: 620, minHeight: 520)
            } else {
                MacApplicationStartupGate {
                    MacOnboardingRootView {
                        MacChatWorkspaceView(
                            canonicalRepository: conversationRepository,
                            localAgentRuntime: localAgentRuntime,
                            remoteHost: remoteHost,
                            inspectorDependencies: inspectorDependencies
                        )
                    }
                }
                    .frame(minWidth: 920, minHeight: 640)
            }
        }
        .defaultSize(width: 1280, height: 820)
        .windowStyle(.hiddenTitleBar)
        .commands {
            NolaMacCommands()
        }

        WindowGroup("mac.window.conversation", for: String.self) { $conversationID in
            MacApplicationStartupGate {
                MacChatWorkspaceView(
                    initialConversationID: conversationID,
                    canonicalRepository: conversationRepository,
                    localAgentRuntime: localAgentRuntime,
                    remoteHost: remoteHost,
                    inspectorDependencies: inspectorDependencies
                )
            }
                .frame(minWidth: 920, minHeight: 640)
        }
        .defaultSize(width: 1180, height: 780)
        .windowStyle(.hiddenTitleBar)
        .restorationBehavior(MacProcessRuntimePolicy.isRunningTests ? .disabled : .automatic)

        Window("mac.welcome.title", id: "welcome") {
            MacApplicationStartupGate { MacWelcomeHelpWindow() }
                .frame(minWidth: 420, minHeight: 280)
        }
        .defaultSize(width: 580, height: 360)
        .windowStyle(.hiddenTitleBar)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)

        Window("mac.window.data_center", id: "data-center") {
            MacApplicationStartupGate { MacDataCenterView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("Long-term Memory", id: "memory-center") {
            MacApplicationStartupGate {
                MacMemoryCenterPage()
            }
            .frame(
                minWidth: MacWindowMetrics.primaryMinimum.width,
                minHeight: MacWindowMetrics.primaryMinimum.height
            )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("System Access", id: "capability-center") {
            MacApplicationStartupGate { MacCapabilityCenterView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.automations", id: "automation-center") {
            MacApplicationStartupGate { MacAutomationCenterView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.activity", id: "activity-center") {
            MacApplicationStartupGate { MacActivityCenterView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.model_center", id: "model-center") {
            MacApplicationStartupGate {
                MacModelCenterView(remoteHost: remoteHost, navigation: .shared)
            }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        WindowGroup("mac.window.workspace_changes", for: MacWorkspaceReviewRoute.self) { $route in
            if let route {
                MacApplicationStartupGate { MacWorkspaceReviewView(route: route) }
                    .frame(minWidth: 900, minHeight: 620)
            }
        }
        .defaultSize(width: 1180, height: 760)

        Window("mac.window.extensions", id: "extensions-center") {
            MacApplicationStartupGate { MacExtensionsCenterView(remoteHost: remoteHost) }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.diagnostics", id: "diagnostics-center") {
            MacDiagnosticsCenterView()
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.data_management", id: "data-management") {
            MacApplicationStartupGate { MacDataManagementView() }
                .frame(
                    minWidth: MacWindowMetrics.utilityMinimum.width,
                    minHeight: MacWindowMetrics.utilityMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.utilityDefault)

        Window("mac.window.web_sources", id: "web-sources") {
            MacApplicationStartupGate { MacWebSourcesView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.notifications", id: "notification-center") {
            MacApplicationStartupGate { MacNotificationCenterView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        Window("mac.window.model_test", id: "model-test") {
            MacApplicationStartupGate { MacModelTestView() }
                .frame(
                    minWidth: MacWindowMetrics.primaryMinimum.width,
                    minHeight: MacWindowMetrics.primaryMinimum.height
                )
        }
        .defaultSize(MacWindowMetrics.primaryDefault)

        WindowGroup("mac.window.model_parameters", for: MacModelParametersRoute.self) { $route in
            if let route {
                MacApplicationStartupGate { MacModelParametersView(route: route) }
                    .frame(minWidth: 680, minHeight: 620)
            }
        }
        .defaultSize(width: 760, height: 760)

        Settings {
            MacSettingsView()
        }
        .defaultSize(width: 820, height: 620)
        .windowResizability(.contentMinSize)
    }
}

struct MacCommandActions {
    let newConversation: () -> Void
    let focusComposer: () -> Void
    let openWorkspace: () -> Void
    let reviewWorkspace: () -> Void
    let showCommandPalette: () -> Void
    let toggleSidebar: () -> Void
    let toggleInspector: () -> Void
    let stop: () -> Void
    let openConversationWindow: () -> Void
    let findInConversation: () -> Void
}

private enum MacWindowMetrics {
    static let primaryMinimum = CGSize(width: 820, height: 600)
    static let primaryDefault = CGSize(width: 980, height: 720)
    static let utilityMinimum = CGSize(width: 720, height: 560)
    static let utilityDefault = CGSize(width: 860, height: 680)
}

private struct MacCommandActionsKey: FocusedValueKey {
    typealias Value = MacCommandActions
}

extension FocusedValues {
    var nolaMacCommandActions: MacCommandActions? {
        get { self[MacCommandActionsKey.self] }
        set { self[MacCommandActionsKey.self] = newValue }
    }
}

private struct NolaMacCommands: Commands {
    @Environment(\.openWindow) private var openWindow
    @FocusedValue(\.nolaMacCommandActions) private var actions

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            Button("mac.command.new_conversation") {
                actions?.newConversation()
            }
            .keyboardShortcut("n", modifiers: .command)
            .disabled(actions == nil)

            Button("mac.command.new_window") {
                if let actions {
                    actions.openConversationWindow()
                } else {
                    openWindow(id: "chat")
                }
            }
            .keyboardShortcut("n", modifiers: [.command, .shift])
        }

        CommandMenu("mac.command.menu.conversation") {
            Button("mac.command.command_palette") {
                actions?.showCommandPalette()
            }
            .keyboardShortcut("k", modifiers: .command)
            .disabled(actions == nil)

            Divider()

            Button("mac.command.focus_composer") {
                actions?.focusComposer()
            }
            .keyboardShortcut("l", modifiers: .command)
            .disabled(actions == nil)

            Button("Search Conversation") {
                actions?.findInConversation()
            }
            .keyboardShortcut("f", modifiers: .command)
            .disabled(actions == nil)

            Divider()

            Button("mac.command.open_workspace") {
                actions?.openWorkspace()
            }
            .keyboardShortcut("o", modifiers: [.command, .shift])
            .disabled(actions == nil)

            Button("mac.command.review_workspace") {
                actions?.reviewWorkspace()
            }
            .keyboardShortcut("g", modifiers: [.command, .shift])
            .disabled(actions == nil)

            Divider()

            Button("mac.command.stop_run") {
                actions?.stop()
            }
            .keyboardShortcut(".", modifiers: .command)
            .disabled(actions == nil)
        }

        CommandGroup(after: .help) {
            Button("mac.welcome.title") { openWindow(id: "welcome") }
        }

        CommandGroup(after: .sidebar) {
            Button("mac.command.toggle_sidebar") {
                actions?.toggleSidebar()
            }
            .keyboardShortcut("s", modifiers: [.command, .control])
            .disabled(actions == nil)

            Button("mac.command.toggle_inspector") {
                actions?.toggleInspector()
            }
            .keyboardShortcut("i", modifiers: [.command, .option])
            .disabled(actions == nil)
        }

        CommandMenu("Workspace") {
            Button("mac.command.open_data_center") {
                openWindow(id: "data-center")
            }
            .keyboardShortcut("d", modifiers: [.command, .shift])

            Button("mac.command.automations") {
                openWindow(id: "automation-center")
            }
            .keyboardShortcut("a", modifiers: [.command, .shift])

            Divider()

            Button("mac.window.model_center") {
                openWindow(id: "model-center")
            }
            .keyboardShortcut("m", modifiers: [.command, .shift])

            Button("mac.command.extensions") {
                openWindow(id: "extensions-center")
            }
            .keyboardShortcut("e", modifiers: [.command, .shift])

            Button("System Access") {
                openWindow(id: "capability-center")
            }

            Divider()

            Button("mac.command.activity_center") {
                openWindow(id: "activity-center")
            }

            Button("mac.command.notification_center") {
                openWindow(id: "notification-center")
            }

            Divider()

            Button("mac.command.runtime_diagnostics") {
                openWindow(id: "diagnostics-center")
            }

            Button("mac.window.model_test") { openWindow(id: "model-test") }
            Button("mac.window.data_management") { openWindow(id: "data-management") }
        }

    }
}

private enum MacSettingsCategory: String, CaseIterable, Identifiable {
    case general
    case providers
    case agent
    case connections
    case notifications
    case data
    case diagnostics

    var id: String { rawValue }
    var navigationCategory: Self { self == .notifications ? .general : self }

    var title: String {
        switch self {
        case .general: return macSettingsText("mac.settings.category.general", "General")
        case .providers: return macSettingsText("mac.settings.category.providers", "Providers")
        case .agent: return macSettingsText("mac.settings.category.agent", "Agent")
        case .connections: return macSettingsText("mac.settings.category.connections", "Connections")
        case .data: return macSettingsText("mac.settings.category.data", "Data")
        case .diagnostics: return macSettingsText("mac.settings.category.diagnostics", "Diagnostics")
        case .notifications: return macSettingsText("mac.settings.category.notifications", "Notifications")
        }
    }

    var image: Image {
        switch self {
        case .general: Image("nola-settings")
        case .providers: Image("nola-models")
        case .agent: Image("nola-person")
        case .data: Image("nola-folder")
        case .connections: Image("nola-host")
        case .notifications: Image("nola-bell")
        case .diagnostics: Image("nola-execution")
        }
    }

    var symbol: String {
        switch self {
        case .general: return "gearshape"
        case .providers: return "server.rack"
        case .agent: return "brain"
        case .connections: return "network"
        case .data: return "square.stack.3d.up"
        case .diagnostics: return "stethoscope"
        case .notifications: return "bell"
        }
    }
}

private enum MacSettingsGroup: String, CaseIterable, Identifiable {
    case application
    case intelligence
    case workspace
    case system

    var id: String { rawValue }

    var title: String {
        switch self {
        case .application: return String(localized: "General")
        case .intelligence: return String(localized: "Models")
        case .workspace: return String(localized: "Workspace")
        case .system: return String(localized: "System")
        }
    }

    var categories: [MacSettingsCategory] {
        switch self {
        case .application: return [.general]
        case .intelligence: return [.providers, .agent]
        case .workspace: return [.connections, .data]
        case .system: return [.diagnostics]
        }
    }

    static let primary: [MacSettingsGroup] = [.application, .intelligence, .workspace]
}

enum MacNotificationAuthorizationPolicy {
    static func isGranted(_ status: UNAuthorizationStatus) -> Bool {
        switch status {
        case .authorized, .provisional, .ephemeral:
            true
        case .notDetermined, .denied:
            false
        @unknown default:
            false
        }
    }

    static func needsSystemSettings(_ status: UNAuthorizationStatus) -> Bool {
        status == .denied
    }
}

struct MacSettingsView: View {
    static let minimumWidth: CGFloat = 760
    @StateObject private var defaultChatModel = MacDefaultChatModelPresentation()
    @Environment(\.openURL) private var openURL
    @AppStorage("nola.mac.settings.category") private var selectedCategory = MacSettingsCategory.general
    @State private var launchAtLogin = MacLaunchAtLoginService.isEnabled
    @State private var sendShortcut = MacAssistantPreferences.sendShortcut
    @State private var initialSection = MacAssistantPreferences.initialSection
    @State private var defaultExecutionBackend = MacAssistantPreferences.defaultExecutionBackend
    @State private var defaultPermissionProfile = MacAssistantPreferences.defaultPermissionProfile
    @State private var defaultReasoningEffort = MacAssistantPreferences.defaultReasoningEffort
    @State private var defaultResponseStyle = MacAssistantPreferences.defaultResponseStyle
    @State private var autoCompactTriggerPercent = MacAssistantPreferences.autoCompactTriggerPercent
    @State private var defaultWorkspacePath = MacAssistantPreferences.defaultWorkspacePath
    @State private var hostURL = ""
    @State private var hostToken = ""
    @State private var savedHostURL: URL?
    @State private var hasSavedHostToken = false
    @State private var hostExpectedID = ""
    @State private var importedHostOrigin: URL?
    @State private var hostConnectionState = MacRemoteHostConnectionState.notConfigured
    @State private var savedHosts: [MacSavedRemoteHost] = []
    @State private var activeSavedHostID: String?
    @State private var isAddingNewHost = false
    @State private var newHostDisplayName = ""
    @State private var renamingHost: MacSavedRemoteHost?
    @State private var renameHostDraft = ""
    @State private var hostPendingRemoval: MacSavedRemoteHost?
    @State private var remoteModelCatalog: MacRemoteModelCatalogSnapshot?
    @State private var remoteModelCatalogError: String?
    @State private var isLoadingRemoteModels = false
    @State private var activeWorkspaceRoot: String?
    @State private var activeWorkspaceIsScratch = false
    @State private var activeSharedRootDirs: [String] = []
    @State private var activeRecentWorkspaces: [String] = []
    @State private var activeSelectedHostModelID: String?
    @State private var hostModelSwitchFeedback: String?
    @State private var isSwitchingActiveHostWorkspace = false
    @State private var showsWorkspaceBrowserSheet = false
    @State private var workspaceSwitchFeedback: String?
    @StateObject private var lanHostBrowser = AppleLanHostBrowser()
    @State private var showsLanDiscovery = false
    @State private var hostProbeResults: [String: MacSavedHostProbeResult] = [:]
    @State private var localHostWorkspaceSettings: MacHostWorkspaceSettings?
    @State private var isLoadingLocalWorkspaceSettings = false
    @State private var isSavingLocalWorkspaceSettings = false
    @State private var localWorkspaceSettingsError: String?
    @State private var localWorkspaceSettingsFeedback: String?
    @State private var managedServer: MacManagedNolaServer
    private let connectionPasteboard: NSPasteboard
    private let hostConfigurationStore: MacRemoteHostConfigurationStore
    @AppStorage(MacManagedNolaServer.enabledKey) private var managedServerEnabled = false
    @AppStorage(MacManagedNolaServer.permissionProfileKey)
    private var managedServerPermissionProfile = MacPermissionMode.workspaceAuto.permissionProfile
    @AppStorage(MacManagedNolaServer.tailcatEnabledKey) private var managedServerTailcatEnabled = false
    @AppStorage(MacManagedNolaServer.tailcatHelperPathKey) private var managedServerTailcatHelperPath = ""
    @AppStorage(MacManagedNolaServer.tailcatHelperSHA256Key) private var managedServerTailcatHelperSHA256 = ""
    @State private var managedServerTailcatError: String?
    @State private var hostVerificationRevision = 0
    @State private var hostVerificationTask: Task<Void, Never>?
    @State private var providerEndpointCount = 0
    @State private var providerChatModelCount = 0
    @State private var providerSummaryGeneration = 0
    @State private var providerSummaryTask: Task<Void, Never>?
    @State private var showsRemoveHostConfirmation = false
    @State private var settingsError: String?
    @State private var serverCopyFeedback: String?
    @State private var serverCopyRevision = 0
    @State private var isOpeningHostManagement = false
    @State private var isUpdatingNotificationSettings = false
    @State private var notificationAuthorizationStatus: UNAuthorizationStatus = .notDetermined
    @State private var notificationFeedback: String?
    @State private var userPreferences = MacAssistantPreferences.userPreferences
    @State private var retrievalEnabled = MacAssistantPreferences.retrievalEnabled
    @State private var memoryEnabled = MacAssistantPreferences.memoryEnabled
    @AppStorage(MacRunNotificationPreferenceKeys.agentCompletion) private var agentCompletionNotifications = false
    @AppStorage(MacRunNotificationPreferenceKeys.notificationsEnabled) private var notificationsEnabled = true
    private let skipsAutomaticHostVerification: Bool
    private let initialCategory: String?
    private let openModels: ((String?) -> Void)?

    init(snapshotHostState: MacRemoteHostConnectionState? = nil,
         initialCategory: String? = nil, managedServer: MacManagedNolaServer? = nil,
         connectionPasteboard: NSPasteboard? = nil, hostConfigurationStore: MacRemoteHostConfigurationStore = .shared,
         openModels: ((String?) -> Void)? = nil) {
        _managedServer = State(initialValue: managedServer ?? .shared)
        self.connectionPasteboard = connectionPasteboard ?? .general
        self.hostConfigurationStore = hostConfigurationStore
        self.initialCategory = initialCategory
        self.openModels = openModels
        skipsAutomaticHostVerification = snapshotHostState != nil
        guard let snapshotHostState else { return }
        _hostConnectionState = State(initialValue: snapshotHostState)
        switch snapshotHostState {
        case .notConfigured:
            _hostURL = State(initialValue: "")
            _hostToken = State(initialValue: "")
        default:
            _hostURL = State(initialValue: "https://studio-mac.local:5001")
            _savedHostURL = State(initialValue: URL(string: "https://studio-mac.local:5001"))
            _hasSavedHostToken = State(initialValue: true)
        }
    }
    @AppStorage(MacRunNotificationPreferenceKeys.stepGuidance) private var stepGuidanceEnabled = true
    @AppStorage(MacRunNotificationPreferenceKeys.aggregateCalendar) private var aggregateCalendarNotifications = true
    @AppStorage(MacRunNotificationPreferenceKeys.frequency) private var notificationFrequency = "daily"
    @AppStorage(MacDebugLoggingConfiguration.enabledKey) private var debugLoggingEnabled = false
    @AppStorage(MacDebugLoggingConfiguration.levelKey) private var debugLoggingLevel = "debug"
    @Environment(\.openWindow) private var openWindow
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency

    var body: some View {
        HStack(spacing: 0) {
            settingsSidebar
            Rectangle().fill(MacDesignColor.borderSubtle).frame(width: 1)
            VStack(spacing: 0) {
                settingsHeader
                Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 1)

                if let settingsError {
                    MacInlineNotice(
                        title: macSettingsText("mac.settings.error.title", "Could not update settings"),
                        message: settingsError,
                        kind: .failure,
                        dismiss: { self.settingsError = nil }
                    )
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter)
                    .padding(.top, MacDesignTokens.Spacing.md)
                    .transition(.opacity.combined(with: .move(edge: .top)))
                }

                Form {
                    settingsSections(for: selectedCategory)
                }
                .id(selectedCategory)
                .transition(.opacity)
                .animation(reduceMotion ? nil : MacDesignTokens.Motion.reveal, value: selectedCategory)
                .formStyle(.grouped)
                .scrollContentBackground(.hidden)
                .frame(maxWidth: 840, maxHeight: .infinity, alignment: .topLeading)
                .frame(maxWidth: .infinity, alignment: .top)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            .background(MacPageBackground())
        }
        .frame(
            minWidth: Self.minimumWidth,
            idealWidth: 820,
            minHeight: 540,
            idealHeight: 620
        )
        .animation(reduceMotion ? nil : .easeOut(duration: 0.18), value: settingsError)
        .onAppear { selectedCategory = selectedCategory.navigationCategory }
        .onChange(of: initialCategory, initial: true) { _, category in
            if let category, let destination = MacSettingsCategory(rawValue: category) {
                selectedCategory = destination.navigationCategory
            }
        }
        .task(id: selectedCategory.rawValue) {
            if selectedCategory == .providers {
                defaultChatModel.scheduleReload()
                await refreshProviderSummary()
            }
            if selectedCategory == .connections, !skipsAutomaticHostVerification, hostVerificationRevision == 0 {
                let task = startHostVerification(saved: true)
                await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
            }
            if selectedCategory == .notifications || selectedCategory == .general {
                await synchronizeNotificationAuthorization()
            }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            guard selectedCategory == .providers else { return }
            defaultChatModel.scheduleReload()
            scheduleProviderSummaryRefresh()
        }
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in
            guard selectedCategory == .providers else { return }
            defaultChatModel.scheduleReload()
            scheduleProviderSummaryRefresh()
        }
        .onChange(of: selectedCategory) { old, _ in
            if old == .connections { leaveHostVerification() }
        }
        .background { MacWindowCloseObserver(onClose: leaveHostVerification).frame(width: 0, height: 0) }
        .onDisappear {
            providerSummaryTask?.cancel()
            providerSummaryTask = nil
            leaveHostVerification()
        }
        .confirmationDialog(
            macSettingsText("mac.settings.host.remove.confirm.title", "Remove Nola Server connection?"),
            isPresented: $showsRemoveHostConfirmation
        ) {
            Button(
                macSettingsText("mac.settings.host.remove.confirm.action", "Remove Connection"),
                role: .destructive,
                action: removeHostConnection
            )
            Button(macSettingsText("mac.settings.action.cancel", "Cancel"), role: .cancel) {}
        } message: {
            Text(verbatim: [macSettingsText(
                "mac.settings.host.remove.confirm.message",
                "This removes the saved address and access token from this Mac."
            ), savedHostURL?.absoluteString].compactMap { $0 }.joined(separator: "\n"))
        }
        .confirmationDialog(
            String(localized: "Remove saved Host?"),
            isPresented: Binding(
                get: { hostPendingRemoval != nil },
                set: { if !$0 { hostPendingRemoval = nil } }
            ),
            presenting: hostPendingRemoval
        ) { host in
            Button(String(localized: "Remove Host"), role: .destructive) {
                removeSavedHost(host)
                hostPendingRemoval = nil
            }
            Button(macSettingsText("mac.settings.action.cancel", "Cancel"), role: .cancel) {
                hostPendingRemoval = nil
            }
        } message: { host in
            Text("\(host.displayName)\n\(host.baseURLString)")
        }
        .alert(
            String(localized: "Rename Host"),
            isPresented: Binding(
                get: { renamingHost != nil },
                set: { if !$0 { renamingHost = nil } }
            )
        ) {
            TextField(String(localized: "Host name"), text: $renameHostDraft)
            Button(String(localized: "Save")) {
                commitRenameHost()
            }
            Button(macSettingsText("mac.settings.action.cancel", "Cancel"), role: .cancel) {
                renamingHost = nil
            }
        } message: {
            Text(String(localized: "Enter a display name for this saved Nola Server."))
        }
        .sheet(isPresented: $showsWorkspaceBrowserSheet) {
            if let activeConfig = hostConfigurationStore.load() {
                MacRemoteWorkspaceBrowserSheet(
                    configuration: activeConfig,
                    initialWorkspaceRoot: activeWorkspaceRoot
                ) { updatedPath, isScratch in
                    activeWorkspaceRoot = updatedPath
                    activeWorkspaceIsScratch = isScratch
                    workspaceSwitchFeedback = String(localized: "Switched Host workspace directory.")
                    if let activeID = activeSavedHostID {
                        hostConfigurationStore.updateHostMetadata(
                            id: activeID,
                            workspaceRoot: updatedPath,
                            modelCount: nil
                        )
                        reloadSavedHostRoster()
                    }
                }
            }
        }
    }

    private var settingsSidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 8) {
                Image("nola-settings").renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 15, height: 15)
                    .foregroundStyle(MacDesignColor.brand)
                Text(macSettingsText("mac.settings.title", "Settings"))
                    .font(.system(size: 15, weight: .semibold))
            }
            .padding(.horizontal, 10)
            .padding(.bottom, 16)

            GeometryReader { proxy in
                ScrollViewReader { reader in
                    ScrollView {
                        VStack(alignment: .leading, spacing: 0) {
                            ForEach(MacSettingsGroup.primary) { group in
                                settingsSidebarGroup(group)
                                    .padding(.bottom, 12)
                            }

                            Spacer(minLength: 12)

                            settingsSidebarGroup(.system)
                        }
                        .frame(minHeight: proxy.size.height, alignment: .topLeading)
                    }
                    .scrollIndicators(.hidden)
                    .onChange(of: selectedCategory) { _, category in
                        withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.responsive) {
                            reader.scrollTo(category.id, anchor: .center)
                        }
                    }
                }
            }
        }
        .padding(12)
        .frame(width: MacDesignTokens.Layout.sidebarWidth)
        .frame(maxHeight: .infinity, alignment: .topLeading)
        .background {
            if reduceTransparency {
                MacDesignColor.sidebar
            } else {
                Rectangle()
                    .fill(.ultraThinMaterial)
                    .overlay(MacDesignColor.sidebarGlass)
            }
        }
    }

    private func settingsSidebarGroup(_ group: MacSettingsGroup) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(group.title)
                .font(.system(size: 12, weight: .semibold))
                .foregroundStyle(.secondary)
                .padding(.horizontal, 10)
                .padding(.bottom, 2)

            ForEach(group.categories) { category in
                MacSettingsSidebarRow(
                    category: category,
                    isSelected: selectedCategory == category
                ) {
                    withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.responsive) {
                        selectedCategory = category
                    }
                }
                .id(category.id)
                .accessibilityIdentifier("settings.category.\(category.rawValue)")
            }
        }
    }

    private var settingsHeader: some View {
        HStack(spacing: 9) {
            selectedCategory.image.renderingMode(.template).resizable().scaledToFit()
                .frame(width: 16, height: 16)
                .foregroundStyle(.secondary)
                .frame(width: 22, height: 22)
            Text(selectedCategory.title)
                .font(.system(size: 15, weight: .semibold))
                .accessibilityAddTraits(.isHeader)
                .accessibilityIdentifier("settings.heading." + selectedCategory.rawValue)
            Spacer()

        }
        .padding(.horizontal, 20)
        .frame(height: MacDesignTokens.Control.pageHeader)
        .background {
            if reduceTransparency {
                MacDesignColor.chrome
            } else {
                Rectangle()
                    .fill(.ultraThinMaterial)
                    .overlay(MacDesignColor.chrome.opacity(0.72))
            }
        }
    }

    private var hostStatusTitle: String {
        switch hostConnectionState {
        case .notConfigured:
            return macSettingsText("mac.settings.host.status.not_configured", "Not configured")
        case .unverified where hasUnsavedHostChanges:
            return macSettingsText("mac.settings.host.status.draft", "Changes not saved")
        case .unverified:
            return macSettingsText("mac.settings.host.status.unverified", "Saved, not verified")
        case .checking:
            return macSettingsText("mac.settings.host.status.checking", "Verifying connection…")
        case .connected:
            return macSettingsText("mac.settings.host.status.connected", "Connected")
        case .failed:
            return macSettingsText("mac.settings.host.status.failed", "Connection failed")
        }
    }

    private var hostStatusDetail: String {
        switch hostConnectionState {
        case .notConfigured:
            return macSettingsText("mac.settings.host.detail.not_configured", "Start Nola Server, then add its address and access token.")
        case .unverified where hasUnsavedHostChanges:
            return macSettingsText("mac.settings.host.detail.draft", "Verify this Nola Server to save the connection.")
        case .unverified:
            return macSettingsText("mac.settings.host.detail.unverified", "Test the saved connection before selecting it in a conversation.")
        case .checking:
            return macSettingsText("mac.settings.host.detail.checking", "Checking Nola Server identity, authentication, and protocol compatibility.")
        case .connected(let report):
            return "\(report.displayName) · \(report.origin)"
        case .failed(let message):
            return message
        }
    }

    private var hostStatusSymbol: String {
        switch hostConnectionState {
        case .notConfigured: return "network.slash"
        case .unverified: return "network.badge.shield.half.filled"
        case .checking: return "network"
        case .connected: return "checkmark.circle.fill"
        case .failed: return "exclamationmark.triangle.fill"
        }
    }

    private var hostStatusColor: Color {
        switch hostConnectionState {
        case .notConfigured: return .secondary
        case .unverified: return .orange
        case .checking: return MacDesignColor.brand
        case .connected: return .green
        case .failed: return .red
        }
    }

    private var hasUnsavedHostChanges: Bool {
        hostURL.trimmingCharacters(in: .whitespacesAndNewlines) != (savedHostURL?.absoluteString ?? "")
            || !hostToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var checkingHost: Bool {
        if case .checking = hostConnectionState { return true }
        return false
    }

    private var draftMatchesSavedHost: Bool {
        guard let url = AppleHostConnectionSetup.endpoint(hostURL), let savedHostURL else { return false }
        return AppleHostConnectionSetup.sameEndpoint(url, savedHostURL)
    }

    private var canVerifyHostDraft: Bool {
        AppleHostConnectionSetup.endpoint(hostURL) != nil &&
            (!hostToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || (hasSavedHostToken && draftMatchesSavedHost))
    }

    private var hostPrimaryActionTitle: String {
        switch hostConnectionState {
        case .unverified where !hasUnsavedHostChanges && hasSavedHostToken, .connected:
            return macSettingsText("mac.settings.host.verify_again", "Verify Again")
        case .failed:
            return macSettingsText("mac.settings.host.retry", "Retry Connection")
        default:
            return macSettingsText("mac.settings.host.save_verify", "Save & Verify")
        }
    }

    private var hostConnectionStatusCard: some View {
        HStack(alignment: .top, spacing: 12) {
            ZStack {
                Circle()
                    .fill(hostStatusColor.opacity(0.12))
                if checkingHost && !reduceMotion {
                    ProgressView()
                        .controlSize(.small)
                } else {
                    Image(systemName: hostStatusSymbol)
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(hostStatusColor)
                }
            }
            .frame(width: 32, height: 32)

            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(hostStatusTitle)
                        .font(.callout.weight(.semibold))
                        .accessibilityIdentifier(hostConnectionState == .unverified && hasUnsavedHostChanges
                            ? "mac.host.status.unsaved" : "mac.host.status")
                    if case .connected = hostConnectionState,
                       let activeURL = savedHostURL ?? AppleHostConnectionSetup.endpoint(hostURL) {
                        macTransportModeBadge(for: activeURL)
                    }
                }
                Text(hostStatusDetail)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
            Spacer(minLength: 8)
        }
        .padding(12)
        .background(MacDesignColor.chrome.opacity(0.72), in: RoundedRectangle(cornerRadius: 10))
        .overlay {
            RoundedRectangle(cornerRadius: 10)
                .stroke(hostStatusColor.opacity(0.18), lineWidth: 0.5)
        }
    }

    @ViewBuilder
    private func macTransportModeBadge(for url: URL) -> some View {
        let mode = NolaTailcatTransport.currentTransportMode(for: url)
        let isTailcat: Bool = {
            if case .tailcat = mode { return true }
            return false
        }()
        let title = isTailcat
            ? macSettingsText("mac.settings.host.transport.tailcat", "Tailcat")
            : macSettingsText("mac.settings.host.transport.direct", "Direct")
        let symbol = isTailcat ? "point.3.connected.trianglepath.dotted" : "network"
        Label(title, systemImage: symbol)
            .font(.caption2.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 7)
            .padding(.vertical, 2)
            .background(MacDesignColor.subtleFill, in: Capsule())
            .overlay(Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5))
            .accessibilityIdentifier("mac.host.transportBadge")
    }

    private var managedServerStatusColor: Color {
        switch managedServer.state {
        case .stopped: return .secondary
        case .starting: return MacDesignColor.brand
        case .ready: return .green
        case .failed: return .red
        }
    }

    private var managedServerStatusTitle: String {
        switch managedServer.state {
        case .stopped:
            return macSettingsText("mac.settings.server.stopped", "Server is stopped")
        case .starting:
            return macSettingsText("mac.settings.server.starting", "Starting Nola Server…")
        case .ready:
            return macSettingsText("mac.settings.server.ready", "Nola Server is ready")
        case .failed:
            return macSettingsText("mac.settings.server.failed", "Nola Server could not start")
        }
    }

    private var managedServerControlCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            Toggle(
                macSettingsText("mac.settings.server.toggle", "Share this Mac as a Nola Server"),
                isOn: Binding(get: { managedServerEnabled }, set: { enabled in
                    managedServerEnabled = enabled
                    if enabled {
                        Task {
                            guard managedServerEnabled else { return }
                            await managedServer.start()
                        }
                    } else {
                        managedServer.stop()
                    }
                })
            )
            .font(.callout.weight(.semibold))
            .toggleStyle(.macSwitch)
            .accessibilityIdentifier("mac.server.sharing")

            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    Circle().fill(managedServerStatusColor.opacity(0.12))
                    if case .starting = managedServer.state {
                        ProgressView().controlSize(.small)
                    } else {
                        Image(
                            systemName: managedServer.state.isRunning
                                ? "checkmark.circle.fill"
                                : "server.rack"
                        )
                        .font(.system(size: 14, weight: .semibold))
                        .foregroundStyle(managedServerStatusColor)
                    }
                }
                .frame(width: 32, height: 32)

                VStack(alignment: .leading, spacing: 4) {
                    Text(managedServerStatusTitle)
                        .font(.callout.weight(.semibold))
                        .contentTransition(reduceMotion ? .identity : .opacity)
                    switch managedServer.state {
                    case .ready(let info):
                        HStack(spacing: 6) {
                            Text(info.origin.absoluteString)
                                .font(.system(.caption, design: .monospaced))
                                .textSelection(.enabled)
                            if info.tailcatIngressActive {
                                Label(
                                    macSettingsText("mac.settings.server.tailcat.active", "Tailcat"),
                                    systemImage: "point.3.connected.trianglepath.dotted"
                                )
                                .font(.caption2.weight(.medium))
                                .foregroundStyle(.secondary)
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2)
                                .background(MacDesignColor.subtleFill, in: Capsule())
                                .overlay(Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5))
                                .accessibilityIdentifier("mac.server.tailcatActiveBadge")
                            }
                        }
                        HStack(spacing: 8) {
                            if let setup = info.connectionSetupText {
                                Button {
                                    copyServerValue(setup, feedback: macSettingsText("mac.settings.server.setup_copied", "Connection setup copied"))
                                } label: {
                                    Label(macSettingsText("mac.settings.server.copy_setup", "Copy Connection Setup"), systemImage: "doc.on.doc")
                                }
                                .buttonStyle(.nolaProminent)
                                .tint(MacDesignColor.brand)
                                .accessibilityIdentifier("mac.server.copySetup")
                            }
                            Menu(macSettingsText("mac.settings.server.manual_copy", "Copy separately")) {
                                Button(macSettingsText("mac.settings.server.copy_address", "Copy Address")) {
                                    copyServerValue(info.origin.absoluteString, feedback: macSettingsText("mac.settings.server.address_copied", "Address copied"))
                                }
                                Button(macSettingsText("mac.settings.server.copy_token", "Copy Access Token")) {
                                    copyServerValue(info.accessToken, feedback: macSettingsText("mac.settings.server.token_copied", "Access token copied"))
                                }
                            }
                            .fixedSize()
                        }
                        Text(serverCopyFeedback ?? " ")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .accessibilityHidden(serverCopyFeedback == nil)
                            .task(id: serverCopyRevision) {
                                guard serverCopyFeedback != nil else { return }
                                do { try await Task.sleep(for: .seconds(1.8)) } catch { return }
                                withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.reveal) { serverCopyFeedback = nil }
                            }
                            .onDisappear { serverCopyFeedback = nil }
                    case .failed(let message):
                        Text(message)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        Button(macSettingsText("mac.settings.server.retry", "Try Again")) {
                            managedServerEnabled = true
                            UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey)
                            Task { await managedServer.start() }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                    default:
                        Text(macSettingsText(
                            "mac.settings.server.detail",
                            "Other Nola clients can use the models, tools, Skills, MCP servers, and data sources configured for this Nola Server."
                        ))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
            }
            .animation(reduceMotion ? nil : MacDesignTokens.Motion.reveal, value: managedServer.state)
            if managedServerPermissionModeIsEditable {
                Picker(macSettingsText("mac.settings.server.permission_mode", "Server permission mode"),
                       selection: $managedServerPermissionProfile) {
                    ForEach(MacPermissionMode.allCases) { mode in
                        Text(mode.title).tag(mode.permissionProfile)
                    }
                }
                .pickerStyle(.segmented)
            } else if let mode = managedServerPermissionMode {
                LabeledContent(macSettingsText("mac.settings.server.permission_mode", "Server permission mode")) {
                    Label(mode.title, systemImage: "shield")
                        .foregroundStyle(.primary)
                }
            }

            Text(managedServerPermissionMode?.detail ?? String(localized: "Invalid permission configuration. Select a valid permission mode before starting."))
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)

            Label(
                macSettingsText(
                    "mac.settings.server.security",
                    "Use only on a trusted private network or behind HTTPS. Keep the access token private."
                ),
                systemImage: "lock.shield"
            )
            .font(.caption)
            .foregroundStyle(.secondary)

            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    Toggle(
                        macSettingsText("mac.settings.server.tailcat.title", "Tailcat Remote Tunnel"),
                        isOn: $managedServerTailcatEnabled
                    )
                    .font(.callout)
                    .toggleStyle(.macSwitch)
                    .disabled(!managedServerPermissionModeIsEditable)
                    .accessibilityIdentifier("mac.server.tailcat.enable")

                    if case .ready(let info) = managedServer.state, info.tailcatIngressActive {
                        Text(macSettingsText("mac.settings.server.tailcat.badge_on", "Active"))
                            .font(.caption2.weight(.medium))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(MacDesignColor.subtleFill, in: Capsule())
                    }
                }

                if let managedServerTailcatError {
                    Text(managedServerTailcatError)
                        .font(.caption)
                        .foregroundStyle(.red)
                } else if case .ready(let info) = managedServer.state, info.tailcatIngressActive {
                    Label(
                        macSettingsText("mac.settings.server.tailcat.status_active", "Tailcat remote tunnel is active."),
                        systemImage: "checkmark.circle"
                    )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                } else if MacManagedTailcatConfiguration.bundledHelperURL() != nil &&
                            managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text(macSettingsText(
                        "mac.settings.server.tailcat.bundled_note",
                        "Uses the built-in nola-tailcat helper to accept encrypted remote tunnel connections without manual setup. Stop the server to change."
                    ))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                } else {
                    Text(macSettingsText(
                        "mac.settings.server.tailcat.note",
                        "Optional. Accepts encrypted remote tunnel connections via a verified Tailcat helper. Stop the server to edit settings."
                    ))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                }

                DisclosureGroup(macSettingsText("mac.settings.server.tailcat.advanced", "Advanced: Custom Tailcat Helper")) {
                    VStack(alignment: .leading, spacing: 10) {
                        VStack(alignment: .leading, spacing: 5) {
                            Text(macSettingsText("mac.settings.server.tailcat.helper_path", "Helper executable path"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                TextField(
                                    macSettingsText("mac.settings.server.tailcat.helper_placeholder", "/path/to/nola-tailcat"),
                                    text: $managedServerTailcatHelperPath
                                )
                                .font(.system(.caption, design: .monospaced))
                                .textFieldStyle(.roundedBorder)
                                .disabled(!managedServerPermissionModeIsEditable)
                                .accessibilityIdentifier("mac.server.tailcat.helperPath")
                                Button(macSettingsText("mac.settings.server.tailcat.choose", "Choose…")) {
                                    chooseTailcatHelperBinary()
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                                .disabled(!managedServerPermissionModeIsEditable)
                                .accessibilityIdentifier("mac.server.tailcat.choose")
                            }
                        }

                        VStack(alignment: .leading, spacing: 5) {
                            Text(macSettingsText("mac.settings.server.tailcat.sha256", "Helper SHA-256"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                TextField(
                                    macSettingsText("mac.settings.server.tailcat.sha256_placeholder", "64-character lowercase hex digest"),
                                    text: $managedServerTailcatHelperSHA256
                                )
                                .font(.system(.caption, design: .monospaced))
                                .textFieldStyle(.roundedBorder)
                                .disabled(!managedServerPermissionModeIsEditable)
                                .accessibilityIdentifier("mac.server.tailcat.sha256")
                                Button(macSettingsText("mac.settings.server.tailcat.compute", "Compute SHA-256")) {
                                    computeTailcatHelperSHA256()
                                }
                                .buttonStyle(.bordered)
                                .controlSize(.small)
                                .disabled(!managedServerPermissionModeIsEditable || managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                if !managedServerTailcatHelperPath.isEmpty || !managedServerTailcatHelperSHA256.isEmpty {
                                    Button(macSettingsText("mac.settings.server.tailcat.clear", "Use Built-in")) {
                                        managedServerTailcatHelperPath = ""
                                        managedServerTailcatHelperSHA256 = ""
                                        managedServerTailcatError = nil
                                    }
                                    .buttonStyle(.bordered)
                                    .controlSize(.small)
                                    .disabled(!managedServerPermissionModeIsEditable)
                                }
                            }
                        }
                    }
                    .padding(.top, 6)
                }
                .font(.caption)
                .foregroundStyle(.secondary)
            }
            .disclosureGroupStyle(MacRowDisclosureStyle())
            .font(.callout)
            .foregroundStyle(.secondary)

            if case .ready(let info) = managedServer.state {
                Divider()
                managedServerWorkspaceSettingsCard(info: info)
            }
        }
        .padding(.vertical, 4)
        .task(id: managedServer.state) {
            if case .ready(let info) = managedServer.state {
                await loadLocalHostWorkspaceSettings(info: info)
            } else {
                localHostWorkspaceSettings = nil
                localWorkspaceSettingsError = nil
                localWorkspaceSettingsFeedback = nil
            }
        }
    }

    @ViewBuilder
    private func managedServerWorkspaceSettingsCard(info: MacManagedNolaServerInfo) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "folder.badge.gearshape")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                Text(String(localized: "Host Workspace Settings"))
                    .font(.callout.weight(.semibold))
                Spacer()
                if isLoadingLocalWorkspaceSettings || isSavingLocalWorkspaceSettings {
                    ProgressView().controlSize(.small)
                }
            }

            if let error = localWorkspaceSettingsError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("mac.server.workspaceError")
            }

            if let feedback = localWorkspaceSettingsFeedback {
                Label(feedback, systemImage: "checkmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.green)
            }

            VStack(alignment: .leading, spacing: 5) {
                Text(String(localized: "Default Workspace Directory"))
                    .font(.caption.weight(.medium))
                    .foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Text(localHostWorkspaceSettings?.defaultWorkspaceDir ?? String(localized: "Sandbox Default"))
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(localHostWorkspaceSettings?.defaultWorkspaceDir == nil ? .secondary : .primary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 6))
                    Button(String(localized: "Choose Folder…")) {
                        chooseLocalHostDefaultWorkspace(info: info)
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(isSavingLocalWorkspaceSettings)
                    if localHostWorkspaceSettings?.defaultWorkspaceDir != nil {
                        Button(String(localized: "Use Sandbox Default")) {
                            Task {
                                await saveLocalHostWorkspaceSettings(
                                    info: info,
                                    defaultWorkspaceDir: nil,
                                    sharedRootDirs: localHostWorkspaceSettings?.sharedRootDirs ?? []
                                )
                            }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .disabled(isSavingLocalWorkspaceSettings)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(String(localized: "Shared Root Directories"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(.secondary)
                    Spacer()
                    Button {
                        addLocalHostSharedRootDir(info: info)
                    } label: {
                        Label(String(localized: "Add Folder…"), systemImage: "plus")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(isSavingLocalWorkspaceSettings)
                    .accessibilityIdentifier("mac.server.addSharedRoot")
                }

                let roots = localHostWorkspaceSettings?.sharedRootDirs ?? []
                if roots.isEmpty {
                    Text(String(localized: "No shared folders configured. Remote clients can only use the default workspace."))
                        .font(.caption2)
                        .foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(roots, id: \.self) { root in
                            HStack(spacing: 6) {
                                Image(systemName: "folder")
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                                Text(root)
                                    .font(.system(.caption2, design: .monospaced))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                Spacer(minLength: 4)
                                Button {
                                    let updated = roots.filter { $0 != root }
                                    Task {
                                        await saveLocalHostWorkspaceSettings(
                                            info: info,
                                            defaultWorkspaceDir: localHostWorkspaceSettings?.defaultWorkspaceDir,
                                            sharedRootDirs: updated
                                        )
                                    }
                                } label: {
                                    Image(systemName: "xmark")
                                        .font(.system(size: 10, weight: .semibold))
                                }
                                .buttonStyle(.borderless)
                                .foregroundStyle(.secondary)
                                .disabled(isSavingLocalWorkspaceSettings)
                                .help(String(localized: "Remove"))
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 4)
                            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 6))
                        }
                    }
                }
            }
        }
        .padding(.top, 4)
    }

    private func loadLocalHostWorkspaceSettings(info: MacManagedNolaServerInfo) async {
        isLoadingLocalWorkspaceSettings = true
        defer { isLoadingLocalWorkspaceSettings = false }
        do {
            let loaded = try await MacRemoteHostService.shared.fetchLocalHostWorkspaceSettings(
                baseURL: info.origin,
                token: info.accessToken
            )
            localHostWorkspaceSettings = loaded
            localWorkspaceSettingsError = nil
        } catch {
            localWorkspaceSettingsError = macRemoteHostUserFacingError(error)
        }
    }

    private func chooseLocalHostDefaultWorkspace(info: MacManagedNolaServerInfo) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.title = String(localized: "Choose Default Host Workspace Directory")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        Task {
            await saveLocalHostWorkspaceSettings(
                info: info,
                defaultWorkspaceDir: url.path,
                sharedRootDirs: localHostWorkspaceSettings?.sharedRootDirs ?? []
            )
        }
    }

    private func addLocalHostSharedRootDir(info: MacManagedNolaServerInfo) {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.title = String(localized: "Add Shared Root Directory")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        var roots = localHostWorkspaceSettings?.sharedRootDirs ?? []
        if !roots.contains(url.path) {
            roots.append(url.path)
        }
        Task {
            await saveLocalHostWorkspaceSettings(
                info: info,
                defaultWorkspaceDir: localHostWorkspaceSettings?.defaultWorkspaceDir,
                sharedRootDirs: roots
            )
        }
    }

    private func saveLocalHostWorkspaceSettings(
        info: MacManagedNolaServerInfo,
        defaultWorkspaceDir: String?,
        sharedRootDirs: [String]
    ) async {
        isSavingLocalWorkspaceSettings = true
        localWorkspaceSettingsError = nil
        localWorkspaceSettingsFeedback = nil
        defer { isSavingLocalWorkspaceSettings = false }
        do {
            let updated = try await MacRemoteHostService.shared.updateLocalHostWorkspaceSettings(
                baseURL: info.origin,
                token: info.accessToken,
                defaultWorkspaceDir: defaultWorkspaceDir,
                sharedRootDirs: sharedRootDirs
            )
            localHostWorkspaceSettings = updated
            localWorkspaceSettingsFeedback = String(localized: "Host workspace settings saved.")
        } catch {
            localWorkspaceSettingsError = macRemoteHostUserFacingError(error)
        }
    }

    private func chooseTailcatHelperBinary() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        panel.title = macSettingsText("mac.settings.server.tailcat.panel_title", "Select Tailcat Helper Executable")
        guard panel.runModal() == .OK, let url = panel.url else { return }
        managedServerTailcatHelperPath = url.path
        computeTailcatHelperSHA256()
    }

    private func computeTailcatHelperSHA256() {
        let path = managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !path.isEmpty else { return }
        // Hash off the main actor: helper binaries are large and hashing blocks the UI.
        Task {
            let result = await Task.detached(priority: .userInitiated) { () -> Result<String, Error> in
                Result { try MacManagedTailcatConfiguration.computeSHA256(forFileAt: URL(fileURLWithPath: path)) }
            }.value
            guard managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines) == path else { return }
            switch result {
            case .success(let digest):
                managedServerTailcatHelperSHA256 = digest
                managedServerTailcatError = nil
            case .failure(let error):
                managedServerTailcatError = error.localizedDescription
            }
        }
    }

    private func copyServerValue(_ value: String, feedback: String) {
        connectionPasteboard.clearContents()
        guard connectionPasteboard.setString(value, forType: .string) else { return }
        serverCopyRevision &+= 1
        withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.reveal) { serverCopyFeedback = feedback }
    }

    private var managedServerPermissionMode: MacPermissionMode? {
        MacPermissionMode(rawValue: managedServerPermissionProfile)
    }

    private var managedServerPermissionModeIsEditable: Bool {
        switch managedServer.state {
        case .stopped, .failed:
            return true
        case .starting, .ready:
            return false
        }
    }

    @ViewBuilder
    private var lanDiscoveryCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                if lanHostBrowser.isSearching {
                    ProgressView().controlSize(.small)
                } else {
                    Image(systemName: "bonjour")
                        .font(.system(size: 13, weight: .semibold))
                        .foregroundStyle(MacDesignColor.brand)
                }
                Text(lanHostBrowser.isSearching
                    ? String(localized: "Scanning local network for Nola Hosts…")
                    : String(localized: "LAN Discovery"))
                    .font(.caption.weight(.semibold))
                Spacer()
                Button(String(localized: "Stop")) {
                    lanHostBrowser.stop()
                    showsLanDiscovery = false
                }
                .buttonStyle(.bordered)
                .controlSize(.mini)
            }
            if let error = lanHostBrowser.lastError, !error.isEmpty {
                Text(error)
                    .font(.caption2)
                    .foregroundStyle(.red)
            }
            if lanHostBrowser.hosts.isEmpty {
                Text(String(localized: "Searching for `_nola._tcp` hosts on your local network…"))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            } else {
                VStack(alignment: .leading, spacing: 6) {
                    ForEach(lanHostBrowser.hosts) { discovered in
                        HStack(spacing: 8) {
                            Image(systemName: "desktopcomputer")
                                .font(.system(size: 13, weight: .medium))
                                .foregroundStyle(MacDesignColor.brand)
                            VStack(alignment: .leading, spacing: 2) {
                                HStack(spacing: 5) {
                                    Text(discovered.displayName)
                                        .font(.caption.weight(.semibold))
                                        .lineLimit(1)
                                    Text(discovered.tailcatAvailable ? "LAN · Tailcat" : "LAN")
                                        .font(.caption2.weight(.medium))
                                        .foregroundStyle(.secondary)
                                        .padding(.horizontal, 5)
                                        .padding(.vertical, 1)
                                        .background(MacDesignColor.subtleFill, in: Capsule())
                                }
                                Text(discovered.origin.absoluteString)
                                    .font(.system(.caption2, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                            Spacer(minLength: 6)
                            Button(String(localized: "Pair")) {
                                selectDiscoveredLanHost(discovered)
                            }
                            .buttonStyle(.nolaProminent)
                            .tint(MacDesignColor.brand)
                            .controlSize(.small)
                        }
                        .padding(8)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8))
                    }
                }
            }
        }
        .padding(14)
        .background(
            MacDesignColor.brand.opacity(0.06),
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.brand.opacity(0.28), lineWidth: 1)
        }
    }

    @ViewBuilder
    private var savedHostsRosterCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            if showsLanDiscovery {
                lanDiscoveryCard
            }
            if savedHosts.isEmpty {
                Text(String(localized: "No saved Hosts yet. Scan your LAN or connect to a Nola Server below to add it to your roster."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(savedHosts) { host in
                    if host.id == activeSavedHostID {
                        activeSavedHostCard(host)
                    } else {
                        inactiveSavedHostCard(host)
                    }
                }
            }
        }
    }

    private func activeSavedHostCard(_ host: MacSavedRemoteHost) -> some View {
        let connectedReport: MacRemoteHostConnectionReport? = {
            if case .connected(let report) = hostConnectionState { return report }
            return nil
        }()
        let profiles = remoteModelCatalog?.profiles ?? []
        let defaultProfileID = remoteModelCatalog?.defaultResolution.profileID
        let defaultModelName = profiles.first(where: { $0.profileID == defaultProfileID })?.displayName
        let effectiveModelCount = remoteModelCatalog?.profiles.count ?? connectedReport?.modelCount ?? host.lastModelCount ?? 0
        let resolvedWorkspace = activeWorkspaceRoot ?? connectedReport?.workspaceRoot ?? connectedReport?.defaultWorkspaceDir ?? host.lastWorkspaceRoot ?? ""
        let isScratch = activeWorkspaceRoot != nil ? activeWorkspaceIsScratch : (connectedReport?.isScratchWorkspace ?? false)
        let latencyMs = connectedReport?.latencyMs ?? host.lastLatencyMs
        let transport = connectedReport?.transportLabel ?? host.transportLabel
        let hostIDPrefix: String? = {
            let raw = connectedReport?.hostID ?? host.hostID ?? ""
            guard !raw.isEmpty else { return nil }
            return raw.count > 16 ? String(raw.prefix(16)) + "…" : raw
        }()
        let workspaceChoices: [String] = {
            var seen = Set<String>()
            var result: [String] = []
            for path in activeRecentWorkspaces + (connectedReport?.recentWorkspaces ?? []) + activeSharedRootDirs + (connectedReport?.sharedRootDirs ?? []) {
                let trimmed = path.trimmingCharacters(in: .whitespacesAndNewlines)
                if !trimmed.isEmpty, seen.insert(trimmed).inserted {
                    result.append(trimmed)
                }
            }
            if !resolvedWorkspace.isEmpty, seen.insert(resolvedWorkspace).inserted {
                result.insert(resolvedWorkspace, at: 0)
            }
            return result
        }()

        return VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "desktopcomputer")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .frame(width: 34, height: 34)
                    .background(MacDesignColor.brand.opacity(0.12), in: RoundedRectangle(cornerRadius: 9))
                VStack(alignment: .leading, spacing: 3) {
                    Text(host.displayName)
                        .font(.callout.weight(.semibold))
                        .lineLimit(1)
                    HStack(spacing: 5) {
                        Circle()
                            .fill(activeHostStatusColor)
                            .frame(width: 7, height: 7)
                        Text(activeHostStatusLine(latencyMs: latencyMs, transport: transport))
                            .font(.caption)
                            .foregroundStyle(activeHostStatusColor)
                    }
                }
                Spacer(minLength: 8)
                Text(String(localized: "Active"))
                    .font(.caption2.weight(.semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(MacDesignColor.brand.opacity(0.14), in: Capsule())
                hostRowMenu(host)
            }

            HStack(spacing: 6) {
                if let hostIDPrefix {
                    Text(hostIDPrefix)
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(.secondary)
                    Text("·").foregroundStyle(.tertiary)
                }
                if !resolvedWorkspace.isEmpty {
                    Label(resolvedWorkspace, systemImage: "folder")
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                        .truncationMode(.middle)
                    Text("·").foregroundStyle(.tertiary)
                }
                Text(defaultModelName.map {
                    String(format: String(localized: "%lld models · Default %@"), Int64(effectiveModelCount), $0)
                } ?? String(format: String(localized: "%lld models"), Int64(effectiveModelCount)))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }

            if !profiles.isEmpty {
                Divider()
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Text(String(format: String(localized: "Host Models (%lld)"), Int64(profiles.count)))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        if isLoadingRemoteModels {
                            ProgressView().controlSize(.mini)
                        }
                        Spacer()
                        if let feedback = hostModelSwitchFeedback {
                            Text(feedback)
                                .font(.caption2)
                                .foregroundStyle(.green)
                        }
                    }
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(profiles, id: \.profileID) { profile in
                                let isDefault = defaultProfileID == profile.profileID
                                let isSelected = (activeSelectedHostModelID ?? defaultProfileID) == profile.profileID
                                Button {
                                    Task { await switchActiveHostModel(profile) }
                                } label: {
                                    HStack(spacing: 4) {
                                        Text(profile.displayName)
                                            .font(.caption.weight(isSelected ? .semibold : .medium))
                                        if isDefault {
                                            Text("(\(String(localized: "Default")))")
                                                .font(.caption2)
                                                .opacity(0.85)
                                        }
                                    }
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 5)
                                    .foregroundStyle(isSelected ? MacDesignColor.brand : .primary)
                                    .background(
                                        isSelected ? MacDesignColor.brand.opacity(0.14) : MacDesignColor.subtleFill,
                                        in: Capsule()
                                    )
                                    .overlay {
                                        Capsule().stroke(
                                            isSelected ? MacDesignColor.brand.opacity(0.45) : MacDesignColor.borderSubtle,
                                            lineWidth: 0.75
                                        )
                                    }
                                }
                                .buttonStyle(.plain)
                            }
                        }
                    }
                }
            }

            if connectedReport != nil || !resolvedWorkspace.isEmpty {
                Divider()
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        Text(String(localized: "Host Workspace Directory"))
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.secondary)
                        if isScratch {
                            Text(String(localized: "Sandbox"))
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(.orange)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(Color.orange.opacity(0.14), in: Capsule())
                        }
                        Spacer()
                        if isSwitchingActiveHostWorkspace {
                            ProgressView().controlSize(.mini)
                        }
                    }
                    HStack(spacing: 8) {
                        Menu {
                            if !workspaceChoices.isEmpty {
                                Section(String(localized: "Recent & Shared Workspaces")) {
                                    ForEach(workspaceChoices, id: \.self) { path in
                                        Button {
                                            Task { await quickSwitchActiveHostWorkspace(to: path) }
                                        } label: {
                                            Label(
                                                path,
                                                systemImage: path == resolvedWorkspace ? "checkmark" : "folder"
                                            )
                                        }
                                    }
                                }
                                Divider()
                            }
                            Button {
                                Task { await quickSwitchActiveHostWorkspace(to: "default") }
                            } label: {
                                Label(String(localized: "Use Default Workspace"), systemImage: "arrow.uturn.backward")
                            }
                        } label: {
                            HStack(spacing: 6) {
                                Text(resolvedWorkspace.isEmpty ? String(localized: "Default Host workspace") : resolvedWorkspace)
                                    .font(.system(.caption, design: .monospaced))
                                    .lineLimit(1)
                                    .truncationMode(.middle)
                                Spacer(minLength: 4)
                                Image(systemName: "chevron.up.chevron.down")
                                    .font(.system(size: 10, weight: .semibold))
                                    .foregroundStyle(.secondary)
                            }
                            .padding(.horizontal, 8)
                            .padding(.vertical, 5)
                            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 7))
                            .overlay {
                                RoundedRectangle(cornerRadius: 7)
                                    .stroke(MacDesignColor.borderSubtle, lineWidth: 0.5)
                            }
                        }
                        .menuStyle(.borderlessButton)
                        .disabled(isSwitchingActiveHostWorkspace)

                        Button(String(localized: "Browse…")) {
                            showsWorkspaceBrowserSheet = true
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .accessibilityIdentifier("mac.host.browseWorkspace")
                    }

                    if isScratch {
                        HStack(spacing: 6) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .font(.caption2)
                                .foregroundStyle(.orange)
                            Text(String(localized: "Sandbox directory notice: temporary sandbox files are not synced across hosts."))
                                .font(.caption2)
                                .foregroundStyle(.orange)
                        }
                        .padding(.horizontal, 8)
                        .padding(.vertical, 5)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 6))
                    }

                    if let feedback = workspaceSwitchFeedback {
                        Label(feedback, systemImage: "checkmark.circle.fill")
                            .font(.caption2)
                            .foregroundStyle(.green)
                    }
                }
            }
        }
        .padding(16)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.brand.opacity(0.55), lineWidth: 1.25)
        }
    }

    private func inactiveSavedHostCard(_ host: MacSavedRemoteHost) -> some View {
        let probe = hostProbeResults[host.id]
        let reachability = probe?.reachability ?? .unknown
        let isOnline = reachability == .online
        let latency = probe?.latencyMs ?? host.lastLatencyMs
        let transport = probe?.transportLabel ?? host.transportLabel
        let workspace = probe?.workspaceRoot ?? host.lastWorkspaceRoot
        let modelCount = probe?.modelCount ?? host.lastModelCount

        return HStack(alignment: .center, spacing: 10) {
            Image(systemName: "laptopcomputer")
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(isOnline ? Color.green : Color.secondary)
                .frame(width: 30, height: 30)
                .background(
                    (isOnline ? Color.green : Color.secondary).opacity(0.10),
                    in: RoundedRectangle(cornerRadius: 8)
                )
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(host.displayName)
                        .font(.callout.weight(.semibold))
                        .lineLimit(1)
                    Circle()
                        .fill(isOnline ? Color.green : Color.secondary.opacity(0.6))
                        .frame(width: 6, height: 6)
                    if isOnline {
                        Text(latency.map {
                            "\(String(localized: "Online")) · \($0)ms · \(transport)"
                        } ?? "\(String(localized: "Online")) · \(transport)")
                            .font(.caption2)
                            .foregroundStyle(.green)
                    } else {
                        Text(offlineSubtitle(for: host))
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
                HStack(spacing: 6) {
                    if !isOnline {
                        Text(URL(string: host.baseURLString)?.host ?? host.baseURLString)
                            .font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                    if let ws = workspace, !ws.isEmpty {
                        if !isOnline { Text("·").foregroundStyle(.tertiary) }
                        Label(ws, systemImage: "folder")
                            .font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                    }
                    if let modelCount {
                        Text("·").foregroundStyle(.tertiary)
                        Text(probe?.defaultModelName.map {
                            String(format: String(localized: "%lld models · Default %@"), Int64(modelCount), $0)
                        } ?? String(format: String(localized: "%lld models"), Int64(modelCount)))
                            .font(.caption2)
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                    }
                }
            }
            Spacer(minLength: 8)
            Button(reachability == .offline ? String(localized: "Reconnect") : String(localized: "Switch")) {
                switchToSavedHost(host)
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(checkingHost)
            hostRowMenu(host)
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 14)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    private func hostRowMenu(_ host: MacSavedRemoteHost) -> some View {
        Menu {
            Button(String(localized: "Rename")) {
                renameHostDraft = host.displayName
                renamingHost = host
            }
            Divider()
            Button(String(localized: "Remove"), role: .destructive) {
                hostPendingRemoval = host
            }
        } label: {
            Image(systemName: "ellipsis.circle")
                .font(.system(size: 14))
                .foregroundStyle(.secondary)
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .disabled(checkingHost)
    }

    private var activeHostStatusColor: Color {
        switch hostConnectionState {
        case .connected: return .green
        case .checking: return .orange
        case .failed: return .red
        case .notConfigured, .unverified: return .secondary
        }
    }

    private func activeHostStatusLine(latencyMs: Int?, transport: String) -> String {
        switch hostConnectionState {
        case .connected:
            if let latencyMs {
                return "\(String(localized: "Online")) · \(latencyMs)ms · \(transport)"
            }
            return "\(String(localized: "Online")) · \(transport)"
        case .checking:
            return String(localized: "Checking connection…")
        case .failed:
            return String(localized: "Offline")
        case .notConfigured, .unverified:
            return String(localized: "Unverified")
        }
    }

    private func offlineSubtitle(for host: MacSavedRemoteHost) -> String {
        if let lastConnected = host.lastConnectedAt {
            let formatter = RelativeDateTimeFormatter()
            formatter.unitsStyle = .abbreviated
            let relative = formatter.localizedString(for: lastConnected, relativeTo: Date())
            return "\(String(localized: "Offline")) · \(String(localized: "Last connected")) \(relative)"
        }
        return String(localized: "Offline")
    }

    private func selectDiscoveredLanHost(_ discovered: AppleDiscoveredLanHost) {
        lanHostBrowser.stop()
        showsLanDiscovery = false
        isAddingNewHost = true
        newHostDisplayName = discovered.displayName
        hostURL = discovered.origin.absoluteString
        hostToken = ""
        hostExpectedID = discovered.hostId ?? ""
        importedHostOrigin = discovered.origin
        markHostConfigurationEdited()
    }

    private func switchActiveHostModel(_ profile: MacRemoteModelProfile) async {
        activeSelectedHostModelID = profile.profileID
        hostModelSwitchFeedback = nil
        let latestConvID = await Task.detached(priority: .userInitiated) {
            ((try? MacApplicationPort.shared.listConversations()) ?? [])
                .sorted { $0.updatedAtMs > $1.updatedAtMs }
                .first?.id
        }.value
        if let convID = latestConvID {
            do {
                try await MacRemoteHostService.shared.updateRemoteConversationModelOverride(
                    conversationId: convID,
                    modelOverride: profile.profileID
                )
            } catch {
                settingsError = macRemoteHostUserFacingError(error)
                return
            }
        }
        hostModelSwitchFeedback = String(format: String(localized: "Selected %@"), profile.displayName)
    }

    private func quickSwitchActiveHostWorkspace(to path: String) async {
        isSwitchingActiveHostWorkspace = true
        workspaceSwitchFeedback = nil
        defer { isSwitchingActiveHostWorkspace = false }
        let latestConvID = await Task.detached(priority: .userInitiated) {
            ((try? MacApplicationPort.shared.listConversations()) ?? [])
                .sorted { $0.updatedAtMs > $1.updatedAtMs }
                .first?.id
        }.value
        guard let convID = latestConvID else {
            showsWorkspaceBrowserSheet = true
            return
        }
        do {
            let result = try await MacRemoteHostService.shared.updateRemoteConversationWorkspace(
                conversationId: convID,
                workspaceRoot: path
            )
            activeWorkspaceRoot = result.workspaceRoot
            activeWorkspaceIsScratch = result.isScratch
            if !activeRecentWorkspaces.contains(result.workspaceRoot) {
                activeRecentWorkspaces.insert(result.workspaceRoot, at: 0)
            }
            if let activeID = activeSavedHostID {
                hostConfigurationStore.updateHostMetadata(
                    id: activeID,
                    workspaceRoot: result.workspaceRoot,
                    modelCount: nil
                )
                reloadSavedHostRoster()
            }
            workspaceSwitchFeedback = String(localized: "Switched Host workspace directory.")
        } catch {
            settingsError = macRemoteHostUserFacingError(error)
        }
    }

    private func probeInactiveSavedHosts() {
        let inactiveIDs = savedHosts
            .filter { $0.id != activeSavedHostID }
            .map(\.id)
        guard !inactiveIDs.isEmpty else { return }
        Task {
            await withTaskGroup(of: MacSavedHostProbeResult.self) { group in
                for id in inactiveIDs {
                    group.addTask {
                        await MacRemoteHostService.shared.probeSavedHost(id: id)
                    }
                }
                for await result in group {
                    hostProbeResults[result.hostID] = result
                }
            }
            reloadSavedHostRoster()
        }
    }

    private func hostModelsCard(_ report: MacRemoteHostConnectionReport) -> some View {
        let profiles = remoteModelCatalog?.profiles ?? []
        let defaultProfileID = remoteModelCatalog?.defaultResolution.profileID
        let displayedCount = remoteModelCatalog?.profiles.count ?? report.modelCount
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: "cpu")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                    .frame(width: 28, height: 28)
                    .background(MacDesignColor.brand.opacity(0.10), in: RoundedRectangle(cornerRadius: 8))
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(String(localized: "Host Models"))
                            .font(.callout.weight(.semibold))
                        Text(verbatim: "\(displayedCount)")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                            .padding(.horizontal, 6)
                            .padding(.vertical, 1)
                            .background(MacDesignColor.subtleFill, in: Capsule())
                    }
                    Text(String(localized: "Models available on the connected Nola Server"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer(minLength: 8)
                if isLoadingRemoteModels {
                    ProgressView().controlSize(.small)
                } else {
                    Button {
                        guard let config = hostConfigurationStore.load() else { return }
                        let revision = hostVerificationRevision
                        let rosterID = activeSavedHostID
                        Task {
                            await refreshRemoteModelCatalog(
                                configuration: config,
                                revision: revision,
                                rosterHostID: rosterID
                            )
                        }
                    } label: {
                        Image(systemName: "arrow.clockwise")
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .help(String(localized: "Refresh Host Models"))
                }
            }

            if let error = remoteModelCatalogError {
                Text(error)
                    .font(.caption)
                    .foregroundStyle(.red)
            } else if !profiles.isEmpty {
                VStack(alignment: .leading, spacing: 5) {
                    ForEach(profiles, id: \.profileID) { profile in
                        HStack(spacing: 6) {
                            Text(profile.displayName)
                                .font(.caption.weight(.medium))
                            if profile.modelName != profile.displayName {
                                Text(profile.modelName)
                                    .font(.system(.caption2, design: .monospaced))
                                    .foregroundStyle(.secondary)
                            }
                            if defaultProfileID == profile.profileID {
                                Text(String(localized: "Default"))
                                    .font(.caption2.weight(.semibold))
                                    .foregroundStyle(MacDesignColor.brand)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 1)
                                    .background(MacDesignColor.brand.opacity(0.12), in: Capsule())
                            }
                            Spacer(minLength: 0)
                        }
                    }
                }
                .padding(.top, 2)
            } else if !isLoadingRemoteModels {
                Text(String(localized: "No models configured on this Host."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(16)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    private func hostWorkspaceCard(_ report: MacRemoteHostConnectionReport) -> some View {
        let resolvedWorkspace = activeWorkspaceRoot ?? report.workspaceRoot ?? report.defaultWorkspaceDir ?? ""
        let isScratch = activeWorkspaceRoot != nil ? activeWorkspaceIsScratch : report.isScratchWorkspace
        let sharedRoots = activeSharedRootDirs.isEmpty ? report.sharedRootDirs : activeSharedRootDirs
        return VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: "folder")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(isScratch ? Color.orange : MacDesignColor.brand)
                    .frame(width: 28, height: 28)
                    .background(
                        (isScratch ? Color.orange : MacDesignColor.brand).opacity(0.10),
                        in: RoundedRectangle(cornerRadius: 8)
                    )
                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 6) {
                        Text(String(localized: "Host Workspace Directory"))
                            .font(.callout.weight(.semibold))
                        if isScratch {
                            Text(String(localized: "Sandbox"))
                                .font(.caption2.weight(.semibold))
                                .foregroundStyle(Color.orange)
                                .padding(.horizontal, 6)
                                .padding(.vertical, 1)
                                .background(Color.orange.opacity(0.12), in: Capsule())
                        }
                    }
                    Text(resolvedWorkspace.isEmpty
                        ? String(localized: "Default Host workspace")
                        : resolvedWorkspace)
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                        .lineLimit(2)
                }
                Spacer(minLength: 8)
                Button(String(localized: "Browse / Switch Directory")) {
                    showsWorkspaceBrowserSheet = true
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .accessibilityIdentifier("mac.host.browseWorkspace")
            }

            if let feedback = workspaceSwitchFeedback {
                Label(feedback, systemImage: "checkmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.green)
            }

            if !sharedRoots.isEmpty {
                VStack(alignment: .leading, spacing: 3) {
                    Text(String(localized: "Shared Root Directories"))
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ForEach(sharedRoots, id: \.self) { root in
                        Text(root)
                            .font(.system(.caption2, design: .monospaced))
                            .foregroundStyle(.secondary)
                            .textSelection(.enabled)
                            .lineLimit(1)
                    }
                }
                .padding(.top, 2)
            }
        }
        .padding(16)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    private func messagingChannelStatusCard(_ report: MacRemoteHostConnectionReport) -> some View {
        HStack(alignment: .center, spacing: 12) {
            Image(systemName: "message.badge.waveform")
                .font(.system(size: 15, weight: .semibold))
                .foregroundStyle(report.messagingWorkerEnabled ? Color.green : Color.secondary)
                .frame(width: 30, height: 30)
                .background(
                    (report.messagingWorkerEnabled ? Color.green : Color.secondary).opacity(0.10),
                    in: RoundedRectangle(cornerRadius: 9)
                )
            VStack(alignment: .leading, spacing: 3) {
                Text(macSettingsText("mac.settings.messaging.title", "Messaging channels"))
                    .font(.callout.weight(.semibold))
                Text(String(format: macSettingsText(
                    "mac.settings.messaging.summary",
                    "%lld connected of %lld · worker %@"
                ), Int64(report.messagingConnectedCount), Int64(report.messagingChannelCount), report.messagingWorkerEnabled
                    ? macSettingsText("mac.settings.messaging.running", "running")
                    : macSettingsText("mac.settings.messaging.stopped", "stopped")))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                Text(macSettingsText(
                    "mac.settings.messaging.providers",
                    "Telegram · WhatsApp · WeChat Official Account · WeCom"
                ))
                    .font(.caption2.weight(.medium))
                    .foregroundStyle(MacDesignColor.brand)
            }
            Spacer(minLength: 12)
            if let url = report.messagingManagementURL {
                Button {
                    isOpeningHostManagement = true
                } label: {
                    HStack(spacing: 6) {
                        ZStack {
                            Image(systemName: "arrow.up.right.square")
                                .opacity(isOpeningHostManagement ? 0 : 1)
                            if isOpeningHostManagement {
                                ProgressView().controlSize(.small)
                            }
                        }
                        .frame(width: 16, height: 16)
                        .accessibilityHidden(true)
                        Text(macSettingsText("mac.settings.messaging.manage", "Manage on Nola Server"))
                    }
                }
                .buttonStyle(.bordered)
                .disabled(isOpeningHostManagement)
                .task(id: isOpeningHostManagement) {
                    guard isOpeningHostManagement else { return }
                    defer { isOpeningHostManagement = false }
                    let revision = hostVerificationRevision
                    let target = url.path
                        + (url.query.map { "?\($0)" } ?? "")
                        + (url.fragment.map { "#\($0)" } ?? "")
                    do {
                        let managementURL = try await MacRemoteHostService.shared
                            .requestWebManagementURL(target: target)
                        guard !Task.isCancelled, revision == hostVerificationRevision else { return }
                        openURL(managementURL)
                    } catch {
                        guard !Task.isCancelled, revision == hostVerificationRevision else { return }
                        settingsError = macRemoteHostUserFacingError(error)
                    }
                }
                .onDisappear { isOpeningHostManagement = false }
            }
        }
        .padding(16)
        .background(
            MacDesignColor.panel,
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
    }

    @discardableResult
    private func startHostVerification(saved: Bool) -> Task<Void, Never> {
        hostVerificationTask?.cancel()
        let task = Task {
            guard !Task.isCancelled else { return }
            if saved { await verifySavedHostConnection() }
            else { await saveAndVerifyHostConnection() }
            if !Task.isCancelled { hostVerificationTask = nil }
        }
        hostVerificationTask = task
        return task
    }

    private func leaveHostVerification() {
        hostVerificationTask?.cancel()
        hostVerificationTask = nil
        lanHostBrowser.stop()
        showsLanDiscovery = false
        if checkingHost {
            hostVerificationRevision = 0
            let hasValues = !hostURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                || !hostToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            hostConnectionState = hasValues ? .unverified : .notConfigured
        }
    }

    private func markHostConfigurationEdited() {
        hostVerificationTask?.cancel()
        hostVerificationTask = nil
        hostVerificationRevision &+= 1
        let hasValues = !hostURL.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !hostToken.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        hostConnectionState = hasValues ? .unverified : .notConfigured
    }

    private func reloadSavedHostRoster() {
        savedHosts = hostConfigurationStore.listSavedHosts()
        activeSavedHostID = hostConfigurationStore.activeHostID()
    }

    private func beginAddingNewHost() {
        isAddingNewHost = true
        newHostDisplayName = ""
        hostURL = ""
        hostToken = ""
        hostExpectedID = ""
        importedHostOrigin = nil
        remoteModelCatalog = nil
        remoteModelCatalogError = nil
        workspaceSwitchFeedback = nil
        markHostConfigurationEdited()
    }

    private func cancelAddingNewHost() {
        isAddingNewHost = false
        newHostDisplayName = ""
        startHostVerification(saved: true)
    }

    private func switchToSavedHost(_ host: MacSavedRemoteHost) {
        isAddingNewHost = false
        newHostDisplayName = ""
        guard hostConfigurationStore.selectActiveHost(id: host.id) else { return }
        reloadSavedHostRoster()
        remoteModelCatalog = nil
        remoteModelCatalogError = nil
        activeWorkspaceRoot = host.lastWorkspaceRoot
        activeWorkspaceIsScratch = false
        activeSharedRootDirs = []
        workspaceSwitchFeedback = nil
        startHostVerification(saved: true)
    }

    private func commitRenameHost() {
        guard let host = renamingHost else { return }
        if hostConfigurationStore.renameHost(id: host.id, name: renameHostDraft) {
            reloadSavedHostRoster()
        }
        renamingHost = nil
        renameHostDraft = ""
    }

    private func removeSavedHost(_ host: MacSavedRemoteHost) {
        hostVerificationRevision &+= 1
        let wasActive = host.id == activeSavedHostID
        _ = hostConfigurationStore.removeHost(id: host.id)
        reloadSavedHostRoster()
        if wasActive {
            if activeSavedHostID != nil {
                startHostVerification(saved: true)
            } else {
                hostURL = ""
                hostToken = ""
                savedHostURL = nil
                hasSavedHostToken = false
                hostExpectedID = ""
                importedHostOrigin = nil
                remoteModelCatalog = nil
                remoteModelCatalogError = nil
                activeWorkspaceRoot = nil
                activeWorkspaceIsScratch = false
                activeSharedRootDirs = []
                workspaceSwitchFeedback = nil
                withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.reveal) {
                    hostConnectionState = .notConfigured
                }
            }
        }
    }

    private func refreshRemoteModelCatalog(
        configuration: MacRemoteHostConfiguration,
        revision: Int,
        rosterHostID: String?
    ) async {
        isLoadingRemoteModels = true
        remoteModelCatalogError = nil
        defer {
            if revision == hostVerificationRevision {
                isLoadingRemoteModels = false
            }
        }
        do {
            let catalog = try await MacRemoteHostService.shared.fetchRemoteModelCatalog(
                configuration: configuration
            )
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            remoteModelCatalog = catalog
            if let rosterHostID {
                hostConfigurationStore.updateHostMetadata(
                    id: rosterHostID,
                    workspaceRoot: nil,
                    modelCount: catalog.profiles.count
                )
                reloadSavedHostRoster()
            }
        } catch {
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            remoteModelCatalogError = macRemoteHostUserFacingError(error)
        }
    }

    private func verifySavedHostConnection() async {
        hostVerificationRevision &+= 1
        let revision = hostVerificationRevision
        defer {
            if Task.isCancelled, revision == hostVerificationRevision {
                hostVerificationRevision = 0
                hostConnectionState = savedHostURL == nil ? .notConfigured : .unverified
            }
        }
        // Loading the credential and saved address may involve Keychain and
        // the local service. Only the Connections page needs either of them.
        let loaded = await Task.detached(priority: .userInitiated) { [hostConfigurationStore] in
            (
                display: hostConfigurationStore.displayValues(),
                hosts: hostConfigurationStore.listSavedHosts(),
                activeID: hostConfigurationStore.activeHostID()
            )
        }.value
        guard !Task.isCancelled, revision == hostVerificationRevision else { return }
        savedHosts = loaded.hosts
        activeSavedHostID = loaded.activeID
        hostURL = loaded.display.url
        savedHostURL = loaded.display.url.isEmpty ? nil : URL(string: loaded.display.url)
        hasSavedHostToken = !loaded.display.token.isEmpty
        hostExpectedID = loaded.display.hostID
        guard let url = savedHostURL, hasSavedHostToken else {
            remoteModelCatalog = nil
            activeWorkspaceRoot = nil
            activeSharedRootDirs = []
            hostConnectionState = .notConfigured
            return
        }
        hostConnectionState = .checking
        let configuration = MacRemoteHostConfiguration(
            baseURL: url,
            token: loaded.display.token,
            expectedHostID: loaded.display.hostID
        )
        do {
            let report = try await MacRemoteHostService.shared.testConnection(configuration: configuration)
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            activeWorkspaceRoot = report.workspaceRoot ?? report.defaultWorkspaceDir
            activeWorkspaceIsScratch = report.isScratchWorkspace
            activeSharedRootDirs = report.sharedRootDirs
            activeRecentWorkspaces = report.recentWorkspaces
            if let activeID = activeSavedHostID {
                hostConfigurationStore.updateHostMetadata(
                    id: activeID,
                    workspaceRoot: activeWorkspaceRoot,
                    modelCount: report.modelCount,
                    latencyMs: report.latencyMs,
                    transportLabel: report.transportLabel
                )
                reloadSavedHostRoster()
            }
            hostConnectionState = .connected(report)
            probeInactiveSavedHosts()
            await refreshRemoteModelCatalog(
                configuration: MacRemoteHostConfiguration(
                    baseURL: url,
                    token: loaded.display.token,
                    expectedHostID: report.hostID
                ),
                revision: revision,
                rosterHostID: activeSavedHostID
            )
        } catch {
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            hostConnectionState = .failed(macRemoteHostUserFacingError(error))
        }
    }

    private func saveAndVerifyHostConnection() async {
        let normalizedURL = hostURL.trimmingCharacters(in: .whitespacesAndNewlines)
        guard let url = AppleHostConnectionSetup.endpoint(normalizedURL) else {
            hostConnectionState = .failed(
                macSettingsText("mac.settings.host.invalid", "Enter a valid Host URL and access token.")
            )
            return
        }
        hostVerificationRevision &+= 1
        let revision = hostVerificationRevision
        hostConnectionState = .checking
        let enteredToken = hostToken
        let importedIdentity = importedHostOrigin.flatMap {
            AppleHostConnectionSetup.sameOrigin($0, url) ? hostExpectedID : nil
        }
        do {
            let draft = try await Task.detached(priority: .userInitiated) { [hostConfigurationStore] in
                try hostConfigurationStore.configurationForDraft(
                    url: url, enteredToken: enteredToken, importedIdentity: importedIdentity)
            }.value
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            guard let draft else {
                hostConnectionState = .failed(macSettingsText("mac.settings.host.invalid", "Enter a valid Host URL and access token."))
                return
            }
            let report = try await MacRemoteHostService.shared.testConnection(configuration: draft)
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            let trimmedCustomName = newHostDisplayName.trimmingCharacters(in: .whitespacesAndNewlines)
            let resolvedDisplayName = trimmedCustomName.isEmpty ? report.displayName : trimmedCustomName
            let verifiedConfig = MacRemoteHostConfiguration(
                baseURL: url,
                token: draft.token,
                expectedHostID: report.hostID
            )
            let savedEntry = try hostConfigurationStore.upsertHost(
                verifiedConfig,
                displayName: resolvedDisplayName,
                makeActive: true
            )
            hostConfigurationStore.updateHostMetadata(
                id: savedEntry.id,
                workspaceRoot: report.workspaceRoot ?? report.defaultWorkspaceDir,
                modelCount: report.modelCount,
                latencyMs: report.latencyMs,
                transportLabel: report.transportLabel
            )
            reloadSavedHostRoster()
            isAddingNewHost = false
            newHostDisplayName = ""
            hostURL = normalizedURL
            hostToken = ""
            savedHostURL = url
            hasSavedHostToken = true
            importedHostOrigin = nil
            hostExpectedID = report.hostID
            activeWorkspaceRoot = report.workspaceRoot ?? report.defaultWorkspaceDir
            activeWorkspaceIsScratch = report.isScratchWorkspace
            activeSharedRootDirs = report.sharedRootDirs
            activeRecentWorkspaces = report.recentWorkspaces
            workspaceSwitchFeedback = nil
            withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.reveal) {
                hostConnectionState = .connected(report)
            }
            probeInactiveSavedHosts()
            await refreshRemoteModelCatalog(
                configuration: verifiedConfig,
                revision: revision,
                rosterHostID: savedEntry.id
            )
        } catch {
            guard !Task.isCancelled, revision == hostVerificationRevision else { return }
            hostConnectionState = .failed(macRemoteHostUserFacingError(error))
        }
    }

    private func removeHostConnection() {
        if let activeID = activeSavedHostID,
           let activeHost = savedHosts.first(where: { $0.id == activeID }) {
            removeSavedHost(activeHost)
            return
        }
        hostVerificationRevision &+= 1
        do {
            try hostConfigurationStore.save(url: "", token: "", hostID: nil)
        } catch {
            hostConnectionState = .failed(error.localizedDescription)
            return
        }
        reloadSavedHostRoster()
        hostURL = ""
        hostToken = ""
        savedHostURL = nil
        hasSavedHostToken = false
        hostExpectedID = ""
        importedHostOrigin = nil
        remoteModelCatalog = nil
        activeWorkspaceRoot = nil
        activeWorkspaceIsScratch = false
        activeSharedRootDirs = []
        withAnimation(reduceMotion ? nil : MacDesignTokens.Motion.reveal) {
            hostConnectionState = .notConfigured
        }
    }

    private func scheduleProviderSummaryRefresh() {
        providerSummaryTask?.cancel()
        providerSummaryTask = Task { @MainActor in
            await refreshProviderSummary()
        }
    }

    private func refreshProviderSummary() async {
        providerSummaryGeneration &+= 1
        let generation = providerSummaryGeneration
        let counts = await Task.detached(priority: .userInitiated) { () -> (endpoints: Int, chatModels: Int) in
            let port = MacApplicationPort.shared
            let configStore = MacAppleChatConfigurationStore(applicationPort: port)
            let profiles = (try? port.listModelProfiles()) ?? []
            let legacyEndpoints = (try? configStore.endpointSnapshot(from: profiles, includeCredentials: false).endpoints) ?? []
            let managedConnections = (try? MacModelConnectionService(application: port).connections()) ?? []
            var distinctKeys = Set<String>()
            var managedIDs = Set<String>()
            var managedURLs = Set<String>()
            for connection in managedConnections {
                let id = connection.id.trimmingCharacters(in: .whitespacesAndNewlines)
                if !id.isEmpty {
                    distinctKeys.insert("conn:\(id)")
                    managedIDs.insert(id)
                }
                let normalizedURL = connection.document.connection.base_url
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                    .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                    .lowercased()
                if !normalizedURL.isEmpty {
                    managedURLs.insert(normalizedURL)
                }
            }
            for endpoint in legacyEndpoints {
                let normalizedURL = endpoint.baseURL
                    .trimmingCharacters(in: .whitespacesAndNewlines)
                    .trimmingCharacters(in: CharacterSet(charactersIn: "/"))
                    .lowercased()
                if managedIDs.contains(endpoint.id) || (!normalizedURL.isEmpty && managedURLs.contains(normalizedURL)) {
                    continue
                }
                distinctKeys.insert("legacy:\(endpoint.id)")
            }
            let models = configStore.configuredModels(from: profiles)
            return (distinctKeys.count, models.count)
        }.value
        guard !Task.isCancelled, providerSummaryGeneration == generation else { return }
        providerEndpointCount = counts.endpoints
        providerChatModelCount = counts.chatModels
    }

    private func importHostConnectionSetupFromPasteboard() {
        guard let text = connectionPasteboard.string(forType: .string),
              let setup = MacNolaServerConnectionSetup.decode(text) else {
            hostConnectionState = .failed(
                macSettingsText(
                    "mac.settings.host.invalid_setup",
                    "The clipboard does not contain a valid Nola Server connection setup."
                )
            )
            return
        }
        hostURL = setup.origin.absoluteString
        hostToken = setup.accessToken
        hostExpectedID = setup.hostID
        importedHostOrigin = setup.origin
        markHostConfigurationEdited()
    }

    @ViewBuilder
    private func settingsSections(for category: MacSettingsCategory) -> some View {
        switch category {
        case .general:
            Section { AppleAppearancePicker() }
            Section(macSettingsText("mac.settings.section.interaction", "Input & Navigation")) {
                Picker(
                    macSettingsText("mac.settings.send_shortcut", "Send message with"),
                    selection: Binding(
                        get: { sendShortcut },
                        set: { value in
                            sendShortcut = value
                            MacAssistantPreferences.setSendShortcut(value)
                        }
                    )
                ) {
                    Text(verbatim: "Return").tag("enter")
                    Text(verbatim: "⌘ + Return").tag("cmd_enter")
                }
                Picker(
                    macSettingsText("mac.settings.initial_section", "Start in"),
                    selection: Binding(
                        get: { initialSection },
                        set: { value in
                            initialSection = value
                            MacAssistantPreferences.setInitialSection(value)
                        }
                    )
                ) {
                    ForEach(MacWorkspaceSection.sidebarSections) { section in
                        Text(section.title).tag(section.rawValue)
                    }
                }
                LabeledContent(macSettingsText("mac.settings.language", "Language")) {
                    Button(macSettingsText("mac.settings.open_language_settings", "System Language Settings…")) {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Localization-Settings.extension") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                }
            }
            notificationSettingsSections
            Section { AppleSoftwareUpdateSection() }
            Section(macSettingsText("mac.settings.section.startup", "Startup")) {
                Toggle(macSettingsText("mac.settings.launch_at_login", "Launch Nola at login"), isOn: $launchAtLogin)
                    .toggleStyle(.macSwitch)
                    .onChange(of: launchAtLogin) { _, enabled in
                        do {
                            try MacLaunchAtLoginService.setEnabled(enabled)
                        } catch {
                            launchAtLogin = MacLaunchAtLoginService.isEnabled
                            settingsError = error.localizedDescription
                        }
                    }
            }
        case .providers:
            Section(macSettingsText("mac.settings.section.provider", "API Providers")) {
                Text(macSettingsText(
                    "mac.settings.provider.detail",
                    "Manage multiple endpoints and models in Model Center. Priorities, order, and allowed uses determine which models are available."
                ))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                LabeledContent(macSettingsText("mac.settings.provider.endpoints", "Endpoints")) {
                    Text(providerEndpointCount, format: .number)
                }
                LabeledContent(macSettingsText("mac.settings.provider.chat_models", "Chat models")) {
                    Text(providerChatModelCount, format: .number)
                }
                MacSettingsDefaultChatModelSummary(preference: defaultChatModel) { remoteProfileID in
                    if let openModels { openModels(remoteProfileID) }
                    else {
                        MacModelCenterNavigationState.shared.showSelectedModel(remoteProfileID: remoteProfileID)
                        openWindow(id: "model-center")
                    }
                }
                HStack(spacing: 10) {
                    Button {
                        if let openModels { openModels(nil) }
                        else {
                            MacModelCenterNavigationState.shared.showRemoteModels()
                            openWindow(id: "model-center")
                        }
                    } label: {
                        Label(
                            macSettingsText("mac.settings.provider.open_model_center", "Manage API Models"),
                            systemImage: "arrow.up.forward.app"
                        )
                    }
                    .buttonStyle(.nolaProminent)

                    Button {
                        MacModelCenterNavigationState.shared.showLocalModels()
                        openWindow(id: "model-center")
                    } label: {
                        Label(
                            macSettingsText("mac.settings.provider.manage_local_models", "Manage Local Models"),
                            systemImage: "cpu"
                        )
                    }
                    .buttonStyle(.bordered)
                }
            }

        case .agent:
            Section(macSettingsText("mac.settings.section.conversation_defaults", "Conversation Defaults")) {
                Text(macSettingsText("mac.settings.agent.defaults_detail", "These defaults apply globally. Individual conversations can choose whether to use memory and retrieval."))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                Picker(
                    macSettingsText("mac.settings.agent.default_execution_backend", "Default execution engine"),
                    selection: Binding(
                        get: { defaultExecutionBackend },
                        set: { value in
                            defaultExecutionBackend = value
                            MacAssistantPreferences.setDefaultExecutionBackend(value)
                        }
                    )
                ) {
                    Text(verbatim: "Nola").tag("nola")
                    Text(verbatim: "Codex").tag("codex")
                    Text(verbatim: "Claude Code").tag("claude_code")
                    Text(verbatim: "Antigravity").tag("antigravity")
                    Text(verbatim: "OpenCode").tag("opencode")
                }
                Picker(
                    macSettingsText("mac.settings.agent.default_permission", "Default permission mode"),
                    selection: Binding(
                        get: { defaultPermissionProfile },
                        set: { value in
                            defaultPermissionProfile = value
                            MacAssistantPreferences.setDefaultPermissionProfile(value)
                        }
                    )
                ) {
                    Text(String(localized: "Cautious")).tag("cautious")
                    Text(String(localized: "Allow All")).tag("allow_all")
                }
                Picker(
                    macSettingsText("mac.settings.agent.default_reasoning", "Default reasoning effort"),
                    selection: Binding(
                        get: { defaultReasoningEffort },
                        set: { value in
                            defaultReasoningEffort = value
                            MacAssistantPreferences.setDefaultReasoningEffort(value)
                        }
                    )
                ) {
                    Text(String(localized: "Automatic")).tag("automatic")
                    Text(verbatim: "None").tag("none")
                    Text(verbatim: "Low").tag("low")
                    Text(verbatim: "Medium").tag("medium")
                    Text(verbatim: "High").tag("high")
                    Text(verbatim: "XHigh").tag("xhigh")
                    Text(verbatim: "Max").tag("max")
                }
                Picker(
                    macSettingsText("mac.settings.agent.response_style", "Response style"),
                    selection: Binding(
                        get: { defaultResponseStyle },
                        set: { value in
                            defaultResponseStyle = value
                            MacAssistantPreferences.setDefaultResponseStyle(value)
                        }
                    )
                ) {
                    Text(String(localized: "Concise")).tag("concise")
                    Text(String(localized: "Balanced")).tag("balanced")
                    Text(String(localized: "Detailed")).tag("detailed")
                }
                Picker(
                    macSettingsText("mac.settings.agent.auto_compact", "Auto-compact context at"),
                    selection: Binding(
                        get: { autoCompactTriggerPercent },
                        set: { value in
                            autoCompactTriggerPercent = value
                            MacAssistantPreferences.setAutoCompactTriggerPercent(value)
                        }
                    )
                ) {
                    ForEach([70, 75, 80, 85, 90], id: \.self) { pct in
                        Text(verbatim: "\(pct)%").tag(pct)
                    }
                }
                LabeledContent(macSettingsText("mac.settings.agent.default_workspace", "Default workspace")) {
                    HStack(spacing: 8) {
                        Text(defaultWorkspacePath.isEmpty ? String(localized: "None") : defaultWorkspacePath)
                            .font(.caption.monospaced())
                            .foregroundStyle(.secondary)
                            .lineLimit(1)
                            .truncationMode(.middle)
                            .frame(maxWidth: 220, alignment: .trailing)
                        Button(String(localized: "Choose…")) {
                            let panel = NSOpenPanel()
                            panel.canChooseFiles = false
                            panel.canChooseDirectories = true
                            panel.allowsMultipleSelection = false
                            if panel.runModal() == .OK, let url = panel.url {
                                defaultWorkspacePath = url.path
                                MacAssistantPreferences.setDefaultWorkspacePath(url.path)
                            }
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        if !defaultWorkspacePath.isEmpty {
                            Button(String(localized: "Clear")) {
                                defaultWorkspacePath = ""
                                MacAssistantPreferences.setDefaultWorkspacePath("")
                            }
                            .buttonStyle(.borderless)
                            .controlSize(.small)
                        }
                    }
                }
                Toggle(
                    macSettingsText("mac.settings.agent.memory_default", "Use long-term memory by default"),
                    isOn: Binding(
                        get: { memoryEnabled },
                        set: { enabled in
                            memoryEnabled = enabled
                            MacAssistantPreferences.setMemoryEnabled(enabled)
                        }
                    )
                )
                .toggleStyle(.macSwitch)
                Toggle(
                    macSettingsText("mac.settings.agent.retrieval_default", "Use retrieval by default"),
                    isOn: Binding(
                        get: { retrievalEnabled },
                        set: { enabled in
                            retrievalEnabled = enabled
                            MacAssistantPreferences.setRetrievalEnabled(enabled)
                        }
                    )
                )
                .toggleStyle(.macSwitch)
            }
            Section(macSettingsText("mac.settings.section.long_term_memory", "Long-term Memory")) {
                VStack(alignment: .leading, spacing: 7) {
                    Text(macSettingsText("mac.settings.agent.user_preferences", "User preferences"))
                        .font(.callout.weight(.medium))
                    TextEditor(text: $userPreferences)
                        .onChange(of: userPreferences) { _, value in
                            MacAssistantPreferences.setUserPreferences(value)
                        }
                        .font(.body)
                        .scrollContentBackground(.hidden)
                        .padding(8)
                        .frame(minHeight: 120)
                        .accessibilityLabel(macSettingsText("mac.settings.agent.user_preferences", "User preferences"))
                        .background(MacDesignColor.subtleFill)
                        .clipShape(RoundedRectangle(cornerRadius: MacDesignTokens.Radius.field))
                        .overlay {
                            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.field)
                                .stroke(MacDesignColor.borderSubtle, lineWidth: 0.75)
                        }
                }
                Button {
                    openWindow(id: "memory-center")
                } label: {
                    Label(
                        macSettingsText("mac.settings.agent.open_memory_center", "Open Memory Center"),
                        systemImage: "brain.head.profile"
                    )
                    .foregroundStyle(MacDesignColor.brand)
                }
                .buttonStyle(.plain)
                Label(
                    macSettingsText("mac.settings.agent.auto_saved", "Changes are saved automatically on this Mac."),
                    systemImage: "checkmark.circle"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }

        case .connections:
            Section(macSettingsText("mac.settings.server.section", "Share This Mac")) {
                managedServerControlCard
            }
            Section {
                savedHostsRosterCard
            } header: {
                HStack(spacing: 8) {
                    Text(String(localized: "Hosts Management"))
                    Spacer()
                    Button {
                        if showsLanDiscovery {
                            lanHostBrowser.stop()
                            showsLanDiscovery = false
                        } else {
                            showsLanDiscovery = true
                            lanHostBrowser.start()
                        }
                    } label: {
                        Label(
                            showsLanDiscovery
                                ? String(localized: "Stop Scan")
                                : String(localized: "Scan LAN"),
                            systemImage: showsLanDiscovery ? "stop.circle" : "bonjour"
                        )
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(checkingHost)
                    .accessibilityIdentifier("mac.host.scanLan")
                    if isAddingNewHost {
                        Button(String(localized: "Cancel")) {
                            cancelAddingNewHost()
                        }
                        .buttonStyle(.bordered)
                        .controlSize(.small)
                        .disabled(checkingHost)
                    } else {
                        Button {
                            beginAddingNewHost()
                        } label: {
                            Label(String(localized: "Add Host"), systemImage: "plus")
                        }
                        .buttonStyle(.nolaProminent)
                        .tint(MacDesignColor.brand)
                        .controlSize(.small)
                        .disabled(checkingHost)
                        .accessibilityIdentifier("mac.host.addToRoster")
                    }
                }
            }
            Section(
                isAddingNewHost
                    ? String(localized: "Add Nola Server")
                    : macSettingsText("mac.settings.section.connected_host", "Connect to a Nola Server")
            ) {
                hostConnectionStatusCard
                Button {
                    importHostConnectionSetupFromPasteboard()
                } label: {
                    Label(
                        macSettingsText("mac.settings.host.paste_setup", "Paste Connection Setup"),
                        systemImage: "doc.on.clipboard"
                    )
                }
                .buttonStyle(.bordered)
                .disabled(checkingHost)
                .accessibilityIdentifier("mac.host.pasteSetup")
                if isAddingNewHost {
                    VStack(alignment: .leading, spacing: 7) {
                        Text(String(localized: "Display name (optional)"))
                            .font(.callout.weight(.semibold))
                        TextField(
                            String(localized: "Display name (optional)"),
                            text: $newHostDisplayName,
                            prompt: Text(String(localized: "e.g. Studio Mac"))
                        )
                        .labelsHidden()
                        .disabled(checkingHost)
                        .textFieldStyle(.roundedBorder)
                        .frame(maxWidth: .infinity)
                        .controlSize(.large)
                    }
                }
                VStack(alignment: .leading, spacing: 7) {
                    Text(macSettingsText("mac.settings.host.url", "Nola Server URL"))
                        .font(.callout.weight(.semibold))
                    TextField(macSettingsText("mac.settings.host.url", "Nola Server URL"), text: Binding(get: { hostURL }, set: { value in
                        guard MacHostURLDraftEdit.apply(
                            newURL: value,
                            hostURL: &hostURL,
                            hostToken: &hostToken,
                            hostExpectedID: &hostExpectedID,
                            importedHostOrigin: &importedHostOrigin
                        ) else { return }
                        markHostConfigurationEdited()
                    }), prompt: Text("https://studio-mac.local:5001"))
                        .labelsHidden()
                        .accessibilityLabel(macSettingsText("mac.settings.host.url", "Nola Server URL"))
                        .accessibilityIdentifier("mac.host.url")
                        .disabled(checkingHost)
                        .textContentType(.URL)
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity)
                        .controlSize(.large)
                }
                VStack(alignment: .leading, spacing: 7) {
                    Text(macSettingsText("mac.settings.host.token", "Access token"))
                        .font(.callout.weight(.semibold))
                    SecureField(macSettingsText("mac.settings.host.token", "Access token"), text: Binding(get: { hostToken }, set: { value in
                            if value != hostToken { importedHostOrigin = nil; hostExpectedID = "" }
                            hostToken = value
                            markHostConfigurationEdited()
                        }),
                        prompt: Text(hasSavedHostToken && draftMatchesSavedHost
                            ? "••••••••" : macSettingsText("mac.settings.host.token", "Access token")))
                        .labelsHidden()
                        .accessibilityLabel(macSettingsText("mac.settings.host.token", "Access token"))
                        .textContentType(.password)
                        .disabled(checkingHost)
                        .textFieldStyle(.roundedBorder)
                        .multilineTextAlignment(.leading)
                        .frame(maxWidth: .infinity)
                        .controlSize(.large)
                }
                Label(
                    macSettingsText("mac.settings.host.security", "The access token is stored in Keychain and is sent only to this Nola Server."),
                    systemImage: "lock.shield"
                )
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                HStack(spacing: 10) {
                    if savedHostURL != nil, !isAddingNewHost {
                        Button(role: .destructive) {
                            showsRemoveHostConfirmation = true
                        } label: {
                            Label(
                                macSettingsText("mac.settings.host.remove", "Remove Connection"),
                                systemImage: "trash"
                            )
                        }
                        .buttonStyle(.bordered)
                        .disabled(checkingHost)
                        .accessibilityIdentifier("mac.host.remove")
                        .controlSize(.regular)
                    }
                    Spacer(minLength: 12)
                    if checkingHost {
                        Button(macSettingsText("mac.settings.host.cancel_verification", "Cancel Verification")) {
                            markHostConfigurationEdited()
                        }
                        .accessibilityIdentifier("mac.host.cancelVerification")
                    }
                    Button {
                        startHostVerification(saved: false)
                    } label: {
                        if case .checking = hostConnectionState {
                            Text(macSettingsText("mac.settings.host.status.checking", "Verifying connection…"))
                        } else {
                            Label(hostPrimaryActionTitle, systemImage: "checkmark.shield")
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .tint(MacDesignColor.brand)
                    .controlSize(.large)
                    .disabled(checkingHost || !canVerifyHostDraft)
                    .accessibilityIdentifier("mac.host.verify")
                }
                if case .connected(let report) = hostConnectionState {
                    hostModelsCard(report)
                    hostWorkspaceCard(report)
                    messagingChannelStatusCard(report)
                }
                DisclosureGroup {
                    VStack(alignment: .leading, spacing: 9) {
                        Text(verbatim: "nola server --host 0.0.0.0 --port 5001")
                            .font(.system(.callout, design: .monospaced, weight: .medium))
                            .textSelection(.enabled)
                            .padding(.horizontal, 12)
                            .frame(maxWidth: .infinity, minHeight: 36, alignment: .leading)
                            .background(
                                MacDesignColor.subtleFill,
                                in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.field)
                            )
                        Text(macSettingsText(
                            "mac.settings.host.guide.copy",
                            "Copy the address and startup access token below. Use a trusted private network or HTTPS."
                        ))
                        .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(.top, 8)
                } label: {
                    Label(
                        macSettingsText(
                            "mac.settings.host.guide.start",
                            "On the server device, start Nola Server and keep it running."
                        ),
                        systemImage: "terminal"
                    )
                }
                .disclosureGroupStyle(MacRowDisclosureStyle())
                .font(.callout)
                .foregroundStyle(.secondary)
            }

        case .data:
            Section(macSettingsText("mac.settings.section.data_sources", "Data Sources")) {
                LazyVGrid(
                    columns: [GridItem(.adaptive(minimum: 220), spacing: 12)],
                    alignment: .leading,
                    spacing: 12
                ) {
                    MacSettingsDestinationCard(
                        title: macSettingsText("mac.settings.data.open_center", "Open Data Center"),
                        symbol: "square.stack.3d.up",
                        tint: .cyan
                    ) { openWindow(id: "data-center") }
                    MacSettingsDestinationCard(
                        title: macSettingsText("mac.settings.data.management", "Data Management"),
                        symbol: "externaldrive",
                        tint: .orange
                    ) { openWindow(id: "data-management") }
                    MacSettingsDestinationCard(
                        title: String(localized: "System Access"),
                        symbol: "wrench.and.screwdriver",
                        tint: .green
                    ) { openWindow(id: "capability-center") }
                }
                .padding(.vertical, 4)
            }

        case .diagnostics:
            Section(macSettingsText("mac.settings.section.logging", "Logging")) {
                Toggle(macSettingsText("mac.settings.diagnostics.enable_logging", "Enable debug logging"), isOn: $debugLoggingEnabled)
                    .toggleStyle(.macSwitch)
                    .onChange(of: debugLoggingEnabled) { _, _ in
                        MacDebugLoggingConfiguration.apply()
                    }
                Picker(macSettingsText("mac.settings.diagnostics.log_detail", "Log detail"), selection: $debugLoggingLevel) {
                    Text(String(localized: "Errors")).tag("error")
                    Text(String(localized: "Warnings")).tag("warn")
                    Text(macSettingsText("mac.settings.diagnostics.info", "Info")).tag("info")
                    Text(macSettingsText("mac.settings.diagnostics.debug", "Debug")).tag("debug")
                    Text(macSettingsText("mac.settings.diagnostics.trace", "Trace")).tag("trace")
                }
                .disabled(!debugLoggingEnabled)
                .onChange(of: debugLoggingLevel) { _, _ in
                    MacDebugLoggingConfiguration.apply()
                }
                Text(macSettingsText("mac.settings.diagnostics.privacy", "Warnings and errors are always recorded. Detailed logs stay on this Mac, rotate automatically, and exclude message content, credentials, full URLs, and file paths."))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            Section(macSettingsText("mac.settings.section.diagnostic_tools", "Diagnostic Tools")) {
                Button(macSettingsText("mac.settings.diagnostics.open", "Open Diagnostics")) {
                    openWindow(id: "diagnostics-center")
                }
            }

        case .notifications:
            notificationSettingsSections
        }
    }

    @ViewBuilder
    private var notificationSettingsSections: some View {
        Section(macSettingsText("mac.settings.category.notifications", "Notifications")) {
            Text(macSettingsText("mac.settings.notifications.detail", "Nola can notify you when a long-running local or connected-host agent finishes while the app is in the background."))
                .font(.callout)
                .foregroundStyle(.secondary)
            notificationAuthorizationCard
            if let notificationFeedback {
                if MacNotificationAuthorizationPolicy.needsSystemSettings(notificationAuthorizationStatus) {
                    MacInlineNotice(
                        title: macSettingsText("mac.notifications.status.disabled", "Notifications disabled"),
                        message: notificationFeedback,
                        kind: .warning,
                        actionTitle: macSettingsText("mac.notifications.permission.settings", "Open Settings"),
                        action: openNotificationSystemSettings,
                        dismiss: { self.notificationFeedback = nil }
                    )
                    .macDisclosureTransition(reduceMotion: reduceMotion)
                } else {
                    MacInlineNotice(
                        title: macSettingsText("mac.notifications.status.disabled", "Notifications disabled"),
                        message: notificationFeedback,
                        kind: .warning,
                        dismiss: { self.notificationFeedback = nil }
                    )
                    .macDisclosureTransition(reduceMotion: reduceMotion)
                }
            }
            Toggle(isOn: $notificationsEnabled) {
                HStack(spacing: 8) {
                    Text(macSettingsText("mac.settings.notifications.enable", "Enable notifications"))
                    if isUpdatingNotificationSettings {
                        ProgressView()
                            .controlSize(.small)
                            .accessibilityLabel(macSettingsText("mac.settings.notifications.updating", "Updating notification permission"))
                    }
                }
            }
            .toggleStyle(.macSwitch)
            .disabled(isUpdatingNotificationSettings)
            .onChange(of: notificationsEnabled) { _, enabled in
                guard !isUpdatingNotificationSettings else { return }
                isUpdatingNotificationSettings = true
                Task {
                    let actual = await MacRunNotificationService.shared.setNotificationsEnabled(enabled)
                    notificationsEnabled = actual
                    await refreshNotificationAuthorization()
                    if enabled, !actual {
                        notificationFeedback = notificationPermissionFailureMessage
                    } else if !enabled {
                        notificationFeedback = nil
                    }
                    isUpdatingNotificationSettings = false
                }
            }
        }
        Section(macSettingsText("mac.settings.section.events", "Events")) {
            Toggle(macSettingsText("mac.settings.notifications.agent_completion", "Agent completion notifications"), isOn: $agentCompletionNotifications)
                .toggleStyle(.macSwitch)
                .onChange(of: agentCompletionNotifications) { _, enabled in
                    Task {
                        let actual = await MacRunNotificationService.shared.setAgentCompletionEnabled(enabled)
                        if actual != enabled {
                            agentCompletionNotifications = actual
                            if enabled {
                                notificationFeedback = notificationPermissionFailureMessage
                            }
                        }
                        await refreshNotificationAuthorization()
                    }
                }
                .disabled(!notificationsEnabled)
            Toggle(macSettingsText("mac.settings.notifications.step_guidance", "Step guidance"), isOn: $stepGuidanceEnabled)
                .toggleStyle(.macSwitch)
                .disabled(!notificationsEnabled)
            Toggle(macSettingsText("mac.settings.notifications.calendar", "Aggregate calendar notifications"), isOn: $aggregateCalendarNotifications)
                .toggleStyle(.macSwitch)
                .disabled(!notificationsEnabled)
        }
        Section(macSettingsText("mac.settings.section.delivery", "Delivery")) {
            Picker(macSettingsText("mac.settings.notifications.frequency", "Notification frequency"), selection: $notificationFrequency) {
                Text(macSettingsText("mac.settings.notifications.daily", "Daily")).tag("daily")
                Text(macSettingsText("mac.settings.notifications.weekly", "Weekly")).tag("weekly")
                Text(macSettingsText("mac.settings.notifications.immediate", "Immediate")).tag("immediate")
            }
            .disabled(!notificationsEnabled)
        }
        Section(macSettingsText("mac.settings.section.related_tools", "Related Tools")) {
            Button(macSettingsText("mac.settings.notifications.open_automations", "Open Automations")) {
                openWindow(id: "automation-center")
            }
            Button(macSettingsText("mac.settings.notifications.open_activity", "Open Activity Center")) {
                openWindow(id: "activity-center")
            }
        }
    }

    private var notificationAuthorizationCard: some View {
        HStack(spacing: 10) {
            Image(systemName: notificationAuthorizationSymbol)
                .font(.system(size: 13, weight: .semibold))
                .foregroundStyle(notificationAuthorizationTint)
                .frame(width: 28, height: 28)
                .background(
                    notificationAuthorizationTint.opacity(0.10),
                    in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control)
                )

            VStack(alignment: .leading, spacing: 2) {
                Text(notificationAuthorizationTitle)
                    .font(.system(size: 12.5, weight: .semibold))
                Text(notificationAuthorizationDetail)
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }

            Spacer(minLength: 12)

            if isUpdatingNotificationSettings {
                ProgressView()
                    .controlSize(.small)
            } else if MacNotificationAuthorizationPolicy.needsSystemSettings(notificationAuthorizationStatus) {
                Button(
                    macSettingsText("mac.notifications.permission.settings", "Open Settings"),
                    action: openNotificationSystemSettings
                )
                .controlSize(.small)
            }
        }
        .padding(10)
        .background(
            notificationAuthorizationTint.opacity(0.055),
            in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel)
        )
        .overlay {
            RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel)
                .stroke(notificationAuthorizationTint.opacity(0.14), lineWidth: 0.5)
        }
        .animation(
            reduceMotion ? nil : MacDesignTokens.Motion.responsive,
            value: notificationAuthorizationStatus.rawValue
        )
    }

    private var notificationAuthorizationTitle: String {
        switch notificationAuthorizationStatus {
        case .authorized, .provisional, .ephemeral:
            macSettingsText("mac.notifications.status.enabled", "Notifications enabled")
        case .denied:
            macSettingsText("mac.notifications.status.disabled", "Notifications disabled")
        case .notDetermined:
            macSettingsText("mac.notifications.status.unconfigured", "Notifications not configured")
        @unknown default:
            macSettingsText("mac.notifications.status.unavailable", "Notification status unavailable")
        }
    }

    private var notificationAuthorizationDetail: String {
        switch notificationAuthorizationStatus {
        case .authorized, .provisional, .ephemeral:
            macSettingsText("mac.settings.notifications.permission_enabled_detail", "Nola can deliver selected events while the app is in the background.")
        case .denied:
            macSettingsText("mac.settings.notifications.permission_denied_detail", "macOS is blocking delivery. Change the permission in System Settings to enable it.")
        case .notDetermined:
            macSettingsText("mac.settings.notifications.permission_not_requested_detail", "Turn on notifications below to request permission from macOS.")
        @unknown default:
            macSettingsText("mac.settings.notifications.permission_unknown_detail", "Nola could not read the current macOS notification permission.")
        }
    }

    private var notificationAuthorizationSymbol: String {
        switch notificationAuthorizationStatus {
        case .authorized, .provisional, .ephemeral: "checkmark.circle.fill"
        case .denied: "bell.slash.fill"
        case .notDetermined: "bell.badge"
        @unknown default: "exclamationmark.triangle.fill"
        }
    }

    private var notificationAuthorizationTint: Color {
        switch notificationAuthorizationStatus {
        case .authorized, .provisional, .ephemeral: .green
        case .denied: .orange
        case .notDetermined: MacDesignColor.brand
        @unknown default: .secondary
        }
    }

    private var notificationPermissionFailureMessage: String {
        if MacNotificationAuthorizationPolicy.needsSystemSettings(notificationAuthorizationStatus) {
            return macSettingsText(
                "mac.settings.notifications.permission_denied_feedback",
                "macOS denied notification access. Event controls remain unavailable until permission is enabled in System Settings."
            )
        }
        return macSettingsText(
            "mac.settings.notifications.permission_failed_feedback",
            "Nola could not enable notification delivery. No notification preference was applied."
        )
    }

    private func refreshNotificationAuthorization() async {
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        await MainActor.run {
            notificationAuthorizationStatus = settings.authorizationStatus
            if !MacNotificationAuthorizationPolicy.isGranted(settings.authorizationStatus) {
                notificationsEnabled = false
            }
        }
    }

    private func synchronizeNotificationAuthorization() async {
        isUpdatingNotificationSettings = true
        await refreshNotificationAuthorization()
        isUpdatingNotificationSettings = false
    }

    private func openNotificationSystemSettings() {
        guard let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") else {
            return
        }
        NSWorkspace.shared.open(url)
    }
}

struct MacSettingsDefaultChatModelSummary: View {
    @ObservedObject var preference: MacDefaultChatModelPresentation
    let openModel: (String?) -> Void

    var body: some View {
        LabeledContent(String(localized: "Default chat model", table: "ModelCenter")) {
            Text(preference.title)
                .lineLimit(2)
                .textSelection(.enabled)
                .accessibilityIdentifier("settings.default-chat-model.summary")
        }
        Text(String(localized: "Used by conversations that inherit the default. Running requests keep their current model.", table: "ModelCenter"))
            .font(.caption)
            .foregroundStyle(.secondary)
        Button(String(localized: "Manage Default Chat Model", table: "ModelCenter")) {
            let profileID: String?
            switch preference.resolution {
            case let .resolved(id, _), let .unavailable(id, _, _): profileID = id
            case .noAutomaticCandidate, .invalidConfiguration: profileID = nil
            }
            let configured = preference.catalog.entries.first {
                $0.candidate.profileID == profileID && $0.option.source == .configured
            }
            openModel(configured?.candidate.profileID)
        }
        .accessibilityIdentifier("settings.default-chat-model.manage")
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { notification in
            guard let databaseURL = notification.object as? URL,
                  databaseURL == preference.store.application.databaseURL else { return }
            preference.scheduleReload()
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            preference.scheduleReload()
        }
    }
}

private struct MacSettingsSidebarRow: View {
    let category: MacSettingsCategory
    let isSelected: Bool
    let action: () -> Void
    @State private var isHovered = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Button(action: action) {
            HStack(spacing: 8) {
                category.image.renderingMode(.template).resizable().scaledToFit()
                    .frame(width: 15, height: 15)
                    .foregroundStyle(isSelected ? MacDesignColor.brand : Color.secondary)
                    .frame(width: 28, height: 28)
                    .background(
                        Color.primary.opacity(isSelected ? 0.055 : 0.025),
                        in: Circle()
                    )
                Text(category.title)
                    .font(.system(size: 14, weight: .medium))
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 40)
            .background(!isSelected && isHovered ? MacDesignColor.hover : .clear,
                        in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.control))
            .macSelectionHighlight(isSelected: isSelected)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            if reduceMotion {
                isHovered = hovering
            } else {
                withAnimation(.easeOut(duration: MacDesignTokens.Motion.hover)) {
                    isHovered = hovering
                }
            }
        }
        .animation(reduceMotion ? nil : MacDesignTokens.Motion.responsive, value: isSelected)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

private struct MacSettingsDestinationCard: View {
    let title: String
    let symbol: String
    let tint: Color
    let action: () -> Void
    @State private var isHovered = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        Button(action: action) {
            HStack(alignment: .center, spacing: 12) {
                Image(systemName: symbol)
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(tint)
                    .frame(width: 30, height: 30)
                    .background(tint.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))

                Text(title)
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
            }
            .padding(12)
            .frame(maxWidth: .infinity, minHeight: 56, alignment: .leading)
            .background(
                isHovered ? MacDesignColor.hover : Color.primary.opacity(0.025),
                in: RoundedRectangle(cornerRadius: 11)
            )
            .overlay {
                RoundedRectangle(cornerRadius: 11)
                    .stroke(isHovered ? tint.opacity(0.28) : MacDesignColor.borderSubtle, lineWidth: 0.5)
            }
            .contentShape(RoundedRectangle(cornerRadius: 11))
        }
        .buttonStyle(.plain)
        .onHover { hovering in
            if reduceMotion {
                isHovered = hovering
            } else {
                withAnimation(.easeOut(duration: MacDesignTokens.Motion.hover)) {
                    isHovered = hovering
                }
            }
        }
    }
}

/// Do not construct conversation views until the canonical store is reachable:
/// a failed connection is not an empty conversation list.
struct MacApplicationStartupGate<Content: View>: View {
    @State private var ready = false
    @State private var failure: MacApplicationServiceError?
    @State private var attempt = 0
    @State private var recoveryRequested = false
    private let applicationPort: MacApplicationPort
    private let content: () -> Content

    init(
        applicationPort: MacApplicationPort = .shared,
        @ViewBuilder content: @escaping () -> Content
    ) {
        self.applicationPort = applicationPort
        self.content = content
    }

    var body: some View {
        Group {
            if ready {
                content()
            } else if let failure {
                VStack(alignment: .leading, spacing: 16) {
                    Label(
                        isIncompatible(failure)
                            ? String(localized: "mac.startup.incompatible.title", table: "Startup")
                            : String(localized: "mac.startup.failure.title"),
                        systemImage: isIncompatible(failure)
                            ? "externaldrive.badge.exclamationmark"
                            : "exclamationmark.triangle"
                    )
                        .font(.title2)
                    Text(
                        isIncompatible(failure)
                            ? String(localized: "mac.startup.incompatible.message", table: "Startup")
                            : String(localized: "mac.startup.failure.message")
                    )
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    if isIncompatible(failure) {
                        Text(
                            String(
                                format: String(
                                    localized: "mac.startup.incompatible.archive_location",
                                    table: "Startup"
                                ),
                                recoveryArchiveRoot.path
                            )
                        )
                        .font(.caption.monospaced())
                        .foregroundStyle(.secondary)
                        .textSelection(.enabled)
                    }
                    DisclosureGroup("mac.startup.failure.details") {
                        ScrollView {
                            VStack(alignment: .leading, spacing: 12) {
                                Text(verbatim: failure.localizedDescription)
                                Text(verbatim: applicationPort.databaseURL.path)
                                    .font(.caption.monospaced())
                                    .foregroundStyle(.secondary)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                            .padding(.vertical, 8)
                        }
                        .frame(maxHeight: 160)
                    }
                    .disclosureGroupStyle(MacRowDisclosureStyle())
                    HStack(spacing: 12) {
                        if isIncompatible(failure) {
                            Button {
                                recoveryRequested = true
                                self.failure = nil
                                attempt += 1
                            } label: {
                                Text("mac.startup.incompatible.recover", tableName: "Startup")
                            }
                            .buttonStyle(.nolaProminent)
                            .accessibilityIdentifier("mac.startup.recover")
                            .keyboardShortcut(.defaultAction)
                        }
                        if isIncompatible(failure) {
                            Button {
                                self.failure = nil
                                attempt += 1
                            } label: {
                                Text("mac.startup.failure.retry")
                                    .font(.body.weight(.medium))
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 9)
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("mac.startup.retry")
                        } else {
                            Button {
                                self.failure = nil
                                attempt += 1
                            } label: {
                                Text("mac.startup.failure.retry")
                                    .font(.body.weight(.medium))
                                    .foregroundStyle(MacDesignColor.onPrimaryAction)
                                    .padding(.horizontal, 18)
                                    .padding(.vertical, 9)
                                    .background(
                                        MacDesignColor.primaryAction,
                                        in: RoundedRectangle(cornerRadius: 8)
                                    )
                            }
                            .buttonStyle(.plain)
                            .accessibilityIdentifier("mac.startup.retry")
                            .keyboardShortcut(.defaultAction)
                        }
                        if !isIncompatible(failure) {
                            Spacer(minLength: 0)
                        }
                    }
                }
                .padding(32)
                .frame(maxWidth: 640)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ProgressView()
                    .accessibilityLabel("Nola")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(MacPageBackground())
        .task(id: attempt) {
            let port = applicationPort
            let shouldRecover = recoveryRequested
            recoveryRequested = false
            let startupFailure = await Task.detached(priority: .userInitiated) {
                () -> MacApplicationServiceError? in
                do {
                    if shouldRecover {
                        _ = try port.archiveIncompatibleStoreAndPrepare()
                    } else {
                        try port.prepare()
                    }
                    try MacBuiltInSkillRegistry.synchronizeCatalog(store: port)
                    return nil
                } catch let error as MacApplicationServiceError {
                    return error
                } catch {
                    return .launchFailed(error.localizedDescription)
                }
            }.value
            guard !Task.isCancelled else { return }
            failure = startupFailure
            ready = startupFailure == nil
        }
    }

    private func isIncompatible(_ error: MacApplicationServiceError) -> Bool {
        if case .incompatibleStore = error { return true }
        return false
    }

    private var recoveryArchiveRoot: URL {
        applicationPort.databaseURL.deletingLastPathComponent()
            .appendingPathComponent("Recovered Stores", isDirectory: true)
    }
}

struct MacRemoteWorkspaceBrowserSheet: View {
    let configuration: MacRemoteHostConfiguration
    let initialWorkspaceRoot: String?
    var initialConversationID: String? = nil
    let onSwitched: (String, Bool) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var listing: MacRemoteWorkspaceDirectoryListing?
    @State private var isLoading = false
    @State private var isSwitching = false
    @State private var errorMessage: String?
    @State private var conversations: [MacCanonicalConversationSummary] = []
    @State private var selectedConversationID: String = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "folder.badge.gearshape")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 2) {
                    Text(String(localized: "Browse Host Workspace Directories"))
                        .font(.headline)
                    Text(listing?.path ?? initialWorkspaceRoot ?? String(localized: "Shared Root Directories"))
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
                Spacer()
                Button(String(localized: "Close")) {
                    dismiss()
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
            }

            if !conversations.isEmpty {
                Picker(String(localized: "Conversation"), selection: $selectedConversationID) {
                    ForEach(conversations, id: \.id) { conv in
                        Text(conv.title.isEmpty ? conv.id : conv.title)
                            .tag(conv.id)
                    }
                }
                .pickerStyle(.menu)
            } else {
                Text(String(localized: "Start a conversation to switch its Host workspace directory. You can still browse shared directories below."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            HStack(spacing: 8) {
                if let listing, listing.path != nil {
                    Button {
                        Task { await loadDirectory(path: listing.parent) }
                    } label: {
                        Label(
                            listing.parent == nil
                                ? String(localized: "Shared Roots")
                                : String(localized: "Up"),
                            systemImage: "arrow.up.left"
                        )
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(isLoading || isSwitching)
                }

                if let currentPath = listing?.path, !selectedConversationID.isEmpty {
                    Button {
                        Task { await switchWorkspace(to: currentPath) }
                    } label: {
                        Label(String(localized: "Use Current Directory"), systemImage: "checkmark.circle")
                    }
                    .buttonStyle(.nolaProminent)
                    .tint(MacDesignColor.brand)
                    .controlSize(.small)
                    .disabled(isLoading || isSwitching)
                }

                Spacer()

                if !selectedConversationID.isEmpty {
                    Button(String(localized: "Use Default Workspace")) {
                        Task { await switchWorkspace(to: "default") }
                    }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
                    .disabled(isLoading || isSwitching)
                }
            }

            if let errorMessage {
                Text(errorMessage)
                    .font(.caption)
                    .foregroundStyle(.red)
            }

            if let recent = listing?.recentWorkspaces, !recent.isEmpty {
                VStack(alignment: .leading, spacing: 5) {
                    Text(String(localized: "Recent Workspaces"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(recent, id: \.self) { recentPath in
                                Button {
                                    if !selectedConversationID.isEmpty {
                                        Task { await switchWorkspace(to: recentPath) }
                                    } else {
                                        Task { await loadDirectory(path: recentPath) }
                                    }
                                } label: {
                                    Label(
                                        URL(fileURLWithPath: recentPath).lastPathComponent.isEmpty
                                            ? recentPath
                                            : URL(fileURLWithPath: recentPath).lastPathComponent,
                                        systemImage: "clock.arrow.circlepath"
                                    )
                                    .font(.caption)
                                    .padding(.horizontal, 8)
                                    .padding(.vertical, 4)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                                    .overlay {
                                        Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5)
                                    }
                                }
                                .buttonStyle(.plain)
                                .help(recentPath)
                                .disabled(isLoading || isSwitching)
                            }
                        }
                    }
                }
            }

            Group {
                if isLoading && listing == nil {
                    VStack {
                        Spacer()
                        ProgressView(String(localized: "Loading Host directories…"))
                        Spacer()
                    }
                    .frame(maxWidth: .infinity)
                } else if let entries = listing?.entries, !entries.isEmpty {
                    List(entries) { entry in
                        HStack(spacing: 10) {
                            Image(systemName: entry.isRoot ? "externaldrive" : "folder")
                                .foregroundStyle(entry.isRoot ? MacDesignColor.brand : .secondary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.name)
                                    .font(.callout.weight(.medium))
                                Text(entry.path)
                                    .font(.system(.caption2, design: .monospaced))
                                    .foregroundStyle(.secondary)
                                    .lineLimit(1)
                            }
                            Spacer()
                            Button(String(localized: "Open")) {
                                Task { await loadDirectory(path: entry.path) }
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.small)
                            .disabled(isLoading || isSwitching)
                            if !selectedConversationID.isEmpty {
                                Button(String(localized: "Select")) {
                                    Task { await switchWorkspace(to: entry.path) }
                                }
                                .buttonStyle(.borderedProminent)
                                .controlSize(.small)
                                .disabled(isLoading || isSwitching)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    .listStyle(.inset)
                } else {
                    VStack(spacing: 6) {
                        Spacer()
                        Text(String(localized: "No subdirectories available in this location."))
                            .font(.callout)
                            .foregroundStyle(.secondary)
                        Spacer()
                    }
                    .frame(maxWidth: .infinity)
                }
            }
            .frame(minHeight: 240, maxHeight: 340)
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay {
                RoundedRectangle(cornerRadius: 8)
                    .stroke(MacDesignColor.borderSubtle, lineWidth: 0.75)
            }

            if let defaultDir = listing?.defaultWorkspaceDir, !defaultDir.isEmpty {
                HStack(spacing: 6) {
                    Text(String(localized: "Default workspace:"))
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    Text(defaultDir)
                        .font(.system(.caption2, design: .monospaced))
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                    if listing?.isScratchWorkspace == true {
                        Text(String(localized: "Sandbox"))
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.orange)
                    }
                }
            }
        }
        .padding(18)
        .frame(width: 580)
        .task {
            let loadedConversations = await Task.detached(priority: .userInitiated) {
                ((try? MacApplicationPort.shared.listConversations()) ?? [])
                    .sorted { $0.updatedAtMs > $1.updatedAtMs }
            }.value
            conversations = loadedConversations
            if let preferred = initialConversationID,
               loadedConversations.contains(where: { $0.id == preferred }) {
                selectedConversationID = preferred
            } else if selectedConversationID.isEmpty, let first = loadedConversations.first {
                selectedConversationID = first.id
            }
            await loadDirectory(path: nil)
        }
    }

    private func loadDirectory(path: String?) async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            listing = try await MacRemoteHostService.shared.fetchRemoteWorkspaceDirectories(
                path: path,
                configuration: configuration
            )
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func switchWorkspace(to workspaceRoot: String) async {
        guard !selectedConversationID.isEmpty else { return }
        isSwitching = true
        errorMessage = nil
        defer { isSwitching = false }
        do {
            let result = try await MacRemoteHostService.shared.updateRemoteConversationWorkspace(
                conversationId: selectedConversationID,
                workspaceRoot: workspaceRoot,
                configuration: configuration
            )
            onSwitched(result.workspaceRoot, result.isScratch)
            dismiss()
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }
}

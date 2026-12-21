// SPDX-License-Identifier: Apache-2.0
// File Overview:
// - Purpose: Defines the native macOS application lifecycle, windows, menus, and global settings.

import SwiftUI
import CoreImage
import UserNotifications
import AppKit
import Darwin
import ServiceManagement
import UniformTypeIdentifiers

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

private func macSettingsHookLocalized(
    zhHans: String, zhHant: String, en: String,
    ja: String, ko: String, de: String,
    es: String, fr: String, ru: String
) -> String {
    let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
    if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { return zhHant }
    if lang.hasPrefix("zh") { return zhHans }
    if lang.hasPrefix("ja") { return ja }
    if lang.hasPrefix("ko") { return ko }
    if lang.hasPrefix("de") { return de }
    if lang.hasPrefix("es") { return es }
    if lang.hasPrefix("fr") { return fr }
    if lang.hasPrefix("ru") { return ru }
    return en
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
    static weak var shared: NolaMacApplicationDelegate?

    private var openChatWindowAction: (() -> Void)?
    private var backgroundStatusItem: NSStatusItem?
    private var windowObservers: [NSObjectProtocol] = []
    private var pendingDockUpdate: DispatchWorkItem?

    override init() {
        super.init()
        Self.shared = self
    }

    func registerOpenChatWindow(_ action: @escaping () -> Void) {
        openChatWindowAction = action
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        Self.shared = self
        AppleAppearancePreference.applyToApplication()
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        guard shouldManageBackgroundDockPolicy else { return }
        installWindowLifecycleObservers()
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        restoreToForeground(openMainWindowIfNeeded: !flag)
        if !flag, openChatWindowAction != nil {
            return false
        }
        return true
    }

    func restoreToForeground(openMainWindowIfNeeded: Bool = true) {
        pendingDockUpdate?.cancel()
        pendingDockUpdate = nil
        removeBackgroundStatusItem()
        if NSApp.activationPolicy() != .regular {
            NSApp.setActivationPolicy(.regular)
        }
        NSApp.activate(ignoringOtherApps: true)
        if openMainWindowIfNeeded, !hasForegroundAppWindow() {
            openChatWindowAction?()
        }
    }

    func applicationWillTerminate(_ notification: Notification) {
        pendingDockUpdate?.cancel()
        pendingDockUpdate = nil
        for observer in windowObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        windowObservers.removeAll()
        removeBackgroundStatusItem()
        MacBackgroundSchedulerService.stopForeground()
        // stopAll also owns the managed sharing server during application exit.
        MacApplicationServiceSupervisor.shared.stopOwnedProcesses(permanently: true)
        MacMLXOpenAIService.shared.stop()
        MacOwnedChildProcessRegistry.shared.stopAll()
        if ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] == nil {
            MacChromeMessagingService.shared.stop()
        }
    }

    private var shouldManageBackgroundDockPolicy: Bool {
        !MacProcessRuntimePolicy.isRunningTests
            && ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] == nil
            && ProcessInfo.processInfo.environment["NOLA_MAC_RUNTIME_ACCEPTANCE"] == nil
    }

    private func installWindowLifecycleObservers() {
        guard windowObservers.isEmpty else { return }
        let center = NotificationCenter.default
        let closeObserver = center.addObserver(
            forName: NSWindow.willCloseNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.scheduleDockVisibilityEvaluation()
            }
        }
        let becomeKeyObserver = center.addObserver(
            forName: NSWindow.didBecomeKeyNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.syncForegroundDockIfWindowVisible()
            }
        }
        let becomeMainObserver = center.addObserver(
            forName: NSWindow.didBecomeMainNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.syncForegroundDockIfWindowVisible()
            }
        }
        let deminiaturizeObserver = center.addObserver(
            forName: NSWindow.didDeminiaturizeNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            Task { @MainActor [weak self] in
                self?.syncForegroundDockIfWindowVisible()
            }
        }
        windowObservers = [closeObserver, becomeKeyObserver, becomeMainObserver, deminiaturizeObserver]
    }

    private func scheduleDockVisibilityEvaluation() {
        guard shouldManageBackgroundDockPolicy else { return }
        pendingDockUpdate?.cancel()
        let work = DispatchWorkItem { [weak self] in
            MainActor.assumeIsolated {
                self?.evaluateDockVisibility()
            }
        }
        pendingDockUpdate = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.06, execute: work)
    }

    private func syncForegroundDockIfWindowVisible() {
        guard shouldManageBackgroundDockPolicy else { return }
        guard hasForegroundAppWindow() else { return }
        pendingDockUpdate?.cancel()
        pendingDockUpdate = nil
        removeBackgroundStatusItem()
        if NSApp.activationPolicy() != .regular {
            NSApp.setActivationPolicy(.regular)
        }
    }

    private func evaluateDockVisibility() {
        guard shouldManageBackgroundDockPolicy else { return }
        pendingDockUpdate = nil
        if hasForegroundAppWindow() {
            removeBackgroundStatusItem()
            if NSApp.activationPolicy() != .regular {
                NSApp.setActivationPolicy(.regular)
            }
        } else {
            installBackgroundStatusItem()
            if NSApp.activationPolicy() != .accessory {
                NSApp.setActivationPolicy(.accessory)
            }
        }
    }

    private func hasForegroundAppWindow() -> Bool {
        NSApp.windows.contains { window in
            guard !(window is NSPanel) else { return false }
            let className = NSStringFromClass(type(of: window))
            if className.contains("NSStatusBarWindow")
                || className.contains("NSPopupMenuWindow")
                || className.contains("NSMenuWindow")
            {
                return false
            }
            if window.isMiniaturized { return true }
            guard window.isVisible else { return false }
            return (window.canBecomeMain || window.canBecomeKey)
                && window.frame.width > 1
                && window.frame.height > 1
        }
    }

    private func installBackgroundStatusItem() {
        guard backgroundStatusItem == nil else { return }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let button = item.button {
            let symbolConfig = NSImage.SymbolConfiguration(pointSize: 14, weight: .medium)
            let icon = NSImage(systemSymbolName: "sparkles", accessibilityDescription: "Nola")?
                .withSymbolConfiguration(symbolConfig)
            icon?.isTemplate = true
            button.image = icon
            button.toolTip = "Nola"
        }
        let menu = NSMenu()
        let openTitle = macSettingsHookLocalized(
            zhHans: "打开 Nola", zhHant: "開啟 Nola", en: "Open Nola",
            ja: "Nola を開く", ko: "Nola 열기", de: "Nola öffnen",
            es: "Abrir Nola", fr: "Ouvrir Nola", ru: "Открыть Nola"
        )
        let openItem = NSMenuItem(title: openTitle, action: #selector(handleStatusItemOpen), keyEquivalent: "")
        openItem.target = self
        menu.addItem(openItem)
        menu.addItem(.separator())
        let quitTitle = macSettingsHookLocalized(
            zhHans: "退出 Nola", zhHant: "結束 Nola", en: "Quit Nola",
            ja: "Nola を終了", ko: "Nola 종료", de: "Nola beenden",
            es: "Salir de Nola", fr: "Quitter Nola", ru: "Завершить Nola"
        )
        let quitItem = NSMenuItem(title: quitTitle, action: #selector(handleStatusItemQuit), keyEquivalent: "q")
        quitItem.target = self
        menu.addItem(quitItem)
        item.menu = menu
        backgroundStatusItem = item
    }

    private func removeBackgroundStatusItem() {
        guard let item = backgroundStatusItem else { return }
        NSStatusBar.system.removeStatusItem(item)
        backgroundStatusItem = nil
    }

    @objc private func handleStatusItemOpen() {
        restoreToForeground(openMainWindowIfNeeded: true)
    }

    @objc private func handleStatusItemQuit() {
        NSApp.terminate(nil)
    }
}

nonisolated enum MacBackgroundHelper {
    static func executable(in bundle: Bundle) -> URL? {
        let url = bundle.bundleURL.appendingPathComponent("Contents/Helpers/NolaHelper.app/Contents/MacOS/NolaHelper")
        return FileManager.default.isExecutableFile(atPath: url.path) ? url : nil
    }
}

@main
enum NolaMacEntryPoint {
    @MainActor
    static func main() {
        // Older Chrome launchers and cached launchd jobs may still point here.
        // Replace this process before SwiftUI creates NSApplication.
        if let mode = CommandLine.arguments.dropFirst().first,
           mode == "--nola-chrome-native-host" || mode == "--nola-background-scheduler-tick" {
            guard let helper = MacBackgroundHelper.executable(in: .main) else { exit(127) }
            var arguments = [strdup(helper.path), strdup(mode), nil]
            _ = arguments.withUnsafeMutableBufferPointer { execv(helper.path, $0.baseAddress!) }
            exit(126)
        }
        if CommandLine.arguments.contains("--nola-register-background-scheduler") {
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
        // Legacy one-shot jobs must not start the GUI or its services.
        if CommandLine.arguments.contains("--nola-background-scheduler-run") {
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
            RunLoop.main.run()
            exit(1)
        }
        if let marker = CommandLine.arguments.firstIndex(of: "--nola-background-refresh-web-source"),
           CommandLine.arguments.indices.contains(marker + 1),
           let sourceID = UUID(uuidString: CommandLine.arguments[marker + 1]) {
            Task { @MainActor in
                let store = MacWebSourceStore.shared
                guard let source = store.sources.first(where: { $0.id == sourceID }) else {
                    exit(2)
                }
                await store.refresh(source)
                let failed = store.sources.first(where: { $0.id == sourceID })?.lastError != nil
                exit(failed ? 1 : 0)
            }
            RunLoop.main.run()
            exit(1)
        }
        if CommandLine.arguments.contains("--nola-background-refresh-data") {
            Task { @MainActor in
                await MacPlatformDataService.shared.refresh(synchronizeAutomations: false)
                exit(MacPlatformDataService.shared.automationContextError == nil ? 0 : 1)
            }
            RunLoop.main.run()
            exit(1)
        }
        NolaMacApp.main()
    }
}

struct NolaMacApp: App {
    @NSApplicationDelegateAdaptor(NolaMacApplicationDelegate.self)
    private var applicationDelegate
    private let conversationRepository: MacCanonicalConversationRepository
    private let localAgentRuntime: any MacLocalAgentRuntime
    private let remoteHost: MacRemoteHostService
    private let inspectorDependencies: MacInspectorDependencies

    init() {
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
        UNUserNotificationCenter.current().delegate = MacNotificationRouter.shared
        let isVisualSnapshot = ProcessInfo.processInfo.environment["NOLA_CAPTURE_UI"] != nil
        if MacProcessRuntimePolicy.allowsStartupIntegrations,
           !isVisualSnapshot {
            Task { @MainActor in
                MacBackgroundSchedulerService.configure()
            }
        }
    }

    @SceneBuilder
    private func standardWindow<Content: View>(
        _ title: LocalizedStringKey,
        id: String,
        minimum: CGSize = MacWindowMetrics.primaryMinimum,
        defaultSize: CGSize = MacWindowMetrics.primaryDefault,
        gated: Bool = true,
        @ViewBuilder content: @escaping () -> Content
    ) -> some Scene {
        Window(title, id: id) {
            Group {
                if gated { MacApplicationStartupGate { content() } } else { content() }
            }
            .frame(minWidth: minimum.width, minHeight: minimum.height)
            .fontDesign(uiFontDesign)
        }
        .defaultSize(defaultSize)
    }

    @AppStorage(AppleUIFontPreference.storageKey) private var uiFontRaw = AppleUIFontPreference.system.rawValue

    private var uiFontDesign: Font.Design {
        (AppleUIFontPreference(rawValue: uiFontRaw) ?? .system).swiftUIDesign
    }

    var body: some Scene {
        let environment = ProcessInfo.processInfo.environment
        let isVisualSnapshot = environment["NOLA_CAPTURE_UI"] != nil
        let isRuntimeAcceptance = environment["NOLA_MAC_RUNTIME_ACCEPTANCE"] != nil
        let suppressProductWindow = MacProcessRuntimePolicy.isRunningTests && !isVisualSnapshot && !isRuntimeAcceptance
        WindowGroup(id: "chat") {
            if isVisualSnapshot || suppressProductWindow {
                Color.clear.frame(minWidth: 620, minHeight: 520)
            } else {
                MacApplicationStartupGate {
                    MacOnboardingRootView {
                        MacChatWorkspaceView(canonicalRepository: conversationRepository, localAgentRuntime: localAgentRuntime,
                                             remoteHost: remoteHost, inspectorDependencies: inspectorDependencies)
                    }
                }
                .frame(minWidth: 920, minHeight: 640)
                .fontDesign(uiFontDesign)
            }
        }
        .defaultSize(width: 1280, height: 820)
        .windowStyle(.hiddenTitleBar)
        .commands { NolaMacCommands() }

        WindowGroup("mac.window.conversation", for: String.self) { $conversationID in
            MacApplicationStartupGate {
                MacChatWorkspaceView(initialConversationID: conversationID, canonicalRepository: conversationRepository,
                                     localAgentRuntime: localAgentRuntime, remoteHost: remoteHost, inspectorDependencies: inspectorDependencies)
            }
            .frame(minWidth: 920, minHeight: 640)
            .fontDesign(uiFontDesign)
        }
        .defaultSize(width: 1180, height: 780)
        .windowStyle(.hiddenTitleBar)
        .restorationBehavior(MacProcessRuntimePolicy.isRunningTests ? .disabled : .automatic)

        Window("mac.welcome.title", id: "welcome") {
            MacApplicationStartupGate { MacWelcomeHelpWindow() }.frame(minWidth: 420, minHeight: 280)
        }
        .defaultSize(width: 580, height: 360)
        .windowStyle(.hiddenTitleBar)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)

        standardWindow("mac.window.data_center", id: "data-center") { MacDataCenterView() }
        standardWindow("Long-term Memory", id: "memory-center") { MacMemoryCenterPage() }
        standardWindow("System Access", id: "capability-center") { MacCapabilityCenterView() }
        standardWindow("mac.window.automations", id: "automation-center") { MacAutomationCenterView() }
        standardWindow("mac.window.activity", id: "activity-center") { MacActivityCenterView() }
        standardWindow("mac.window.model_center", id: "model-center") { MacModelCenterView(remoteHost: remoteHost, navigation: .shared) }

        WindowGroup("mac.window.workspace_changes", for: MacWorkspaceReviewRoute.self) { $route in
            if let route { MacApplicationStartupGate { MacWorkspaceReviewView(route: route) }.frame(minWidth: 900, minHeight: 620) }
        }
        .defaultSize(width: 1180, height: 760)

        standardWindow("mac.window.extensions", id: "extensions-center") { MacExtensionsCenterView(remoteHost: remoteHost) }
        standardWindow("mac.window.diagnostics", id: "diagnostics-center", gated: false) { MacDiagnosticsCenterView() }
        standardWindow("mac.window.data_management", id: "data-management", minimum: MacWindowMetrics.utilityMinimum, defaultSize: MacWindowMetrics.utilityDefault) { MacDataManagementView() }
        standardWindow("mac.window.web_sources", id: "web-sources") { MacWebSourcesView() }
        standardWindow("mac.window.notifications", id: "notification-center") { MacNotificationCenterView() }
        standardWindow("mac.window.model_test", id: "model-test") { MacModelTestView() }

        WindowGroup("mac.window.model_parameters", for: MacModelParametersRoute.self) { $route in
            if let route { MacApplicationStartupGate { MacModelParametersView(route: route) }.frame(minWidth: 680, minHeight: 620) }
        }
        .defaultSize(width: 760, height: 760)

        Settings { MacSettingsView().frame(minWidth: 860, minHeight: 600).fontDesign(uiFontDesign) }
            .defaultSize(width: 980, height: 700)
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

    private func actionButton(_ title: LocalizedStringKey, key: KeyEquivalent, modifiers: EventModifiers = .command, perform: @escaping (MacCommandActions) -> Void) -> some View {
        Button(title) { if let actions { perform(actions) } }
            .keyboardShortcut(key, modifiers: modifiers)
            .disabled(actions == nil)
    }

    var body: some Commands {
        CommandGroup(replacing: .newItem) {
            actionButton("mac.command.new_conversation", key: "n") { $0.newConversation() }
            Button("mac.command.new_window") {
                if let actions { actions.openConversationWindow() } else { openWindow(id: "chat") }
            }
            .keyboardShortcut("n", modifiers: [.command, .shift])
        }

        CommandMenu("mac.command.menu.conversation") {
            actionButton("mac.command.command_palette", key: "k") { $0.showCommandPalette() }
            Divider()
            actionButton("mac.command.focus_composer", key: "l") { $0.focusComposer() }
            actionButton("Search Conversation", key: "f") { $0.findInConversation() }
            Divider()
            actionButton("mac.command.open_workspace", key: "o", modifiers: [.command, .shift]) { $0.openWorkspace() }
            actionButton("mac.command.review_workspace", key: "g", modifiers: [.command, .shift]) { $0.reviewWorkspace() }
            Divider()
            actionButton("mac.command.stop_run", key: ".") { $0.stop() }
        }

        CommandGroup(after: .help) {
            Button("mac.welcome.title") { openWindow(id: "welcome") }
        }

        CommandGroup(after: .sidebar) {
            actionButton("mac.command.toggle_sidebar", key: "s", modifiers: [.command, .control]) { $0.toggleSidebar() }
            actionButton("mac.command.toggle_inspector", key: "i", modifiers: [.command, .option]) { $0.toggleInspector() }
        }

        CommandMenu("Workspace") {
            Button("mac.command.open_data_center") { openWindow(id: "data-center") }.keyboardShortcut("d", modifiers: [.command, .shift])
            Button("mac.command.automations") { openWindow(id: "automation-center") }.keyboardShortcut("a", modifiers: [.command, .shift])
            Divider()
            Button("mac.window.model_center") { openWindow(id: "model-center") }.keyboardShortcut("m", modifiers: [.command, .shift])
            Button("mac.command.extensions") { openWindow(id: "extensions-center") }.keyboardShortcut("e", modifiers: [.command, .shift])
            Button("System Access") { openWindow(id: "capability-center") }
            Divider()
            Button("mac.command.activity_center") { openWindow(id: "activity-center") }
            Button("mac.command.notification_center") { openWindow(id: "notification-center") }
            Divider()
            Button("mac.command.runtime_diagnostics") { openWindow(id: "diagnostics-center") }
            Button("mac.window.model_test") { openWindow(id: "model-test") }
            Button("mac.window.data_management") { openWindow(id: "data-management") }
        }
    }
}

private enum MacSettingsCategory: String, CaseIterable, Identifiable {
    case general
    case providers
    case agent
    case hooks
    case permissions
    case connections
    case messaging
    case notifications
    case data
    case diagnostics
    case about

    var id: String { rawValue }
    var navigationCategory: Self {
        switch self {
        case .data: return .permissions
        default: return self
        }
    }

    var title: String {
        switch self {
        case .general: return macSettingsText("mac.settings.category.general", "General")
        case .providers: return macSettingsText("mac.settings.category.providers", "Providers")
        case .agent: return macSettingsText("mac.settings.category.agent", "Agent")
        case .hooks: return macSettingsHookLocalized(
            zhHans: "生命周期 Hook", zhHant: "生命週期 Hook", en: "Lifecycle Hooks",
            ja: "ライフサイクル Hook", ko: "라이프사이클 Hook", de: "Lebenszyklus-Hooks",
            es: "Hooks de ciclo de vida", fr: "Hooks de cycle de vie", ru: "Хуки жизненного цикла"
        )
        case .permissions: return macSettingsText("mac.settings.category.permissions", "Permissions & Data")
        case .connections: return macSettingsText("mac.settings.category.connections", "Connections")
        case .messaging: return macSettingsText("mac.settings.messaging.title", "Messaging channels")
        case .data: return macSettingsText("mac.settings.category.data", "Data")
        case .diagnostics: return macSettingsText("mac.settings.category.diagnostics", "Diagnostics")
        case .notifications: return macSettingsText("mac.settings.category.notifications", "Notifications")
        case .about: return macSettingsHookLocalized(
            zhHans: "关于", zhHant: "關於", en: "About",
            ja: "このアプリについて", ko: "정보", de: "Über",
            es: "Acerca de", fr: "À propos", ru: "О приложении"
        )
        }
    }

    var image: Image {
        switch self {
        case .general: Image("nola-settings")
        case .providers: Image("nola-models")
        case .agent: Image("nola-person")
        case .hooks: Image(systemName: "bolt.horizontal")
        case .permissions: Image(systemName: "lock.shield")
        case .data: Image("nola-folder")
        case .connections: Image("nola-host")
        case .messaging: Image(systemName: "message.badge.waveform")
        case .notifications: Image("nola-bell")
        case .diagnostics: Image("nola-execution")
        case .about: Image(systemName: "info.circle")
        }
    }

    var symbol: String {
        switch self {
        case .general: return "gearshape"
        case .providers: return "server.rack"
        case .agent: return "brain"
        case .hooks: return "bolt.horizontal"
        case .permissions: return "lock.shield"
        case .connections: return "network"
        case .messaging: return "message.badge.waveform"
        case .data: return "square.stack.3d.up"
        case .diagnostics: return "stethoscope"
        case .notifications: return "bell"
        case .about: return "info.circle"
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
        case .application: return macSettingsHookLocalized(
            zhHans: "应用", zhHant: "應用", en: "Application",
            ja: "アプリ", ko: "앱", de: "App",
            es: "Aplicación", fr: "Application", ru: "Приложение"
        )
        case .intelligence: return String(localized: "Models")
        case .workspace: return String(localized: "Workspace")
        case .system: return String(localized: "System")
        }
    }

    var categories: [MacSettingsCategory] {
        switch self {
        case .application: return [.general, .notifications]
        case .intelligence: return [.providers, .agent, .hooks]
        case .workspace: return [.permissions, .connections, .messaging]
        case .system: return [.diagnostics, .about]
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
    @AppStorage(MacProcessRuntimePolicy.backgroundSchedulerKey) private var scheduleAfterQuit = MacProcessRuntimePolicy.backgroundSchedulerDefault
    @State private var launchAtLogin = MacLaunchAtLoginService.isEnabled
    @State private var sendShortcut = MacAssistantPreferences.sendShortcut
    @State private var initialSection = MacAssistantPreferences.initialSection
    @State private var groupConversationsByWorkspace = MacAssistantPreferences.groupConversationsByWorkspace
    @State private var conversationAutoArchiveDays = MacAssistantPreferences.conversationAutoArchiveDays
    @State private var defaultExecutionBackend = MacAssistantPreferences.defaultExecutionBackend
    @State private var defaultReasoningEffort = MacAssistantPreferences.defaultReasoningEffort
    @State private var defaultResponseStyle = MacAssistantPreferences.defaultResponseStyle
    @State private var autoCompactTriggerPercent = MacAssistantPreferences.autoCompactTriggerPercent
    @State private var hooksEnabled = MacAssistantPreferences.hooksEnabled
    @State private var pluginHooksEnabled = MacAssistantPreferences.pluginHooksEnabled
    @State private var userHooks: [MacCommandHook] = MacHooksStore.loadUserHooks()
    @State private var newHookEvent = "PreToolUse"
    @State private var newHookMatcher = "*"
    @State private var newHookCommand = ""
    @State private var newHookFailClosed = false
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
    @AppStorage(MacManagedNolaServer.tailcatEnabledKey) private var managedServerTailcatEnabled = MacManagedTailcatConfiguration.defaultEnabled()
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
    @State private var isShowingMessagingChannelsSheet = false
    @State private var isUpdatingNotificationSettings = false
    @State private var notificationAuthorizationStatus: UNAuthorizationStatus = .notDetermined
    @State private var notificationFeedback: String?
    @State private var userPreferences = MacAssistantPreferences.userPreferences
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

                if selectedCategory.navigationCategory == .permissions {
                    MacPermissionsAndDataSettingsView()
                        .id(selectedCategory.navigationCategory)
                        .transition(.opacity)
                        .animation(MacDesignTokens.Motion.reveal, value: selectedCategory)
                        .frame(maxWidth: 840, maxHeight: .infinity, alignment: .topLeading)
                        .frame(maxWidth: .infinity, alignment: .top)
                } else if selectedCategory == .about {
                    GeometryReader { proxy in
                        ScrollView {
                            VStack(alignment: .leading, spacing: 18) {
                                settingsCard {
                                    VStack(spacing: 12) {
                                        LabeledContent(macSettingsHookLocalized(
                                            zhHans: "GitHub 仓库", zhHant: "GitHub 儲存庫", en: "GitHub Repository",
                                            ja: "GitHub リポジトリ", ko: "GitHub 저장소", de: "GitHub-Repository",
                                            es: "Repositorio de GitHub", fr: "Dépôt GitHub", ru: "Репозиторий GitHub"
                                        )) {
                                            Link("https://github.com/stuartofmine/Nola", destination: URL(string: "https://github.com/stuartofmine/Nola")!)
                                                .textSelection(.enabled)
                                        }
                                        Divider()
                                        LabeledContent(macSettingsHookLocalized(
                                            zhHans: "当前平台", zhHant: "目前平台", en: "Platform",
                                            ja: "プラットフォーム", ko: "플랫폼", de: "Plattform",
                                            es: "Plataforma", fr: "Plateforme", ru: "Платформа"
                                        )) {
                                            #if arch(arm64)
                                            Text(verbatim: "macOS (arm64)")
                                                .foregroundStyle(.secondary)
                                            #else
                                            Text(verbatim: "macOS (x86_64)")
                                                .foregroundStyle(.secondary)
                                            #endif
                                        }
                                        Divider()
                                        LabeledContent(macSettingsHookLocalized(
                                            zhHans: "版本号", zhHant: "版本號", en: "Version",
                                            ja: "バージョン", ko: "버전", de: "Version",
                                            es: "Versión", fr: "Version", ru: "Версия"
                                        )) {
                                            let shortVer = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "2.0.0"
                                            let buildVer = Bundle.main.infoDictionary?["CFBundleVersion"] as? String
                                            let displayVer = (buildVer != nil && buildVer != shortVer) ? "\(shortVer) (\(buildVer!))" : shortVer
                                            Text(verbatim: displayVer)
                                                .font(.callout.monospaced())
                                                .foregroundStyle(.secondary)
                                        }
                                    }
                                    .frame(maxWidth: .infinity, alignment: .leading)
                                }

                                VStack(alignment: .leading, spacing: 8) {
                                    Text(macSettingsHookLocalized(
                                        zhHans: "关于我", zhHant: "關於我", en: "About Me",
                                        ja: "制作者について", ko: "제작자 소개", de: "Über mich",
                                        es: "Sobre mí", fr: "À propos de moi", ru: "Обо мне"
                                    ))
                                    .font(.footnote.weight(.semibold))
                                    .foregroundStyle(.secondary)
                                    .padding(.leading, 4)

                                    settingsCard {
                                        Text(macSettingsHookLocalized(
                                            zhHans: "由 Gao 创造。", zhHant: "由 Gao 創造。", en: "Created by Gao.",
                                            ja: "Gao によって制作されました。", ko: "Gao가 만들었습니다.", de: "Erstellt von Gao.",
                                            es: "Creado por Gao.", fr: "Créé par Gao.", ru: "Создано Gao."
                                        ))
                                        .font(.body)
                                        .frame(maxWidth: .infinity, alignment: .leading)
                                    }
                                }

                                Spacer(minLength: 24)

                                VStack(spacing: 4) {
                                    Text(verbatim: "多年之前的一个黄昏")
                                    Text(verbatim: "我听见巨石落下。有人在耳边轻声说")
                                    Text(verbatim: "“痛苦不会摧毁痛苦的可能性……”")
                                }
                                .font(.footnote)
                                .foregroundStyle(.secondary.opacity(0.72))
                                .multilineTextAlignment(.center)
                                .frame(maxWidth: .infinity)
                                .padding(.horizontal, 24)
                                .padding(.bottom, 6)
                            }
                            .frame(maxWidth: .infinity, minHeight: max(0, proxy.size.height - 40), alignment: .top)
                            .padding(20)
                        }
                    }
                    .id(selectedCategory)
                    .transition(.opacity)
                    .animation(MacDesignTokens.Motion.reveal, value: selectedCategory)
                    .frame(maxWidth: 840, maxHeight: .infinity, alignment: .topLeading)
                    .frame(maxWidth: .infinity, alignment: .top)
                } else {
                    Form {
                        settingsSections(for: selectedCategory)
                    }
                    .id(selectedCategory)
                    .transition(.opacity)
                    .animation(MacDesignTokens.Motion.reveal, value: selectedCategory)
                    .formStyle(.grouped)
                    .scrollContentBackground(.hidden)
                    .frame(maxWidth: 840, maxHeight: .infinity, alignment: .topLeading)
                    .frame(maxWidth: .infinity, alignment: .top)
                }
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
        .animation(.easeOut(duration: 0.18), value: settingsError)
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
            if (selectedCategory == .connections || selectedCategory == .messaging),
               !skipsAutomaticHostVerification, hostVerificationRevision == 0 {
                let task = startHostVerification(saved: true)
                await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
            }
            if selectedCategory == .notifications {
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
            if old == .connections || old == .messaging { leaveHostVerification() }
        }
        .sheet(isPresented: $isShowingMessagingChannelsSheet) {
            MacMessagingChannelsSheet()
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
            .padding(.top, 16)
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
                        withAnimation(MacDesignTokens.Motion.responsive) {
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
                    withAnimation(MacDesignTokens.Motion.responsive) {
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
                if checkingHost {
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
        .padding(.vertical, 2)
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
                        .contentTransition(.opacity)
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
                                withAnimation(MacDesignTokens.Motion.reveal) { serverCopyFeedback = nil }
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
                        .buttonStyle(MacActionButtonStyle())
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
            .animation(MacDesignTokens.Motion.reveal, value: managedServer.state)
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
                    Toggle(macSettingsText("mac.settings.server.tailcat.title", "Tailcat Remote Tunnel"), isOn: $managedServerTailcatEnabled)
                        .font(.callout).toggleStyle(.macSwitch).disabled(!managedServerPermissionModeIsEditable)
                        .accessibilityIdentifier("mac.server.tailcat.enable")
                    if case .ready(let info) = managedServer.state, info.tailcatIngressActive {
                        capsuleBadge(macSettingsText("mac.settings.server.tailcat.badge_on", "Active"), weight: .medium)
                    }
                }
                if let managedServerTailcatError {
                    Text(managedServerTailcatError).font(.caption).foregroundStyle(.red)
                } else if case .ready(let info) = managedServer.state, info.tailcatIngressActive {
                    Label(macSettingsText("mac.settings.server.tailcat.status_active", "Tailcat remote tunnel is active."), systemImage: "checkmark.circle")
                        .font(.caption).foregroundStyle(.secondary)
                } else if MacManagedTailcatConfiguration.bundledHelperURL() != nil &&
                            managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    Text(macSettingsText("mac.settings.server.tailcat.bundled_note", "Uses the built-in nola-tailcat helper to accept encrypted remote tunnel connections without manual setup. Stop the server to change."))
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                } else {
                    Text(macSettingsText("mac.settings.server.tailcat.note", "Optional. Accepts encrypted remote tunnel connections via a verified Tailcat helper. Stop the server to edit settings."))
                        .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                }

                let hasCustomTailcatOverride =
                    !managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                    || !managedServerTailcatHelperSHA256.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                if MacManagedTailcatConfiguration.bundledHelperURL() == nil || hasCustomTailcatOverride {
                    DisclosureGroup(macSettingsText("mac.settings.server.tailcat.advanced", "Advanced: Custom Tailcat Helper")) {
                        VStack(alignment: .leading, spacing: 10) {
                            VStack(alignment: .leading, spacing: 5) {
                                Text(macSettingsText("mac.settings.server.tailcat.helper_path", "Helper executable path")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                HStack(spacing: 8) {
                                    TextField("", text: $managedServerTailcatHelperPath, prompt: Text(macSettingsText("mac.settings.server.tailcat.helper_placeholder", "/path/to/nola-tailcat")))
                                        .labelsHidden()
                                        .font(.system(.caption, design: .monospaced)).textFieldStyle(.roundedBorder)
                                        .disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.helperPath")
                                    Button(macSettingsText("mac.settings.server.tailcat.choose", "Choose…")) { chooseTailcatHelperBinary() }
                                        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                                        .disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.choose")
                                }
                            }
                            VStack(alignment: .leading, spacing: 5) {
                                Text(macSettingsText("mac.settings.server.tailcat.sha256", "Helper SHA-256")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                                HStack(spacing: 8) {
                                    TextField("", text: $managedServerTailcatHelperSHA256, prompt: Text(macSettingsText("mac.settings.server.tailcat.sha256_placeholder", "64-character lowercase hex digest")))
                                        .labelsHidden()
                                        .font(.system(.caption, design: .monospaced)).textFieldStyle(.roundedBorder)
                                        .disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.sha256")
                                    Button(macSettingsText("mac.settings.server.tailcat.compute", "Compute SHA-256")) { computeTailcatHelperSHA256() }
                                        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                                        .disabled(!managedServerPermissionModeIsEditable || managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                    if hasCustomTailcatOverride {
                                        Button(macSettingsText("mac.settings.server.tailcat.clear", "Use Built-in")) {
                                            managedServerTailcatHelperPath = ""; managedServerTailcatHelperSHA256 = ""; managedServerTailcatError = nil
                                        }
                                        .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(!managedServerPermissionModeIsEditable)
                                    }
                                }
                            }
                        }
                        .padding(.top, 6)
                    }
                    .font(.caption).foregroundStyle(.secondary)
                }
            }
            .disclosureGroupStyle(MacRowDisclosureStyle()).font(.callout)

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
                localHostWorkspaceSettings = nil; localWorkspaceSettingsError = nil; localWorkspaceSettingsFeedback = nil
            }
        }
    }

    @ViewBuilder
    private func managedServerWorkspaceSettingsCard(info: MacManagedNolaServerInfo) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Image(systemName: "folder.badge.gearshape").font(.system(size: 13, weight: .semibold)).foregroundStyle(MacDesignColor.brand)
                Text(String(localized: "Host Workspace Settings")).font(.callout.weight(.semibold))
                Spacer()
                if isLoadingLocalWorkspaceSettings || isSavingLocalWorkspaceSettings { ProgressView().controlSize(.small) }
            }
            if let error = localWorkspaceSettingsError {
                Text(error).font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
                    .accessibilityIdentifier("mac.server.workspaceError")
            }
            if let feedback = localWorkspaceSettingsFeedback {
                Label(feedback, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green)
            }

            VStack(alignment: .leading, spacing: 5) {
                Text(String(localized: "Default Workspace Directory")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                HStack(spacing: 8) {
                    Text(localHostWorkspaceSettings?.defaultWorkspaceDir ?? String(localized: "Sandbox Default"))
                        .font(.system(.caption, design: .monospaced))
                        .foregroundStyle(localHostWorkspaceSettings?.defaultWorkspaceDir == nil ? .secondary : .primary)
                        .lineLimit(1).truncationMode(.middle)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 8).padding(.vertical, 5)
                        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 6))
                    Button(String(localized: "Choose Folder…")) { chooseLocalHostDefaultWorkspace(info: info) }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isSavingLocalWorkspaceSettings)
                    if localHostWorkspaceSettings?.defaultWorkspaceDir != nil {
                        Button(String(localized: "Use Sandbox Default")) {
                            Task { await saveLocalHostWorkspaceSettings(info: info, defaultWorkspaceDir: nil, sharedRootDirs: localHostWorkspaceSettings?.sharedRootDirs ?? []) }
                        }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isSavingLocalWorkspaceSettings)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(String(localized: "Shared Root Directories")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                    Spacer()
                    Button { addLocalHostSharedRootDir(info: info) } label: { Label(String(localized: "Add Folder…"), systemImage: "plus") }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isSavingLocalWorkspaceSettings)
                        .accessibilityIdentifier("mac.server.addSharedRoot")
                }
                let roots = localHostWorkspaceSettings?.sharedRootDirs ?? []
                if roots.isEmpty {
                    Text(String(localized: "No shared folders configured. Remote clients can only use the default workspace."))
                        .font(.caption2).foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 4) {
                        ForEach(roots, id: \.self) { root in
                            HStack(spacing: 6) {
                                Image(systemName: "folder").font(.caption2).foregroundStyle(.secondary)
                                Text(root).font(.system(.caption2, design: .monospaced)).lineLimit(1).truncationMode(.middle)
                                Spacer(minLength: 4)
                                Button {
                                    let updated = roots.filter { $0 != root }
                                    Task { await saveLocalHostWorkspaceSettings(info: info, defaultWorkspaceDir: localHostWorkspaceSettings?.defaultWorkspaceDir, sharedRootDirs: updated) }
                                } label: { Image(systemName: "xmark").font(.system(size: 10, weight: .semibold)) }
                                .buttonStyle(.borderless).foregroundStyle(.secondary).disabled(isSavingLocalWorkspaceSettings)
                                .help(String(localized: "Remove"))
                            }
                            .padding(.horizontal, 8).padding(.vertical, 4)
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
            localHostWorkspaceSettings = try await MacRemoteHostService.shared.fetchLocalHostWorkspaceSettings(baseURL: info.origin, token: info.accessToken)
            localWorkspaceSettingsError = nil
        } catch { localWorkspaceSettingsError = macRemoteHostUserFacingError(error) }
    }

    private func pickDirectory(title: String) -> URL? {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false; panel.canChooseDirectories = true; panel.allowsMultipleSelection = false
        panel.title = title
        return panel.runModal() == .OK ? panel.url : nil
    }

    private func chooseLocalHostDefaultWorkspace(info: MacManagedNolaServerInfo) {
        guard let url = pickDirectory(title: String(localized: "Choose Default Host Workspace Directory")) else { return }
        Task { await saveLocalHostWorkspaceSettings(info: info, defaultWorkspaceDir: url.path, sharedRootDirs: localHostWorkspaceSettings?.sharedRootDirs ?? []) }
    }

    private func addLocalHostSharedRootDir(info: MacManagedNolaServerInfo) {
        guard let url = pickDirectory(title: String(localized: "Add Shared Root Directory")) else { return }
        var roots = localHostWorkspaceSettings?.sharedRootDirs ?? []
        if !roots.contains(url.path) { roots.append(url.path) }
        Task { await saveLocalHostWorkspaceSettings(info: info, defaultWorkspaceDir: localHostWorkspaceSettings?.defaultWorkspaceDir, sharedRootDirs: roots) }
    }

    private func saveLocalHostWorkspaceSettings(info: MacManagedNolaServerInfo, defaultWorkspaceDir: String?, sharedRootDirs: [String]) async {
        isSavingLocalWorkspaceSettings = true; localWorkspaceSettingsError = nil; localWorkspaceSettingsFeedback = nil
        defer { isSavingLocalWorkspaceSettings = false }
        do {
            localHostWorkspaceSettings = try await MacRemoteHostService.shared.updateLocalHostWorkspaceSettings(
                baseURL: info.origin, token: info.accessToken, defaultWorkspaceDir: defaultWorkspaceDir, sharedRootDirs: sharedRootDirs
            )
            localWorkspaceSettingsFeedback = String(localized: "Host workspace settings saved.")
        } catch { localWorkspaceSettingsError = macRemoteHostUserFacingError(error) }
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
        withAnimation(MacDesignTokens.Motion.reveal) { serverCopyFeedback = feedback }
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
    private func settingsCard<Content: View>(
        fill: Color = MacDesignColor.panel,
        border: Color = MacDesignColor.glassRim,
        lineWidth: CGFloat = 1,
        hPadding: CGFloat = 16,
        vPadding: CGFloat = 16,
        @ViewBuilder content: () -> Content
    ) -> some View {
        content()
            .padding(.horizontal, hPadding)
            .padding(.vertical, vPadding)
            .background(fill, in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: MacDesignTokens.Radius.card, style: .continuous)
                    .strokeBorder(border, lineWidth: lineWidth)
            }
    }

    private func iconBadge(_ systemName: String, color: Color, size: CGFloat = 28, fontSize: CGFloat = 14, radius: CGFloat = 8, fillOpacity: Double = 0.10) -> some View {
        Image(systemName: systemName)
            .font(.system(size: fontSize, weight: .semibold))
            .foregroundStyle(color)
            .frame(width: size, height: size)
            .background(color.opacity(fillOpacity), in: RoundedRectangle(cornerRadius: radius))
    }

    private func capsuleBadge(_ text: String, foreground: Color = .secondary, background: Color = MacDesignColor.subtleFill, hPad: CGFloat = 6, vPad: CGFloat = 1, weight: Font.Weight = .semibold) -> some View {
        Text(text)
            .font(.caption2.weight(weight))
            .foregroundStyle(foreground)
            .padding(.horizontal, hPad)
            .padding(.vertical, vPad)
            .background(background, in: Capsule())
    }

    private func persistedBinding<T>(_ binding: Binding<T>, save: @escaping (T) -> Void) -> Binding<T> {
        Binding(get: { binding.wrappedValue }, set: { binding.wrappedValue = $0; save($0) })
    }

    private func modelCountSummary(count: Int, defaultName: String?) -> String {
        defaultName.map { String(format: String(localized: "%lld models · Default %@"), Int64(count), $0) }
            ?? String(format: String(localized: "%lld models"), Int64(count))
    }

    private func latestConversationID() async -> String? {
        await Task.detached(priority: .userInitiated) {
            ((try? MacApplicationPort.shared.listConversations()) ?? [])
                .sorted { $0.updatedAtMs > $1.updatedAtMs }
                .first?.id
        }.value
    }

    @ViewBuilder
    private var lanDiscoveryCard: some View {
        settingsCard(fill: MacDesignColor.brand.opacity(0.06), border: MacDesignColor.brand.opacity(0.28), hPadding: 14, vPadding: 14) {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 8) {
                    if lanHostBrowser.isSearching {
                        ProgressView().controlSize(.small)
                    } else {
                        Image(systemName: "bonjour").font(.system(size: 13, weight: .semibold)).foregroundStyle(MacDesignColor.brand)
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
                    .buttonStyle(MacActionButtonStyle()).controlSize(.mini)
                }
                if let error = lanHostBrowser.lastError, !error.isEmpty {
                    Text(error).font(.caption2).foregroundStyle(.red)
                }
                if lanHostBrowser.hosts.isEmpty {
                    Text(String(localized: "Searching for `_nola._tcp` hosts on your local network…")).font(.caption2).foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        ForEach(lanHostBrowser.hosts) { discovered in
                            HStack(spacing: 8) {
                                Image(systemName: "desktopcomputer").font(.system(size: 13, weight: .medium)).foregroundStyle(MacDesignColor.brand)
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 5) {
                                        Text(discovered.displayName).font(.caption.weight(.semibold)).lineLimit(1)
                                        capsuleBadge(discovered.tailcatAvailable ? "LAN · Tailcat" : "LAN", hPad: 5, weight: .medium)
                                    }
                                    Text(discovered.origin.absoluteString)
                                        .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                                }
                                Spacer(minLength: 6)
                                Button(String(localized: "Pair")) { selectDiscoveredLanHost(discovered) }
                                    .buttonStyle(.nolaProminent).controlSize(.small)
                            }
                            .padding(8)
                            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8))
                        }
                    }
                }
            }
        }
    }

    @ViewBuilder
    private var savedHostsRosterCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            if showsLanDiscovery { lanDiscoveryCard }
            if savedHosts.isEmpty {
                Text(String(localized: "No saved Hosts yet. Scan your LAN or connect to a Nola Server below to add it to your roster."))
                    .font(.caption).foregroundStyle(.secondary)
            } else {
                ForEach(savedHosts) { host in
                    if host.id == activeSavedHostID { activeSavedHostCard(host) }
                    else { inactiveSavedHostCard(host) }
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
                if !trimmed.isEmpty, seen.insert(trimmed).inserted { result.append(trimmed) }
            }
            if !resolvedWorkspace.isEmpty, seen.insert(resolvedWorkspace).inserted { result.insert(resolvedWorkspace, at: 0) }
            return result
        }()

        return settingsCard(border: MacDesignColor.brand.opacity(0.55), lineWidth: 1.25) {
            VStack(alignment: .leading, spacing: 12) {
                HStack(alignment: .top, spacing: 12) {
                    iconBadge("desktopcomputer", color: MacDesignColor.brand, size: 34, fontSize: 16, radius: 9, fillOpacity: 0.12)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(host.displayName).font(.callout.weight(.semibold)).lineLimit(1)
                        HStack(spacing: 5) {
                            Circle().fill(activeHostStatusColor).frame(width: 7, height: 7)
                            Text(activeHostStatusLine(latencyMs: latencyMs, transport: transport))
                                .font(.caption).foregroundStyle(activeHostStatusColor)
                        }
                    }
                    Spacer(minLength: 8)
                    capsuleBadge(String(localized: "Active"), foreground: MacDesignColor.brand, background: MacDesignColor.brand.opacity(0.14), hPad: 8, vPad: 3)
                    hostRowMenu(host)
                }

                HStack(spacing: 6) {
                    if let hostIDPrefix {
                        Text(hostIDPrefix).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
                        Text("·").foregroundStyle(.tertiary)
                    }
                    if !resolvedWorkspace.isEmpty {
                        Label(resolvedWorkspace, systemImage: "folder")
                            .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
                            .lineLimit(1).truncationMode(.middle)
                        Text("·").foregroundStyle(.tertiary)
                    }
                    Text(modelCountSummary(count: effectiveModelCount, defaultName: defaultModelName))
                        .font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                }

                if !profiles.isEmpty {
                    Divider()
                    VStack(alignment: .leading, spacing: 6) {
                        HStack(spacing: 6) {
                            Text(String(format: String(localized: "Host Models (%lld)"), Int64(profiles.count)))
                                .font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            if isLoadingRemoteModels { ProgressView().controlSize(.mini) }
                            Spacer()
                            if let feedback = hostModelSwitchFeedback { Text(feedback).font(.caption2).foregroundStyle(.green) }
                        }
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 6) {
                                ForEach(profiles, id: \.profileID) { profile in
                                    let isDefault = defaultProfileID == profile.profileID
                                    let isSelected = (activeSelectedHostModelID ?? defaultProfileID) == profile.profileID
                                    Button { Task { await switchActiveHostModel(profile) } } label: {
                                        HStack(spacing: 4) {
                                            Text(profile.displayName).font(.caption.weight(isSelected ? .semibold : .medium))
                                            if isDefault { Text("(\(String(localized: "Default")))").font(.caption2).opacity(0.85) }
                                        }
                                        .padding(.horizontal, 10).padding(.vertical, 5)
                                        .foregroundStyle(isSelected ? MacDesignColor.brand : .primary)
                                        .background(isSelected ? MacDesignColor.brand.opacity(0.14) : MacDesignColor.subtleFill, in: Capsule())
                                        .overlay { Capsule().stroke(isSelected ? MacDesignColor.brand.opacity(0.45) : MacDesignColor.borderSubtle, lineWidth: 0.75) }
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
                            Text(String(localized: "Host Workspace Directory")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                            if isScratch { capsuleBadge(String(localized: "Sandbox"), foreground: .orange, background: Color.orange.opacity(0.14)) }
                            Spacer()
                            if isSwitchingActiveHostWorkspace { ProgressView().controlSize(.mini) }
                        }
                        HStack(spacing: 8) {
                            Menu {
                                if !workspaceChoices.isEmpty {
                                    Section(String(localized: "Recent & Shared Workspaces")) {
                                        ForEach(workspaceChoices, id: \.self) { path in
                                            Button { Task { await quickSwitchActiveHostWorkspace(to: path) } } label: {
                                                Label(path, systemImage: path == resolvedWorkspace ? "checkmark" : "folder")
                                            }
                                        }
                                    }
                                    Divider()
                                }
                                Button { Task { await quickSwitchActiveHostWorkspace(to: "default") } } label: {
                                    Label(String(localized: "Use Default Workspace"), systemImage: "arrow.uturn.backward")
                                }
                            } label: {
                                HStack(spacing: 6) {
                                    Text(resolvedWorkspace.isEmpty ? String(localized: "Default Host workspace") : resolvedWorkspace)
                                        .font(.system(.caption, design: .monospaced)).lineLimit(1).truncationMode(.middle)
                                    Spacer(minLength: 4)
                                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 10, weight: .semibold)).foregroundStyle(.secondary)
                                }
                                .padding(.horizontal, 8).padding(.vertical, 5)
                                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 7))
                                .overlay { RoundedRectangle(cornerRadius: 7).stroke(MacDesignColor.borderSubtle, lineWidth: 0.5) }
                            }
                            .menuStyle(.borderlessButton)
                            .disabled(isSwitchingActiveHostWorkspace)

                            Button(String(localized: "Browse…")) { showsWorkspaceBrowserSheet = true }
                                .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                                .accessibilityIdentifier("mac.host.browseWorkspace")
                        }

                        if isScratch {
                            HStack(spacing: 6) {
                                Image(systemName: "exclamationmark.triangle.fill").font(.caption2).foregroundStyle(.orange)
                                Text(String(localized: "Sandbox directory notice: temporary sandbox files are not synced across hosts."))
                                    .font(.caption2).foregroundStyle(.orange)
                            }
                            .padding(.horizontal, 8).padding(.vertical, 5)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(Color.orange.opacity(0.10), in: RoundedRectangle(cornerRadius: 6))
                        }

                        if let feedback = workspaceSwitchFeedback {
                            Label(feedback, systemImage: "checkmark.circle.fill").font(.caption2).foregroundStyle(.green)
                        }
                    }
                }
            }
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

        return settingsCard(vPadding: 14) {
            HStack(alignment: .center, spacing: 10) {
                iconBadge("laptopcomputer", color: isOnline ? .green : .secondary, size: 30)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(host.displayName).font(.callout.weight(.semibold)).lineLimit(1)
                        Circle().fill(isOnline ? Color.green : Color.secondary.opacity(0.6)).frame(width: 6, height: 6)
                        if isOnline {
                            Text(latency.map { "\(String(localized: "Online")) · \($0)ms · \(transport)" } ?? "\(String(localized: "Online")) · \(transport)")
                                .font(.caption2).foregroundStyle(.green)
                        } else {
                            Text(offlineSubtitle(for: host)).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                    HStack(spacing: 6) {
                        if !isOnline {
                            Text(URL(string: host.baseURLString)?.host ?? host.baseURLString)
                                .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                        }
                        if let ws = workspace, !ws.isEmpty {
                            if !isOnline { Text("·").foregroundStyle(.tertiary) }
                            Label(ws, systemImage: "folder")
                                .font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
                                .lineLimit(1).truncationMode(.middle)
                        }
                        if let modelCount {
                            Text("·").foregroundStyle(.tertiary)
                            Text(modelCountSummary(count: modelCount, defaultName: probe?.defaultModelName))
                                .font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                        }
                    }
                }
                Spacer(minLength: 8)
                Button(reachability == .offline ? String(localized: "Reconnect") : String(localized: "Switch")) {
                    switchToSavedHost(host)
                }
                .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(checkingHost)
                hostRowMenu(host)
            }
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
        if let convID = await latestConversationID() {
            do {
                try await MacRemoteHostService.shared.updateRemoteConversationModelOverride(
                    conversationId: convID, modelOverride: profile.profileID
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
        guard let convID = await latestConversationID() else {
            showsWorkspaceBrowserSheet = true
            return
        }
        do {
            let result = try await MacRemoteHostService.shared.updateRemoteConversationWorkspace(
                conversationId: convID, workspaceRoot: path
            )
            activeWorkspaceRoot = result.workspaceRoot
            activeWorkspaceIsScratch = result.isScratch
            if !activeRecentWorkspaces.contains(result.workspaceRoot) {
                activeRecentWorkspaces.insert(result.workspaceRoot, at: 0)
            }
            if let activeID = activeSavedHostID {
                hostConfigurationStore.updateHostMetadata(id: activeID, workspaceRoot: result.workspaceRoot, modelCount: nil)
                reloadSavedHostRoster()
            }
            workspaceSwitchFeedback = String(localized: "Switched Host workspace directory.")
        } catch {
            settingsError = macRemoteHostUserFacingError(error)
        }
    }

    private func probeInactiveSavedHosts() {
        let inactiveIDs = savedHosts.filter { $0.id != activeSavedHostID }.map(\.id)
        guard !inactiveIDs.isEmpty else { return }
        Task {
            await withTaskGroup(of: MacSavedHostProbeResult.self) { group in
                for id in inactiveIDs { group.addTask { await MacRemoteHostService.shared.probeSavedHost(id: id) } }
                for await result in group { hostProbeResults[result.hostID] = result }
            }
            reloadSavedHostRoster()
        }
    }

    private func hostModelsCard(_ report: MacRemoteHostConnectionReport) -> some View {
        let profiles = remoteModelCatalog?.profiles ?? []
        let defaultProfileID = remoteModelCatalog?.defaultResolution.profileID
        let displayedCount = remoteModelCatalog?.profiles.count ?? report.modelCount
        return settingsCard {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 10) {
                    iconBadge("cpu", color: MacDesignColor.brand)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(String(localized: "Host Models")).font(.callout.weight(.semibold))
                            capsuleBadge("\(displayedCount)")
                        }
                        Text(String(localized: "Models available on the connected Nola Server")).font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 8)
                    if isLoadingRemoteModels {
                        ProgressView().controlSize(.small)
                    } else {
                        Button {
                            guard let config = hostConfigurationStore.load() else { return }
                            let revision = hostVerificationRevision
                            let rosterID = activeSavedHostID
                            Task { await refreshRemoteModelCatalog(configuration: config, revision: revision, rosterHostID: rosterID) }
                        } label: { Image(systemName: "arrow.clockwise") }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                        .help(String(localized: "Refresh Host Models"))
                    }
                }
                if let error = remoteModelCatalogError {
                    Text(error).font(.caption).foregroundStyle(.red)
                } else if !profiles.isEmpty {
                    VStack(alignment: .leading, spacing: 5) {
                        ForEach(profiles, id: \.profileID) { profile in
                            HStack(spacing: 6) {
                                Text(profile.displayName).font(.caption.weight(.medium))
                                if profile.modelName != profile.displayName {
                                    Text(profile.modelName).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
                                }
                                if defaultProfileID == profile.profileID {
                                    capsuleBadge(String(localized: "Default"), foreground: MacDesignColor.brand, background: MacDesignColor.brand.opacity(0.12))
                                }
                                Spacer(minLength: 0)
                            }
                        }
                    }
                    .padding(.top, 2)
                } else if !isLoadingRemoteModels {
                    Text(String(localized: "No models configured on this Host.")).font(.caption).foregroundStyle(.secondary)
                }
            }
        }
    }

    private func hostWorkspaceCard(_ report: MacRemoteHostConnectionReport) -> some View {
        let resolvedWorkspace = activeWorkspaceRoot ?? report.workspaceRoot ?? report.defaultWorkspaceDir ?? ""
        let isScratch = activeWorkspaceRoot != nil ? activeWorkspaceIsScratch : report.isScratchWorkspace
        let sharedRoots = activeSharedRootDirs.isEmpty ? report.sharedRootDirs : activeSharedRootDirs
        return settingsCard {
            VStack(alignment: .leading, spacing: 8) {
                HStack(alignment: .center, spacing: 10) {
                    iconBadge("folder", color: isScratch ? .orange : MacDesignColor.brand)
                    VStack(alignment: .leading, spacing: 2) {
                        HStack(spacing: 6) {
                            Text(String(localized: "Host Workspace Directory")).font(.callout.weight(.semibold))
                            if isScratch { capsuleBadge(String(localized: "Sandbox"), foreground: .orange, background: Color.orange.opacity(0.12)) }
                        }
                        Text(resolvedWorkspace.isEmpty ? String(localized: "Default Host workspace") : resolvedWorkspace)
                            .font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary)
                            .textSelection(.enabled).lineLimit(2)
                    }
                    Spacer(minLength: 8)
                    Button(String(localized: "Browse / Switch Directory")) { showsWorkspaceBrowserSheet = true }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                        .accessibilityIdentifier("mac.host.browseWorkspace")
                }
                if let feedback = workspaceSwitchFeedback {
                    Label(feedback, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(.green)
                }
                if !sharedRoots.isEmpty {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(String(localized: "Shared Root Directories")).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                        ForEach(sharedRoots, id: \.self) { root in
                            Text(root).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary)
                                .textSelection(.enabled).lineLimit(1)
                        }
                    }
                    .padding(.top, 2)
                }
            }
        }
    }

    private func messagingChannelStatusCard(_ report: MacRemoteHostConnectionReport) -> some View {
        settingsCard {
            HStack(alignment: .center, spacing: 12) {
                iconBadge("message.badge.waveform", color: report.messagingWorkerEnabled ? .green : .secondary, size: 30, fontSize: 15, radius: 9)
                VStack(alignment: .leading, spacing: 3) {
                    Text(macSettingsText("mac.settings.messaging.title", "Messaging channels")).font(.callout.weight(.semibold))
                    Text(String(format: macSettingsText("mac.settings.messaging.summary", "%lld connected of %lld · worker %@"),
                                Int64(report.messagingConnectedCount), Int64(report.messagingChannelCount),
                                report.messagingWorkerEnabled ? macSettingsText("mac.settings.messaging.running", "running") : macSettingsText("mac.settings.messaging.stopped", "stopped")))
                        .font(.caption).foregroundStyle(.secondary)
                    Text(macSettingsText("mac.settings.messaging.providers", "Telegram · Feishu / Lark · WeChat iLink · WeCom"))
                        .font(.caption2.weight(.medium)).foregroundStyle(MacDesignColor.brand)
                }
                Spacer(minLength: 12)
                HStack(spacing: 8) {
                    Button { isShowingMessagingChannelsSheet = true } label: {
                        Text(macSettingsText("mac.settings.messaging.configure", "Configure"))
                    }
                    .buttonStyle(.nolaProminent)
                    if let url = report.messagingManagementURL {
                        Button { isOpeningHostManagement = true } label: {
                            HStack(spacing: 6) {
                                ZStack {
                                    Image(systemName: "arrow.up.right.square").opacity(isOpeningHostManagement ? 0 : 1)
                                    if isOpeningHostManagement { ProgressView().controlSize(.small) }
                                }
                                .frame(width: 16, height: 16).accessibilityHidden(true)
                                Text(macSettingsText("mac.settings.messaging.manage", "Manage on Nola Server"))
                            }
                        }
                        .buttonStyle(MacActionButtonStyle()).disabled(isOpeningHostManagement)
                        .task(id: isOpeningHostManagement) {
                            guard isOpeningHostManagement else { return }
                            defer { isOpeningHostManagement = false }
                            let revision = hostVerificationRevision
                            let target = url.path + (url.query.map { "?\($0)" } ?? "") + (url.fragment.map { "#\($0)" } ?? "")
                            do {
                                let managementURL = try await MacRemoteHostService.shared.requestWebManagementURL(target: target)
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
            }
        }
    }

    private var localMessagingChannelsCard: some View {
        settingsCard {
            HStack(alignment: .center, spacing: 12) {
                iconBadge(
                    "message.badge.waveform",
                    color: managedServer.state.isRunning ? .green : .secondary,
                    size: 30,
                    fontSize: 15,
                    radius: 9
                )
                VStack(alignment: .leading, spacing: 3) {
                    Text(macSettingsText("mac.settings.messaging.title", "Messaging channels"))
                        .font(.callout.weight(.semibold))
                    switch managedServer.state {
                    case .ready(let info):
                        Text(
                            macSettingsHookLocalized(
                                zhHans: "本地 Nola Server 运行中 · \(info.origin.absoluteString)",
                                zhHant: "本機 Nola Server 執行中 · \(info.origin.absoluteString)",
                                en: "Local Nola Server running · \(info.origin.absoluteString)",
                                ja: "ローカル Nola Server 実行中 · \(info.origin.absoluteString)",
                                ko: "로컬 Nola Server 실행 중 · \(info.origin.absoluteString)",
                                de: "Lokaler Nola Server aktiv · \(info.origin.absoluteString)",
                                es: "Nola Server local en ejecución · \(info.origin.absoluteString)",
                                fr: "Nola Server local actif · \(info.origin.absoluteString)",
                                ru: "Локальный Nola Server запущен · \(info.origin.absoluteString)"
                            )
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    case .starting:
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text(
                                macSettingsHookLocalized(
                                    zhHans: "正在启动本地 Nola Server…",
                                    zhHant: "正在啟動本機 Nola Server…",
                                    en: "Starting local Nola Server…",
                                    ja: "ローカル Nola Server を起動しています…",
                                    ko: "로컬 Nola Server를 시작하는 중…",
                                    de: "Lokaler Nola Server wird gestartet…",
                                    es: "Iniciando Nola Server local…",
                                    fr: "Démarrage du Nola Server local…",
                                    ru: "Запуск локального Nola Server…"
                                )
                            )
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        }
                    case .failed(let message):
                        Text(message)
                            .font(.caption)
                            .foregroundStyle(.red)
                            .fixedSize(horizontal: false, vertical: true)
                    case .stopped:
                        Text(
                            macSettingsHookLocalized(
                                zhHans: "启动本地 Nola Server（或连接远程主机）后即可配置和管理消息渠道。",
                                zhHant: "啟動本機 Nola Server（或連線遠端主機）後即可設定與管理訊息管道。",
                                en: "Start the local Nola Server (or connect a remote host) to configure and manage messaging channels.",
                                ja: "ローカル Nola Server を起動（またはリモートホストへ接続）するとメッセージチャネルを設定できます。",
                                ko: "로컬 Nola Server를 시작하거나 원격 호스트에 연결하면 메시징 채널을 구성할 수 있습니다.",
                                de: "Starten Sie den lokalen Nola Server (oder verbinden Sie einen Remote-Host), um Nachrichtenkanäle zu konfigurieren.",
                                es: "Inicia el Nola Server local (o conecta un host remoto) para configurar y administrar los canales de mensajería.",
                                fr: "Démarrez le Nola Server local (ou connectez un hôte distant) pour configurer les canaux de messagerie.",
                                ru: "Запустите локальный Nola Server (или подключите удалённый хост), чтобы настроить каналы сообщений."
                            )
                        )
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                    Text(macSettingsText("mac.settings.messaging.providers", "Telegram · Feishu / Lark · WeChat iLink · WeCom"))
                        .font(.caption2.weight(.medium))
                        .foregroundStyle(MacDesignColor.brand)
                }
                Spacer(minLength: 12)
                switch managedServer.state {
                case .ready:
                    Button { isShowingMessagingChannelsSheet = true } label: {
                        Text(
                            macSettingsHookLocalized(
                                zhHans: "管理消息渠道",
                                zhHant: "管理訊息管道",
                                en: "Configure",
                                ja: "チャネルを管理",
                                ko: "채널 관리",
                                de: "Kanäle verwalten",
                                es: "Configurar",
                                fr: "Configurer",
                                ru: "Настроить"
                            )
                        )
                    }
                    .buttonStyle(.nolaProminent)
                case .starting:
                    ProgressView().controlSize(.small)
                case .stopped, .failed:
                    Button {
                        managedServerEnabled = true
                        UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey)
                        Task { await managedServer.start() }
                    } label: {
                        Label(
                            macSettingsHookLocalized(
                                zhHans: "启动本地 Nola Server",
                                zhHant: "啟動本機 Nola Server",
                                en: "Start Local Nola Server",
                                ja: "ローカル Nola Server を起動",
                                ko: "로컬 Nola Server 시작",
                                de: "Lokalen Nola Server starten",
                                es: "Iniciar Nola Server local",
                                fr: "Démarrer le Nola Server local",
                                ru: "Запустить локальный Nola Server"
                            ),
                            systemImage: "play.fill"
                        )
                    }
                    .buttonStyle(.nolaProminent)
                }
            }
            .animation(MacDesignTokens.Motion.reveal, value: managedServer.state)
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
                withAnimation(MacDesignTokens.Motion.reveal) {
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
            withAnimation(MacDesignTokens.Motion.reveal) {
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
        withAnimation(MacDesignTokens.Motion.reveal) {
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
            Section {
                AppleAppearancePicker()
                AppleReadingFontPicker()
                AppleUIFontPicker()
                AppleFontScalePicker()
            }
            Section(macSettingsText("mac.data_sources.kind.database", "Database")) {
                let url = MacApplicationPort.shared.databaseURL
                HStack {
                    Text(verbatim: url.path)
                        .font(.callout.monospaced())
                        .textSelection(.enabled)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Button(macSettingsText("mac.extensions.action.reveal", "Reveal in Finder")) {
                        NSWorkspace.shared.activateFileViewerSelecting([url])
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
            }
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
                Toggle(isOn: Binding(
                    get: { scheduleAfterQuit },
                    set: { enabled in
                        scheduleAfterQuit = enabled
                        MacBackgroundSchedulerService.configure()
                        guard enabled else { return }
                        switch MacBackgroundSchedulerService.status {
                        case .enabled: break
                        case .requiresApproval:
                            settingsError = macSettingsText("mac.settings.schedule_after_quit.approval", "Allow Nola to run in the background in System Settings.")
                            SMAppService.openSystemSettingsLoginItems()
                        default:
                            scheduleAfterQuit = false
                            settingsError = macSettingsText("mac.settings.schedule_after_quit.unavailable", "Background scheduling requires an installed, signed copy of Nola.")
                        }
                    }
                )) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(macSettingsText("mac.settings.schedule_after_quit", "Run scheduled tasks after quitting"))
                        Text(macSettingsText("mac.settings.schedule_after_quit.detail", "macOS checks for due tasks every minute. Browser control and sharing stop when you quit."))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .toggleStyle(.macSwitch)
            }

            Section(macSettingsText("mac.settings.section.interaction", "Input & Navigation")) {
                Picker(macSettingsText("mac.settings.send_shortcut", "Send message with"),
                       selection: persistedBinding($sendShortcut) { MacAssistantPreferences.setSendShortcut($0) }) {
                    Text(macSettingsText("mac.settings.send_shortcut.return", "Return")).tag("enter")
                    Text(macSettingsText("mac.settings.send_shortcut.cmd_return", "⌘ + Return")).tag("cmd_enter")
                }
                Picker(macSettingsText("mac.settings.initial_section", "Start in"),
                       selection: persistedBinding($initialSection) { MacAssistantPreferences.setInitialSection($0) }) {
                    ForEach(MacWorkspaceSection.sidebarSections) { section in
                        Text(section.title).tag(section.rawValue)
                    }
                }
                Toggle(
                    macSettingsText("mac.settings.conversations.group_by_workspace", "Group conversations by workspace"),
                    isOn: persistedBinding($groupConversationsByWorkspace) { MacAssistantPreferences.setGroupConversationsByWorkspace($0) }
                )
                .toggleStyle(.macSwitch)
                Picker(
                    macSettingsText("mac.settings.conversations.auto_archive", "Auto-archive inactive conversations"),
                    selection: persistedBinding($conversationAutoArchiveDays) { MacAssistantPreferences.setConversationAutoArchiveDays($0) }
                ) {
                    Text(macSettingsText("mac.settings.conversations.auto_archive_off", "Never")).tag(0)
                    ForEach([3, 7, 14, 30, 90], id: \.self) { days in
                        Text(String(format: macSettingsText("mac.settings.conversations.auto_archive_days", "After %d days without user input"), days)).tag(days)
                    }
                }
                LabeledContent(macSettingsText("mac.settings.language", "Language")) {
                    Button(macSettingsText("mac.settings.open_language_settings", "System Language Settings…")) {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Localization-Settings.extension") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                }
            }
            Section { AppleSoftwareUpdateSection() }
        case .providers:
            Section(macSettingsText("mac.settings.section.provider", "API Providers")) {
                Text(macSettingsText("mac.settings.provider.detail", "Manage multiple endpoints and models in Model Center. Priorities, order, and allowed uses determine which models are available."))
                    .font(.callout).foregroundStyle(.secondary)
                LabeledContent(macSettingsText("mac.settings.provider.endpoints", "Endpoints")) { Text(providerEndpointCount, format: .number) }
                LabeledContent(macSettingsText("mac.settings.provider.chat_models", "Chat models")) { Text(providerChatModelCount, format: .number) }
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
                        else { MacModelCenterNavigationState.shared.showRemoteModels(); openWindow(id: "model-center") }
                    } label: {
                        Label(macSettingsText("mac.settings.provider.open_model_center", "Manage API Models"), systemImage: "arrow.up.forward.app")
                    }
                    .buttonStyle(.nolaProminent)

                    Button {
                        MacModelCenterNavigationState.shared.showLocalModels()
                        openWindow(id: "model-center")
                    } label: {
                        Label(macSettingsText("mac.settings.provider.manage_local_models", "Manage Local Models"), systemImage: "cpu")
                    }
                    .buttonStyle(MacActionButtonStyle())
                }
            }
            MacSubagentRoutingSection(preference: defaultChatModel, style: .settingsForm)

        case .agent:
            Section(macSettingsText("mac.settings.section.conversation_defaults", "Conversation Defaults")) {
                Text(macSettingsText("mac.settings.agent.defaults_detail", "These defaults apply globally. Individual conversations can choose whether to use memory and retrieval."))
                    .font(.callout).foregroundStyle(.secondary)
                Picker(macSettingsText("mac.settings.agent.default_execution_backend", "Default execution engine"),
                       selection: persistedBinding($defaultExecutionBackend) { MacAssistantPreferences.setDefaultExecutionBackend($0) }) {
                    Text(verbatim: "Nola").tag("nola")
                    Text(verbatim: "Codex").tag("codex")
                    Text(verbatim: "Claude Code").tag("claude_code")
                    Text(verbatim: "Antigravity").tag("antigravity")
                    Text(verbatim: "OpenCode").tag("opencode")
                    Text(verbatim: "DeepSeek Harness").tag("dsh")
                }
                LabeledContent(macSettingsText("mac.settings.agent.default_permission", "Default permission mode")) {
                    Button(macSettingsText("mac.settings.agent.manage_permissions_button", "Manage in Permissions & Data →")) {
                        withAnimation(MacDesignTokens.Motion.responsive) { selectedCategory = .permissions }
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                    .accessibilityIdentifier("settings.agent.open_permissions_tab")
                }
                Picker(macSettingsText("mac.settings.agent.default_reasoning", "Default reasoning effort"),
                       selection: persistedBinding($defaultReasoningEffort) { MacAssistantPreferences.setDefaultReasoningEffort($0) }) {
                    Text(String(localized: "Automatic")).tag("automatic")
                    Text(String(localized: "reasoning.effort.none", table: "Reasoning")).tag("none")
                    Text(String(localized: "reasoning.effort.low", table: "Reasoning")).tag("low")
                    Text(String(localized: "reasoning.effort.medium", table: "Reasoning")).tag("medium")
                    Text(String(localized: "reasoning.effort.high", table: "Reasoning")).tag("high")
                    Text(String(localized: "reasoning.effort.xhigh", table: "Reasoning")).tag("xhigh")
                    Text(String(localized: "reasoning.effort.max", table: "Reasoning")).tag("max")
                }
                Picker(macSettingsText("mac.settings.agent.response_style", "Response style"),
                       selection: persistedBinding($defaultResponseStyle) { MacAssistantPreferences.setDefaultResponseStyle($0) }) {
                    Text(String(localized: "Concise")).tag("concise")
                    Text(String(localized: "Balanced")).tag("balanced")
                    Text(String(localized: "Detailed")).tag("detailed")
                }
                Picker(macSettingsText("mac.settings.agent.auto_compact", "Auto-compact context at"),
                       selection: persistedBinding($autoCompactTriggerPercent) { MacAssistantPreferences.setAutoCompactTriggerPercent($0) }) {
                    ForEach([70, 75, 80, 85, 90], id: \.self) { pct in Text(verbatim: "\(pct)%").tag(pct) }
                }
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
                    HStack(spacing: 8) {
                        Image(systemName: "brain.head.profile")
                            .foregroundStyle(MacDesignColor.brand)
                        Text(macSettingsText("mac.settings.agent.open_memory_center", "Open Memory Center"))
                            .font(.body.weight(.medium))
                            .foregroundStyle(.primary)
                        Spacer(minLength: 0)
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.tertiary)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 8, style: .continuous)
                            .strokeBorder(MacDesignColor.borderSubtle, lineWidth: 0.75)
                    }
                    .contentShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                }
                .buttonStyle(.plain)
                Label(
                    macSettingsText("mac.settings.agent.auto_saved", "Changes are saved automatically on this Mac."),
                    systemImage: "checkmark.circle"
                )
                .font(.caption)
                .foregroundStyle(.secondary)
            }

        case .messaging:
            Section(macSettingsText("mac.settings.messaging.title", "Messaging channels")) {
                if case .connected(let report) = hostConnectionState {
                    messagingChannelStatusCard(report)
                } else {
                    localMessagingChannelsCard
                }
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
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
                    .disabled(checkingHost)
                    .accessibilityIdentifier("mac.host.scanLan")
                    if isAddingNewHost {
                        Button(String(localized: "Cancel")) {
                            cancelAddingNewHost()
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .controlSize(.small)
                        .disabled(checkingHost)
                    } else {
                        Button {
                            beginAddingNewHost()
                        } label: {
                            Label(String(localized: "Add Host"), systemImage: "plus")
                        }
                        .buttonStyle(.nolaProminent)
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
                .buttonStyle(MacActionButtonStyle())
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
                        .buttonStyle(MacActionButtonStyle())
                        .disabled(checkingHost)
                        .accessibilityIdentifier("mac.host.remove")
                        .controlSize(.regular)
                    }
                    Spacer(minLength: 12)
                    if checkingHost {
                        Button(macSettingsText("mac.settings.host.cancel_verification", "Cancel Verification")) {
                            markHostConfigurationEdited()
                        }
                        .buttonStyle(MacActionButtonStyle())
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

        case .permissions, .data, .about:
            EmptyView()

        case .hooks:
            Section {
                Toggle(isOn: persistedBinding($hooksEnabled) { MacAssistantPreferences.setHooksEnabled($0) }) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(macSettingsHookLocalized(
                            zhHans: "启用生命周期 Hook", zhHant: "啟用生命週期 Hook", en: "Enable lifecycle hooks",
                            ja: "ライフサイクル Hook を有効にする", ko: "라이프사이클 Hook 활성화", de: "Lebenszyklus-Hooks aktivieren",
                            es: "Activar hooks de ciclo de vida", fr: "Activer les hooks de cycle de vie", ru: "Включить хуки жизненного цикла"
                        ))
                        Text(macSettingsHookLocalized(
                            zhHans: "允许在工具调用前后及会话起止时执行 ~/.nola/hooks.json 与受信任工作区的 .nola/hooks.json。默认关闭以保障安全。",
                            zhHant: "允許執行 ~/.nola/hooks.json 與受信任工作區的 .nola/hooks.json。預設關閉以保障安全。",
                            en: "Run hooks from ~/.nola/hooks.json and trusted workspace .nola/hooks.json on PreToolUse, PostToolUse, SessionStart, and Stop. Off by default.",
                            ja: "~/.nola/hooks.json および信頼されたワークスペースの Hook を実行します（既定オフ）。",
                            ko: "~/.nola/hooks.json 및 신뢰된 작업 공간의 Hook을 실행합니다. 기본적으로 꺼져 있습니다.",
                            de: "Führt Hooks aus ~/.nola/hooks.json und vertrauenswürdigen Workspaces aus. Standardmäßig deaktiviert.",
                            es: "Ejecuta hooks de ~/.nola/hooks.json y espacios de trabajo de confianza. Desactivado por defecto.",
                            fr: "Exécute les hooks de ~/.nola/hooks.json et des espaces de travail approuvés. Désactivé par défaut.",
                            ru: "Выполняет хуки из ~/.nola/hooks.json и доверенных рабочих пространств. По умолчанию выключено."
                        ))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .toggleStyle(.macSwitch)
                .accessibilityIdentifier("settings.agent.hooks_enabled")

                if hooksEnabled {
                    Toggle(isOn: persistedBinding($pluginHooksEnabled) { MacAssistantPreferences.setPluginHooksEnabled($0) }) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(macSettingsHookLocalized(
                                zhHans: "允许已安装插件的 Hook", zhHant: "允許已安裝外掛的 Hook", en: "Allow hooks from installed plugins",
                                ja: "インストール済みプラグインの Hook を許可", ko: "설치된 플러그인의 Hook 허용", de: "Hooks installierter Plugins erlauben",
                                es: "Permitir hooks de complementos instalados", fr: "Autoriser les hooks des plugins installés", ru: "Разрешить хуки установленных плагинов"
                            ))
                            Text(macSettingsHookLocalized(
                                zhHans: "开启后，已启用的插件目录中的 hooks.json 也会随生命周期事件触发。",
                                zhHant: "開啟後，已啟用外掛目錄中的 hooks.json 也會隨事件觸發。",
                                en: "When enabled, hooks.json shipped inside enabled plugins will also run on lifecycle events.",
                                ja: "有効にすると、有効なプラグイン内の hooks.json も実行されます。",
                                ko: "활성화하면 사용 중인 플러그인의 hooks.json도 함께 실행됩니다.",
                                de: "Wenn aktiviert, werden auch hooks.json aus aktivierten Plugins ausgeführt.",
                                es: "Al activarse, también se ejecutarán los hooks.json de complementos habilitados.",
                                fr: "Si activé, les hooks.json des plugins activés seront également exécutés.",
                                ru: "При включении также будут выполняться hooks.json из включённых плагинов."
                            ))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                    .toggleStyle(.macSwitch)
                    .accessibilityIdentifier("settings.agent.plugin_hooks_enabled")
                }
            }

            Section {
                if userHooks.isEmpty {
                    Text(macSettingsHookLocalized(
                        zhHans: "暂无自定义 Hook，可在下方添加或导入 JSON。",
                        zhHant: "尚無自訂 Hook，可在下方新增或匯入 JSON。",
                        en: "No custom hooks yet. Add one below or import JSON.",
                        ja: "カスタム Hook はまだありません。下から追加または JSON をインポートしてください。",
                        ko: "사용자 지정 Hook이 없습니다. 아래에서 추가하거나 JSON을 가져오세요.",
                        de: "Noch keine eigenen Hooks. Unten hinzufügen oder JSON importieren.",
                        es: "Aún no hay hooks personalizados. Añade uno o importa JSON.",
                        fr: "Aucun hook personnalisé. Ajoutez-en un ou importez un JSON.",
                        ru: "Пользовательских хуков пока нет. Добавьте ниже или импортируйте JSON."
                    ))
                    .font(.callout)
                    .foregroundStyle(.secondary)
                } else {
                    ForEach(Array(userHooks.enumerated()), id: \.offset) { idx, hook in
                        HStack(spacing: 10) {
                            Text(verbatim: hook.event)
                                .font(.caption2.weight(.semibold))
                                .padding(.horizontal, 7)
                                .padding(.vertical, 2.5)
                                .background(Color.accentColor.opacity(0.12), in: Capsule())
                            Text(verbatim: hook.matcher)
                                .font(.callout.monospaced())
                                .foregroundStyle(.secondary)
                            Text(verbatim: hook.command)
                                .font(.callout.monospaced())
                                .lineLimit(1)
                                .truncationMode(.middle)
                            Spacer(minLength: 8)
                            Button(role: .destructive) {
                                var next = userHooks
                                next.remove(at: idx)
                                do {
                                    try MacHooksStore.saveUserHooks(next)
                                    userHooks = next
                                } catch {
                                    settingsError = error.localizedDescription
                                }
                            } label: {
                                Image(systemName: "trash")
                                    .font(.callout)
                            }
                            .buttonStyle(.plain)
                            .foregroundStyle(.secondary)
                        }
                        .padding(.vertical, 2)
                    }
                }
            } header: {
                HStack {
                    Text(macSettingsHookLocalized(
                        zhHans: "已配置的 Hook", zhHant: "已設定的 Hook", en: "Configured Hooks",
                        ja: "設定済み Hook", ko: "구성된 Hook", de: "Konfigurierte Hooks",
                        es: "Hooks configurados", fr: "Hooks configurés", ru: "Настроенные хуки"
                    ))
                    Spacer()
                    Button(macSettingsHookLocalized(
                        zhHans: "导入 JSON…", zhHant: "匯入 JSON…", en: "Import JSON…",
                        ja: "JSON をインポート…", ko: "JSON 가져오기…", de: "JSON importieren…",
                        es: "Importar JSON…", fr: "Importer JSON…", ru: "Импорт JSON…"
                    )) {
                        let panel = NSOpenPanel()
                        panel.allowedContentTypes = [.json]
                        panel.allowsMultipleSelection = false
                        if panel.runModal() == .OK, let url = panel.url {
                            do {
                                let data = try Data(contentsOf: url)
                                userHooks = try MacHooksStore.importUserHooks(from: data)
                            } catch {
                                settingsError = error.localizedDescription
                            }
                        }
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)

                    Button(macSettingsHookLocalized(
                        zhHans: "导出 JSON…", zhHant: "匯出 JSON…", en: "Export JSON…",
                        ja: "JSON をエクスポート…", ko: "JSON 내보내기…", de: "JSON exportieren…",
                        es: "Exportar JSON…", fr: "Exporter JSON…", ru: "Экспорт JSON…"
                    )) {
                        let panel = NSSavePanel()
                        panel.allowedContentTypes = [.json]
                        panel.nameFieldStringValue = "hooks.json"
                        if panel.runModal() == .OK, let url = panel.url {
                            do {
                                let encoder = JSONEncoder()
                                encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                                var data = try encoder.encode(userHooks)
                                data.append(0x0A)
                                try data.write(to: url, options: .atomic)
                            } catch {
                                settingsError = error.localizedDescription
                            }
                        }
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                    .disabled(userHooks.isEmpty)
                }
            }

            Section(macSettingsHookLocalized(
                zhHans: "添加自定义 Hook", zhHant: "新增自訂 Hook", en: "Add Custom Hook",
                ja: "カスタム Hook を追加", ko: "사용자 지정 Hook 추가", de: "Benutzerdefinierten Hook hinzufügen",
                es: "Añadir hook personalizado", fr: "Ajouter un hook personnalisé", ru: "Добавить пользовательский хук"
            )) {
                Picker(macSettingsHookLocalized(
                    zhHans: "触发时机", zhHant: "觸發時機", en: "Event",
                    ja: "イベント", ko: "이벤트", de: "Ereignis",
                    es: "Evento", fr: "Événement", ru: "Событие"
                ), selection: $newHookEvent) {
                    ForEach(MacHooksStore.validEvents, id: \.self) { ev in
                        Text(verbatim: ev).tag(ev)
                    }
                }
                LabeledContent(macSettingsHookLocalized(
                    zhHans: "工具匹配", zhHant: "工具比對", en: "Tool matcher",
                    ja: "ツール一致パターン", ko: "도구 매처", de: "Tool-Muster",
                    es: "Filtro de herramientas", fr: "Filtre d’outils", ru: "Фильтр инструментов"
                )) {
                    TextField("", text: $newHookMatcher, prompt: Text("*  /  bash|write_file"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.body.monospaced())
                        .frame(maxWidth: 320)
                }
                LabeledContent(macSettingsHookLocalized(
                    zhHans: "执行命令", zhHant: "執行命令", en: "Command",
                    ja: "コマンド", ko: "명령어", de: "Befehl",
                    es: "Comando", fr: "Commande", ru: "Команда"
                )) {
                    TextField("", text: $newHookCommand, prompt: Text("echo ok"))
                        .labelsHidden()
                        .textFieldStyle(.roundedBorder)
                        .font(.body.monospaced())
                        .frame(maxWidth: 320)
                }
                Toggle(macSettingsHookLocalized(
                    zhHans: "失败时阻断", zhHant: "失敗時阻斷", en: "Block on failure",
                    ja: "失敗時にブロック", ko: "실패 시 차단", de: "Bei Fehler blockieren",
                    es: "Bloquear si falla", fr: "Bloquer en cas d’échec", ru: "Блокировать при ошибке"
                ), isOn: $newHookFailClosed)
                    .toggleStyle(.macSwitch)
                HStack {
                    Spacer()
                    Button(macSettingsHookLocalized(
                        zhHans: "添加自定义 Hook", zhHant: "新增自訂 Hook", en: "Add Custom Hook",
                        ja: "カスタム Hook を追加", ko: "사용자 지정 Hook 추가", de: "Benutzerdefinierten Hook hinzufügen",
                        es: "Añadir hook personalizado", fr: "Ajouter un hook personnalisé", ru: "Добавить пользовательский хук"
                    )) {
                        let cmd = newHookCommand.trimmingCharacters(in: .whitespacesAndNewlines)
                        guard !cmd.isEmpty else { return }
                        var next = userHooks
                        next.append(MacCommandHook(event: newHookEvent, matcher: newHookMatcher, command: cmd, failClosed: newHookFailClosed))
                        do {
                            try MacHooksStore.saveUserHooks(next)
                            userHooks = next
                            newHookCommand = ""
                            newHookMatcher = "*"
                            newHookFailClosed = false
                        } catch {
                            settingsError = error.localizedDescription
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .disabled(newHookCommand.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                .padding(.top, 4)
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
                .buttonStyle(MacActionButtonStyle())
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
                let needsSettings = MacNotificationAuthorizationPolicy.needsSystemSettings(notificationAuthorizationStatus)
                let openAction: (() -> Void)? = needsSettings ? { openNotificationSystemSettings() } : nil
                MacInlineNotice(
                    title: macSettingsText("mac.notifications.status.disabled", "Notifications disabled"),
                    message: notificationFeedback,
                    kind: .warning,
                    actionTitle: needsSettings ? macSettingsText("mac.notifications.permission.settings", "Open Settings") : nil,
                    action: openAction,
                    dismiss: { self.notificationFeedback = nil }
                )
                .macDisclosureTransition()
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
            .buttonStyle(MacActionButtonStyle())
            Button(macSettingsText("mac.settings.notifications.open_activity", "Open Activity Center")) {
                openWindow(id: "activity-center")
            }
            .buttonStyle(MacActionButtonStyle())
        }
    }

    private var notificationAuthorizationCard: some View {
        let meta = notificationAuthorizationMeta
        return HStack(spacing: 10) {
            iconBadge(meta.symbol, color: meta.tint, size: 28, fontSize: 13, radius: MacDesignTokens.Radius.control)
            VStack(alignment: .leading, spacing: 2) {
                Text(meta.title).font(.system(size: 12.5, weight: .semibold))
                Text(meta.detail).font(.system(size: 11.5)).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            Spacer(minLength: 12)
            if isUpdatingNotificationSettings {
                ProgressView().controlSize(.small)
            } else if MacNotificationAuthorizationPolicy.needsSystemSettings(notificationAuthorizationStatus) {
                Button(macSettingsText("mac.notifications.permission.settings", "Open Settings"), action: openNotificationSystemSettings)
                    .buttonStyle(MacActionButtonStyle())
                    .controlSize(.small)
            }
        }
        .padding(10)
        .background(meta.tint.opacity(0.055), in: RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel))
        .overlay { RoundedRectangle(cornerRadius: MacDesignTokens.Radius.panel).stroke(meta.tint.opacity(0.14), lineWidth: 0.5) }
        .animation(MacDesignTokens.Motion.responsive, value: notificationAuthorizationStatus.rawValue)
    }

    private var notificationAuthorizationMeta: (title: String, detail: String, symbol: String, tint: Color) {
        switch notificationAuthorizationStatus {
        case .authorized, .provisional, .ephemeral:
            return (macSettingsText("mac.notifications.status.enabled", "Notifications enabled"),
                    macSettingsText("mac.settings.notifications.permission_enabled_detail", "Nola can deliver selected events while the app is in the background."),
                    "checkmark.circle.fill", .green)
        case .denied:
            return (macSettingsText("mac.notifications.status.disabled", "Notifications disabled"),
                    macSettingsText("mac.settings.notifications.permission_denied_detail", "macOS is blocking delivery. Change the permission in System Settings to enable it."),
                    "bell.slash.fill", .orange)
        case .notDetermined:
            return (macSettingsText("mac.notifications.status.unconfigured", "Notifications not configured"),
                    macSettingsText("mac.settings.notifications.permission_not_requested_detail", "Turn on notifications below to request permission from macOS."),
                    "bell.badge", MacDesignColor.brand)
        @unknown default:
            return (macSettingsText("mac.notifications.status.unavailable", "Notification status unavailable"),
                    macSettingsText("mac.settings.notifications.permission_unknown_detail", "Nola could not read the current macOS notification permission."),
                    "exclamationmark.triangle.fill", .secondary)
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
        .buttonStyle(MacActionButtonStyle())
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
                    .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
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
            withAnimation(.easeOut(duration: MacDesignTokens.Motion.hover)) {
                isHovered = hovering
            }
        }
        .animation(MacDesignTokens.Motion.responsive, value: isSelected)
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}

/// Do not construct conversation views until the canonical store is reachable:
/// a failed connection is not an empty conversation list.
struct MacApplicationStartupGate<Content: View>: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openWindow) private var openWindow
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
                let incompatible = isIncompatible(failure)
                VStack(alignment: .leading, spacing: 16) {
                    Label(incompatible ? String(localized: "mac.startup.incompatible.title", table: "Startup") : String(localized: "mac.startup.failure.title"),
                          systemImage: incompatible ? "externaldrive.badge.exclamationmark" : "exclamationmark.triangle")
                        .font(.title2)
                    Text(incompatible ? String(localized: "mac.startup.incompatible.message", table: "Startup") : String(localized: "mac.startup.failure.message"))
                        .foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    if incompatible {
                        Text(String(format: String(localized: "mac.startup.incompatible.archive_location", table: "Startup"), recoveryArchiveRoot.path))
                            .font(.caption.monospaced()).foregroundStyle(.secondary).textSelection(.enabled)
                    }
                    DisclosureGroup("mac.startup.failure.details") {
                        ScrollView {
                            VStack(alignment: .leading, spacing: 12) {
                                Text(verbatim: failure.localizedDescription)
                                Text(verbatim: applicationPort.databaseURL.path).font(.caption.monospaced()).foregroundStyle(.secondary)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled).padding(.vertical, 8)
                        }
                        .frame(maxHeight: 160)
                    }
                    .disclosureGroupStyle(MacRowDisclosureStyle())
                    HStack(spacing: 12) {
                        if incompatible {
                            Button { recoveryRequested = true; self.failure = nil; attempt += 1 } label: {
                                Text("mac.startup.incompatible.recover", tableName: "Startup")
                            }
                            .buttonStyle(.nolaProminent).accessibilityIdentifier("mac.startup.recover").keyboardShortcut(.defaultAction)

                            Button { self.failure = nil; attempt += 1 } label: {
                                Text("mac.startup.failure.retry")
                                    .font(.body.weight(.medium))
                                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary)
                                    .padding(.horizontal, 10)
                                    .padding(.vertical, 9)
                            }
                            .buttonStyle(.plain).accessibilityIdentifier("mac.startup.retry")
                        } else {
                            Button { self.failure = nil; attempt += 1 } label: {
                                Text("mac.startup.failure.retry")
                                    .font(.body.weight(.medium)).foregroundStyle(MacDesignColor.onPrimaryAction)
                                    .padding(.horizontal, 18).padding(.vertical, 9)
                                    .background(MacDesignColor.primaryAction, in: RoundedRectangle(cornerRadius: 8))
                            }
                            .buttonStyle(.plain).accessibilityIdentifier("mac.startup.retry").keyboardShortcut(.defaultAction)
                            Spacer(minLength: 0)
                        }
                    }
                }
                .padding(32).frame(maxWidth: 640).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ProgressView().accessibilityLabel("Nola").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .background(MacPageBackground())
        .onAppear {
            NolaMacApplicationDelegate.shared?.registerOpenChatWindow {
                openWindow(id: "chat")
            }
        }
        .task(id: attempt) {
            let port = applicationPort
            let shouldRecover = recoveryRequested
            recoveryRequested = false
            let startupFailure = await Task.detached(priority: .userInitiated) { () -> MacApplicationServiceError? in
                do {
                    if shouldRecover { _ = try port.archiveIncompatibleStoreAndPrepare() } else { try port.prepare() }
                    try MacBuiltInSkillRegistry.synchronizeCatalog(store: port)
                    return nil
                } catch let error as MacApplicationServiceError { return error }
                catch { return .launchFailed(error.localizedDescription) }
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
    @Environment(\.colorScheme) private var colorScheme
    @State private var listing: MacRemoteWorkspaceDirectoryListing?
    @State private var isLoading = false
    @State private var isSwitching = false
    @State private var errorMessage: String?
    @State private var conversations: [MacCanonicalConversationSummary] = []
    @State private var selectedConversationID: String = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "folder.badge.gearshape").font(.system(size: 16, weight: .semibold)).foregroundStyle(MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 2) {
                    Text(String(localized: "Browse Host Workspace Directories")).font(.headline)
                    Text(listing?.path ?? initialWorkspaceRoot ?? String(localized: "Shared Root Directories"))
                        .font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                Button(String(localized: "Close")) { dismiss() }.buttonStyle(MacActionButtonStyle()).controlSize(.small)
            }

            if !conversations.isEmpty {
                Picker(String(localized: "Conversation"), selection: $selectedConversationID) {
                    ForEach(conversations, id: \.id) { conv in
                        Text(conv.title.isEmpty ? conv.id : conv.title).tag(conv.id)
                    }
                }
                .pickerStyle(.menu)
            } else {
                Text(String(localized: "Start a conversation to switch its Host workspace directory. You can still browse shared directories below."))
                    .font(.caption).foregroundStyle(.secondary)
            }

            HStack(spacing: 8) {
                if let listing, listing.path != nil {
                    Button { Task { await loadDirectory(path: listing.parent) } } label: {
                        Label(listing.parent == nil ? String(localized: "Shared Roots") : String(localized: "Up"), systemImage: "arrow.up.left")
                    }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isLoading || isSwitching)
                }
                if let currentPath = listing?.path, !selectedConversationID.isEmpty {
                    Button { Task { await switchWorkspace(to: currentPath) } } label: {
                        Label(String(localized: "Use Current Directory"), systemImage: "checkmark.circle")
                    }
                    .buttonStyle(.nolaProminent).controlSize(.small).disabled(isLoading || isSwitching)
                }
                Spacer()
                if !selectedConversationID.isEmpty {
                    Button(String(localized: "Use Default Workspace")) { Task { await switchWorkspace(to: "default") } }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isLoading || isSwitching)
                }
            }

            if let errorMessage { Text(errorMessage).font(.caption).foregroundStyle(.red) }

            if let recent = listing?.recentWorkspaces, !recent.isEmpty {
                VStack(alignment: .leading, spacing: 5) {
                    Text(String(localized: "Recent Workspaces")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(recent, id: \.self) { recentPath in
                                let label = URL(fileURLWithPath: recentPath).lastPathComponent
                                Button {
                                    Task {
                                        if !selectedConversationID.isEmpty { await switchWorkspace(to: recentPath) }
                                        else { await loadDirectory(path: recentPath) }
                                    }
                                } label: {
                                    Label(label.isEmpty ? recentPath : label, systemImage: "clock.arrow.circlepath")
                                        .font(.caption)
                                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary)
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 4)
                                        .background(MacDesignColor.subtleFill, in: Capsule())
                                        .overlay { Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5) }
                                }
                                .buttonStyle(.plain).help(recentPath).disabled(isLoading || isSwitching)
                            }
                        }
                    }
                }
            }

            Group {
                if isLoading && listing == nil {
                    ProgressView(String(localized: "Loading Host directories…")).frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if let entries = listing?.entries, !entries.isEmpty {
                    List(entries) { entry in
                        HStack(spacing: 10) {
                            Image(systemName: entry.isRoot ? "externaldrive" : "folder")
                                .foregroundStyle(entry.isRoot ? MacDesignColor.brand : .secondary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.name).font(.callout.weight(.medium))
                                Text(entry.path).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                            }
                            Spacer()
                            Button(String(localized: "Open")) { Task { await loadDirectory(path: entry.path) } }
                                .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isLoading || isSwitching)
                            if !selectedConversationID.isEmpty {
                                Button(String(localized: "Select")) { Task { await switchWorkspace(to: entry.path) } }
                                    .buttonStyle(.nolaProminent).controlSize(.small).disabled(isLoading || isSwitching)
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    .listStyle(.inset)
                } else {
                    Text(String(localized: "No subdirectories available in this location."))
                        .font(.callout).foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
            .frame(minHeight: 240, maxHeight: 340)
            .clipShape(RoundedRectangle(cornerRadius: 8))
            .overlay { RoundedRectangle(cornerRadius: 8).stroke(MacDesignColor.borderSubtle, lineWidth: 0.75) }

            if let defaultDir = listing?.defaultWorkspaceDir, !defaultDir.isEmpty {
                HStack(spacing: 6) {
                    Text(String(localized: "Default workspace:")).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    Text(defaultDir).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                    if listing?.isScratchWorkspace == true {
                        Text(String(localized: "Sandbox")).font(.caption2.weight(.semibold)).foregroundStyle(.orange)
                    }
                }
            }
        }
        .padding(18)
        .frame(width: 580)
        .task {
            let loadedConversations = await Task.detached(priority: .userInitiated) {
                ((try? MacApplicationPort.shared.listConversations()) ?? []).sorted { $0.updatedAtMs > $1.updatedAtMs }
            }.value
            conversations = loadedConversations
            if let preferred = initialConversationID, loadedConversations.contains(where: { $0.id == preferred }) {
                selectedConversationID = preferred
            } else if selectedConversationID.isEmpty, let first = loadedConversations.first {
                selectedConversationID = first.id
            }
            await loadDirectory(path: nil)
        }
    }

    private func loadDirectory(path: String?) async {
        isLoading = true; errorMessage = nil
        defer { isLoading = false }
        do {
            listing = try await MacRemoteHostService.shared.fetchRemoteWorkspaceDirectories(path: path, configuration: configuration)
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }

    private func switchWorkspace(to workspaceRoot: String) async {
        guard !selectedConversationID.isEmpty else { return }
        isSwitching = true; errorMessage = nil
        defer { isSwitching = false }
        do {
            let result = try await MacRemoteHostService.shared.updateRemoteConversationWorkspace(
                conversationId: selectedConversationID, workspaceRoot: workspaceRoot, configuration: configuration
            )
            onSwitched(result.workspaceRoot, result.isScratch)
            dismiss()
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }
}

private struct MacMessagingChannelsSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    @State private var channels: [MacMessagingChannelItem] = []
    @State private var selectedChannelId: String?
    @State private var isLoading = false
    @State private var isSaving = false
    @State private var errorMessage: String?
    @State private var noticeMessage: String?

    @State private var draftKind = "telegram"
    @State private var draftId = ""
    @State private var draftName = ""
    @State private var draftSecret = ""
    @State private var draftFeishuAppId = ""
    @State private var draftFeishuDomain = "https://open.feishu.cn"
    @State private var draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"
    @State private var draftOpenDm = false
    @State private var draftAllowedUsers = ""
    @State private var draftEnabled = true
    @State private var pendingPairings: [MacMessagingPairingCode] = []

    @State private var qrLoading = false
    @State private var qrContentUrl = ""
    @State private var qrImage: NSImage?
    @State private var qrStatusText = ""
    @State private var qrConfirmed = false
    @State private var accessLoadTask: Task<Void, Never>?
    @State private var qrPollTask: Task<Void, Never>?
    @State private var showAddWizard = false

    private var isEditingExisting: Bool { selectedChannelId != nil }

    private func accentColor(for kind: String) -> Color {
        switch kind {
        case "telegram": return Color(red: 0.13, green: 0.62, blue: 0.85)
        case "feishu", "lark": return Color(red: 0.20, green: 0.44, blue: 1.0)
        case "weixin", "wechat_official", "we_com": return Color(red: 0.03, green: 0.76, blue: 0.38)
        default: return MacDesignColor.brand
        }
    }

    private func symbolName(for kind: String) -> String {
        switch kind {
        case "telegram": return "paperplane.fill"
        case "feishu", "lark": return "bolt.horizontal.fill"
        case "weixin", "wechat_official", "we_com": return "message.fill"
        default: return "antenna.radiowaves.left.and.right"
        }
    }

    private func transportTag(for kind: String) -> String {
        switch kind {
        case "telegram": return macSettingsText("mac.im.transport.long_poll", "Long-Poll")
        case "feishu", "lark": return macSettingsText("mac.im.transport.websocket", "WebSocket")
        case "weixin": return macSettingsText("mac.im.transport.ilink_qr", "iLink QR")
        default: return macSettingsText("mac.im.transport.webhook", "Webhook")
        }
    }

    private func platformDisplayName(for kind: String) -> String {
        switch kind {
        case "telegram": return macSettingsText("mac.im.platform.telegram", "Telegram")
        case "feishu": return macSettingsText("mac.im.platform.feishu", "Feishu")
        case "lark": return macSettingsText("mac.im.platform.lark", "Lark")
        case "weixin": return macSettingsText("mac.im.platform.weixin", "WeChat iLink")
        default: return kind
        }
    }

    private func setupGuideSteps(for kind: String) -> [String] {
        switch kind {
        case "telegram":
            return [
                macSettingsText(
                    "mac.im.guide.telegram.step1",
                    "Search @BotFather in Telegram, send /newbot, and copy the Bot Token."
                ),
                macSettingsText(
                    "mac.im.guide.telegram.step2",
                    "Paste the Bot Token below and click Save Channel."
                ),
                macSettingsText(
                    "mac.im.guide.telegram.step3",
                    "Send a message to your bot in Telegram, then approve the pairing code below (or enable Open DM)."
                ),
            ]
        case "feishu":
            return [
                macSettingsText(
                    "mac.im.guide.feishu.step1",
                    "Open open.feishu.cn, create a custom app, enable Bot capability, and copy App ID & App Secret."
                ),
                macSettingsText(
                    "mac.im.guide.feishu.step2",
                    "In Events & Callbacks, choose Persistent Connection (WebSocket), subscribe to im.message.receive_v1, and publish a version."
                ),
                macSettingsText(
                    "mac.im.guide.feishu.step3",
                    "Paste App ID & App Secret below, save, then message the bot to approve pairing."
                ),
            ]
        case "lark":
            return [
                macSettingsText(
                    "mac.im.guide.lark.step1",
                    "Open open.larksuite.com, create a custom app, enable Bot capability, and copy App ID & App Secret."
                ),
                macSettingsText(
                    "mac.im.guide.lark.step2",
                    "In Events & Callbacks, choose Persistent Connection (WebSocket), subscribe to im.message.receive_v1, and publish a version."
                ),
                macSettingsText(
                    "mac.im.guide.lark.step3",
                    "Paste App ID & App Secret below, save, then message the bot to approve pairing."
                ),
            ]
        case "weixin":
            return [
                macSettingsText(
                    "mac.im.guide.weixin.step1",
                    "Optionally set a channel name and click Generate QR Code."
                ),
                macSettingsText(
                    "mac.im.guide.weixin.step2",
                    "Scan the QR code with WeChat on your phone and confirm sign-in."
                ),
                macSettingsText(
                    "mac.im.guide.weixin.step3",
                    "Once confirmed, the channel connects automatically; configure Open DM or Allowed Users below as needed."
                ),
            ]
        default:
            return []
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            // Top bar
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(MacDesignColor.brand.opacity(0.14))
                    Image(systemName: "message.badge.waveform.fill")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(MacDesignColor.brand)
                }
                .frame(width: 34, height: 34)

                VStack(alignment: .leading, spacing: 2) {
                    Text(macSettingsText("mac.im.title", "IM Channels"))
                        .font(.headline)
                    Text(macSettingsText("mac.im.subtitle", "Telegram · Feishu / Lark · WeChat iLink (no public IP required)"))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Spacer()
                Button {
                    showAddWizard = true
                } label: {
                    Label(macSettingsText("mac.im.add_channel", "Add Channel"), systemImage: "plus")
                }
                .buttonStyle(.nolaProminent)

                Button {
                    Task { await loadChannels() }
                } label: {
                    Image(systemName: "arrow.clockwise")
                }
                .buttonStyle(MacActionButtonStyle())
                .disabled(isLoading)
                .help(macSettingsText("mac.im.refresh", "Refresh"))

                Button(macSettingsText("mac.im.done", "Done")) { dismiss() }
                    .buttonStyle(MacActionButtonStyle())
                    .keyboardShortcut(.cancelAction)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 14)

            Divider()

            // Master-Detail body
            HStack(spacing: 0) {
                // Left Sidebar
                VStack(alignment: .leading, spacing: 10) {
                    HStack {
                        Text(macSettingsText("mac.im.channels_header", "CHANNELS"))
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button {
                            showAddWizard = true
                        } label: {
                            Label(macSettingsText("mac.im.new", "New"), systemImage: "plus")
                                .font(.caption.weight(.medium))
                                .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary)
                        }
                        .buttonStyle(.plain)
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(MacDesignColor.subtleFill, in: Capsule())
                    }
                    .padding(.horizontal, 12)
                    .padding(.top, 12)

                    ScrollView {
                        LazyVStack(spacing: 6) {
                            if channels.isEmpty && !isLoading {
                                VStack(spacing: 10) {
                                    Image(systemName: "tray")
                                        .font(.title3)
                                        .foregroundStyle(.tertiary)
                                    Text(macSettingsText("mac.im.empty", "No channels yet"))
                                        .font(.caption)
                                        .foregroundStyle(.secondary)
                                    Button {
                                        showAddWizard = true
                                    } label: {
                                        Label(macSettingsText("mac.im.add_channel", "Add Channel"), systemImage: "plus")
                                            .font(.caption.weight(.semibold))
                                    }
                                    .buttonStyle(.nolaProminent)
                                    .controlSize(.small)
                                }
                                .frame(maxWidth: .infinity)
                                .padding(.vertical, 28)
                            } else {
                                ForEach(channels) { ch in
                                    let selected = selectedChannelId == ch.id
                                    Button {
                                        selectChannel(ch)
                                    } label: {
                                        HStack(spacing: 10) {
                                            ZStack {
                                                RoundedRectangle(cornerRadius: 8, style: .continuous)
                                                    .fill(accentColor(for: ch.kind).opacity(0.16))
                                                Image(systemName: symbolName(for: ch.kind))
                                                    .font(.system(size: 13, weight: .semibold))
                                                    .foregroundStyle(accentColor(for: ch.kind))
                                            }
                                            .frame(width: 28, height: 28)

                                            VStack(alignment: .leading, spacing: 2) {
                                                HStack(spacing: 5) {
                                                    Text(ch.displayName)
                                                        .font(.callout.weight(.medium))
                                                        .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary)
                                                        .lineLimit(1)
                                                    Circle()
                                                        .fill(ch.enabled ? Color.green : Color.secondary.opacity(0.45))
                                                        .frame(width: 6, height: 6)
                                                }
                                                Text("\(platformDisplayName(for: ch.kind)) · \(transportTag(for: ch.kind))")
                                                    .font(.caption2)
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(1)
                                            }
                                            Spacer(minLength: 0)
                                        }
                                        .padding(.horizontal, 10)
                                        .padding(.vertical, 8)
                                        .background(
                                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                                .fill(selected ? MacDesignColor.subtleFill : Color.clear)
                                        )
                                        .overlay(
                                            RoundedRectangle(cornerRadius: 10, style: .continuous)
                                                .stroke(selected ? MacDesignColor.brand.opacity(0.45) : Color.clear, lineWidth: 1)
                                        )
                                    }
                                    .buttonStyle(.plain)
                                }
                            }
                        }
                        .padding(.horizontal, 10)
                        .padding(.bottom, 12)
                    }
                }
                .frame(width: 224)

                Divider()

                // Right Detail / Editor
                VStack(spacing: 0) {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 16) {
                            if let errorMessage {
                                HStack(spacing: 8) {
                                    Image(systemName: "exclamationmark.triangle.fill").foregroundStyle(.red)
                                    Text(errorMessage).font(.caption).foregroundStyle(.red)
                                    Spacer()
                                }
                                .padding(10)
                                .background(Color.red.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            }
                            if let noticeMessage {
                                HStack(spacing: 8) {
                                    Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                                    Text(noticeMessage).font(.caption).foregroundStyle(.green)
                                    Spacer()
                                }
                                .padding(10)
                                .background(Color.green.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                            }

                            // Platform selector cards (for new channels)
                            if !isEditingExisting {
                                VStack(alignment: .leading, spacing: 8) {
                                    Text(macSettingsText("mac.im.choose_platform", "Choose Platform"))
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    HStack(spacing: 8) {
                                        ForEach(["telegram", "feishu", "lark", "weixin"], id: \.self) { kind in
                                            let active = draftKind == kind
                                            Button {
                                                draftKind = kind
                                                if kind == "lark" { draftFeishuDomain = "https://open.larksuite.com" }
                                                else if kind == "feishu" { draftFeishuDomain = "https://open.feishu.cn" }
                                            } label: {
                                                VStack(alignment: .leading, spacing: 6) {
                                                    HStack {
                                                        Image(systemName: symbolName(for: kind))
                                                            .font(.system(size: 13, weight: .semibold))
                                                            .foregroundStyle(accentColor(for: kind))
                                                        Spacer()
                                                        Text(transportTag(for: kind))
                                                            .font(.system(size: 10, weight: .medium))
                                                            .foregroundStyle(.secondary)
                                                    }
                                                    Text(platformDisplayName(for: kind))
                                                        .font(.caption.weight(.semibold))
                                                        .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary)
                                                }
                                                .padding(10)
                                                .frame(maxWidth: .infinity, alignment: .leading)
                                                .background(
                                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                                        .fill(active ? accentColor(for: kind).opacity(0.12) : MacDesignColor.subtleFill)
                                                )
                                                .overlay(
                                                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                                                        .stroke(active ? accentColor(for: kind) : Color.primary.opacity(0.08), lineWidth: active ? 1.5 : 1)
                                                )
                                            }
                                            .buttonStyle(.plain)
                                        }
                                    }
                                }
                            }

                            // 3-Step Guided Setup Card
                            let guideSteps = setupGuideSteps(for: draftKind)
                            if !guideSteps.isEmpty {
                                let stepAccent = accentColor(for: draftKind)
                                VStack(alignment: .leading, spacing: 10) {
                                    HStack(spacing: 6) {
                                        Image(systemName: "list.number")
                                            .font(.caption.weight(.semibold))
                                            .foregroundStyle(stepAccent)
                                        Text(
                                            String(
                                                format: macSettingsText("mac.im.guide.title", "Quick Setup · %@"),
                                                platformDisplayName(for: draftKind)
                                            )
                                        )
                                        .font(.subheadline.weight(.semibold))
                                        .foregroundStyle(colorScheme == .dark ? Color.white : Color.primary)
                                        Spacer()
                                    }

                                    VStack(alignment: .leading, spacing: 8) {
                                        ForEach(Array(guideSteps.enumerated()), id: \.offset) { index, step in
                                            HStack(alignment: .top, spacing: 10) {
                                                Text("\(index + 1)")
                                                    .font(.system(size: 11, weight: .bold, design: .rounded))
                                                    .foregroundStyle(Color.white)
                                                    .frame(width: 20, height: 20)
                                                    .background(stepAccent, in: Circle())
                                                Text(step)
                                                    .font(.caption)
                                                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.88) : Color.primary.opacity(0.88))
                                                    .fixedSize(horizontal: false, vertical: true)
                                                    .frame(maxWidth: .infinity, alignment: .leading)
                                            }
                                        }
                                    }
                                }
                                .padding(14)
                                .background(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .fill(stepAccent.opacity(colorScheme == .dark ? 0.12 : 0.06))
                                )
                                .overlay(
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .strokeBorder(stepAccent.opacity(colorScheme == .dark ? 0.34 : 0.22), lineWidth: 1)
                                )
                            }

                            // Card 1: Connection & Credentials
                            VStack(alignment: .leading, spacing: 10) {
                                HStack {
                                    Label(macSettingsText("mac.im.connection.title", "Connection & Credentials"), systemImage: "key.fill")
                                        .font(.subheadline.weight(.semibold))
                                    Spacer()
                                    Toggle(macSettingsText("mac.im.enabled", "Enabled"), isOn: $draftEnabled)
                                        .toggleStyle(.switch)
                                        .controlSize(.small)
                                }
                                HStack(spacing: 10) {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(macSettingsText("mac.im.channel_id", "Channel ID")).font(.caption2).foregroundStyle(.secondary)
                                        TextField(macSettingsText("mac.im.channel_id.placeholder", "e.g. my_tg"), text: $draftId)
                                            .textFieldStyle(.roundedBorder)
                                            .disabled(isEditingExisting)
                                    }
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(macSettingsText("mac.im.display_name", "Display Name")).font(.caption2).foregroundStyle(.secondary)
                                        TextField(platformDisplayName(for: draftKind), text: $draftName)
                                            .textFieldStyle(.roundedBorder)
                                    }
                                }

                                if draftKind == "telegram" {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(macSettingsText("mac.im.bot_token.label", "Bot Token (@BotFather · stored in Vault)")).font(.caption2).foregroundStyle(.secondary)
                                        SecureField(
                                            isEditingExisting
                                                ? macSettingsText("mac.im.bot_token.keep_placeholder", "Leave blank to keep saved token")
                                                : "123456:ABC-DEF...",
                                            text: $draftSecret
                                        )
                                        .textFieldStyle(.roundedBorder)
                                    }
                                } else if draftKind == "feishu" || draftKind == "lark" {
                                    HStack(spacing: 10) {
                                        VStack(alignment: .leading, spacing: 4) {
                                            Text(macSettingsText("mac.im.app_id", "App ID")).font(.caption2).foregroundStyle(.secondary)
                                            TextField("cli_...", text: $draftFeishuAppId)
                                                .textFieldStyle(.roundedBorder)
                                        }
                                        VStack(alignment: .leading, spacing: 4) {
                                            Text(macSettingsText("mac.im.app_secret.label", "App Secret (Vault)")).font(.caption2).foregroundStyle(.secondary)
                                            SecureField(
                                                isEditingExisting
                                                    ? macSettingsText("mac.im.app_secret.keep_placeholder", "Leave blank to keep")
                                                    : macSettingsText("mac.im.app_secret.placeholder", "Secret"),
                                                text: $draftSecret
                                            )
                                            .textFieldStyle(.roundedBorder)
                                        }
                                    }
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(macSettingsText("mac.im.api_domain", "API Domain")).font(.caption2).foregroundStyle(.secondary)
                                        TextField("https://open.feishu.cn", text: $draftFeishuDomain)
                                            .textFieldStyle(.roundedBorder)
                                    }
                                } else if draftKind == "weixin" {
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(macSettingsText("mac.im.ilink_base_url", "iLink Base URL")).font(.caption2).foregroundStyle(.secondary)
                                        TextField("https://ilinkai.weixin.qq.com", text: $draftWeixinBaseUrl)
                                            .textFieldStyle(.roundedBorder)
                                    }
                                }
                            }
                            .padding(14)
                            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))

                            // Card 2: WeChat iLink QR Login
                            if draftKind == "weixin" {
                                VStack(alignment: .leading, spacing: 12) {
                                    HStack {
                                        Label(macSettingsText("mac.im.weixin.qr.title", "WeChat Official iLink QR Login"), systemImage: "qrcode")
                                            .font(.subheadline.weight(.semibold))
                                        Spacer()
                                        Button {
                                            startWeixinQr()
                                        } label: {
                                            HStack(spacing: 6) {
                                                if qrLoading { ProgressView().controlSize(.small) }
                                                Text(
                                                    qrLoading
                                                        ? macSettingsText("mac.im.weixin.qr.waiting", "Waiting for scan…")
                                                        : macSettingsText("mac.im.weixin.qr.generate", "Generate QR Code")
                                                )
                                            }
                                        }
                                        .buttonStyle(.nolaProminent)
                                        .disabled(qrLoading)
                                    }

                                    if let qrImage {
                                        HStack(alignment: .center, spacing: 16) {
                                            Image(nsImage: qrImage)
                                                .interpolation(.none)
                                                .resizable()
                                                .frame(width: 156, height: 156)
                                                .padding(8)
                                                .background(Color.white, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                                                .shadow(color: Color.black.opacity(0.08), radius: 6, y: 2)

                                            VStack(alignment: .leading, spacing: 8) {
                                                Text(qrStatusText.isEmpty ? macSettingsText("mac.im.weixin.qr.prompt", "Scan with WeChat on your phone to bind.") : qrStatusText)
                                                    .font(.callout.weight(.medium))
                                                    .foregroundStyle(qrConfirmed ? .green : .primary)
                                                Text(qrContentUrl)
                                                    .font(.system(.caption2, design: .monospaced))
                                                    .foregroundStyle(.secondary)
                                                    .lineLimit(3)
                                                    .textSelection(.enabled)
                                                Button {
                                                    NSPasteboard.general.clearContents()
                                                    NSPasteboard.general.setString(qrContentUrl, forType: .string)
                                                    noticeMessage = macSettingsText("mac.im.weixin.qr.copied", "QR link copied")
                                                } label: {
                                                    Label(macSettingsText("mac.im.weixin.qr.copy_link", "Copy Scan Link"), systemImage: "doc.on.doc")
                                                }
                                                .buttonStyle(MacActionButtonStyle())
                                                .controlSize(.small)
                                            }
                                        }
                                    }
                                }
                                .padding(14)
                                .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                            }

                            // Card 3: Access Control & Pairing
                            VStack(alignment: .leading, spacing: 10) {
                                Label(macSettingsText("mac.im.access.title", "DM Access Control & Pairing"), systemImage: "lock.shield.fill")
                                    .font(.subheadline.weight(.semibold))
                                Toggle(macSettingsText("mac.im.access.open_dm", "Allow all DMs (off = deny-by-default with pairing code)"), isOn: $draftOpenDm)
                                    .toggleStyle(.switch)
                                    .controlSize(.small)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(macSettingsText("mac.im.access.allowed_users", "Allowed Sender IDs (comma-separated)")).font(.caption2).foregroundStyle(.secondary)
                                    TextField("user_1, user_2", text: $draftAllowedUsers)
                                        .textFieldStyle(.roundedBorder)
                                }

                                if !pendingPairings.isEmpty {
                                    Divider()
                                    Text(macSettingsText("mac.im.access.pending_pairings", "Pending Pairing Requests"))
                                        .font(.caption.weight(.semibold))
                                        .foregroundStyle(.secondary)
                                    ForEach(pendingPairings) { p in
                                        HStack {
                                            Text(p.code)
                                                .font(.system(.caption, design: .monospaced).weight(.bold))
                                                .padding(.horizontal, 8)
                                                .padding(.vertical, 3)
                                                .background(MacDesignColor.brand.opacity(0.14), in: RoundedRectangle(cornerRadius: 6, style: .continuous))
                                            Text(p.senderId)
                                                .font(.caption)
                                                .foregroundStyle(.secondary)
                                                .lineLimit(1)
                                            Spacer()
                                            if let cid = selectedChannelId {
                                                Button(macSettingsText("mac.im.access.approve", "Approve")) {
                                                    Task { await approvePairing(channelId: cid, code: p.code) }
                                                }
                                                .buttonStyle(.nolaProminent)
                                                .controlSize(.small)
                                            }
                                        }
                                    }
                                }
                            }
                            .padding(14)
                            .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                        }
                        .padding(18)
                    }

                    Divider()

                    // Bottom action bar
                    HStack {
                        if let cid = selectedChannelId {
                            Button(role: .destructive) {
                                Task { await deleteChannel(cid) }
                            } label: {
                                Label(macSettingsText("mac.im.delete_channel", "Delete Channel"), systemImage: "trash")
                            }
                            .buttonStyle(MacActionButtonStyle())
                        }
                        Spacer()
                        Button(
                            isSaving
                                ? macSettingsText("mac.im.saving", "Saving…")
                                : macSettingsText("mac.im.save_channel", "Save Channel")
                        ) {
                            Task { await saveChannel() }
                        }
                        .buttonStyle(.nolaProminent)
                        .disabled(isSaving)
                    }
                    .padding(.horizontal, 18)
                    .padding(.vertical, 12)
                }
            }
        }
        .frame(width: 760, height: 620)
        .task { await loadChannels() }
        .sheet(isPresented: $showAddWizard) {
            MacMessagingChannelWizardSheet { createdChannelId in
                selectedChannelId = createdChannelId
                Task { await loadChannels() }
            }
        }
        .onDisappear {
            accessLoadTask?.cancel()
            accessLoadTask = nil
            qrPollTask?.cancel()
            qrPollTask = nil
        }
    }

    private func beginNewChannel(kind: String) {
        accessLoadTask?.cancel()
        accessLoadTask = nil
        qrPollTask?.cancel()
        qrPollTask = nil
        qrLoading = false
        selectedChannelId = nil
        draftKind = kind
        draftId = ""
        draftName = ""
        draftSecret = ""
        draftFeishuAppId = ""
        draftFeishuDomain = kind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn"
        draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"
        draftOpenDm = false
        draftAllowedUsers = ""
        draftEnabled = true
        pendingPairings = []
        qrImage = nil
        qrContentUrl = ""
        qrStatusText = ""
        qrConfirmed = false
        errorMessage = nil
        noticeMessage = nil
    }

    private func selectChannel(_ ch: MacMessagingChannelItem) {
        accessLoadTask?.cancel()
        accessLoadTask = nil
        qrPollTask?.cancel()
        qrPollTask = nil
        qrLoading = false
        selectedChannelId = ch.id
        draftKind = ch.kind
        draftId = ch.id
        draftName = ch.displayName
        draftSecret = ""
        draftEnabled = ch.enabled
        qrImage = nil
        qrContentUrl = ""
        qrStatusText = ""
        qrConfirmed = false
        errorMessage = nil
        noticeMessage = nil
        let channelId = ch.id
        accessLoadTask = Task { await loadAccess(for: channelId) }
    }

    private func loadChannels() async {
        isLoading = true; errorMessage = nil
        defer { isLoading = false }
        do {
            let loaded = try await MacRemoteHostService.shared.fetchMessagingChannels()
            channels = loaded
            if let current = selectedChannelId, let match = loaded.first(where: { $0.id == current }) {
                selectChannel(match)
            } else if selectedChannelId == nil, let first = loaded.first {
                selectChannel(first)
            }
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func loadAccess(for channelId: String) async {
        do {
            let access = try await MacRemoteHostService.shared.fetchMessagingChannelAccess(id: channelId)
            guard selectedChannelId == channelId && !Task.isCancelled else { return }
            draftOpenDm = access.openDm
            draftAllowedUsers = access.allowedUsers.joined(separator: ", ")
            draftFeishuAppId = access.feishuAppId ?? ""
            draftFeishuDomain = access.feishuDomain ?? (draftKind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn")
            draftWeixinBaseUrl = access.weixinBaseUrl ?? "https://ilinkai.weixin.qq.com"
            pendingPairings = access.pendingPairings
        } catch is CancellationError {
            return
        } catch {
            guard selectedChannelId == channelId && !Task.isCancelled else { return }
            draftOpenDm = false
            draftAllowedUsers = ""
            pendingPairings = []
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func approvePairing(channelId: String, code: String) async {
        errorMessage = nil
        do {
            try await MacRemoteHostService.shared.approveMessagingPairing(channelId: channelId, codeOrSender: code)
            noticeMessage = String(format: macSettingsText("mac.im.notice.approved", "Approved %@"), code)
            await loadAccess(for: channelId)
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func deleteChannel(_ id: String) async {
        errorMessage = nil
        do {
            try await MacRemoteHostService.shared.deleteMessagingChannel(id: id)
            beginNewChannel(kind: "telegram")
            await loadChannels()
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func saveChannel() async {
        let resolvedId = draftId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "ch_\(draftKind)_\(UUID().uuidString.prefix(8).lowercased())"
            : draftId.trimmingCharacters(in: .whitespacesAndNewlines)
        isSaving = true; errorMessage = nil; noticeMessage = nil
        defer { isSaving = false }
        let allowed = draftAllowedUsers
            .split(whereSeparator: { $0 == "," || $0.isWhitespace })
            .map(String.init)
            .filter { !$0.isEmpty }
        do {
            try await MacRemoteHostService.shared.saveMessagingChannel(
                id: resolvedId,
                kind: draftKind,
                displayName: draftName.trimmingCharacters(in: .whitespacesAndNewlines),
                secret: draftSecret,
                feishuAppId: (draftKind == "feishu" || draftKind == "lark") ? draftFeishuAppId : nil,
                feishuDomain: (draftKind == "feishu" || draftKind == "lark") ? draftFeishuDomain : nil,
                weixinBaseUrl: draftKind == "weixin" ? draftWeixinBaseUrl : nil,
                openDm: draftOpenDm,
                allowedUsers: allowed,
                enabled: draftEnabled
            )
            selectedChannelId = resolvedId
            draftId = resolvedId
            draftSecret = ""
            noticeMessage = String(format: macSettingsText("mac.im.notice.saved", "Saved %@"), resolvedId)
            await loadChannels()
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func startWeixinQr() {
        qrPollTask?.cancel()
        let resolvedId = draftId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "ch_weixin_\(UUID().uuidString.prefix(8).lowercased())"
            : draftId.trimmingCharacters(in: .whitespacesAndNewlines)
        draftId = resolvedId
        let targetChannelId = resolvedId
        let targetSelectedChannelId = selectedChannelId
        let initialBaseUrl = draftWeixinBaseUrl
        qrLoading = true; errorMessage = nil; qrStatusText = ""; qrConfirmed = false

        qrPollTask = Task {
            let isStillTarget: () -> Bool = {
                !Task.isCancelled
                    && draftKind == "weixin"
                    && draftId == targetChannelId
                    && (selectedChannelId == targetSelectedChannelId || selectedChannelId == targetChannelId)
            }
            defer {
                if isStillTarget() {
                    qrLoading = false
                    qrPollTask = nil
                }
            }
            do {
                try Task.checkCancellation()
                let qr = try await MacRemoteHostService.shared.startWeixinQrLogin(channelId: targetChannelId, baseUrl: initialBaseUrl)
                guard isStillTarget() else { return }
                qrContentUrl = qr.qrcodeImgContent
                qrImage = makeQrImage(from: qr.qrcodeImgContent)
                qrStatusText = macSettingsText("mac.im.weixin.qr.scanning", "Scan with WeChat on your phone…")
                var pollBase = qr.baseUrl.isEmpty ? initialBaseUrl : qr.baseUrl
                for _ in 0..<12 {
                    guard !Task.isCancelled else { return }
                    let st = try await MacRemoteHostService.shared.pollWeixinQrStatus(channelId: targetChannelId, qrcode: qr.qrcode, baseUrl: pollBase)
                    guard isStillTarget() else { return }
                    if st.status == "scaned_but_redirect", let host = st.redirectHost, !host.isEmpty {
                        pollBase = host.hasPrefix("http") ? host : "https://\(host)"
                        continue
                    }
                    if st.confirmed || st.status == "confirmed" {
                        qrConfirmed = true
                        qrStatusText = macSettingsText("mac.im.weixin.qr.bound", "WeChat bound! Token saved to Vault.")
                        if isStillTarget() {
                            await saveChannel()
                        }
                        return
                    }
                    if st.status == "expired" {
                        qrStatusText = macSettingsText("mac.im.weixin.qr.expired", "QR code expired. Generate a new one.")
                        return
                    }
                }
                if isStillTarget() {
                    qrStatusText = macSettingsText("mac.im.weixin.qr.timeout", "QR code timed out.")
                }
            } catch is CancellationError {
                return
            } catch {
                if isStillTarget() {
                    errorMessage = macRemoteHostUserFacingError(error)
                }
            }
        }
    }

    private func makeQrImage(from text: String) -> NSImage? {
        guard let data = text.data(using: .utf8),
              let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(data, forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 6, y: 6))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: rep.size)
        img.addRepresentation(rep)
        return img
    }
}

private struct MacMessagingChannelWizardSheet: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.colorScheme) private var colorScheme

    let onChannelAdded: (String) -> Void

    @State private var currentStep = 1
    @State private var selectedKind = "telegram"
    @State private var checkedPrepSteps: Set<Int> = []

    @State private var draftName = ""
    @State private var draftId = ""
    @State private var draftSecret = ""
    @State private var draftFeishuAppId = ""
    @State private var draftFeishuDomain = "https://open.feishu.cn"
    @State private var draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"

    @State private var isConnecting = false
    @State private var errorMessage: String?

    @State private var qrLoading = false
    @State private var qrContentUrl = ""
    @State private var qrImage: NSImage?
    @State private var qrStatusText = ""
    @State private var qrConfirmed = false
    @State private var qrRemainingSeconds = 0
    @State private var qrCopiedNotice = false
    @State private var qrPollTask: Task<Void, Never>?
    @State private var qrCountdownTask: Task<Void, Never>?

    @State private var connectedChannelId = ""
    @State private var connectedChannelName = ""

    private var indigoAccent: Color {
        colorScheme == .dark
            ? Color(red: 0.486, green: 0.608, blue: 1.0)
            : Color(red: 0.310, green: 0.420, blue: 0.929)
    }

    private var primaryText: Color {
        colorScheme == .dark ? Color.white : Color.primary
    }

    private var secondaryText: Color {
        colorScheme == .dark ? Color.white.opacity(0.66) : Color.secondary
    }

    private var cardSurface: Color {
        colorScheme == .dark ? Color.white.opacity(0.05) : Color.black.opacity(0.025)
    }

    private var cardBorder: Color {
        colorScheme == .dark ? Color.white.opacity(0.11) : Color.black.opacity(0.09)
    }

    private struct PlatformOption: Identifiable {
        let id: String
        let icon: String
        let accent: Color
        let name: String
        let transport: String
        let eta: String
        let summary: String
    }

    private var platforms: [PlatformOption] {
        [
            PlatformOption(
                id: "telegram",
                icon: "paperplane.fill",
                accent: Color(red: 0.13, green: 0.62, blue: 0.85),
                name: macSettingsText("mac.im.platform.telegram", "Telegram"),
                transport: macSettingsText("mac.im.transport.long_poll", "Long-Poll"),
                eta: macSettingsText("mac.im.wizard.eta.1min", "~1 min"),
                summary: macSettingsText("mac.im.wizard.desc.telegram", "Create a bot via @BotFather and connect with a Bot Token.")
            ),
            PlatformOption(
                id: "feishu",
                icon: "bolt.horizontal.fill",
                accent: Color(red: 0.20, green: 0.44, blue: 1.0),
                name: macSettingsText("mac.im.platform.feishu", "Feishu"),
                transport: macSettingsText("mac.im.transport.websocket", "WebSocket"),
                eta: macSettingsText("mac.im.wizard.eta.2min", "~2 min"),
                summary: macSettingsText("mac.im.wizard.desc.feishu", "Connect a Feishu app via persistent WebSocket — no webhook needed.")
            ),
            PlatformOption(
                id: "lark",
                icon: "bolt.horizontal.fill",
                accent: Color(red: 0.20, green: 0.44, blue: 1.0),
                name: macSettingsText("mac.im.platform.lark", "Lark"),
                transport: macSettingsText("mac.im.transport.websocket", "WebSocket"),
                eta: macSettingsText("mac.im.wizard.eta.2min", "~2 min"),
                summary: macSettingsText("mac.im.wizard.desc.lark", "Connect an international Lark app via persistent WebSocket.")
            ),
            PlatformOption(
                id: "weixin",
                icon: "message.fill",
                accent: Color(red: 0.03, green: 0.76, blue: 0.38),
                name: macSettingsText("mac.im.platform.weixin", "WeChat iLink"),
                transport: macSettingsText("mac.im.transport.ilink_qr", "iLink QR"),
                eta: macSettingsText("mac.im.wizard.eta.1min", "~1 min"),
                summary: macSettingsText("mac.im.wizard.desc.weixin", "Scan a QR code with WeChat on your phone for instant binding.")
            ),
        ]
    }

    private var selectedPlatform: PlatformOption {
        platforms.first(where: { $0.id == selectedKind }) ?? platforms[0]
    }

    private var stepTitles: [(Int, String)] {
        [
            (1, macSettingsText("mac.im.wizard.step1", "Choose Platform")),
            (2, macSettingsText("mac.im.wizard.step2", "Prepare Credentials")),
            (3, macSettingsText("mac.im.wizard.step3", "Connect & Test")),
            (4, macSettingsText("mac.im.wizard.step4", "Finish Pairing")),
        ]
    }

    private var consoleURL: URL? {
        switch selectedKind {
        case "telegram": return URL(string: "https://t.me/BotFather")
        case "feishu": return URL(string: "https://open.feishu.cn/app")
        case "lark": return URL(string: "https://open.larksuite.com/app")
        default: return nil
        }
    }

    private var consoleButtonTitle: String {
        if selectedKind == "telegram" {
            return macSettingsText("mac.im.wizard.open_botfather", "Open @BotFather")
        }
        return macSettingsText("mac.im.wizard.open_console", "Open Official Console")
    }

    private var prepSteps: [String] {
        switch selectedKind {
        case "telegram":
            return [
                macSettingsText("mac.im.wizard.prep.telegram.1", "Open @BotFather in Telegram and send the /newbot command."),
                macSettingsText("mac.im.wizard.prep.telegram.2", "Set your bot's display name and a username ending in \"bot\"."),
                macSettingsText("mac.im.wizard.prep.telegram.3", "Copy the generated Bot Token (format: 123456789:ABCdef...)."),
            ]
        case "feishu":
            return [
                macSettingsText("mac.im.wizard.prep.feishu.1", "Create a custom app in Feishu Open Platform and enable the Bot capability."),
                macSettingsText("mac.im.wizard.prep.feishu.2", "Copy the App ID (cli_...) and App Secret from Credentials & Basic Info."),
                macSettingsText("mac.im.wizard.prep.feishu.3", "In Events & Callbacks, select Persistent Connection (WebSocket) and subscribe to im.message.receive_v1."),
                macSettingsText("mac.im.wizard.prep.feishu.4", "Create and publish an app version so bot permissions and events take effect."),
            ]
        case "lark":
            return [
                macSettingsText("mac.im.wizard.prep.lark.1", "Create a custom app in Lark Open Platform and enable the Bot capability."),
                macSettingsText("mac.im.wizard.prep.lark.2", "Copy the App ID (cli_...) and App Secret from Credentials & Basic Info."),
                macSettingsText("mac.im.wizard.prep.lark.3", "In Events & Callbacks, select Persistent Connection (WebSocket) and subscribe to im.message.receive_v1."),
                macSettingsText("mac.im.wizard.prep.lark.4", "Create and publish an app version so bot permissions and events take effect."),
            ]
        case "weixin":
            return [
                macSettingsText("mac.im.wizard.prep.weixin.1", "Keep WeChat signed in on your phone and ready to scan a QR code."),
                macSettingsText("mac.im.wizard.prep.weixin.2", "On the next step, generate the iLink QR code and confirm login on your phone."),
            ]
        default:
            return []
        }
    }

    private var isTelegramTokenValid: Bool {
        let trimmed = draftSecret.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = trimmed.split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        return parts.count == 2 && !parts[0].isEmpty && !parts[1].isEmpty
    }

    private var isFeishuAppIdValid: Bool {
        let trimmed = draftFeishuAppId.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.hasPrefix("cli_") && trimmed.count > 4
    }

    private var isFeishuSecretValid: Bool {
        !draftSecret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    private var canSubmitCredentials: Bool {
        switch selectedKind {
        case "telegram":
            return isTelegramTokenValid && !isConnecting
        case "feishu", "lark":
            return isFeishuAppIdValid && isFeishuSecretValid && !isConnecting
        default:
            return false
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            wizardHeader
            Divider()
            wizardProgressBar
            Divider()

            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if let errorMessage {
                        HStack(spacing: 8) {
                            Image(systemName: "exclamationmark.triangle.fill")
                                .foregroundStyle(.red)
                            Text(errorMessage)
                                .font(.caption)
                                .foregroundStyle(.red)
                                .fixedSize(horizontal: false, vertical: true)
                            Spacer()
                        }
                        .padding(12)
                        .background(Color.red.opacity(0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }

                    switch currentStep {
                    case 1:
                        step1PlatformGrid
                    case 2:
                        step2PrepChecklist
                    case 3:
                        step3ConnectView
                    default:
                        step4SuccessView
                    }
                }
                .padding(.horizontal, 26)
                .padding(.vertical, 22)
            }

            Divider()
            wizardFooter
        }
        .frame(width: 780, height: 600)
        .onDisappear {
            cancelWeixinTasks()
        }
    }

    private var wizardHeader: some View {
        HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 10, style: .continuous)
                    .fill(indigoAccent.opacity(0.15))
                Image(systemName: "sparkles")
                    .font(.system(size: 15, weight: .semibold))
                    .foregroundStyle(indigoAccent)
            }
            .frame(width: 34, height: 34)

            VStack(alignment: .leading, spacing: 2) {
                Text(macSettingsText("mac.im.wizard.title", "Add IM Channel"))
                    .font(.headline)
                    .foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.subtitle", "Guided 4-step setup · no public IP or server required"))
                    .font(.caption)
                    .foregroundStyle(secondaryText)
            }

            Spacer()

            Button {
                cancelWeixinTasks()
                dismiss()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(secondaryText)
                    .frame(width: 26, height: 26)
                    .background(MacDesignColor.subtleFill, in: Circle())
            }
            .buttonStyle(.plain)
            .keyboardShortcut(.cancelAction)
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 14)
    }

    private var wizardProgressBar: some View {
        HStack(spacing: 0) {
            ForEach(Array(stepTitles.enumerated()), id: \.offset) { idx, item in
                let stepNum = item.0
                let title = item.1
                let isCompleted = stepNum < currentStep || (currentStep == 4 && stepNum == 4)
                let isActive = stepNum == currentStep
                let canJumpBack = stepNum < currentStep && currentStep < 4

                Button {
                    if canJumpBack {
                        cancelWeixinTasks()
                        errorMessage = nil
                        withAnimation(.easeInOut(duration: 0.18)) {
                            currentStep = stepNum
                        }
                    }
                } label: {
                    HStack(spacing: 8) {
                        ZStack {
                            Circle()
                                .fill(isCompleted || isActive ? indigoAccent : Color.clear)
                                .overlay(
                                    Circle()
                                        .stroke(isCompleted || isActive ? indigoAccent : cardBorder, lineWidth: 1.5)
                                )
                            if isCompleted && !isActive {
                                Image(systemName: "checkmark")
                                    .font(.system(size: 10, weight: .bold))
                                    .foregroundStyle(Color.white)
                            } else {
                                Text("\(stepNum)")
                                    .font(.system(size: 11, weight: .bold, design: .rounded))
                                    .foregroundStyle(isActive || isCompleted ? Color.white : secondaryText)
                            }
                        }
                        .frame(width: 22, height: 22)

                        Text(title)
                            .font(.caption.weight(isActive ? .semibold : .medium))
                            .foregroundStyle(isActive ? primaryText : (isCompleted ? indigoAccent : secondaryText))
                            .lineLimit(1)
                    }
                    .padding(.horizontal, 10)
                    .padding(.vertical, 6)
                    .background(
                        Capsule()
                            .fill(isActive ? indigoAccent.opacity(colorScheme == .dark ? 0.18 : 0.10) : Color.clear)
                    )
                }
                .buttonStyle(.plain)
                .disabled(!canJumpBack)

                if idx < stepTitles.count - 1 {
                    Rectangle()
                        .fill(stepNum < currentStep ? indigoAccent.opacity(0.65) : cardBorder)
                        .frame(height: 1.5)
                        .frame(maxWidth: .infinity)
                        .padding(.horizontal, 4)
                }
            }
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 11)
        .background(colorScheme == .dark ? Color.white.opacity(0.02) : Color.black.opacity(0.015))
    }

    private var step1PlatformGrid: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(macSettingsText("mac.im.wizard.step1.heading", "Select a messaging platform"))
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.step1.caption", "All platforms connect directly from your Mac without exposing local ports."))
                    .font(.callout)
                    .foregroundStyle(secondaryText)
            }

            LazyVGrid(
                columns: [GridItem(.flexible(), spacing: 14), GridItem(.flexible(), spacing: 14)],
                spacing: 14
            ) {
                ForEach(platforms) { platform in
                    let isSelected = selectedKind == platform.id
                    Button {
                        selectPlatform(platform.id)
                    } label: {
                        VStack(alignment: .leading, spacing: 12) {
                            HStack(alignment: .top) {
                                ZStack {
                                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                                        .fill(platform.accent.opacity(colorScheme == .dark ? 0.22 : 0.14))
                                    Image(systemName: platform.icon)
                                        .font(.system(size: 18, weight: .semibold))
                                        .foregroundStyle(platform.accent)
                                }
                                .frame(width: 42, height: 42)

                                Spacer()

                                if isSelected {
                                    Image(systemName: "checkmark.circle.fill")
                                        .font(.system(size: 18, weight: .semibold))
                                        .foregroundStyle(indigoAccent)
                                } else {
                                    Circle()
                                        .stroke(cardBorder, lineWidth: 1.5)
                                        .frame(width: 18, height: 18)
                                }
                            }

                            VStack(alignment: .leading, spacing: 6) {
                                Text(platform.name)
                                    .font(.headline)
                                    .foregroundStyle(primaryText)

                                HStack(spacing: 6) {
                                    Text(platform.transport)
                                        .font(.caption2.weight(.semibold))
                                        .foregroundStyle(platform.accent)
                                        .padding(.horizontal, 8)
                                        .padding(.vertical, 3)
                                        .background(platform.accent.opacity(colorScheme == .dark ? 0.18 : 0.11), in: Capsule())

                                    HStack(spacing: 3) {
                                        Image(systemName: "clock")
                                            .font(.system(size: 9, weight: .medium))
                                        Text(platform.eta)
                                            .font(.caption2.weight(.medium))
                                    }
                                    .foregroundStyle(secondaryText)
                                    .padding(.horizontal, 7)
                                    .padding(.vertical, 3)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                                }

                                Text(platform.summary)
                                    .font(.caption)
                                    .foregroundStyle(secondaryText)
                                    .lineLimit(2)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .padding(.top, 2)
                            }
                        }
                        .padding(16)
                        .frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
                        .background(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .fill(isSelected ? indigoAccent.opacity(colorScheme == .dark ? 0.14 : 0.06) : cardSurface)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 14, style: .continuous)
                                .stroke(isSelected ? indigoAccent : cardBorder, lineWidth: isSelected ? 2 : 1)
                        )
                        .shadow(color: isSelected ? indigoAccent.opacity(colorScheme == .dark ? 0.24 : 0.14) : Color.clear, radius: 10, y: 3)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private var step2PrepChecklist: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .center, spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(selectedPlatform.accent.opacity(colorScheme == .dark ? 0.22 : 0.14))
                    Image(systemName: selectedPlatform.icon)
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(selectedPlatform.accent)
                }
                .frame(width: 44, height: 44)

                VStack(alignment: .leading, spacing: 3) {
                    Text(String(format: macSettingsText("mac.im.wizard.step2.heading", "Prepare %@ credentials"), selectedPlatform.name))
                        .font(.title3.weight(.semibold))
                        .foregroundStyle(primaryText)
                    Text(macSettingsText("mac.im.wizard.step2.caption", "Follow the checklist below and tick off each step as you go."))
                        .font(.callout)
                        .foregroundStyle(secondaryText)
                }

                Spacer()

                if let url = consoleURL {
                    Button {
                        NSWorkspace.shared.open(url)
                    } label: {
                        HStack(spacing: 6) {
                            Text(consoleButtonTitle)
                            Image(systemName: "arrow.up.right.square")
                                .font(.caption.weight(.semibold))
                        }
                    }
                    .buttonStyle(.nolaProminent)
                } else {
                    HStack(spacing: 6) {
                        Image(systemName: "iphone.radiowaves.left.and.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(selectedPlatform.accent)
                        Text(macSettingsText("mac.im.wizard.weixin_phone_ready", "Phone WeChat required · No developer console needed"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(primaryText)
                    }
                    .padding(.horizontal, 12)
                    .padding(.vertical, 8)
                    .background(selectedPlatform.accent.opacity(colorScheme == .dark ? 0.18 : 0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }

            HStack {
                Text(
                    String(
                        format: macSettingsText("mac.im.wizard.step2.progress", "%lld / %lld completed"),
                        Int64(checkedPrepSteps.count),
                        Int64(prepSteps.count)
                    )
                )
                .font(.caption.weight(.semibold))
                .foregroundStyle(checkedPrepSteps.count == prepSteps.count ? Color.green : indigoAccent)
                .padding(.horizontal, 10)
                .padding(.vertical, 4)
                .background(
                    (checkedPrepSteps.count == prepSteps.count ? Color.green : indigoAccent).opacity(colorScheme == .dark ? 0.18 : 0.11),
                    in: Capsule()
                )
                Spacer()
            }

            VStack(spacing: 10) {
                ForEach(Array(prepSteps.enumerated()), id: \.offset) { idx, stepText in
                    let isDone = checkedPrepSteps.contains(idx)
                    Button {
                        withAnimation(.easeInOut(duration: 0.15)) {
                            if isDone {
                                checkedPrepSteps.remove(idx)
                            } else {
                                checkedPrepSteps.insert(idx)
                            }
                        }
                    } label: {
                        HStack(alignment: .center, spacing: 14) {
                            ZStack {
                                if isDone {
                                    Circle()
                                        .fill(Color.green)
                                    Image(systemName: "checkmark")
                                        .font(.system(size: 11, weight: .bold))
                                        .foregroundStyle(Color.white)
                                } else {
                                    Circle()
                                        .fill(indigoAccent.opacity(colorScheme == .dark ? 0.22 : 0.12))
                                    Text("\(idx + 1)")
                                        .font(.system(size: 12, weight: .bold, design: .rounded))
                                        .foregroundStyle(indigoAccent)
                                }
                            }
                            .frame(width: 26, height: 26)

                            Text(stepText)
                                .font(.callout)
                                .foregroundStyle(isDone ? secondaryText : primaryText)
                                .strikethrough(isDone, color: secondaryText.opacity(0.7))
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)

                            Image(systemName: isDone ? "checkmark.circle.fill" : "circle")
                                .font(.system(size: 16, weight: .medium))
                                .foregroundStyle(isDone ? Color.green : secondaryText.opacity(0.5))
                        }
                        .padding(14)
                        .background(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .fill(isDone ? Color.green.opacity(colorScheme == .dark ? 0.11 : 0.06) : cardSurface)
                        )
                        .overlay(
                            RoundedRectangle(cornerRadius: 12, style: .continuous)
                                .stroke(isDone ? Color.green.opacity(0.42) : cardBorder, lineWidth: 1)
                        )
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    @ViewBuilder
    private var step3ConnectView: some View {
        if selectedKind == "weixin" {
            step3WeixinQrView
        } else {
            step3CredentialFormView
        }
    }

    private var step3CredentialFormView: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(macSettingsText("mac.im.wizard.step3.heading", "Enter credentials & connect"))
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.step3.caption", "Your credentials are validated in real time and saved directly to the encrypted Vault."))
                    .font(.callout)
                    .foregroundStyle(secondaryText)
            }

            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 12) {
                    VStack(alignment: .leading, spacing: 5) {
                        Text(macSettingsText("mac.im.display_name", "Display Name"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(secondaryText)
                        TextField(selectedPlatform.name, text: $draftName)
                            .textFieldStyle(.roundedBorder)
                    }

                    VStack(alignment: .leading, spacing: 5) {
                        Text(macSettingsText("mac.im.channel_id", "Channel ID"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(secondaryText)
                        TextField(macSettingsText("mac.im.channel_id.placeholder", "e.g. my_tg"), text: $draftId)
                            .textFieldStyle(.roundedBorder)
                    }
                }

                if selectedKind == "telegram" {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(macSettingsText("mac.im.bot_token.label", "Bot Token (@BotFather · stored in Vault)"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(secondaryText)
                            Spacer()
                            if !draftSecret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                validationBadge(
                                    valid: isTelegramTokenValid,
                                    hint: macSettingsText("mac.im.wizard.validation.telegram_hint", "Bot Token should contain \":\" (e.g. 123456:ABC-DEF...)")
                                )
                            }
                        }
                        SecureField("123456:ABC-DEF...", text: $draftSecret)
                            .textFieldStyle(.roundedBorder)
                    }
                } else {
                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(macSettingsText("mac.im.app_id", "App ID"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(secondaryText)
                            Spacer()
                            if !draftFeishuAppId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                                validationBadge(
                                    valid: isFeishuAppIdValid,
                                    hint: macSettingsText("mac.im.wizard.validation.appid_hint", "App ID should start with \"cli_\"")
                                )
                            }
                        }
                        TextField("cli_...", text: $draftFeishuAppId)
                            .textFieldStyle(.roundedBorder)
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        HStack {
                            Text(macSettingsText("mac.im.app_secret.label", "App Secret (Vault)"))
                                .font(.caption.weight(.medium))
                                .foregroundStyle(secondaryText)
                            Spacer()
                            if isFeishuSecretValid {
                                validationBadge(valid: true, hint: "")
                            }
                        }
                        SecureField(macSettingsText("mac.im.app_secret.placeholder", "Secret"), text: $draftSecret)
                            .textFieldStyle(.roundedBorder)
                    }

                    VStack(alignment: .leading, spacing: 5) {
                        Text(macSettingsText("mac.im.api_domain", "API Domain"))
                            .font(.caption.weight(.medium))
                            .foregroundStyle(secondaryText)
                        TextField(
                            selectedKind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn",
                            text: $draftFeishuDomain
                        )
                        .textFieldStyle(.roundedBorder)
                    }
                }
            }
            .padding(16)
            .background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(cardBorder, lineWidth: 1)
            )

            HStack(spacing: 10) {
                Image(systemName: "lock.shield.fill")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(Color.green)
                Text(macSettingsText("mac.im.wizard.vault_badge", "Encrypted in Nola Vault · Stored locally on your Mac, never uploaded to third-party servers."))
                    .font(.caption)
                    .foregroundStyle(primaryText.opacity(0.88))
                    .fixedSize(horizontal: false, vertical: true)
                Spacer()
            }
            .padding(12)
            .background(Color.green.opacity(colorScheme == .dark ? 0.12 : 0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 12, style: .continuous)
                    .stroke(Color.green.opacity(0.30), lineWidth: 1)
            )
        }
    }

    private var step3WeixinQrView: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(macSettingsText("mac.im.wizard.step3.weixin_heading", "Scan QR code with WeChat"))
                    .font(.title3.weight(.semibold))
                    .foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.step3.weixin_caption", "Click below to generate a one-time iLink QR code. Connection completes automatically after confirmation."))
                    .font(.callout)
                    .foregroundStyle(secondaryText)
            }

            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 5) {
                    Text(macSettingsText("mac.im.display_name", "Display Name"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(secondaryText)
                    TextField(selectedPlatform.name, text: $draftName)
                        .textFieldStyle(.roundedBorder)
                }
                VStack(alignment: .leading, spacing: 5) {
                    Text(macSettingsText("mac.im.ilink_base_url", "iLink Base URL"))
                        .font(.caption.weight(.medium))
                        .foregroundStyle(secondaryText)
                    TextField("https://ilinkai.weixin.qq.com", text: $draftWeixinBaseUrl)
                        .textFieldStyle(.roundedBorder)
                }
            }

            VStack(spacing: 14) {
                if let qrImage {
                    Image(nsImage: qrImage)
                        .interpolation(.none)
                        .resizable()
                        .frame(width: 184, height: 184)
                        .padding(12)
                        .background(Color.white, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .overlay(
                            RoundedRectangle(cornerRadius: 16, style: .continuous)
                                .stroke(Color.black.opacity(0.08), lineWidth: 1)
                        )
                        .shadow(color: Color.black.opacity(0.10), radius: 10, y: 4)

                    VStack(spacing: 6) {
                        HStack(spacing: 6) {
                            if qrLoading && !qrConfirmed {
                                ProgressView().controlSize(.small)
                            } else if qrConfirmed {
                                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green)
                            }
                            Text(qrStatusText.isEmpty ? macSettingsText("mac.im.weixin.qr.prompt", "Scan with WeChat on your phone to bind.") : qrStatusText)
                                .font(.callout.weight(.semibold))
                                .foregroundStyle(qrConfirmed ? Color.green : primaryText)
                        }

                        if qrRemainingSeconds > 0 && qrLoading && !qrConfirmed {
                            Text(
                                String(
                                    format: macSettingsText("mac.im.wizard.weixin.countdown", "Expires in %llds"),
                                    Int64(qrRemainingSeconds)
                                )
                            )
                            .font(.caption.monospacedDigit())
                            .foregroundStyle(secondaryText)
                        }
                    }

                    HStack(spacing: 10) {
                        Button {
                            NSPasteboard.general.clearContents()
                            NSPasteboard.general.setString(qrContentUrl, forType: .string)
                            qrCopiedNotice = true
                        } label: {
                            Label(
                                qrCopiedNotice
                                    ? macSettingsText("mac.im.weixin.qr.copied", "QR link copied")
                                    : macSettingsText("mac.im.weixin.qr.copy_link", "Copy Scan Link"),
                                systemImage: qrCopiedNotice ? "checkmark" : "doc.on.doc"
                            )
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .controlSize(.small)

                        Button {
                            startWeixinQr()
                        } label: {
                            Label(macSettingsText("mac.im.wizard.weixin.refresh_qr", "Refresh QR Code"), systemImage: "arrow.clockwise")
                        }
                        .buttonStyle(MacActionButtonStyle())
                        .controlSize(.small)
                        .disabled(qrLoading && qrRemainingSeconds > 0)
                    }
                } else {
                    ZStack {
                        RoundedRectangle(cornerRadius: 16, style: .continuous)
                            .fill(selectedPlatform.accent.opacity(colorScheme == .dark ? 0.14 : 0.08))
                        Image(systemName: "qrcode")
                            .font(.system(size: 54, weight: .regular))
                            .foregroundStyle(selectedPlatform.accent)
                    }
                    .frame(width: 120, height: 120)

                    Button {
                        startWeixinQr()
                    } label: {
                        HStack(spacing: 8) {
                            if qrLoading { ProgressView().controlSize(.small) }
                            Text(
                                qrLoading
                                    ? macSettingsText("mac.im.weixin.qr.waiting", "Waiting for scan…")
                                    : macSettingsText("mac.im.wizard.weixin.get_qr", "Get Login QR Code")
                            )
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .disabled(qrLoading)
                }
            }
            .frame(maxWidth: .infinity)
            .padding(.vertical, 22)
            .padding(.horizontal, 18)
            .background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(cardBorder, lineWidth: 1)
            )
        }
    }

    private var step4SuccessView: some View {
        VStack(spacing: 20) {
            VStack(spacing: 12) {
                ZStack {
                    Circle()
                        .fill(Color.green.opacity(colorScheme == .dark ? 0.18 : 0.12))
                        .frame(width: 72, height: 72)
                    Circle()
                        .fill(Color.green.opacity(colorScheme == .dark ? 0.28 : 0.20))
                        .frame(width: 54, height: 54)
                    Image(systemName: "checkmark.circle.fill")
                        .font(.system(size: 34, weight: .semibold))
                        .foregroundStyle(Color.green)
                }

                Text(macSettingsText("mac.im.wizard.step4.title", "Channel Connected!"))
                    .font(.title2.weight(.bold))
                    .foregroundStyle(primaryText)

                Text(
                    String(
                        format: macSettingsText("mac.im.wizard.step4.subtitle", "Your %@ channel is saved, encrypted, and ready to receive messages."),
                        selectedPlatform.name
                    )
                )
                .font(.callout)
                .foregroundStyle(secondaryText)
                .multilineTextAlignment(.center)
            }
            .frame(maxWidth: .infinity)

            // Connected channel summary card
            HStack(spacing: 14) {
                ZStack {
                    RoundedRectangle(cornerRadius: 12, style: .continuous)
                        .fill(selectedPlatform.accent.opacity(colorScheme == .dark ? 0.22 : 0.14))
                    Image(systemName: selectedPlatform.icon)
                        .font(.system(size: 18, weight: .semibold))
                        .foregroundStyle(selectedPlatform.accent)
                }
                .frame(width: 44, height: 44)

                VStack(alignment: .leading, spacing: 3) {
                    Text(connectedChannelName.isEmpty ? selectedPlatform.name : connectedChannelName)
                        .font(.headline)
                        .foregroundStyle(primaryText)
                    Text("\(selectedPlatform.name) · \(selectedPlatform.transport) · \(connectedChannelId)")
                        .font(.caption)
                        .foregroundStyle(secondaryText)
                        .lineLimit(1)
                }

                Spacer()

                HStack(spacing: 5) {
                    Circle()
                        .fill(Color.green)
                        .frame(width: 7, height: 7)
                    Text(macSettingsText("mac.im.wizard.step4.status_online", "Connected"))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color.green)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(Color.green.opacity(colorScheme == .dark ? 0.18 : 0.11), in: Capsule())
            }
            .padding(16)
            .background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(Color.green.opacity(0.35), lineWidth: 1)
            )

            // 2-step DM pairing guide
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 7) {
                    Image(systemName: "person.badge.key.fill")
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(indigoAccent)
                    Text(macSettingsText("mac.im.wizard.step4.next_steps_title", "Complete DM Pairing in 2 Quick Steps"))
                        .font(.subheadline.weight(.semibold))
                        .foregroundStyle(primaryText)
                }

                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .top, spacing: 10) {
                        Text("1")
                            .font(.system(size: 11, weight: .bold, design: .rounded))
                            .foregroundStyle(Color.white)
                            .frame(width: 22, height: 22)
                            .background(indigoAccent, in: Circle())
                        Text(
                            String(
                                format: macSettingsText("mac.im.wizard.step4.pair_step1", "Open %@ and send any message (such as \"Hello\") to your bot to receive a pairing code."),
                                selectedPlatform.name
                            )
                        )
                        .font(.callout)
                        .foregroundStyle(primaryText.opacity(0.9))
                        .fixedSize(horizontal: false, vertical: true)
                    }

                    HStack(alignment: .top, spacing: 10) {
                        Text("2")
                            .font(.system(size: 11, weight: .bold, design: .rounded))
                            .foregroundStyle(Color.white)
                            .frame(width: 22, height: 22)
                            .background(indigoAccent, in: Circle())
                        Text(macSettingsText("mac.im.wizard.step4.pair_step2", "Return to the channel list and click Approve on the pending request (or enable Allow all DMs)."))
                            .font(.callout)
                            .foregroundStyle(primaryText.opacity(0.9))
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(indigoAccent.opacity(colorScheme == .dark ? 0.12 : 0.06), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .stroke(indigoAccent.opacity(0.28), lineWidth: 1)
            )
        }
    }

    private var wizardFooter: some View {
        HStack {
            if currentStep == 4 {
                Button {
                    resetWizard()
                } label: {
                    Label(macSettingsText("mac.im.wizard.add_another", "Add Another Channel"), systemImage: "plus")
                }
                .buttonStyle(MacActionButtonStyle())

                Spacer()

                Button(macSettingsText("mac.im.wizard.back_to_list", "Back to Channel List")) {
                    dismiss()
                }
                .buttonStyle(.nolaProminent)
            } else {
                if currentStep > 1 {
                    Button(macSettingsText("mac.im.wizard.back", "Back")) {
                        cancelWeixinTasks()
                        errorMessage = nil
                        withAnimation(.easeInOut(duration: 0.18)) {
                            currentStep -= 1
                        }
                    }
                    .buttonStyle(MacActionButtonStyle())
                    .disabled(isConnecting)
                } else {
                    Button(macSettingsText("mac.im.wizard.cancel", "Cancel")) {
                        dismiss()
                    }
                    .buttonStyle(MacActionButtonStyle())
                }

                Spacer()

                if currentStep < 3 {
                    Button(macSettingsText("mac.im.wizard.next", "Next")) {
                        errorMessage = nil
                        withAnimation(.easeInOut(duration: 0.18)) {
                            currentStep += 1
                        }
                    }
                    .buttonStyle(.nolaProminent)
                } else if selectedKind != "weixin" {
                    Button {
                        Task { await saveAndConnect() }
                    } label: {
                        HStack(spacing: 6) {
                            if isConnecting {
                                ProgressView().controlSize(.small)
                            }
                            Text(
                                isConnecting
                                    ? macSettingsText("mac.im.wizard.connecting", "Connecting…")
                                    : macSettingsText("mac.im.wizard.save_and_connect", "Save & Connect")
                            )
                        }
                    }
                    .buttonStyle(.nolaProminent)
                    .disabled(!canSubmitCredentials)
                }
            }
        }
        .padding(.horizontal, 24)
        .padding(.vertical, 14)
    }

    @ViewBuilder
    private func validationBadge(valid: Bool, hint: String) -> some View {
        HStack(spacing: 4) {
            Image(systemName: valid ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                .font(.caption2)
            Text(valid ? macSettingsText("mac.im.wizard.validation.valid", "Format valid") : hint)
                .font(.caption2.weight(.medium))
                .lineLimit(1)
        }
        .foregroundStyle(valid ? Color.green : Color.orange)
    }

    private func selectPlatform(_ kind: String) {
        if selectedKind != kind {
            selectedKind = kind
            checkedPrepSteps = []
            errorMessage = nil
            draftSecret = ""
            draftFeishuAppId = ""
            draftFeishuDomain = kind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn"
            draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"
            cancelWeixinTasks()
        }
    }

    private func resetWizard() {
        cancelWeixinTasks()
        currentStep = 1
        checkedPrepSteps = []
        draftName = ""
        draftId = ""
        draftSecret = ""
        draftFeishuAppId = ""
        draftFeishuDomain = selectedKind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn"
        draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"
        errorMessage = nil
        connectedChannelId = ""
        connectedChannelName = ""
    }

    private func cancelWeixinTasks() {
        qrPollTask?.cancel()
        qrPollTask = nil
        qrCountdownTask?.cancel()
        qrCountdownTask = nil
        qrLoading = false
        qrRemainingSeconds = 0
    }

    private func saveAndConnect() async {
        let resolvedId = draftId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "ch_\(selectedKind)_\(UUID().uuidString.prefix(8).lowercased())"
            : draftId.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedName = draftName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? selectedPlatform.name
            : draftName.trimmingCharacters(in: .whitespacesAndNewlines)

        isConnecting = true
        errorMessage = nil
        defer { isConnecting = false }

        do {
            try await MacRemoteHostService.shared.saveMessagingChannel(
                id: resolvedId,
                kind: selectedKind,
                displayName: resolvedName,
                secret: draftSecret.trimmingCharacters(in: .whitespacesAndNewlines),
                feishuAppId: (selectedKind == "feishu" || selectedKind == "lark")
                    ? draftFeishuAppId.trimmingCharacters(in: .whitespacesAndNewlines)
                    : nil,
                feishuDomain: (selectedKind == "feishu" || selectedKind == "lark")
                    ? draftFeishuDomain.trimmingCharacters(in: .whitespacesAndNewlines)
                    : nil,
                weixinBaseUrl: selectedKind == "weixin"
                    ? draftWeixinBaseUrl.trimmingCharacters(in: .whitespacesAndNewlines)
                    : nil,
                openDm: false,
                allowedUsers: [],
                enabled: true
            )
            connectedChannelId = resolvedId
            connectedChannelName = resolvedName
            draftSecret = ""
            onChannelAdded(resolvedId)
            withAnimation(.easeInOut(duration: 0.2)) {
                currentStep = 4
            }
        } catch {
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func startWeixinQr() {
        cancelWeixinTasks()
        let resolvedId = draftId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            ? "ch_weixin_\(UUID().uuidString.prefix(8).lowercased())"
            : draftId.trimmingCharacters(in: .whitespacesAndNewlines)
        draftId = resolvedId
        let initialBaseUrl = draftWeixinBaseUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        qrLoading = true
        errorMessage = nil
        qrStatusText = ""
        qrConfirmed = false
        qrCopiedNotice = false

        qrPollTask = Task {
            defer {
                if !Task.isCancelled {
                    qrLoading = false
                    qrCountdownTask?.cancel()
                    qrCountdownTask = nil
                    qrPollTask = nil
                }
            }
            do {
                try Task.checkCancellation()
                let qr = try await MacRemoteHostService.shared.startWeixinQrLogin(
                    channelId: resolvedId,
                    baseUrl: initialBaseUrl
                )
                guard !Task.isCancelled else { return }
                qrContentUrl = qr.qrcodeImgContent
                qrImage = makeWizardQrImage(from: qr.qrcodeImgContent)
                qrStatusText = macSettingsText("mac.im.weixin.qr.scanning", "Scan with WeChat on your phone…")
                qrRemainingSeconds = 120
                qrCountdownTask?.cancel()
                qrCountdownTask = Task {
                    while !Task.isCancelled && qrRemainingSeconds > 0 {
                        try? await Task.sleep(nanoseconds: 1_000_000_000)
                        guard !Task.isCancelled else { return }
                        if qrRemainingSeconds > 0 {
                            qrRemainingSeconds -= 1
                        }
                    }
                }

                var pollBase = qr.baseUrl.isEmpty ? initialBaseUrl : qr.baseUrl
                for _ in 0..<12 {
                    guard !Task.isCancelled else { return }
                    let st = try await MacRemoteHostService.shared.pollWeixinQrStatus(
                        channelId: resolvedId,
                        qrcode: qr.qrcode,
                        baseUrl: pollBase
                    )
                    guard !Task.isCancelled else { return }
                    if st.status == "scaned_but_redirect", let host = st.redirectHost, !host.isEmpty {
                        pollBase = host.hasPrefix("http") ? host : "https://\(host)"
                        continue
                    }
                    if st.confirmed || st.status == "confirmed" {
                        qrConfirmed = true
                        qrStatusText = macSettingsText("mac.im.weixin.qr.bound", "WeChat bound! Token saved to Vault.")
                        await saveAndConnect()
                        return
                    }
                    if st.status == "expired" {
                        qrStatusText = macSettingsText("mac.im.weixin.qr.expired", "QR code expired. Generate a new one.")
                        qrRemainingSeconds = 0
                        return
                    }
                }
                if !Task.isCancelled {
                    qrStatusText = macSettingsText("mac.im.weixin.qr.timeout", "QR code timed out.")
                    qrRemainingSeconds = 0
                }
            } catch is CancellationError {
                return
            } catch {
                if !Task.isCancelled {
                    errorMessage = macRemoteHostUserFacingError(error)
                }
            }
        }
    }

    private func makeWizardQrImage(from text: String) -> NSImage? {
        guard let data = text.data(using: .utf8),
              let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(data, forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage else { return nil }
        let scaled = output.transformed(by: CGAffineTransform(scaleX: 7, y: 7))
        let rep = NSCIImageRep(ciImage: scaled)
        let img = NSImage(size: rep.size)
        img.addRepresentation(rep)
        return img
    }
}

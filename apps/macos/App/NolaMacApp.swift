// SPDX-License-Identifier: AGPL-3.0-only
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

private func macL9(_ t: [String]) -> String {
    let lang = (Bundle.main.preferredLocalizations.first ?? Locale.preferredLanguages.first ?? "en").lowercased()
    let idx: Int
    if lang.hasPrefix("zh-hant") || lang.hasPrefix("zh-tw") || lang.hasPrefix("zh-hk") { idx = 1 }
    else if lang.hasPrefix("zh") { idx = 0 }
    else if lang.hasPrefix("ja") { idx = 3 }
    else if lang.hasPrefix("ko") { idx = 4 }
    else if lang.hasPrefix("de") { idx = 5 }
    else if lang.hasPrefix("es") { idx = 6 }
    else if lang.hasPrefix("fr") { idx = 7 }
    else if lang.hasPrefix("ru") { idx = 8 }
    else if lang.hasPrefix("pt") { idx = 9 }
    else if lang.hasPrefix("ar") { idx = 10 }
    else if lang.hasPrefix("it") { idx = 11 }
    else if lang.hasPrefix("hi") { idx = 12 }
    else if lang.hasPrefix("id") || lang.hasPrefix("in") { idx = 13 }
    else { idx = 2 }
    return idx < t.count ? t[idx] : (t.first ?? "")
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
            do { try await run(sessionID: sessionID) } catch {
                succeeded = false
                Logger.shared.log(.error, "MacBackgroundGoal", "Scheduled Goal continuation failed",
                    metadata: ["conversation": String(sessionID.prefix(12)), "error": error.localizedDescription])
            }
        }
        return succeeded
    }

    private static func run(sessionID: String) async throws {
        let repository = MacCanonicalConversationRepository(store: MacApplicationPort.shared)
        guard var archive = try repository.load(conversationID: sessionID) else { throw failure("The scheduled Goal conversation is unavailable.") }
        let goal = try loadGoalControl(sessionID: sessionID, repository: repository)
        let workspace = MacSecurityScopedBookmarkStore.shared.restoreWorkspace(conversationID: sessionID) ?? MacAppEnvironment.shared.scratchWorkspaceURL
        var request = try MacLocalAgentRunRequest(conversationID: sessionID, prompt: "", projectURL: workspace, attachmentURLs: [], inputOrigin: "scheduled_action")
        request.goalWakeID = goal.id
        var terminalFailure: String?, reachedSuccessfulTerminal = false
        for try await event in await MacAgentHostRuntime.shared.run(request) {
            if event.detail == "external_session_started", let eventBackend = event.title, !event.text.isEmpty {
                var updated = archive.conversation
                var sessions = updated.externalExecutionSessionIDs ?? [:]
                sessions[eventBackend] = event.text; updated.externalExecutionSessionIDs = sessions
                archive = MacStoredConversation(conversation: updated, messages: archive.messages, knowledge: archive.knowledge)
                try repository.saveMetadata(conversation: updated, knowledge: nil)
            }
            if event.kind == .finished { reachedSuccessfulTerminal = true; terminalFailure = nil }
            else if event.kind == .failed || event.kind == .cancelled { terminalFailure = event.detail ?? event.text }
        }
        if let terminalFailure { throw failure(terminalFailure) }
        Logger.shared.log(.info, "MacBackgroundGoal",
            reachedSuccessfulTerminal ? "Scheduled Goal continuation completed" : "Scheduled Goal continuation slice ended cleanly",
            metadata: ["conversation": String(sessionID.prefix(12))])
    }

    private static func loadGoalControl(sessionID: String, repository: MacCanonicalConversationRepository) throws -> (id: String, objective: String, constraints: [String]) {
        guard let session = try repository.sessionProjection(conversationID: sessionID) else { throw failure("The scheduled Goal session is unavailable.") }
        guard let projection = try JSONSerialization.jsonObject(with: session.goalProjection) as? [String: Any],
              let active = projection["active"] as? [String: Any], let id = active["id"] as? String, !id.isEmpty,
              let objective = active["objective"] as? String, !objective.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            throw failure("The scheduled Goal is not active.")
        }
        return (id, objective, active["constraints"] as? [String] ?? [])
    }
    private static func failure(_ message: String) -> NSError { NSError(domain: "NolaMac.BackgroundGoal", code: 1, userInfo: [NSLocalizedDescriptionKey: message]) }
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

    func application(_ application: NSApplication, open urls: [URL]) {
        NSApplication.shared.activate(ignoringOtherApps: true)
        openChatWindowAction?()
        for url in urls {
            if url.scheme?.lowercased() == "nola-account" {
                NotificationCenter.default.post(
                    name: Notification.Name("nola.mac.accountUrlCallback"),
                    object: nil,
                    userInfo: ["url": url]
                )
            }
        }
    }

    func applicationWillFinishLaunching(_ notification: Notification) {
        Self.shared = self
        AppleAppearancePreference.applyToApplication()
        if MacProcessRuntimePolicy.isRunningTests
            || !MacProcessRuntimePolicy.isStableInstalledApplication(Bundle.main.bundleURL)
        {
            // Never allow macOS loginwindow TAL ("Reopen windows when logging back in")
            // to snapshot XCTest hosts or ephemeral DerivedData build products across reboots.
            NSApp.disableRelaunchOnLogin()
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        let environment = ProcessInfo.processInfo.environment
        let suppressTestHostWindow = MacProcessRuntimePolicy.isRunningTests
            && environment["NOLA_CAPTURE_UI"] == nil
            && environment["NOLA_MAC_RUNTIME_ACCEPTANCE"] == nil
        if suppressTestHostWindow {
            for window in NSApp.windows where !(window is NSPanel) {
                window.orderOut(nil)
            }
        }
        if !MacProcessRuntimePolicy.isRunningTests {
            Task { await MacRunNotificationService.shared.startCoreNotificationPoller() }
        }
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
        let closeObserver = center.addObserver(forName: NSWindow.willCloseNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor [weak self] in self?.scheduleDockVisibilityEvaluation() }
        }
        let fgNames: [Notification.Name] = [NSWindow.didBecomeKeyNotification, NSWindow.didBecomeMainNotification, NSWindow.didDeminiaturizeNotification]
        windowObservers = [closeObserver] + fgNames.map { name in
            center.addObserver(forName: name, object: nil, queue: .main) { [weak self] _ in
                Task { @MainActor [weak self] in self?.syncForegroundDockIfWindowVisible() }
            }
        }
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
        let openTitle = macL9(["打开 Nola", "開啟 Nola", "Open Nola", "Nola を開く", "Nola 열기", "Nola öffnen", "Abrir Nola", "Ouvrir Nola", "Открыть Nola", "Abrir Nola", "افتح Nola", "Apri Nola", "Nola खोलें", "Buka Nola"])
        let openItem = NSMenuItem(title: openTitle, action: #selector(handleStatusItemOpen), keyEquivalent: "")
        openItem.target = self
        menu.addItem(openItem)
        menu.addItem(.separator())
        let quitTitle = macL9(["退出 Nola", "結束 Nola", "Quit Nola", "Nola を終了", "Nola 종료", "Nola beenden", "Salir de Nola", "Quitter Nola", "Завершить Nola", "Encerrar o Nola", "إنهاء Nola", "Esci da Nola", "Nola बंद करें", "Keluar dari Nola"])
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
        let args = CommandLine.arguments
        if let mode = args.dropFirst().first, mode == "--nola-chrome-native-host" || mode == "--nola-background-scheduler-tick" {
            guard let helper = MacBackgroundHelper.executable(in: .main) else { exit(127) }
            var arguments = [strdup(helper.path), strdup(mode), nil]
            _ = arguments.withUnsafeMutableBufferPointer { execv(helper.path, $0.baseAddress!) }
            exit(126)
        }
        if args.contains("--nola-register-background-scheduler") {
            MacBackgroundSchedulerService.registerIfNeeded()
            switch MacBackgroundSchedulerService.status {
            case .enabled, .requiresApproval: exit(0)
            default: exit(1)
            }
        }
        if args.contains("--nola-background-scheduler-run") {
            let automationOccurrences: [MacAutomationOccurrence] = {
                guard let m = args.firstIndex(of: "--automation-occurrences"), args.indices.contains(m + 1) else { return [] }
                return args[m + 1].split(separator: ",").compactMap { raw in
                    let f = raw.split(separator: "@", maxSplits: 1)
                    guard f.count == 2, let id = UUID(uuidString: String(f[0])), let s = Int64(f[1]) else { return nil }
                    return MacAutomationOccurrence(automationID: id, occurrenceKey: "scheduled:\(s)", trigger: "schedule", scheduledForMs: s * 1_000)
                }
            }()
            let refreshWebSources = args.contains("--refresh-web-sources")
            let goalSessionIDs: Set<String> = {
                guard let m = args.firstIndex(of: "--goal-session-ids"), args.indices.contains(m + 1) else { return [] }
                return Set(args[m + 1].split(separator: ",").map(String.init).filter { !$0.isEmpty })
            }()
            Task { @MainActor in
                var ok = true
                if refreshWebSources { await MacWebSourceStore.shared.refreshDueSources(); ok = ok && MacWebSourceStore.shared.errorMessage == nil }
                ok = await MacAutomationStore.shared.runScheduledAutomations(occurrences: automationOccurrences) && ok
                ok = await MacBackgroundGoalRunner.run(sessionIDs: goalSessionIDs) && ok
                exit(ok ? 0 : 1)
            }
            RunLoop.main.run(); exit(1)
        }
        if let m = args.firstIndex(of: "--nola-background-refresh-web-source"), args.indices.contains(m + 1), let sourceID = UUID(uuidString: args[m + 1]) {
            Task { @MainActor in
                let store = MacWebSourceStore.shared
                guard let source = store.sources.first(where: { $0.id == sourceID }) else { exit(2) }
                await store.refresh(source)
                exit(store.sources.first(where: { $0.id == sourceID })?.lastError != nil ? 1 : 0)
            }
            RunLoop.main.run(); exit(1)
        }
        if args.contains("--nola-background-refresh-data") {
            Task { @MainActor in
                await MacPlatformDataService.shared.refresh(synchronizeAutomations: false)
                exit(MacPlatformDataService.shared.automationContextError == nil ? 0 : 1)
            }
            RunLoop.main.run(); exit(1)
        }
        if MacProcessRuntimePolicy.isOrphanedTestHostLaunch {
            MacLaunchAtLoginService.unregisterOrphanedTestHostIfNeeded()
            handoffOrphanedTestHostToInstalledApplicationIfPresent()
            exit(0)
        }
        NolaMacApp.main()
    }

    private static func handoffOrphanedTestHostToInstalledApplicationIfPresent() {
        guard NSRunningApplication.runningApplications(withBundleIdentifier: "com.gaojc.Nola.mac").isEmpty else {
            return
        }
        let candidates = [
            URL(fileURLWithPath: "/Applications/Nola.app", isDirectory: true),
            FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications/Nola.app", isDirectory: true),
        ]
        for candidate in candidates {
            guard MacProcessRuntimePolicy.isStableInstalledApplication(candidate),
                  let bundle = Bundle(url: candidate),
                  bundle.bundleIdentifier == "com.gaojc.Nola.mac"
            else {
                continue
            }
            let openProcess = Process()
            openProcess.executableURL = URL(fileURLWithPath: "/usr/bin/open")
            openProcess.arguments = ["-a", candidate.path]
            try? openProcess.run()
            return
        }
    }
}

struct NolaMacApp: App {
    @NSApplicationDelegateAdaptor(NolaMacApplicationDelegate.self)
    private var applicationDelegate
    private let conversationRepository: MacCanonicalConversationRepository
    private let localAgentRuntime: any MacLocalAgentRuntime
    private let remoteHost: MacRemoteHostService

    private var inspectorDependencies: MacInspectorDependencies {
        MacInspectorDependencies(
            dataRegistry: MacDataSourceRegistry.shared,
            platformData: MacPlatformDataService.shared,
            webSources: MacWebSourceStore.shared,
            chromeMessaging: MacChromeMessagingService.shared
        )
    }

    init() {
        conversationRepository = MacCanonicalConversationRepository(store: MacApplicationPort.shared)
        localAgentRuntime = MacAgentHostRuntime.shared
        remoteHost = MacRemoteHostService.shared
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
                    Logger.shared.log(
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
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)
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
                MacSuppressedPlaceholderWindowContent(orderOutOnAttach: suppressProductWindow)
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
        .restorationBehavior(MacProcessRuntimePolicy.isRunningTests ? .disabled : .automatic)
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
        .defaultLaunchBehavior(.suppressed)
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
            if let route {
                MacApplicationStartupGate { MacWorkspaceReviewView(route: route) }.frame(minWidth: 900, minHeight: 620)
            } else {
                MacOrphanRouteWindowDismissView()
            }
        }
        .defaultSize(width: 1180, height: 760)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)

        standardWindow("mac.window.extensions", id: "extensions-center") { MacExtensionsCenterView(remoteHost: remoteHost) }
        standardWindow("mac.window.diagnostics", id: "diagnostics-center", gated: false) { MacDiagnosticsCenterView() }
        standardWindow("mac.window.data_management", id: "data-management", minimum: MacWindowMetrics.utilityMinimum, defaultSize: MacWindowMetrics.utilityDefault) { MacDataManagementView() }
        standardWindow("mac.window.web_sources", id: "web-sources") { MacWebSourcesView() }
        standardWindow("mac.window.notifications", id: "notification-center") { MacNotificationCenterView() }
        standardWindow("mac.window.model_test", id: "model-test") { MacModelTestView() }

        WindowGroup("mac.window.model_parameters", for: MacModelParametersRoute.self) { $route in
            if let route {
                MacApplicationStartupGate { MacModelParametersView(route: route) }.frame(minWidth: 680, minHeight: 620)
            } else {
                MacOrphanRouteWindowDismissView()
            }
        }
        .defaultSize(width: 760, height: 760)
        .defaultLaunchBehavior(.suppressed)
        .restorationBehavior(.disabled)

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
            Button("mac.command.open_data_center") { MacMainChatNavigationHandoff.openSectionInMainWorkspace("memory", openWindow: openWindow) }.keyboardShortcut("d", modifiers: [.command, .shift])
            Button("mac.command.automations") { MacMainChatNavigationHandoff.openSectionInMainWorkspace("automations", openWindow: openWindow) }.keyboardShortcut("a", modifiers: [.command, .shift])
            Divider()
            Button("mac.window.model_center") { MacMainChatNavigationHandoff.openSectionInMainWorkspace("models", openWindow: openWindow) }.keyboardShortcut("m", modifiers: [.command, .shift])
            Button("mac.command.extensions") { MacMainChatNavigationHandoff.openSectionInMainWorkspace("extensions", openWindow: openWindow) }.keyboardShortcut("e", modifiers: [.command, .shift])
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
    case general, providers, agent, hooks, permissions, connections, messaging, notifications, data, diagnostics, about
    var id: String { rawValue }
    var navigationCategory: Self {
        switch self {
        case .data: .permissions
        case .connections: .general
        default: self
        }
    }
    var title: String {
        switch self {
        case .general: macSettingsText("mac.settings.category.general", "General")
        case .providers: macSettingsText("mac.settings.category.providers", "Providers")
        case .agent: macSettingsText("mac.settings.category.agent", "Agent")
        case .hooks: macL9(["生命周期 Hook", "生命週期 Hook", "Lifecycle Hooks", "ライフサイクル Hook", "라이프사이클 Hook", "Lebenszyklus-Hooks", "Hooks de ciclo de vida", "Hooks de cycle de vie", "Хуки жизненного цикла", "Hooks de ciclo de vida", "خطافات دورة الحياة", "Hook del ciclo di vita", "लाइफ़साइकल हुक", "Hook Siklus Hidup"])
        case .permissions: macSettingsText("mac.settings.category.permissions", "Permissions & Data")
        case .connections: macSettingsText("mac.settings.category.connections", "Connections")
        case .messaging: macSettingsText("mac.settings.messaging.title", "Messaging channels")
        case .data: macSettingsText("mac.settings.category.data", "Data")
        case .diagnostics: macSettingsText("mac.settings.category.diagnostics", "Diagnostics")
        case .notifications: macSettingsText("mac.settings.category.notifications", "Notifications")
        case .about: macL9(["关于", "關於", "About", "このアプリについて", "정보", "Über", "Acerca de", "À propos", "О приложении", "Sobre", "حول", "Informazioni", "परिचय", "Tentang"])
        }
    }
    var concept: NolaConcept {
        switch self {
        case .general: .settings
        case .providers: .models
        case .agent: .agent
        case .hooks: .hooks
        case .permissions: .permissions
        case .data: .sources
        case .connections: .computers
        case .messaging: .messaging
        case .notifications: .notifications
        case .diagnostics: .diagnostics
        case .about: .about
        }
    }
}

private enum MacSettingsGroup: String, CaseIterable, Identifiable {
    case application, intelligence, workspace, system
    var id: String { rawValue }
    var title: String {
        switch self {
        case .application: macL9(["应用", "應用", "Application", "アプリ", "앱", "App", "Aplicación", "Application", "Приложение", "Aplicativo", "التطبيق", "Applicazione", "एप्लिकेशन", "Aplikasi"])
        case .intelligence: String(localized: "Models"); case .workspace: String(localized: "Workspace"); case .system: String(localized: "System")
        }
    }
    var categories: [MacSettingsCategory] {
        switch self {
        case .application: [.general, .notifications]; case .intelligence: [.providers, .agent, .hooks]
        case .workspace: [.permissions, .connections, .messaging]; case .system: [.diagnostics, .about]
        }
    }
    static let primary: [MacSettingsGroup] = [.application, .intelligence, .workspace]
}

enum MacNotificationAuthorizationPolicy {
    static func isGranted(_ status: UNAuthorizationStatus) -> Bool {
        switch status { case .authorized, .provisional, .ephemeral: true; default: false }
    }
    static func needsSystemSettings(_ status: UNAuthorizationStatus) -> Bool { status == .denied }
}

struct MacSettingsView: View {
    @Environment(\.locale) private var locale
    private var workerLabel: AppleWorkerText { AppleWorkerText(locale) }
    static let minimumWidth: CGFloat = 760
    @StateObject private var defaultChatModel = MacDefaultChatModelPresentation()
    @Environment(\.openURL) private var openURL
    @AppStorage("nola.mac.settings.category") private var selectedCategory = MacSettingsCategory.general
    @AppStorage(MacProcessRuntimePolicy.backgroundSchedulerKey) private var scheduleAfterQuit = MacProcessRuntimePolicy.backgroundSchedulerDefault
    @State private var launchAtLogin = MacLaunchAtLoginService.isEnabled
    @State private var sendShortcut = MacAssistantPreferences.sendShortcut
    @State private var initialSection = MacAssistantPreferences.initialSection
    private var conversationAutoArchiveDays: Int { MacConversationPreferences.shared.days.value }
    private func directoryPreferenceSaved(_ saved: Bool) {
        if !saved { settingsError = String(localized: "settings.preference.save_failed") }
    }
    @State private var defaultExecutionBackend = MacAssistantPreferences.defaultExecutionBackend
    @State private var defaultReasoningEffort = MacAssistantPreferences.defaultReasoningEffort
    @State private var defaultResponseStyle = MacAssistantPreferences.defaultResponseStyle
    private var autoCompactTriggerPercent: Int { MacConversationPreferences.shared.compaction.value }
    @State private var hooksEnabled = MacAssistantPreferences.hooksEnabled
    @State private var pluginHooksEnabled = MacAssistantPreferences.pluginHooksEnabled
    @State private var externalAgentMcpBridgeEnabled = MacAssistantPreferences.externalAgentMcpBridgeEnabled
    @State private var userHooks: [MacCommandHook] = MacHooksStore.loadUserHooks()
    @State private var pendingDeleteHook: MacCommandHook?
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
    @State private var managedServer: MacManagedNolaServer
    private let connectionPasteboard: NSPasteboard
    private let hostConfigurationStore: MacRemoteHostConfigurationStore
    @AppStorage(MacManagedNolaServer.enabledKey) private var managedServerEnabled = false
    @AppStorage(MacManagedNolaServer.permissionProfileKey)
    private var managedServerPermissionProfile = ApplePermissionMode.workspaceAuto.rawValue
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
    @State private var userPreferencesSaveTask: Task<Void, Never>?
    @AppStorage(MacRunNotificationPreferenceKeys.agentCompletion) private var agentCompletionNotifications = true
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

    private var aboutSettingsView: some View {
        GeometryReader { proxy in
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    settingsCard {
                        VStack(spacing: 12) {
                            LabeledContent(macL9(["GitHub 仓库", "GitHub 儲存庫", "GitHub Repository", "GitHub リポジトリ", "GitHub 저장소", "GitHub-Repository", "Repositorio de GitHub", "Dépôt GitHub", "Репозиторий GitHub", "Repositório do GitHub", "مستودع GitHub", "Repository GitHub", "GitHub रिपॉजिटरी", "Repositori GitHub"])) {
                                Link(destination: URL(string: "https://github.com/stuartofmine/Nola")!) { Text(verbatim: "https://github.com/stuartofmine/Nola") }.textSelection(.enabled)
                            }
                            Divider()
                            LabeledContent(macL9(["当前平台", "目前平台", "Platform", "プラットフォーム", "플랫폼", "Plattform", "Plataforma", "Plateforme", "Платформа", "Plataforma", "المنصة", "Piattaforma", "प्लेटफ़ॉर्म", "Platform"])) {
                                #if arch(arm64)
                                Text(verbatim: "macOS (arm64)").foregroundStyle(.secondary)
                                #else
                                Text(verbatim: "macOS (x86_64)").foregroundStyle(.secondary)
                                #endif
                            }
                            Divider()
                            LabeledContent(macL9(["版本号", "版本號", "Version", "バージョン", "버전", "Version", "Versión", "Version", "Версия", "Versão", "الإصدار", "Versione", "संस्करण", "Versi"])) {
                                let shortVer = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "2.0.0"
                                let buildVer = Bundle.main.infoDictionary?["CFBundleVersion"] as? String
                                Text(verbatim: (buildVer != nil && buildVer != shortVer) ? "\(shortVer) (\(buildVer!))" : shortVer)
                                    .font(.callout.monospaced()).foregroundStyle(.secondary)
                            }
                        }.frame(maxWidth: .infinity, alignment: .leading)
                    }
                    VStack(alignment: .leading, spacing: 8) {
                        Text(macL9(["关于我", "關於我", "About Me", "制作者について", "제작자 소개", "Über mich", "Sobre mí", "À propos de moi", "Обо мне", "Sobre Mim", "نبذة عني", "Su di me", "मेरे बारे में", "Tentang Saya"]))
                            .font(.footnote.weight(.semibold)).foregroundStyle(.secondary).padding(.leading, 4)
                        settingsCard {
                            Text(macL9(["由 Gao 创造。", "由 Gao 創造。", "Created by Gao.", "Gao によって制作されました。", "Gao가 만들었습니다.", "Erstellt von Gao.", "Creado por Gao.", "Créé par Gao.", "Создано Gao.", "Criado por Gao.", "من إنشاء Gao.", "Creato da Gao.", "Gao द्वारा निर्मित।", "Dibuat oleh Gao."]))
                                .font(.body).frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                    Spacer(minLength: 24)
                    VStack(spacing: 4) {
                        Text(verbatim: "多年之前的一个黄昏"); Text(verbatim: "我听见巨石落下。有人在耳边轻声说"); Text(verbatim: "“痛苦不会摧毁痛苦的可能性……”")
                    }.font(.footnote).foregroundStyle(.secondary.opacity(0.72)).multilineTextAlignment(.center).frame(maxWidth: .infinity).padding(.horizontal, 24).padding(.bottom, 6)
                }.frame(maxWidth: .infinity, minHeight: max(0, proxy.size.height - 40), alignment: .top).padding(20)
            }
        }
    }

    var body: some View {
        HStack(spacing: 0) {
            settingsSidebar
            Rectangle().fill(MacDesignColor.borderSubtle).frame(width: 1)
            VStack(spacing: 0) {
                settingsHeader
                Rectangle().fill(MacDesignColor.borderSubtle).frame(height: 1)
                if let settingsError {
                    MacInlineNotice(title: macSettingsText("mac.settings.error.title", "Could not update settings"), message: settingsError, kind: .failure, dismiss: { self.settingsError = nil })
                        .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.top, MacDesignTokens.Spacing.md).transition(.opacity.combined(with: .move(edge: .top)))
                }
                if MacConversationPreferences.shared.readFailed || MacConversationPreferences.shared.compaction.readFailed {
                    HStack {
                        Text(String(localized: "settings.preference.read_failed"))
                        Button(String(localized: "Retry")) { Task { await MacConversationPreferences.shared.refresh(includeCompaction: true) } }
                    }
                    .padding(.horizontal, MacDesignTokens.Layout.pageGutter).padding(.top, MacDesignTokens.Spacing.md)
                }
                Group {
                    if selectedCategory.navigationCategory == .permissions {
                        MacPermissionsAndDataSettingsView().id(selectedCategory.navigationCategory)
                    } else if selectedCategory == .messaging {
                        MacMessagingChannelsSettingsPage(managedServer: managedServer, onStartLocalServer: {
                            managedServerEnabled = true; UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey); Task { await managedServer.start() }
                        }).id(selectedCategory)
                    } else if selectedCategory == .about {
                        aboutSettingsView.id(selectedCategory)
                    } else {
                        Form { settingsSections(for: selectedCategory) }.id(selectedCategory).formStyle(.grouped).scrollContentBackground(.hidden)
                    }
                }
                .transition(.opacity).animation(MacDesignTokens.Motion.reveal, value: selectedCategory)
                .frame(maxWidth: selectedCategory == .messaging ? 960 : 840, maxHeight: .infinity, alignment: .topLeading).frame(maxWidth: .infinity, alignment: .top)
            }.frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading).background(MacPageBackground())
        }
        .frame(minWidth: Self.minimumWidth, idealWidth: 820, minHeight: 540, idealHeight: 620)
        .animation(.easeOut(duration: 0.18), value: settingsError)
        .onAppear { selectedCategory = selectedCategory.navigationCategory }
        .task { await MacConversationPreferences.shared.refresh(includeCompaction: true) }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in
            Task { await MacConversationPreferences.shared.refresh(includeCompaction: true) }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacPersistentDataDidChange)) { _ in reloadPreferences() }
        // Web, the command line and an agent write the same settings.
        .onCoreChange([.settings]) { reloadPreferences() }
        .onChange(of: initialCategory, initial: true) { _, category in
            if category == "connections" {
                selectedCategory = .general
                if !skipsAutomaticHostVerification {
                    MacMainChatNavigationHandoff.openConnectionsTabInMainWorkspace(
                        section: .sharing,
                        openWindow: openWindow,
                        closeCallerSettingsWindow: true
                    )
                }
            } else if let category, let destination = MacSettingsCategory(rawValue: category) {
                selectedCategory = destination.navigationCategory
            }
        }
        .task(id: selectedCategory.rawValue) {
            if selectedCategory == .providers { defaultChatModel.scheduleReload(); await refreshProviderSummary() }
            if (selectedCategory == .connections || selectedCategory == .messaging), !skipsAutomaticHostVerification, hostVerificationRevision == 0 {
                let task = startHostVerification(saved: true)
                await withTaskCancellationHandler { await task.value } onCancel: { task.cancel() }
            }
            if selectedCategory == .notifications { await synchronizeNotificationAuthorization() }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nolaMacConfigurationDidChange)) { _ in
            guard selectedCategory == .providers else { return }; defaultChatModel.scheduleReload(); scheduleProviderSummaryRefresh()
        }
        .onReceive(NotificationCenter.default.publisher(for: .macDefaultChatModelDidChange)) { _ in
            guard selectedCategory == .providers else { return }; defaultChatModel.scheduleReload(); scheduleProviderSummaryRefresh()
        }
        .onChange(of: selectedCategory) { old, _ in if old == .connections || old == .messaging { leaveHostVerification() } }
        .sheet(isPresented: $isShowingMessagingChannelsSheet) { MacMessagingChannelsSheet() }
        .background { MacWindowCloseObserver(onClose: leaveHostVerification).frame(width: 0, height: 0) }
        .onDisappear {
            flushUserPreferencesSave()
            providerSummaryTask?.cancel(); providerSummaryTask = nil; leaveHostVerification()
        }
        .confirmationDialog(macSettingsText("mac.settings.host.remove.confirm.title", "Remove Nola Server connection?"), isPresented: $showsRemoveHostConfirmation) {
            Button(macSettingsText("mac.settings.host.remove.confirm.action", "Remove Connection"), role: .destructive, action: removeHostConnection)
            Button(macSettingsText("mac.settings.action.cancel", "Cancel"), role: .cancel) {}
        } message: {
            Text(verbatim: [macSettingsText("mac.settings.host.remove.confirm.message", "This removes the saved address and access token from this Mac."), savedHostURL?.absoluteString].compactMap { $0 }.joined(separator: "\n"))
        }
        .confirmationDialog(String(localized: "Remove saved Host?"), isPresented: Binding(get: { hostPendingRemoval != nil }, set: { if !$0 { hostPendingRemoval = nil } }), presenting: hostPendingRemoval) { host in
            Button(String(localized: "Remove Host"), role: .destructive) { removeSavedHost(host); hostPendingRemoval = nil }
            Button(macSettingsText("mac.settings.action.cancel", "Cancel"), role: .cancel) { hostPendingRemoval = nil }
        } message: { host in Text("\(host.displayName)\n\(host.baseURLString)") }
        .alert(String(localized: "Rename Host"), isPresented: Binding(get: { renamingHost != nil }, set: { if !$0 { renamingHost = nil } })) {
            TextField(String(localized: "Host name"), text: $renameHostDraft)
            Button(String(localized: "Save")) { commitRenameHost() }
            Button(macSettingsText("mac.settings.action.cancel", "Cancel"), role: .cancel) { renamingHost = nil }
        } message: { Text(String(localized: "Enter a display name for this saved Nola Server.")) }
        .sheet(isPresented: $showsWorkspaceBrowserSheet) {
            if let activeConfig = hostConfigurationStore.load() {
                MacRemoteWorkspaceBrowserSheet(configuration: activeConfig, initialWorkspaceRoot: activeWorkspaceRoot) { updatedPath, isScratch in
                    activeWorkspaceRoot = updatedPath; activeWorkspaceIsScratch = isScratch
                    workspaceSwitchFeedback = String(localized: "Switched Host workspace directory.")
                    if let activeID = activeSavedHostID { hostConfigurationStore.updateHostMetadata(id: activeID, workspaceRoot: updatedPath, modelCount: nil); reloadSavedHostRoster() }
                }
            }
        }
    }

    private var settingsSidebar: some View {
        VStack(alignment: .leading, spacing: 0) {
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
                        .padding(.top, 6)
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
                    isSelected: category != .connections && selectedCategory == category
                ) {
                    if category == .connections {
                        MacMainChatNavigationHandoff.openConnectionsTabInMainWorkspace(
                            section: .sharing,
                            openWindow: openWindow,
                            closeCallerSettingsWindow: !skipsAutomaticHostVerification
                        )
                    } else {
                        withAnimation(MacDesignTokens.Motion.responsive) {
                            selectedCategory = category
                        }
                    }
                }
                .id(category.id)
                .accessibilityIdentifier("settings.category.\(category.rawValue)")
            }
        }
    }

    private var settingsHeader: some View {
        HStack(spacing: 9) {
            selectedCategory.concept.image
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

    private var hostStatusMeta: (title: String, detail: String, symbol: String, color: Color) {
        switch hostConnectionState {
        case .notConfigured:
            return (macSettingsText("mac.settings.host.status.not_configured", "Not configured"),
                    macSettingsText("mac.settings.host.detail.not_configured", "Start Nola Server, then add its address and access token."),
                    "network.slash", .secondary)
        case .unverified where hasUnsavedHostChanges:
            return (macSettingsText("mac.settings.host.status.draft", "Changes not saved"),
                    macSettingsText("mac.settings.host.detail.draft", "Verify this Nola Server to save the connection."),
                    "network.badge.shield.half.filled", .orange)
        case .unverified:
            return (macSettingsText("mac.settings.host.status.unverified", "Saved, not verified"),
                    macSettingsText("mac.settings.host.detail.unverified", "Test the saved connection before selecting it in a conversation."),
                    "network.badge.shield.half.filled", .orange)
        case .checking:
            return (macSettingsText("mac.settings.host.status.checking", "Verifying connection…"),
                    macSettingsText("mac.settings.host.detail.checking", "Checking Nola Server identity, authentication, and protocol compatibility."),
                    "network", MacDesignColor.brand)
        case .connected(let report):
            return (macSettingsText("mac.settings.host.status.connected", "Connected"), "\(report.displayName) · \(report.origin)", "checkmark.circle.fill", .green)
        case .failed(let message):
            return (macSettingsText("mac.settings.host.status.failed", "Connection failed"), message, "exclamationmark.triangle.fill", .red)
        }
    }
    private var hostStatusTitle: String { hostStatusMeta.title }
    private var hostStatusDetail: String { hostStatusMeta.detail }
    private var hostStatusSymbol: String { hostStatusMeta.symbol }
    private var hostStatusColor: Color { hostStatusMeta.color }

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
        case .unverified where !hasUnsavedHostChanges && hasSavedHostToken, .connected: macSettingsText("mac.settings.host.verify_again", "Verify Again")
        case .failed: macSettingsText("mac.settings.host.retry", "Retry Connection")
        default: macSettingsText("mac.settings.host.save_verify", "Save & Verify")
        }
    }

    private var hostConnectionStatusCard: some View {
        HStack(alignment: .top, spacing: 12) {
            ZStack {
                Circle().fill(hostStatusColor.opacity(0.12))
                if checkingHost { ProgressView().controlSize(.small) }
                else { Image(systemName: hostStatusSymbol).font(.system(size: 14, weight: .semibold)).foregroundStyle(hostStatusColor) }
            }.frame(width: 32, height: 32)
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 6) {
                    Text(hostStatusTitle).font(.callout.weight(.semibold))
                        .accessibilityIdentifier(hostConnectionState == .unverified && hasUnsavedHostChanges ? "mac.host.status.unsaved" : "mac.host.status")
                    if case .connected = hostConnectionState, let activeURL = savedHostURL ?? AppleHostConnectionSetup.endpoint(hostURL) {
                        macTransportModeBadge(for: activeURL)
                    }
                }
                Text(hostStatusDetail).font(.caption).foregroundStyle(.secondary).textSelection(.enabled)
            }
            Spacer(minLength: 8)
        }.padding(.vertical, 2)
    }

    @ViewBuilder private func macTransportModeBadge(for url: URL) -> some View {
        let isTailcat: Bool = { if case .tailcat = NolaTailcatTransport.currentTransportMode(for: url) { return true }; return false }()
        Label(isTailcat ? macSettingsText("mac.settings.host.transport.tailcat", "Tailcat") : macSettingsText("mac.settings.host.transport.direct", "Direct"),
              systemImage: isTailcat ? "point.3.connected.trianglepath.dotted" : "network")
            .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
            .padding(.horizontal, 7).padding(.vertical, 2)
            .background(MacDesignColor.subtleFill, in: Capsule())
            .overlay(Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5))
            .accessibilityIdentifier("mac.host.transportBadge")
    }

    private var managedServerStatusColor: Color {
        switch managedServer.state { case .stopped: .secondary; case .starting: MacDesignColor.brand; case .ready: .green; case .failed: .red }
    }
    private var managedServerStatusTitle: String {
        switch managedServer.state {
        case .stopped: macSettingsText("mac.settings.server.stopped", "Server is stopped")
        case .starting: macSettingsText("mac.settings.server.starting", "Starting Nola Server…")
        case .ready: macSettingsText("mac.settings.server.ready", "Nola Server is ready")
        case .failed: macSettingsText("mac.settings.server.failed", "Nola Server could not start")
        }
    }

    private var managedServerControlCard: some View {
        VStack(alignment: .leading, spacing: 12) {
            Toggle(macSettingsText("mac.settings.server.toggle", "Share this Mac as a Nola Server"),
                   isOn: Binding(get: { managedServerEnabled }, set: { enabled in
                       managedServerEnabled = enabled
                       if enabled { Task { guard managedServerEnabled else { return }; await managedServer.start() } }
                       else { managedServer.stop() }
                   }))
                .font(.callout.weight(.semibold)).toggleStyle(.macSwitch).accessibilityIdentifier("mac.server.sharing")

            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    Circle().fill(managedServerStatusColor.opacity(0.12))
                    if case .starting = managedServer.state { ProgressView().controlSize(.small) }
                    else { Image(systemName: managedServer.state.isRunning ? "checkmark.circle.fill" : "server.rack").font(.system(size: 14, weight: .semibold)).foregroundStyle(managedServerStatusColor) }
                }.frame(width: 32, height: 32)
                VStack(alignment: .leading, spacing: 4) {
                    Text(managedServerStatusTitle).font(.callout.weight(.semibold)).contentTransition(.opacity)
                    switch managedServer.state {
                    case .ready(let info):
                        HStack(spacing: 6) {
                            Text(info.origin.absoluteString).font(.system(.caption, design: .monospaced)).textSelection(.enabled)
                            if info.tailcatIngressActive {
                                Label(macSettingsText("mac.settings.server.tailcat.active", "Tailcat"), systemImage: "point.3.connected.trianglepath.dotted")
                                    .font(.caption2.weight(.medium)).foregroundStyle(.secondary)
                                    .padding(.horizontal, 7).padding(.vertical, 2)
                                    .background(MacDesignColor.subtleFill, in: Capsule())
                                    .overlay(Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5))
                                    .accessibilityIdentifier("mac.server.tailcatActiveBadge")
                            }
                        }
                        if info.canConnectDirectly {
                            MacHostAccessTokenRow(info: info,
                                copied: serverCopyFeedback == macSettingsText("mac.settings.server.token_copied", "Access token copied")) {
                                guard case .ready(let current) = managedServer.state, current == info else { return }
                                copyServerValue(info.accessToken, feedback: macSettingsText("mac.settings.server.token_copied", "Access token copied"))
                            }
                        }
                        Label(workerLabel("connectClient"), systemImage: "iphone")
                            .font(.callout.weight(.medium)).padding(.top, 7)
                        HStack(spacing: 8) {
                            if let setup = info.connectionSetupText {
                                Button { copyServerValue(setup, feedback: macSettingsText("mac.settings.server.setup_copied", "Connection setup copied")) } label: {
                                    Label(macSettingsText("mac.settings.server.copy_setup", "Copy Connection Setup"), systemImage: "doc.on.doc")
                                }.buttonStyle(MacActionButtonStyle()).accessibilityIdentifier("mac.server.copySetup")
                            }
                            Menu(macSettingsText("mac.settings.server.manual_copy", "Copy separately")) {
                                Button(macSettingsText("mac.settings.server.copy_address", "Copy Address")) { copyServerValue(info.origin.absoluteString, feedback: macSettingsText("mac.settings.server.address_copied", "Address copied")) }
                                Button(macSettingsText("mac.settings.server.copy_token", "Copy Access Token")) { copyServerValue(info.accessToken, feedback: macSettingsText("mac.settings.server.token_copied", "Access token copied")) }
                            }.fixedSize()
                            if let serverCopyFeedback {
                                Text(serverCopyFeedback).font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        .task(id: serverCopyRevision) {
                            guard serverCopyFeedback != nil else { return }
                            do { try await Task.sleep(for: .seconds(1.8)) } catch { return }
                            withAnimation(MacDesignTokens.Motion.reveal) { serverCopyFeedback = nil }
                        }.onDisappear { serverCopyFeedback = nil }
                        Label(workerLabel("shareTasks"), systemImage: "desktopcomputer")
                            .font(.callout.weight(.medium)).padding(.top, 9)
                        HStack(spacing: 12) {
                            Button {
                                MacMainChatNavigationHandoff.openConnectionsTabInMainWorkspace(section: .workerPairing, openWindow: openWindow, closeCallerSettingsWindow: !skipsAutomaticHostVerification)
                            } label: {
                                Label(workerLabel("deviceSetup"), systemImage: "plus.rectangle.on.rectangle")
                            }
                            .buttonStyle(.nolaProminent)
                            .accessibilityIdentifier("worker.pair.open")

                            Button {
                                MacMainChatNavigationHandoff.openDeviceTasksTabInMainWorkspace(openWindow: openWindow, closeCallerSettingsWindow: !skipsAutomaticHostVerification)
                            } label: {
                                Label(workerLabel("manageTasks"), systemImage: "arrow.up.right.square")
                            }
                            .buttonStyle(MacActionButtonStyle())
                            .accessibilityIdentifier("worker.verify.openTab")
                        }
                    case .failed(let message):
                        Text(message).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Button(macSettingsText("mac.settings.server.retry", "Try Again")) {
                            managedServerEnabled = true; UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey); Task { await managedServer.start() }
                        }.buttonStyle(MacActionButtonStyle()).controlSize(.small)
                    default:
                        Text(macSettingsText("mac.settings.server.detail", "Other Nola clients can use the models, tools, Skills, MCP servers, and data sources configured for this Nola Server."))
                            .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        Text(workerLabel("shareFirst")).font(.caption).foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer(minLength: 8)
            }.animation(MacDesignTokens.Motion.reveal, value: managedServer.state)

            if managedServerPermissionModeIsEditable {
                Picker(macSettingsText("mac.settings.server.permission_mode", "Server permission mode"), selection: $managedServerPermissionProfile) {
                    ForEach(ApplePermissionMode.allCases) { mode in Text(mode.title).tag(mode.rawValue) }
                }.pickerStyle(.segmented)
            } else if let mode = managedServerPermissionMode {
                LabeledContent(macSettingsText("mac.settings.server.permission_mode", "Server permission mode")) { Label(mode.title, systemImage: "shield").foregroundStyle(.primary) }
            }
            Text(managedServerPermissionMode?.detail ?? String(localized: "Invalid permission configuration. Select a valid permission mode before starting."))
                .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            Label(macSettingsText("mac.settings.server.security", "Use only on a trusted private network or behind HTTPS. Keep the access token private."), systemImage: "lock.shield")
                .font(.caption).foregroundStyle(.secondary)
            managedServerTailcatSection
            if case .ready(let info) = managedServer.state {
                Divider()
                MacServerWorkspaceSettings(info: info).id(info.hostID)
                Divider()
                MacServerRelaySettingsLauncherCard {
                    MacMainChatNavigationHandoff.openConnectionsTabInMainWorkspace(section: .sharing, openWindow: openWindow, closeCallerSettingsWindow: !skipsAutomaticHostVerification)
                }
            }
        }
        .padding(.vertical, 4)
    }

    private var managedServerTailcatSection: some View {
        let hasCustomTailcatOverride = !managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            || !managedServerTailcatHelperSHA256.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        return VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Toggle(macSettingsText("mac.settings.server.tailcat.title", "Tailcat Remote Tunnel"), isOn: $managedServerTailcatEnabled)
                    .font(.callout).toggleStyle(.macSwitch).disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.enable")
                if case .ready(let info) = managedServer.state, info.tailcatIngressActive {
                    capsuleBadge(macSettingsText("mac.settings.server.tailcat.badge_on", "Active"), weight: .medium)
                }
            }
            if let managedServerTailcatError {
                Text(managedServerTailcatError).font(.caption).foregroundStyle(MacDesignColor.danger)
            } else if case .ready(let info) = managedServer.state, info.tailcatIngressActive {
                Label(macSettingsText("mac.settings.server.tailcat.status_active", "Tailcat remote tunnel is active."), systemImage: "checkmark.circle").font(.caption).foregroundStyle(.secondary)
            } else if MacManagedTailcatConfiguration.bundledHelperURL() != nil && managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                Text(macSettingsText("mac.settings.server.tailcat.bundled_note", "Uses the built-in nola-tailcat helper to accept encrypted remote tunnel connections without manual setup. Stop the server to change."))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            } else {
                Text(macSettingsText("mac.settings.server.tailcat.note", "Optional. Accepts encrypted remote tunnel connections via a verified Tailcat helper. Stop the server to edit settings."))
                    .font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            }
            if MacManagedTailcatConfiguration.bundledHelperURL() == nil || hasCustomTailcatOverride {
                DisclosureGroup(macSettingsText("mac.settings.server.tailcat.advanced", "Advanced: Custom Tailcat Helper")) {
                    VStack(alignment: .leading, spacing: 10) {
                        VStack(alignment: .leading, spacing: 5) {
                            Text(macSettingsText("mac.settings.server.tailcat.helper_path", "Helper executable path")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                TextField(macSettingsText("mac.settings.server.tailcat.helper_path", "Helper executable path"), text: $managedServerTailcatHelperPath, prompt: Text(macSettingsText("mac.settings.server.tailcat.helper_placeholder", "/path/to/nola-tailcat")))
                                    .labelsHidden().font(.system(.caption, design: .monospaced)).textFieldStyle(.roundedBorder)
                                    .disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.helperPath")
                                Button(macSettingsText("mac.settings.server.tailcat.choose", "Choose…")) { chooseTailcatHelperBinary() }
                                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                                    .disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.choose")
                            }
                        }
                        VStack(alignment: .leading, spacing: 5) {
                            Text(macSettingsText("mac.settings.server.tailcat.sha256", "Helper SHA-256")).font(.caption.weight(.medium)).foregroundStyle(.secondary)
                            HStack(spacing: 8) {
                                TextField(macSettingsText("mac.settings.server.tailcat.sha256", "Helper SHA-256"), text: $managedServerTailcatHelperSHA256, prompt: Text(macSettingsText("mac.settings.server.tailcat.sha256_placeholder", "64-character lowercase hex digest")))
                                    .labelsHidden().font(.system(.caption, design: .monospaced)).textFieldStyle(.roundedBorder)
                                    .disabled(!managedServerPermissionModeIsEditable).accessibilityIdentifier("mac.server.tailcat.sha256")
                                Button(macSettingsText("mac.settings.server.tailcat.compute", "Compute SHA-256")) { computeTailcatHelperSHA256() }
                                    .buttonStyle(MacActionButtonStyle()).controlSize(.small)
                                    .disabled(!managedServerPermissionModeIsEditable || managedServerTailcatHelperPath.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                                if hasCustomTailcatOverride {
                                    Button(macSettingsText("mac.settings.server.tailcat.clear", "Use Built-in")) {
                                        managedServerTailcatHelperPath = ""; managedServerTailcatHelperSHA256 = ""; managedServerTailcatError = nil
                                    }.buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(!managedServerPermissionModeIsEditable)
                                }
                            }
                        }
                    }.padding(.top, 6)
                }.font(.caption).foregroundStyle(.secondary)
            }
        }.disclosureGroupStyle(MacRowDisclosureStyle()).font(.callout)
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

    private var managedServerPermissionMode: ApplePermissionMode? {
        ApplePermissionMode(rawValue: managedServerPermissionProfile)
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

    private func reloadPreferences() {
        MacAssistantPreferences.invalidateCache()
        sendShortcut = MacAssistantPreferences.sendShortcut
        initialSection = MacAssistantPreferences.initialSection
        defaultExecutionBackend = MacAssistantPreferences.defaultExecutionBackend
        defaultReasoningEffort = MacAssistantPreferences.defaultReasoningEffort
        defaultResponseStyle = MacAssistantPreferences.defaultResponseStyle
        hooksEnabled = MacAssistantPreferences.hooksEnabled
        pluginHooksEnabled = MacAssistantPreferences.pluginHooksEnabled
        externalAgentMcpBridgeEnabled = MacAssistantPreferences.externalAgentMcpBridgeEnabled
        userHooks = MacHooksStore.loadUserHooks()
        // Text being typed is saved a moment later, so it stays.
        if userPreferencesSaveTask == nil { userPreferences = MacAssistantPreferences.userPreferences }
        Task { await MacConversationPreferences.shared.refresh(includeCompaction: true) }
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
                    Text(error).font(.caption2).foregroundStyle(MacDesignColor.danger)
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
                            if let feedback = hostModelSwitchFeedback { Text(feedback).font(.caption2).foregroundStyle(MacDesignColor.success) }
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
                            if isScratch { capsuleBadge(String(localized: "Sandbox"), foreground: MacDesignColor.warning, background: MacDesignColor.warning.opacity(0.14)) }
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
                                Image(systemName: "exclamationmark.triangle.fill").font(.caption2).foregroundStyle(MacDesignColor.warning)
                                Text(String(localized: "Sandbox directory notice: temporary sandbox files are not synced across hosts."))
                                    .font(.caption2).foregroundStyle(MacDesignColor.warning)
                            }
                            .padding(.horizontal, 8).padding(.vertical, 5)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .background(MacDesignColor.warning.opacity(0.10), in: RoundedRectangle(cornerRadius: 6))
                        }

                        if let feedback = workspaceSwitchFeedback {
                            Label(feedback, systemImage: "checkmark.circle.fill").font(.caption2).foregroundStyle(MacDesignColor.success)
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
                        Circle().fill(isOnline ? MacDesignColor.success : Color.secondary.opacity(0.6)).frame(width: 6, height: 6)
                        if isOnline {
                            Text(latency.map { "\(String(localized: "Online")) · \($0)ms · \(transport)" } ?? "\(String(localized: "Online")) · \(transport)")
                                .font(.caption2).foregroundStyle(MacDesignColor.success)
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
                    Text(error).font(.caption).foregroundStyle(MacDesignColor.danger)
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
                            if isScratch { capsuleBadge(String(localized: "Sandbox"), foreground: MacDesignColor.warning, background: MacDesignColor.warning.opacity(0.12)) }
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
                    Label(feedback, systemImage: "checkmark.circle.fill").font(.caption).foregroundStyle(MacDesignColor.success)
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
                iconBadge("message.badge.waveform", color: managedServer.state.isRunning ? .green : .secondary, size: 30, fontSize: 15, radius: 9)
                VStack(alignment: .leading, spacing: 3) {
                    Text(macSettingsText("mac.settings.messaging.title", "Messaging channels")).font(.callout.weight(.semibold))
                    switch managedServer.state {
                    case .ready(let info):
                        Text(macL9(["本地 Nola Server 运行中 · \(info.origin.absoluteString)", "本機 Nola Server 執行中 · \(info.origin.absoluteString)", "Local Nola Server running · \(info.origin.absoluteString)", "ローカル Nola Server 実行中 · \(info.origin.absoluteString)", "로컬 Nola Server 실행 중 · \(info.origin.absoluteString)", "Lokaler Nola Server aktiv · \(info.origin.absoluteString)", "Nola Server local en ejecución · \(info.origin.absoluteString)", "Nola Server local actif · \(info.origin.absoluteString)", "Локальный Nola Server запущен · \(info.origin.absoluteString)", "Servidor local do Nola em execução · \(info.origin.absoluteString)", "خادم Nola المحلي قيد التشغيل · \(info.origin.absoluteString)", "Server locale Nola in esecuzione · \(info.origin.absoluteString)", "स्थानीय Nola सर्वर चल रहा है · \(info.origin.absoluteString)", "Server Nola lokal berjalan · \(info.origin.absoluteString)"])).font(.caption).foregroundStyle(.secondary)
                    case .starting:
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text(macL9(["正在启动本地 Nola Server…", "正在啟動本機 Nola Server…", "Starting local Nola Server…", "ローカル Nola Server を起動しています…", "로컬 Nola Server를 시작하는 중…", "Lokaler Nola Server wird gestartet…", "Iniciando Nola Server local…", "Démarrage du Nola Server local…", "Запуск локального Nola Server…", "Iniciando Nola Server local…", "جارٍ بدء خادم Nola Server المحلي…", "Avvio del Nola Server locale…", "स्थानीय Nola Server शुरू हो रहा है…", "Memulai Nola Server lokal…"])).font(.caption).foregroundStyle(.secondary)
                        }
                    case .failed(let message):
                        Text(message).font(.caption).foregroundStyle(MacDesignColor.danger).fixedSize(horizontal: false, vertical: true)
                    case .stopped:
                        Text(macL9(["启动本地 Nola Server（或连接远程主机）后即可配置和管理消息渠道。", "啟動本機 Nola Server（或連線遠端主機）後即可設定與管理訊息管道。", "Start the local Nola Server (or connect a remote host) to configure and manage messaging channels.", "ローカル Nola Server を起動（またはリモートホストへ接続）するとメッセージチャネルを設定できます。", "로컬 Nola Server를 시작하거나 원격 호스트에 연결하면 메시징 채널을 구성할 수 있습니다.", "Starten Sie den lokalen Nola Server (oder verbinden Sie einen Remote-Host), um Nachrichtenkanäle zu konfigurieren.", "Inicia el Nola Server local (o conecta un host remoto) para configurar y administrar los canales de mensajería.", "Démarrez le Nola Server local (ou connectez un hôte distant) pour configurer les canaux de messagerie.", "Запустите локальный Nola Server (или подключите удалённый хост), чтобы настроить каналы сообщений.", "Inicie o Nola Server local (ou conecte-se a um host remoto) para configurar e gerenciar canais de mensagens.", "شغّل خادم Nola المحلي (أو اتصل بمضيف بعيد) لتهيئة قنوات المراسلة وإدارتها.", "Avvia il Nola Server locale (o connettiti a un host remoto) per configurare e gestire i canali di messaggistica.", "मैसेजिंग चैनल कॉन्फ़िगर और प्रबंधित करने के लिए स्थानीय Nola Server शुरू करें (या किसी रिमोट Host से कनेक्ट करें)।", "Jalankan Nola Server lokal (atau hubungkan ke host jarak jauh) untuk mengonfigurasi dan mengelola saluran perpesanan."])).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                    Text(macSettingsText("mac.settings.messaging.providers", "Telegram · Feishu / Lark · WeChat iLink · WeCom")).font(.caption2.weight(.medium)).foregroundStyle(MacDesignColor.brand)
                }
                Spacer(minLength: 12)
                switch managedServer.state {
                case .ready:
                    Button { isShowingMessagingChannelsSheet = true } label: {
                        Text(macL9(["管理消息渠道", "管理訊息管道", "Configure", "チャネルを管理", "채널 관리", "Kanäle verwalten", "Configurar", "Configurer", "Настроить", "Configurar", "إعداد", "Configura", "कॉन्फ़िगर करें", "Konfigurasikan"]))
                    }.buttonStyle(.nolaProminent)
                case .starting: ProgressView().controlSize(.small)
                case .stopped, .failed:
                    Button {
                        managedServerEnabled = true; UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey); Task { await managedServer.start() }
                    } label: {
                        Label(macL9(["启动本地 Nola Server", "啟動本機 Nola Server", "Start Local Nola Server", "ローカル Nola Server を起動", "로컬 Nola Server 시작", "Lokalen Nola Server starten", "Iniciar Nola Server local", "Démarrer le Nola Server local", "Запустить локальный Nola Server", "Iniciar servidor Nola local", "بدء خادم Nola المحلي", "Avvia server Nola locale", "स्थानीय Nola सर्वर शुरू करें", "Mulai Server Nola Lokal"]), systemImage: "play.fill")
                    }.buttonStyle(.nolaProminent)
                }
            }.animation(MacDesignTokens.Motion.reveal, value: managedServer.state)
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

    private func scheduleUserPreferencesSave(_ value: String) {
        userPreferencesSaveTask?.cancel()
        userPreferencesSaveTask = Task { @MainActor in
            try? await Task.sleep(for: .milliseconds(1_000))
            guard !Task.isCancelled else { return }
            userPreferencesSaveTask = nil
            MacAssistantPreferences.setUserPreferences(value)
        }
    }

    private func flushUserPreferencesSave() {
        guard userPreferencesSaveTask != nil else { return }
        userPreferencesSaveTask?.cancel()
        userPreferencesSaveTask = nil
        MacAssistantPreferences.setUserPreferences(userPreferences)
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
        guard hostConfigurationStore.selectActiveHost(id: host.id) else {
            hostConnectionState = .failed(String(localized: "mac.settings.host.invalid"))
            return
        }
        isAddingNewHost = false
        newHostDisplayName = ""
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
        guard hostConfigurationStore.removeHost(id: host.id) else {
            hostConnectionState = .failed(String(localized: "error.storage.save_failed"))
            return
        }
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
                    VStack(alignment: .leading, spacing: MacDesignTokens.Spacing.xxs) {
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
                    isOn: MacConversationPreferences.shared.grouped.binding(in: MacApplicationPort.shared, completion: directoryPreferenceSaved)
                )
                .disabled(!MacConversationPreferences.shared.grouped.canEdit)
                .toggleStyle(.macSwitch)
                Picker(
                    macSettingsText("mac.settings.conversations.auto_archive", "Auto-archive inactive conversations"),
                    selection: MacConversationPreferences.shared.days.binding(in: MacApplicationPort.shared, completion: directoryPreferenceSaved)
                ) {
                    Text(macSettingsText("mac.settings.conversations.auto_archive_off", "Never")).tag(0)
                    ForEach(CorePresentationPolicy.archiveChoices(including: conversationAutoArchiveDays).dropFirst(), id: \.self) { days in
                        Text(String(format: macSettingsText("mac.settings.conversations.auto_archive_days", "After %d days without user input"), days)).tag(days)
                    }
                }
                .disabled(!MacConversationPreferences.shared.days.canEdit)
                .accessibilityIdentifier("settings.conversations.autoArchive")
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
                    ForEach(NolaExternalAgent.all) { Text(verbatim: $0.name).tag($0.id) }
                }
                Toggle(isOn: persistedBinding($externalAgentMcpBridgeEnabled) { MacAssistantPreferences.setExternalAgentMcpBridgeEnabled($0) }) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(macL9([
                            "允许外部代理调用 Nola 工具",
                            "允許外部代理呼叫 Nola 工具",
                            "Allow external agents to use Nola tools",
                            "外部エージェントに Nola ツールを許可",
                            "외부 에이전트의 Nola 도구 사용 허용",
                            "Externen Agenten Nola-Tools erlauben",
                            "Permitir que agentes externos usen herramientas de Nola",
                            "Autoriser les agents externes à utiliser les outils Nola",
                            "Разрешить внешним агентам инструменты Nola", "Permitir que agentes externos usem ferramentas do Nola", "السماح للوكلاء الخارجيين باستخدام أدوات Nola", "Consenti agli agenti esterni di usare gli strumenti di Nola", "बाहरी एजेंटों को Nola टूल्स का उपयोग करने की अनुमति दें", "Izinkan agen eksternal menggunakan alat Nola",
                        ]))
                        Text(macL9([
                            "开启后，所有外部 CLI 代理将自动挂载本地 Nola MCP 桥接，可调用自动化定时提醒、长期记忆、数据源、浏览器、日历/提醒/备忘录及已配置的第三方 MCP 工具。",
                            "開啟後，所有外部 CLI 代理將自動掛載本地 Nola MCP 橋接，可呼叫自動化定時提醒、長期記憶、資料來源、瀏覽器、行事曆/提醒/備忘錄及已設定的第三方 MCP 工具。",
                            "When enabled, all external CLI agents automatically connect to the local Nola MCP bridge for automations, memory, data sources, browser, Calendar/Reminders/Notes, and configured third-party MCP tools.",
                            "有効にすると、すべての外部 CLI エージェントがローカルの Nola MCP ブリッジに自動接続し、自動化・記憶・データソース・ブラウザ・カレンダー/リマインダー/メモやサードパーティ MCP ツールを利用できます。",
                            "활성화하면 모든 외부 CLI 에이전트가 로컬 Nola MCP 브리지에 자동 연결되어 자동화, 장기 기억, 데이터 소스, 브라우저, 캘린더/미리 알림/메모 및 구성된 서드파티 MCP 도구를 사용할 수 있습니다.",
                            "Wenn aktiviert, verbinden sich alle externen CLI-Agenten automatisch mit der lokalen Nola-MCP-Brücke für Automationen, Speicher, Datenquellen, Browser, Kalender/Erinnerungen/Notizen und konfigurierte MCP-Tools.",
                            "Al activarse, todos los agentes CLI externos se conectan automáticamente al puente MCP local de Nola para automatizaciones, memoria, fuentes de datos, navegador, Calendario/Recordatorios/Notas y herramientas MCP configuradas.",
                            "Si activé, tous les agents CLI externes se connectent automatiquement au pont MCP local de Nola pour les automatisations, la mémoire, les sources de données, le navigateur, Calendrier/Rappels/Notes et les outils MCP configurés.",
                            "При включении все внешние CLI-агенты автоматически подключаются к локальному MCP-мосту Nola для автоматизаций, памяти, источников данных, браузера, Календаря/Напоминаний/Заметок и сторонних MCP-инструментов.", "Quando ativado, todos os agentes CLI externos se conectam automaticamente à ponte local Nola MCP para automações, memória, fontes de dados, navegador, Calendário/Lembretes/Notas e ferramentas MCP de terceiros configuradas.", "عند التمكين، تتصل جميع وكلاء CLI الخارجيين تلقائياً بجسر Nola MCP المحلي للأتمتة والذاكرة ومصادر البيانات والمتصفح والتقويم/التذكيرات/الملاحظات وأدوات MCP الخارجية المُكوّنة.", "Quando abilitato, tutti gli agenti CLI esterni si connettono automaticamente al bridge locale Nola MCP per automazioni, memoria, origini dati, browser, Calendario/Promemoria/Note e strumenti MCP di terze parti configurati.", "सक्षम होने पर, सभी बाहरी CLI एजेंट स्वचालित रूप से ऑटोमेशन, मेमोरी, डेटा स्रोत, ब्राउज़र, कैलेंडर/रिमाइंडर/नोट्स और कॉन्फ़िगर किए गए तृतीय-पक्ष MCP टूल्स के लिए लोकल Nola MCP ब्रिज से जुड़ जाते हैं।", "Saat diaktifkan, semua agen CLI eksternal otomatis terhubung ke bridge Nola MCP lokal untuk automasi, memori, sumber data, browser, Kalender/Pengingat/Catatan, serta alat MCP pihak ketiga yang dikonfigurasi.",
                        ])).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.toggleStyle(.macSwitch).accessibilityIdentifier("settings.agent.external_agent_mcp_bridge_enabled")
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
                       selection: MacConversationPreferences.shared.compaction.binding(in: MacApplicationPort.shared, completion: directoryPreferenceSaved)) {
                    ForEach(CorePresentationPolicy.compactionChoices(including: autoCompactTriggerPercent), id: \.self) { pct in
                        Text(verbatim: "\(pct)%").tag(pct)
                    }
                }
                .disabled(!MacConversationPreferences.shared.compaction.canEdit)
                .accessibilityIdentifier("settings.agent.compaction")
            }
            Section(macSettingsText("mac.settings.section.long_term_memory", "Long-term Memory")) {
                VStack(alignment: .leading, spacing: 7) {
                    Text(macSettingsText("mac.settings.agent.user_preferences", "User preferences"))
                        .font(.callout.weight(.medium))
                    MacInspectorDocumentEditor(
                        text: Binding(
                            get: { userPreferences },
                            set: { newValue in
                                guard userPreferences != newValue else { return }
                                userPreferences = newValue
                                scheduleUserPreferencesSave(newValue)
                            }
                        ),
                        placeholder: macSettingsText("mac.settings.agent.user_preferences", "User preferences"),
                        minHeight: 120,
                        fontSize: 13,
                        onFocusChange: { focused in
                            if !focused {
                                flushUserPreferencesSave()
                            }
                        }
                    )
                    .accessibilityLabel(macSettingsText("mac.settings.agent.user_preferences", "User preferences"))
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
                        Image(systemName: "chevron.forward")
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

        case .connections, .permissions, .data, .about: EmptyView()

        case .hooks:
            Section {
                Toggle(isOn: persistedBinding($hooksEnabled) { MacAssistantPreferences.setHooksEnabled($0) }) {
                    VStack(alignment: .leading, spacing: 3) {
                        Text(macL9(["启用生命周期 Hook", "啟用生命週期 Hook", "Enable lifecycle hooks", "ライフサイクル Hook を有効にする", "라이프사이클 Hook 활성화", "Lebenszyklus-Hooks aktivieren", "Activar hooks de ciclo de vida", "Activer les hooks de cycle de vie", "Включить хуки жизненного цикла", "Ativar hooks de ciclo de vida", "تفعيل خطافات دورة الحياة", "Attiva hook del ciclo di vita", "लाइफसाइकल हुक सक्षम करें", "Aktifkan hook siklus hidup"]))
                        Text(macL9(["允许在工具调用前后及会话起止时执行 ~/.nola/hooks.json 与受信任工作区的 .nola/hooks.json。默认关闭以保障安全。", "允許執行 ~/.nola/hooks.json 與受信任工作區的 .nola/hooks.json。預設關閉以保障安全。", "Run hooks from ~/.nola/hooks.json and trusted workspace .nola/hooks.json on PreToolUse, PostToolUse, SessionStart, and Stop. Off by default.", "~/.nola/hooks.json および信頼されたワークスペースの Hook を実行します（既定オフ）。", "~/.nola/hooks.json 및 신뢰된 작업 공간의 Hook을 실행합니다. 기본적으로 꺼져 있습니다.", "Führt Hooks aus ~/.nola/hooks.json und vertrauenswürdigen Workspaces aus. Standardmäßig deaktiviert.", "Ejecuta hooks de ~/.nola/hooks.json y espacios de trabajo de confianza. Desactivado por defecto.", "Exécute les hooks de ~/.nola/hooks.json et des espaces de travail approuvés. Désactivé par défaut.", "Выполняет хуки из ~/.nola/hooks.json и доверенных рабочих пространств. По умолчанию выключено.", "Execute hooks de ~/.nola/hooks.json e do arquivo confiável .nola/hooks.json do espaço de trabalho em PreToolUse, PostToolUse, SessionStart e Stop. Desativado por padrão.", "تشغيل الخطافات من ~/.nola/hooks.json و.nola/hooks.json في مساحة العمل الموثوقة عند PreToolUse وPostToolUse وSessionStart وStop. معطّل افتراضيًا.", "Esegui gli hook da ~/.nola/hooks.json e da .nola/hooks.json dell'area di lavoro attendibile su PreToolUse, PostToolUse, SessionStart e Stop. Disattivato per impostazione predefinita.", "PreToolUse, PostToolUse, SessionStart और Stop पर ~/.nola/hooks.json और विश्वसनीय वर्कस्पेस .nola/hooks.json से हुक चलाएँ। डिफ़ॉल्ट रूप से बंद।", "Jalankan hook dari ~/.nola/hooks.json dan .nola/hooks.json ruang kerja tepercaya pada PreToolUse, PostToolUse, SessionStart, dan Stop. Nonaktif secara default."])).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                    }
                }.toggleStyle(.macSwitch).accessibilityIdentifier("settings.agent.hooks_enabled")
                if hooksEnabled {
                    Toggle(isOn: persistedBinding($pluginHooksEnabled) { MacAssistantPreferences.setPluginHooksEnabled($0) }) {
                        VStack(alignment: .leading, spacing: 3) {
                            Text(macL9(["允许已安装插件的 Hook", "允許已安裝外掛的 Hook", "Allow hooks from installed plugins", "インストール済みプラグインの Hook を許可", "설치된 플러그인의 Hook 허용", "Hooks installierter Plugins erlauben", "Permitir hooks de complementos instalados", "Autoriser les hooks des plugins installés", "Разрешить хуки установленных плагинов", "Permitir hooks de plugins instalados", "السماح بالخطافات من الإضافات المثبّتة", "Consenti hook dai plugin installati", "इंस्टॉल किए गए प्लगइन्स से हुक्स की अनुमति दें", "Izinkan hook dari plugin terpasang"]))
                            Text(macL9(["开启后，已启用的插件目录中的 hooks.json 也会随生命周期事件触发。", "開啟後，已啟用外掛目錄中的 hooks.json 也會隨事件觸發。", "When enabled, hooks.json shipped inside enabled plugins will also run on lifecycle events.", "有効にすると、有効なプラグイン内の hooks.json も実行されます。", "활성화하면 사용 중인 플러그인의 hooks.json도 함께 실행됩니다.", "Wenn aktiviert, werden auch hooks.json aus aktivierten Plugins ausgeführt.", "Al activarse, también se ejecutarán los hooks.json de complementos habilitados.", "Si activé, les hooks.json des plugins activés seront également exécutés.", "При включении также будут выполняться hooks.json из включённых плагинов.", "Quando ativado, o hooks.json incluído nos plugins ativados também será executado em eventos do ciclo de vida.", "عند التمكين، ستعمل ملفات hooks.json المضمّنة داخل الإضافات الممكّنة أيضًا عند أحداث دورة الحياة.", "Se abilitato, anche i file hooks.json inclusi nei plugin abilitati verranno eseguiti agli eventi del ciclo di vita.", "सक्षम होने पर, सक्षम प्लगइन्स के अंदर मौजूद hooks.json भी लाइफसाइकल इवेंट्स पर चलेंगे।", "Saat diaktifkan, hooks.json yang disertakan dalam plugin aktif juga akan berjalan pada peristiwa siklus hidup."])).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
                        }
                    }.toggleStyle(.macSwitch).accessibilityIdentifier("settings.agent.plugin_hooks_enabled")
                        .transition(.opacity.combined(with: .move(edge: .top)))
                }
            }
            .animation(.spring(response: 0.24, dampingFraction: 0.86), value: hooksEnabled)
            Section {
                if userHooks.isEmpty {
                    Text(macL9(["暂无自定义 Hook，可在下方添加或导入 JSON。", "尚無自訂 Hook，可在下方新增或匯入 JSON。", "No custom hooks yet. Add one below or import JSON.", "カスタム Hook はまだありません。下から追加または JSON をインポートしてください。", "사용자 지정 Hook이 없습니다. 아래에서 추가하거나 JSON을 가져오세요.", "Noch keine eigenen Hooks. Unten hinzufügen oder JSON importieren.", "Aún no hay hooks personalizados. Añade uno o importa JSON.", "Aucun hook personnalisé. Ajoutez-en un ou importez un JSON.", "Пользовательских хуков пока нет. Добавьте ниже или импортируйте JSON.", "Ainda não há hooks personalizados. Adicione um abaixo ou importe JSON.", "لا توجد خطافات مخصصة بعد. أضف واحدًا أدناه أو استورد JSON.", "Nessun hook personalizzato. Aggiungine uno sotto o importa JSON.", "अभी तक कोई कस्टम हुक नहीं है। नीचे एक जोड़ें या JSON आयात करें।", "Belum ada hook kustom. Tambahkan di bawah atau impor JSON."])).font(.callout).foregroundStyle(.secondary)
                } else {
                    let hookRows = userHooks.enumerated().map { (id: "\($0.offset):\($0.element.event):\($0.element.matcher):\($0.element.command)", hook: $0.element) }
                    ForEach(hookRows, id: \.id) { row in
                        let hook = row.hook
                        HStack(spacing: 10) {
                            Text(verbatim: hook.event).font(.caption2.weight(.semibold)).padding(.horizontal, 7).padding(.vertical, 2.5).background(Color.accentColor.opacity(0.12), in: Capsule())
                            Text(verbatim: hook.matcher).font(.callout.monospaced()).foregroundStyle(.secondary)
                            Text(verbatim: hook.command).font(.callout.monospaced()).lineLimit(1).truncationMode(.middle)
                            Spacer(minLength: 8)
                            Button(role: .destructive) {
                                pendingDeleteHook = hook
                            } label: { Image(systemName: "trash").font(.callout) }
                                .buttonStyle(.plain)
                                .foregroundStyle(.secondary)
                                .help(String(localized: "Delete"))
                                .accessibilityLabel(String(localized: "Delete"))
                        }.padding(.vertical, 2)
                    }
                    .confirmationDialog(
                        macL9(["删除该 Hook？", "刪除此 Hook？", "Delete this hook?", "この Hook を削除しますか？", "이 Hook을 삭제할까요?", "Diesen Hook löschen?", "¿Eliminar este hook?", "Supprimer ce hook ?", "Удалить этот хук?", "Excluir este hook?", "هل تريد حذف هذا الـ Hook؟", "Eliminare questo hook?", "क्या यह Hook हटाएं?", "Hapus hook ini?"]),
                        isPresented: Binding(
                            get: { pendingDeleteHook != nil },
                            set: { if !$0 { pendingDeleteHook = nil } }
                        ),
                        titleVisibility: .visible
                    ) {
                        Button(String(localized: "Delete"), role: .destructive) {
                            if let removed = pendingDeleteHook {
                                do {
                                    userHooks = try MacHooksStore.editUserHooks { list in
                                        if let index = list.firstIndex(of: removed) { list.remove(at: index) }
                                    }
                                } catch { settingsError = error.localizedDescription }
                            }
                            pendingDeleteHook = nil
                        }
                        Button(String(localized: "Cancel"), role: .cancel) { pendingDeleteHook = nil }
                    } message: {
                        if let hook = pendingDeleteHook {
                            Text(verbatim: "\(hook.event) · \(hook.command)")
                        }
                    }
                }
            } header: {
                HStack {
                    Text(macL9(["已配置的 Hook", "已設定的 Hook", "Configured Hooks", "設定済み Hook", "구성된 Hook", "Konfigurierte Hooks", "Hooks configurados", "Hooks configurés", "Настроенные хуки", "Hooks configurados", "الخطافات المُعدّة (Hooks)", "Hook configurati", "कॉन्फ़िगर किए गए Hooks", "Hook Terkonfigurasi"]))
                    Spacer()
                    Button(macL9(["导入 JSON…", "匯入 JSON…", "Import JSON…", "JSON をインポート…", "JSON 가져오기…", "JSON importieren…", "Importar JSON…", "Importer JSON…", "Импорт JSON…", "Importar JSON…", "استيراد JSON…", "Importa JSON…", "JSON आयात करें…", "Impor JSON…"])) {
                        let panel = NSOpenPanel(); panel.allowedContentTypes = [.json]; panel.allowsMultipleSelection = false
                        if panel.runModal() == .OK, let url = panel.url {
                            do { userHooks = try MacHooksStore.importUserHooks(from: try Data(contentsOf: url)) } catch { settingsError = error.localizedDescription }
                        }
                    }.buttonStyle(MacActionButtonStyle()).controlSize(.small)
                    Button(macL9(["导出 JSON…", "匯出 JSON…", "Export JSON…", "JSON をエクスポート…", "JSON 내보내기…", "JSON exportieren…", "Exportar JSON…", "Exporter JSON…", "Экспорт JSON…", "Exportar JSON…", "تصدير JSON…", "Esporta JSON…", "JSON निर्यात करें…", "Ekspor JSON…"])) {
                        let panel = NSSavePanel(); panel.allowedContentTypes = [.json]; panel.nameFieldStringValue = "hooks.json"
                        if panel.runModal() == .OK, let url = panel.url {
                            do {
                                let encoder = JSONEncoder(); encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
                                var data = try encoder.encode(userHooks); data.append(0x0A); try data.write(to: url, options: .atomic)
                            } catch { settingsError = error.localizedDescription }
                        }
                    }.buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(userHooks.isEmpty)
                }
            }
            Section(macL9(["添加自定义 Hook", "新增自訂 Hook", "Add Custom Hook", "カスタム Hook を追加", "사용자 지정 Hook 추가", "Benutzerdefinierten Hook hinzufügen", "Añadir hook personalizado", "Ajouter un hook personnalisé", "Добавить пользовательский хук", "Adicionar hook personalizado", "إضافة Hook مخصّص", "Aggiungi hook personalizzato", "कस्टम Hook जोड़ें", "Tambah Hook Kustom"])) {
                Picker(macL9(["触发时机", "觸發時機", "Event", "イベント", "이벤트", "Ereignis", "Evento", "Événement", "Событие", "Evento", "الحدث", "Evento", "इवेंट", "Acara"]), selection: $newHookEvent) {
                    ForEach(MacHooksStore.validEvents, id: \.self) { Text(verbatim: $0).tag($0) }
                }
                LabeledContent(macL9(["工具匹配", "工具比對", "Tool matcher", "ツール一致パターン", "도구 매처", "Tool-Muster", "Filtro de herramientas", "Filtre d’outils", "Фильтр инструментов", "Correspondência de ferramenta", "مطابق الأدوات", "Corrispondenza strumento", "टूल मैचर", "Pencocok alat"])) {
                    TextField(String(), text: $newHookMatcher, prompt: Text(verbatim: "*  /  bash|write_file")).labelsHidden().textFieldStyle(.roundedBorder).font(.body.monospaced()).frame(maxWidth: 320)
                }
                LabeledContent(macL9(["执行命令", "執行命令", "Command", "コマンド", "명령어", "Befehl", "Comando", "Commande", "Команда", "Comando", "الأمر", "Comando", "कमांड", "Perintah"])) {
                    TextField(String(), text: $newHookCommand, prompt: Text(verbatim: "echo ok")).labelsHidden().textFieldStyle(.roundedBorder).font(.body.monospaced()).frame(maxWidth: 320)
                }
                Toggle(macL9(["失败时阻断", "失敗時阻斷", "Block on failure", "失敗時にブロック", "실패 시 차단", "Bei Fehler blockieren", "Bloquear si falla", "Bloquer en cas d’échec", "Блокировать при ошибке", "Bloquear em caso de falha", "الحظر عند الفشل", "Blocca in caso di errore", "विफलता पर ब्लॉक करें", "Blokir saat gagal"]), isOn: $newHookFailClosed).toggleStyle(.macSwitch)
                HStack {
                    Spacer()
                    Button(macL9(["添加自定义 Hook", "新增自訂 Hook", "Add Custom Hook", "カスタム Hook を追加", "사용자 지정 Hook 추가", "Benutzerdefinierten Hook hinzufügen", "Añadir hook personalizado", "Ajouter un hook personnalisé", "Добавить пользовательский хук", "Adicionar hook personalizado", "إضافة Hook مخصّص", "Aggiungi hook personalizzato", "कस्टम Hook जोड़ें", "Tambah Hook Kustom"])) {
                        let cmd = newHookCommand.trimmingCharacters(in: .whitespacesAndNewlines); guard !cmd.isEmpty else { return }
                        let added = MacCommandHook(event: newHookEvent, matcher: newHookMatcher, command: cmd, failClosed: newHookFailClosed)
                        do { userHooks = try MacHooksStore.editUserHooks { if !$0.contains(added) { $0.append(added) } }; newHookCommand = ""; newHookMatcher = "*"; newHookFailClosed = false }
                        catch { settingsError = error.localizedDescription }
                    }.buttonStyle(.nolaProminent).disabled(newHookCommand.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }.padding(.top, 4)
            }

        case .diagnostics:
            Section(macSettingsText("mac.settings.section.logging", "Logging")) {
                Toggle(macSettingsText("mac.settings.diagnostics.enable_logging", "Enable debug logging"), isOn: $debugLoggingEnabled)
                    .toggleStyle(.macSwitch).onChange(of: debugLoggingEnabled) { _, _ in MacDebugLoggingConfiguration.apply() }
                Picker(macSettingsText("mac.settings.diagnostics.log_detail", "Log detail"), selection: $debugLoggingLevel) {
                    Text(String(localized: "Errors")).tag("error"); Text(String(localized: "Warnings")).tag("warn")
                    Text(macSettingsText("mac.settings.diagnostics.info", "Info")).tag("info")
                    Text(macSettingsText("mac.settings.diagnostics.debug", "Debug")).tag("debug")
                    Text(macSettingsText("mac.settings.diagnostics.trace", "Trace")).tag("trace")
                }.disabled(!debugLoggingEnabled).onChange(of: debugLoggingLevel) { _, _ in MacDebugLoggingConfiguration.apply() }
                Text(macSettingsText("mac.settings.diagnostics.privacy", "Warnings and errors are always recorded. Detailed logs stay on this Mac, rotate automatically, and exclude message content, credentials, full URLs, and file paths.")).font(.callout).foregroundStyle(.secondary)
            }
            Section(macSettingsText("mac.settings.section.diagnostic_tools", "Diagnostic Tools")) {
                Button(macSettingsText("mac.settings.diagnostics.open", "Open Diagnostics")) { openWindow(id: "diagnostics-center") }.buttonStyle(MacActionButtonStyle())
            }

        case .notifications: notificationSettingsSections
        }
    }

    @ViewBuilder
    private var notificationSettingsSections: some View {
        Section(macSettingsText("mac.settings.category.notifications", "Notifications")) {
            Text(macSettingsText("mac.settings.notifications.detail", "Nola can notify you when a long-running local or connected-host agent finishes while the app is in the background.")).font(.callout).foregroundStyle(.secondary)
            notificationAuthorizationCard
            if let notificationFeedback {
                let needsSettings = MacNotificationAuthorizationPolicy.needsSystemSettings(notificationAuthorizationStatus)
                MacInlineNotice(title: macSettingsText("mac.notifications.status.disabled", "Notifications disabled"), message: notificationFeedback, kind: .warning,
                    actionTitle: needsSettings ? macSettingsText("mac.notifications.permission.settings", "Open Settings") : nil,
                    action: needsSettings ? { openNotificationSystemSettings() } : nil, dismiss: { self.notificationFeedback = nil }).macDisclosureTransition()
            }
            Toggle(isOn: $notificationsEnabled) {
                HStack(spacing: 8) {
                    Text(macSettingsText("mac.settings.notifications.enable", "Enable notifications"))
                    if isUpdatingNotificationSettings { ProgressView().controlSize(.small).accessibilityLabel(macSettingsText("mac.settings.notifications.updating", "Updating notification permission")) }
                }
            }.toggleStyle(.macSwitch).disabled(isUpdatingNotificationSettings)
            .onChange(of: notificationsEnabled) { _, enabled in
                guard !isUpdatingNotificationSettings else { return }
                isUpdatingNotificationSettings = true
                Task {
                    let actual = await MacRunNotificationService.shared.setNotificationsEnabled(enabled)
                    notificationsEnabled = actual; await refreshNotificationAuthorization()
                    if enabled, !actual { notificationFeedback = notificationPermissionFailureMessage } else if !enabled { notificationFeedback = nil }
                    isUpdatingNotificationSettings = false
                }
            }
            Button(macSettingsText("mac.settings.notifications.test", "Send Test Notification")) {
                Task {
                    let sent = await MacRunNotificationService.shared.sendTestNotification(
                        title: "Nola",
                        body: macSettingsText("mac.settings.notifications.test_body", "Notifications are working properly.")
                    )
                    await refreshNotificationAuthorization()
                    if sent { notificationFeedback = nil } else { notificationFeedback = notificationPermissionFailureMessage }
                }
            }
            .buttonStyle(MacActionButtonStyle())
            .disabled(!notificationsEnabled || isUpdatingNotificationSettings)
        }
        Section(macSettingsText("mac.settings.section.events", "Events")) {
            Toggle(macSettingsText("mac.settings.notifications.agent_completion", "Agent completion notifications"), isOn: $agentCompletionNotifications)
                .toggleStyle(.macSwitch).disabled(!notificationsEnabled)
                .onChange(of: agentCompletionNotifications) { _, enabled in
                    Task {
                        let actual = await MacRunNotificationService.shared.setAgentCompletionEnabled(enabled)
                        if actual != enabled { agentCompletionNotifications = actual; if enabled { notificationFeedback = notificationPermissionFailureMessage } }
                        await refreshNotificationAuthorization()
                    }
                }
            Toggle(macSettingsText("mac.settings.notifications.step_guidance", "Step guidance"), isOn: $stepGuidanceEnabled).toggleStyle(.macSwitch).disabled(!notificationsEnabled)
            Toggle(macSettingsText("mac.settings.notifications.calendar", "Aggregate calendar notifications"), isOn: $aggregateCalendarNotifications).toggleStyle(.macSwitch).disabled(!notificationsEnabled)
        }
        Section(macSettingsText("mac.settings.section.delivery", "Delivery")) {
            Picker(macSettingsText("mac.settings.notifications.frequency", "Notification frequency"), selection: $notificationFrequency) {
                Text(macSettingsText("mac.settings.notifications.daily", "Daily")).tag("daily")
                Text(macSettingsText("mac.settings.notifications.weekly", "Weekly")).tag("weekly")
                Text(macSettingsText("mac.settings.notifications.immediate", "Immediate")).tag("immediate")
            }.disabled(!notificationsEnabled)
        }
        Section(macSettingsText("mac.settings.section.related_tools", "Related Tools")) {
            Button(macSettingsText("mac.settings.notifications.open_automations", "Open Automations")) {
                MacMainChatNavigationHandoff.openSectionInMainWorkspace("automations", openWindow: openWindow, closeCallerSettingsWindow: true)
            }.buttonStyle(MacActionButtonStyle())
            Button(macSettingsText("mac.settings.notifications.open_activity", "Open Activity Center")) { openWindow(id: "activity-center") }.buttonStyle(MacActionButtonStyle())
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
                category.concept.image
                    .frame(width: 15, height: 15)
                    .foregroundStyle(isSelected ? MacDesignColor.brand : Color.secondary)
                    .frame(width: 28, height: 28)
                    .background(
                        Color.primary.opacity(isSelected ? 0.08 : 0.04),
                        in: Circle()
                    )
                Text(category.title)
                    .font(.system(size: 14, weight: .medium))
                    .foregroundStyle(isSelected ? MacDesignColor.brand : Color("NolaTextPrimary"))
                    .frame(maxWidth: .infinity, alignment: .leading)
                if category == .connections {
                    Image(systemName: "arrow.up.forward")
                        .font(.system(size: 11, weight: .semibold))
                        .foregroundStyle(.secondary)
                        .accessibilityHidden(true)
                }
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

struct MacSuppressedPlaceholderWindowContent: View {
    let orderOutOnAttach: Bool

    var body: some View {
        MacPageBackground()
            .frame(minWidth: 1, minHeight: 1)
            .background(MacWindowLifecycleAttachment(action: orderOutOnAttach ? .orderOut : .synchronizeCanvasBackground))
    }
}

struct MacOrphanRouteWindowDismissView: View {
    var body: some View {
        MacPageBackground()
            .frame(minWidth: 320, minHeight: 240)
            .background(MacWindowLifecycleAttachment(action: .close))
    }
}

private struct MacWindowLifecycleAttachment: NSViewRepresentable {
    enum Action {
        case synchronizeCanvasBackground
        case orderOut
        case close
    }

    let action: Action

    final class AttachmentView: NSView {
        var action: Action = .synchronizeCanvasBackground
        private var didPerformTerminalAction = false

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            apply(to: window)
        }

        func apply(to window: NSWindow?) {
            guard let window else { return }
            window.backgroundColor = NSColor(MacDesignColor.canvas)
            switch action {
            case .synchronizeCanvasBackground:
                break
            case .orderOut:
                guard !didPerformTerminalAction else { return }
                didPerformTerminalAction = true
                DispatchQueue.main.async { [weak window] in
                    window?.orderOut(nil)
                }
            case .close:
                guard !didPerformTerminalAction else { return }
                didPerformTerminalAction = true
                DispatchQueue.main.async { [weak window] in
                    window?.close()
                }
            }
        }
    }

    func makeNSView(context: Context) -> AttachmentView {
        let view = AttachmentView(frame: .zero)
        view.action = action
        return view
    }

    func updateNSView(_ nsView: AttachmentView, context: Context) {
        nsView.action = action
        nsView.apply(to: nsView.window)
    }
}

struct MacApplicationStartupLoadingView: View {
    var body: some View {
        VStack(spacing: 14) {
            if let appIcon = NSApplication.shared.applicationIconImage {
                Image(nsImage: appIcon)
                    .resizable()
                    .interpolation(.high)
                    .scaledToFit()
                    .frame(width: 56, height: 56)
                    .clipShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
                    .overlay {
                        RoundedRectangle(cornerRadius: 13, style: .continuous)
                            .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
                    }
                    .accessibilityHidden(true)
            } else {
                ZStack {
                    RoundedRectangle(cornerRadius: 13, style: .continuous)
                        .fill(MacDesignColor.brand)
                    Text(verbatim: "æ")
                        .font(.system(size: 26, weight: .bold, design: .serif))
                        .foregroundStyle(MacDesignColor.onAccent)
                }
                .frame(width: 56, height: 56)
                .accessibilityHidden(true)
            }
            Text(verbatim: "Nola")
                .font(.title3.weight(.semibold))
                .foregroundStyle(.primary)
            HStack(spacing: 8) {
                ProgressView()
                    .controlSize(.small)
                Text(
                    macL9([
                        "正在启动本地工作区…",
                        "正在啟動本機工作區…",
                        "Starting local workspace…",
                        "ローカルワークスペースを起動中…",
                        "로컬 작업 공간 시작 중…",
                        "Lokaler Arbeitsbereich wird gestartet…",
                        "Iniciando espacio de trabajo local…",
                        "Démarrage de l’espace de travail local…",
                        "Запуск локального рабочего пространства…", "Iniciando workspace local…", "جارٍ بدء مساحة العمل المحلية…", "Avvio dell'area di lavoro locale…", "स्थानीय वर्कस्पेस शुरू हो रहा है…", "Memulai ruang kerja lokal…",
                    ])
                )
                .font(.subheadline)
                .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 36)
        .padding(.vertical, 28)
        .frame(minWidth: 320)
        .background(MacDesignColor.panel, in: RoundedRectangle(cornerRadius: 18, style: .continuous))
        .overlay {
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(MacDesignColor.glassRim, lineWidth: 1)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .accessibilityIdentifier("mac.startup.loading")
    }
}

struct MacApplicationStartupGate<Content: View>: View {
    @Environment(\.colorScheme) private var colorScheme; @Environment(\.openWindow) private var openWindow
    @State private var ready = false; @State private var failure: MacApplicationServiceError?
    @State private var attempt = 0; @State private var recoveryRequested = false
    private let applicationPort: MacApplicationPort; private let content: () -> Content
    init(applicationPort: MacApplicationPort = .shared, @ViewBuilder content: @escaping () -> Content) { self.applicationPort = applicationPort; self.content = content }

    var body: some View {
        Group {
            if ready { content() }
            else if let failure {
                let incompatible: Bool = { if case .incompatibleStore = failure { return true }; return false }()
                VStack(alignment: .leading, spacing: 16) {
                    Label(incompatible ? String(localized: "mac.startup.incompatible.title", table: "Startup") : String(localized: "mac.startup.failure.title"),
                          systemImage: incompatible ? "externaldrive.badge.exclamationmark" : "exclamationmark.triangle").font(.title2)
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
                            }.frame(maxWidth: .infinity, alignment: .leading).textSelection(.enabled).padding(.vertical, 8)
                        }.frame(maxHeight: 160)
                    }.disclosureGroupStyle(MacRowDisclosureStyle())
                    HStack(spacing: 12) {
                        if incompatible {
                            Button { recoveryRequested = true; self.failure = nil; attempt += 1 } label: { Text("mac.startup.incompatible.recover", tableName: "Startup") }
                                .buttonStyle(.nolaProminent).accessibilityIdentifier("mac.startup.recover").keyboardShortcut(.defaultAction)
                            Button { self.failure = nil; attempt += 1 } label: {
                                Text("mac.startup.failure.retry").font(.body.weight(.medium))
                                    .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary).padding(.horizontal, 10).padding(.vertical, 9)
                            }.buttonStyle(.plain).accessibilityIdentifier("mac.startup.retry")
                        } else {
                            Button { self.failure = nil; attempt += 1 } label: {
                                Text("mac.startup.failure.retry").font(.body.weight(.medium)).foregroundStyle(MacDesignColor.onPrimaryAction)
                                    .padding(.horizontal, 18).padding(.vertical, 9).background(MacDesignColor.primaryAction, in: RoundedRectangle(cornerRadius: 8))
                            }.buttonStyle(.plain).accessibilityIdentifier("mac.startup.retry").keyboardShortcut(.defaultAction)
                            Spacer(minLength: 0)
                        }
                    }
                }.padding(32).frame(maxWidth: 640).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                MacApplicationStartupLoadingView()
            }
        }
        .background {
            MacPageBackground()
                .background(MacWindowLifecycleAttachment(action: .synchronizeCanvasBackground))
        }
        .onAppear { NolaMacApplicationDelegate.shared?.registerOpenChatWindow { openWindow(id: "chat") } }
        .task(id: attempt) {
            let port = applicationPort, shouldRecover = recoveryRequested; recoveryRequested = false
            let startupFailure = await Task.detached(priority: .userInitiated) { () -> MacApplicationServiceError? in
                do {
                    if shouldRecover { _ = try port.archiveIncompatibleStoreAndPrepare() } else { try port.prepare() }
                    return nil
                } catch let error as MacApplicationServiceError { return error }
                catch { return .launchFailed(error.localizedDescription) }
            }.value
            guard !Task.isCancelled else { return }
            failure = startupFailure
            ready = startupFailure == nil
            if startupFailure == nil {
                Task.detached(priority: .utility) {
                    try? MacBuiltInSkillRegistry.synchronizeCatalog(store: port)
                }
            }
        }
    }
    private var recoveryArchiveRoot: URL { applicationPort.databaseURL.deletingLastPathComponent().appendingPathComponent("Recovered Stores", isDirectory: true) }
}

struct MacRemoteWorkspaceBrowserSheet: View {
    let configuration: MacRemoteHostConfiguration; let initialWorkspaceRoot: String?; var initialConversationID: String? = nil; let onSwitched: (String, Bool) -> Void
    @Environment(\.dismiss) private var dismiss; @Environment(\.colorScheme) private var colorScheme
    @State private var listing: MacRemoteWorkspaceDirectoryListing?; @State private var isLoading = false; @State private var isSwitching = false
    @State private var errorMessage: String?; @State private var conversations: [MacCanonicalConversationSummary] = []; @State private var selectedConversationID = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Image(systemName: "folder.badge.gearshape").font(.system(size: 16, weight: .semibold)).foregroundStyle(MacDesignColor.brand)
                VStack(alignment: .leading, spacing: 2) {
                    Text(String(localized: "Browse Host Workspace Directories")).font(.headline)
                    Text(listing?.path ?? initialWorkspaceRoot ?? String(localized: "Shared Root Directories")).font(.system(.caption, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                Button(String(localized: "Close")) { dismiss() }.buttonStyle(MacActionButtonStyle()).controlSize(.small)
            }
            if !conversations.isEmpty {
                Picker(String(localized: "Conversation"), selection: $selectedConversationID) {
                    ForEach(conversations, id: \.id) { conv in Text(conv.title.isEmpty ? conv.id : conv.title).tag(conv.id) }
                }.pickerStyle(.menu)
            } else {
                Text(String(localized: "Start a conversation to switch its Host workspace directory. You can still browse shared directories below.")).font(.caption).foregroundStyle(.secondary)
            }
            HStack(spacing: 8) {
                if let listing, listing.path != nil {
                    Button { Task { await loadDirectory(path: listing.parent) } } label: {
                        Label(listing.parent == nil ? String(localized: "Shared Roots") : String(localized: "Up"), systemImage: "arrow.up.left")
                    }.buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isLoading || isSwitching)
                }
                if let currentPath = listing?.path, !selectedConversationID.isEmpty {
                    Button { Task { await switchWorkspace(to: currentPath) } } label: {
                        Label(String(localized: "Use Current Directory"), systemImage: "checkmark.circle")
                    }.buttonStyle(.nolaProminent).controlSize(.small).disabled(isLoading || isSwitching)
                }
                Spacer()
                if !selectedConversationID.isEmpty {
                    Button(String(localized: "Use Default Workspace")) { Task { await switchWorkspace(to: "default") } }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isLoading || isSwitching)
                }
            }
            if let errorMessage { Text(errorMessage).font(.caption).foregroundStyle(MacDesignColor.danger) }
            if let recent = listing?.recentWorkspaces, !recent.isEmpty {
                VStack(alignment: .leading, spacing: 5) {
                    Text(String(localized: "Recent Workspaces")).font(.caption.weight(.semibold)).foregroundStyle(.secondary)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(recent, id: \.self) { recentPath in
                                let label = URL(fileURLWithPath: recentPath).lastPathComponent
                                Button { Task { if !selectedConversationID.isEmpty { await switchWorkspace(to: recentPath) } else { await loadDirectory(path: recentPath) } } } label: {
                                    Label(label.isEmpty ? recentPath : label, systemImage: "clock.arrow.circlepath").font(.caption)
                                        .foregroundStyle(colorScheme == .dark ? Color.white.opacity(0.92) : Color.primary)
                                        .padding(.horizontal, 8).padding(.vertical, 4).background(MacDesignColor.subtleFill, in: Capsule())
                                        .overlay { Capsule().stroke(MacDesignColor.borderSubtle, lineWidth: 0.5) }
                                }.buttonStyle(.plain).help(recentPath).disabled(isLoading || isSwitching)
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
                            Image(systemName: entry.isRoot ? "externaldrive" : "folder").foregroundStyle(entry.isRoot ? MacDesignColor.brand : .secondary)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.name).font(.callout.weight(.medium))
                                Text(entry.path).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                            }
                            Spacer()
                            Button(String(localized: "Open")) { Task { await loadDirectory(path: entry.path) } }.buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(isLoading || isSwitching)
                            if !selectedConversationID.isEmpty {
                                Button(String(localized: "Select")) { Task { await switchWorkspace(to: entry.path) } }.buttonStyle(.nolaProminent).controlSize(.small).disabled(isLoading || isSwitching)
                            }
                        }.padding(.vertical, 2)
                    }.listStyle(.inset)
                } else {
                    Text(String(localized: "No subdirectories available in this location.")).font(.callout).foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }.frame(minHeight: 240, maxHeight: 340).clipShape(RoundedRectangle(cornerRadius: 8)).overlay { RoundedRectangle(cornerRadius: 8).stroke(MacDesignColor.borderSubtle, lineWidth: 0.75) }
            if let defaultDir = listing?.defaultWorkspaceDir, !defaultDir.isEmpty {
                HStack(spacing: 6) {
                    Text(String(localized: "Default workspace:")).font(.caption2.weight(.semibold)).foregroundStyle(.secondary)
                    Text(defaultDir).font(.system(.caption2, design: .monospaced)).foregroundStyle(.secondary).lineLimit(1)
                    if listing?.isScratchWorkspace == true { Text(String(localized: "Sandbox")).font(.caption2.weight(.semibold)).foregroundStyle(MacDesignColor.warning) }
                }
            }
        }
        .padding(18).frame(width: 580)
        .task {
            let loaded = await Task.detached(priority: .userInitiated) { ((try? MacApplicationPort.shared.listConversations()) ?? []).sorted { $0.updatedAtMs > $1.updatedAtMs } }.value
            conversations = loaded
            if let preferred = initialConversationID, loaded.contains(where: { $0.id == preferred }) { selectedConversationID = preferred }
            else if selectedConversationID.isEmpty, let first = loaded.first { selectedConversationID = first.id }
            await loadDirectory(path: nil)
        }
    }

    private func loadDirectory(path: String?) async {
        isLoading = true; errorMessage = nil; defer { isLoading = false }
        do { listing = try await MacRemoteHostService.shared.fetchRemoteWorkspaceDirectories(path: path, configuration: configuration) }
        catch { errorMessage = macRemoteHostUserFacingError(error) }
    }
    private func switchWorkspace(to workspaceRoot: String) async {
        guard !selectedConversationID.isEmpty else { return }
        isSwitching = true; errorMessage = nil; defer { isSwitching = false }
        do {
            let r = try await MacRemoteHostService.shared.updateRemoteConversationWorkspace(conversationId: selectedConversationID, workspaceRoot: workspaceRoot, configuration: configuration)
            onSwitched(r.workspaceRoot, r.isScratch); dismiss()
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }
}

private enum MacMessagingDetailTab: String, CaseIterable, Identifiable {
    case config
    case history
    var id: String { rawValue }
}

private struct MacMessagingChannelsSheet: View {
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        MacMessagingChannelsSettingsPage(
            managedServer: MacManagedNolaServer.shared,
            onStartLocalServer: {
                UserDefaults.standard.set(true, forKey: MacManagedNolaServer.enabledKey)
                Task { await MacManagedNolaServer.shared.start() }
            },
            onDismiss: { dismiss() }
        )
        .frame(width: 960, height: 680)
    }
}

extension MacMainChatNavigationHandoff {
    static func registerMainChatWindow(_ window: NSWindow) {
        registeredMainChatWindow = window
    }

    static func findExistingMainChatWindow() -> NSWindow? {
        if let registered = registeredMainChatWindow,
           NSApp.windows.contains(where: { $0 === registered }) {
            return registered
        }
        if let tagged = NSApp.windows.first(where: { $0.identifier?.rawValue == "nola.main.chat" }) {
            registeredMainChatWindow = tagged
            return tagged
        }
        if let fallback = NSApp.windows.first(where: {
            let id = $0.identifier?.rawValue ?? ""
            return (id == "chat" || id.hasPrefix("chat-AppWindow-")) && $0.canBecomeMain
        }) {
            registeredMainChatWindow = fallback
            return fallback
        }
        return nil
    }

    static func closeAuxiliarySettingsWindowsIfNeeded(excluding target: NSWindow?) {
        for win in NSApp.windows where win !== target {
            let id = (win.identifier?.rawValue ?? "").lowercased()
            if id.contains("settings") || id.contains("preferences") {
                win.performClose(nil)
            }
        }
    }

    static func focusOrOpenMainWorkspace(openWindow: OpenWindowAction? = nil, closeSettings: Bool = false) {
        if let mainChatWindow = findExistingMainChatWindow() {
            if closeSettings { closeAuxiliarySettingsWindowsIfNeeded(excluding: mainChatWindow) }
            if mainChatWindow.isMiniaturized { mainChatWindow.deminiaturize(nil) }
            mainChatWindow.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        } else {
            if closeSettings { closeAuxiliarySettingsWindowsIfNeeded(excluding: nil) }
            if let openWindow {
                openWindow(id: "chat")
            } else {
                NolaMacApplicationDelegate.shared?.restoreToForeground(openMainWindowIfNeeded: true)
            }
            NSApp.activate(ignoringOtherApps: true)
        }
    }

    static func openConnectionsTabInMainWorkspace(
        section: MacConnectionsSection = .sharing,
        openWindow: OpenWindowAction? = nil,
        closeCallerSettingsWindow: Bool = false
    ) {
        pendingConnectionsSection = section
        pendingPeerTab = .connections
        focusOrOpenMainWorkspace(openWindow: openWindow, closeSettings: closeCallerSettingsWindow)
        NotificationCenter.default.post(
            name: .nolaMacOpenWorkspacePeerTab,
            object: nil,
            userInfo: ["tab": "connections", "section": section.rawValue]
        )
    }

    static func openDeviceTasksTabInMainWorkspace(
        openWindow: OpenWindowAction? = nil,
        closeCallerSettingsWindow: Bool = false
    ) {
        pendingPeerTab = .deviceTasks
        focusOrOpenMainWorkspace(openWindow: openWindow, closeSettings: closeCallerSettingsWindow)
        NotificationCenter.default.post(
            name: .nolaMacOpenWorkspacePeerTab,
            object: nil,
            userInfo: ["tab": "deviceTasks"]
        )
    }

    static var pendingWorkspaceSection: String?

    static func openSectionInMainWorkspace(
        _ sectionRawValue: String,
        openWindow: OpenWindowAction? = nil,
        closeCallerSettingsWindow: Bool = false
    ) {
        pendingWorkspaceSection = sectionRawValue
        focusOrOpenMainWorkspace(openWindow: openWindow, closeSettings: closeCallerSettingsWindow)
        NotificationCenter.default.post(
            name: Notification.Name("NolaMacOpenWorkspaceSection"),
            object: nil,
            userInfo: ["section": sectionRawValue]
        )
    }

    static func openAutomationConversationTabInMainWorkspace(
        conversationID: String,
        title: String? = nil,
        openWindow: OpenWindowAction? = nil
    ) {
        let resolvedTitle = (title?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
        pendingPeerTab = .automationConversation(id: conversationID, title: resolvedTitle ?? "")
        focusOrOpenMainWorkspace(openWindow: openWindow, closeSettings: false)
        var info: [String: Any] = ["tab": "automation", "conversation_id": conversationID]
        if let resolvedTitle { info["title"] = resolvedTitle }
        NotificationCenter.default.post(name: .nolaMacOpenWorkspacePeerTab, object: nil, userInfo: info)
    }

    static func openConversationInMainWorkspace(
        conversationID: String,
        openWindow: OpenWindowAction? = nil
    ) {
        if AppleActivityConversation.isAutomation(conversationID) {
            openAutomationConversationTabInMainWorkspace(conversationID: conversationID, openWindow: openWindow)
            return
        }
        pendingSessionID = conversationID
        focusOrOpenMainWorkspace(openWindow: openWindow, closeSettings: false)
        NotificationCenter.default.post(
            name: Notification.Name("NolaMacOpenConversationInMainChat"),
            object: nil,
            userInfo: ["sessionId": conversationID]
        )
    }
}

@MainActor
enum MacMainChatNavigationHandoff {
    private static weak var registeredMainChatWindow: NSWindow?
    static var pendingSessionID: String?
    static var pendingPeerTab: MacWorkspacePeerTab?
    static var pendingConnectionsSection: MacConnectionsSection?

    static func consumePendingSessionID() -> String? {
        defer { pendingSessionID = nil }
        return pendingSessionID
    }

    static func consumePendingPeerTab() -> MacWorkspacePeerTab? {
        defer { pendingPeerTab = nil }
        return pendingPeerTab
    }

    static func consumePendingConnectionsSection() -> MacConnectionsSection? {
        defer { pendingConnectionsSection = nil }
        return pendingConnectionsSection
    }

    static func openPeerTabInMainWorkspace(_ tab: MacWorkspacePeerTab, openWindow: OpenWindowAction? = nil) {
        switch tab {
        case .connections:
            openConnectionsTabInMainWorkspace(section: .sharing, openWindow: openWindow, closeCallerSettingsWindow: false)
        case .deviceTasks:
            openDeviceTasksTabInMainWorkspace(openWindow: openWindow)
        case .automationConversation(let cid, let title):
            openAutomationConversationTabInMainWorkspace(conversationID: cid, title: title, openWindow: openWindow)
        }
    }
}

private struct MacMessagingPlatformMeta: Identifiable {
    let id, icon, nameKey, nameDefault, transportKey, transportDefault, etaKey, etaDefault, summaryKey, summaryDefault: String
    let accent: Color
    let consoleURLString: String?
    var name: String { macSettingsText(nameKey, nameDefault) }
    var transport: String { macSettingsText(transportKey, transportDefault) }
    var eta: String { macSettingsText(etaKey, etaDefault) }
    var summary: String { macSettingsText(summaryKey, summaryDefault) }
    var consoleURL: URL? { consoleURLString.flatMap(URL.init(string:)) }

    static let all: [Self] = [
        .init(id: "telegram", icon: "paperplane.fill", nameKey: "mac.im.platform.telegram", nameDefault: "Telegram",
              transportKey: "mac.im.transport.long_poll", transportDefault: "Long-Poll", etaKey: "mac.im.wizard.eta.1min", etaDefault: "~1 min",
              summaryKey: "mac.im.wizard.desc.telegram", summaryDefault: "Create a bot via @BotFather and connect with a Bot Token.",
              accent: Color(red: 0.13, green: 0.62, blue: 0.85), consoleURLString: "https://t.me/BotFather"),
        .init(id: "feishu", icon: "bolt.horizontal.fill", nameKey: "mac.im.platform.feishu", nameDefault: "Feishu",
              transportKey: "mac.im.transport.websocket", transportDefault: "WebSocket", etaKey: "mac.im.wizard.eta.2min", etaDefault: "~2 min",
              summaryKey: "mac.im.wizard.desc.feishu", summaryDefault: "Connect a Feishu app via persistent WebSocket — no webhook needed.",
              accent: Color(red: 0.20, green: 0.44, blue: 1.0), consoleURLString: "https://open.feishu.cn/app"),
        .init(id: "lark", icon: "bolt.horizontal.fill", nameKey: "mac.im.platform.lark", nameDefault: "Lark",
              transportKey: "mac.im.transport.websocket", transportDefault: "WebSocket", etaKey: "mac.im.wizard.eta.2min", etaDefault: "~2 min",
              summaryKey: "mac.im.wizard.desc.lark", summaryDefault: "Connect an international Lark app via persistent WebSocket.",
              accent: Color(red: 0.20, green: 0.44, blue: 1.0), consoleURLString: "https://open.larksuite.com/app"),
        .init(id: "weixin", icon: "message.fill", nameKey: "mac.im.platform.weixin", nameDefault: "WeChat iLink",
              transportKey: "mac.im.transport.ilink_qr", transportDefault: "iLink QR", etaKey: "mac.im.wizard.eta.1min", etaDefault: "~1 min",
              summaryKey: "mac.im.wizard.desc.weixin", summaryDefault: "Scan a QR code with WeChat on your phone for instant binding.",
              accent: Color(red: 0.03, green: 0.76, blue: 0.38), consoleURLString: nil),
    ]

    static func forKind(_ kind: String) -> Self? { all.first { $0.id == kind } }
    static func accent(for kind: String) -> Color {
        if let m = forKind(kind) { return m.accent }
        return (kind == "wechat_official" || kind == "we_com") ? Color(red: 0.03, green: 0.76, blue: 0.38) : MacDesignColor.brand
    }
    static func symbol(for kind: String) -> String {
        if let m = forKind(kind) { return m.icon }
        return (kind == "wechat_official" || kind == "we_com") ? "message.fill" : "antenna.radiowaves.left.and.right"
    }
    static func transport(for kind: String) -> String { forKind(kind)?.transport ?? macSettingsText("mac.im.transport.webhook", "Webhook") }
    static func displayName(for kind: String) -> String { forKind(kind)?.name ?? kind }

    static func guideSteps(for kind: String) -> [String] {
        switch kind {
        case "telegram": return [
            macSettingsText("mac.im.guide.telegram.step1", "Search @BotFather in Telegram, send /newbot, and copy the Bot Token."),
            macSettingsText("mac.im.guide.telegram.step2", "Paste the Bot Token below and click Save Channel."),
            macSettingsText("mac.im.guide.telegram.step3", "Send a message to your bot in Telegram, then approve the pairing code below.")]
        case "feishu": return [
            macSettingsText("mac.im.guide.feishu.step1", "Open open.feishu.cn, create a custom app, enable Bot capability, and copy App ID & App Secret."),
            macSettingsText("mac.im.guide.feishu.step2", "In Events & Callbacks, choose Persistent Connection (WebSocket), subscribe to im.message.receive_v1, and publish a version."),
            macSettingsText("mac.im.guide.feishu.step3", "Paste App ID & App Secret below, save, then message the bot to approve pairing.")]
        case "lark": return [
            macSettingsText("mac.im.guide.lark.step1", "Open open.larksuite.com, create a custom app, enable Bot capability, and copy App ID & App Secret."),
            macSettingsText("mac.im.guide.lark.step2", "In Events & Callbacks, choose Persistent Connection (WebSocket), subscribe to im.message.receive_v1, and publish a version."),
            macSettingsText("mac.im.guide.lark.step3", "Paste App ID & App Secret below, save, then message the bot to approve pairing.")]
        case "weixin": return [
            macSettingsText("mac.im.guide.weixin.step1", "Optionally set a channel name and click Generate QR Code."),
            macSettingsText("mac.im.guide.weixin.step2", "Scan the QR code with WeChat on your phone and confirm sign-in."),
            macSettingsText("mac.im.guide.weixin.step3", "Once confirmed, the channel connects automatically; approve pairing codes or configure Allowed Users below.")]
        default: return []
        }
    }

    static func prepSteps(for kind: String) -> [String] {
        switch kind {
        case "telegram": return [
            macSettingsText("mac.im.wizard.prep.telegram.1", "Open @BotFather in Telegram and send the /newbot command."),
            macSettingsText("mac.im.wizard.prep.telegram.2", "Set your bot's display name and a username ending in \"bot\"."),
            macSettingsText("mac.im.wizard.prep.telegram.3", "Copy the generated Bot Token (format: 123456789:ABCdef...).")]
        case "feishu": return [
            macSettingsText("mac.im.wizard.prep.feishu.1", "Create a custom app in Feishu Open Platform and enable the Bot capability."),
            macSettingsText("mac.im.wizard.prep.feishu.2", "Copy the App ID (cli_...) and App Secret from Credentials & Basic Info."),
            macSettingsText("mac.im.wizard.prep.feishu.3", "In Events & Callbacks, select Persistent Connection (WebSocket) and subscribe to im.message.receive_v1."),
            macSettingsText("mac.im.wizard.prep.feishu.4", "Create and publish an app version so bot permissions and events take effect.")]
        case "lark": return [
            macSettingsText("mac.im.wizard.prep.lark.1", "Create a custom app in Lark Open Platform and enable the Bot capability."),
            macSettingsText("mac.im.wizard.prep.lark.2", "Copy the App ID (cli_...) and App Secret from Credentials & Basic Info."),
            macSettingsText("mac.im.wizard.prep.lark.3", "In Events & Callbacks, select Persistent Connection (WebSocket) and subscribe to im.message.receive_v1."),
            macSettingsText("mac.im.wizard.prep.lark.4", "Create and publish an app version so bot permissions and events take effect.")]
        case "weixin": return [
            macSettingsText("mac.im.wizard.prep.weixin.1", "Keep WeChat signed in on your phone and ready to scan a QR code."),
            macSettingsText("mac.im.wizard.prep.weixin.2", "On the next step, generate the iLink QR code and confirm login on your phone.")]
        default: return []
        }
    }
}

private struct MacMessagingBanner: View {
    let text: String; let icon: String; let color: Color; var font: Font = .callout; var cornerRadius: CGFloat = 12
    var body: some View {
        HStack(spacing: 10) {
            Image(systemName: icon).foregroundStyle(color)
            Text(text).font(font).foregroundStyle(color).fixedSize(horizontal: false, vertical: true)
            Spacer()
        }
        .padding(12)
        .background(color.opacity(0.10), in: RoundedRectangle(cornerRadius: cornerRadius, style: .continuous))
    }
}

private struct MacMessagingIconTile: View {
    let icon: String; let accent: Color; var size: CGFloat = 42; var iconSize: CGFloat = 18; var cornerRadius: CGFloat = 12; var fillOpacity: Double = 0.16
    var body: some View {
        ZStack {
            RoundedRectangle(cornerRadius: cornerRadius, style: .continuous).fill(accent.opacity(fillOpacity))
            Image(systemName: icon).font(.system(size: iconSize, weight: .semibold)).foregroundStyle(accent)
        }.frame(width: size, height: size)
    }
}

private struct MacMessagingLabeledField: View {
    let label, placeholder: String; @Binding var text: String; let secondaryText: Color
    var isSecure = false; var disabled = false; var labelFont: Font = .subheadline.weight(.medium); var controlSize: ControlSize = .regular
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label).font(labelFont).foregroundStyle(secondaryText)
            if isSecure {
                SecureField(placeholder, text: $text).textFieldStyle(.roundedBorder).controlSize(controlSize).disabled(disabled)
            } else {
                TextField(placeholder, text: $text).textFieldStyle(.roundedBorder).controlSize(controlSize).disabled(disabled)
            }
        }
    }
}

private struct MacMessagingChannelsSettingsPage: View {
    @Environment(\.colorScheme) private var colorScheme
    @Environment(\.openWindow) private var openWindow

    let managedServer: MacManagedNolaServer
    let onStartLocalServer: () -> Void
    var onDismiss: (() -> Void)? = nil

    @State private var channels: [MacMessagingChannelItem] = []
    @State private var selectedChannelId: String?
    @State private var detailTab: MacMessagingDetailTab = .config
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
    @State private var draftBlockUnknownDm = true
    @State private var lastLoadedBlockUnknownDm: Bool? = nil
    @State private var isLoadingAccess = false
    @State private var isSavingAccess = false
    @State private var draftAllowedUsers = ""
    @State private var draftEnabled = true
    @State private var pendingPairings: [MacMessagingPairingCode] = []

    @State private var conversations: [MacMessagingChannelConversation] = []
    @State private var isLoadingConversations = false
    @State private var conversationsError: String?
    @State private var selectedSessionId: String?
    @State private var messages: [MacMessagingChannelMessage] = []
    @State private var isLoadingMessages = false
    @State private var messagesError: String?

    @State private var qrLoading = false
    @State private var qrContentUrl = ""
    @State private var qrImage: NSImage?
    @State private var qrStatusText = ""
    @State private var qrConfirmed = false
    @State private var accessLoadTask: Task<Void, Never>?
    @State private var historyLoadTask: Task<Void, Never>?
    @State private var messagesLoadTask: Task<Void, Never>?
    @State private var qrPollTask: Task<Void, Never>?
    @State private var showAddWizard = false

    private var isEditingExisting: Bool { selectedChannelId != nil }
    private var isServerAvailable: Bool { MacRemoteHostConfigurationStore.shared.isConfigured || managedServer.state.isRunning }
    private var primaryText: Color { colorScheme == .dark ? .white : .primary }
    private var secondaryText: Color { colorScheme == .dark ? .white.opacity(0.68) : .secondary }

    private func formatTimestampMs(_ ms: Int64) -> String {
        guard ms > 0 else { return "" }
        let f = DateFormatter(); f.dateStyle = .short; f.timeStyle = .short
        return f.string(from: Date(timeIntervalSince1970: TimeInterval(ms) / 1000.0))
    }

    private func deduplicatedSenderMeta(sender: String, chatId: String) -> String {
        let s = sender.trimmingCharacters(in: .whitespacesAndNewlines), c = chatId.trimmingCharacters(in: .whitespacesAndNewlines)
        return s.isEmpty ? c : (c.isEmpty || s == c ? s : "\(s) · \(c)")
    }

    private func cancelAllTasks() {
        accessLoadTask?.cancel(); accessLoadTask = nil
        historyLoadTask?.cancel(); historyLoadTask = nil
        messagesLoadTask?.cancel(); messagesLoadTask = nil
        qrPollTask?.cancel(); qrPollTask = nil
    }

    var body: some View {
        VStack(spacing: 0) {
            HStack(alignment: .center, spacing: 12) {
                Text(macSettingsText("mac.im.subtitle", "Telegram · Feishu / Lark · WeChat iLink (no public IP required)"))
                    .font(.callout).foregroundStyle(secondaryText).lineLimit(1)
                Spacer()
                Button { showAddWizard = true } label: {
                    Label(macSettingsText("mac.im.add_channel", "Add Channel"), systemImage: "plus")
                }.buttonStyle(.nolaProminent).controlSize(.regular).fixedSize().disabled(!isServerAvailable)
                Button { Task { await loadChannels() } } label: { Image(systemName: "arrow.clockwise") }
                    .buttonStyle(MacActionButtonStyle()).controlSize(.regular).disabled(isLoading || !isServerAvailable)
                    .help(macSettingsText("mac.im.refresh", "Refresh"))
                if let onDismiss {
                    Button(macSettingsText("mac.im.done", "Done")) { onDismiss() }
                        .buttonStyle(MacActionButtonStyle()).controlSize(.regular).keyboardShortcut(.cancelAction)
                }
            }.padding(.horizontal, 20).padding(.vertical, 12)

            if !isServerAvailable { inlineServerBanner.padding(.horizontal, 20).padding(.bottom, 12) }
            Divider()

            HStack(spacing: 0) {
                channelSidebar
                Divider()
                VStack(spacing: 0) {
                    if isEditingExisting { detailTabHeader; Divider() }
                    if isEditingExisting && detailTab == .history { historyDetailView } else { configDetailView }
                }
            }
        }
        .task { if isServerAvailable { await loadChannels() } }
        .onChange(of: managedServer.state.isRunning) { _, running in if running { Task { await loadChannels() } } }
        .onChange(of: detailTab) { _, nextTab in if nextTab == .history, let cid = selectedChannelId { scheduleLoadConversations(for: cid) } }
        .onChange(of: draftBlockUnknownDm) { _, newValue in
            guard selectedChannelId != nil, !isLoadingAccess, !isSavingAccess, !isSaving, isServerAvailable,
                  let lastLoaded = lastLoadedBlockUnknownDm, newValue != lastLoaded else { return }
            Task { await persistBlockUnknownDm(newValue) }
        }
        .sheet(isPresented: $showAddWizard) {
            MacMessagingChannelWizardSheet { createdChannelId in
                selectedChannelId = createdChannelId; detailTab = .config; Task { await loadChannels() }
            }
        }
        .onDisappear { cancelAllTasks() }
    }

    private var channelSidebar: some View {
        ScrollView {
            LazyVStack(spacing: 6) {
                if channels.isEmpty && !isLoading {
                    VStack(spacing: 10) {
                        Image(systemName: "tray").font(.title2).foregroundStyle(.tertiary)
                        Text(macSettingsText("mac.im.empty", "No channels yet")).font(.callout).foregroundStyle(secondaryText)
                        Button { showAddWizard = true } label: {
                            Label(macSettingsText("mac.im.add_channel", "Add Channel"), systemImage: "plus").font(.subheadline.weight(.semibold))
                        }.buttonStyle(.nolaProminent).controlSize(.regular).disabled(!isServerAvailable)
                    }.frame(maxWidth: .infinity).padding(.vertical, 32)
                } else {
                    ForEach(channels) { ch in
                        let selected = selectedChannelId == ch.id
                        Button { selectChannel(ch) } label: {
                            HStack(spacing: 10) {
                                MacMessagingIconTile(icon: MacMessagingPlatformMeta.symbol(for: ch.kind), accent: MacMessagingPlatformMeta.accent(for: ch.kind), size: 30, iconSize: 13, cornerRadius: 8)
                                VStack(alignment: .leading, spacing: 2) {
                                    HStack(spacing: 5) {
                                        Text(ch.displayName).font(.callout.weight(.medium)).foregroundStyle(primaryText).lineLimit(1)
                                        Circle().fill(ch.enabled ? MacDesignColor.success : Color.secondary.opacity(0.45)).frame(width: 6, height: 6)
                                    }
                                    Text("\(MacMessagingPlatformMeta.displayName(for: ch.kind)) · \(MacMessagingPlatformMeta.transport(for: ch.kind))")
                                        .font(.caption).foregroundStyle(secondaryText).lineLimit(1)
                                }
                                Spacer(minLength: 0)
                            }
                            .padding(.horizontal, 10).padding(.vertical, 9)
                            .background(RoundedRectangle(cornerRadius: 10, style: .continuous).fill(selected ? MacDesignColor.subtleFill : .clear))
                            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).stroke(selected ? MacDesignColor.brand.opacity(0.45) : .clear, lineWidth: 1.25))
                        }.buttonStyle(.plain)
                    }
                }
            }.padding(10)
        }.frame(width: 204)
    }

    private var detailTabHeader: some View {
        HStack(spacing: 12) {
            Picker(String(), selection: $detailTab) {
                Text(macL9(["配置与配对", "設定與配對", "Config & Pairing", "設定とペアリング", "설정 및 페어링", "Konfiguration & Kopplung", "Configuración y emparejamiento", "Configuration et appairage", "Настройка и сопряжение", "Configuração e pareamento", "الإعداد والاقتران", "Configurazione e abbinamento", "कॉन्फ़िगरेशन और पेयरिंग", "Konfigurasi & Pemasangan"])).tag(MacMessagingDetailTab.config)
                Text(macL9(["会话与历史记录", "對話與歷史紀錄", "Conversations & History", "会話と履歴", "대화 및 기록", "Gespräche & Verlauf", "Conversaciones e historial", "Conversations et historique", "Диалоги и история", "Conversas e histórico", "المحادثات والسجل", "Conversazioni e cronologia", "बातचीत और इतिहास", "Percakapan & Riwayat"])).tag(MacMessagingDetailTab.history)
            }.pickerStyle(.segmented).labelsHidden().frame(maxWidth: 320)
            Spacer()
            if detailTab == .history {
                Button { if let cid = selectedChannelId { scheduleLoadConversations(for: cid) } } label: {
                    Label(macL9(["刷新", "重新整理", "Refresh", "更新", "새로고침", "Aktualisieren", "Actualizar", "Actualiser", "Обновить", "Atualizar", "تحديث", "Aggiorna", "रीफ़्रेश करें", "Segarkan"]), systemImage: "arrow.clockwise")
                }.buttonStyle(MacActionButtonStyle()).controlSize(.small).fixedSize().disabled(isLoadingConversations)
            }
        }.padding(.horizontal, 20).padding(.vertical, 10)
    }

    private var inlineServerBanner: some View {
        HStack(alignment: .center, spacing: 14) {
            Image(systemName: "server.rack").font(.title3).foregroundStyle(MacDesignColor.brand)
            VStack(alignment: .leading, spacing: 4) {
                Text(macL9(["本地 Nola Server 未运行", "本機 Nola Server 未執行", "Local Nola Server is stopped", "ローカル Nola Server が停止しています", "로컬 Nola Server가 중지되어 있습니다", "Lokaler Nola Server ist gestoppt", "El Nola Server local está detenido", "Le Nola Server local est arrêté", "Локальный Nola Server остановлен", "O servidor local Nola está parado", "خادم Nola المحلي متوقف", "Il server Nola locale è arrestato", "लोकल Nola सर्वर रुका हुआ है", "Server Nola Lokal dihentikan"]))
                    .font(.headline).foregroundStyle(primaryText)
                switch managedServer.state {
                case .starting:
                    HStack(spacing: 8) {
                        ProgressView().controlSize(.regular)
                        Text(macL9(["正在启动本地 Nola Server…", "正在啟動本機 Nola Server…", "Starting local Nola Server…", "ローカル Nola Server を起動しています…", "로컬 Nola Server를 시작하는 중…", "Lokaler Nola Server wird gestartet…", "Iniciando Nola Server local…", "Démarrage du Nola Server local…", "Запуск локального Nola Server…", "Iniciando Nola Server local…", "جارٍ بدء خادم Nola Server المحلي…", "Avvio del Nola Server locale…", "स्थानीय Nola Server शुरू हो रहा है…", "Memulai Nola Server lokal…"]))
                            .font(.callout).foregroundStyle(secondaryText)
                    }
                case .failed(let message):
                    Text(message).font(.callout).foregroundStyle(MacDesignColor.danger).fixedSize(horizontal: false, vertical: true)
                case .stopped, .ready:
                    Text(macL9(["启动本地 Nola Server（或连接远程主机）后即可配置和管理消息渠道。", "啟動本機 Nola Server（或連線遠端主機）後即可設定與管理訊息管道。", "Start the local Nola Server (or connect a remote host) to configure and manage messaging channels.", "ローカル Nola Server を起動（またはリモートホストへ接続）するとメッセージチャネルを設定できます。", "로컬 Nola Server를 시작하거나 원격 호스트에 연결하면 메시징 채널을 구성할 수 있습니다.", "Starten Sie den lokalen Nola Server (oder verbinden Sie einen Remote-Host), um Nachrichtenkanäle zu konfigurieren.", "Inicia el Nola Server local (o conecta un host remoto) para configurar y administrar los canales de mensajería.", "Démarrez le Nola Server local (ou connectez un hôte distant) pour configurer les canaux de messagerie.", "Запустите локальный Nola Server (или подключите удалённый хост), чтобы настроить каналы сообщений.", "Inicie o Nola Server local (ou conecte-se a um host remoto) para configurar e gerenciar canais de mensagens.", "شغّل خادم Nola المحلي (أو اتصل بمضيف بعيد) لتهيئة قنوات المراسلة وإدارتها.", "Avvia il Nola Server locale (o connettiti a un host remoto) per configurare e gestire i canali di messaggistica.", "मैसेजिंग चैनल कॉन्फ़िगर और प्रबंधित करने के लिए स्थानीय Nola Server शुरू करें (या किसी रिमोट Host से कनेक्ट करें)।", "Jalankan Nola Server lokal (atau hubungkan ke host jarak jauh) untuk mengonfigurasi dan mengelola saluran perpesanan."]))
                        .font(.callout).foregroundStyle(secondaryText).fixedSize(horizontal: false, vertical: true)
                }
            }
            Spacer(minLength: 12)
            if case .starting = managedServer.state {
                ProgressView().controlSize(.regular)
            } else {
                Button { onStartLocalServer() } label: {
                    Label(macL9(["启动本地 Nola Server", "啟動本機 Nola Server", "Start Local Nola Server", "ローカル Nola Server を起動", "로컬 Nola Server 시작", "Lokalen Nola Server starten", "Iniciar Nola Server local", "Démarrer le Nola Server local", "Запустить локальный Nola Server", "Iniciar servidor Nola local", "بدء خادم Nola المحلي", "Avvia server Nola locale", "स्थानीय Nola सर्वर शुरू करें", "Mulai Server Nola Lokal"]), systemImage: "play.fill")
                }.buttonStyle(.nolaProminent).controlSize(.regular)
            }
        }
        .padding(16)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(MacDesignColor.brand.opacity(0.28), lineWidth: 1))
    }

    private var configDetailView: some View {
        VStack(spacing: 0) {
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if let errorMessage { MacMessagingBanner(text: errorMessage, icon: "exclamationmark.triangle.fill", color: .red) }
                    if let noticeMessage { MacMessagingBanner(text: noticeMessage, icon: "checkmark.circle.fill", color: .green) }
                    if !isEditingExisting { newChannelPlatformPicker }
                    quickSetupGuideCard
                    connectionCredentialsCard
                    if draftKind == "weixin" { weixinQrCard }
                    accessControlCard
                }.padding(22)
            }
            Divider()
            HStack {
                if let cid = selectedChannelId {
                    Button(role: .destructive) { Task { await deleteChannel(cid) } } label: {
                        Label(macSettingsText("mac.im.delete_channel", "Delete Channel"), systemImage: "trash")
                    }.buttonStyle(MacActionButtonStyle()).controlSize(.regular)
                }
                Spacer()
                Button(isSaving ? macSettingsText("mac.im.saving", "Saving…") : macSettingsText("mac.im.save_channel", "Save Channel")) {
                    Task { await saveChannel() }
                }.buttonStyle(.nolaProminent).controlSize(.regular).disabled(isSaving || isSavingAccess || !isServerAvailable)
            }.padding(.horizontal, 22).padding(.vertical, 14)
        }
    }

    private var newChannelPlatformPicker: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(macSettingsText("mac.im.choose_platform", "Choose Platform")).font(.headline).foregroundStyle(primaryText)
            HStack(spacing: 10) {
                ForEach(MacMessagingPlatformMeta.all) { p in
                    let active = draftKind == p.id
                    Button {
                        draftKind = p.id
                        if p.id == "lark" { draftFeishuDomain = "https://open.larksuite.com" }
                        else if p.id == "feishu" { draftFeishuDomain = "https://open.feishu.cn" }
                    } label: {
                        VStack(alignment: .leading, spacing: 8) {
                            HStack {
                                Image(systemName: p.icon).font(.system(size: 15, weight: .semibold)).foregroundStyle(p.accent)
                                Spacer()
                                Text(p.transport).font(.subheadline).foregroundStyle(secondaryText)
                            }
                            Text(p.name).font(.body.weight(.semibold)).foregroundStyle(primaryText)
                        }
                        .padding(12).frame(maxWidth: .infinity, alignment: .leading)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(active ? p.accent.opacity(0.12) : MacDesignColor.subtleFill))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(active ? p.accent : Color.primary.opacity(0.08), lineWidth: active ? 1.5 : 1))
                    }.buttonStyle(.plain)
                }
            }
        }
    }

    @ViewBuilder private var quickSetupGuideCard: some View {
        let guideSteps = MacMessagingPlatformMeta.guideSteps(for: draftKind)
        if !guideSteps.isEmpty {
            let stepAccent = MacMessagingPlatformMeta.accent(for: draftKind)
            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 8) {
                    Image(systemName: "list.number").font(.headline).foregroundStyle(stepAccent)
                    Text(String(format: macSettingsText("mac.im.guide.title", "Quick Setup · %@"), MacMessagingPlatformMeta.displayName(for: draftKind)))
                        .font(.headline).foregroundStyle(primaryText)
                    Spacer()
                }
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(Array(guideSteps.enumerated()), id: \.offset) { index, step in
                        HStack(alignment: .top, spacing: 12) {
                            Text("\(index + 1)").font(.subheadline.weight(.bold)).foregroundStyle(.white)
                                .frame(width: 24, height: 24).background(stepAccent, in: Circle())
                            Text(step).font(.callout).foregroundStyle(primaryText.opacity(0.9))
                                .fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
            .padding(16)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(stepAccent.opacity(colorScheme == .dark ? 0.12 : 0.06)))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(stepAccent.opacity(colorScheme == .dark ? 0.34 : 0.22), lineWidth: 1))
        }
    }

    private var connectionCredentialsCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(macSettingsText("mac.im.connection.title", "Connection & Credentials"), systemImage: "key.fill").font(.headline)
                Spacer()
                Toggle(macSettingsText("mac.im.enabled", "Enabled"), isOn: $draftEnabled).toggleStyle(.switch).controlSize(.regular)
            }
            HStack(spacing: 14) {
                MacMessagingLabeledField(label: macSettingsText("mac.im.channel_id", "Channel ID"), placeholder: macSettingsText("mac.im.channel_id.placeholder", "e.g. my_tg"), text: $draftId, secondaryText: secondaryText, disabled: isEditingExisting)
                MacMessagingLabeledField(label: macSettingsText("mac.im.display_name", "Display Name"), placeholder: MacMessagingPlatformMeta.displayName(for: draftKind), text: $draftName, secondaryText: secondaryText)
            }
            if draftKind == "telegram" {
                MacMessagingLabeledField(label: macSettingsText("mac.im.bot_token.label", "Bot Token (@BotFather · stored in Vault)"),
                    placeholder: isEditingExisting ? macSettingsText("mac.im.bot_token.keep_placeholder", "Leave blank to keep saved token") : "123456:ABC-DEF...",
                    text: $draftSecret, secondaryText: secondaryText, isSecure: true)
            } else if draftKind == "feishu" || draftKind == "lark" {
                HStack(spacing: 14) {
                    MacMessagingLabeledField(label: macSettingsText("mac.im.app_id", "App ID"), placeholder: "cli_...", text: $draftFeishuAppId, secondaryText: secondaryText)
                    MacMessagingLabeledField(label: macSettingsText("mac.im.app_secret.label", "App Secret (Vault)"),
                        placeholder: isEditingExisting ? macSettingsText("mac.im.app_secret.keep_placeholder", "Leave blank to keep") : macSettingsText("mac.im.app_secret.placeholder", "Secret"),
                        text: $draftSecret, secondaryText: secondaryText, isSecure: true)
                }
                MacMessagingLabeledField(label: macSettingsText("mac.im.api_domain", "API Domain"), placeholder: "https://open.feishu.cn", text: $draftFeishuDomain, secondaryText: secondaryText)
            } else if draftKind == "weixin" {
                MacMessagingLabeledField(label: macSettingsText("mac.im.ilink_base_url", "iLink Base URL"), placeholder: "https://ilinkai.weixin.qq.com", text: $draftWeixinBaseUrl, secondaryText: secondaryText)
            }
        }
        .padding(18)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    private var weixinQrCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack {
                Label(macSettingsText("mac.im.weixin.qr.title", "WeChat Official iLink QR Login"), systemImage: "qrcode").font(.headline)
                Spacer()
                Button { startWeixinQr() } label: {
                    HStack(spacing: 8) {
                        if qrLoading { ProgressView().controlSize(.regular) }
                        Text(qrLoading ? macSettingsText("mac.im.weixin.qr.waiting", "Waiting for scan…") : macSettingsText("mac.im.weixin.qr.generate", "Generate QR Code"))
                    }
                }.buttonStyle(.nolaProminent).controlSize(.regular).disabled(qrLoading || !isServerAvailable)
            }
            if let qrImage {
                HStack(alignment: .center, spacing: 18) {
                    Image(nsImage: qrImage).interpolation(.none).resizable().frame(width: 164, height: 164)
                        .padding(10).background(Color.white, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
                        .shadow(color: .black.opacity(0.08), radius: 6, y: 2)
                    VStack(alignment: .leading, spacing: 10) {
                        Text(qrStatusText.isEmpty ? macSettingsText("mac.im.weixin.qr.prompt", "Scan with WeChat on your phone to bind.") : qrStatusText)
                            .font(.body.weight(.medium)).foregroundStyle(qrConfirmed ? .green : primaryText)
                        Text(qrContentUrl).font(.system(.callout, design: .monospaced)).foregroundStyle(secondaryText).lineLimit(3).textSelection(.enabled)
                        Button {
                            NSPasteboard.general.clearContents(); NSPasteboard.general.setString(qrContentUrl, forType: .string)
                            noticeMessage = macSettingsText("mac.im.weixin.qr.copied", "QR link copied")
                        } label: { Label(macSettingsText("mac.im.weixin.qr.copy_link", "Copy Scan Link"), systemImage: "doc.on.doc") }
                            .buttonStyle(MacActionButtonStyle()).controlSize(.regular)
                    }
                }
            }
        }
        .padding(18)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    private var accessControlCard: some View {
        VStack(alignment: .leading, spacing: 14) {
            Label(macSettingsText("mac.im.access.title", "DM Access Control & Pairing"), systemImage: "lock.shield.fill").font(.headline)
            MacMessagingDmPairingToggleRow(
                isBlocking: $draftBlockUnknownDm, primaryText: primaryText, secondaryText: secondaryText,
                disabled: isLoadingAccess || isSavingAccess || !isServerAvailable,
                caption: macL9(["开启后，陌生用户发送私信时会自动拦截并回复 6 位配对码，需在下方批准后才能与 Nola 对话；关闭则允许所有人直接私聊。", "開啟後，陌生使用者傳送私訊時會自動攔截並回覆 6 位配對碼，須在下方核准後才能與 Nola 對話；關閉則允許所有人直接私訊。", "When enabled, unknown senders are blocked and receive a 6-digit pairing code to approve below. Turn off to allow all DMs directly.", "有効にすると、未知の送信者はブロックされ、下で承認する 6 桁のペアリングコードが返信されます。オフにするとすべての DM を許可します。", "활성화하면 알 수 없는 발신자가 차단되고 아래에서 승인할 6자리 페어링 코드가 회신됩니다. 끄면 모든 DM을 직접 허용합니다.", "Wenn aktiviert, werden unbekannte Absender blockiert und erhalten einen 6-stelligen Kopplungscode zur Genehmigung unten.", "Cuando está activado, los remitentes desconocidos se bloquean y reciben un código de 6 dígitos para aprobar abajo.", "Une fois activé, les expéditeurs inconnus sont bloqués et reçoivent un code à 6 chiffres à approuver ci-dessous.", "При включении незнакомые отправители блокируются и получают 6-значный код сопряжения для одобрения ниже.", "Quando ativado, remetentes desconhecidos são bloqueados e recebem um código de pareamento de 6 dígitos para aprovar abaixo. Desative para permitir todas as DMs diretamente.", "عند التمكين، يُحظر المرسلون غير المعروفين ويتلقون رمز اقتران من 6 أرقام للموافقة عليه أدناه. أوقف التشغيل للسماح بجميع الرسائل المباشرة مباشرةً.", "Quando abilitato, i mittenti sconosciuti vengono bloccati e ricevono un codice di abbinamento a 6 cifre da approvare qui sotto. Disattiva per consentire direttamente tutti i DM.", "सक्षम होने पर, अज्ञात प्रेषक ब्लॉक कर दिए जाते हैं और उन्हें नीचे स्वीकृत करने के लिए 6-अंकीय पेयरिंग कोड मिलता है। सभी DM को सीधे अनुमति देने के लिए इसे बंद करें।", "Saat diaktifkan, pengirim tak dikenal akan diblokir dan menerima kode penyandingan 6 digit untuk disetujui di bawah. Matikan untuk langsung mengizinkan semua DM."]))
            MacMessagingLabeledField(label: macSettingsText("mac.im.access.allowed_users", "Allowed Sender IDs (comma-separated)"), placeholder: "user_1, user_2", text: $draftAllowedUsers, secondaryText: secondaryText)
            if !pendingPairings.isEmpty {
                Divider()
                Text(macSettingsText("mac.im.access.pending_pairings", "Pending Pairing Requests")).font(.subheadline.weight(.semibold)).foregroundStyle(secondaryText)
                ForEach(pendingPairings) { p in
                    HStack(spacing: 12) {
                        Text(p.code).font(.system(.callout, design: .monospaced).weight(.bold))
                            .padding(.horizontal, 10).padding(.vertical, 4)
                            .background(MacDesignColor.brand.opacity(0.14), in: RoundedRectangle(cornerRadius: 8, style: .continuous))
                        Text(p.senderId).font(.callout).foregroundStyle(secondaryText).lineLimit(1)
                        Spacer()
                        if let cid = selectedChannelId {
                            Button(macSettingsText("mac.im.access.approve", "Approve")) { Task { await approvePairing(channelId: cid, code: p.code) } }
                                .buttonStyle(.nolaProminent).controlSize(.regular)
                        }
                    }
                }
            }
        }
        .padding(18)
        .background(MacDesignColor.subtleFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    private func openSessionInMainChat(_ sessionId: String) {
        MacMainChatNavigationHandoff.openConversationInMainWorkspace(conversationID: sessionId, openWindow: openWindow)
    }

    private var openInChatLabel: String {
        macL9(["在主对话中打开", "在主對話中開啟", "Open in Chat", "チャットで開く", "채팅에서 열기", "Im Chat öffnen", "Abrir en el chat", "Ouvrir dans le chat", "Открыть в чате", "Abrir no Chat", "فتح في الدردشة", "Apri nella Chat", "चैट में खोलें", "Buka di Obrolan"])
    }

    private var historyDetailView: some View {
        VStack(spacing: 0) {
            if let conversationsError { MacMessagingBanner(text: conversationsError, icon: "exclamationmark.triangle.fill", color: .red).padding(16) }
            if isLoadingConversations && conversations.isEmpty {
                VStack(spacing: 12) {
                    ProgressView().controlSize(.regular)
                    Text(macL9(["正在加载会话记录…", "正在載入對話紀錄…", "Loading conversations…", "会話を読み込んでいます…", "대화를 불러오는 중…", "Gespräche werden geladen…", "Cargando conversaciones…", "Chargement des conversations…", "Загрузка диалогов…", "Carregando conversas…", "جارٍ تحميل المحادثات…", "Caricamento conversazioni…", "बातचीत सूची लोड हो रही है…", "Memuat percakapan…"])).font(.callout).foregroundStyle(secondaryText)
                }.frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if conversations.isEmpty {
                VStack(spacing: 12) {
                    Image(systemName: "bubble.left.and.bubble.right").font(.largeTitle).foregroundStyle(.tertiary)
                    Text(macL9(["该渠道暂无会话记录", "此管道尚無對話紀錄", "No conversations on this channel yet", "このチャネルにはまだ会話がありません", "이 채널에는 아직 대화가 없습니다", "Noch keine Gespräche in diesem Kanal", "Aún no hay conversaciones en este canal", "Aucune conversation sur ce canal pour le moment", "В этом канале пока нет диалогов", "Nenhuma conversa neste canal ainda", "لا توجد محادثات على هذه القناة بعد", "Nessuna conversazione su questo canale ancora", "इस चैनल पर अभी कोई बातचीत नहीं है", "Belum ada percakapan di saluran ini"])).font(.headline).foregroundStyle(primaryText)
                    Text(macL9(["当用户通过此渠道向 Nola 发送消息后，完整会话和历史消息将显示在这里。", "當使用者透過此管道向 Nola 傳送訊息後，完整對話與歷史訊息將顯示於此。", "Once users message Nola through this channel, their conversations and message history will appear here.", "ユーザーがこのチャネル経由で Nola にメッセージを送ると、会話と履歴がここに表示されます。", "사용자가 이 채널을 통해 Nola에 메시지를 보내면 대화와 기록이 여기에 표시됩니다.", "Sobald Nutzer über diesen Kanal Nachrichten senden, erscheinen Gespräche und Verlauf hier.", "Cuando los usuarios envíen mensajes por este canal, sus conversaciones aparecerán aquí.", "Dès que des utilisateurs écriront via ce canal, leurs conversations apparaîtront ici.", "Когда пользователи напишут через этот канал, диалоги и история появятся здесь.", "Assim que os usuários enviarem mensagens ao Nola por este canal, suas conversas e o histórico de mensagens aparecerão aqui.", "بمجرد أن يراسل المستخدمون Nola عبر هذه القناة، ستظهر محادثاتهم وسجل رسائلهم هنا.", "Quando gli utenti invieranno messaggi a Nola tramite questo canale, le loro conversazioni e la cronologia dei messaggi appariranno qui.", "जब उपयोगकर्ता इस चैनल के माध्यम से Nola को संदेश भेजेंगे, तो उनकी बातचीत और संदेश इतिहास यहाँ दिखाई देगा।", "Setelah pengguna mengirim pesan ke Nola melalui saluran ini, percakapan dan riwayat pesan mereka akan muncul di sini."]))
                        .font(.callout).foregroundStyle(secondaryText).multilineTextAlignment(.center).frame(maxWidth: 420)
                }.frame(maxWidth: .infinity, maxHeight: .infinity).padding(24)
            } else if let activeConv = conversations.first(where: { $0.session_id == selectedSessionId }) {
                conversationTranscriptView(activeConv)
            } else {
                conversationListView
            }
        }
    }

    private func conversationTranscriptView(_ activeConv: MacMessagingChannelConversation) -> some View {
        let senderMeta = deduplicatedSenderMeta(sender: activeConv.sender, chatId: activeConv.chat_id)
        return VStack(spacing: 0) {
            HStack(alignment: .center, spacing: 12) {
                Button { selectedSessionId = nil; messages = []; messagesError = nil } label: {
                    Label(macL9(["返回", "返回", "Back", "戻る", "뒤로", "Zurück", "Volver", "Retour", "Назад", "Voltar", "رجوع", "Indietro", "वापस", "Kembali"]), systemImage: "chevron.backward")
                }.buttonStyle(MacActionButtonStyle()).controlSize(.small).fixedSize()
                VStack(alignment: .leading, spacing: 2) {
                    Text(activeConv.title.isEmpty ? (senderMeta.isEmpty ? activeConv.session_id : senderMeta) : activeConv.title)
                        .font(.headline).foregroundStyle(primaryText).lineLimit(1)
                    if !senderMeta.isEmpty { Text(senderMeta).font(.caption).foregroundStyle(secondaryText).lineLimit(1) }
                }.frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
                Text(String(format: macL9(["%lld 条消息", "%lld 則訊息", "%lld messages", "%lld 件のメッセージ", "%lld개 메시지", "%lld Nachrichten", "%lld mensajes", "%lld messages", "%lld сообщ.", "%lld mensagens", "%lld رسالة", "%lld messaggi", "%lld संदेश", "%lld pesan"]), Int64(activeConv.message_count)))
                    .font(.callout).foregroundStyle(secondaryText).lineLimit(1).fixedSize()
                Button { openSessionInMainChat(activeConv.session_id) } label: {
                    Label(openInChatLabel, systemImage: "arrow.up.forward.app").lineLimit(1)
                }.buttonStyle(.nolaProminent).controlSize(.regular).fixedSize()
            }.padding(.horizontal, 20).padding(.vertical, 12)
            Divider()
            if let messagesError {
                MacMessagingBanner(text: messagesError, icon: "exclamationmark.triangle.fill", color: .red).padding(16)
            } else if isLoadingMessages {
                ProgressView().controlSize(.regular).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else if messages.isEmpty {
                Text(macL9(["该会话暂无消息内容。", "此對話尚無訊息內容。", "No messages in this conversation yet.", "この会話にはまだメッセージがありません。", "이 대화에는 아직 메시지가 없습니다.", "Noch keine Nachrichten in diesem Gespräch.", "Aún no hay mensajes en esta conversación.", "Aucun message dans cette conversation.", "В этом диалоге пока нет сообщений.", "Ainda não há mensagens nesta conversa.", "لا توجد رسائل في هذه المحادثة بعد.", "Ancora nessun messaggio in questa conversazione.", "इस बातचीत में अभी तक कोई संदेश नहीं है।", "Belum ada pesan dalam percakapan ini."]))
                    .font(.callout).foregroundStyle(secondaryText).frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 22) {
                        ForEach(messages) { msg in
                            let ts = formatTimestampMs(msg.created_at_ms)
                            if msg.direction == "outbound" {
                                VStack(alignment: .leading, spacing: 8) {
                                    AppleConversationSignature()
                                    MacMarkdownView(markdown: msg.text, isStreaming: false, animatesAppends: false)
                                    if !ts.isEmpty { Text(ts).font(.caption).foregroundStyle(secondaryText.opacity(0.8)).lineLimit(1) }
                                }.frame(maxWidth: .infinity, alignment: .leading)
                            } else {
                                let senderLabel = msg.sender.isEmpty ? macL9(["用户", "使用者", "User", "ユーザー", "사용자", "Benutzer", "Usuario", "Utilisateur", "Пользователь", "Usuário", "المستخدم", "Utente", "उपयोगकर्ता", "Pengguna"]) : msg.sender
                                let bubbleShape = UnevenRoundedRectangle(topLeadingRadius: 18, bottomLeadingRadius: 18, bottomTrailingRadius: 6, topTrailingRadius: 18, style: .continuous)
                                HStack(alignment: .top, spacing: 0) {
                                    Spacer(minLength: 80)
                                    VStack(alignment: .trailing, spacing: 5) {
                                        Text(msg.text).font(.body).foregroundStyle(MacDesignColor.userBubbleInk)
                                            .lineSpacing(MacMarkdownTypography.lineSpacing).textSelection(.enabled)
                                            .fixedSize(horizontal: false, vertical: true).padding(.horizontal, 16).padding(.vertical, 11)
                                            .background { bubbleShape.fill(MacDesignColor.userBubble).overlay { bubbleShape.strokeBorder(MacDesignColor.userBubbleBorder, lineWidth: 0.75) } }
                                        Text(ts.isEmpty ? senderLabel : "\(senderLabel) · \(ts)").font(.caption).foregroundStyle(secondaryText.opacity(0.8)).lineLimit(1)
                                    }
                                }
                            }
                        }
                    }.padding(.horizontal, 24).padding(.vertical, 20)
                }
            }
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var conversationListView: some View {
        ScrollView {
            LazyVStack(spacing: 10) {
                ForEach(conversations) { conv in
                    let senderMeta = deduplicatedSenderMeta(sender: conv.sender, chatId: conv.chat_id)
                    let ts = formatTimestampMs(conv.updated_at_ms > 0 ? conv.updated_at_ms : conv.created_at_ms)
                    HStack(alignment: .center, spacing: 14) {
                        Button { if let cid = selectedChannelId { selectConversation(conv, channelID: cid) } } label: {
                            VStack(alignment: .leading, spacing: 5) {
                                HStack(alignment: .center, spacing: 8) {
                                    Text(conv.title.isEmpty ? (senderMeta.isEmpty ? conv.session_id : senderMeta) : conv.title).font(.body.weight(.semibold)).foregroundStyle(primaryText).lineLimit(1)
                                    Text("\(conv.message_count)").font(.caption.weight(.semibold)).foregroundStyle(MacDesignColor.brand)
                                        .padding(.horizontal, 8).padding(.vertical, 2).background(MacDesignColor.brand.opacity(0.14), in: Capsule()).fixedSize()
                                    Spacer(minLength: 8)
                                    if !ts.isEmpty { Text(ts).font(.caption).foregroundStyle(secondaryText.opacity(0.85)).lineLimit(1).fixedSize() }
                                }
                                if !senderMeta.isEmpty { Text(senderMeta).font(.caption).foregroundStyle(secondaryText).lineLimit(1) }
                                if !conv.last_message_preview.isEmpty {
                                    Text(conv.last_message_preview).font(.callout).foregroundStyle(secondaryText).lineLimit(2).fixedSize(horizontal: false, vertical: true)
                                }
                            }.frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                        }.buttonStyle(.plain)
                        Button { openSessionInMainChat(conv.session_id) } label: {
                            Label(openInChatLabel, systemImage: "arrow.up.forward.app").lineLimit(1)
                        }.buttonStyle(MacActionButtonStyle()).controlSize(.small).fixedSize()
                        Image(systemName: "chevron.forward").font(.caption.weight(.semibold)).foregroundStyle(.tertiary)
                    }
                    .padding(.horizontal, 16).padding(.vertical, 13)
                    .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(MacDesignColor.subtleFill.opacity(0.65)))
                    .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(Color.primary.opacity(0.08), lineWidth: 1))
                }
            }.padding(20)
        }
    }

    private func resetTransientChannelState() {
        cancelAllTasks(); qrLoading = false; qrImage = nil; qrContentUrl = ""; qrStatusText = ""; qrConfirmed = false
        errorMessage = nil; noticeMessage = nil; conversations = []; selectedSessionId = nil; messages = []
        conversationsError = nil; messagesError = nil; isSavingAccess = false; lastLoadedBlockUnknownDm = nil
    }

    private func beginNewChannel(kind: String) {
        resetTransientChannelState(); selectedChannelId = nil; detailTab = .config; draftKind = kind
        draftId = ""; draftName = ""; draftSecret = ""; draftFeishuAppId = ""
        draftFeishuDomain = kind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn"
        draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"; isLoadingAccess = false
        draftBlockUnknownDm = true; draftAllowedUsers = ""; draftEnabled = true; pendingPairings = []
    }

    private func selectChannel(_ ch: MacMessagingChannelItem) {
        resetTransientChannelState(); selectedChannelId = ch.id; draftKind = ch.kind; draftId = ch.id
        draftName = ch.displayName; draftSecret = ""; draftEnabled = ch.enabled; isLoadingAccess = true
        let channelId = ch.id
        accessLoadTask = Task { await loadAccess(for: channelId) }
        if detailTab == .history { scheduleLoadConversations(for: channelId) }
    }

    private func scheduleLoadConversations(for channelId: String) {
        historyLoadTask?.cancel(); messagesLoadTask?.cancel()
        historyLoadTask = Task {
            isLoadingConversations = true; conversationsError = nil
            defer { if selectedChannelId == channelId && !Task.isCancelled { isLoadingConversations = false } }
            do {
                let loaded = try await MacRemoteHostService.shared.fetchMessagingChannelConversations(id: channelId)
                guard selectedChannelId == channelId && !Task.isCancelled else { return }
                conversations = loaded
                if let current = selectedSessionId, let match = loaded.first(where: { $0.session_id == current }) {
                    selectConversation(match, channelID: channelId)
                } else { selectedSessionId = nil; messages = [] }
            } catch is CancellationError { return }
            catch { if selectedChannelId == channelId && !Task.isCancelled { conversationsError = macRemoteHostUserFacingError(error) } }
        }
    }

    private func selectConversation(_ conv: MacMessagingChannelConversation, channelID: String) {
        selectedSessionId = conv.session_id; messagesLoadTask?.cancel()
        let targetSessionID = conv.session_id
        messagesLoadTask = Task {
            isLoadingMessages = true; messagesError = nil
            defer { if selectedSessionId == targetSessionID && !Task.isCancelled { isLoadingMessages = false } }
            do {
                let loaded = try await MacRemoteHostService.shared.fetchMessagingChannelMessages(channelID: channelID, sessionID: targetSessionID)
                guard selectedChannelId == channelID && selectedSessionId == targetSessionID && !Task.isCancelled else { return }
                messages = loaded
            } catch is CancellationError { return }
            catch { if selectedChannelId == channelID && selectedSessionId == targetSessionID && !Task.isCancelled { messagesError = macRemoteHostUserFacingError(error); messages = [] } }
        }
    }

    private func loadChannels() async {
        isLoading = true; errorMessage = nil; defer { isLoading = false }
        do {
            let loaded = try await MacRemoteHostService.shared.fetchMessagingChannels()
            channels = loaded
            if let current = selectedChannelId, let match = loaded.first(where: { $0.id == current }) { selectChannel(match) }
            else if selectedChannelId == nil, let first = loaded.first { selectChannel(first) }
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }

    private func loadAccess(for channelId: String) async {
        isLoadingAccess = true
        defer { if selectedChannelId == channelId && !Task.isCancelled { isLoadingAccess = false } }
        do {
            let access = try await MacRemoteHostService.shared.fetchMessagingChannelAccess(id: channelId)
            guard selectedChannelId == channelId && !Task.isCancelled else { return }
            let blockUnknown = !access.openDm
            lastLoadedBlockUnknownDm = blockUnknown; draftBlockUnknownDm = blockUnknown
            draftAllowedUsers = access.allowedUsers.joined(separator: ", ")
            draftFeishuAppId = access.feishuAppId ?? ""
            draftFeishuDomain = access.feishuDomain ?? (draftKind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn")
            draftWeixinBaseUrl = access.weixinBaseUrl ?? "https://ilinkai.weixin.qq.com"
            pendingPairings = access.pendingPairings
        } catch is CancellationError { return }
        catch {
            guard selectedChannelId == channelId && !Task.isCancelled else { return }
            lastLoadedBlockUnknownDm = nil; draftBlockUnknownDm = true; draftAllowedUsers = ""; pendingPairings = []
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func persistBlockUnknownDm(_ nextBlock: Bool) async {
        guard let channelId = selectedChannelId, !isLoadingAccess, !isSavingAccess, !isSaving, isServerAvailable,
              let previousValue = lastLoadedBlockUnknownDm, nextBlock != previousValue else { return }
        isSavingAccess = true; errorMessage = nil
        defer { if selectedChannelId == channelId { isSavingAccess = false } }
        do {
            try await MacRemoteHostService.shared.updateMessagingChannelOpenDm(id: channelId, openDm: !nextBlock)
            if selectedChannelId == channelId { lastLoadedBlockUnknownDm = nextBlock }
        } catch {
            guard selectedChannelId == channelId else { return }
            lastLoadedBlockUnknownDm = previousValue; draftBlockUnknownDm = previousValue
            errorMessage = macRemoteHostUserFacingError(error)
        }
    }

    private func approvePairing(channelId: String, code: String) async {
        errorMessage = nil
        do {
            try await MacRemoteHostService.shared.approveMessagingPairing(channelId: channelId, codeOrSender: code)
            noticeMessage = String(format: macSettingsText("mac.im.notice.approved", "Approved %@"), code)
            await loadAccess(for: channelId)
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }

    private func deleteChannel(_ id: String) async {
        errorMessage = nil
        do {
            try await MacRemoteHostService.shared.deleteMessagingChannel(id: id)
            beginNewChannel(kind: "telegram"); await loadChannels()
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }

    private func saveChannel() async {
        let trimmed = draftId.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedId = trimmed.isEmpty ? "ch_\(draftKind)_\(UUID().uuidString.prefix(8).lowercased())" : trimmed
        isSaving = true; errorMessage = nil; noticeMessage = nil; defer { isSaving = false }
        let allowed = draftAllowedUsers.split(whereSeparator: { $0 == "," || $0.isWhitespace }).map(String.init).filter { !$0.isEmpty }
        do {
            try await MacRemoteHostService.shared.saveMessagingChannel(
                id: resolvedId, kind: draftKind, displayName: draftName.trimmingCharacters(in: .whitespacesAndNewlines),
                secret: draftSecret, feishuAppId: (draftKind == "feishu" || draftKind == "lark") ? draftFeishuAppId : nil,
                feishuDomain: (draftKind == "feishu" || draftKind == "lark") ? draftFeishuDomain : nil,
                weixinBaseUrl: draftKind == "weixin" ? draftWeixinBaseUrl : nil,
                openDm: !draftBlockUnknownDm, allowedUsers: allowed, enabled: draftEnabled)
            selectedChannelId = resolvedId; draftId = resolvedId; draftSecret = ""; lastLoadedBlockUnknownDm = draftBlockUnknownDm
            noticeMessage = String(format: macSettingsText("mac.im.notice.saved", "Saved %@"), resolvedId)
            await loadChannels()
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }

    private func startWeixinQr() {
        qrPollTask?.cancel()
        let resolvedId = MacMessagingWeixinQrHelper.resolvedChannelId(draftId); draftId = resolvedId
        let targetSelectedChannelId = selectedChannelId, initialBaseUrl = draftWeixinBaseUrl
        qrLoading = true; errorMessage = nil; qrStatusText = ""; qrConfirmed = false
        qrPollTask = Task {
            let isStillTarget: () -> Bool = { !Task.isCancelled && draftKind == "weixin" && draftId == resolvedId && (selectedChannelId == targetSelectedChannelId || selectedChannelId == resolvedId) }
            defer { if isStillTarget() { qrLoading = false; qrPollTask = nil } }
            await MacMessagingWeixinQrHelper.runLoginLoop(
                channelId: resolvedId, baseUrl: initialBaseUrl, qrScale: 6, isStillTarget: isStillTarget,
                onQrReady: { url, img in qrContentUrl = url; qrImage = img; qrStatusText = macSettingsText("mac.im.weixin.qr.scanning", "Scan with WeChat on your phone…") },
                onConfirmed: { qrConfirmed = true; qrStatusText = macSettingsText("mac.im.weixin.qr.bound", "WeChat bound! Token saved to Vault."); if isStillTarget() { await saveChannel() } },
                onExpired: { qrStatusText = macSettingsText("mac.im.weixin.qr.expired", "QR code expired. Generate a new one.") },
                onTimeout: { qrStatusText = macSettingsText("mac.im.weixin.qr.timeout", "QR code timed out.") },
                onError: { errorMessage = $0 })
        }
    }
}

private struct MacMessagingPairingStatusPill: View {
    let isBlocking: Bool; @Environment(\.colorScheme) private var colorScheme
    var body: some View {
        let tint: Color = isBlocking ? .green : .orange
        HStack(spacing: 5) {
            Circle().fill(tint).frame(width: 6, height: 6)
            Text(isBlocking
                 ? macL9(["已开启 · 默认拦截", "已開啟 · 預設攔截", "ON · Blocking Unknown DMs", "オン · 未知の DM をブロック", "켜짐 · 기본 차단", "EIN · Standardmäßig blockiert", "ACTIVO · Bloqueo predeterminado", "ACTIVÉ · Blocage par défaut", "ВКЛ · Блокировка по умолчанию", "ATIVADO · Bloqueando DMs desconhecidas", "تشغيل · حظر الرسائل المباشرة المجهولة", "ON · DM sconosciuti bloccati", "चालू · अज्ञात DM अवरुद्ध हैं", "AKTIF · Blokir DM Tak Dikenal"])
                 : macL9(["已关闭 · 允许直接私信", "已關閉 · 允許直接私訊", "OFF · Allowing All DMs", "オフ · すべての DM を許可", "꺼짐 · 모든 DM 허용", "AUS · Alle DMs erlaubt", "INACTIVO · Todos los DM permitidos", "DÉSACTIVÉ · Tous les DM autorisés", "ВЫКЛ · Все ЛС разрешены", "DESATIVADO · Permitindo todas as DMs", "إيقاف · السماح بكل الرسائل المباشرة", "OFF · Tutti i DM consentiti", "बंद · सभी DM की अनुमति है", "NONAKTIF · Izinkan Semua DM"]))
                .font(.caption.weight(.semibold)).foregroundStyle(tint)
        }.padding(.horizontal, 9).padding(.vertical, 4).background(tint.opacity(colorScheme == .dark ? 0.18 : 0.12), in: Capsule())
    }
}

private struct MacMessagingDmPairingToggleRow: View {
    @Binding var isBlocking: Bool; let primaryText: Color; let secondaryText: Color; var disabled = false; let caption: String
    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 10) {
                Toggle(isOn: $isBlocking) {
                    Text(macL9(["默认拦截所有私信并生成配对码", "預設攔截所有私訊並產生配對碼", "Block unknown DMs & require pairing code", "未知の DM をブロックしてペアリングコードを生成", "알 수 없는 DM 차단 및 페어링 코드 생성", "Unbekannte DMs blockieren & Kopplungscode erzeugen", "Bloquear DM desconocidos y generar código de emparejamiento", "Bloquer les DM inconnus et générer un code d’appairage", "Блокировать незнакомые ЛС и создавать код сопряжения", "Bloquear DMs desconhecidas e exigir código de pareamento", "حظر الرسائل المباشرة غير المعروفة وطلب رمز الاقتران", "Blocca i DM sconosciuti e richiedi il codice di abbinamento", "अज्ञात DM ब्लॉक करें और पेयरिंग कोड आवश्यक करें", "Blokir DM tak dikenal & wajibkan kode penyandingan"]))
                        .font(.body.weight(.medium)).foregroundStyle(primaryText)
                }.toggleStyle(.switch).controlSize(.regular).disabled(disabled)
                MacMessagingPairingStatusPill(isBlocking: isBlocking)
                Spacer(minLength: 0)
            }
            Text(caption).font(.callout).foregroundStyle(secondaryText).fixedSize(horizontal: false, vertical: true)
        }
    }
}

@MainActor
private enum MacMessagingWeixinQrHelper {
    static func resolvedChannelId(_ draftId: String) -> String {
        let t = draftId.trimmingCharacters(in: .whitespacesAndNewlines)
        return t.isEmpty ? "ch_weixin_\(UUID().uuidString.prefix(8).lowercased())" : t
    }
    static func makeQrImage(from text: String, scale: CGFloat) -> NSImage? {
        guard let data = text.data(using: .utf8), let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(data, forKey: "inputMessage"); filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let output = filter.outputImage else { return nil }
        let rep = NSCIImageRep(ciImage: output.transformed(by: CGAffineTransform(scaleX: scale, y: scale)))
        let img = NSImage(size: rep.size); img.addRepresentation(rep); return img
    }
    static func runLoginLoop(channelId: String, baseUrl: String, qrScale: CGFloat, isStillTarget: () -> Bool,
                             onQrReady: (String, NSImage?) -> Void, onConfirmed: () async -> Void,
                             onExpired: () -> Void, onTimeout: () -> Void, onError: (String) -> Void) async {
        do {
            try Task.checkCancellation()
            let qr = try await MacRemoteHostService.shared.startWeixinQrLogin(channelId: channelId, baseUrl: baseUrl)
            guard isStillTarget() else { return }
            onQrReady(qr.qrcodeImgContent, makeQrImage(from: qr.qrcodeImgContent, scale: qrScale))
            var pollBase = qr.baseUrl.isEmpty ? baseUrl : qr.baseUrl
            for _ in 0..<12 {
                guard !Task.isCancelled else { return }
                let st = try await MacRemoteHostService.shared.pollWeixinQrStatus(channelId: channelId, qrcode: qr.qrcode, baseUrl: pollBase)
                guard isStillTarget() else { return }
                if st.status == "scaned_but_redirect", let host = st.redirectHost, !host.isEmpty {
                    pollBase = host.hasPrefix("http") ? host : "https://\(host)"; continue
                }
                if st.confirmed || st.status == "confirmed" { await onConfirmed(); return }
                if st.status == "expired" { onExpired(); return }
            }
            if isStillTarget() { onTimeout() }
        } catch is CancellationError { return }
        catch { if isStillTarget() { onError(macRemoteHostUserFacingError(error)) } }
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
    @State private var draftBlockUnknownDm = true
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

    private var indigoAccent: Color { colorScheme == .dark ? Color(red: 0.486, green: 0.608, blue: 1.0) : Color(red: 0.310, green: 0.420, blue: 0.929) }
    private var primaryText: Color { colorScheme == .dark ? .white : .primary }
    private var secondaryText: Color { colorScheme == .dark ? .white.opacity(0.66) : .secondary }
    private var cardSurface: Color { colorScheme == .dark ? .white.opacity(0.05) : .black.opacity(0.025) }
    private var cardBorder: Color { colorScheme == .dark ? .white.opacity(0.11) : .black.opacity(0.09) }
    private var selectedPlatform: MacMessagingPlatformMeta { MacMessagingPlatformMeta.forKind(selectedKind) ?? MacMessagingPlatformMeta.all[0] }
    private var prepSteps: [String] { MacMessagingPlatformMeta.prepSteps(for: selectedKind) }
    private var stepTitles: [(Int, String)] { [
        (1, macSettingsText("mac.im.wizard.step1", "Choose Platform")),
        (2, macSettingsText("mac.im.wizard.step2", "Prepare Credentials")),
        (3, macSettingsText("mac.im.wizard.step3", "Connect & Test")),
        (4, macSettingsText("mac.im.wizard.step4", "Finish Pairing")),
    ] }

    private var isTelegramTokenValid: Bool {
        let parts = draftSecret.trimmingCharacters(in: .whitespacesAndNewlines).split(separator: ":", maxSplits: 1, omittingEmptySubsequences: false)
        return parts.count == 2 && !parts[0].isEmpty && !parts[1].isEmpty
    }
    private var isFeishuAppIdValid: Bool {
        let t = draftFeishuAppId.trimmingCharacters(in: .whitespacesAndNewlines); return t.hasPrefix("cli_") && t.count > 4
    }
    private var isFeishuSecretValid: Bool { !draftSecret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    private var canSubmitCredentials: Bool {
        switch selectedKind {
        case "telegram": isTelegramTokenValid && !isConnecting
        case "feishu", "lark": isFeishuAppIdValid && isFeishuSecretValid && !isConnecting
        default: false
        }
    }

    var body: some View {
        VStack(spacing: 0) {
            wizardHeader; Divider(); wizardProgressBar; Divider()
            ScrollView {
                VStack(alignment: .leading, spacing: 18) {
                    if let errorMessage { MacMessagingBanner(text: errorMessage, icon: "exclamationmark.triangle.fill", color: .red, font: .caption, cornerRadius: 10) }
                    switch currentStep {
                    case 1: step1PlatformGrid
                    case 2: step2PrepChecklist
                    case 3: if selectedKind == "weixin" { step3WeixinQrView } else { step3CredentialFormView }
                    default: step4SuccessView
                    }
                }.padding(.horizontal, 26).padding(.vertical, 22)
            }
            Divider(); wizardFooter
        }.frame(width: 780, height: 600).onDisappear { cancelWeixinTasks() }
    }

    private var wizardHeader: some View {
        HStack(spacing: 12) {
            MacMessagingIconTile(icon: "sparkles", accent: indigoAccent, size: 34, iconSize: 15, cornerRadius: 10, fillOpacity: 0.15)
            VStack(alignment: .leading, spacing: 2) {
                Text(macSettingsText("mac.im.wizard.title", "Add IM Channel")).font(.headline).foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.subtitle", "Guided 4-step setup · no public IP or server required")).font(.caption).foregroundStyle(secondaryText)
            }
            Spacer()
            Button { cancelWeixinTasks(); dismiss() } label: {
                Image(systemName: "xmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(secondaryText)
                    .frame(width: 26, height: 26).background(MacDesignColor.subtleFill, in: Circle())
            }.buttonStyle(.plain).keyboardShortcut(.cancelAction)
        }.padding(.horizontal, 24).padding(.vertical, 14)
    }

    private var wizardProgressBar: some View {
        HStack(spacing: 0) {
            ForEach(Array(stepTitles.enumerated()), id: \.offset) { idx, item in
                let (stepNum, title) = item
                let isCompleted = stepNum < currentStep || (currentStep == 4 && stepNum == 4)
                let isActive = stepNum == currentStep, canJumpBack = stepNum < currentStep && currentStep < 4
                Button {
                    if canJumpBack { cancelWeixinTasks(); errorMessage = nil; withAnimation(.easeInOut(duration: 0.18)) { currentStep = stepNum } }
                } label: {
                    HStack(spacing: 8) {
                        ZStack {
                            Circle().fill(isCompleted || isActive ? indigoAccent : .clear)
                                .overlay(Circle().stroke(isCompleted || isActive ? indigoAccent : cardBorder, lineWidth: 1.5))
                            if isCompleted && !isActive {
                                Image(systemName: "checkmark").font(.system(size: 10, weight: .bold)).foregroundStyle(.white)
                            } else {
                                Text("\(stepNum)").font(.system(size: 11, weight: .bold, design: .rounded)).foregroundStyle(isActive || isCompleted ? .white : secondaryText)
                            }
                        }.frame(width: 22, height: 22)
                        Text(title).font(.caption.weight(isActive ? .semibold : .medium))
                            .foregroundStyle(isActive ? primaryText : (isCompleted ? indigoAccent : secondaryText)).lineLimit(1)
                    }
                    .padding(.horizontal, 10).padding(.vertical, 6)
                    .background(Capsule().fill(isActive ? indigoAccent.opacity(colorScheme == .dark ? 0.18 : 0.10) : .clear))
                }.buttonStyle(.plain).disabled(!canJumpBack)
                if idx < stepTitles.count - 1 {
                    Rectangle().fill(stepNum < currentStep ? indigoAccent.opacity(0.65) : cardBorder).frame(height: 1.5).frame(maxWidth: .infinity).padding(.horizontal, 4)
                }
            }
        }.padding(.horizontal, 24).padding(.vertical, 11).background(colorScheme == .dark ? Color.white.opacity(0.02) : Color.black.opacity(0.015))
    }

    private var step1PlatformGrid: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(macSettingsText("mac.im.wizard.step1.heading", "Select a messaging platform")).font(.title3.weight(.semibold)).foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.step1.caption", "All platforms connect directly from your Mac without exposing local ports.")).font(.callout).foregroundStyle(secondaryText)
            }
            LazyVGrid(columns: [GridItem(.flexible(), spacing: 14), GridItem(.flexible(), spacing: 14)], spacing: 14) {
                ForEach(MacMessagingPlatformMeta.all) { p in
                    let isSelected = selectedKind == p.id
                    Button { selectPlatform(p.id) } label: {
                        VStack(alignment: .leading, spacing: 12) {
                            HStack(alignment: .top) {
                                MacMessagingIconTile(icon: p.icon, accent: p.accent, size: 42, iconSize: 18, cornerRadius: 12, fillOpacity: colorScheme == .dark ? 0.22 : 0.14)
                                Spacer()
                                if isSelected { Image(systemName: "checkmark.circle.fill").font(.system(size: 18, weight: .semibold)).foregroundStyle(indigoAccent) }
                                else { Circle().stroke(cardBorder, lineWidth: 1.5).frame(width: 18, height: 18) }
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                Text(p.name).font(.headline).foregroundStyle(primaryText)
                                HStack(spacing: 6) {
                                    Text(p.transport).font(.caption2.weight(.semibold)).foregroundStyle(p.accent)
                                        .padding(.horizontal, 8).padding(.vertical, 3)
                                        .background(p.accent.opacity(colorScheme == .dark ? 0.18 : 0.11), in: Capsule())
                                    HStack(spacing: 3) {
                                        Image(systemName: "clock").font(.system(size: 9, weight: .medium))
                                        Text(p.eta).font(.caption2.weight(.medium))
                                    }.foregroundStyle(secondaryText).padding(.horizontal, 7).padding(.vertical, 3).background(MacDesignColor.subtleFill, in: Capsule())
                                }
                                Text(p.summary).font(.caption).foregroundStyle(secondaryText).lineLimit(2).fixedSize(horizontal: false, vertical: true).padding(.top, 2)
                            }
                        }
                        .padding(16).frame(maxWidth: .infinity, minHeight: 150, alignment: .topLeading)
                        .background(RoundedRectangle(cornerRadius: 14, style: .continuous).fill(isSelected ? indigoAccent.opacity(colorScheme == .dark ? 0.14 : 0.06) : cardSurface))
                        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(isSelected ? indigoAccent : cardBorder, lineWidth: isSelected ? 2 : 1))
                        .shadow(color: isSelected ? indigoAccent.opacity(colorScheme == .dark ? 0.24 : 0.14) : .clear, radius: 10, y: 3)
                    }.buttonStyle(.plain)
                }
            }
        }
    }

    private var step2PrepChecklist: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(alignment: .center, spacing: 14) {
                MacMessagingIconTile(icon: selectedPlatform.icon, accent: selectedPlatform.accent, size: 44, iconSize: 18, cornerRadius: 12, fillOpacity: colorScheme == .dark ? 0.22 : 0.14)
                VStack(alignment: .leading, spacing: 3) {
                    Text(String(format: macSettingsText("mac.im.wizard.step2.heading", "Prepare %@ credentials"), selectedPlatform.name)).font(.title3.weight(.semibold)).foregroundStyle(primaryText)
                    Text(macSettingsText("mac.im.wizard.step2.caption", "Follow the checklist below and tick off each step as you go.")).font(.callout).foregroundStyle(secondaryText)
                }
                Spacer()
                if let url = selectedPlatform.consoleURL {
                    Button { NSWorkspace.shared.open(url) } label: {
                        HStack(spacing: 6) {
                            Text(selectedKind == "telegram" ? macSettingsText("mac.im.wizard.open_botfather", "Open @BotFather") : macSettingsText("mac.im.wizard.open_console", "Open Official Console"))
                            Image(systemName: "arrow.up.right.square").font(.caption.weight(.semibold))
                        }
                    }.buttonStyle(.nolaProminent)
                } else {
                    HStack(spacing: 6) {
                        Image(systemName: "iphone.radiowaves.left.and.right").font(.caption.weight(.semibold)).foregroundStyle(selectedPlatform.accent)
                        Text(macSettingsText("mac.im.wizard.weixin_phone_ready", "Phone WeChat required · No developer console needed")).font(.caption.weight(.medium)).foregroundStyle(primaryText)
                    }.padding(.horizontal, 12).padding(.vertical, 8)
                        .background(selectedPlatform.accent.opacity(colorScheme == .dark ? 0.18 : 0.10), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
                }
            }
            let allDone = checkedPrepSteps.count == prepSteps.count
            HStack {
                Text(String(format: macSettingsText("mac.im.wizard.step2.progress", "%lld / %lld completed"), Int64(checkedPrepSteps.count), Int64(prepSteps.count)))
                    .font(.caption.weight(.semibold)).foregroundStyle(allDone ? MacDesignColor.success : indigoAccent)
                    .padding(.horizontal, 10).padding(.vertical, 4)
                    .background((allDone ? MacDesignColor.success : indigoAccent).opacity(colorScheme == .dark ? 0.18 : 0.11), in: Capsule())
                Spacer()
            }
            VStack(spacing: 10) {
                ForEach(Array(prepSteps.enumerated()), id: \.offset) { idx, stepText in
                    let isDone = checkedPrepSteps.contains(idx)
                    Button {
                        withAnimation(.easeInOut(duration: 0.15)) { if isDone { checkedPrepSteps.remove(idx) } else { checkedPrepSteps.insert(idx) } }
                    } label: {
                        HStack(alignment: .center, spacing: 14) {
                            ZStack {
                                Circle().fill(isDone ? MacDesignColor.success : indigoAccent.opacity(colorScheme == .dark ? 0.22 : 0.12))
                                if isDone { Image(systemName: "checkmark").font(.system(size: 11, weight: .bold)).foregroundStyle(.white) }
                                else { Text("\(idx + 1)").font(.system(size: 12, weight: .bold, design: .rounded)).foregroundStyle(indigoAccent) }
                            }.frame(width: 26, height: 26)
                            Text(stepText).font(.callout).foregroundStyle(isDone ? secondaryText : primaryText)
                                .strikethrough(isDone, color: secondaryText.opacity(0.7)).fixedSize(horizontal: false, vertical: true).frame(maxWidth: .infinity, alignment: .leading)
                            Image(systemName: isDone ? "checkmark.circle.fill" : "circle").font(.system(size: 16, weight: .medium)).foregroundStyle(isDone ? MacDesignColor.success : secondaryText.opacity(0.5))
                        }
                        .padding(14)
                        .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(isDone ? MacDesignColor.success.opacity(colorScheme == .dark ? 0.11 : 0.06) : cardSurface))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(isDone ? MacDesignColor.success.opacity(0.42) : cardBorder, lineWidth: 1))
                    }.buttonStyle(.plain)
                }
            }
        }
    }

    private var step3CredentialFormView: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(macSettingsText("mac.im.wizard.step3.heading", "Enter credentials & connect")).font(.title3.weight(.semibold)).foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.step3.caption", "Your credentials are validated in real time and saved directly to the encrypted Vault.")).font(.callout).foregroundStyle(secondaryText)
            }
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 12) {
                    MacMessagingLabeledField(label: macSettingsText("mac.im.display_name", "Display Name"), placeholder: selectedPlatform.name, text: $draftName, secondaryText: secondaryText, labelFont: .caption.weight(.medium))
                    MacMessagingLabeledField(label: macSettingsText("mac.im.channel_id", "Channel ID"), placeholder: macSettingsText("mac.im.channel_id.placeholder", "e.g. my_tg"), text: $draftId, secondaryText: secondaryText, labelFont: .caption.weight(.medium))
                }
                if selectedKind == "telegram" {
                    validatedField(label: macSettingsText("mac.im.bot_token.label", "Bot Token (@BotFather · stored in Vault)"), placeholder: "123456:ABC-DEF...", text: $draftSecret, isSecure: true,
                                   showBadge: !draftSecret.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, valid: isTelegramTokenValid,
                                   hint: macSettingsText("mac.im.wizard.validation.telegram_hint", "Bot Token should contain \":\" (e.g. 123456:ABC-DEF...)"))
                } else {
                    validatedField(label: macSettingsText("mac.im.app_id", "App ID"), placeholder: "cli_...", text: $draftFeishuAppId, isSecure: false,
                                   showBadge: !draftFeishuAppId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, valid: isFeishuAppIdValid,
                                   hint: macSettingsText("mac.im.wizard.validation.appid_hint", "App ID should start with \"cli_\""))
                    validatedField(label: macSettingsText("mac.im.app_secret.label", "App Secret (Vault)"), placeholder: macSettingsText("mac.im.app_secret.placeholder", "Secret"), text: $draftSecret, isSecure: true,
                                   showBadge: isFeishuSecretValid, valid: true, hint: "")
                    MacMessagingLabeledField(label: macSettingsText("mac.im.api_domain", "API Domain"), placeholder: selectedKind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn", text: $draftFeishuDomain, secondaryText: secondaryText, labelFont: .caption.weight(.medium))
                }
            }
            .padding(16).background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(cardBorder, lineWidth: 1))
            wizardDmPairingCard
            HStack(spacing: 10) {
                Image(systemName: "lock.shield.fill").font(.system(size: 16, weight: .semibold)).foregroundStyle(MacDesignColor.success)
                Text(macSettingsText("mac.im.wizard.vault_badge", "Encrypted in Nola Vault · Stored locally on your Mac, never uploaded to third-party servers.")).font(.callout).foregroundStyle(primaryText.opacity(0.88)).fixedSize(horizontal: false, vertical: true)
                Spacer()
            }
            .padding(14).background(MacDesignColor.success.opacity(colorScheme == .dark ? 0.12 : 0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).stroke(MacDesignColor.success.opacity(0.30), lineWidth: 1))
        }
    }

    @ViewBuilder private func validatedField(label: String, placeholder: String, text: Binding<String>, isSecure: Bool, showBadge: Bool, valid: Bool, hint: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(label).font(.caption.weight(.medium)).foregroundStyle(secondaryText)
                Spacer()
                if showBadge { validationBadge(valid: valid, hint: hint) }
            }
            if isSecure { SecureField(placeholder, text: text).textFieldStyle(.roundedBorder) }
            else { TextField(placeholder, text: text).textFieldStyle(.roundedBorder) }
        }
    }

    private var wizardDmPairingCard: some View {
        MacMessagingDmPairingToggleRow(
            isBlocking: $draftBlockUnknownDm, primaryText: primaryText, secondaryText: secondaryText,
            caption: macL9(["开启后，陌生私信会自动拦截并返回 6 位配对码，在设置中批准后方可对话。", "開啟後，陌生私訊會自動攔截並回傳 6 位配對碼，在設定中核准後方可對話。", "When enabled, unknown DMs are blocked and receive a 6-digit pairing code to approve in Settings.", "有効にすると、未知の DM はブロックされ、設定で承認する 6 桁のペアリングコードが返信されます。", "활성화하면 알 수 없는 DM이 차단되고 설정에서 승인할 6자리 페어링 코드가 회신됩니다.", "Wenn aktiviert, werden unbekannte DMs blockiert und erhalten einen 6-stelligen Kopplungscode.", "Al activarlo, los DM desconocidos se bloquean y reciben un código de 6 dígitos para aprobar en Ajustes.", "Une fois activé, les DM inconnus sont bloqués et reçoivent un code à 6 chiffres à approuver.", "При включении незнакомые ЛС блокируются и получают 6-значный код для одобрения в настройках.", "Quando ativado, DMs desconhecidas são bloqueadas e recebem um código de pareamento de 6 dígitos para aprovar nas Configurações.", "عند التمكين، تُحظر الرسائل المباشرة من المرسلين غير المعروفين ويتلقون رمز اقتران من 6 أرقام للموافقة عليه في الإعدادات.", "Quando abilitato, i DM sconosciuti vengono bloccati e ricevono un codice di abbinamento a 6 cifre da approvare nelle Impostazioni.", "सक्षम होने पर, अज्ञात DM ब्लॉक कर दिए जाते हैं और उन्हें सेटिंग्स में स्वीकृत करने के लिए 6-अंकीय पेयरिंग कोड मिलता है।", "Saat diaktifkan, DM dari pengirim tak dikenal akan diblokir dan menerima kode penyandingan 6 digit untuk disetujui di Pengaturan."]))
        .padding(16).frame(maxWidth: .infinity, alignment: .leading)
        .background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(cardBorder, lineWidth: 1))
    }

    private var step3WeixinQrView: some View {
        VStack(alignment: .leading, spacing: 16) {
            VStack(alignment: .leading, spacing: 4) {
                Text(macSettingsText("mac.im.wizard.step3.weixin_heading", "Scan QR code with WeChat")).font(.title3.weight(.semibold)).foregroundStyle(primaryText)
                Text(macSettingsText("mac.im.wizard.step3.weixin_caption", "Click below to generate a one-time iLink QR code. Connection completes automatically after confirmation.")).font(.callout).foregroundStyle(secondaryText)
            }
            HStack(spacing: 12) {
                MacMessagingLabeledField(label: macSettingsText("mac.im.display_name", "Display Name"), placeholder: selectedPlatform.name, text: $draftName, secondaryText: secondaryText, labelFont: .caption.weight(.medium))
                MacMessagingLabeledField(label: macSettingsText("mac.im.ilink_base_url", "iLink Base URL"), placeholder: "https://ilinkai.weixin.qq.com", text: $draftWeixinBaseUrl, secondaryText: secondaryText, labelFont: .caption.weight(.medium))
            }
            VStack(spacing: 14) {
                if let qrImage {
                    Image(nsImage: qrImage).interpolation(.none).resizable().frame(width: 184, height: 184)
                        .padding(12).background(Color.white, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).stroke(Color.black.opacity(0.08), lineWidth: 1))
                        .shadow(color: .black.opacity(0.10), radius: 10, y: 4)
                    VStack(spacing: 6) {
                        HStack(spacing: 6) {
                            if qrLoading && !qrConfirmed { ProgressView().controlSize(.small) }
                            else if qrConfirmed { Image(systemName: "checkmark.circle.fill").foregroundStyle(MacDesignColor.success) }
                            Text(qrStatusText.isEmpty ? macSettingsText("mac.im.weixin.qr.prompt", "Scan with WeChat on your phone to bind.") : qrStatusText)
                                .font(.callout.weight(.semibold)).foregroundStyle(qrConfirmed ? MacDesignColor.success : primaryText)
                        }
                        if qrRemainingSeconds > 0 && qrLoading && !qrConfirmed {
                            Text(String(format: macSettingsText("mac.im.wizard.weixin.countdown", "Expires in %llds"), Int64(qrRemainingSeconds)))
                                .font(.caption.monospacedDigit()).foregroundStyle(secondaryText)
                        }
                    }
                    HStack(spacing: 10) {
                        Button { NSPasteboard.general.clearContents(); NSPasteboard.general.setString(qrContentUrl, forType: .string); qrCopiedNotice = true } label: {
                            Label(qrCopiedNotice ? macSettingsText("mac.im.weixin.qr.copied", "QR link copied") : macSettingsText("mac.im.weixin.qr.copy_link", "Copy Scan Link"), systemImage: qrCopiedNotice ? "checkmark" : "doc.on.doc")
                        }.buttonStyle(MacActionButtonStyle()).controlSize(.small)
                        Button { startWeixinQr() } label: {
                            Label(macSettingsText("mac.im.wizard.weixin.refresh_qr", "Refresh QR Code"), systemImage: "arrow.clockwise")
                        }.buttonStyle(MacActionButtonStyle()).controlSize(.small).disabled(qrLoading && qrRemainingSeconds > 0)
                    }
                } else {
                    MacMessagingIconTile(icon: "qrcode", accent: selectedPlatform.accent, size: 120, iconSize: 54, cornerRadius: 16, fillOpacity: colorScheme == .dark ? 0.14 : 0.08)
                    Button { startWeixinQr() } label: {
                        HStack(spacing: 8) {
                            if qrLoading { ProgressView().controlSize(.small) }
                            Text(qrLoading ? macSettingsText("mac.im.weixin.qr.waiting", "Waiting for scan…") : macSettingsText("mac.im.wizard.weixin.get_qr", "Get Login QR Code"))
                        }
                    }.buttonStyle(.nolaProminent).disabled(qrLoading)
                }
            }
            .frame(maxWidth: .infinity).padding(.vertical, 22).padding(.horizontal, 18)
            .background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(cardBorder, lineWidth: 1))
            wizardDmPairingCard
        }
    }

    private var step4SuccessView: some View {
        VStack(spacing: 20) {
            VStack(spacing: 12) {
                ZStack {
                    Circle().fill(MacDesignColor.success.opacity(colorScheme == .dark ? 0.18 : 0.12)).frame(width: 72, height: 72)
                    Circle().fill(MacDesignColor.success.opacity(colorScheme == .dark ? 0.28 : 0.20)).frame(width: 54, height: 54)
                    Image(systemName: "checkmark.circle.fill").font(.system(size: 34, weight: .semibold)).foregroundStyle(MacDesignColor.success)
                }
                Text(macSettingsText("mac.im.wizard.step4.title", "Channel Connected!")).font(.title2.weight(.bold)).foregroundStyle(primaryText)
                Text(String(format: macSettingsText("mac.im.wizard.step4.subtitle", "Your %@ channel is saved, encrypted, and ready to receive messages."), selectedPlatform.name))
                    .font(.callout).foregroundStyle(secondaryText).multilineTextAlignment(.center)
            }.frame(maxWidth: .infinity)

            HStack(spacing: 14) {
                MacMessagingIconTile(icon: selectedPlatform.icon, accent: selectedPlatform.accent, size: 44, iconSize: 18, cornerRadius: 12, fillOpacity: colorScheme == .dark ? 0.22 : 0.14)
                VStack(alignment: .leading, spacing: 3) {
                    Text(connectedChannelName.isEmpty ? selectedPlatform.name : connectedChannelName).font(.headline).foregroundStyle(primaryText)
                    Text("\(selectedPlatform.name) · \(selectedPlatform.transport) · \(connectedChannelId)").font(.caption).foregroundStyle(secondaryText).lineLimit(1)
                }
                Spacer()
                HStack(spacing: 5) {
                    Circle().fill(MacDesignColor.success).frame(width: 7, height: 7)
                    Text(macSettingsText("mac.im.wizard.step4.status_online", "Connected")).font(.caption.weight(.semibold)).foregroundStyle(MacDesignColor.success)
                }.padding(.horizontal, 10).padding(.vertical, 5).background(MacDesignColor.success.opacity(colorScheme == .dark ? 0.18 : 0.11), in: Capsule())
            }
            .padding(16).background(cardSurface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(MacDesignColor.success.opacity(0.35), lineWidth: 1))

            VStack(alignment: .leading, spacing: 12) {
                HStack(spacing: 7) {
                    Image(systemName: "person.badge.key.fill").font(.subheadline.weight(.semibold)).foregroundStyle(indigoAccent)
                    Text(macSettingsText("mac.im.wizard.step4.next_steps_title", "Complete DM Pairing in 2 Quick Steps")).font(.subheadline.weight(.semibold)).foregroundStyle(primaryText)
                }
                ForEach(Array([
                    String(format: macSettingsText("mac.im.wizard.step4.pair_step1", "Open %@ and send any message (such as \"Hello\") to your bot to receive a pairing code."), selectedPlatform.name),
                    macSettingsText("mac.im.wizard.step4.pair_step2", "Return to the channel list and click Approve on the pending request (or enable Allow all DMs).")
                ].enumerated()), id: \.offset) { idx, text in
                    HStack(alignment: .top, spacing: 10) {
                        Text("\(idx + 1)").font(.system(size: 11, weight: .bold, design: .rounded)).foregroundStyle(.white)
                            .frame(width: 22, height: 22).background(indigoAccent, in: Circle())
                        Text(text).font(.callout).foregroundStyle(primaryText.opacity(0.9)).fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            .padding(16).frame(maxWidth: .infinity, alignment: .leading)
            .background(indigoAccent.opacity(colorScheme == .dark ? 0.12 : 0.06), in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).stroke(indigoAccent.opacity(0.28), lineWidth: 1))
        }
    }

    private var wizardFooter: some View {
        HStack {
            if currentStep == 4 {
                Button { resetWizard() } label: { Label(macSettingsText("mac.im.wizard.add_another", "Add Another Channel"), systemImage: "plus") }.buttonStyle(MacActionButtonStyle())
                Spacer()
                Button(macSettingsText("mac.im.wizard.back_to_list", "Back to Channel List")) { dismiss() }.buttonStyle(.nolaProminent)
            } else {
                if currentStep > 1 {
                    Button(macSettingsText("mac.im.wizard.back", "Back")) {
                        cancelWeixinTasks(); errorMessage = nil; withAnimation(.easeInOut(duration: 0.18)) { currentStep -= 1 }
                    }.buttonStyle(MacActionButtonStyle()).disabled(isConnecting)
                } else {
                    Button(macSettingsText("mac.im.wizard.cancel", "Cancel")) { dismiss() }.buttonStyle(MacActionButtonStyle())
                }
                Spacer()
                if currentStep < 3 {
                    Button(macSettingsText("mac.im.wizard.next", "Next")) {
                        errorMessage = nil; withAnimation(.easeInOut(duration: 0.18)) { currentStep += 1 }
                    }.buttonStyle(.nolaProminent)
                } else if selectedKind != "weixin" {
                    Button { Task { await saveAndConnect() } } label: {
                        HStack(spacing: 6) {
                            if isConnecting { ProgressView().controlSize(.small) }
                            Text(isConnecting ? macSettingsText("mac.im.wizard.connecting", "Connecting…") : macSettingsText("mac.im.wizard.save_and_connect", "Save & Connect"))
                        }
                    }.buttonStyle(.nolaProminent).disabled(!canSubmitCredentials)
                }
            }
        }.padding(.horizontal, 24).padding(.vertical, 14)
    }

    @ViewBuilder private func validationBadge(valid: Bool, hint: String) -> some View {
        HStack(spacing: 4) {
            Image(systemName: valid ? "checkmark.circle.fill" : "exclamationmark.circle.fill").font(.caption2)
            Text(valid ? macSettingsText("mac.im.wizard.validation.valid", "Format valid") : hint).font(.caption2.weight(.medium)).lineLimit(1)
        }.foregroundStyle(valid ? MacDesignColor.success : MacDesignColor.warning)
    }

    private func selectPlatform(_ kind: String) {
        guard selectedKind != kind else { return }
        selectedKind = kind; checkedPrepSteps = []; errorMessage = nil; draftSecret = ""; draftFeishuAppId = ""
        draftFeishuDomain = kind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn"
        draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"; draftBlockUnknownDm = true; cancelWeixinTasks()
    }

    private func resetWizard() {
        cancelWeixinTasks(); currentStep = 1; checkedPrepSteps = []; draftName = ""; draftId = ""; draftSecret = ""; draftFeishuAppId = ""
        draftFeishuDomain = selectedKind == "lark" ? "https://open.larksuite.com" : "https://open.feishu.cn"
        draftWeixinBaseUrl = "https://ilinkai.weixin.qq.com"; draftBlockUnknownDm = true; errorMessage = nil; connectedChannelId = ""; connectedChannelName = ""
    }

    private func cancelWeixinTasks() {
        qrPollTask?.cancel(); qrPollTask = nil; qrCountdownTask?.cancel(); qrCountdownTask = nil; qrLoading = false; qrRemainingSeconds = 0
    }

    private func saveAndConnect() async {
        let tid = draftId.trimmingCharacters(in: .whitespacesAndNewlines), tname = draftName.trimmingCharacters(in: .whitespacesAndNewlines)
        let resolvedId = tid.isEmpty ? "ch_\(selectedKind)_\(UUID().uuidString.prefix(8).lowercased())" : tid
        let resolvedName = tname.isEmpty ? selectedPlatform.name : tname
        isConnecting = true; errorMessage = nil; defer { isConnecting = false }
        do {
            if selectedKind == "weixin" {
                try await MacRemoteHostService.shared.saveMessagingChannel(id: resolvedId, kind: selectedKind, displayName: resolvedName,
                    secret: nil, feishuAppId: nil, feishuDomain: nil, weixinBaseUrl: nil, openDm: !draftBlockUnknownDm, allowedUsers: [], enabled: true, updateAccess: false)
                try await MacRemoteHostService.shared.updateMessagingChannelOpenDm(id: resolvedId, openDm: !draftBlockUnknownDm)
            } else {
                let isFeishu = selectedKind == "feishu" || selectedKind == "lark"
                try await MacRemoteHostService.shared.saveMessagingChannel(id: resolvedId, kind: selectedKind, displayName: resolvedName,
                    secret: draftSecret.trimmingCharacters(in: .whitespacesAndNewlines),
                    feishuAppId: isFeishu ? draftFeishuAppId.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                    feishuDomain: isFeishu ? draftFeishuDomain.trimmingCharacters(in: .whitespacesAndNewlines) : nil,
                    weixinBaseUrl: nil, openDm: !draftBlockUnknownDm, allowedUsers: [], enabled: true)
            }
            connectedChannelId = resolvedId; connectedChannelName = resolvedName; draftSecret = ""
            onChannelAdded(resolvedId); withAnimation(.easeInOut(duration: 0.2)) { currentStep = 4 }
        } catch { errorMessage = macRemoteHostUserFacingError(error) }
    }

    private func startWeixinQr() {
        cancelWeixinTasks()
        let resolvedId = MacMessagingWeixinQrHelper.resolvedChannelId(draftId); draftId = resolvedId
        let initialBaseUrl = draftWeixinBaseUrl.trimmingCharacters(in: .whitespacesAndNewlines)
        qrLoading = true; errorMessage = nil; qrStatusText = ""; qrConfirmed = false; qrCopiedNotice = false
        qrPollTask = Task {
            defer { if !Task.isCancelled { qrLoading = false; qrCountdownTask?.cancel(); qrCountdownTask = nil; qrPollTask = nil } }
            await MacMessagingWeixinQrHelper.runLoginLoop(
                channelId: resolvedId, baseUrl: initialBaseUrl, qrScale: 7, isStillTarget: { !Task.isCancelled },
                onQrReady: { url, img in
                    qrContentUrl = url; qrImage = img; qrStatusText = macSettingsText("mac.im.weixin.qr.scanning", "Scan with WeChat on your phone…")
                    qrRemainingSeconds = 120; qrCountdownTask?.cancel()
                    qrCountdownTask = Task {
                        while !Task.isCancelled && qrRemainingSeconds > 0 {
                            try? await Task.sleep(nanoseconds: 1_000_000_000)
                            if !Task.isCancelled && qrRemainingSeconds > 0 { qrRemainingSeconds -= 1 }
                        }
                    }
                },
                onConfirmed: { qrConfirmed = true; qrStatusText = macSettingsText("mac.im.weixin.qr.bound", "WeChat bound! Token saved to Vault."); await saveAndConnect() },
                onExpired: { qrStatusText = macSettingsText("mac.im.weixin.qr.expired", "QR code expired. Generate a new one."); qrRemainingSeconds = 0 },
                onTimeout: { qrStatusText = macSettingsText("mac.im.weixin.qr.timeout", "QR code timed out."); qrRemainingSeconds = 0 },
                onError: { errorMessage = $0 })
        }
    }
}
